//! Lazy blocking AT-SPI2 accessibility client for sparse UI inspection and semantic actions.

use std::collections::{HashMap, HashSet};

use super::policy::Ticket;
use common::agent::{AgentPayload, AgentRequest, AgentResponse, ErrorCode, WindowInfo};
use smithay::reexports::calloop::channel::Sender;
use std::{
    sync::{
        atomic::{AtomicU8, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, ErrorCode>;
type Bus = zbus::blocking::Connection;
const LIMIT: usize = 256;
const MAX_DEPTH: usize = 12;
const MAX_BYTES: usize = 64 * 1024;

use zbus::zvariant::{OwnedObjectPath, OwnedValue};

const REGISTRY_DEST: &str = "org.a11y.atspi.Registry";
const REGISTRY_ROOT: &str = "/org/a11y/atspi/accessible/root";
const IFACE_ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const IFACE_COMPONENT: &str = "org.a11y.atspi.Component";
const IFACE_ACTION: &str = "org.a11y.atspi.Action";
const IFACE_TEXT: &str = "org.a11y.atspi.Text";
const IFACE_EDITABLE_TEXT: &str = "org.a11y.atspi.EditableText";
const IFACE_PROPS: &str = "org.freedesktop.DBus.Properties";

const COORD_TYPE_SCREEN: u32 = 0;
const COORD_TYPE_WINDOW: u32 = 1;

// Bit positions in `org.a11y.atspi.StateSet` verified from `atspi_common::State`.
const STATE_CHECKED: u32 = 4;
const STATE_DEFUNCT: u32 = 6;
const STATE_EDITABLE: u32 = 7;
const STATE_ENABLED: u32 = 8;
const STATE_SENSITIVE: u32 = 24;
const ROLE_PASSWORD_TEXT: u32 = 40;
const STATE_EXPANDED: u32 = 10;
const STATE_FOCUSABLE: u32 = 11;
const STATE_FOCUSED: u32 = 12;
const STATE_PRESSED: u32 = 20;
const STATE_SELECTED: u32 = 23;

const STATE_SHOWING: u32 = 25;
const STATE_VISIBLE: u32 = 30;
const STATE_READ_ONLY: u32 = 43;

/// Window-local axis-aligned rectangle in logical compositor pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// D-Bus target cached per interactive element reference (`e1..eN`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefTarget {
    pub ref_id: String,
    pub bus_name: String,
    pub object_path: String,
    pub role: String,
    pub name: String,
    pub rect: Option<LocalRect>,
    pub editable: bool,
}

pub type RefMap = HashMap<String, RefTarget>;

/// Raw or pruned node captured from an accessibility tree walk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UiNode {
    pub ref_id: Option<String>,
    pub depth: usize,
    pub role: String,
    pub name: String,
    pub rect: Option<LocalRect>,
    pub actions: Vec<String>,
    pub states: Vec<&'static str>,
    pub interactive: bool,
    pub editable: bool,
    pub bus_name: String,
    pub object_path: String,
}

/// A job may cross the side-effect boundary once. Cancellation never waits on D-Bus.
#[derive(Clone, Default)]
pub(super) struct Permit(Arc<AtomicU8>);
impl Permit {
    pub fn cancel(&self) {
        let _ = self.0.compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst);
    }
    pub(super) fn check(&self, deadline: Instant) -> Result<()> {
        if self.0.load(Ordering::SeqCst) != 0 {
            Err(ErrorCode::Revoked)
        } else if Instant::now() >= deadline {
            Err(ErrorCode::Unavailable)
        } else {
            Ok(())
        }
    }
    fn commit(&self, deadline: Instant) -> Result<()> {
        self.check(deadline)?;
        self.0
            .compare_exchange(0, 2, Ordering::SeqCst, Ordering::SeqCst)
            .map(|_| ())
            .map_err(|_| ErrorCode::Revoked)
    }
}

pub(super) struct Snapshot {
    pub expires: Instant,
    pub refs: RefMap,
    frame: (String, String),
}
pub(super) struct Job {
    pub ticket: Ticket,
    pub deadline: Instant,
    pub window: WindowInfo,
    pub request: AgentRequest,
    pub permit: Permit,
    pub reference: Option<(RefTarget, (String, String))>,
    pub submit_target: Option<(String, String)>,
}
pub(super) enum Event {
    Prepare(Ticket, mpsc::SyncSender<bool>),
    Done(Ticket, Result<Delivery>),
}
pub(super) enum Delivery {
    Outline(AgentResponse, Snapshot),
    Action { submit: Option<(String, String)> },
    Raw(AgentRequest),
}

pub(super) fn start(tx: Sender<Event>) -> std::io::Result<mpsc::SyncSender<Job>> {
    let (jobs, rx) = mpsc::sync_channel::<Job>(16);
    std::thread::Builder::new()
        .name("agent-atspi".into())
        .spawn(move || {
            let mut conn = None;
            for job in rx {
                let ticket = job.ticket;
                let result = job.permit.check(job.deadline).and_then(|()| {
                    if conn.is_none() {
                        conn = connect_atspi_bus();
                    }
                    job.run(conn.as_ref().ok_or(ErrorCode::Unavailable)?, &tx)
                });
                if matches!(result, Err(ErrorCode::Unavailable | ErrorCode::OutcomeUnknown)) {
                    conn = None;
                }
                if tx.send(Event::Done(ticket, result)).is_err() {
                    break;
                }
            }
        })?;
    Ok(jobs)
}

impl Job {
    fn check(&self) -> Result<()> {
        self.permit.check(self.deadline)
    }

    fn run(self, conn: &Bus, tx: &Sender<Event>) -> Result<Delivery> {
        let pid = self.window.pid.ok_or(ErrorCode::AmbiguousTarget)?;
        let mut candidate = None;
        for (bus, app) in children_of(conn, REGISTRY_DEST, REGISTRY_ROOT)? {
            self.check()?;
            if !bus.starts_with(':') || !bus_matches_pid(conn, &bus, pid) {
                continue;
            }
            for (owner, path) in children_of(conn, &bus, app.as_str())? {
                self.check()?;
                if owner == bus && frame_matches_window(conn, &bus, path.as_str(), &self.window) {
                    if candidate.is_some() {
                        return Err(ErrorCode::AmbiguousTarget);
                    }
                    candidate = Some((owner, path.to_string()));
                }
            }
        }
        let frame = candidate.ok_or(ErrorCode::AmbiguousTarget)?;
        let depth = match self.request {
            AgentRequest::Inspect { max_depth, .. } => max_depth.min(MAX_DEPTH),
            _ => MAX_DEPTH,
        };
        let mut tree = Tree::default();
        self.walk(conn, &frame.0, &frame.1, 0, depth, &mut tree)?;
        self.check()?;
        if let Some(target) = &self.submit_target {
            if !tree.focus_matches(target) {
                return Err(ErrorCode::StaleRef);
            }
        }
        let (mut nodes, refs) = prune_nodes(tree.nodes, LIMIT);
        if matches!(self.request, AgentRequest::Edit { submit: true, .. })
            && (tree.protected || tree.truncated)
        {
            return Err(ErrorCode::Sensitive);
        }
        match &self.request {
            AgentRequest::Inspect { .. } => {
                let prefix = format!("s{}-{}.", self.ticket.session, self.ticket.seq);
                let mut scoped = RefMap::new();
                for node in &mut nodes {
                    if let Some(id) = &mut node.ref_id {
                        let mut target = refs[id].clone();
                        id.insert_str(0, &prefix);
                        target.ref_id.clone_from(id);
                        scoped.insert(id.clone(), target);
                    }
                }
                let mut outline = format_outline(&self.window, &nodes);
                if outline.len() + 12 > MAX_BYTES {
                    return Err(ErrorCode::Unavailable);
                }
                if tree.truncated {
                    outline.push_str("[truncated]\n");
                }
                let result = AgentResponse::ok(AgentPayload::Outline {
                    outline,
                    ref_count: scoped.len(),
                    truncated: tree.truncated,
                });
                Ok(Delivery::Outline(
                    result,
                    Snapshot {
                        expires: Instant::now() + Duration::from_secs(30),
                        refs: scoped,
                        frame,
                    },
                ))
            }
            AgentRequest::Invoke { .. } | AgentRequest::Edit { .. } => self.perform(conn, tx, &frame, &refs),
            _ if tree.protected || tree.truncated => Err(ErrorCode::Sensitive),
            _ => Ok(Delivery::Raw(self.request)),
        }
    }

    fn perform(
        &self,
        conn: &Bus,
        tx: &Sender<Event>,
        frame: &(String, String),
        refs: &RefMap,
    ) -> Result<Delivery> {
        let (target, old_frame) = self.reference.as_ref().ok_or(ErrorCode::StaleRef)?;
        if old_frame != frame || !refs.values().any(|n| n.same_target(target)) {
            return Err(ErrorCode::StaleRef);
        }
        let bus = target.bus_name.as_str();
        let path = target.object_path.as_str();
        let actions = fetch_actions(conn, bus, path);
        let offset = text_char_count_if_needed(conn, bus, path, &self.request)?;
        let states = fetch_state(conn, bus, path);
        if !safe_role_id(conn, bus, path)
            || role_name(conn, bus, path) != target.role
            || has_state_bit(&states, STATE_DEFUNCT)
            || !enabled_state(&states)
            || !has_state_bit(&states, STATE_SHOWING)
        {
            return Err(ErrorCode::StaleRef);
        }
        let (ack, rx) = mpsc::sync_channel(1);
        tx.send(Event::Prepare(self.ticket, ack))
            .map_err(|_| ErrorCode::Revoked)?;
        if rx.recv_timeout(self.deadline.saturating_duration_since(Instant::now())) != Ok(true) {
            return Err(ErrorCode::Revoked);
        }
        let answer = match &self.request {
            AgentRequest::Invoke { .. } => {
                let idx = select_action_index(&actions, ALLOWED_ACTIONS).ok_or(ErrorCode::Unsupported)?;
                self.permit.commit(self.deadline)?;
                conn.call_method(Some(bus), path, Some(IFACE_ACTION), "DoAction", &(idx as i32,))
            }
            AgentRequest::Edit { text, replace, .. } => {
                if matches!(self.request, AgentRequest::Edit { submit: true, .. })
                    && !has_state_bit(&states, STATE_FOCUSED)
                {
                    return Err(ErrorCode::StaleRef);
                }
                if !target.editable
                    || !has_state_bit(&states, STATE_EDITABLE)
                    || has_state_bit(&states, STATE_READ_ONLY)
                {
                    return Err(ErrorCode::Denied);
                }
                self.permit.commit(self.deadline)?;
                if *replace {
                    conn.call_method(
                        Some(bus),
                        path,
                        Some(IFACE_EDITABLE_TEXT),
                        "SetTextContents",
                        &(text,),
                    )
                } else {
                    conn.call_method(
                        Some(bus),
                        path,
                        Some(IFACE_EDITABLE_TEXT),
                        "InsertText",
                        &(offset, text, text.len() as i32),
                    )
                }
            }
            _ => return Err(ErrorCode::Unsupported),
        };
        match answer.and_then(|r| r.body().deserialize::<bool>()) {
            Ok(true) => Ok(Delivery::Action {
                submit: matches!(self.request, AgentRequest::Edit { submit: true, .. })
                    .then(|| (target.bus_name.clone(), target.object_path.clone())),
            }),
            Ok(false) => Err(ErrorCode::Denied),
            Err(_) => Err(ErrorCode::OutcomeUnknown),
        }
    }

    fn walk(
        &self,
        conn: &Bus,
        bus: &str,
        path: &str,
        depth: usize,
        max: usize,
        tree: &mut Tree,
    ) -> Result<()> {
        self.check()?;
        if depth > max || tree.seen.len() >= LIMIT || !tree.seen.insert(path.to_owned()) {
            tree.truncated = true;
            return Ok(());
        }
        let states = fetch_state(conn, bus, path);
        let role = role_name(conn, bus, path);
        let editable = has_state_bit(&states, STATE_EDITABLE) && !has_state_bit(&states, STATE_READ_ONLY);
        if !safe_role_id(conn, bus, path)
            || states.is_empty()
            || has_state_bit(&states, STATE_DEFUNCT)
            || protected_role(&role, editable)
        {
            tree.protected = true;
            return Ok(());
        }
        let visible = has_state_bit(&states, STATE_SHOWING) || has_state_bit(&states, STATE_VISIBLE);
        let enabled = enabled_state(&states);
        if editable && visible && enabled && has_state_bit(&states, STATE_FOCUSED) {
            tree.focused.push((bus.to_owned(), path.to_owned()));
        }
        if visible
            && matches!(
                self.request,
                AgentRequest::Inspect { .. } | AgentRequest::Invoke { .. } | AgentRequest::Edit { .. }
            )
        {
            let actions = if enabled {
                fetch_actions(conn, bus, path)
            } else {
                Vec::new()
            };
            let mut name = accessible_name(conn, bus, path);
            if name.is_empty() && (editable || role == "text") {
                name = fetch_short_text(conn, bus, path);
            }
            let rect = fetch_local_rect(conn, bus, path, &self.window);
            let interactive =
                enabled && (editable || select_action_index(&actions, ALLOWED_ACTIONS).is_some());
            tree.nodes.push(UiNode {
                ref_id: None,
                depth,
                role,
                name,
                rect,
                actions,
                states: summarize_states(&states),
                interactive,
                editable,
                bus_name: bus.into(),
                object_path: path.into(),
            });
        }
        self.check()?;
        for (owner, child) in children_of(conn, bus, path)? {
            if tree.seen.len() >= LIMIT || depth == max {
                tree.truncated = true;
                break;
            }
            if owner != bus {
                tree.protected = true;
                continue;
            }
            self.walk(conn, bus, child.as_str(), depth + 1, max, tree)?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Tree {
    seen: HashSet<String>,
    focused: Vec<(String, String)>,
    nodes: Vec<UiNode>,
    protected: bool,
    truncated: bool,
}

impl Tree {
    fn focus_matches(&self, target: &(String, String)) -> bool {
        matches!(self.focused.as_slice(),[actual] if actual==target)
    }
}

// GTK exposes both Entry and PasswordEntry as "text box". Only GetRole
// distinguishes the two. Fail closed before asking for a name or text.
fn safe_role_id(conn: &Bus, bus: &str, path: &str) -> bool {
    conn.call_method(Some(bus), path, Some(IFACE_ACCESSIBLE), "GetRole", &())
        .and_then(|reply| reply.body().deserialize::<u32>())
        .is_ok_and(|id| id != 0 && id != ROLE_PASSWORD_TEXT)
}

fn enabled_state(words: &[u32]) -> bool {
    has_state_bit(words, STATE_ENABLED) || has_state_bit(words, STATE_SENSITIVE)
}

fn protected_role(role: &str, editable: bool) -> bool {
    role.is_empty()
        || role.to_ascii_lowercase().contains("password")
        || editable && !matches!(role, "text" | "text box" | "entry" | "paragraph" | "spin button")
}

impl Snapshot {
    pub(super) fn lookup(&self, id: &str) -> Result<(RefTarget, (String, String))> {
        if self.expires <= Instant::now() {
            return Err(ErrorCode::StaleRef);
        }
        Ok((
            self.refs.get(id).ok_or(ErrorCode::StaleRef)?.clone(),
            self.frame.clone(),
        ))
    }
}

impl RefTarget {
    fn same_target(&self, other: &Self) -> bool {
        self.bus_name == other.bus_name
            && self.object_path == other.object_path
            && self.role == other.role
            && self.name == other.name
            && self.editable == other.editable
            && self.rect == other.rect
    }
}

fn text_char_count_if_needed(conn: &Bus, bus: &str, path: &str, request: &AgentRequest) -> Result<i32> {
    if matches!(request, AgentRequest::Edit { replace: false, .. }) {
        text_char_count(conn, bus, path).ok_or(ErrorCode::Unavailable)
    } else {
        Ok(0)
    }
}

fn connect_atspi_bus() -> Option<zbus::blocking::Connection> {
    let addr = std::env::var("AT_SPI_BUS_ADDRESS")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let session = zbus::blocking::connection::Builder::session()
                .ok()?
                .method_timeout(Duration::from_millis(250))
                .build()
                .ok()?;
            let reply = session
                .call_method(
                    Some("org.a11y.Bus"),
                    "/org/a11y/bus",
                    Some("org.a11y.Bus"),
                    "GetAddress",
                    &(),
                )
                .ok()?;
            reply
                .body()
                .deserialize::<String>()
                .ok()
                .filter(|s| !s.is_empty())
        })?;
    zbus::blocking::connection::Builder::address(addr.as_str())
        .ok()?
        .method_timeout(Duration::from_millis(250))
        .build()
        .ok()
}

fn bus_matches_pid(conn: &zbus::blocking::Connection, bus: &str, expected_pid: i32) -> bool {
    let Ok(reply) = conn.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "GetConnectionUnixProcessID",
        &(bus,),
    ) else {
        return false;
    };
    reply
        .body()
        .deserialize::<u32>()
        .is_ok_and(|pid| i64::from(pid) == i64::from(expected_pid))
}

fn frame_matches_window(
    conn: &zbus::blocking::Connection,
    bus: &str,
    path: &str,
    window: &WindowInfo,
) -> bool {
    let role = role_name(conn, bus, path);
    matches!(role.as_str(), "frame" | "window" | "dialog" | "alert")
        && !window.title.is_empty()
        && accessible_name(conn, bus, path) == window.title
}

fn children_of(conn: &Bus, bus: &str, path: &str) -> Result<Vec<(String, OwnedObjectPath)>> {
    conn.call_method(Some(bus), path, Some(IFACE_ACCESSIBLE), "GetChildren", &())
        .and_then(|r| r.body().deserialize())
        .map_err(|_| ErrorCode::Unavailable)
}

fn role_name(conn: &zbus::blocking::Connection, bus: &str, path: &str) -> String {
    conn.call_method(Some(bus), path, Some(IFACE_ACCESSIBLE), "GetRoleName", &())
        .and_then(|reply| reply.body().deserialize::<String>())
        .unwrap_or_default()
}

fn accessible_name(conn: &zbus::blocking::Connection, bus: &str, path: &str) -> String {
    conn.call_method(
        Some(bus),
        path,
        Some(IFACE_PROPS),
        "Get",
        &(IFACE_ACCESSIBLE, "Name"),
    )
    .and_then(|reply| reply.body().deserialize::<OwnedValue>())
    .ok()
    .and_then(|val| String::try_from(val).ok())
    .unwrap_or_default()
}

fn fetch_state(conn: &zbus::blocking::Connection, bus: &str, path: &str) -> Vec<u32> {
    conn.call_method(Some(bus), path, Some(IFACE_ACCESSIBLE), "GetState", &())
        .and_then(|reply| reply.body().deserialize::<Vec<u32>>())
        .unwrap_or_default()
}

fn fetch_actions(conn: &zbus::blocking::Connection, bus: &str, path: &str) -> Vec<String> {
    conn.call_method(Some(bus), path, Some(IFACE_ACTION), "GetActions", &())
        .and_then(|reply| reply.body().deserialize::<Vec<(String, String, String)>>())
        .map(|items| items.into_iter().map(|(name, ..)| name).collect())
        .unwrap_or_default()
}

fn fetch_short_text(conn: &zbus::blocking::Connection, bus: &str, path: &str) -> String {
    conn.call_method(Some(bus), path, Some(IFACE_TEXT), "GetText", &(0i32, 80i32))
        .and_then(|reply| reply.body().deserialize::<String>())
        .unwrap_or_default()
}

fn text_char_count(conn: &zbus::blocking::Connection, bus: &str, path: &str) -> Option<i32> {
    conn.call_method(
        Some(bus),
        path,
        Some(IFACE_PROPS),
        "Get",
        &(IFACE_TEXT, "CharacterCount"),
    )
    .and_then(|reply| reply.body().deserialize::<OwnedValue>())
    .ok()
    .and_then(|val| i32::try_from(val).ok())
}

fn fetch_local_rect(
    conn: &zbus::blocking::Connection,
    bus: &str,
    path: &str,
    window: &WindowInfo,
) -> Option<LocalRect> {
    for coord_type in [COORD_TYPE_WINDOW, COORD_TYPE_SCREEN] {
        let Ok(reply) = conn.call_method(
            Some(bus),
            path,
            Some(IFACE_COMPONENT),
            "GetExtents",
            &(coord_type,),
        ) else {
            continue;
        };
        let raw = reply.body().deserialize::<(i32, i32, i32, i32)>().or_else(|_| {
            reply
                .body()
                .deserialize::<((i32, i32, i32, i32),)>()
                .map(|(r,)| r)
        });
        let Ok((x, y, w, h)) = raw else {
            continue;
        };
        if w <= 0 || h <= 0 {
            continue;
        }
        return Some(if coord_type == COORD_TYPE_WINDOW {
            to_window_local((x, y, w, h), None)
        } else {
            to_window_local((x, y, w, h), Some(window))
        });
    }
    None
}

/// Converts raw extents `(x, y, w, h)` to window-local coordinates (subtracting `window.x/y` for screen coords).
pub fn to_window_local((x, y, w, h): (i32, i32, i32, i32), screen_window: Option<&WindowInfo>) -> LocalRect {
    let (ox, oy) = screen_window.map_or((0, 0), |win| (win.x, win.y));
    LocalRect {
        x: x.saturating_sub(ox),
        y: y.saturating_sub(oy),
        w,
        h,
    }
}

/// Returns whether `bit` is set in AT-SPI2's two-word `StateSet` array.
pub fn has_state_bit(words: &[u32], bit: u32) -> bool {
    let idx = (bit / 32) as usize;
    let shift = bit % 32;
    words.get(idx).is_some_and(|word| (word & (1u32 << shift)) != 0)
}

fn summarize_states(words: &[u32]) -> Vec<&'static str> {
    let flags = [
        (STATE_FOCUSED, "focused"),
        (STATE_FOCUSABLE, "focusable"),
        (STATE_EDITABLE, "editable"),
        (STATE_CHECKED, "checked"),
        (STATE_PRESSED, "pressed"),
        (STATE_SELECTED, "selected"),
        (STATE_EXPANDED, "expanded"),
    ];
    flags
        .into_iter()
        .filter(|(bit, _)| has_state_bit(words, *bit))
        .map(|(_, label)| label)
        .collect()
}

const ALLOWED_ACTIONS: &[&str] = &["click", "press", "activate", "open", "toggle", "select"];

/// Prunes non-interactive unnamed wrapper nodes, caps at `max_nodes`, and assigns `e1..eN` refs.
pub fn prune_nodes(raw: Vec<UiNode>, max_nodes: usize) -> (Vec<UiNode>, RefMap) {
    let mut kept = Vec::new();
    let mut refs = HashMap::new();
    let mut next_ref = 1usize;

    for mut node in raw {
        let informative = node.interactive || !node.name.trim().is_empty() || node.depth == 0;
        if !informative {
            continue;
        }
        if node.interactive {
            let ref_id = format!("e{next_ref}");
            next_ref += 1;
            refs.insert(
                ref_id.clone(),
                RefTarget {
                    ref_id: ref_id.clone(),
                    bus_name: node.bus_name.clone(),
                    object_path: node.object_path.clone(),
                    role: node.role.clone(),
                    name: node.name.clone(),
                    rect: node.rect,
                    editable: node.editable,
                },
            );
            node.ref_id = Some(ref_id);
        }
        kept.push(node);
        if kept.len() >= max_nodes {
            break;
        }
    }
    (kept, refs)
}

/// Selects the best AT-SPI2 action index matching `preferred` (case-insensitive exact name).
pub fn select_action_index(actions: &[String], preferred: &[&str]) -> Option<usize> {
    if actions.is_empty() {
        return None;
    }
    for want in preferred {
        let lower = want.to_lowercase();
        if let Some(pos) = actions.iter().position(|a| a.to_lowercase() == lower) {
            return Some(pos);
        }
    }
    None
}

/// Formats `window` and its pruned `nodes` into a compact plain-text outline for LLMs.
pub fn format_outline(window: &WindowInfo, nodes: &[UiNode]) -> String {
    let mut out = format!(
        "window={} app={} title=\"{}\" size={}x{} scale={} occluded={}\n",
        window.id, window.app_id, window.title, window.width, window.height, window.scale, window.occluded
    );
    if nodes.is_empty() {
        out.push_str("(no accessible controls)\n");
        return out;
    }
    for node in nodes {
        let indent = "  ".repeat(node.depth.min(8));
        let tag = node.ref_id.as_deref().unwrap_or("-");
        out.push_str(&format!("{indent}[{tag}] {}", node.role));
        if !node.name.is_empty() {
            let escaped = node.name.replace('\n', " ");
            out.push_str(&format!(" \"{escaped}\""));
        }
        if let Some(rect) = node.rect {
            out.push_str(&format!(" ({},{},{}x{})", rect.x, rect.y, rect.w, rect.h));
        }
        if !node.states.is_empty() {
            out.push_str(&format!(" [{}]", node.states.join(",")));
        }
        if !node.actions.is_empty() {
            out.push_str(&format!(" actions={}", node.actions.join("/")));
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_win() -> WindowInfo {
        WindowInfo {
            rights: Default::default(),
            id: "w-1".into(),
            app_id: "org.example.App".into(),
            title: "Example".into(),
            pid: Some(42),
            backend: "wayland".into(),
            x: 120,
            y: 80,
            width: 800,
            height: 600,
            scale: 2.0,
            workspace: 0,
            active_workspace: true,
            focused_by_human: false,
            minimized: false,
            occluded: false,
        }
    }

    fn node(depth: usize, role: &str, name: &str, interactive: bool) -> UiNode {
        UiNode {
            ref_id: None,
            depth,
            role: role.into(),
            name: name.into(),
            rect: Some(LocalRect {
                x: 10,
                y: 20,
                w: 100,
                h: 30,
            }),
            actions: if interactive {
                vec!["click".into()]
            } else {
                Vec::new()
            },
            states: Vec::new(),
            interactive,
            editable: false,
            bus_name: ":1.9".into(),
            object_path: format!("/org/a11y/atspi/accessible/{depth}"),
        }
    }

    #[test]
    fn converts_screen_extents_and_checks_state_bits() {
        let win = sample_win();
        assert_eq!(
            to_window_local((200, 150, 90, 32), Some(&win)),
            LocalRect {
                x: 80,
                y: 70,
                w: 90,
                h: 32
            }
        );
        let words = vec![
            (1u32 << STATE_EDITABLE) | (1u32 << STATE_VISIBLE),
            1u32 << (STATE_READ_ONLY - 32),
        ];
        assert!(has_state_bit(&words, STATE_EDITABLE));
        assert!(has_state_bit(&words, STATE_VISIBLE));
        assert!(has_state_bit(&words, STATE_READ_ONLY));
        assert!(!has_state_bit(&words, STATE_DEFUNCT));
    }

    #[test]
    fn prunes_wrappers_assigns_refs_and_formats_outline() {
        let raw = vec![
            node(0, "frame", "Example", false),
            node(1, "panel", "", false),
            node(2, "push button", "Save", true),
            node(2, "push button", "Cancel", true),
        ];
        let (kept, refs) = prune_nodes(raw, 10);
        assert_eq!(kept.len(), 3);
        assert_eq!(kept[1].ref_id.as_deref(), Some("e1"));
        assert_eq!(kept[2].ref_id.as_deref(), Some("e2"));
        assert_eq!(refs["e1"].name, "Save");

        let outline = format_outline(&sample_win(), &kept);
        assert!(outline.contains("[e1] push button \"Save\" (10,20,100x30)"));
        assert!(!outline.contains("panel"));
    }

    #[test]
    fn selects_only_known_actions() {
        let actions = vec!["focus".into(), "activate".into(), "click".into()];
        assert_eq!(select_action_index(&actions, &["click", "activate"]), Some(2));
        assert_eq!(select_action_index(&actions, &["open"]), None);
        assert_eq!(select_action_index(&[], &["click"]), None);
    }
    #[test]
    fn permissions_are_single_use_and_cancellation_is_final() {
        let deadline = Instant::now() + Duration::from_secs(1);
        let p = Permit::default();
        let queued = p.clone();
        p.cancel();
        assert_eq!(queued.commit(deadline), Err(ErrorCode::Revoked));
        let p = Permit::default();
        assert!(p.commit(deadline).is_ok());
        assert!(p.commit(deadline).is_err());
        assert!(Permit::default().commit(Instant::now()).is_err());
    }

    #[test]
    fn sensitive_nodes_and_stale_refs_are_not_actionable() {
        assert!(protected_role("password text", false));
        assert!(protected_role("unknown", true));
        assert!(!protected_role("entry", true));
        let (_, refs) = prune_nodes(vec![node(1, "entry", "Notes", true)], 10);
        let mut snap = Snapshot {
            expires: Instant::now() + Duration::from_secs(1),
            refs,
            frame: (":1.1".into(), "/root".into()),
        };
        assert!(snap.lookup("e1").is_ok());
        assert!(snap.lookup("s1.e1").is_err());
        snap.expires = Instant::now();
        assert!(snap.lookup("e1").is_err());
    }

    #[test]
    fn submit_requires_unique_focus_on_the_same_field() {
        let mut tree = Tree::default();
        let field = (":1.1".into(), "/Entry".into());
        assert!(!tree.focus_matches(&field));
        tree.focused.push(field.clone());
        assert!(tree.focus_matches(&field));
        assert!(!tree.focus_matches(&(":1.2".into(), "/Entry".into())));
        tree.focused.push((":1.1".into(), "/Other".into()));
        assert!(!tree.focus_matches(&field));
    }

    fn gtk_child() -> std::process::Child {
        std::process::Command::new("/usr/bin/python3")
            .args([
                "-c",
                r#"
import gi
gi.require_version("Gtk","4.0")
from gi.repository import Gtk, GLib
w=Gtk.Window(title="Example")
box=Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
field=Gtk.Entry()
field.set_text("Draft")
box.append(field)
secret=Gtk.PasswordEntry()
secret.set_text("PrivateFixture")
box.append(secret)
button=Gtk.Button(label="Finish")
clicked=False
def finish(b):
    global clicked
    clicked=True
    GLib.timeout_add(100,lambda: loop.quit())
button.connect("clicked",finish)
box.append(button)
w.set_child(box)
w.present()
loop=GLib.MainLoop()
GLib.timeout_add_seconds(10,lambda: loop.quit())
loop.run()
raise SystemExit(0 if clicked and field.get_text()=="Done" else 1)
"#,
            ])
            .spawn()
            .unwrap()
    }

    // Run under a private D-Bus session and Xvfb. Only the spawned fixture is targeted.
    #[test]
    #[ignore = "requires Xvfb, a private accessibility bus and python3-gi"]
    fn gtk_fixture() {
        let mut child = gtk_child();
        let mut window = sample_win();
        window.pid = Some(child.id() as i32);
        let (tx, rx) = smithay::reexports::calloop::channel::channel();
        let jobs = start(tx).unwrap();
        let run = |seq, request, reference| {
            assert!(jobs
                .send(Job {
                    ticket: Ticket { session: 1, seq },
                    window: window.clone(),
                    request,
                    reference,
                    submit_target: None,
                    permit: Permit::default(),
                    deadline: Instant::now() + Duration::from_secs(2)
                })
                .is_ok());
            loop {
                match rx.recv().unwrap() {
                    Event::Prepare(_, ack) => ack.send(true).unwrap(),
                    Event::Done(_, done) => break done,
                }
            }
        };
        let inspect = |seq| {
            run(
                seq,
                AgentRequest::Inspect {
                    window_id: "w-1".into(),
                    max_depth: 8,
                },
                None,
            )
        };
        let mut result = inspect(1);
        for i in 2..25 {
            if result.is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            result = inspect(i);
        }
        let Delivery::Outline(reply, snap) = result.unwrap() else {
            panic!()
        };
        assert!(!format!("{reply:?}").contains("PrivateFixture"));
        assert_eq!(snap.refs.values().filter(|n| n.editable).count(), 1);
        let id = snap
            .refs
            .iter()
            .find(|(_, n)| n.editable)
            .map(|(id, _)| id.clone())
            .unwrap_or_else(|| panic!("{reply:?}"));
        assert!(matches!(
            run(
                30,
                AgentRequest::Screenshot {
                    window_id: "w-1".into(),
                    include_popups: false
                },
                None
            ),
            Err(ErrorCode::Sensitive)
        ));
        run(
            31,
            AgentRequest::Edit {
                window_id: "w-1".into(),
                ref_id: id.clone(),
                text: "Done".into(),
                replace: true,
                submit: false,
            },
            Some(snap.lookup(&id).unwrap()),
        )
        .unwrap();
        let Delivery::Outline(_, snap) = inspect(32).unwrap() else {
            panic!()
        };
        let id = snap
            .refs
            .iter()
            .find(|(_, n)| n.name == "Finish")
            .map(|(id, _)| id.clone())
            .unwrap();
        run(
            33,
            AgentRequest::Invoke {
                window_id: "w-1".into(),
                ref_id: id.clone(),
            },
            Some(snap.lookup(&id).unwrap()),
        )
        .unwrap();
        assert!(child.wait().unwrap().success());
    }
}
