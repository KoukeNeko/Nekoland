//! Lazy blocking AT-SPI2 accessibility client for sparse UI inspection and semantic actions.

use std::collections::{HashMap, HashSet};

use common::agent::WindowInfo;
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
const STATE_EXPANDED: u32 = 10;
const STATE_FOCUSABLE: u32 = 11;
const STATE_FOCUSED: u32 = 12;
const STATE_PRESSED: u32 = 20;
const STATE_SELECTED: u32 = 23;
const STATE_SENSITIVE: u32 = 24;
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

impl LocalRect {
    pub fn center(self) -> (f64, f64) {
        (f64::from(self.x) + f64::from(self.w) / 2.0, f64::from(self.y) + f64::from(self.h) / 2.0)
    }

    pub fn is_valid(self) -> bool {
        self.w > 0 && self.h > 0
    }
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

/// Lazy-connecting AT-SPI2 D-Bus client (returns `None` gracefully when accessibility is disabled).
#[derive(Default)]
pub struct AtspiClient {
    conn: Option<zbus::blocking::Connection>,
    disabled: bool,
}

impl AtspiClient {
    fn connection(&mut self) -> Option<&zbus::blocking::Connection> {
        if self.disabled {
            return None;
        }
        if self.conn.is_none() {
            match connect_atspi_bus() {
                Some(conn) => self.conn = Some(conn),
                None => {
                    self.disabled = true;
                    return None;
                }
            }
        }
        self.conn.as_ref()
    }

    /// Walks the AT-SPI2 tree for `window` and returns pruned interactive nodes + `e1..eN` map.
    pub fn inspect_window(
        &mut self,
        window: &WindowInfo,
        max_depth: usize,
        max_nodes: usize,
    ) -> Option<(Vec<UiNode>, RefMap)> {
        let conn = self.connection()?;
        let pid = window.pid?;
        let apps = children_of(conn, REGISTRY_DEST, REGISTRY_ROOT);
        let mut raw = Vec::new();
        for (app_bus, app_path) in apps {
            if !bus_matches_pid(conn, &app_bus, pid) {
                continue;
            }
            for (frame_bus, frame_path) in children_of(conn, &app_bus, app_path.as_str()) {
                if !frame_matches_window(conn, &frame_bus, frame_path.as_str(), window) {
                    continue;
                }
                let mut seen = HashSet::new();
                collect_tree(conn, window, &frame_bus, frame_path.as_str(), 0, max_depth, max_nodes * 3, &mut seen, &mut raw);
            }
        }
        if raw.is_empty() {
            return None;
        }
        Some(prune_nodes(raw, max_nodes))
    }

    /// Invokes a preferred AT-SPI2 `Action` (e.g. `click` / `press` / `activate`) on `target`.
    pub fn do_action(&mut self, target: &RefTarget, preferred: &[&str]) -> Option<String> {
        let conn = self.connection()?;
        let actions = fetch_actions(conn, &target.bus_name, &target.object_path);
        let idx = select_action_index(&actions, preferred)?;
        let action_name = actions.get(idx)?.clone();
        let ok = conn
            .call_method(
                Some(target.bus_name.as_str()),
                target.object_path.as_str(),
                Some(IFACE_ACTION),
                "DoAction",
                &(idx as i32),
            )
            .and_then(|reply| reply.body().deserialize::<bool>())
            .unwrap_or(false);
        ok.then_some(action_name)
    }

    /// Writes or inserts text via `EditableText` after focusing the widget semantically.
    pub fn set_or_insert_text(&mut self, target: &RefTarget, text: &str, replace: bool) -> Option<String> {
        let conn = self.connection()?;
        let _ = conn.call_method(
            Some(target.bus_name.as_str()),
            target.object_path.as_str(),
            Some(IFACE_COMPONENT),
            "GrabFocus",
            &(),
        );
        if replace {
            let ok = conn
                .call_method(
                    Some(target.bus_name.as_str()),
                    target.object_path.as_str(),
                    Some(IFACE_EDITABLE_TEXT),
                    "SetTextContents",
                    &(text,),
                )
                .and_then(|reply| reply.body().deserialize::<bool>())
                .unwrap_or(false);
            if ok {
                return Some("atspi:set_text_contents".to_string());
            }
        }
        let pos = if replace {
            0
        } else {
            text_char_count(conn, &target.bus_name, &target.object_path).unwrap_or(0)
        };
        let len = i32::try_from(text.len()).unwrap_or(i32::MAX);
        let ok = conn
            .call_method(
                Some(target.bus_name.as_str()),
                target.object_path.as_str(),
                Some(IFACE_EDITABLE_TEXT),
                "InsertText",
                &(pos, text, len),
            )
            .and_then(|reply| reply.body().deserialize::<bool>())
            .unwrap_or(false);
        ok.then(|| "atspi:insert_text".to_string())
    }
}

fn connect_atspi_bus() -> Option<zbus::blocking::Connection> {
    let addr = std::env::var("AT_SPI_BUS_ADDRESS").ok().filter(|s| !s.is_empty()).or_else(|| {
        let session = zbus::blocking::Connection::session().ok()?;
        let reply = session
            .call_method(Some("org.a11y.Bus"), "/org/a11y/bus", Some("org.a11y.Bus"), "GetAddress", &())
            .ok()?;
        reply.body().deserialize::<String>().ok().filter(|s| !s.is_empty())
    })?;
    zbus::blocking::connection::Builder::address(addr.as_str()).ok()?.build().ok()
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
    if !matches!(role.as_str(), "frame" | "window" | "dialog" | "alert" | "") {
        return true;
    }
    let name = accessible_name(conn, bus, path);
    name.is_empty()
        || window.title.is_empty()
        || name == window.title
        || name.contains(&window.title)
        || window.title.contains(&name)
}

#[allow(clippy::too_many_arguments)]
fn collect_tree(
    conn: &zbus::blocking::Connection,
    window: &WindowInfo,
    bus: &str,
    path: &str,
    depth: usize,
    max_depth: usize,
    limit: usize,
    seen: &mut HashSet<(String, String)>,
    out: &mut Vec<UiNode>,
) {
    if out.len() >= limit || depth > max_depth || !seen.insert((bus.to_string(), path.to_string())) {
        return;
    }
    let state_words = fetch_state(conn, bus, path);
    if has_state_bit(&state_words, STATE_DEFUNCT) {
        return;
    }
    let visible = has_state_bit(&state_words, STATE_SHOWING) || has_state_bit(&state_words, STATE_VISIBLE);
    let enabled = has_state_bit(&state_words, STATE_ENABLED) || has_state_bit(&state_words, STATE_SENSITIVE);
    let role = role_name(conn, bus, path);
    let actions = if enabled { fetch_actions(conn, bus, path) } else { Vec::new() };
    let editable = has_state_bit(&state_words, STATE_EDITABLE) && !has_state_bit(&state_words, STATE_READ_ONLY);
    let mut name = accessible_name(conn, bus, path);
    if name.is_empty() && (editable || role.contains("text")) {
        name = fetch_short_text(conn, bus, path);
    }
    let states = summarize_states(&state_words);
    let rect = fetch_local_rect(conn, bus, path, window);
    let interactive = visible
        && enabled
        && (!actions.is_empty() || editable || is_interactive_role(&role));

    if visible || !name.is_empty() || !actions.is_empty() || depth <= 1 {
        out.push(UiNode {
            ref_id: None,
            depth,
            role,
            name,
            rect,
            actions,
            states,
            interactive,
            editable,
            bus_name: bus.to_string(),
            object_path: path.to_string(),
        });
    }

    for (child_bus, child_path) in children_of(conn, bus, path) {
        if out.len() >= limit {
            break;
        }
        collect_tree(conn, window, &child_bus, child_path.as_str(), depth + 1, max_depth, limit, seen, out);
    }
}

fn children_of(conn: &zbus::blocking::Connection, bus: &str, path: &str) -> Vec<(String, OwnedObjectPath)> {
    conn.call_method(Some(bus), path, Some(IFACE_ACCESSIBLE), "GetChildren", &())
        .and_then(|reply| reply.body().deserialize::<Vec<(String, OwnedObjectPath)>>())
        .unwrap_or_default()
}

fn role_name(conn: &zbus::blocking::Connection, bus: &str, path: &str) -> String {
    conn.call_method(Some(bus), path, Some(IFACE_ACCESSIBLE), "GetRoleName", &())
        .and_then(|reply| reply.body().deserialize::<String>())
        .unwrap_or_default()
}

fn accessible_name(conn: &zbus::blocking::Connection, bus: &str, path: &str) -> String {
    conn.call_method(Some(bus), path, Some(IFACE_PROPS), "Get", &(IFACE_ACCESSIBLE, "Name"))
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
    conn.call_method(Some(bus), path, Some(IFACE_PROPS), "Get", &(IFACE_TEXT, "CharacterCount"))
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
        let Ok(reply) = conn.call_method(Some(bus), path, Some(IFACE_COMPONENT), "GetExtents", &(coord_type,))
        else {
            continue;
        };
        let raw = reply
            .body()
            .deserialize::<(i32, i32, i32, i32)>()
            .or_else(|_| reply.body().deserialize::<((i32, i32, i32, i32),)>().map(|(r,)| r));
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
        x: x - ox,
        y: y - oy,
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

fn is_interactive_role(role: &str) -> bool {
    matches!(
        role,
        "push button"
            | "toggle button"
            | "check box"
            | "radio button"
            | "menu item"
            | "check menu item"
            | "radio menu item"
            | "combo box"
            | "text"
            | "entry"
            | "password text"
            | "spin button"
            | "slider"
            | "page tab"
            | "link"
            | "list item"
            | "tree item"
            | "table cell"
            | "document web"
    )
}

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

/// Selects the best AT-SPI2 action index matching `preferred` (case-insensitive substring or index `0`).
pub fn select_action_index(actions: &[String], preferred: &[&str]) -> Option<usize> {
    if actions.is_empty() {
        return None;
    }
    for want in preferred {
        let lower = want.to_lowercase();
        if let Some(pos) = actions.iter().position(|a| a.to_lowercase().contains(&lower)) {
            return Some(pos);
        }
    }
    Some(0)
}

/// Formats `window` and its pruned `nodes` into a compact plain-text outline for LLMs.
pub fn format_outline(window: &WindowInfo, nodes: &[UiNode]) -> String {
    let mut out = format!(
        "window={} app={} title=\"{}\" size={}x{} scale={} occluded={}\n",
        window.id, window.app_id, window.title, window.width, window.height, window.scale, window.occluded
    );
    if nodes.is_empty() {
        out.push_str("(no AT-SPI2 accessibility tree available; use screenshot pixel/logical coordinates)\n");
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
            actions: if interactive { vec!["click".into()] } else { Vec::new() },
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
        let words = vec![(1u32 << STATE_EDITABLE) | (1u32 << STATE_VISIBLE), 1u32 << (STATE_READ_ONLY - 32)];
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
    fn selects_preferred_atspi_action_before_default() {
        let actions = vec!["focus".into(), "activate".into(), "click".into()];
        assert_eq!(select_action_index(&actions, &["click", "activate"]), Some(2));
        assert_eq!(select_action_index(&actions, &["open"]), Some(0));
        assert_eq!(select_action_index(&[], &["click"]), None);
    }
}
