//! Caller attribution, per-client authorization, and confirmation prompts for background agents.

use std::{
    collections::{BTreeMap, HashMap},
    os::unix::{io::AsRawFd, net::UnixStream},
};

use common::agent::{AgentRequest, AgentResponse, ErrorCode};
use smithay::reexports::calloop::channel::Sender;

use crate::{config, Nekoland};

const SHELL_WRAPPERS: [&str; 8] = ["sh", "bash", "zsh", "fish", "dash", "env", "sudo", "timeout"];
const MAX_ANCESTOR_STEPS: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PeerInfo {
    pub pid: i32,
    pub name: String,
}

pub(crate) struct PendingAuth {
    pub peer: PeerInfo,
    pub request: AgentRequest,
    pub stream: UnixStream,
}

pub(crate) struct AuthDecision {
    pub name: String,
    pub allowed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AuthCheck {
    Allow,
    Deny,
    Prompt,
}

/// Resolves the caller PID via `SO_PEERCRED` and attributes `nekoland-agent` invocations to
/// the invoking host program when launched directly (e.g., `claude`, `codex`, `cursor`).
pub(crate) fn identify_peer(stream: &UnixStream) -> PeerInfo {
    let pid = peer_pid(stream).unwrap_or(0);
    if pid <= 0 {
        return PeerInfo {
            pid: 0,
            name: "unknown".to_string(),
        };
    }
    let direct = proc_name(pid).unwrap_or_else(|| format!("pid-{pid}"));
    let ancestors = read_ancestors(pid, MAX_ANCESTOR_STEPS);
    let name = resolve_caller_name(&direct, &ancestors);
    PeerInfo { pid, name }
}

/// Chooses the attribution key for authorization prompts and `agent_clients` persistence.
pub(crate) fn resolve_caller_name(direct_exe: &str, ancestors: &[String]) -> String {
    if direct_exe != "nekoland-agent" {
        return direct_exe.to_string();
    }
    if let Some(parent) = ancestors.first() {
        if !SHELL_WRAPPERS.contains(&parent.as_str()) && !parent.starts_with("nekoland") {
            return parent.clone();
        }
    }
    direct_exe.to_string()
}

/// Looks up the current authorization policy for `client_name`.
pub(crate) fn check_policy(grants: &BTreeMap<String, bool>, client_name: &str) -> AuthCheck {
    match grants.get(client_name).copied() {
        Some(true) => AuthCheck::Allow,
        Some(false) => AuthCheck::Deny,
        None => AuthCheck::Prompt,
    }
}

/// Formats `agent_clients = { ... }` as a TOML assignment string matching `clipboard_readers`.
pub(crate) fn agent_clients_setting(grants: &BTreeMap<String, bool>, name: &str, allowed: bool) -> String {
    let mut updated = grants.clone();
    updated.insert(name.to_string(), allowed);
    let entries: Vec<String> = updated
        .iter()
        .map(|(k, v)| format!("{} = {v}", toml::Value::String(k.clone())))
        .collect();
    format!("agent_clients = {{ {} }}", entries.join(", "))
}

fn peer_pid(stream: &UnixStream) -> Option<i32> {
    let mut cred = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `cred` is a valid `ucred` buffer of `len` bytes for `SO_PEERCRED`.
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut cred).cast(),
            &raw mut len,
        )
    };
    (rc == 0 && cred.pid > 0).then_some(cred.pid)
}

fn proc_name(pid: i32) -> Option<String> {
    if let Ok(path) = std::fs::read_link(format!("/proc/{pid}/exe")) {
        if let Some(name) = path.file_name().and_then(|s| s.to_str()) {
            if !name.is_empty() {
                return Some(name.to_string());
            }
        }
    }
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    let trimmed = comm.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn parent_pid(pid: i32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

fn read_ancestors(start_pid: i32, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = parent_pid(start_pid);
    for _ in 0..limit {
        let Some(pid) = current.filter(|&p| p > 1) else {
            break;
        };
        if let Some(name) = proc_name(pid) {
            out.push(name);
        }
        current = parent_pid(pid);
    }
    out
}

/// Spawns `nekoland-confirm agent <name>` on a helper thread and forwards the answer.
pub(crate) fn spawn_auth_prompt(name: String, tx: &Sender<AuthDecision>) {
    let thread_name = "nekoland-agent-auth".to_string();
    let prompt_name = name.clone();
    let spawn_tx = tx.clone();
    let spawned = std::thread::Builder::new().name(thread_name).spawn(move || {
        let mut cmd = std::process::Command::new("nekoland-confirm");
        cmd.args(["agent", &prompt_name]);
        let allowed = config::ends_with_us(&mut cmd)
            .status()
            .inspect_err(|err| tracing::warn!("nekoland-confirm agent: {err}"))
            .is_ok_and(|status| status.success());
        let _ = spawn_tx.send(AuthDecision {
            name: prompt_name,
            allowed,
        });
    });
    if let Err(err) = spawned {
        tracing::warn!("agent auth prompt: {err}");
        let _ = tx.send(AuthDecision { name, allowed: false });
    }
}

/// Queues a request waiting on user approval and opens the confirmation dialog if not already open.
pub(crate) fn enqueue_pending(
    pending: &mut HashMap<String, Vec<PendingAuth>>,
    tx: Option<&Sender<AuthDecision>>,
    peer: PeerInfo,
    request: AgentRequest,
    stream: UnixStream,
) {
    let name = peer.name.clone();
    let entry = pending.entry(name.clone()).or_default();
    let first = entry.is_empty();
    entry.push(PendingAuth { peer, request, stream });
    if !first {
        return;
    }
    match tx {
        Some(sender) => spawn_auth_prompt(name, sender),
        None => {
            pending.remove(&name);
        }
    }
}

impl Nekoland {
    /// Applies the user's answer to a background-agent authorization prompt and drains queued calls.
    pub(crate) fn handle_agent_auth_decision(&mut self, decision: &AuthDecision) {
        let line = agent_clients_setting(&self.config.agent_clients, &decision.name, decision.allowed);
        if let Err(err) = config::set(&line) {
            tracing::warn!("{line}: {err}");
            self.config.agent_clients.insert(decision.name.clone(), decision.allowed);
        } else {
            self.reload_config();
        }
        let queued = self.agent.drain_pending_auth(&decision.name);
        for item in queued {
            if decision.allowed {
                self.dispatch_authorized_agent(&item.peer, item.request, item.stream);
            } else {
                let resp = AgentResponse::err(
                    ErrorCode::Denied,
                    format!("background agent access denied for {}", decision.name),
                );
                self.reply_agent_json(item.stream, &resp, "agent-auth-denied");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caller_attribution_uses_direct_name_or_non_shell_parent() {
        assert_eq!(resolve_caller_name("python3", &["bash".into()]), "python3");
        assert_eq!(
            resolve_caller_name("nekoland-agent", &["claude".into(), "bash".into()]),
            "claude"
        );
        assert_eq!(
            resolve_caller_name("nekoland-agent", &["zsh".into(), "foot".into()]),
            "nekoland-agent"
        );
        assert_eq!(resolve_caller_name("nekoland-agent", &[]), "nekoland-agent");
    }

    #[test]
    fn policy_lookup_distinguishes_allow_deny_and_prompt() {
        let mut grants = BTreeMap::new();
        grants.insert("claude".into(), true);
        grants.insert("rogue".into(), false);
        assert_eq!(check_policy(&grants, "claude"), AuthCheck::Allow);
        assert_eq!(check_policy(&grants, "rogue"), AuthCheck::Deny);
        assert_eq!(check_policy(&grants, "codex"), AuthCheck::Prompt);
    }

    #[test]
    fn setting_formatter_produces_valid_toml_table() {
        let existing = BTreeMap::from([("claude".to_string(), true)]);
        let line = agent_clients_setting(&existing, "codex", false);
        assert_eq!(line, r#"agent_clients = { "claude" = true, "codex" = false }"#);
    }
}
