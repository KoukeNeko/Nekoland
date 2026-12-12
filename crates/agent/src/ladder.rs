//! Explicit semantic or coordinate requests. A refused action is never translated to another transport.

use std::{collections::HashMap, time::Duration};

use common::agent::{
    AgentPayload, AgentRequest, AgentStatus, ErrorCode, MouseButton, ScreenshotResult, WindowInfo,
};
use serde::{Deserialize, Serialize};

use crate::client::{self, AgentClient, ClientError};

const MAX_HUMAN_BUSY_RETRIES: usize = 3;
const RETRY_DELAY: Duration = Duration::from_millis(100);
const DEFAULT_MAX_DEPTH: usize = 8;

/// Coordinate space of explicit `(x, y)` points supplied by callers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordSpace {
    #[default]
    Logical,
    Screenshot,
}

impl CoordSpace {
    pub fn parse(raw: &str) -> Result<Self, ClientError> {
        match raw.trim().to_lowercase().as_str() {
            "" | "logical" => Ok(Self::Logical),
            "screenshot" => Ok(Self::Screenshot),
            other => Err(ClientError::protocol(
                Some(ErrorCode::InvalidRequest),
                format!("unknown coord_space {other:?}; expected logical or screenshot"),
            )),
        }
    }

    pub fn to_logical(self, x: f64, y: f64, window_scale: f64) -> (f64, f64) {
        match self {
            Self::Logical => (x, y),
            Self::Screenshot => {
                let s = window_scale.max(0.5);
                (x / s, y / s)
            }
        }
    }
}

/// Structured result of an agent action, recording which rung succeeded or why it failed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ActionOutcome {
    pub ok: bool,
    pub window_id: String,
    pub method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<ErrorCode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Combined AT-SPI2 semantic outline and optional offscreen window screenshot.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WindowStateView {
    pub window: WindowInfo,
    pub outline: String,
    pub ref_count: usize,
    pub screenshot: Option<ScreenshotResult>,
}

/// Abstraction over compositor IPC and AT-SPI2 so ladder logic can be tested without a live desktop.
pub trait AgentBackend {
    fn list_windows(&mut self) -> Result<Vec<WindowInfo>, ClientError>;
    fn status(&mut self) -> Result<AgentStatus, ClientError>;
    fn pause(&mut self) -> Result<(), ClientError>;
    fn resume(&mut self) -> Result<(), ClientError>;
    fn stop(&mut self) -> Result<(), ClientError>;
    fn screenshot(&mut self, window_id: &str, include_popups: bool) -> Result<ScreenshotResult, ClientError>;
    fn pointer_move(&mut self, window_id: &str, x: f64, y: f64, hold_hover: bool) -> Result<(), ClientError>;
    fn pointer_click(
        &mut self,
        window_id: &str,
        x: f64,
        y: f64,
        button: MouseButton,
        count: u8,
    ) -> Result<(), ClientError>;
    fn pointer_drag(
        &mut self,
        window_id: &str,
        from: (f64, f64),
        to: (f64, f64),
        button: MouseButton,
        steps: u8,
    ) -> Result<(), ClientError>;
    fn pointer_scroll(
        &mut self,
        window_id: &str,
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
    ) -> Result<(), ClientError>;
    fn key_press(&mut self, window_id: &str, combo: &str) -> Result<(), ClientError>;
    fn type_text(&mut self, window_id: &str, text: &str) -> Result<(), ClientError>;
    fn semantic(&mut self, request: AgentRequest) -> Result<AgentPayload, ClientError>;
    fn sleep(&mut self, duration: Duration);
}

/// Production backend backed by Nekoland's UNIX socket.
#[derive(Default)]
pub struct LiveBackend {
    client: Option<AgentClient>,
}

impl LiveBackend {
    fn call_client<T>(
        &mut self,
        f: impl FnOnce(&AgentClient) -> Result<T, ClientError>,
    ) -> Result<T, ClientError> {
        if self.client.is_none() {
            self.client = Some(AgentClient::discover()?);
        }
        let result = match self.client.as_ref() {
            Some(client) => f(client),
            None => Err(ClientError::io("agent client unavailable")),
        };
        if let Err(ref err) = result {
            if err.code.is_none() {
                self.client = None;
            }
        }
        result
    }
}

impl AgentBackend for LiveBackend {
    fn list_windows(&mut self) -> Result<Vec<WindowInfo>, ClientError> {
        self.call_client(AgentClient::list_windows)
    }
    fn status(&mut self) -> Result<AgentStatus, ClientError> {
        self.call_client(AgentClient::status)
    }
    fn pause(&mut self) -> Result<(), ClientError> {
        self.call_client(AgentClient::pause)
    }
    fn resume(&mut self) -> Result<(), ClientError> {
        self.call_client(AgentClient::resume)
    }
    fn stop(&mut self) -> Result<(), ClientError> {
        self.call_client(AgentClient::stop)
    }
    fn screenshot(&mut self, window_id: &str, include_popups: bool) -> Result<ScreenshotResult, ClientError> {
        self.call_client(|c| c.screenshot(window_id, include_popups))
    }
    fn pointer_move(&mut self, window_id: &str, x: f64, y: f64, hold_hover: bool) -> Result<(), ClientError> {
        self.call_client(|c| c.pointer_move(window_id, x, y, hold_hover))
    }
    fn pointer_click(
        &mut self,
        window_id: &str,
        x: f64,
        y: f64,
        button: MouseButton,
        count: u8,
    ) -> Result<(), ClientError> {
        self.call_client(|c| c.pointer_click(window_id, x, y, button, count))
    }
    fn pointer_drag(
        &mut self,
        window_id: &str,
        from: (f64, f64),
        to: (f64, f64),
        button: MouseButton,
        steps: u8,
    ) -> Result<(), ClientError> {
        self.call_client(|c| c.pointer_drag(window_id, from, to, button, steps))
    }
    fn pointer_scroll(
        &mut self,
        window_id: &str,
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
    ) -> Result<(), ClientError> {
        self.call_client(|c| c.pointer_scroll(window_id, x, y, dx, dy))
    }
    fn key_press(&mut self, window_id: &str, combo: &str) -> Result<(), ClientError> {
        self.call_client(|c| c.key_press(window_id, combo))
    }
    fn type_text(&mut self, window_id: &str, text: &str) -> Result<(), ClientError> {
        self.call_client(|c| c.type_text(window_id, text))
    }
    fn semantic(&mut self, request: AgentRequest) -> Result<AgentPayload, ClientError> {
        self.call_client(|c| c.send(&request))
    }
    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// Session caching display scale per window.
pub struct AgentSession<B: AgentBackend> {
    pub backend: B,

    scale_by_window: HashMap<String, f64>,
}

impl<B: AgentBackend> AgentSession<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,

            scale_by_window: HashMap::new(),
        }
    }

    pub fn list_windows(&mut self) -> Result<Vec<WindowInfo>, ClientError> {
        let windows = self.backend.list_windows()?;
        for win in &windows {
            self.scale_by_window.insert(win.id.clone(), win.scale);
        }
        Ok(windows)
    }

    pub fn resolve_window(&mut self, selector: &str) -> Result<WindowInfo, ClientError> {
        let windows = self.list_windows()?;
        client::match_window(&windows, selector)
    }

    /// Inspects AT-SPI2 accessibility nodes and optionally captures an offscreen PNG screenshot.
    pub fn get_window_state(
        &mut self,
        selector: &str,
        include_screenshot: Option<bool>,
        include_popups: bool,
        max_depth: Option<usize>,
    ) -> Result<WindowStateView, ClientError> {
        let window = self.resolve_window(selector)?;
        if include_screenshot == Some(true) && !window.rights.capture {
            return Err(ClientError::protocol(
                Some(ErrorCode::Denied),
                "capture not granted",
            ));
        }
        let AgentPayload::Outline {
            outline, ref_count, ..
        } = self.backend.semantic(AgentRequest::Inspect {
            window_id: window.id.clone(),
            max_depth: max_depth.unwrap_or(DEFAULT_MAX_DEPTH),
        })?
        else {
            return Err(ClientError::io("expected outline"));
        };
        let screenshot = if include_screenshot.unwrap_or(window.rights.capture) {
            let shot = self.backend.screenshot(&window.id, include_popups)?;
            self.scale_by_window.insert(window.id.clone(), shot.scale);
            Some(shot)
        } else {
            None
        };
        Ok(WindowStateView {
            window,
            outline,
            ref_count,
            screenshot,
        })
    }

    /// Clicks either a cached AT-SPI2 `ref_id` (semantic action first) or explicit coordinates.
    pub fn click(
        &mut self,
        selector: &str,
        ref_id: Option<&str>,
        coords: Option<(f64, f64)>,
        coord_space: CoordSpace,
        button: MouseButton,
        count: u8,
    ) -> ActionOutcome {
        let window = match self.resolve_window(selector) {
            Ok(win) => win,
            Err(err) => return refusal("", "resolve_window", err),
        };
        if let Some(id) = ref_id {
            if button != MouseButton::Left || count != 1 || coords.is_some() {
                return refusal(
                    &window.id,
                    "invoke",
                    ClientError::protocol(
                        Some(ErrorCode::Unsupported),
                        "ref requires one left click and no coordinates",
                    ),
                );
            }
            return self.semantic_action(
                &window.id,
                "atspi:click",
                AgentRequest::Invoke {
                    window_id: window.id.clone(),
                    ref_id: id.into(),
                },
            );
        }
        let Some((x, y)) = coords else {
            return refusal(
                &window.id,
                "click",
                ClientError::protocol(
                    Some(ErrorCode::InvalidRequest),
                    "click requires ref_id or x,y coordinates",
                ),
            );
        };
        let (lx, ly) = self.to_logical(&window, x, y, coord_space);
        self.retry_compositor(&window.id, "compositor_click", |backend| {
            backend.pointer_click(&window.id, lx, ly, button, count)
        })
    }

    /// Types UTF-8 text into `window`, preferring `EditableText` on `ref_id` when applicable.
    pub fn type_text(
        &mut self,
        selector: &str,
        text: &str,
        ref_id: Option<&str>,
        replace: bool,
        submit: bool,
    ) -> ActionOutcome {
        let window = match self.resolve_window(selector) {
            Ok(win) => win,
            Err(err) => return refusal("", "resolve_window", err),
        };
        if let Some(id) = ref_id {
            return self.semantic_action(
                &window.id,
                "atspi:edit",
                AgentRequest::Edit {
                    window_id: window.id.clone(),
                    ref_id: id.into(),
                    text: text.into(),
                    replace,
                    submit,
                },
            );
        }
        let typed = self.retry_compositor(&window.id, "compositor_type", |b| b.type_text(&window.id, text));
        if !typed.ok || !submit {
            return typed;
        }
        self.retry_compositor(&window.id, "typed; submit", |b| b.key_press(&window.id, "Return"))
    }

    fn semantic_action(&mut self, window: &str, method: &str, request: AgentRequest) -> ActionOutcome {
        match self.backend.semantic(request) {
            Ok(AgentPayload::Ack { detail }) => ActionOutcome::ok(window, method, detail),
            Ok(_) => refusal(window, method, ClientError::io("unexpected action reply")),
            Err(err) => refusal(window, method, err),
        }
    }

    pub fn hover(
        &mut self,
        selector: &str,
        ref_id: Option<&str>,
        coords: Option<(f64, f64)>,
        coord_space: CoordSpace,
        hold_hover: bool,
    ) -> ActionOutcome {
        let window = match self.resolve_window(selector) {
            Ok(win) => win,
            Err(err) => return refusal("", "resolve_window", err),
        };
        let point = match self.resolve_point(&window, ref_id, coords, coord_space) {
            Ok(pt) => pt,
            Err(err) => return refusal(&window.id, "hover", err),
        };
        self.retry_compositor(&window.id, "compositor_hover", |backend| {
            backend.pointer_move(&window.id, point.0, point.1, hold_hover)
        })
    }

    pub fn scroll(
        &mut self,
        selector: &str,
        ref_id: Option<&str>,
        coords: Option<(f64, f64)>,
        coord_space: CoordSpace,
        dx: f64,
        dy: f64,
    ) -> ActionOutcome {
        let window = match self.resolve_window(selector) {
            Ok(win) => win,
            Err(err) => return refusal("", "resolve_window", err),
        };
        let fallback = (f64::from(window.width) / 2.0, f64::from(window.height) / 2.0);
        let point = match self.resolve_point(&window, ref_id, coords.or(Some(fallback)), coord_space) {
            Ok(pt) => pt,
            Err(err) => return refusal(&window.id, "scroll", err),
        };
        self.retry_compositor(&window.id, "compositor_scroll", |backend| {
            backend.pointer_scroll(&window.id, point.0, point.1, dx, dy)
        })
    }

    pub fn drag(
        &mut self,
        selector: &str,
        from: (f64, f64),
        to: (f64, f64),
        coord_space: CoordSpace,
        button: MouseButton,
        steps: u8,
    ) -> ActionOutcome {
        let window = match self.resolve_window(selector) {
            Ok(win) => win,
            Err(err) => return refusal("", "resolve_window", err),
        };
        let start = self.to_logical(&window, from.0, from.1, coord_space);
        let end = self.to_logical(&window, to.0, to.1, coord_space);
        self.retry_compositor(&window.id, "compositor_drag", |backend| {
            backend.pointer_drag(&window.id, start, end, button, steps)
        })
    }

    pub fn press_key(&mut self, selector: &str, combo: &str) -> ActionOutcome {
        let window = match self.resolve_window(selector) {
            Ok(win) => win,
            Err(err) => return refusal("", "resolve_window", err),
        };
        self.retry_compositor(&window.id, "compositor_key", |backend| {
            backend.key_press(&window.id, combo)
        })
    }

    fn resolve_point(
        &self,
        window: &WindowInfo,
        ref_id: Option<&str>,
        coords: Option<(f64, f64)>,
        coord_space: CoordSpace,
    ) -> Result<(f64, f64), ClientError> {
        if ref_id.is_some() {
            return Err(ClientError::protocol(
                Some(ErrorCode::Unsupported),
                "hover and scroll require explicit coordinates",
            ));
        }
        let (x, y) = coords.ok_or_else(|| {
            ClientError::protocol(Some(ErrorCode::InvalidRequest), "missing ref_id or coordinates")
        })?;
        Ok(self.to_logical(window, x, y, coord_space))
    }

    fn to_logical(&self, window: &WindowInfo, x: f64, y: f64, coord_space: CoordSpace) -> (f64, f64) {
        let scale = self
            .scale_by_window
            .get(&window.id)
            .copied()
            .unwrap_or(window.scale);
        coord_space.to_logical(x, y, scale)
    }

    fn retry_compositor(
        &mut self,
        window_id: &str,
        method: &str,
        mut op: impl FnMut(&mut B) -> Result<(), ClientError>,
    ) -> ActionOutcome {
        let mut attempt = 0usize;
        loop {
            match op(&mut self.backend) {
                Ok(()) => {
                    let detail = (attempt > 0).then(|| format!("after {attempt} human_busy retry"));
                    return ActionOutcome::ok(window_id, method, detail);
                }
                Err(err) if err.code == Some(ErrorCode::HumanBusy) && attempt < MAX_HUMAN_BUSY_RETRIES => {
                    attempt += 1;
                    self.backend.sleep(RETRY_DELAY);
                }
                Err(err) => return refusal(window_id, method, err),
            }
        }
    }
}

impl ActionOutcome {
    pub fn ok(window_id: &str, method: impl Into<String>, detail: Option<String>) -> Self {
        Self {
            ok: true,
            window_id: window_id.to_string(),
            method: method.into(),
            detail,
            code: None,
            error: None,
        }
    }
}

fn refusal(window_id: &str, method: &str, err: ClientError) -> ActionOutcome {
    ActionOutcome {
        ok: false,
        window_id: window_id.to_string(),
        method: method.to_string(),
        detail: None,
        code: err.code,
        error: Some(err.message),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[derive(Default)]
    pub struct MockBackend {
        pub windows: Vec<WindowInfo>,
        pub queued_errors: VecDeque<ClientError>,
        pub clicks: Vec<(String, f64, f64, MouseButton, u8)>,
        pub typed: Vec<(String, String)>,
        pub keys: Vec<(String, String)>,
        pub sleeps: Vec<Duration>,
    }

    impl MockBackend {
        pub fn with_window() -> Self {
            Self {
                windows: vec![WindowInfo {
                    rights: common::agent::Rights {
                        capture: true,
                        ..Default::default()
                    },
                    id: "w-1".into(),
                    app_id: "notes".into(),
                    title: "Notes".into(),
                    pid: Some(100),
                    backend: "wayland".into(),
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 600,
                    scale: 2.0,
                    workspace: 0,
                    active_workspace: true,
                    focused_by_human: false,
                    minimized: false,
                    occluded: false,
                }],
                ..Self::default()
            }
        }

        fn next_result(&mut self) -> Result<(), ClientError> {
            self.queued_errors.pop_front().map_or(Ok(()), Err)
        }
    }

    impl AgentBackend for MockBackend {
        fn list_windows(&mut self) -> Result<Vec<WindowInfo>, ClientError> {
            Ok(self.windows.clone())
        }
        fn status(&mut self) -> Result<AgentStatus, ClientError> {
            Ok(AgentStatus {
                paused: false,
                locked: false,
                active_sessions: 1,
                active_window_id: Some("w-1".into()),
                active_window_title: Some("Notes".into()),
                visual_overlay: true,
            })
        }
        fn pause(&mut self) -> Result<(), ClientError> {
            self.next_result()
        }
        fn resume(&mut self) -> Result<(), ClientError> {
            self.next_result()
        }
        fn stop(&mut self) -> Result<(), ClientError> {
            self.next_result()
        }
        fn screenshot(
            &mut self,
            window_id: &str,
            _include_popups: bool,
        ) -> Result<ScreenshotResult, ClientError> {
            self.next_result()?;
            Ok(ScreenshotResult {
                window_id: window_id.into(),
                width: 800,
                height: 600,
                pixel_width: 1600,
                pixel_height: 1200,
                scale: 2.0,
                png_base64: "AAAA".into(),
            })
        }
        fn pointer_move(
            &mut self,
            _window_id: &str,
            _x: f64,
            _y: f64,
            _hold_hover: bool,
        ) -> Result<(), ClientError> {
            self.next_result()
        }
        fn pointer_click(
            &mut self,
            window_id: &str,
            x: f64,
            y: f64,
            button: MouseButton,
            count: u8,
        ) -> Result<(), ClientError> {
            self.next_result()?;
            self.clicks.push((window_id.into(), x, y, button, count));
            Ok(())
        }
        fn pointer_drag(
            &mut self,
            _window_id: &str,
            _from: (f64, f64),
            _to: (f64, f64),
            _button: MouseButton,
            _steps: u8,
        ) -> Result<(), ClientError> {
            self.next_result()
        }
        fn pointer_scroll(
            &mut self,
            _window_id: &str,
            _x: f64,
            _y: f64,
            _dx: f64,
            _dy: f64,
        ) -> Result<(), ClientError> {
            self.next_result()
        }
        fn key_press(&mut self, window_id: &str, combo: &str) -> Result<(), ClientError> {
            self.next_result()?;
            self.keys.push((window_id.into(), combo.into()));
            Ok(())
        }
        fn type_text(&mut self, window_id: &str, text: &str) -> Result<(), ClientError> {
            self.next_result()?;
            self.typed.push((window_id.into(), text.into()));
            Ok(())
        }
        fn semantic(&mut self, request: AgentRequest) -> Result<AgentPayload, ClientError> {
            self.next_result()?;
            if matches!(request, AgentRequest::Inspect { .. }) {
                Ok(AgentPayload::Outline {
                    outline: "test".into(),
                    ref_count: 0,
                    truncated: false,
                })
            } else {
                Ok(AgentPayload::Ack { detail: None })
            }
        }
        fn sleep(&mut self, duration: Duration) {
            self.sleeps.push(duration);
        }
    }

    #[test]
    fn semantic_refusal_never_uses_coordinates_or_keyboard() {
        for code in [
            ErrorCode::Denied,
            ErrorCode::StaleRef,
            ErrorCode::OutcomeUnknown,
            ErrorCode::HumanBusy,
        ] {
            let mut session = AgentSession::new(MockBackend::with_window());
            for _ in 0..2 {
                session
                    .backend
                    .queued_errors
                    .push_back(ClientError::protocol(Some(code), "refused"));
            }
            assert_eq!(
                session
                    .click(
                        "w-1",
                        Some("s1.e1"),
                        None,
                        CoordSpace::Logical,
                        MouseButton::Left,
                        1
                    )
                    .code,
                Some(code)
            );
            assert_eq!(
                session.type_text("w-1", "text", Some("s1.e1"), true, true).code,
                Some(code)
            );
            assert!(
                session.backend.clicks.is_empty()
                    && session.backend.typed.is_empty()
                    && session.backend.keys.is_empty()
            );
        }
    }

    #[test]
    fn screenshot_coords_scale_down_and_human_busy_retries_while_locked_fails_fast() {
        let mut backend = MockBackend::with_window();
        backend
            .queued_errors
            .push_back(ClientError::protocol(Some(ErrorCode::HumanBusy), "grab"));
        backend
            .queued_errors
            .push_back(ClientError::protocol(Some(ErrorCode::HumanBusy), "grab"));
        let mut session = AgentSession::new(backend);

        let clicked = session.click(
            "notes",
            None,
            Some((400.0, 300.0)),
            CoordSpace::Screenshot,
            MouseButton::Left,
            1,
        );
        assert!(clicked.ok);
        assert_eq!(session.backend.sleeps.len(), 2);
        assert_eq!(
            session.backend.clicks[0],
            ("w-1".into(), 200.0, 150.0, MouseButton::Left, 1)
        );

        session
            .backend
            .queued_errors
            .push_back(ClientError::protocol(Some(ErrorCode::Locked), "locked"));
        let locked = session.press_key("w-1", "Ctrl+S");
        assert!(!locked.ok && locked.code == Some(ErrorCode::Locked));
        assert_eq!(session.backend.sleeps.len(), 2);

        for _ in 0..4 {
            session
                .backend
                .queued_errors
                .push_back(ClientError::protocol(Some(ErrorCode::HumanBusy), "busy"));
        }
        let exhausted = session.press_key("w-1", "Return");
        assert!(!exhausted.ok && exhausted.code == Some(ErrorCode::HumanBusy));
        assert_eq!(session.backend.sleeps.len(), 5);
    }
}
