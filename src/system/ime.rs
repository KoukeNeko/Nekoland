//! The input method for what Nekoland types into itself: the applications' search field and
//! a folder's name. It talks to Fcitx 5 over D-Bus, as the GTK and Qt input method modules
//! do: keys go to an input context, and what it commits, the text being composed and its
//! candidates come back, the candidates to be drawn by Nekoland. Keys it does not take come
//! back too, to be handled as typed.

use std::{
    sync::{mpsc, Mutex},
    time::{Duration, Instant},
};

use smithay::reexports::calloop::channel::Sender;
use zbus::{blocking::MessageIterator, zvariant::OwnedObjectPath, MatchRule};

use crate::dbus::Event;

const FCITX: &str = "org.fcitx.Fcitx5";
const INPUT_METHOD: &str = "org.fcitx.Fcitx.InputMethod1";
const INPUT_CONTEXT: &str = "org.fcitx.Fcitx.InputContext1";
/// The text being composed, formatted; and the candidates drawn by the client, not Fcitx.
const CAPABILITIES: u64 = (1 << 1) | (1 << 4) | (1 << 39);

/// A key as Fcitx takes it: its symbol, its X key code, and the X modifier mask.
#[derive(Clone, Copy)]
pub struct Key {
    pub keysym: u32,
    pub keycode: u32,
    pub state: u32,
    pub release: bool,
    pub time: u32,
}

pub enum Request {
    /// A view that takes text opened: what one before it left composing is dropped.
    Focus,
    Key(Key),
}

/// What to choose from, the one lit, and a note such as the page.
pub type Candidates = (Vec<String>, Option<usize>, String);

/// What the input method says.
#[derive(Debug, Clone, PartialEq)]
pub enum ImeEvent {
    /// Text to put in, as typed.
    Commit(String),
    /// The text being composed, empty when there is none.
    Preedit(String),
    /// What to choose from; nothing when the list is empty.
    Candidates(Option<Candidates>),
    /// A key the input method did not take, to be handled as it would be without one.
    Key(u32),
    /// Fcitx is not there, or no longer: the next key looks for it again.
    Gone,
}

pub struct Ime {
    requests: mpsc::Sender<Request>,
}

impl Ime {
    /// False when the input method has gone, as when Fcitx restarts: another is needed.
    pub fn send(&self, request: Request) -> bool {
        self.requests.send(request).is_ok()
    }
}

/// How long after Fcitx was not there it is not looked for again: each key would start a
/// thread and a new connection to the bus.
const FCITX_RETRY: Duration = Duration::from_secs(5);

/// How long Fcitx has to answer a call.
const FCITX_TIMEOUT: Duration = Duration::from_secs(1);

/// A connection to Fcitx and the input context made on it.
type Connected = (zbus::blocking::Connection, OwnedObjectPath);

/// When Fcitx was last looked for and not there.
static MISSED: Mutex<Option<Instant>> = Mutex::new(None);

/// Starts a thread that connects to Fcitx, makes an input context and hands it the keys sent
/// meanwhile and after. None when Fcitx was not there a moment ago. The thread says
/// `ImeEvent::Gone` when Fcitx is not there or has gone.
pub fn start(events: Sender<Event>) -> Option<Ime> {
    start_with(events, connect)
}

/// start, connecting as connect does.
fn start_with(
    events: Sender<Event>,
    connect: impl FnOnce(&Sender<Event>) -> Option<Connected> + Send + 'static,
) -> Option<Ime> {
    if MISSED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_some_and(|at| at.elapsed() < FCITX_RETRY)
    {
        return None;
    }
    let (requests, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("nekoland-ime".into())
        .spawn(move || {
            // Connected here, not on the compositor's thread, which a Fcitx that froze would
            // hold for as long as it is given to answer.
            match connect(&events) {
                Some((connection, path)) => serve(&connection, &path, &receiver, &events),
                None => *MISSED.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Instant::now()),
            }
            // Keys sent while connecting or before Fcitx died go out before `Gone`, so a key
            // pressed right after the compositor drops `Ime` cannot jump ahead of them.
            while let Ok(request) = receiver.try_recv() {
                typed_without(&request, &events);
            }
            let _ = events.send(Event::Ime(ImeEvent::Gone));
            for request in receiver {
                typed_without(&request, &events);
            }
        })
        .inspect_err(|err| tracing::warn!("input method: {err}"))
        .ok()?;
    Some(Ime { requests })
}

/// A key pressed is typed as it would be without the input method.
fn typed_without(request: &Request, events: &Sender<Event>) {
    if let Request::Key(key) = request {
        if !key.release {
            let _ = events.send(Event::Ime(ImeEvent::Key(key.keysym)));
        }
    }
}

/// A connection to Fcitx and the input context made on it, whose signals a thread passes on.
fn connect(events: &Sender<Event>) -> Option<Connected> {
    let connection = zbus::blocking::connection::Builder::session()
        .and_then(|builder| builder.method_timeout(FCITX_TIMEOUT).build())
        .inspect_err(|err| tracing::warn!("input method: {err}"))
        .ok()?;
    let reply = connection
        .call_method(
            Some(FCITX),
            "/org/freedesktop/portal/inputmethod",
            Some(INPUT_METHOD),
            "CreateInputContext",
            &(vec![("program", "nekoland")],),
        )
        .inspect_err(|err| tracing::warn!("input method: {err}"))
        .ok()?;
    let (path, _uuid): (OwnedObjectPath, Vec<u8>) = reply.body().deserialize().ok()?;
    if let Err(err) = connection.call_method(
        Some(FCITX),
        path.as_str(),
        Some(INPUT_CONTEXT),
        "SetCapability",
        &(CAPABILITIES,),
    ) {
        tracing::warn!("input method: {err}");
    }

    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(INPUT_CONTEXT)
        .ok()?
        .path(path.clone())
        .ok()?
        .build();
    let signals = MessageIterator::for_match_rule(rule, &connection, Some(64)).ok()?;
    let signal_events = events.clone();
    std::thread::Builder::new()
        .name("nekoland-ime-signals".into())
        .spawn(move || {
            for message in signals.flatten() {
                if let Some(event) = signal_event(&message) {
                    let _ = signal_events.send(Event::Ime(event));
                }
            }
        })
        .ok()?;
    Some((connection, path))
}

/// Hands the input context each request until Fcitx no longer answers or no more are sent.
fn serve(
    connection: &zbus::blocking::Connection,
    path: &OwnedObjectPath,
    requests: &mpsc::Receiver<Request>,
    events: &Sender<Event>,
) {
    let context = |method: &str| {
        connection.call_method(Some(FCITX), path.as_str(), Some(INPUT_CONTEXT), method, &()).map(drop)
    };
    let focus = || context("Reset").and_then(|()| context("FocusIn"));
    // A context made after a view said it takes keys has not heard it.
    let mut focused = false;
    for request in requests {
        let result = match &request {
            Request::Focus => focus(),
            Request::Key(key) => if focused { Ok(()) } else { focus() }
                .and_then(|()| {
                    connection.call_method(
                        Some(FCITX),
                        path.as_str(),
                        Some(INPUT_CONTEXT),
                        "ProcessKeyEvent",
                        &(key.keysym, key.keycode, key.state, key.release, key.time),
                    )
                })
                .and_then(|reply| reply.body().deserialize::<bool>())
                .map(|handled| {
                    if !handled && !key.release {
                        let _ = events.send(Event::Ime(ImeEvent::Key(key.keysym)));
                    }
                }),
        };
        focused = true;
        // The context is gone with Fcitx; the key is typed as it would be without it, and
        // the next one starts another.
        if let Err(err) = result {
            tracing::warn!("input method: {err}");
            typed_without(&request, events);
            return;
        }
    }
}

/// What a signal of Fcitx's input context tells, when it is one Nekoland shows.
fn signal_event(message: &zbus::Message) -> Option<ImeEvent> {
    let member = message
        .header()
        .member()
        .map(std::string::ToString::to_string)
        .unwrap_or_default();
    let body = message.body();
    match member.as_str() {
        "CommitString" => body.deserialize::<String>().ok().map(ImeEvent::Commit),
        "UpdateFormattedPreedit" => {
            body.deserialize::<(Vec<(String, i32)>, i32)>()
                .ok()
                .map(|(parts, _)| {
                    ImeEvent::Preedit(parts.into_iter().map(|(text, _)| text).collect())
                })
        }
        "UpdateClientSideUI" => body
            .deserialize::<(
                Vec<(String, i32)>,
                i32,
                Vec<(String, i32)>,
                Vec<(String, i32)>,
                Vec<(String, String)>,
                i32,
                i32,
                bool,
                bool,
            )>()
            .ok()
            .map(|(_, _, aux_up, aux_down, candidates, index, ..)| {
                let note = aux_up.into_iter().chain(aux_down).map(|(text, _)| text).collect();
                let candidates: Vec<String> =
                    candidates.into_iter().map(|(_, text)| text).collect();
                ImeEvent::Candidates(
                    (!candidates.is_empty())
                        .then(|| (candidates, usize::try_from(index).ok(), note)),
                )
            }),
        // Fcitx gives a key back that it handled only in part.
        "ForwardKey" => body
            .deserialize::<(u32, u32, bool)>()
            .ok()
            .filter(|(_, _, release)| !release)
            .map(|(keysym, ..)| ImeEvent::Key(keysym)),
        _ => None,
    }
}

impl crate::state::Nekoland {
    /// Hands a key to the input method while the applications' text field or a name being
    /// typed on the desktop takes keys; a letter typed in the overview opens the
    /// applications first, as typing there does. Returns whether the key went to it.
    pub fn ime_key(
        &mut self,
        modifiers: &smithay::input::keyboard::ModifiersState,
        keysym: &smithay::input::keyboard::KeysymHandle<'_>,
        pressed: bool,
        time: u32,
    ) -> bool {
        use smithay::input::keyboard::Keysym;
        let sym = keysym.modified_sym();
        // Ctrl+Space switches the input method; other shortcuts stay the compositor's.
        let naming_desktop = self.overview.as_ref().is_some_and(|overview| overview.renaming.is_some());
        let renaming = self.notices.replying.is_some()
            || self.desktop.renaming.is_some()
            || self.hover.note_mut().is_some()
            || naming_desktop;
        let typing = (self.overview.is_some() || renaming)
            && self.menu_bar.menu().is_none()
            && !(modifiers.alt || modifiers.logo)
            && (!modifiers.ctrl || sym == Keysym::space);
        if !typing {
            return false;
        }
        if !renaming && !self.apps_shown() {
            if !(pressed && sym.key_char().is_some_and(|character| !character.is_control())) {
                return false;
            }
            self.show_apps("");
        }
        if self.ime.is_none() {
            self.ime = self.events.clone().and_then(start);
        }
        let Some(ime) = &self.ime else {
            return false;
        };
        let (naming, apps) = match self.overview.as_mut() {
            Some(overview) => (overview.renaming.as_mut(), overview.apps.as_mut()),
            None => (None, None),
        };
        let reply = self.notices.replying.as_mut().map(|reply| &mut reply.field);
        let focused = match (reply.or_else(|| self.hover.note_mut()), &mut self.desktop.renaming, naming, apps) {
            (Some(note), ..) => &mut note.ime_focused,
            (None, Some(rename), ..) => &mut rename.ime_focused,
            (None, None, Some(naming), _) => &mut naming.ime_focused,
            (None, None, None, Some(apps)) => &mut apps.ime_focused,
            (None, None, None, None) => return false,
        };
        let state = u32::from(modifiers.shift)
            | u32::from(modifiers.caps_lock) << 1
            | u32::from(modifiers.ctrl) << 2
            | u32::from(modifiers.logo) << 6;
        let sent = (*focused || ime.send(Request::Focus))
            && ime.send(Request::Key(Key {
                keysym: sym.raw(),
                keycode: keysym.raw_code().raw(),
                state,
                release: !pressed,
                time,
            }));
        *focused = sent;
        if !sent {
            self.ime = None;
        }
        sent
    }

    /// What the input method says goes into the name being typed on the desktop, or else
    /// the applications' text field.
    pub fn ime_event(&mut self, event: ImeEvent) {
        use smithay::input::keyboard::Keysym;
        if event == ImeEvent::Gone {
            self.ime = None;
            return;
        }
        if self.notices.replying.is_some() {
            self.notice_reply_ime(event);
            return;
        }
        if let Some(note) = self.hover.note_mut() {
            match event {
                ImeEvent::Commit(text) => self.hover_note_commit(&text),
                ImeEvent::Key(raw) => {
                    let sym = Keysym::from(raw);
                    self.hover_key(sym, sym.key_char());
                }
                ImeEvent::Preedit(text) => note.preedit = text,
                ImeEvent::Candidates(candidates) => self.hover.candidates = candidates,
                ImeEvent::Gone => {}
            }
            return;
        }
        if let Some(rename) = self.desktop.renaming.as_mut() {
            match event {
                ImeEvent::Commit(text) => self.rename_commit(&text),
                ImeEvent::Key(raw) => {
                    let sym = Keysym::from(raw);
                    self.rename_key(sym, sym.key_char());
                }
                ImeEvent::Preedit(text) => rename.preedit = text,
                ImeEvent::Candidates(candidates) => self.desktop.candidates = candidates,
                ImeEvent::Gone => {}
            }
            return;
        }
        if self.overview.as_ref().is_some_and(|overview| overview.renaming.is_some()) {
            self.overview_rename_ime(event);
            return;
        }
        match event {
            ImeEvent::Commit(text) => {
                for character in text.chars() {
                    self.apps_key(Keysym::NoSymbol, Some(character));
                }
            }
            ImeEvent::Key(raw) => {
                let sym = Keysym::from(raw);
                self.apps_key(sym, sym.key_char());
            }
            ImeEvent::Preedit(text) => {
                if let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) {
                    apps.preedit = text;
                }
            }
            ImeEvent::Candidates(candidates) => {
                if let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) {
                    apps.candidates = candidates;
                }
            }
            ImeEvent::Gone => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::reexports::calloop::{channel, EventLoop};

    #[test]
    fn without_fcitx_the_keys_sent_meanwhile_are_typed_in_order_before_it_is_said_gone() {
        *MISSED.lock().unwrap() = None;
        let (send, events) = channel::channel();
        let (queued, wait_queued) = mpsc::channel();
        let ime = start_with(send, move |_| {
            let _ = wait_queued.recv();
            None
        })
        .unwrap();
        let key = |keysym, release| Request::Key(Key { keysym, keycode: 0, state: 0, release, time: 0 });
        // Sent while the thread is still connecting to Fcitx.
        assert!(ime.send(Request::Focus));
        for keysym in [97, 98] {
            assert!(ime.send(key(keysym, false)));
            assert!(ime.send(key(keysym, true)));
        }
        queued.send(()).unwrap();
        drop(ime);
        let mut event_loop = EventLoop::<Vec<ImeEvent>>::try_new().unwrap();
        event_loop
            .handle()
            .insert_source(events, |event, (), said| {
                if let channel::Event::Msg(Event::Ime(event)) = event {
                    said.push(event);
                }
            })
            .unwrap();
        let mut said = Vec::new();
        for _ in 0..50 {
            if said.len() >= 3 {
                break;
            }
            event_loop.dispatch(Duration::from_millis(100), &mut said).unwrap();
        }
        assert_eq!(said, [ImeEvent::Key(97), ImeEvent::Key(98), ImeEvent::Gone]);
        // Not looked for again at the next key.
        assert!(MISSED.lock().unwrap().is_some());
    }
}
