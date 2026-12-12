//! One non-transferable window grant per ordered v2 connection.
use super::{
    atspi::{Permit, Snapshot},
    auth::PeerInfo,
};
use common::agent::{AgentRequest as Op, ErrorCode as Error, Rights, WindowInfo};
use smithay::desktop::Window;
use std::{
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Ticket {
    pub session: u64,
    pub seq: u64,
}

pub(super) struct Connection {
    pub stream: UnixStream,
    pub peer: PeerInfo,
    pub seq: u64,
    pub busy: bool,
    pub since: Instant,
    pub grant: Option<Grant>,
    pub permit: Permit,
    pub prompting: bool,
    pub submitting: Option<(String, String)>,
    pub target: Option<(Option<i32>, String, String)>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.permit.cancel();
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

pub(super) struct Grant {
    pub window: Window,
    pub id: String,
    pub rights: Rights,
    pub expires: Instant,
    pub snapshot: Option<Snapshot>,
    pub last_seen: Instant,
}

pub(super) const TTL: Duration = Duration::from_secs(600);

pub(super) fn access(id: &str, rights: Rights, op: &Op) -> Result<(), Error> {
    let (target, allowed) = match op {
        Op::Inspect { window_id, .. } => (window_id, rights.inspect),
        Op::Invoke { window_id, .. } => (window_id, rights.inspect && rights.invoke),
        Op::Edit {
            window_id, submit, ..
        } => (
            window_id,
            rights.inspect && rights.edit && (!submit || rights.input),
        ),
        Op::Screenshot {
            window_id,
            include_popups,
        } => (window_id, rights.capture && !include_popups),
        Op::PointerMove { window_id, .. }
        | Op::PointerClick { window_id, .. }
        | Op::PointerScroll { window_id, .. }
        | Op::PointerDrag { window_id, .. }
        | Op::KeyPress { window_id, .. }
        | Op::TypeText { window_id, .. } => (window_id, rights.input),
        _ => return Err(Error::InvalidRequest),
    };
    if allowed && target == id {
        Ok(())
    } else {
        Err(Error::Denied)
    }
}

pub(super) fn sensitive(w: &WindowInfo) -> bool {
    let app = w.app_id.to_ascii_lowercase();
    let exe = w
        .pid
        .and_then(|pid| std::fs::read_link(format!("/proc/{pid}/exe")).ok());
    let Some(name) = exe
        .as_deref()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
    else {
        return true;
    };
    [
        "nekoland-lock",
        "nekoland-confirm",
        "askpass",
        "polkit",
        "keyring",
        "pinentry",
        "keepass",
        "bitwarden",
        "1password",
        "password-safe",
    ]
    .iter()
    .any(|part| app.contains(part) || name.to_ascii_lowercase().contains(part))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_rights_and_preflight() {
        let mut rights = Rights {
            inspect: true,
            edit: true,
            ..Rights::default()
        };
        let edit = |submit| Op::Edit {
            window_id: "w".into(),
            ref_id: "r".into(),
            text: String::new(),
            replace: true,
            submit,
        };
        assert!(access("w", rights, &edit(false)).is_ok());
        assert!(access("w", rights, &edit(true)).is_err());
        assert!(access("x", rights, &edit(false)).is_err());
        assert!(access(
            "w",
            rights,
            &Op::Invoke {
                window_id: "w".into(),
                ref_id: "r".into()
            }
        )
        .is_err());
        rights.input = true;
        assert!(access("w", rights, &edit(true)).is_ok());
        let shot = |include_popups| Op::Screenshot {
            window_id: "w".into(),
            include_popups,
        };
        assert!(access("w", rights, &shot(false)).is_err());
        rights.capture = true;
        assert!(access("w", rights, &shot(false)).is_ok());
        assert!(access("w", rights, &shot(true)).is_err());
    }
}
