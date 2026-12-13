//! `nekoland-koukedrop`: KoukeDrop, files to and from the devices nearby as the Mac's AirDrop
//! moves them: iPhones, iPads and Macs over AirDrop's own protocol, through owly, and
//! Android devices over Quick Share, through rquickshare. One program stays running while this
//! computer may be found or a transfer is on: its window lists the devices nearby to drop files
//! on, `--share` opens the sheet that sends chosen files, and a device asking to send is shown as
//! a notification to accept or decline, as the Mac shows it.
//!
//! The control center's tile and Settings read what it is doing from a small file in the
//! runtime folder (`state_text`), and set it through its command line, which reaches the program
//! already running: `--discoverable off|everyone`, `--share PATH...`, `--reload`.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::PathBuf,
    rc::{Rc, Weak},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use adw::prelude::*;
use gtk::{gio, glib};

use common::atomic_write;
mod engine;
use common::radius;
mod view;

use engine::{Engine, Event, Kind, Protocol, SendState};

const APP_ID: &str = "io.github.koukeneko.Nekoland.KoukeDrop";
/// How long everyone may find this computer once allowed, as the Mac's "Everyone for 10 Minutes".
const EVERYONE_FOR: Duration = Duration::from_secs(10 * 60);
/// The notification server's reasons: closed by the person.
const DISMISSED: u32 = 2;

/// A device found nearby.
pub struct Peer {
    /// The protocol and the engine's id, which together name it.
    pub key: String,
    pub protocol: Protocol,
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// "iPhone", "Android" and so on, or nothing.
    pub platform: &'static str,
}

/// Files being sent to a device, the latest to each shown on its tile.
pub struct Sending {
    pub peer: String,
    pub state: SendState,
    pub done: u64,
    pub total: u64,
    /// The code Quick Share has both screens show.
    pub pin: Option<String>,
}

impl Sending {
    pub fn fraction(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            (self.done as f64 / self.total as f64).clamp(0.0, 1.0)
        }
    }
}

/// A device's request to send here.
struct Asking {
    sender: String,
    files: Vec<String>,
    asked_url: Option<String>,
    notification: u32,
    answered: bool,
    /// The last tenth of the way told, so the notification is not replaced at every block.
    told: u64,
}

/// What Settings keeps in koukedrop.toml.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub airdrop: bool,
    pub quickshare: bool,
    pub simulate: bool,
}

impl Config {
    fn path() -> PathBuf {
        glib::user_config_dir().join("nekoland/koukedrop.toml")
    }

    fn parse(text: &str) -> Config {
        let table: toml::Table = text.parse().unwrap_or_default();
        let flag = |key: &str, default: bool| table.get(key).and_then(toml::Value::as_bool).unwrap_or(default);
        Config {
            airdrop: flag("airdrop", true),
            quickshare: flag("quickshare", true),
            // A test session pretends the devices, as there is no Wi-Fi card to find them with.
            simulate: flag("simulate", false) || std::env::var_os("NEKOLAND_KOUKEDROP_SIMULATE").is_some(),
        }
    }

    fn load() -> Config {
        Config::parse(&std::fs::read_to_string(Config::path()).unwrap_or_default())
    }
}

/// What the control center and Settings read, a `key=value` a line, with why AirDrop's card
/// is not there when owly said.
fn state_text(until: Option<u64>, radio: &str, reason: Option<&str>) -> String {
    let mut text = match until {
        Some(until) => format!("mode=everyone\nuntil={until}\nradio={radio}\n"),
        None => format!("mode=off\nuntil=0\nradio={radio}\n"),
    };
    if let Some(reason) = reason {
        text.push_str(&format!("reason={}\n", reason.replace('\n', " ")));
    }
    text
}

/// The engines' radios as one word: whether AirDrop's card is there, or Quick Share alone.
fn radio_summary(radios: &HashMap<Protocol, String>) -> &'static str {
    let is = |protocol, radio: &str| radios.get(&protocol).is_some_and(|said| said == radio);
    if is(Protocol::AirDrop, "simulated") {
        "simulated"
    } else if is(Protocol::AirDrop, "awdl") {
        "awdl"
    } else if is(Protocol::QuickShare, "lan") {
        "lan"
    } else {
        "none"
    }
}

/// What a request to send says, as the Mac words it: who, and what.
/// How much of a link the question about it shows.
const LINK_SHOWN: usize = 120;

/// Whether a link shared is one a browser opens. Any other, as `file:` or `smb:` or a
/// program's own, would start whatever handles it for a stranger nearby.
fn is_web_link(url: &str) -> bool {
    let scheme = url.split_once("://").map_or("", |(scheme, _)| scheme);
    scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
}

/// Normalizes control characters and caps the link length shown in notifications.
fn shown_link(url: &str) -> String {
    let clean: String = url.chars().map(|ch| if ch.is_control() { ' ' } else { ch }).collect();
    let mut chars = clean.trim().chars();
    let head: String = chars.by_ref().take(LINK_SHOWN).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// Whether a received link was both shown at the ask and is an http/https web link.
fn should_open_link(asked_url: Option<&str>, received_url: &str) -> bool {
    is_web_link(received_url) && asked_url == Some(received_url)
}

fn ask_body(sender: &str, files: &[String], url: Option<&str>, text: Option<&str>, pin: Option<&str>) -> String {
    let what = match (url, text, files) {
        // Shown, so that accepting it is accepting that address.
        (Some(url), _, _) => format!("一個連結：{}", shown_link(url)),
        (None, Some(_), []) => "一段文字".to_owned(),
        (_, _, [one]) => format!("「{one}」"),
        (_, _, many) => format!(" {} 個項目", many.len()),
    };
    let mut body = format!("「{sender}」想要分享{what}。");
    if let Some(pin) = pin {
        body.push_str(&format!("\n請確認對方畫面上的 PIN 碼是 {pin}。"));
    }
    body
}

fn received_body(sender: &str, paths: &[String]) -> String {
    match paths {
        [one] => {
            let name = std::path::Path::new(one).file_name().map(|name| name.to_string_lossy().into_owned());
            format!("已從「{sender}」收到「{}」。", name.unwrap_or_default())
        }
        many => format!("已從「{sender}」收到 {} 個項目。", many.len()),
    }
}

fn now_seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// This computer's name as devices show it: the one set for people to read, else the host's.
fn computer_name() -> String {
    std::fs::read_to_string("/etc/machine-info")
        .ok()
        .and_then(|info| {
            info.lines()
                .find_map(|line| line.strip_prefix("PRETTY_HOSTNAME="))
                .map(|name| name.trim_matches('"').to_owned())
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| glib::host_name().to_string())
}

pub struct Shared {
    app: adw::Application,
    config: RefCell<Config>,
    engines: RefCell<Vec<Engine>>,
    radios: RefCell<HashMap<Protocol, String>>,
    /// Why AirDrop's engine has no radio, as owly said.
    airdrop_reason: RefCell<Option<String>>,
    pub peers: RefCell<Vec<Peer>>,
    /// By the send's id, which the engines name it by.
    pub sends: RefCell<HashMap<String, Sending>>,
    asks: RefCell<HashMap<(Protocol, String), Asking>>,
    /// Until when everyone may find this computer; None while no one may.
    until: Cell<Option<u64>>,
    off_timer: RefCell<Option<glib::SourceId>>,
    views: RefCell<Vec<Weak<view::Peers>>>,
    next_send: Cell<u64>,
    hold: RefCell<Option<gio::ApplicationHoldGuard>>,
    bus: Option<gio::DBusConnection>,
    /// The notification each request is shown as, by its id.
    notified: RefCell<HashMap<u32, (Protocol, String)>>,
    /// Notifications of files received, with what to show in Files when clicked.
    received: RefCell<HashMap<u32, Vec<String>>>,
}

impl Shared {
    fn new(app: &adw::Application) -> Rc<Shared> {
        let shared = Rc::new(Shared {
            app: app.clone(),
            config: RefCell::new(Config::load()),
            engines: RefCell::new(Vec::new()),
            radios: RefCell::new(HashMap::new()),
            airdrop_reason: RefCell::new(None),
            peers: RefCell::new(Vec::new()),
            sends: RefCell::new(HashMap::new()),
            asks: RefCell::new(HashMap::new()),
            until: Cell::new(None),
            off_timer: RefCell::new(None),
            views: RefCell::new(Vec::new()),
            next_send: Cell::new(1),
            hold: RefCell::new(None),
            bus: gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok(),
            notified: RefCell::new(HashMap::new()),
            received: RefCell::new(HashMap::new()),
        });
        shared.listen_to_notifications();
        shared.start_engines();
        shared.write_state();
        shared
    }

    fn start_engines(self: &Rc<Self>) {
        let config = self.config.borrow().clone();
        let (sender, receiver) = async_channel::unbounded();
        let downloads = glib::user_special_dir(glib::UserDirectory::Downloads)
            .unwrap_or_else(|| glib::home_dir().join("Downloads"));
        let name = computer_name();
        let start = engine::Start {
            name: &name,
            downloads: &downloads.to_string_lossy(),
            simulate: config.simulate,
        };
        let mut engines = Vec::new();
        // Pretending, the AirDrop engine makes up an Android device as well.
        if config.airdrop || config.simulate {
            engines.extend(Engine::start(Protocol::AirDrop, &start, sender.clone()));
        }
        if config.quickshare && !config.simulate {
            engines.extend(Engine::start(Protocol::QuickShare, &start, sender));
        }
        *self.engines.borrow_mut() = engines;
        self.radios.borrow_mut().clear();
        self.airdrop_reason.borrow_mut().take();
        self.peers.borrow_mut().clear();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok((protocol, event)) = receiver.recv().await {
                let Some(shared) = weak.upgrade() else { return };
                shared.on_event(protocol, event);
            }
        });
    }

    fn engine(&self, protocol: Protocol) -> Option<std::cell::Ref<'_, Engine>> {
        std::cell::Ref::filter_map(self.engines.borrow(), |engines| engines.iter().find(|engine| engine.protocol == protocol)).ok()
    }

    /// Settings changed what runs: the engines start again with it, anything on going with them.
    fn reload(self: &Rc<Self>) {
        let config = Config::load();
        if *self.config.borrow() == config {
            return;
        }
        *self.config.borrow_mut() = config;
        self.engines.borrow_mut().clear();
        self.start_engines();
        self.refresh();
        self.write_state();
    }

    pub fn radio(&self) -> &'static str {
        radio_summary(&self.radios.borrow())
    }

    /// Why iPhones, iPads and Macs cannot be reached, while they cannot and owly said why.
    pub fn airdrop_reason(&self) -> Option<String> {
        matches!(self.radio(), "lan" | "none").then(|| self.airdrop_reason.borrow().clone()).flatten()
    }

    pub fn discoverable(&self) -> bool {
        self.until.get().is_some()
    }

    /// Lets everyone nearby find this computer for ten minutes, or no one.
    pub fn set_discoverable(self: &Rc<Self>, on: bool) {
        if let Some(timer) = self.off_timer.borrow_mut().take() {
            timer.remove();
        }
        self.until.set(on.then(|| now_seconds() + EVERYONE_FOR.as_secs()));
        if on {
            let weak = Rc::downgrade(self);
            *self.off_timer.borrow_mut() = Some(glib::timeout_add_local_once(EVERYONE_FOR, move || {
                if let Some(shared) = weak.upgrade() {
                    shared.off_timer.borrow_mut().take();
                    shared.set_discoverable(false);
                }
            }));
        }
        for engine in self.engines.borrow().iter() {
            engine.set_discoverable(on);
        }
        self.write_state();
        self.refresh();
        self.keep_alive();
    }

    fn write_state(&self) {
        let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") else {
            return;
        };
        let path = PathBuf::from(runtime).join("nekoland/koukedrop");
        if let Err(err) = atomic_write::write_atomic(&path, state_text(self.until.get(), self.radio(), self.airdrop_reason().as_deref())) {
            eprintln!("nekoland-koukedrop: {}: {err}", path.display());
        }
    }

    /// Stays running while anyone may find this computer or something is moving, and lets go
    /// otherwise, ending once its windows are closed too.
    fn keep_alive(&self) {
        let busy = self.discoverable()
            || !self.asks.borrow().is_empty()
            || self.sends.borrow().values().any(|sending| !sending.state.is_over());
        let mut hold = self.hold.borrow_mut();
        if busy && hold.is_none() {
            *hold = Some(self.app.hold());
        } else if !busy {
            hold.take();
        }
    }

    /// A window or sheet that lists the devices: the engines look for them while any is open.
    pub fn add_view(&self, peers: &Rc<view::Peers>) {
        let mut views = self.views.borrow_mut();
        views.retain(|view| view.strong_count() > 0);
        let was_browsing = !views.is_empty();
        views.push(Rc::downgrade(peers));
        if !was_browsing {
            for engine in self.engines.borrow().iter() {
                engine.browse(true);
            }
        }
    }

    pub fn remove_view(&self) {
        let mut views = self.views.borrow_mut();
        views.retain(|view| view.strong_count() > 0);
        if views.is_empty() {
            for engine in self.engines.borrow().iter() {
                engine.browse(false);
            }
            self.peers.borrow_mut().clear();
        }
    }

    pub fn refresh(&self) {
        let views: Vec<Rc<view::Peers>> = self.views.borrow().iter().filter_map(Weak::upgrade).collect();
        for peers in views {
            peers.refresh(self);
        }
    }

    /// Sends `files` to the device `key`, as its tile shows.
    pub fn send(self: &Rc<Self>, key: &str, files: &[String]) {
        let Some((protocol, id)) = self.peers.borrow().iter().find(|peer| peer.key == key).map(|peer| (peer.protocol, peer.id.clone())) else {
            return;
        };
        let send = format!("s{}", self.next_send.get());
        self.next_send.set(self.next_send.get() + 1);
        self.sends.borrow_mut().insert(
            send.clone(),
            Sending {
                peer: key.to_owned(),
                state: SendState::Waiting,
                done: 0,
                total: 0,
                pin: None,
            },
        );
        if let Some(engine) = self.engine(protocol) {
            engine.send(&send, &id, files);
        }
        self.refresh();
        self.keep_alive();
    }

    /// The latest send to the device `key`.
    pub fn sending_to(&self, key: &str) -> Option<(String, std::cell::Ref<'_, Sending>)> {
        let sends = self.sends.borrow();
        let id = sends
            .iter()
            .filter(|(_, sending)| sending.peer == key)
            .max_by_key(|(id, _)| id.trim_start_matches('s').parse::<u64>().unwrap_or(0))
            .map(|(id, _)| id.clone())?;
        Some((id.clone(), std::cell::Ref::map(sends, |sends| &sends[&id])))
    }

    pub fn cancel(&self, send: &str) {
        let protocol = self.sends.borrow().get(send).and_then(|sending| {
            self.peers.borrow().iter().find(|peer| peer.key == sending.peer).map(|peer| peer.protocol)
        });
        if let Some(engine) = protocol.and_then(|protocol| self.engine(protocol)) {
            engine.cancel(send);
        }
    }

    /// The window's 試試看 and a test: a device nearby asks to send, when pretending.
    fn simulate_ask(&self) {
        if let Some(engine) = self.engine(Protocol::AirDrop) {
            engine.simulate_ask();
        }
    }

    fn on_event(self: &Rc<Self>, protocol: Protocol, event: Event) {
        match event {
            Event::Ready { radio, reason } => {
                if let Some(reason) = &reason {
                    eprintln!("nekoland-koukedrop: {}: {reason}", protocol.key());
                }
                if protocol == Protocol::AirDrop {
                    *self.airdrop_reason.borrow_mut() = reason;
                }
                self.radios.borrow_mut().insert(protocol, radio);
                if let Some(engine) = self.engine(protocol) {
                    engine.set_discoverable(self.discoverable());
                    engine.browse(self.views.borrow().iter().any(|view| view.strong_count() > 0));
                }
                self.write_state();
            }
            Event::Peer { id, name, model } => {
                let key = format!("{}:{id}", protocol.key());
                let peer = Peer {
                    key: key.clone(),
                    protocol,
                    id,
                    name,
                    kind: engine::kind(model.as_deref()),
                    platform: engine::platform(model.as_deref()),
                };
                let mut peers = self.peers.borrow_mut();
                match peers.iter_mut().find(|known| known.key == key) {
                    Some(known) => *known = peer,
                    None => peers.push(peer),
                }
            }
            Event::Lost { id } => {
                let key = format!("{}:{id}", protocol.key());
                self.peers.borrow_mut().retain(|peer| peer.key != key);
            }
            Event::Send { send, state, done, total, pin } => {
                if let Some(sending) = self.sends.borrow_mut().get_mut(&send) {
                    sending.state = state;
                    sending.done = done;
                    sending.total = total.max(sending.total);
                    if pin.is_some() {
                        sending.pin = pin;
                    }
                }
                self.keep_alive();
            }
            Event::Ask { ask, sender, model: _, files, url, text, icon, pin } => {
                // Found by no one, it is asked by no one: what reaches the port all the same,
                // as from someone on the network who looked for it, is declined unasked. The
                // simulation's asks come from no network.
                if !self.discoverable() && !self.config.borrow().simulate {
                    if let Some(engine) = self.engine(protocol) {
                        engine.answer(&ask, false);
                    }
                    return;
                }
                let body = ask_body(&sender, &files, url.as_deref(), text.as_deref(), pin.as_deref());
                let notification = self.notify(0, &body, &["decline", "拒絕", "accept", "接受"], icon.as_deref(), true);
                if let Some(notification) = notification {
                    self.notified.borrow_mut().insert(notification, (protocol, ask.clone()));
                }
                self.asks.borrow_mut().insert(
                    (protocol, ask.clone()),
                    Asking {
                        sender,
                        files,
                        asked_url: url,
                        notification: notification.unwrap_or(0),
                        answered: false,
                        told: 0,
                    },
                );
                if notification.is_none() {
                    // Nothing to ask the person with: declined, as nobody said yes.
                    self.answer(protocol, &ask, false);
                }
                self.keep_alive();
            }
            Event::AskGone { ask } => {
                if let Some(asking) = self.asks.borrow_mut().remove(&(protocol, ask)) {
                    self.close_notification(asking.notification);
                }
                self.keep_alive();
            }
            Event::Receiving { ask, done, total } => self.receiving(protocol, &ask, done, total),
            Event::Received { ask, paths, url, text } => self.received(protocol, &ask, &paths, url.as_deref(), text.as_deref()),
        }
        self.refresh();
    }

    fn receiving(&self, protocol: Protocol, ask: &str, done: u64, total: Option<u64>) {
        let update = {
            let mut asks = self.asks.borrow_mut();
            let Some(asking) = asks.get_mut(&(protocol, ask.to_owned())) else {
                return;
            };
            let tenth = total.filter(|total| *total > 0).map_or(1, |total| 1 + done * 10 / total);
            (tenth != asking.told).then(|| {
                asking.told = tenth;
                let how_far = total
                    .filter(|total| *total > 0)
                    .map(|total| format!("… {}%", done * 100 / total))
                    .unwrap_or_else(|| "…".into());
                (asking.notification, format!("正在從「{}」接收{how_far}", asking.sender))
            })
        };
        if let Some((notification, body)) = update {
            let replaced = self.notify(notification, &body, &[], None, true);
            if let Some(replaced) = replaced {
                if let Some(asking) = self.asks.borrow_mut().get_mut(&(protocol, ask.to_owned())) {
                    asking.notification = replaced;
                }
            }
        }
    }

    fn received(&self, protocol: Protocol, ask: &str, paths: &[String], url: Option<&str>, text: Option<&str>) {
        let Some(asking) = self.asks.borrow_mut().remove(&(protocol, ask.to_owned())) else {
            return;
        };
        self.close_notification(asking.notification);
        let body = if let Some(url) = url.filter(|url| should_open_link(asking.asked_url.as_deref(), url)) {
            // A link opens at once, as the Mac opens one in its browser.
            if let Err(err) = gio::AppInfo::launch_default_for_uri(url, gio::AppLaunchContext::NONE) {
                eprintln!("nekoland-koukedrop: {url}: {err}");
            }
            format!("已打開「{}」分享的連結。", asking.sender)
        } else if let Some(text) = url.or(text) {
            copy_text(text);
            if url.is_some() {
                format!("已將「{}」分享的連結拷貝到剪貼簿：{}。", asking.sender, shown_link(text))
            } else {
                format!("已將「{}」分享的文字拷貝到剪貼簿。", asking.sender)
            }
        } else {
            received_body(&asking.sender, if paths.is_empty() { &asking.files } else { paths })
        };
        let picture = paths.first().filter(|path| is_picture(path)).cloned();
        if let Some(notification) = self.notify(0, &body, &["default", "顯示"], picture.as_deref(), false) {
            if !paths.is_empty() {
                self.received.borrow_mut().insert(notification, paths.to_vec());
            }
        }
        self.keep_alive();
    }

    fn answer(&self, protocol: Protocol, ask: &str, accept: bool) {
        if let Some(asking) = self.asks.borrow_mut().get_mut(&(protocol, ask.to_owned())) {
            asking.answered = true;
        }
        if let Some(engine) = self.engine(protocol) {
            engine.answer(ask, accept);
        }
        if !accept {
            self.asks.borrow_mut().remove(&(protocol, ask.to_owned()));
            self.keep_alive();
        }
    }

    /// Shows a notification through Nekoland's server: a request with its buttons, urgent so that
    /// it comes through Do Not Disturb and stays until answered, or what happened. Returns its id.
    fn notify(&self, replaces: u32, body: &str, actions: &[&str], picture: Option<&str>, urgent: bool) -> Option<u32> {
        let bus = self.bus.as_ref()?;
        let parameters = notify_parameters(replaces, body, actions, picture, urgent);
        let reply = bus.call_sync(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "Notify",
            Some(&parameters),
            Some(glib::VariantTy::new("(u)").ok()?),
            gio::DBusCallFlags::NONE,
            2000,
            gio::Cancellable::NONE,
        );
        match reply {
            Ok(reply) => reply.get::<(u32,)>().map(|(id,)| id),
            Err(err) => {
                eprintln!("nekoland-koukedrop: notifying: {err}");
                None
            }
        }
    }

    fn close_notification(&self, id: u32) {
        let Some(bus) = &self.bus else { return };
        self.notified.borrow_mut().remove(&id);
        bus.call(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
            "CloseNotification",
            Some(&(id,).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            2000,
            gio::Cancellable::NONE,
            |_| {},
        );
    }

    /// Accept and Decline on a request, and clicks on what was received.
    fn listen_to_notifications(self: &Rc<Self>) {
        let Some(bus) = &self.bus else { return };
        for signal in ["ActionInvoked", "NotificationClosed"] {
            let weak = Rc::downgrade(self);
            #[allow(deprecated)]
            bus.signal_subscribe(
                Some("org.freedesktop.Notifications"),
                Some("org.freedesktop.Notifications"),
                Some(signal),
                Some("/org/freedesktop/Notifications"),
                None,
                gio::DBusSignalFlags::NONE,
                move |_, _, _, _, signal, parameters| {
                    let Some(shared) = weak.upgrade() else { return };
                    match signal {
                        "ActionInvoked" => {
                            if let Some((id, key)) = parameters.get::<(u32, String)>() {
                                shared.on_action(id, &key);
                            }
                        }
                        _ => {
                            if let Some((id, reason)) = parameters.get::<(u32, u32)>() {
                                shared.on_closed(id, reason);
                            }
                        }
                    }
                },
            );
        }
    }

    fn on_action(self: &Rc<Self>, id: u32, key: &str) {
        let asked = self.notified.borrow_mut().remove(&id);
        if let Some((protocol, ask)) = asked {
            self.answer(protocol, &ask, key == "accept");
            return;
        }
        let received = self.received.borrow_mut().remove(&id);
        if let Some(paths) = received {
            show_in_files(&paths);
        }
    }

    /// A request swiped away unanswered is declined, as closing the Mac's is.
    fn on_closed(self: &Rc<Self>, id: u32, reason: u32) {
        self.received.borrow_mut().remove(&id);
        let asked = self.notified.borrow_mut().remove(&id);
        if let (Some((protocol, ask)), DISMISSED) = (asked, reason) {
            let unanswered = self.asks.borrow().get(&(protocol, ask.clone())).is_some_and(|asking| !asking.answered);
            if unanswered {
                self.answer(protocol, &ask, false);
            }
        }
    }
}

fn is_picture(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp", ".heic"].iter().any(|ext| lower.ends_with(ext))
}

/// Puts text on the clipboard through wl-copy, which owns it after this program lets go.
/// Notify's arguments: urgent ones come through Do Not Disturb and stay until answered.
fn notify_parameters(replaces: u32, body: &str, actions: &[&str], picture: Option<&str>, urgent: bool) -> glib::Variant {
    let hints = glib::VariantDict::new(None);
    hints.insert("desktop-entry", APP_ID);
    if let Some(picture) = picture {
        hints.insert("image-path", picture);
    }
    if urgent {
        hints.insert("urgency", 2u8);
        hints.insert("transient", true);
    }
    // Built item by item: a Variant inside a tuple's to_variant() goes as `v`, not `a{sv}`.
    glib::Variant::tuple_from_iter([
        "KoukeDrop".to_variant(),
        replaces.to_variant(),
        APP_ID.to_variant(),
        "KoukeDrop".to_variant(),
        body.to_variant(),
        actions.to_variant(),
        hints.end(),
        (if urgent { 0i32 } else { -1i32 }).to_variant(),
    ])
}

fn copy_text(text: &str) {
    use std::io::Write;
    match std::process::Command::new("wl-copy").stdin(std::process::Stdio::piped()).spawn() {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            std::thread::spawn(move || child.wait());
        }
        Err(err) => eprintln!("nekoland-koukedrop: wl-copy: {err}"),
    }
}

/// Shows the files in Files, chosen, through the file manager's D-Bus interface.
fn show_in_files(paths: &[String]) {
    let uris: Vec<String> = paths.iter().map(|path| gio::File::for_path(path).uri().to_string()).collect();
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        return;
    };
    bus.call(
        Some("org.freedesktop.FileManager1"),
        "/org/freedesktop/FileManager1",
        "org.freedesktop.FileManager1",
        "ShowItems",
        Some(&(uris, "").to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        5000,
        gio::Cancellable::NONE,
        |reply| {
            if let Err(err) = reply {
                eprintln!("nekoland-koukedrop: showing in Files: {err}");
            }
        },
    );
}

thread_local! {
    static SHARED: RefCell<Option<Rc<Shared>>> = const { RefCell::new(None) };
}

fn shared(app: &adw::Application) -> Rc<Shared> {
    SHARED.with(|shared| shared.borrow_mut().get_or_insert_with(|| Shared::new(app)).clone())
}

/// What the command line asks of the program running.
fn follow_arguments(app: &adw::Application, arguments: &[String]) {
    let shared = shared(app);
    match arguments.first().map(String::as_str) {
        None => view::present_window(&shared),
        Some("--share") => {
            let files: Vec<String> = arguments[1..]
                .iter()
                .map(|path| std::fs::canonicalize(path).map_or_else(|_| path.clone(), |path| path.to_string_lossy().into_owned()))
                .collect();
            if files.is_empty() {
                view::present_window(&shared);
            } else {
                view::present_sheet(&shared, files);
            }
        }
        Some("--discoverable") => match arguments.get(1).map(String::as_str) {
            Some("everyone") => shared.set_discoverable(true),
            Some("off") => shared.set_discoverable(false),
            other => eprintln!("nekoland-koukedrop: --discoverable takes off or everyone, not {other:?}"),
        },
        Some("--reload") => shared.reload(),
        Some("--simulate-incoming") => shared.simulate_ask(),
        Some(other) => eprintln!("nekoland-koukedrop: {other} is not understood"),
    }
}

fn main() -> glib::ExitCode {
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    app.connect_startup(|_| nekoland_ui::style::load());
    app.connect_startup(|_| view::load_style());
    app.connect_command_line(|app, line| {
        let arguments: Vec<String> = line
            .arguments()
            .iter()
            .skip(1)
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        // Paths are the caller's, from its own folder.
        let arguments = match line.cwd() {
            Some(cwd) if arguments.first().is_some_and(|first| first == "--share") => {
                let mut absolute = vec![arguments[0].clone()];
                absolute.extend(arguments[1..].iter().map(|path| cwd.join(path).to_string_lossy().into_owned()));
                absolute
            }
            _ => arguments,
        };
        follow_arguments(app, &arguments);
        0
    });
    app.connect_activate(|app| view::present_window(&shared(app)));
    app.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_state_file_says_until_when_and_which_radio() {
        assert_eq!(state_text(Some(1_765_400_000), "awdl", None), "mode=everyone\nuntil=1765400000\nradio=awdl\n");
        assert_eq!(state_text(None, "none", None), "mode=off\nuntil=0\nradio=none\n");
        assert_eq!(state_text(None, "lan", Some("Off\nchannel.")), "mode=off\nuntil=0\nradio=lan\nreason=Off channel.\n");
    }

    #[test]
    fn the_radio_is_airdrops_card_else_quick_share_alone() {
        let mut radios = HashMap::new();
        assert_eq!(radio_summary(&radios), "none");
        radios.insert(Protocol::QuickShare, "lan".to_owned());
        radios.insert(Protocol::AirDrop, "none".to_owned());
        assert_eq!(radio_summary(&radios), "lan");
        radios.insert(Protocol::AirDrop, "awdl".to_owned());
        assert_eq!(radio_summary(&radios), "awdl");
        radios.insert(Protocol::AirDrop, "simulated".to_owned());
        assert_eq!(radio_summary(&radios), "simulated");
    }

    #[test]
    fn a_request_says_who_and_what() {
        let one = ["IMG_0412.png".to_owned()];
        assert_eq!(ask_body("Mika 的 iPhone", &one, None, None, None), "「Mika 的 iPhone」想要分享「IMG_0412.png」。");
        let three = ["a".to_owned(), "b".to_owned(), "c".to_owned()];
        assert_eq!(ask_body("Aki", &three, None, None, None), "「Aki」想要分享 3 個項目。");
        assert_eq!(ask_body("Aki", &[], Some("https://x"), None, None), "「Aki」想要分享一個連結：https://x。");
        assert!(is_web_link("https://example.com/a") && is_web_link("HTTP://example.com"));
        assert!(!is_web_link("file:///etc/passwd") && !is_web_link("smb://host/share") && !is_web_link("example.com"));
        assert_eq!(
            ask_body("Aki", &one, None, None, Some("4827")),
            "「Aki」想要分享「IMG_0412.png」。\n請確認對方畫面上的 PIN 碼是 4827。"
        );
        assert_eq!(received_body("Aki", &["/home/a/Downloads/x.png".to_owned()]), "已從「Aki」收到「x.png」。");
    }

    #[test]
    fn settings_turn_each_protocol_off() {
        let config = Config::parse("airdrop = false\ninterface = \"wlan1\"\n");
        assert!(!config.airdrop && config.quickshare);
        assert_eq!(Config::parse("not toml ["), Config::parse(""));
    }

    #[test]
    fn links_are_sanitized_and_never_opened_blindly() {
        assert_eq!(shown_link("https://example.com/\r\npath\t1"), "https://example.com/  path 1");
        let long = format!("https://example.com/{}", "a".repeat(LINK_SHOWN));
        let shown = shown_link(&long);
        assert!(shown.ends_with('…'));
        assert_eq!(shown.chars().count(), LINK_SHOWN + 1);

        assert!(should_open_link(Some("https://example.com"), "https://example.com"));
        // Quick Share never reveals the URL during Event::Ask, so asked_url is None.
        assert!(!should_open_link(None, "https://example.com"));
        assert!(!should_open_link(Some("https://a.example"), "https://b.example"));
        assert!(!should_open_link(Some("smb://host/share"), "smb://host/share"));
        assert!(!should_open_link(Some("file:///etc/passwd"), "file:///etc/passwd"));
    }

    #[test]
    fn a_notification_is_asked_for_as_the_spec_says() {
        let parameters = notify_parameters(0, "x", &["accept", "接受"], Some("/a.png"), true);
        assert_eq!(parameters.type_().as_str(), "(susssasa{sv}i)");
    }
}
