//! The GlobalShortcuts portal's backend, as GNOME Shell is GNOME's: a program asks
//! xdg-desktop-portal for shortcuts that work whichever window is in front, and Nekoland,
//! which sees every key before any program does, asks the user once, keeps what was allowed in
//! the configuration beside its own actions' keys, where Settings shows and changes them, and
//! says when they are pressed and let go.

use std::collections::{BTreeMap, HashMap};

use smithay::{input::keyboard::Keycode, reexports::calloop::channel::Sender};
use zbus::{
    interface,
    message::Header,
    object_server::ObjectServer,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value},
};

use shortcuts::{Combo, Granted, Grants};

use super::Event;
use crate::{config, Nekoland};

/// The bus name `data/system/nekoland-shell.portal` gives xdg-desktop-portal for this backend.
pub(super) const NAME: &str = "org.freedesktop.impl.portal.desktop.nekoland.shell";
pub(super) const PATH: &str = "/org/freedesktop/portal/desktop";
const INTERFACE: &str = "org.freedesktop.impl.portal.GlobalShortcuts";
/// What a program with no application ID is called when it asks.
const UNNAMED: &str = "未具名的程式";

/// A shortcut a program asks for: its own ID for it, what it does, and the keys it would like,
/// as the portal writes them: `CTRL+ALT+r`.
#[derive(Clone, Debug)]
pub struct Wanted {
    pub id: String,
    pub description: String,
    pub preferred: String,
}

/// A shortcut as its program is told of it: its ID, what it does, and its keys in words.
pub type Bound = (String, String, String);

/// What the portal is answered with: the shortcuts bound, or None for the user said no.
type Reply = async_channel::Sender<Option<Vec<Bound>>>;

/// The portal's calls, as the D-Bus thread hands them to the compositor.
pub enum Call {
    /// A program opened a session, through `sender`, the portal's own connection.
    Open {
        session: String,
        app_id: String,
        sender: String,
    },
    Close(String),
    Bind {
        session: String,
        wanted: Vec<Wanted>,
        reply: Reply,
    },
    List {
        session: String,
        reply: Reply,
    },
    /// The user said whether a program may have the shortcuts `offered` it, by their IDs.
    Answered {
        session: String,
        wanted: Vec<Wanted>,
        offered: BTreeMap<String, Granted>,
        allowed: bool,
        reply: Reply,
    },
}

/// A program's session, as the portal opened it.
struct Session {
    app_id: String,
    /// The portal's connection it came through; the session ends if that leaves the bus.
    sender: String,
    /// The IDs of the shortcuts it bound and was allowed.
    bound: Vec<String>,
    /// What a program with no application ID was allowed: kept for this session alone, as
    /// nothing would tell it from another such program the next time.
    unnamed: BTreeMap<String, Granted>,
}

/// The programs' sessions, and their shortcuts held down.
#[derive(Default)]
pub struct GlobalShortcuts {
    sessions: HashMap<String, Session>,
    /// The shortcuts each key pressed set off, by session and ID, to be let go with it.
    held: HashMap<Keycode, Vec<(String, String)>>,
}

impl GlobalShortcuts {
    /// The shortcuts the program of `session` was allowed, by their IDs.
    fn grants<'a>(&'a self, all: &'a Grants, session: &str) -> Option<&'a BTreeMap<String, Granted>> {
        static NONE: BTreeMap<String, Granted> = BTreeMap::new();
        let open = self.sessions.get(session)?;
        Some(match open.app_id.as_str() {
            "" => &open.unnamed,
            app_id => all.get(app_id).unwrap_or(&NONE),
        })
    }

    /// The shortcuts `session` bound, as its program is told of them.
    fn bound(&self, all: &Grants, session: &str) -> Option<Vec<Bound>> {
        let grants = self.grants(all, session)?;
        let open = self.sessions.get(session)?;
        Some(
            open.bound
                .iter()
                .filter_map(|id| {
                    let granted = grants.get(id)?;
                    Some((id.clone(), granted.description.clone(), keys_label(granted)))
                })
                .collect(),
        )
    }

    /// The shortcuts `combo` sets off, by session and ID.
    fn pressed(&self, all: &Grants, combo: &Combo) -> Vec<(String, String)> {
        let mut fired = Vec::new();
        for (session, open) in &self.sessions {
            let Some(grants) = self.grants(all, session) else {
                continue;
            };
            for id in &open.bound {
                if grants.get(id).is_some_and(|granted| granted.combos().contains(combo)) {
                    fired.push((session.clone(), id.clone()));
                }
            }
        }
        fired
    }

    /// Whether a session's program was allowed `combo`, for this session alone.
    fn unnamed_have(&self, combo: &Combo) -> bool {
        self.sessions.values().flat_map(|open| open.unnamed.values()).any(|granted| granted.combos().contains(combo))
    }
}

/// A shortcut's keys as its program and the user read them.
fn keys_label(granted: &Granted) -> String {
    granted.combos().iter().map(Combo::menu_label).collect::<Vec<_>>().join(", ")
}

/// The portal's `a(sa{sv})` of shortcuts.
fn shortcut_list(bound: &[Bound]) -> Vec<(String, HashMap<&'static str, Value<'static>>)> {
    bound
        .iter()
        .map(|(id, description, keys)| {
            let details = HashMap::from([
                ("description", Value::from(description.clone())),
                ("trigger_description", Value::from(keys.clone())),
            ]);
            (id.clone(), details)
        })
        .collect()
}

/// org.freedesktop.impl.portal.GlobalShortcuts, which xdg-desktop-portal calls for programs.
pub(super) struct Portal {
    pub(super) events: Sender<Event>,
}

type Answer = (u32, HashMap<&'static str, Value<'static>>);

#[interface(name = "org.freedesktop.impl.portal.GlobalShortcuts")]
impl Portal {
    // The arguments are the D-Bus method's, owned as zbus reads them off the message.
    #[allow(clippy::needless_pass_by_value)]
    async fn create_session(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        app_id: String,
        _options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> Answer {
        let session = session_handle.to_string();
        // The portal closes the session on this object, when the program does or leaves.
        let closer = SessionObject {
            events: self.events.clone(),
        };
        if let Err(err) = server.at(session_handle, closer).await {
            tracing::warn!("global shortcuts session {session}: {err}");
            return (2, HashMap::new());
        }
        let sender = header.sender().map(ToString::to_string).unwrap_or_default();
        let _ = self.events.send(Event::Portal(Call::Open { session, app_id, sender }));
        (0, HashMap::new())
    }

    // The arguments are the D-Bus method's, owned as zbus reads them off the message.
    #[allow(clippy::needless_pass_by_value)]
    async fn bind_shortcuts(
        &self,
        _handle: OwnedObjectPath,
        session_handle: OwnedObjectPath,
        shortcuts: Vec<(String, HashMap<String, OwnedValue>)>,
        _parent_window: String,
        _options: HashMap<String, OwnedValue>,
    ) -> Answer {
        let wanted = shortcuts
            .into_iter()
            .map(|(id, details)| {
                let text = |key: &str| {
                    details.get(key).and_then(|value| String::try_from(value.clone()).ok()).unwrap_or_default()
                };
                Wanted {
                    description: text("description"),
                    preferred: text("preferred_trigger"),
                    id,
                }
            })
            .collect();
        let (reply, answer) = async_channel::bounded(1);
        let call = Call::Bind {
            session: session_handle.to_string(),
            wanted,
            reply,
        };
        self.ask(call, &answer).await
    }

    // The arguments are the D-Bus method's, owned as zbus reads them off the message.
    #[allow(clippy::needless_pass_by_value)]
    async fn list_shortcuts(&self, _handle: OwnedObjectPath, session_handle: OwnedObjectPath) -> Answer {
        let (reply, answer) = async_channel::bounded(1);
        let call = Call::List {
            session: session_handle.to_string(),
            reply,
        };
        self.ask(call, &answer).await
    }

    // zbus calls it as a method of the object it serves, so it takes the object though it needs nothing of it.
    #[allow(clippy::unused_self)]
    #[zbus(property)]
    fn version(&self) -> u32 {
        1
    }
}

impl Portal {
    /// Hands `call` to the compositor and answers with what it says: 0 and the shortcuts, 1
    /// for the user said no or the session is gone, 2 for a compositor that cannot answer.
    async fn ask(&self, call: Call, answer: &async_channel::Receiver<Option<Vec<Bound>>>) -> Answer {
        if self.events.send(Event::Portal(call)).is_err() {
            return (2, HashMap::new());
        }
        match answer.recv().await {
            Ok(Some(bound)) => (0, HashMap::from([("shortcuts", Value::from(shortcut_list(&bound)))])),
            Ok(None) => (1, HashMap::new()),
            Err(_) => (2, HashMap::new()),
        }
    }
}

/// org.freedesktop.impl.portal.Session, at each session's path.
struct SessionObject {
    events: Sender<Event>,
}

#[interface(name = "org.freedesktop.impl.portal.Session")]
impl SessionObject {
    // zbus hands the header by value.
    #[allow(clippy::needless_pass_by_value)]
    fn close(&self, #[zbus(header)] header: Header<'_>) {
        if let Some(path) = header.path() {
            let _ = self.events.send(Event::Portal(Call::Close(path.to_string())));
        }
    }

    // zbus calls it as a method of the object it serves, so it takes the object though it needs nothing of it.
    #[allow(clippy::unused_self)]
    #[zbus(property)]
    fn version(&self) -> u32 {
        1
    }
}

impl super::Bus {
    /// Tells the portal a program's shortcut was pressed or let go: `Activated` or
    /// `Deactivated`, at `time` in milliseconds.
    fn shortcut_signal(&self, member: &str, (session, id): &(String, String), time: u64) {
        let Ok(path) = ObjectPath::try_from(session.as_str()) else {
            return;
        };
        let options: HashMap<&str, Value<'_>> = HashMap::new();
        if let Err(err) = self.connection.emit_signal(None::<()>, PATH, INTERFACE, member, &(path, id, time, options)) {
            tracing::warn!("global shortcut {id}: {err}");
        }
    }

    /// Tells the portal the keys of a session's shortcuts changed.
    fn shortcuts_changed(&self, session: &str, bound: &[Bound]) {
        let Ok(path) = ObjectPath::try_from(session) else {
            return;
        };
        let body = (path, shortcut_list(bound));
        if let Err(err) = self.connection.emit_signal(None::<()>, PATH, INTERFACE, "ShortcutsChanged", &body) {
            tracing::warn!("global shortcuts of {session}: {err}");
        }
    }

    /// Takes a session's object off the bus, on a thread of its own: the D-Bus thread may be
    /// in a call waiting on the compositor.
    fn forget_session(&self, session: String) {
        let connection = self.connection.clone();
        let spawned = std::thread::Builder::new().name("nekoland-portal".into()).spawn(move || {
            if let Err(err) = connection.object_server().remove::<SessionObject, _>(session.as_str()) {
                tracing::debug!("global shortcuts session {session}: {err}");
            }
        });
        if let Err(err) = spawned {
            tracing::warn!("global shortcuts session left on the bus: {err}");
        }
    }
}

impl Nekoland {
    /// Does what the portal asked, or what the user answered.
    pub fn portal_call(&mut self, call: Call) {
        match call {
            Call::Open { session, app_id, sender } => {
                let open = Session {
                    app_id,
                    sender,
                    bound: Vec::new(),
                    unnamed: BTreeMap::new(),
                };
                self.global_shortcuts.sessions.insert(session, open);
            }
            Call::Close(session) => self.close_portal_sessions(|path, _| *path == session),
            Call::Bind { session, wanted, reply } => self.bind_global_shortcuts(session, wanted, reply),
            Call::List { session, reply } => {
                let _ = reply.try_send(self.global_shortcuts.bound(&self.config.global_shortcuts, &session));
            }
            Call::Answered {
                session,
                wanted,
                offered,
                allowed,
                reply,
            } => {
                if allowed {
                    self.grant_global_shortcuts(&session, offered);
                }
                self.finish_binding(&session, &wanted, &reply);
            }
        }
    }

    /// Ends the sessions `closed` picks, by their paths: their shortcuts are no longer
    /// listened for.
    fn close_portal_sessions(&mut self, closed: impl Fn(&String, &Session) -> bool) {
        let gone: Vec<String> = self
            .global_shortcuts
            .sessions
            .iter()
            .filter(|(path, open)| closed(path, open))
            .map(|(path, _)| path.clone())
            .collect();
        for session in gone {
            self.global_shortcuts.sessions.remove(&session);
            for fired in self.global_shortcuts.held.values_mut() {
                fired.retain(|(held, _)| *held != session);
            }
            if let Some(bus) = &self.menu_bar.bus {
                bus.forget_session(session);
            }
        }
    }

    /// The sessions the portal opened through the connection `name`, which left the bus.
    pub fn portal_gone(&mut self, name: &str) {
        self.close_portal_sessions(|_, open| open.sender == name);
    }

    /// Binds what a session's program asks for: at once what it was allowed before, and the
    /// rest once the user says it may have them, with the keys it would like where those are
    /// free.
    fn bind_global_shortcuts(&mut self, session: String, wanted: Vec<Wanted>, reply: Reply) {
        let Some(grants) = self.global_shortcuts.grants(&self.config.global_shortcuts, &session) else {
            let _ = reply.try_send(None);
            return;
        };
        let new: Vec<&Wanted> = wanted.iter().filter(|wanted| !grants.contains_key(&wanted.id)).collect();
        if new.is_empty() {
            self.finish_binding(&session, &wanted, &reply);
            return;
        }
        let mut offered: BTreeMap<String, Granted> = BTreeMap::new();
        let mut lines = Vec::new();
        for asked in new {
            let preferred = Combo::parse(&asked.preferred);
            let free = preferred.clone().filter(|combo| {
                combo.may_be_shortcut()
                    && self.global_key_free(combo)
                    && !offered.values().any(|granted| granted.combos().contains(combo))
            });
            let description = if asked.description.is_empty() { &asked.id } else { &asked.description };
            let keys = match (&free, &preferred) {
                (Some(combo), _) => combo.menu_label(),
                (None, Some(combo)) => format!("沒有按鍵（{} 已有其他用途）", combo.menu_label()),
                (None, None) => "沒有按鍵".to_string(),
            };
            lines.push(format!("{description}：{keys}"));
            let granted = Granted {
                description: description.clone(),
                keys: free.iter().map(Combo::to_string).collect(),
            };
            offered.insert(asked.id.clone(), granted);
        }
        let app_id = self.global_shortcuts.sessions.get(&session).map(|open| open.app_id.clone()).unwrap_or_default();
        let name = match app_id.as_str() {
            "" => UNNAMED.to_string(),
            app_id => self.apps.info(app_id).name.clone().filter(|name| !name.is_empty()).unwrap_or_else(|| app_id.to_string()),
        };
        let Some(events) = self.events.clone() else {
            let _ = reply.try_send(None);
            return;
        };
        let answered = move |allowed| Call::Answered { session, wanted, offered, allowed, reply };
        ask_user(&events, &name, &lines.join("\n"), answered);
    }

    /// Whether no action and no application has `combo`, nor do applications take it for
    /// one of their own actions.
    fn global_key_free(&self, combo: &Combo) -> bool {
        shortcuts::find(&self.shortcut_bindings, combo).is_none()
            && !shortcuts::is_usual_app_key(combo)
            && shortcuts::granted_holder(&self.config.global_shortcuts, combo, None).is_none()
            && !self.global_shortcuts.unnamed_have(combo)
    }

    /// Keeps what a session's program was allowed: in the configuration, or for a program
    /// with no application ID, with the session.
    fn grant_global_shortcuts(&mut self, session: &str, offered: BTreeMap<String, Granted>) {
        let Some(open) = self.global_shortcuts.sessions.get_mut(session) else {
            return;
        };
        if open.app_id.is_empty() {
            open.unnamed.extend(offered);
            return;
        }
        let mut grants = self.config.global_shortcuts.clone();
        grants.entry(open.app_id.clone()).or_default().extend(offered);
        let saved = toml::Value::try_from(&grants)
            .map_err(|err| err.to_string())
            .and_then(|value| config::set(&format!("global_shortcuts = {value}")));
        match saved {
            Ok(()) => self.reload_config(),
            // Kept for this session at least.
            Err(err) => {
                tracing::warn!("global shortcuts not saved: {err}");
                self.config.global_shortcuts = grants;
            }
        }
    }

    /// Binds those of `wanted` the session's program was allowed, and answers the portal with
    /// them, or with None when it was allowed none.
    fn finish_binding(&mut self, session: &str, wanted: &[Wanted], reply: &Reply) {
        let Some(grants) = self.global_shortcuts.grants(&self.config.global_shortcuts, session) else {
            let _ = reply.try_send(None);
            return;
        };
        let bound: Vec<String> =
            wanted.iter().filter(|wanted| grants.contains_key(&wanted.id)).map(|wanted| wanted.id.clone()).collect();
        let refused = bound.is_empty() && !wanted.is_empty();
        if let Some(open) = self.global_shortcuts.sessions.get_mut(session) {
            open.bound = bound;
        }
        let answer = self.global_shortcuts.bound(&self.config.global_shortcuts, session).filter(|_| !refused);
        let _ = reply.try_send(answer);
    }

    /// Tells the programs whose shortcuts' keys changed in the configuration, which `old` was.
    pub fn global_shortcuts_reloaded(&self, old: &Grants) {
        let Some(bus) = &self.menu_bar.bus else {
            return;
        };
        let new = &self.config.global_shortcuts;
        for (session, open) in &self.global_shortcuts.sessions {
            if open.app_id.is_empty() || open.bound.is_empty() || old.get(&open.app_id) == new.get(&open.app_id) {
                continue;
            }
            if let Some(bound) = self.global_shortcuts.bound(new, session) {
                bus.shortcuts_changed(session, &bound);
            }
        }
    }

    /// Sets off the programs' shortcuts `combo` is, pressed with the key `code`; whether
    /// there were any.
    pub fn press_global_shortcuts(&mut self, combo: &Combo, code: Keycode) -> bool {
        let fired = self.global_shortcuts.pressed(&self.config.global_shortcuts, combo);
        if fired.is_empty() {
            return false;
        }
        let time = self.start_time.elapsed().as_millis() as u64;
        if let Some(bus) = &self.menu_bar.bus {
            for shortcut in &fired {
                bus.shortcut_signal("Activated", shortcut, time);
            }
        }
        self.global_shortcuts.held.insert(code, fired);
        true
    }

    /// Lets go the programs' shortcuts the key `code` set off.
    pub fn release_global_shortcuts(&mut self, code: Keycode) {
        let Some(fired) = self.global_shortcuts.held.remove(&code) else {
            return;
        };
        let time = self.start_time.elapsed().as_millis() as u64;
        if let Some(bus) = &self.menu_bar.bus {
            for shortcut in &fired {
                bus.shortcut_signal("Deactivated", shortcut, time);
            }
        }
    }

    /// The programs' shortcuts with their keys, by program name, for the menu bar: the
    /// program's application ID and each shortcut's ID, what it does and its keys.
    pub fn global_shortcut_map(&mut self) -> Vec<(String, String, Vec<(String, String, String)>)> {
        let apps = &mut self.apps;
        self.config
            .global_shortcuts
            .iter()
            .map(|(app_id, shortcuts)| {
                let rows: Vec<_> = shortcuts
                    .iter()
                    .filter(|(_, granted)| !granted.keys.is_empty())
                    .map(|(id, granted)| (id.clone(), granted.description.clone(), keys_label(granted)))
                    .collect();
                (app_id, rows)
            })
            .filter(|(_, rows)| !rows.is_empty())
            .map(|(app_id, rows)| {
                let name = apps.info(app_id).name.clone().filter(|name| !name.is_empty()).unwrap_or_else(|| app_id.clone());
                (app_id.clone(), name, rows)
            })
            .collect()
    }

    /// Sets off a program's shortcut as its keys would, from the menu bar: pressed and let go.
    pub fn run_global_shortcut(&self, app_id: &str, id: &str) {
        let Some(bus) = &self.menu_bar.bus else {
            return;
        };
        let time = self.start_time.elapsed().as_millis() as u64;
        for (session, open) in &self.global_shortcuts.sessions {
            if open.app_id == app_id && open.bound.iter().any(|bound| bound == id) {
                let shortcut = (session.clone(), id.to_string());
                bus.shortcut_signal("Activated", &shortcut, time);
                bus.shortcut_signal("Deactivated", &shortcut, time);
            }
        }
    }

    /// Whether a program of `app_id` is listening for its shortcuts.
    pub fn global_shortcuts_listened(&self, app_id: &str) -> bool {
        self.global_shortcuts.sessions.values().any(|open| open.app_id == app_id && !open.bound.is_empty())
    }
}

/// Asks the user whether `name` may have the shortcuts `lines` lists, in a dialog, and hands
/// the compositor what `answered` makes of the answer.
fn ask_user(events: &Sender<Event>, name: &str, lines: &str, answered: impl FnOnce(bool) -> Call + Send + 'static) {
    let events = events.clone();
    let (name, lines) = (name.to_string(), lines.to_string());
    let spawned = std::thread::Builder::new().name("nekoland-portal-ask".into()).spawn(move || {
        let mut dialog = std::process::Command::new("nekoland-confirm");
        dialog.args(["global-shortcuts", &name, &lines]);
        // The dialog answers by how it ends: allowed only when it says so.
        let allowed = config::ends_with_us(&mut dialog)
            .status()
            .inspect_err(|err| tracing::warn!("nekoland-confirm: {err}"))
            .is_ok_and(|status| status.success());
        let _ = events.send(Event::Portal(answered(allowed)));
    });
    if let Err(err) = spawned {
        tracing::warn!("global shortcuts not asked about: {err}");
    }
}
