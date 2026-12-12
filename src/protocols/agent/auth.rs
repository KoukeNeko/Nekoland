//! Caller attribution, per-client authorization, and confirmation prompts for background agents.

use std::{
    collections::BTreeMap,
    os::unix::{io::AsRawFd, net::UnixStream},
};

use common::agent::Rights;
use smithay::reexports::calloop::channel::Sender;

use crate::config;

const SHELL_WRAPPERS: [&str; 8] = ["sh", "bash", "zsh", "fish", "dash", "env", "sudo", "timeout"];
const MAX_ANCESTOR_STEPS: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PeerInfo {
    pub pid: i32,
    pub name: String,
}

pub(crate) struct AuthDecision {
    pub id: u64,
    pub choice: Option<(String, Rights)>,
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

fn peer_pid(stream: &UnixStream) -> Option<i32> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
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

/// Only the local chooser receives the list of candidate titles.
pub(super) fn prompt(
    id: u64,
    name: String,
    permit: super::atspi::Permit,
    choices: Vec<(String, String)>,
    tx: Sender<AuthDecision>,
) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    std::thread::Builder::new()
        .name("agent-grant".into())
        .spawn(move || {
            let choose = || -> Option<(String, Rights)> {
                let mut cmd = Command::new("nekoland-confirm");
                cmd.args(["agent-window", &name])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped());
                let mut child = config::ends_with_us(&mut cmd).spawn().ok()?;
                let sent = serde_json::to_writer(child.stdin.take()?, &choices);
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(85);
                while child.try_wait().ok()?.is_none() {
                    if permit.check(deadline).is_err() {
                        let _ = child.kill();
                        let _ = child.wait();
                        return None;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                let result = child.wait_with_output().ok()?;
                sent.ok()?;
                if !result.status.success() {
                    return None;
                }
                let (index, rights): (usize, Rights) = serde_json::from_slice(&result.stdout).ok()?;
                Some((choices.get(index)?.0.clone(), rights))
            };
            let _ = tx.send(AuthDecision { id, choice: choose() });
        })
        .map(|_| ())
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
}
