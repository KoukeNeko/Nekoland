//! Line-delimited JSON client for the compositor's background-agent UNIX socket.

use std::{
    ffi::OsStr,
    fmt,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};

use common::agent::{
    AgentPayload, AgentRequest, AgentStatus, ErrorCode, MouseButton, ReplyFrame, RequestFrame,
    ScreenshotResult, WindowInfo, AGENT_SOCKET_ENV, AGENT_SOCKET_PREFIX, AGENT_SOCKET_SUFFIX,
};

const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_secs(90);

/// Error returned by the background-agent socket client or window resolver.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientError {
    pub code: Option<ErrorCode>,
    pub message: String,
}

impl ClientError {
    pub fn io(message: impl Into<String>) -> Self {
        Self {
            code: None,
            message: message.into(),
        }
    }

    pub fn protocol(code: Option<ErrorCode>, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(code) = self.code {
            write!(f, "{code:?}: {}", self.message)
        } else {
            f.write_str(&self.message)
        }
    }
}

impl std::error::Error for ClientError {}

/// One ordered stream per session. Never replay an action after an I/O failure.
#[derive(Debug)]
pub struct AgentClient {
    state: std::cell::RefCell<(BufReader<UnixStream>, u64)>,
}

impl AgentClient {
    pub fn discover() -> Result<Self, ClientError> {
        Self::with_socket(&resolve_socket_path()?)
    }

    fn with_socket(path: &std::path::Path) -> Result<Self, ClientError> {
        let stream = UnixStream::connect(path)
            .map_err(|err| ClientError::io(format!("connect {}: {err}", path.display())))?;
        stream
            .set_write_timeout(Some(WRITE_TIMEOUT))
            .map_err(|e| ClientError::io(e.to_string()))?;
        stream
            .set_read_timeout(Some(READ_TIMEOUT))
            .map_err(|e| ClientError::io(e.to_string()))?;
        let client = Self {
            state: std::cell::RefCell::new((BufReader::new(stream), 0)),
        };
        expect_ack(client.send(&AgentRequest::Hello { version: 2 })?)?;
        Ok(client)
    }

    pub fn send(&self, request: &AgentRequest) -> Result<AgentPayload, ClientError> {
        let mut state = self.state.borrow_mut();
        let (reader, seq) = &mut *state;
        *seq += 1;
        let mut line = serde_json::to_vec(&RequestFrame {
            request_id: *seq,
            request: request.clone(),
        })
        .map_err(|e| ClientError::io(e.to_string()))?;
        line.push(b'\n');
        let mut reply = String::new();
        reader
            .get_mut()
            .write_all(&line)
            .and_then(|()| reader.read_line(&mut reply))
            .map_err(|e| ClientError::io(format!("outcome unknown, do not replay: {e}")))?;
        let frame: ReplyFrame = serde_json::from_str(&reply)
            .map_err(|_| ClientError::io("session ended or invalid reply; outcome unknown, do not replay"))?;
        if frame.request_id != *seq {
            return Err(ClientError::io("unexpected reply id"));
        }
        let parsed = frame.response;
        if parsed.ok {
            parsed.result.ok_or_else(|| ClientError::io("missing payload"))
        } else {
            Err(ClientError::protocol(
                parsed.code,
                parsed.error.unwrap_or_else(|| "request refused".into()),
            ))
        }
    }

    pub fn list_windows(&self) -> Result<Vec<WindowInfo>, ClientError> {
        match self.send(&AgentRequest::ListWindows)? {
            AgentPayload::Windows { windows } => Ok(windows),
            other => Err(unexpected_payload("windows", &other)),
        }
    }

    pub fn status(&self) -> Result<AgentStatus, ClientError> {
        match self.send(&AgentRequest::Status)? {
            AgentPayload::Status(status) => Ok(status),
            other => Err(unexpected_payload("status", &other)),
        }
    }

    pub fn pause(&self) -> Result<(), ClientError> {
        expect_ack(self.send(&AgentRequest::Pause)?)
    }

    pub fn resume(&self) -> Result<(), ClientError> {
        expect_ack(self.send(&AgentRequest::Resume)?)
    }

    pub fn stop(&self) -> Result<(), ClientError> {
        expect_ack(self.send(&AgentRequest::Stop)?)
    }

    pub fn screenshot(&self, window_id: &str, include_popups: bool) -> Result<ScreenshotResult, ClientError> {
        let req = AgentRequest::Screenshot {
            window_id: window_id.to_string(),
            include_popups,
        };
        match self.send(&req)? {
            AgentPayload::Screenshot(shot) => Ok(shot),
            other => Err(unexpected_payload("screenshot", &other)),
        }
    }

    pub fn pointer_move(&self, window_id: &str, x: f64, y: f64, hold_hover: bool) -> Result<(), ClientError> {
        expect_ack(self.send(&AgentRequest::PointerMove {
            window_id: window_id.to_string(),
            x,
            y,
            hold_hover,
        })?)
    }

    pub fn pointer_click(
        &self,
        window_id: &str,
        x: f64,
        y: f64,
        button: MouseButton,
        count: u8,
    ) -> Result<(), ClientError> {
        expect_ack(self.send(&AgentRequest::PointerClick {
            window_id: window_id.to_string(),
            x,
            y,
            button,
            count,
        })?)
    }

    pub fn pointer_drag(
        &self,
        window_id: &str,
        from: (f64, f64),
        to: (f64, f64),
        button: MouseButton,
        steps: u8,
    ) -> Result<(), ClientError> {
        expect_ack(self.send(&AgentRequest::PointerDrag {
            window_id: window_id.to_string(),
            from_x: from.0,
            from_y: from.1,
            to_x: to.0,
            to_y: to.1,
            button,
            steps,
        })?)
    }

    pub fn pointer_scroll(
        &self,
        window_id: &str,
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
    ) -> Result<(), ClientError> {
        expect_ack(self.send(&AgentRequest::PointerScroll {
            window_id: window_id.to_string(),
            x,
            y,
            dx,
            dy,
        })?)
    }

    pub fn key_press(&self, window_id: &str, combo: &str) -> Result<(), ClientError> {
        expect_ack(self.send(&AgentRequest::KeyPress {
            window_id: window_id.to_string(),
            combo: combo.to_string(),
        })?)
    }

    pub fn type_text(&self, window_id: &str, text: &str) -> Result<(), ClientError> {
        expect_ack(self.send(&AgentRequest::TypeText {
            window_id: window_id.to_string(),
            text: text.to_string(),
        })?)
    }
}

fn expect_ack(payload: AgentPayload) -> Result<(), ClientError> {
    match payload {
        AgentPayload::Ack { .. } => Ok(()),
        other => Err(unexpected_payload("ack", &other)),
    }
}

fn unexpected_payload(expected: &str, actual: &AgentPayload) -> ClientError {
    ClientError::io(format!("expected {expected} payload, received {actual:?}"))
}

/// Resolves the agent socket path from `NEKOLAND_AGENT_SOCKET` or `$XDG_RUNTIME_DIR`.
pub fn resolve_socket_path() -> Result<PathBuf, ClientError> {
    if let Some(explicit) = std::env::var_os(AGENT_SOCKET_ENV).filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(explicit));
    }
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| ClientError::io("XDG_RUNTIME_DIR is not set"))?;
    let wayland_display = std::env::var("WAYLAND_DISPLAY").ok().filter(|v| !v.is_empty());
    let mut entries = Vec::new();
    if let Ok(read_dir) = std::fs::read_dir(&runtime_dir) {
        for entry in read_dir.flatten() {
            let name = entry.file_name();
            let lossy = name.to_string_lossy();
            if lossy.starts_with(AGENT_SOCKET_PREFIX) && lossy.ends_with(AGENT_SOCKET_SUFFIX) {
                entries.push(entry.path());
            }
        }
    }
    entries.sort();
    select_socket_candidate(wayland_display.as_deref(), &entries)
}

/// Chooses the matching socket from discovered runtime entries, separated for unit testing.
pub fn select_socket_candidate(
    wayland_display: Option<&str>,
    entries: &[PathBuf],
) -> Result<PathBuf, ClientError> {
    if let Some(display) = wayland_display {
        let wanted = format!("{AGENT_SOCKET_PREFIX}{display}{AGENT_SOCKET_SUFFIX}");
        if let Some(found) = entries
            .iter()
            .find(|p| p.file_name() == Some(OsStr::new(&wanted)))
        {
            return Ok(found.clone());
        }
    }
    match entries {
        [single] => Ok(single.clone()),
        [] => Err(ClientError::io(
            "no nekoland agent socket found; start Nekoland or set NEKOLAND_AGENT_SOCKET",
        )),
        many => Err(ClientError::io(format!(
            "multiple agent sockets found ({}); set {AGENT_SOCKET_ENV}",
            many.len()
        ))),
    }
}

/// Resolves `selector` against `windows` by exact `id`, case-insensitive `app_id`, or substring.
pub fn match_window(windows: &[WindowInfo], selector: &str) -> Result<WindowInfo, ClientError> {
    let needle = selector.trim();
    if needle.is_empty() {
        return Err(ClientError::protocol(
            Some(ErrorCode::InvalidRequest),
            "window selector cannot be empty",
        ));
    }
    if let Some(exact) = windows.iter().find(|w| w.id == needle) {
        return Ok(exact.clone());
    }
    let lower = needle.to_lowercase();
    let app_matches: Vec<&WindowInfo> = windows
        .iter()
        .filter(|w| w.app_id.to_lowercase() == lower)
        .collect();
    if let Some(resolved) = pick_unique(&app_matches, selector)? {
        return Ok(resolved);
    }
    let sub_matches: Vec<&WindowInfo> = windows
        .iter()
        .filter(|w| w.app_id.to_lowercase().contains(&lower) || w.title.to_lowercase().contains(&lower))
        .collect();
    pick_unique(&sub_matches, selector)?.ok_or_else(|| {
        ClientError::protocol(
            Some(ErrorCode::WindowNotFound),
            format!("no window matched selector {selector:?}"),
        )
    })
}

fn pick_unique(matches: &[&WindowInfo], selector: &str) -> Result<Option<WindowInfo>, ClientError> {
    match matches {
        [] => Ok(None),
        [one] => Ok(Some((*one).clone())),
        many => {
            let names: Vec<String> = many.iter().map(|w| format!("{} ({})", w.title, w.id)).collect();
            Err(ClientError::protocol(
                Some(ErrorCode::InvalidRequest),
                format!("ambiguous window selector {selector:?}: {}", names.join(", ")),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_window(id: &str, app_id: &str, title: &str) -> WindowInfo {
        WindowInfo {
            rights: Default::default(),
            id: id.into(),
            app_id: app_id.into(),
            title: title.into(),
            pid: Some(1234),
            backend: "wayland".into(),
            x: 0,
            y: 0,
            width: 800,
            height: 600,
            scale: 1.0,
            workspace: 0,
            active_workspace: true,
            focused_by_human: false,
            minimized: false,
            occluded: false,
        }
    }

    #[test]
    fn socket_selection_prefers_display_then_single_fallback() {
        let a = PathBuf::from("/run/user/1000/nekoland-agent-wayland-0.v2.sock");
        let b = PathBuf::from("/run/user/1000/nekoland-agent-wayland-1.v2.sock");
        assert_eq!(
            select_socket_candidate(Some("wayland-1"), &[a.clone(), b.clone()]).unwrap(),
            b
        );
        assert_eq!(
            select_socket_candidate(Some("wayland-9"), std::slice::from_ref(&a)).unwrap(),
            a
        );
        assert!(select_socket_candidate(None, &[a, b]).is_err());
        assert!(select_socket_candidate(Some("wayland-0"), &[]).is_err());
    }

    #[test]
    fn window_matching_handles_id_app_id_title_and_ambiguity() {
        let windows = vec![
            sample_window("w-1", "firefox", "Inbox - Mozilla Firefox"),
            sample_window("w-2", "foot", "nvim main.rs"),
            sample_window("w-3", "foot", "cargo test"),
        ];
        assert_eq!(match_window(&windows, "w-2").unwrap().title, "nvim main.rs");
        assert_eq!(match_window(&windows, "Firefox").unwrap().id, "w-1");
        assert_eq!(match_window(&windows, "cargo").unwrap().id, "w-3");
        assert!(match_window(&windows, "foot").is_err());
        assert!(match_window(&windows, "nonexistent").is_err());
    }

    #[test]
    fn socket_roundtrip_handles_ok_and_error_replies() {
        use std::os::unix::net::UnixListener;

        let sock = std::env::temp_dir().join(format!("nekoland-agent-test-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();
        let server = std::thread::spawn(move || {
            use common::agent::AgentResponse;
            let (mut stream, _) = listener.accept().unwrap();
            for idx in 0..3 {
                let mut line = String::new();
                BufReader::new(&mut stream).read_line(&mut line).unwrap();
                let frame: RequestFrame = serde_json::from_str(&line).unwrap();
                assert_eq!(frame.request_id, idx + 1);
                let reply = if idx == 0 {
                    assert!(matches!(frame.request, AgentRequest::Hello { version: 2 }));
                    AgentResponse::ack(None)
                } else if idx == 1 {
                    AgentResponse::ok(AgentPayload::Status(AgentStatus {
                        paused: false,
                        locked: false,
                        active_sessions: 1,
                        active_window_id: Some("w-1".into()),
                        active_window_title: Some("Notes".into()),
                        visual_overlay: true,
                    }))
                } else {
                    AgentResponse::err(ErrorCode::Locked, "session is locked")
                };
                let mut bytes = serde_json::to_vec(&ReplyFrame {
                    request_id: frame.request_id,
                    response: reply,
                })
                .unwrap();
                bytes.push(b'\n');
                stream.write_all(&bytes).unwrap();
            }
        });

        let client = AgentClient::with_socket(&sock).unwrap();
        let st = client.status().unwrap();
        assert_eq!(st.active_sessions, 1);
        let err = client.pause().unwrap_err();
        assert_eq!(err.code, Some(ErrorCode::Locked));

        let _ = server.join();
        let _ = std::fs::remove_file(&sock);
    }
}
