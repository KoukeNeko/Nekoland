//! 4-rung background-first execution ladder: AT-SPI2 -> compositor injection -> bounded retry -> refusal.

use std::{collections::HashMap, time::Duration};

use common::agent::{AgentStatus, ErrorCode, MouseButton, ScreenshotResult, WindowInfo};
use serde::{Deserialize, Serialize};

use crate::{
    atspi::{self, AtspiClient, RefMap, RefTarget, UiNode},
    client::{self, AgentClient, ClientError},
};

const MAX_HUMAN_BUSY_RETRIES: usize = 3;
const RETRY_DELAY: Duration = Duration::from_millis(100);
const DEFAULT_MAX_DEPTH: usize = 8;
const DEFAULT_MAX_NODES: usize = 120;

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
    fn pointer_click(&mut self, window_id: &str, x: f64, y: f64, button: MouseButton, count: u8) -> Result<(), ClientError>;
    fn pointer_drag(
        &mut self,
        window_id: &str,
        from: (f64, f64),
        to: (f64, f64),
        button: MouseButton,
        steps: u8,
    ) -> Result<(), ClientError>;
    fn pointer_scroll(&mut self, window_id: &str, x: f64, y: f64, dx: f64, dy: f64) -> Result<(), ClientError>;
    fn key_press(&mut self, window_id: &str, combo: &str) -> Result<(), ClientError>;
    fn type_text(&mut self, window_id: &str, text: &str) -> Result<(), ClientError>;
    fn inspect_atspi(&mut self, window: &WindowInfo, max_depth: usize, max_nodes: usize) -> Option<(Vec<UiNode>, RefMap)>;
    fn atspi_action(&mut self, target: &RefTarget, preferred: &[&str]) -> Option<String>;
    fn atspi_set_text(&mut self, target: &RefTarget, text: &str, replace: bool) -> Option<String>;
    fn sleep(&mut self, duration: Duration);
}

/// Production backend backed by Nekoland's UNIX socket and the AT-SPI2 session bus.
#[derive(Default)]
pub struct LiveBackend {
    client: Option<AgentClient>,
    atspi: AtspiClient,
}

impl LiveBackend {
    fn call_client<T>(&mut self, f: impl FnOnce(&AgentClient) -> Result<T, ClientError>) -> Result<T, ClientError> {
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
    fn pointer_click(&mut self, window_id: &str, x: f64, y: f64, button: MouseButton, count: u8) -> Result<(), ClientError> {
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
    fn pointer_scroll(&mut self, window_id: &str, x: f64, y: f64, dx: f64, dy: f64) -> Result<(), ClientError> {
        self.call_client(|c| c.pointer_scroll(window_id, x, y, dx, dy))
    }
    fn key_press(&mut self, window_id: &str, combo: &str) -> Result<(), ClientError> {
        self.call_client(|c| c.key_press(window_id, combo))
    }
    fn type_text(&mut self, window_id: &str, text: &str) -> Result<(), ClientError> {
        self.call_client(|c| c.type_text(window_id, text))
    }
    fn inspect_atspi(&mut self, window: &WindowInfo, max_depth: usize, max_nodes: usize) -> Option<(Vec<UiNode>, RefMap)> {
        self.atspi.inspect_window(window, max_depth, max_nodes)
    }
    fn atspi_action(&mut self, target: &RefTarget, preferred: &[&str]) -> Option<String> {
        self.atspi.do_action(target, preferred)
    }
    fn atspi_set_text(&mut self, target: &RefTarget, text: &str, replace: bool) -> Option<String> {
        self.atspi.set_or_insert_text(target, text, replace)
    }
    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

/// Stateful session caching element `e1..eN` refs and display scale per window.
pub struct AgentSession<B: AgentBackend> {
    pub backend: B,
    refs_by_window: HashMap<String, RefMap>,
    scale_by_window: HashMap<String, f64>,
}

impl<B: AgentBackend> AgentSession<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            refs_by_window: HashMap::new(),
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
        include_screenshot: bool,
        include_popups: bool,
        max_depth: Option<usize>,
    ) -> Result<WindowStateView, ClientError> {
        let window = self.resolve_window(selector)?;
        let depth = max_depth.unwrap_or(DEFAULT_MAX_DEPTH);
        let (nodes, refs) = self
            .backend
            .inspect_atspi(&window, depth, DEFAULT_MAX_NODES)
            .unwrap_or_default();
        let ref_count = refs.len();
        self.refs_by_window.insert(window.id.clone(), refs);
        let outline = atspi::format_outline(&window, &nodes);
        let screenshot = if include_screenshot {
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
        if let Some(ref_name) = ref_id {
            let target = match self.cached_ref(&window.id, ref_name) {
                Ok(t) => t,
                Err(err) => return refusal(&window.id, "lookup_ref", err),
            };
            if button == MouseButton::Left && count <= 1 {
                if let Some(action) = self.backend.atspi_action(&target, &["click", "press", "activate", "open", "toggle", "select"]) {
                    return ActionOutcome::ok(&window.id, format!("atspi:{action}"), Some(format!("ref={ref_name}")));
                }
            }
            let Some((cx, cy)) = target.rect.filter(|r| r.is_valid()).map(atspi::LocalRect::center) else {
                return refusal(
                    &window.id,
                    "lookup_ref",
                    ClientError::protocol(Some(ErrorCode::InvalidRequest), format!("element {ref_name} has no bounds")),
                );
            };
            return self.retry_compositor(&window.id, "compositor_click", |backend| {
                backend.pointer_click(&window.id, cx, cy, button, count)
            });
        }
        let Some((x, y)) = coords else {
            return refusal(
                &window.id,
                "click",
                ClientError::protocol(Some(ErrorCode::InvalidRequest), "click requires ref_id or x,y coordinates"),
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
        let mut method = "compositor_type";
        if let Some(ref_name) = ref_id {
            let target = match self.cached_ref(&window.id, ref_name) {
                Ok(t) => t,
                Err(err) => return refusal(&window.id, "lookup_ref", err),
            };
            if target.editable {
                if let Some(atspi_method) = self.backend.atspi_set_text(&target, text, replace) {
                    if !submit {
                        return ActionOutcome::ok(&window.id, atspi_method, Some(format!("ref={ref_name}")));
                    }
                    let enter = self.retry_compositor(&window.id, "atspi_text+submit", |b| b.key_press(&window.id, "Return"));
                    return if enter.ok {
                        ActionOutcome::ok(&window.id, format!("{atspi_method}+submit"), Some(format!("ref={ref_name}")))
                    } else {
                        enter
                    };
                }
            }
            if let Some((cx, cy)) = target.rect.filter(|r| r.is_valid()).map(atspi::LocalRect::center) {
                let focus_click = self.retry_compositor(&window.id, "focus_click", |b| {
                    b.pointer_click(&window.id, cx, cy, MouseButton::Left, 1)
                });
                if !focus_click.ok {
                    return focus_click;
                }
                method = "focus_click+compositor_type";
            }
        }
        self.retry_compositor(&window.id, method, |backend| {
            backend.type_text(&window.id, text)?;
            if submit {
                backend.key_press(&window.id, "Return")?;
            }
            Ok(())
        })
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
        self.retry_compositor(&window.id, "compositor_key", |backend| backend.key_press(&window.id, combo))
    }

    fn resolve_point(
        &self,
        window: &WindowInfo,
        ref_id: Option<&str>,
        coords: Option<(f64, f64)>,
        coord_space: CoordSpace,
    ) -> Result<(f64, f64), ClientError> {
        if let Some(ref_name) = ref_id {
            let target = self.cached_ref(&window.id, ref_name)?;
            return target
                .rect
                .filter(|r| r.is_valid())
                .map(atspi::LocalRect::center)
                .ok_or_else(|| {
                    ClientError::protocol(Some(ErrorCode::InvalidRequest), format!("element {ref_name} has no bounds"))
                });
        }
        let (x, y) = coords.ok_or_else(|| {
            ClientError::protocol(Some(ErrorCode::InvalidRequest), "missing ref_id or coordinates")
        })?;
        Ok(self.to_logical(window, x, y, coord_space))
    }

    fn to_logical(&self, window: &WindowInfo, x: f64, y: f64, coord_space: CoordSpace) -> (f64, f64) {
        let scale = self.scale_by_window.get(&window.id).copied().unwrap_or(window.scale);
        coord_space.to_logical(x, y, scale)
    }

    fn cached_ref(&self, window_id: &str, ref_id: &str) -> Result<RefTarget, ClientError> {
        self.refs_by_window
            .get(window_id)
            .and_then(|map| map.get(ref_id))
            .cloned()
            .ok_or_else(|| {
                ClientError::protocol(
                    Some(ErrorCode::InvalidRequest),
                    format!("unknown ref {ref_id:?} on window {window_id}; call state first"),
                )
            })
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
        pub atspi_nodes: Vec<(Vec<UiNode>, RefMap)>,
        pub atspi_action_result: Option<String>,
        pub atspi_text_result: Option<String>,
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
        fn screenshot(&mut self, window_id: &str, _include_popups: bool) -> Result<ScreenshotResult, ClientError> {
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
        fn pointer_move(&mut self, _window_id: &str, _x: f64, _y: f64, _hold_hover: bool) -> Result<(), ClientError> {
            self.next_result()
        }
        fn pointer_click(&mut self, window_id: &str, x: f64, y: f64, button: MouseButton, count: u8) -> Result<(), ClientError> {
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
        fn pointer_scroll(&mut self, _window_id: &str, _x: f64, _y: f64, _dx: f64, _dy: f64) -> Result<(), ClientError> {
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
        fn inspect_atspi(&mut self, _window: &WindowInfo, _max_depth: usize, _max_nodes: usize) -> Option<(Vec<UiNode>, RefMap)> {
            self.atspi_nodes.first().cloned()
        }
        fn atspi_action(&mut self, _target: &RefTarget, _preferred: &[&str]) -> Option<String> {
            self.atspi_action_result.clone()
        }
        fn atspi_set_text(&mut self, _target: &RefTarget, _text: &str, _replace: bool) -> Option<String> {
            self.atspi_text_result.clone()
        }
        fn sleep(&mut self, duration: Duration) {
            self.sleeps.push(duration);
        }
    }

    #[test]
    fn rung1_uses_atspi_before_falling_back_to_compositor_coords() {
        let rect = atspi::LocalRect { x: 100, y: 200, w: 80, h: 40 };
        let node = UiNode {
            ref_id: None,
            depth: 1,
            role: "push button".into(),
            name: "Send".into(),
            rect: Some(rect),
            actions: vec!["click".into()],
            states: Vec::new(),
            interactive: true,
            editable: false,
            bus_name: ":1.1".into(),
            object_path: "/btn".into(),
        };
        let (nodes, refs) = atspi::prune_nodes(vec![node], 20);
        let mut backend = MockBackend::with_window();
        backend.atspi_nodes.push((nodes, refs));
        backend.atspi_action_result = Some("click".into());

        let mut session = AgentSession::new(backend);
        session.get_window_state("w-1", false, false, None).unwrap();

        let first = session.click("w-1", Some("e1"), None, CoordSpace::Logical, MouseButton::Left, 1);
        assert!(first.ok && first.method == "atspi:click");
        assert!(session.backend.clicks.is_empty());

        session.backend.atspi_action_result = None;
        let second = session.click("w-1", Some("e1"), None, CoordSpace::Logical, MouseButton::Left, 1);
        assert!(second.ok && second.method == "compositor_click");
        assert_eq!(session.backend.clicks[0], ("w-1".into(), 140.0, 220.0, MouseButton::Left, 1));
    }

    #[test]
    fn screenshot_coords_scale_down_and_human_busy_retries_while_locked_fails_fast() {
        let mut backend = MockBackend::with_window();
        backend.queued_errors.push_back(ClientError::protocol(Some(ErrorCode::HumanBusy), "grab"));
        backend.queued_errors.push_back(ClientError::protocol(Some(ErrorCode::HumanBusy), "grab"));
        let mut session = AgentSession::new(backend);

        let clicked = session.click("notes", None, Some((400.0, 300.0)), CoordSpace::Screenshot, MouseButton::Left, 1);
        assert!(clicked.ok);
        assert_eq!(session.backend.sleeps.len(), 2);
        assert_eq!(session.backend.clicks[0], ("w-1".into(), 200.0, 150.0, MouseButton::Left, 1));

        session.backend.queued_errors.push_back(ClientError::protocol(Some(ErrorCode::Locked), "locked"));
        let locked = session.press_key("w-1", "Ctrl+S");
        assert!(!locked.ok && locked.code == Some(ErrorCode::Locked));
        assert_eq!(session.backend.sleeps.len(), 2);

        for _ in 0..4 {
            session.backend.queued_errors.push_back(ClientError::protocol(Some(ErrorCode::HumanBusy), "busy"));
        }
        let exhausted = session.press_key("w-1", "Return");
        assert!(!exhausted.ok && exhausted.code == Some(ErrorCode::HumanBusy));
        assert_eq!(session.backend.sleeps.len(), 5);
    }
}
