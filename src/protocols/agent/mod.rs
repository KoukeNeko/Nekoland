//! Compositor-native background agent control, observation, authorization, and visual feedback.

mod atspi;
mod auth;
mod capture;
mod inject;
mod keymap;
mod overlay;
mod policy;
mod socket;

use std::{
    collections::HashMap,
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
    auth::{AuthCheck, AuthDecision, PeerInfo},
    capture::{CompletedCapture, PendingCapture},
    overlay::TargetVisual,
    policy::{Connection, Grant, Ticket},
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

#[derive(Default)]
pub struct AgentState {
    pub paused: bool,
    stopped: bool,
    pub(crate) hovered: Option<(ClientId, WlSurface)>,
    pending_captures: Vec<PendingCapture>,
    pub(crate) visuals: Vec<TargetVisual>,
    active_windows: Vec<(Window, Instant)>,
    clients: HashMap<u64, Connection>,
    next_session: u64,
    jobs: Option<std::sync::mpsc::SyncSender<atspi::Job>>,
    pub(crate) auth_tx: Option<Sender<AuthDecision>>,
    capture_tx: Option<Sender<CompletedCapture>>,
    pub(crate) seat_keymap: Option<KeymapFile>,
}

impl AgentState {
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
            if self
                .hovered
                .as_ref()
                .is_some_and(|(_, surf)| surf == target_surface)
            {
                self.hovered = None;
            }
        }
        self.visuals.retain(|v| v.window != *window);
        self.active_windows.retain(|(w, _)| w != window);
        self.clients
            .retain(|_, c| c.grant.as_ref().is_none_or(|g| g.window != *window));
    }

    pub(crate) fn is_busy(&self) -> bool {
        self.clients.values().any(|c| c.grant.is_some())
    }

    pub(crate) fn island_users(&self) -> Vec<User> {
        let mut rows = Vec::new();
        for (id, c) in &self.clients {
            let Some(g) = &c.grant else {
                continue;
            };
            let status = if self.paused {
                "暫停"
            } else if g.last_seen.elapsed() < SESSION_TTL {
                "操作中"
            } else {
                "已授權"
            };
            let r = g.rights;
            let rights = [
                (r.inspect, "讀"),
                (r.invoke, "按"),
                (r.edit, "寫"),
                (r.capture, "圖"),
                (r.input, "鍵鼠"),
            ]
            .into_iter()
            .filter_map(|(yes, t)| yes.then_some(t))
            .collect::<Vec<_>>()
            .join("·");
            rows.push(User {
                pid: None,
                name: format!(
                    "{status} {rights} {} → {}",
                    c.peer.name,
                    window_names(&g.window).0
                ),
                ids: vec![id.to_string()],
                uses: InUse {
                    agent: true,
                    ..InUse::default()
                },
            });
        }
        rows.sort_by(|a, b| a.ids.cmp(&b.ids));
        if !rows.is_empty() {
            rows.push(User {
                pid: None,
                name: "全部停止".into(),
                ids: vec![],
                uses: InUse {
                    agent: true,
                    ..InUse::default()
                },
            });
        }
        rows
    }

    pub(crate) fn grant_window(&self, id: u64) -> Option<&Window> {
        Some(&self.clients.get(&id)?.grant.as_ref()?.window)
    }
}

impl Nekoland {
    pub(crate) fn revoke_agent(&mut self, id: u64) {
        self.agent.clients.remove(&id);
        self.agent.pending_captures.retain(|p| p.ticket.session != id);
        self.agent_clear_hover();
        self.restore_agent_activations();
    }

    fn current_window(&self, id: u64) -> Result<WindowInfo, ErrorCode> {
        if self.is_locked() {
            return Err(ErrorCode::Locked);
        }
        if self.agent.paused {
            return Err(ErrorCode::Paused);
        }
        let c = self.agent.clients.get(&id).ok_or(ErrorCode::Revoked)?;
        let g = c.grant.as_ref().ok_or(ErrorCode::Denied)?;
        if g.expires <= Instant::now()
            || !g.window.alive()
            || auth::check_policy(&self.config.agent_clients, &c.peer.name) == AuthCheck::Deny
            || self.foreign_toplevels.window_by_id(&g.id) != Some(&g.window)
        {
            return Err(ErrorCode::Revoked);
        }
        let all = self.agent_window_list();
        let mut w = all
            .iter()
            .find(|w| w.id == g.id)
            .ok_or(ErrorCode::WindowNotFound)?
            .clone();
        if c.target
            .as_ref()
            .is_some_and(|(pid, title, app)| *pid != w.pid || *title != w.title || *app != w.app_id)
        {
            return Err(ErrorCode::StaleRef);
        }
        if policy::sensitive(&w) {
            return Err(ErrorCode::Sensitive);
        }
        if all
            .iter()
            .any(|other| other.id != w.id && other.pid == w.pid && other.title == w.title)
        {
            return Err(ErrorCode::AmbiguousTarget);
        }
        w.rights = g.rights;
        Ok(w)
    }

    fn dispatch(&mut self, t: Ticket, request: AgentRequest) -> Result<Option<AgentResponse>, ErrorCode> {
        use AgentRequest as Op;
        let id = t.session;
        let client = self.agent.clients.get(&id).ok_or(ErrorCode::Revoked)?;
        if t.seq == 1 {
            return if matches!(request, Op::Hello { version: 2 }) {
                Ok(Some(AgentResponse::ack(None)))
            } else {
                Err(ErrorCode::Unsupported)
            };
        }
        if self.is_locked() {
            return Err(ErrorCode::Locked);
        }
        if auth::check_policy(&self.config.agent_clients, &client.peer.name) == AuthCheck::Deny {
            return Err(ErrorCode::Denied);
        }
        let ack = Ok(Some(AgentResponse::ack(None)));
        match request {
            Op::Status => {
                return Ok(Some(AgentResponse::ok(AgentPayload::Status(self.agent_status()))));
            }
            Op::Stop => {
                self.stop_except(Some(id));
                return ack;
            }
            Op::Pause => {
                if self.agent.stopped {
                    return Err(ErrorCode::Revoked);
                }
                self.pause_except(Some(id));
                return ack;
            }
            Op::Resume => {
                if self.agent.stopped {
                    return Err(ErrorCode::Revoked);
                }
                self.resume_agent();
                return ack;
            }
            _ => {}
        }
        if self.agent.paused {
            return Err(ErrorCode::Paused);
        }
        if matches!(request, Op::ListWindows) && client.grant.is_none() {
            self.choose_window(id, client.peer.name.clone())?;
            return Ok(None);
        }
        let window = self.current_window(id)?;
        if matches!(request, Op::ListWindows) {
            return Ok(Some(AgentResponse::ok(AgentPayload::Windows {
                windows: vec![window],
            })));
        }
        policy::access(&window.id, window.rights, &request)?;
        let client = self.agent.clients.get_mut(&id).ok_or(ErrorCode::Revoked)?;
        let grant = client.grant.as_mut().ok_or(ErrorCode::Revoked)?;
        let mut deadline = grant.expires.min(Instant::now() + Duration::from_secs(2));
        client.target = Some((window.pid, window.title.clone(), window.app_id.clone()));
        let reference = match &request {
            Op::Invoke { ref_id, .. } | Op::Edit { ref_id, .. } => {
                let snapshot = grant.snapshot.as_ref().ok_or(ErrorCode::StaleRef)?;
                deadline = deadline.min(snapshot.expires);
                Some(snapshot.lookup(ref_id)?)
            }
            _ => None,
        };
        // get_window_state may fetch an image immediately after Inspect.
        if !matches!(request, Op::Screenshot { .. }) {
            grant.snapshot = None;
        }
        grant.last_seen = Instant::now();
        client.permit = atspi::Permit::default();
        let job = atspi::Job {
            ticket: t,
            window,
            request,
            deadline,
            reference,
            permit: client.permit.clone(),
            submit_target: client.submitting.clone(),
        };
        self.agent
            .jobs
            .as_ref()
            .ok_or(ErrorCode::Unavailable)?
            .try_send(job)
            .map_err(|_| ErrorCode::HumanBusy)?;
        Ok(None)
    }

    fn choose_window(&mut self, id: u64, name: String) -> Result<(), ErrorCode> {
        if self.agent.clients.values().any(|c| c.prompting) {
            return Err(ErrorCode::HumanBusy);
        }
        let all = self.agent_window_list();
        let choices: Vec<_> = all
            .iter()
            .filter(|w| {
                !policy::sensitive(w)
                    && !all
                        .iter()
                        .any(|other| other.id != w.id && other.pid == w.pid && other.title == w.title)
            })
            .map(|w| {
                (
                    w.id.clone(),
                    format!(
                        "桌面 {} · {} · {} · {}",
                        w.workspace + 1,
                        w.pid.unwrap_or_default(),
                        w.app_id,
                        w.title
                    )
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(100)
                    .collect(),
                )
            })
            .collect();
        if choices.is_empty() {
            return Err(ErrorCode::WindowNotFound);
        }
        let tx = self.agent.auth_tx.clone().ok_or(ErrorCode::Unavailable)?;
        let client = self.agent.clients.get_mut(&id).ok_or(ErrorCode::Revoked)?;
        client.permit = atspi::Permit::default();
        auth::prompt(id, name, client.permit.clone(), choices, tx).map_err(|_| ErrorCode::Unavailable)?;
        self.agent.clients.get_mut(&id).unwrap().prompting = true;
        Ok(())
    }

    fn decided(&mut self, decision: AuthDecision) {
        let id = decision.id;
        let Some(c) = self.agent.clients.get(&id).filter(|c| c.prompting) else {
            return;
        };
        let ticket = Ticket {
            session: id,
            seq: c.seq,
        };
        let choice = decision.choice.and_then(|(key, rights)| {
            let window = self.resolve_window(&key).ok()?;
            if rights == Default::default() || self.is_locked() || self.agent.paused {
                return None;
            }
            Some(Grant {
                window,
                id: key,
                rights,
                expires: Instant::now() + policy::TTL,
                snapshot: None,
                last_seen: Instant::now(),
            })
        });
        let c = self.agent.clients.get_mut(&id).unwrap();
        c.prompting = false;
        c.grant = choice;
        let result = self
            .current_window(id)
            .map(|w| AgentResponse::ok(AgentPayload::Windows { windows: vec![w] }));
        if result.is_err() {
            self.agent.clients.get_mut(&id).unwrap().grant = None;
        } else {
            self.agent.stopped = false;
        }
        self.respond(ticket, result);
    }

    fn worker_event(&mut self, event: atspi::Event) {
        use atspi::{Delivery, Event};
        let (t, result) = match event {
            Event::Prepare(ticket, tx) => {
                let _ = tx.send(self.live(ticket) && self.current_window(ticket.session).is_ok());
                return;
            }
            Event::Done(t, r) => (t, r),
        };
        if !self.live(t) {
            return;
        }
        let id = t.session;
        let result = self.current_window(id).and_then(|w| result.map(|d| (w, d)));
        let submitted = self.agent.clients[&id].submitting.is_some();
        let response = match result {
            Err(e) if submitted => Ok(AgentResponse::err(e, "text edited; Enter not sent")),
            Err(e) => Err(e),
            Ok((_, Delivery::Outline(reply, snapshot))) => {
                if let Some(g) = self.agent.clients.get_mut(&id).and_then(|c| c.grant.as_mut()) {
                    g.snapshot = Some(snapshot);
                }
                Ok(reply)
            }
            Ok((w, Delivery::Action { submit })) => {
                let c = &self.agent.clients[&id];
                let peer = c.peer.clone();
                let window = c.grant.as_ref().unwrap().window.clone();
                self.agent_record_activity(&window, &peer.name);
                if submit.is_some() {
                    self.agent.clients.get_mut(&id).unwrap().submitting = submit;
                    let req = AgentRequest::KeyPress {
                        window_id: w.id,
                        combo: "Return".into(),
                    };
                    if let Err(e) = self.dispatch(t, req) {
                        self.reply(t, AgentResponse::err(e, "text edited; Enter not sent"));
                    }
                    return;
                }
                Ok(AgentResponse::ack(None))
            }
            Ok((_, Delivery::Raw(AgentRequest::Screenshot { window_id, .. }))) => {
                let window = self.agent.grant_window(id).unwrap().clone();
                self.queue_agent_capture(window_id, window, false, t);
                return;
            }
            Ok((_, Delivery::Raw(op))) => {
                let peer = self.agent.clients[&id].peer.clone();
                let mut response = self.run_authorized_action(&peer, op);
                if submitted && !response.ok {
                    response.error = Some("text edited; Enter not sent".into());
                }
                Ok(response)
            }
        };
        self.respond(t, response);
    }

    fn run_authorized_action(&mut self, peer: &PeerInfo, request: AgentRequest) -> AgentResponse {
        match request {
            AgentRequest::PointerMove {
                window_id,
                x,
                y,
                hold_hover,
            } => self.on_window_action(&window_id, |s, w| {
                s.agent_pointer_move(w, x, y, hold_hover, &peer.name)
            }),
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
            } => self.on_window_action(&window_id, |s, w| {
                s.agent_pointer_scroll(w, x, y, dx, dy, &peer.name)
            }),
            AgentRequest::KeyPress { window_id, combo } => {
                self.on_window_action(&window_id, |s, w| s.agent_key_press(w, &combo, &peer.name))
            }
            AgentRequest::TypeText { window_id, text } => {
                self.on_window_action(&window_id, |s, w| s.agent_type_text(w, &text, &peer.name))
            }
            _ => AgentResponse::err(ErrorCode::InvalidRequest, "expected input"),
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

    pub(crate) fn agent_status(&self) -> AgentStatus {
        AgentStatus {
            paused: self.agent.paused || self.agent.stopped,
            locked: self.is_locked(),
            active_sessions: self.agent.clients.values().filter(|c| c.grant.is_some()).count(),
            active_window_id: None,
            active_window_title: None,
            visual_overlay: self.config.agent_visual_overlay,
        }
    }

    pub(crate) fn pause_agent(&mut self) {
        self.pause_except(None);
    }
    fn pause_except(&mut self, keep: Option<u64>) {
        // A partially written reply cannot be retracted. Terminate its stream and
        // discard pending prompts and in-flight jobs before allowing any resume.
        self.agent.clients.retain(|id, c| !c.busy || Some(*id) == keep);

        self.agent.paused = true;
        self.agent.pending_captures.clear();
        for c in self.agent.clients.values_mut() {
            c.permit.cancel();
            if let Some(g) = &mut c.grant {
                g.snapshot = None;
            }
        }
        self.agent_clear_hover();
        self.restore_agent_activations();
    }

    pub(crate) fn resume_agent(&mut self) {
        if !self.is_locked() {
            self.agent.paused = false;
        }
    }

    pub(crate) fn stop_agent(&mut self) {
        self.stop_except(None);
    }

    fn stop_except(&mut self, keep: Option<u64>) {
        self.pause_except(keep);
        self.agent.clients.retain(|id, c| {
            c.grant = None;
            Some(*id) == keep
        });
        self.agent.visuals.clear();
        self.agent.stopped = true;
        // No surviving grants. The next list request must open a fresh chooser.
        self.agent.paused = false;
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
            self.agent
                .visuals
                .push(TargetVisual::new(window.clone(), center, label));
        }
        if let Some(redraw) = &self.redraw {
            redraw.ping();
        }
    }

    /// Periodic maintenance called during `prepare_frame`.
    pub(crate) fn tick_agent(&mut self) {
        let now = Instant::now();
        self.agent.clients.retain(|_, c| {
            if (c.busy || c.grant.is_none()) && c.since.elapsed() >= Duration::from_secs(90) {
                return false;
            }
            c.grant.as_ref().is_none_or(|g| {
                g.window.alive()
                    && g.expires > now
                    && auth::check_policy(&self.config.agent_clients, &c.peer.name) != AuthCheck::Deny
            })
        });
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
                let geom = self
                    .space
                    .element_geometry(window)
                    .unwrap_or_else(|| window.geometry());
                let is_min = self.minimized.iter().any(|(w, _)| w == window);
                let ws = self.workspaces.index_of(window).unwrap_or(active_ws);
                let occluded = is_min || ws != active_ws || self.is_window_occluded(&on_screen, window, geom);
                Some(WindowInfo {
                    rights: Default::default(),
                    id,
                    app_id,
                    title,
                    pid: self.window_pid(window),
                    backend: if window.x11_surface().is_some() {
                        "x11"
                    } else {
                        "wayland"
                    }
                    .into(),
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
