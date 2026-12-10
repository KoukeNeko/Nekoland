//! Compositor-native background agent control, observation, authorization, and visual feedback.

mod auth;
mod capture;
mod inject;
mod keymap;
mod overlay;
mod socket;

use std::{
    collections::HashMap,
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};

use common::agent::{AgentPayload, AgentRequest, AgentResponse, AgentStatus, ErrorCode, WindowInfo};
use smithay::{
    desktop::Window,
    input::keyboard::{KeyboardHandle, KeymapFile},
    reexports::{
        calloop::channel::Sender,
        wayland_server::{backend::ClientId, protocol::wl_surface::WlSurface},
    },
    utils::{IsAlive, Logical, Point},
    wayland::seat::WaylandFocus,
};

use self::{
    auth::{AuthCheck, AuthDecision, PeerInfo, PendingAuth},
    capture::{CompletedCapture, PendingCapture},
    overlay::TargetVisual,
};
use crate::{
    privacy::{InUse, User},
    windows::{is_managed, key_focus_of, window_names},
    Nekoland,
};

pub use socket::listen;

/// How long a background-agent session stays listed as active after its last call.
const SESSION_TTL: Duration = Duration::from_secs(5);
/// How long a background window retains `Activated` state after the last agent input.
const TARGET_ACTIVATION_TTL: Duration = Duration::from_secs(4);

#[derive(Clone)]
struct ActiveSession {
    pid: i32,
    name: String,
    window: Option<Window>,
    last_seen: Instant,
}

#[derive(Default)]
pub struct AgentState {
    pub paused: bool,
    pub(crate) hovered: Option<(ClientId, WlSurface)>,
    pub(crate) pending_captures: Vec<PendingCapture>,
    pub(crate) visuals: Vec<TargetVisual>,
    active_windows: Vec<(Window, Instant)>,
    sessions: HashMap<String, ActiveSession>,
    auth_pending: HashMap<String, Vec<PendingAuth>>,
    pub(crate) auth_tx: Option<Sender<AuthDecision>>,
    pub(crate) capture_tx: Option<Sender<CompletedCapture>>,
    pub(crate) seat_keymap: Option<KeymapFile>,
}

impl AgentState {
    pub(crate) fn drain_pending_auth(&mut self, name: &str) -> Vec<PendingAuth> {
        self.auth_pending.remove(name).unwrap_or_default()
    }

    pub(crate) fn visual_for(&self, window: &Window) -> Option<&TargetVisual> {
        self.visuals.iter().find(|v| v.window == *window)
    }

    pub(crate) fn is_window_active(&self, window: &Window) -> bool {
        !self.paused
            && self
                .active_windows
                .iter()
                .any(|(w, at)| w == window && at.elapsed() < TARGET_ACTIVATION_TTL)
    }

    pub(crate) fn is_target_activated(&self, window: &Window) -> bool {
        self.is_window_active(window)
    }

    pub(crate) fn mark_window_active(&mut self, window: &Window) {
        if let Some((_, at)) = self.active_windows.iter_mut().find(|(w, _)| w == window) {
            *at = Instant::now();
        } else {
            self.active_windows.push((window.clone(), Instant::now()));
        }
    }

    pub(crate) fn invalidate_keymap(&mut self) {
        self.seat_keymap = None;
    }

    pub(crate) fn forget_window(&mut self, window: &Window) {
        if let Some(target_surface) = window.wl_surface().as_deref() {
            if self.hovered.as_ref().is_some_and(|(_, surf)| surf == target_surface) {
                self.hovered = None;
            }
        }
        self.visuals.retain(|v| v.window != *window);
        self.active_windows.retain(|(w, _)| w != window);
        for session in self.sessions.values_mut() {
            if session.window.as_ref() == Some(window) {
                session.window = None;
            }
        }
    }

    /// Active agent sessions shown in the Privacy Island capsule/panel.
    pub(crate) fn is_busy(&self) -> bool {
        !self.paused && !self.sessions.is_empty()
    }

    pub(crate) fn island_users(&self) -> Vec<User> {
        if self.paused {
            return Vec::new();
        }
        self.sessions
            .values()
            .map(|s| User {
                pid: (s.pid > 0).then_some(s.pid),
                name: s.name.clone(),
                ids: vec![s.name.clone()],
                uses: InUse {
                    agent: true,
                    ..InUse::default()
                },
            })
            .collect()
    }

    pub(crate) fn target_window_for_pid(&self, pid: Option<i32>, name: &str) -> Option<&Window> {
        self.sessions
            .values()
            .find(|s| (pid.is_some() && Some(s.pid) == pid) || s.name == name)
            .and_then(|s| s.window.as_ref())
    }
}

impl Nekoland {
    /// Handles an incoming JSON request on the background-agent socket.
    pub(crate) fn handle_agent_request(&mut self, peer: PeerInfo, request: AgentRequest, stream: UnixStream) {
        if self.is_locked() {
            let resp = AgentResponse::err(ErrorCode::Locked, "session is locked");
            self.reply_agent_json(stream, &resp, "agent-locked");
            return;
        }
        let policy = auth::check_policy(&self.config.agent_clients, &peer.name);
        if matches!(policy, AuthCheck::Deny) {
            let resp = AgentResponse::err(
                ErrorCode::Denied,
                format!("background agent access denied for {}", peer.name),
            );
            self.reply_agent_json(stream, &resp, "agent-denied");
            return;
        }
        match &request {
            AgentRequest::Status => {
                let status = self.agent_status();
                self.reply_agent_json(stream, &AgentResponse::ok(AgentPayload::Status(status)), "agent-status");
                return;
            }
            AgentRequest::Pause => {
                self.pause_agent();
                self.reply_agent_json(stream, &AgentResponse::ack(Some("paused".into())), "agent-pause");
                return;
            }
            AgentRequest::Stop => {
                self.stop_agent();
                self.reply_agent_json(stream, &AgentResponse::ack(Some("stopped".into())), "agent-stop");
                return;
            }
            _ => {}
        }

        match policy {
            AuthCheck::Allow => self.dispatch_authorized_agent(&peer, request, stream),
            AuthCheck::Deny => unreachable!(),
            AuthCheck::Prompt => {
                let tx = self.agent.auth_tx.clone();
                auth::enqueue_pending(&mut self.agent.auth_pending, tx.as_ref(), peer, request, stream);
            }
        }
    }

    pub(crate) fn dispatch_authorized_agent(&mut self, peer: &PeerInfo, request: AgentRequest, stream: UnixStream) {
        if self.is_locked() {
            let resp = AgentResponse::err(ErrorCode::Locked, "session is locked");
            self.reply_agent_json(stream, &resp, "agent-locked");
            return;
        }
        if matches!(request, AgentRequest::Resume) {
            self.resume_agent();
            self.reply_agent_json(stream, &AgentResponse::ack(Some("resumed".into())), "agent-resume");
            return;
        }
        if self.agent.paused {
            let resp = AgentResponse::err(ErrorCode::Paused, "background agent control is paused");
            self.reply_agent_json(stream, &resp, "agent-paused");
            return;
        }

        let target_window = self.request_window(&request);
        self.record_session(peer, target_window);

        if let AgentRequest::Screenshot {
            window_id,
            include_popups,
        } = request
        {
            match self.resolve_window(&window_id) {
                Ok(window) => self.queue_agent_capture(window_id, window, include_popups, stream),
                Err((code, msg)) => self.reply_agent_json(stream, &AgentResponse::err(code, msg), "agent-shot-missing"),
            }
            return;
        }

        let response = self.run_authorized_action(peer, request);
        self.reply_agent_json(stream, &response, "agent-action");
    }

    fn run_authorized_action(&mut self, peer: &PeerInfo, request: AgentRequest) -> AgentResponse {
        match request {
            AgentRequest::ListWindows => AgentResponse::ok(AgentPayload::Windows {
                windows: self.agent_window_list(),
            }),
            AgentRequest::PointerMove {
                window_id,
                x,
                y,
                hold_hover,
            } => self.on_window_action(&window_id, |s, w| s.agent_pointer_move(w, x, y, hold_hover, &peer.name)),
            AgentRequest::PointerClick {
                window_id,
                x,
                y,
                button,
                count,
            } => self.on_window_action(&window_id, |s, w| {
                s.agent_pointer_click(w, x, y, button, count, &peer.name)
            }),
            AgentRequest::PointerDrag {
                window_id,
                from_x,
                from_y,
                to_x,
                to_y,
                button,
                steps,
            } => self.on_window_action(&window_id, |s, w| {
                s.agent_pointer_drag(w, (from_x, from_y), (to_x, to_y), button, steps, &peer.name)
            }),
            AgentRequest::PointerScroll {
                window_id,
                x,
                y,
                dx,
                dy,
            } => self.on_window_action(&window_id, |s, w| s.agent_pointer_scroll(w, x, y, dx, dy, &peer.name)),
            AgentRequest::KeyPress { window_id, combo } => {
                self.on_window_action(&window_id, |s, w| s.agent_key_press(w, &combo, &peer.name))
            }
            AgentRequest::TypeText { window_id, text } => {
                self.on_window_action(&window_id, |s, w| s.agent_type_text(w, &text, &peer.name))
            }
            AgentRequest::Status
            | AgentRequest::Pause
            | AgentRequest::Resume
            | AgentRequest::Stop
            | AgentRequest::Screenshot { .. } => AgentResponse::ack(None),
        }
    }

    fn on_window_action(
        &mut self,
        window_id: &str,
        f: impl FnOnce(&mut Self, &Window) -> Result<(), (ErrorCode, String)>,
    ) -> AgentResponse {
        let window = match self.resolve_window(window_id) {
            Ok(w) => w,
            Err((code, msg)) => return AgentResponse::err(code, msg),
        };
        match f(self, &window) {
            Ok(()) => AgentResponse::ack(None),
            Err((code, msg)) => AgentResponse::err(code, msg),
        }
    }

    fn resolve_window(&self, window_id: &str) -> Result<Window, (ErrorCode, String)> {
        self.foreign_toplevels
            .window_by_id(window_id)
            .cloned()
            .filter(IsAlive::alive)
            .ok_or_else(|| (ErrorCode::WindowNotFound, format!("unknown window: {window_id}")))
    }

    fn request_window(&self, request: &AgentRequest) -> Option<Window> {
        let id = match request {
            AgentRequest::Screenshot { window_id, .. }
            | AgentRequest::PointerMove { window_id, .. }
            | AgentRequest::PointerClick { window_id, .. }
            | AgentRequest::PointerDrag { window_id, .. }
            | AgentRequest::PointerScroll { window_id, .. }
            | AgentRequest::KeyPress { window_id, .. }
            | AgentRequest::TypeText { window_id, .. } => window_id,
            _ => return None,
        };
        self.foreign_toplevels.window_by_id(id).cloned()
    }

    fn record_session(&mut self, peer: &PeerInfo, window: Option<Window>) {
        let entry = self
            .agent
            .sessions
            .entry(peer.name.clone())
            .or_insert_with(|| ActiveSession {
                pid: peer.pid,
                name: peer.name.clone(),
                window: None,
                last_seen: Instant::now(),
            });
        entry.pid = peer.pid;
        entry.last_seen = Instant::now();
        if window.is_some() {
            entry.window = window;
        }
    }

    pub(crate) fn agent_status(&self) -> AgentStatus {
        let latest = self.agent.sessions.values().max_by_key(|s| s.last_seen);
        let active_window = latest.and_then(|s| s.window.clone()).filter(IsAlive::alive);
        AgentStatus {
            paused: self.agent.paused,
            locked: self.is_locked(),
            active_sessions: self.agent.sessions.len(),
            active_window_id: active_window.as_ref().and_then(|w| self.foreign_toplevels.identifier(w)),
            active_window_title: active_window.as_ref().map(|w| window_names(w).0),
            visual_overlay: self.config.agent_visual_overlay,
        }
    }

    pub(crate) fn pause_agent(&mut self) {
        self.agent.paused = true;
        self.agent_clear_hover();
        self.restore_agent_activations();
    }

    pub(crate) fn resume_agent(&mut self) {
        self.agent.paused = false;
    }

    pub(crate) fn stop_agent(&mut self) {
        self.agent.paused = true;
        self.agent_clear_hover();
        self.agent.sessions.clear();
        self.agent.visuals.clear();
        self.restore_agent_activations();
    }

    pub(crate) fn agent_activate_window(&mut self, window: &Window) {
        self.agent.mark_window_active(window);
        if let Some(toplevel) = window.toplevel() {
            window.set_activated(true);
            toplevel.send_pending_configure();
        }
    }

    fn restore_agent_activations(&mut self) {
        let human_focus = self.seat.get_keyboard().and_then(|k| k.current_focus());
        for (window, _) in std::mem::take(&mut self.agent.active_windows) {
            if window.alive() {
                let keep = human_focus.as_ref() == Some(&key_focus_of(&window));
                window.set_activated(keep);
                if let Some(toplevel) = window.toplevel() {
                    toplevel.send_pending_configure();
                }
            }
        }
    }

    pub(crate) fn ensure_agent_seat_keymap(&mut self, keyboard: &KeyboardHandle<Self>) {
        if self.agent.seat_keymap.is_none() {
            self.agent.seat_keymap = Some(keymap::capture_seat_keymap(keyboard, self));
        }
    }

    pub(crate) fn agent_record_pointer(
        &mut self,
        window: &Window,
        local: Point<f64, Logical>,
        clicked: bool,
        label: &str,
    ) {
        self.agent_record_activity(window, label);
        if let Some(visual) = self.agent.visuals.iter_mut().find(|v| v.window == *window) {
            visual.cursor_local = local;
            visual.label = label.to_string();
            visual.last_action = Instant::now();
            if clicked {
                visual.click_at = Some((local, Instant::now()));
            }
        } else {
            let mut visual = TargetVisual::new(window.clone(), local, label);
            if clicked {
                visual.click_at = Some((local, Instant::now()));
            }
            self.agent.visuals.push(visual);
        }
        if let Some(redraw) = &self.redraw {
            redraw.ping();
        }
    }

    pub(crate) fn agent_record_activity(&mut self, window: &Window, label: &str) {
        self.agent.mark_window_active(window);
        if let Some(visual) = self.agent.visuals.iter_mut().find(|v| v.window == *window) {
            visual.label = label.to_string();
            visual.last_action = Instant::now();
        } else {
            let geom = window.geometry();
            let center = Point::from((f64::from(geom.size.w) / 2.0, f64::from(geom.size.h) / 2.0));
            self.agent.visuals.push(TargetVisual::new(window.clone(), center, label));
        }
        if let Some(redraw) = &self.redraw {
            redraw.ping();
        }
    }

    /// Periodic maintenance called during `prepare_frame`.
    pub(crate) fn tick_agent(&mut self) {
        self.agent.sessions.retain(|_, s| s.last_seen.elapsed() < SESSION_TTL);
        let human_focus = self.seat.get_keyboard().and_then(|k| k.current_focus());
        let mut expired = Vec::new();
        self.agent.active_windows.retain(|(window, at)| {
            let alive = window.alive() && at.elapsed() < TARGET_ACTIVATION_TTL;
            if !alive {
                expired.push(window.clone());
            }
            alive
        });
        for window in expired {
            if window.alive() && human_focus.as_ref() != Some(&key_focus_of(&window)) {
                window.set_activated(false);
                if let Some(toplevel) = window.toplevel() {
                    toplevel.send_pending_configure();
                }
            }
        }
        self.refresh_agent_visuals();
    }

    fn agent_window_list(&self) -> Vec<WindowInfo> {
        let scale = self.display_scale();
        let focused = self.focused_window();
        let active_ws = self.workspaces.active;
        let on_screen: Vec<_> = self.space.elements().filter(|w| is_managed(w)).cloned().collect();

        self.all_windows()
            .filter(|w| w.alive() && is_managed(w))
            .filter_map(|window| {
                let id = self.foreign_toplevels.identifier(window)?;
                let (title, app_id) = window_names(window);
                let geom = self.space.element_geometry(window).unwrap_or_else(|| window.geometry());
                let is_min = self.minimized.iter().any(|(w, _)| w == window);
                let ws = self.workspaces.index_of(window).unwrap_or(active_ws);
                let occluded = is_min || ws != active_ws || self.is_window_occluded(&on_screen, window, geom);
                Some(WindowInfo {
                    id,
                    app_id,
                    title,
                    pid: self.window_pid(window),
                    backend: if window.x11_surface().is_some() { "x11" } else { "wayland" }.into(),
                    x: geom.loc.x,
                    y: geom.loc.y,
                    width: geom.size.w,
                    height: geom.size.h,
                    scale,
                    workspace: ws,
                    active_workspace: ws == active_ws && !is_min,
                    focused_by_human: focused.as_ref() == Some(window),
                    minimized: is_min,
                    occluded,
                })
            })
            .collect()
    }

    fn is_window_occluded(
        &self,
        stack: &[Window],
        target: &Window,
        rect: smithay::utils::Rectangle<i32, Logical>,
    ) -> bool {
        if rect.is_empty() {
            return true;
        }
        let Some(pos) = stack.iter().position(|w| w == target) else {
            return true;
        };
        stack[pos + 1..].iter().any(|above| {
            self.space
                .element_geometry(above)
                .is_some_and(|above_rect| above_rect.overlaps(rect))
        })
    }
}
