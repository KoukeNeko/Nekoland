//! The lights of the boards, memory, strips and keyboards, as the session keeps them, through
//! OpenRGB's server: Settings' 燈光 sets the effects the controllers run themselves; the
//! effects Nekoland draws light by light are drawn here, from the screen's edges, what plays,
//! the processor and the keys. Over either go the cues, as a microphone muted or a notification,
//! and the lights go out as the screen locks or the computer sleeps, dim at night, and switch
//! profiles by rule. All the talk with the server is on a thread of its own.

#[allow(dead_code)]
#[path = "../ui/src/settings/lighting/sdk.rs"]
mod sdk;
#[allow(dead_code)]
#[path = "../ui/src/settings/lighting/engine.rs"]
pub mod engine;

use crate::state::Nekoland;
use engine::{Edges, Inputs, Lights, Look, Moment, EFFECTS};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::LoopHandle;
use sdk::{Controller, Rgb, Sdk};
use std::collections::{HashMap, HashSet};
use std::io::{self, Read};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How often what moves is drawn.
const FRAME: Duration = Duration::from_millis(33);
/// How often the thread looks again when nothing moves: the processor's readings, the server.
const RESTING: Duration = Duration::from_secs(1);
/// How long after the server could not be reached it is tried again.
const RETRY: Duration = Duration::from_secs(5);
/// How long a key's ripple and a notification's flash last.
const RIPPLE_TIME: f64 = 1.5;
const FLASH_TIME: f64 = 0.7;
/// A calendar alert flashes three times.
const ALERT_TIME: f64 = 1.8;
const MUTED: Rgb = [255, 40, 40];
const PROGRESS: Rgb = [122, 162, 255];
const ALERT: Rgb = [255, 210, 63];

/// What the main thread tells the lights' thread.
enum Ask {
    /// lighting.toml was read again; with `keep`, what it sets is kept for the server to load as
    /// it starts.
    Reload { keep: bool },
    Over(Over),
    /// The profile the rules ask for, or none.
    Rule(Option<String>),
    /// A profile the server keeps and Nekoland does not, loaded once, to stay until what is set
    /// or the rules change.
    Load(String),
    Muted(bool),
    Progress(Option<f64>),
    Flash(Rgb, f64),
    Edges(Edges),
    Key,
    Wallpaper(Option<String>),
    /// The session ends: the lights are put out first if asked, then this is answered.
    Finish(Sender<()>),
}

/// What the session asks of the lights over what is set.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Over {
    dark: bool,
    dim: bool,
    /// A game in front sets them itself.
    paused: bool,
}

pub struct Lighting {
    /// What is set, shared with the thread, which takes a profile's effect into it.
    lights: Arc<Mutex<Lights>>,
    /// The profiles the server has, for the control center.
    profiles: Arc<Mutex<Vec<String>>>,
    sender: Option<Sender<Ask>>,
    locked: bool,
    sleeping: bool,
    night: Option<bool>,
    over: Over,
    /// A game is in front, and the rules leave the lights to it.
    paused: bool,
    rule: Option<String>,
    muted: bool,
    progress: Option<f64>,
    /// When the screen's edges were looked at last.
    sampled: std::cell::Cell<Instant>,
    /// The effect drawn, of what is set or the profile a rule switched to, for what the hooks
    /// below need to send.
    effect: usize,
    wallpaper: Option<String>,
}

impl Lighting {
    pub fn new() -> Self {
        let (lights, kept) = Lights::load();
        let effect = lights.look.effect;
        let mut lighting = Lighting {
            lights: Arc::new(Mutex::new(lights)),
            profiles: Arc::default(),
            sender: None,
            locked: false,
            sleeping: false,
            night: None,
            over: Over::default(),
            paused: false,
            rule: None,
            muted: false,
            progress: None,
            sampled: std::cell::Cell::new(Instant::now()),
            effect,
            wallpaper: None,
        };
        // Nothing runs until the lights have been set once in Settings.
        if kept {
            lighting.start();
        }
        lighting
    }

    fn start(&mut self) {
        if self.sender.is_some() {
            return;
        }
        let (sender, asks) = mpsc::channel();
        let (lights, profiles) = (self.lights.clone(), self.profiles.clone());
        let spawned = std::thread::Builder::new()
            .name("nekoland-lights".into())
            .spawn(move || Runner::new(lights, profiles).run(&asks));
        match spawned {
            Ok(_) => self.sender = Some(sender),
            Err(err) => tracing::warn!("lights: {err}"),
        }
    }

    fn send(&self, ask: Ask) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(ask);
        }
    }

    fn with<T>(&self, read: impl FnOnce(&Lights) -> T) -> T {
        read(&self.lights.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }

    /// Reads lighting.toml again, as Settings changed it; `wallpaper` is the desktop's picture.
    pub fn reload(&mut self, wallpaper: Option<String>) {
        let (fresh, kept) = Lights::load();
        if !kept {
            return;
        }
        self.effect = effect_under(&fresh, self.rule.as_deref());
        *self.lights.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = fresh;
        self.start();
        self.night = None;
        self.wallpaper = None;
        self.wallpaper(wallpaper);
        self.send(Ask::Reload { keep: false });
    }

    /// The desktop's picture, which the wallpaper's effect takes its color from.
    pub fn wallpaper(&mut self, path: Option<String>) {
        if self.sender.is_some() && path != self.wallpaper {
            self.wallpaper.clone_from(&path);
            self.send(Ask::Wallpaper(path));
        }
    }

    /// Changes what is set from the control center, and keeps it.
    fn change(&mut self, how: impl FnOnce(&mut Lights)) {
        {
            let mut lights = self.lights.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            how(&mut lights);
            if let Err(err) = lights.save() {
                tracing::warn!("lights: {err}");
            }
            self.effect = effect_under(&lights, self.rule.as_deref());
        }
        self.send(Ask::Reload { keep: true });
    }

    pub fn set_on(&mut self, on: bool) {
        self.change(|lights| lights.look.on = on);
    }

    pub fn set_brightness(&mut self, brightness: f64) {
        self.change(|lights| {
            lights.look.brightness = brightness.clamp(0.0, 1.0);
            lights.profile = None;
        });
    }

    pub fn switch_profile(&mut self, name: &str) {
        let saved = self.with(|lights| lights.saved.get(name).cloned());
        match saved {
            Some(look) => self.change(|lights| {
                lights.look = look;
                lights.profile = Some(name.to_string());
            }),
            // One Settings made before profiles kept their effect: the server loads it, once,
            // and runs it rather than anything Nekoland draws.
            None => {
                self.effect = engine::STATIC;
                self.send(Ask::Load(name.to_string()));
            }
        }
    }

    /// What the control center shows: whether the lights are on, how bright, the effect, the
    /// profiles and which is set; nothing until the lights have been set once.
    pub fn shown(&self) -> Option<(bool, f64, &'static str, Vec<String>, Option<String>)> {
        self.sender.as_ref()?;
        let profiles = self.profiles.lock().map(|profiles| profiles.clone()).unwrap_or_default();
        Some(self.with(|lights| {
            (lights.look.on, lights.look.brightness, EFFECTS[lights.look.effect].label, profiles, lights.profile.clone())
        }))
    }

    pub fn locked(&mut self, locked: bool) {
        self.locked = locked;
        self.send_over();
    }

    pub fn sleeping(&mut self, sleeping: bool) {
        self.sleeping = sleeping;
        self.send_over();
    }

    fn send_over(&mut self) {
        let power = self.with(|lights| lights.power.clone());
        let over = Over {
            dark: self.locked && power.lock || self.sleeping && power.sleep,
            dim: power.night && self.night == Some(true),
            paused: self.paused,
        };
        if over != self.over {
            self.over = over;
            self.send(Ask::Over(over));
        }
    }

    /// Looked at every second: the rules, whether a game is in front, and whether it is night.
    pub fn tick(&mut self, now: &Moment) {
        if self.sender.is_none() {
            return;
        }
        let (rules, power) = self.with(|lights| (lights.rules.clone(), lights.power.clone()));
        let wanted = rules
            .wanted(now)
            .map(str::to_string)
            .or_else(|| rules.on.then(|| rules.otherwise.clone()).flatten());
        if wanted != self.rule {
            self.rule.clone_from(&wanted);
            self.effect = self.with(|lights| effect_under(lights, self.rule.as_deref()));
            self.send(Ask::Rule(wanted));
        }
        self.paused = rules.games_own && now.app_id.is_some_and(engine::is_game);
        if !power.night {
            self.night = Some(false);
        } else if self.night.is_none() || now.minute.is_multiple_of(5) {
            self.night = Some(crate::night::is_dark_now());
        }
        self.send_over();
    }

    pub fn muted(&mut self, muted: bool) {
        if muted != self.muted {
            self.muted = muted;
            self.send(Ask::Muted(muted));
        }
    }

    pub fn progress(&mut self, progress: Option<f64>) {
        if progress != self.progress {
            self.progress = progress;
            self.send(Ask::Progress(progress));
        }
    }

    /// Whether a notification is flashed in its icon's color, worth working that color out for.
    pub fn flashes_notifications(&self) -> bool {
        self.sender.is_some() && self.with(|lights| lights.cues.notify && lights.look.on)
    }

    pub fn notified(&self, color: Rgb) {
        self.send(Ask::Flash(color, FLASH_TIME));
    }

    pub fn alert(&self) {
        if self.with(|lights| lights.cues.alert) {
            self.send(Ask::Flash(ALERT, ALERT_TIME));
        }
    }

    pub fn key(&self) {
        if self.effect == engine::RIPPLE {
            self.send(Ask::Key);
        }
    }

    /// Whether the edges of the display named `output` are to be looked at now: the effect is
    /// the screen's, it is the display chosen, or the first when none is, and it is time.
    pub fn wants_screen(&self, output: &str, first: bool) -> bool {
        if self.effect != engine::SCREEN || self.sender.is_none() {
            return false;
        }
        let (chosen, rate) = self.with(|lights| (lights.screen.output.clone(), lights.screen.rate));
        let ours = chosen.as_deref().map_or(first, |chosen| chosen == output);
        let every = Duration::from_secs_f64(1.0 / f64::from(rate.clamp(1, 60)));
        if !ours || self.sampled.get().elapsed() < every {
            return false;
        }
        self.sampled.set(Instant::now());
        true
    }

    pub fn screen(&self, edges: Edges) {
        self.send(Ask::Edges(edges));
    }

    /// As the session ends: the lights out if asked, waited for a moment at most.
    pub fn finish(&self) {
        let (done, wait) = mpsc::channel();
        self.send(Ask::Finish(done));
        let _ = wait.recv_timeout(Duration::from_secs(2));
    }
}

/// Looks at the rules, the night, the downloads and the wallpaper every second.
pub fn watch(handle: &LoopHandle<'static, Nekoland>) {
    let added = handle.insert_source(Timer::from_duration(RESTING), |_, _, data| {
        data.tick_lighting();
        TimeoutAction::ToDuration(RESTING)
    });
    if let Err(err) = added {
        tracing::warn!("lights: {err}");
    }
}

impl Nekoland {
    fn tick_lighting(&mut self) {
        let app_id = self.focused_window().as_ref().map(crate::windows::app_id);
        let moment = Moment {
            app_id: app_id.as_deref(),
            fullscreen: self.fullscreen_window().is_some(),
            minute: crate::night::minute_now(),
        };
        self.lighting.tick(&moment);
        let progress = self.dock_progress();
        self.lighting.progress(progress);
        let wallpaper = self.desktop_wallpaper(self.workspaces.active);
        self.lighting.wallpaper(wallpaper);
    }

    /// Settings changed the lights.
    pub fn reload_lighting(&mut self) {
        let wallpaper = self.desktop_wallpaper(self.workspaces.active);
        self.lighting.reload(wallpaper);
    }
}

/// What has been put on the devices, so it is put again only when something else is wanted.
#[derive(Clone, Debug, PartialEq)]
enum Applied {
    Dark,
    Look(Look),
    /// A profile Nekoland does not know the effect of, loaded by the server.
    Profile(String),
}

struct Runner {
    lights: Arc<Mutex<Lights>>,
    profiles: Arc<Mutex<Vec<String>>>,
    sdk: Option<Sdk>,
    controllers: Vec<Controller>,
    tried: Option<Instant>,
    applied: Option<Applied>,
    over: Over,
    rule: Option<String>,
    /// A profile loaded from the control center, over the rule, until something changes.
    loaded: Option<String>,
    muted: bool,
    progress: Option<f64>,
    /// Flashes under way: their color, when they began and how long they last.
    flashes: Vec<(Rgb, Instant, f64)>,
    /// The devices a cue has put in their direct mode, to be set back after it.
    cued: HashSet<u32>,
    keep: bool,
    since: Instant,
    inputs: Inputs,
    keys: Vec<Instant>,
    /// The colors last put on each device, by its index, to send only what changed.
    painted: HashMap<u32, Vec<Rgb>>,
    /// The screen's colors, eased, by device.
    eased: HashMap<u32, Vec<[f64; 3]>>,
    listening: Option<Listening>,
    processor: Processor,
    accent_read: Option<Instant>,
}

impl Runner {
    fn new(lights: Arc<Mutex<Lights>>, profiles: Arc<Mutex<Vec<String>>>) -> Self {
        Runner {
            lights,
            profiles,
            sdk: None,
            controllers: Vec::new(),
            tried: None,
            applied: None,
            over: Over::default(),
            rule: None,
            loaded: None,
            muted: false,
            progress: None,
            flashes: Vec::new(),
            cued: HashSet::new(),
            keep: false,
            since: Instant::now(),
            inputs: Inputs::default(),
            keys: Vec::new(),
            painted: HashMap::new(),
            eased: HashMap::new(),
            listening: None,
            processor: Processor::default(),
            accent_read: None,
        }
    }

    fn lights(&self) -> Lights {
        self.lights.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    fn run(mut self, asks: &Receiver<Ask>) {
        loop {
            let wait = if self.moving() { FRAME } else { RESTING };
            match asks.recv_timeout(wait) {
                Ok(ask) => {
                    if self.take(ask) {
                        return;
                    }
                    while let Ok(ask) = asks.try_recv() {
                        if self.take(ask) {
                            return;
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if let Err(err) = self.step() {
                tracing::debug!("lights: {err}");
                self.sdk = None;
                self.applied = None;
                self.painted.clear();
            }
        }
    }

    /// Takes in what was asked; true once the session ends.
    fn take(&mut self, ask: Ask) -> bool {
        match ask {
            Ask::Reload { keep } => {
                self.keep |= keep;
                self.applied = None;
                self.painted.clear();
                self.accent_read = None;
                // What is set changed, which shows from now on in place of a profile loaded.
                self.loaded = None;
                // Devices may have been let in or left out, which is known by reading them again.
                self.sdk = None;
                self.tried = None;
            }
            Ask::Over(over) => {
                // A game had the lights, and left them as it set them: all is put on again.
                if self.over.paused && !over.paused {
                    self.applied = None;
                    self.painted.clear();
                }
                self.over = over;
            }
            Ask::Rule(rule) => {
                self.rule = rule;
                self.loaded = None;
            }
            Ask::Load(name) => self.loaded = Some(name),
            Ask::Muted(muted) => self.muted = muted,
            Ask::Progress(progress) => self.progress = progress,
            Ask::Flash(color, time) => self.flashes.push((color, Instant::now(), time)),
            Ask::Edges(edges) => self.inputs.edges = edges,
            Ask::Key => self.keys.push(Instant::now()),
            Ask::Wallpaper(path) => {
                if let Some(color) = path.as_deref().and_then(main_color) {
                    self.inputs.wallpaper = color;
                }
            }
            Ask::Finish(done) => {
                if self.lights().power.shutdown {
                    let _ = self.connect().and_then(|()| self.darken_all());
                }
                let _ = done.send(());
                return true;
            }
        }
        false
    }

    /// The profile shown in place of what is set: one loaded, or else the rules'.
    fn chosen(&self) -> Option<&str> {
        self.loaded.as_deref().or(self.rule.as_deref())
    }

    fn moving(&self) -> bool {
        let effect = effect_under(&self.lights(), self.chosen());
        !self.flashes.is_empty() || !self.keys.is_empty() || matches!(effect, engine::MUSIC | engine::SCREEN)
    }

    fn connect(&mut self) -> io::Result<()> {
        if self.sdk.is_some() {
            return Ok(());
        }
        if self.tried.is_some_and(|tried| tried.elapsed() < RETRY) {
            return Err(io::Error::new(io::ErrorKind::NotConnected, "waiting to try the server again"));
        }
        self.tried = Some(Instant::now());
        let mut sdk = Sdk::connect()?;
        self.controllers = sdk.controllers()?;
        let profiles: Vec<String> = sdk.profiles()?.into_iter().filter(|name| name != engine::KEPT).collect();
        *self.profiles.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = profiles;
        self.sdk = Some(sdk);
        Ok(())
    }

    fn darken_all(&mut self) -> io::Result<()> {
        let lights = self.lights();
        let sdk = self.sdk.as_mut().ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))?;
        for controller in self.controllers.iter().filter(|controller| lights.follows(controller)) {
            engine::darken(sdk, controller)?;
        }
        Ok(())
    }

    /// What should be on the devices now, put there.
    fn step(&mut self) -> io::Result<()> {
        if self.over.paused {
            return Ok(());
        }
        self.connect()?;
        let lights = self.lights();
        let mut look = lights.look.clone();
        let mut profile = None;
        if let Some(chosen) = self.chosen() {
            match lights.saved.get(chosen) {
                Some(saved) => look = saved.clone(),
                None => profile = Some(chosen.to_string()),
            }
        }
        if self.over.dim {
            look.brightness *= engine::NIGHT_BRIGHTNESS;
        }
        let wanted = if self.over.dark || !look.on {
            Applied::Dark
        } else if let Some(profile) = profile {
            Applied::Profile(profile)
        } else {
            Applied::Look(look.clone())
        };
        self.feed(&lights, &look);

        let cues = self.cues(&lights, &wanted);
        // A device a cue left is set back with the rest.
        if self.cued.iter().any(|index| !cues.contains_key(index)) {
            self.applied = None;
        }
        if self.applied.as_ref() != Some(&wanted) {
            let sdk = self.sdk.as_mut().ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))?;
            match &wanted {
                Applied::Dark => {
                    engine::apply(sdk, &self.controllers, &lights, &Look { on: false, ..look.clone() }, false)?;
                }
                Applied::Look(look) => {
                    engine::apply(sdk, &self.controllers, &lights, look, std::mem::take(&mut self.keep))?;
                }
                Applied::Profile(name) => sdk.load_profile(name)?,
            }
            self.applied = Some(wanted.clone());
            self.painted.clear();
            self.cued.clear();
        }

        let drawn = matches!(wanted, Applied::Look(ref look) if EFFECTS[look.effect].drawn && look.effect != engine::CUSTOM);
        let sdk = self.sdk.as_mut().ok_or_else(|| io::Error::from(io::ErrorKind::NotConnected))?;
        for (place_at, controller) in self.controllers.iter().enumerate().filter(|(_, controller)| lights.follows(controller)) {
            let colors = if let Some(colors) = cues.get(&controller.index) {
                if self.cued.insert(controller.index) {
                    if let Some(at) = engine::find_mode(controller, &engine::DIRECT) {
                        sdk.update_mode(controller.index, at, &controller.modes[at])?;
                    }
                }
                colors.clone()
            } else if drawn {
                let place = lights.place(&self.controllers, place_at);
                let spots = engine::spots(&place, controller.colors.len());
                let count = spots.len();
                let mut colors: Vec<Rgb> = spots
                    .iter()
                    .enumerate()
                    .map(|(at, spot)| engine::shade(&look, &lights, controller, (at, count), *spot, &self.inputs))
                    .collect();
                if look.effect == engine::SCREEN {
                    ease(self.eased.entry(controller.index).or_default(), &mut colors, lights.screen.smooth);
                }
                colors
            } else {
                continue;
            };
            if self.painted.get(&controller.index) != Some(&colors) {
                engine::paint(sdk, controller, &lights, &colors)?;
                self.painted.insert(controller.index, colors);
            }
        }
        Ok(())
    }

    /// Reads what the drawn effect is drawn from.
    fn feed(&mut self, lights: &Lights, look: &Look) {
        self.inputs.t = self.since.elapsed().as_secs_f64();
        let keyboard = self
            .controllers
            .iter()
            .position(|controller| controller.kind == sdk::KEYBOARD)
            .map_or((0.5, 0.5), |at| {
                let place = lights.place(&self.controllers, at);
                (place.x, place.y)
            });
        self.keys.retain(|pressed| pressed.elapsed().as_secs_f64() < RIPPLE_TIME);
        self.inputs.ripples = self.keys.iter().map(|pressed| (pressed.elapsed().as_secs_f64(), keyboard)).collect();
        self.flashes.retain(|(_, began, time)| began.elapsed().as_secs_f64() < *time);
        match look.effect {
            engine::ACCENT if self.accent_read.is_none_or(|read| read.elapsed() > Duration::from_secs(5)) => {
                self.accent_read = Some(Instant::now());
                self.inputs.accent = accent();
            }
            engine::HEAT | engine::LOAD => {
                let (heat, load) = self.processor.read();
                self.inputs.heat = heat;
                self.inputs.load = load;
            }
            _ => {}
        }
        if look.effect == engine::MUSIC && look.on {
            if self.listening.is_none() {
                self.listening = Listening::start().inspect_err(|err| tracing::warn!("lights: what plays: {err}")).ok();
            }
            self.inputs.level = self.listening.as_ref().map_or(0.0, Listening::level);
        } else {
            self.listening = None;
        }
    }

    /// The colors cues put on devices now, by device: a muted microphone and a download's
    /// progress on the topmost, a flash on all.
    fn cues(&self, lights: &Lights, wanted: &Applied) -> HashMap<u32, Vec<Rgb>> {
        let mut cues = HashMap::new();
        if *wanted == Applied::Dark {
            return cues;
        }
        let followed: Vec<(usize, &Controller)> =
            self.controllers.iter().enumerate().filter(|(_, controller)| lights.follows(controller)).collect();
        // The one with the longest left, so a calendar alert is not cut short by the notification
        // it sends.
        let flash = self.flashes.iter().max_by(|a, b| (a.2 - a.1.elapsed().as_secs_f64()).total_cmp(&(b.2 - b.1.elapsed().as_secs_f64())));
        if let Some((color, began, time)) = flash {
            let age = began.elapsed().as_secs_f64();
            let times = if *time > FLASH_TIME { 3.0 } else { 1.0 };
            let strength = (age / time * times * std::f64::consts::PI).sin().abs();
            for (_, controller) in &followed {
                cues.insert(controller.index, vec![engine::dimmed(*color, strength); controller.colors.len()]);
            }
            return cues;
        }
        let top = followed
            .iter()
            .min_by(|a, b| lights.place(&self.controllers, a.0).y.total_cmp(&lights.place(&self.controllers, b.0).y))
            .map(|(_, controller)| *controller);
        let Some(top) = top else {
            return cues;
        };
        let count = top.colors.len();
        if self.muted && lights.cues.mute {
            cues.insert(top.index, vec![MUTED; count]);
        } else if let Some(progress) = self.progress.filter(|_| lights.cues.progress) {
            let lit = (progress.clamp(0.0, 1.0) * count as f64).round() as usize;
            cues.insert(top.index, (0..count).map(|at| if at < lit { PROGRESS } else { [8, 10, 18] }).collect());
        }
        cues
    }
}

/// The effect on the lights while the profile `chosen` is shown in place of what is set: its
/// look's, where Nekoland keeps it, and none Nekoland draws where only the server knows it.
fn effect_under(lights: &Lights, chosen: Option<&str>) -> usize {
    match chosen {
        Some(name) => lights.saved.get(name).map_or(engine::STATIC, |look| look.effect),
        None => lights.look.effect,
    }
}

/// Eases `colors` from the ones before, keeping `smooth` of those each time.
fn ease(before: &mut Vec<[f64; 3]>, colors: &mut [Rgb], smooth: f64) {
    let keep = smooth.clamp(0.0, 0.95);
    before.resize(colors.len(), [0.0; 3]);
    for (old, color) in before.iter_mut().zip(colors.iter_mut()) {
        for part in 0..3 {
            old[part] = old[part] * keep + f64::from(color[part]) * (1.0 - keep);
            color[part] = old[part].round() as u8;
        }
    }
}

/// The accent color GTK's applications are given.
fn accent() -> Rgb {
    let named = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "accent-color"])
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default();
    engine::accent_named(&named)
}

/// The color the picture at `path` is mostly.
fn main_color(path: &str) -> Option<Rgb> {
    let picture = gdk_pixbuf::Pixbuf::from_file_at_scale(path, 48, 48, true).ok()?;
    let size = (picture.width() as usize, picture.height() as usize);
    engine::main_color(&picture.read_pixel_bytes(), size, picture.rowstride() as usize, picture.n_channels() as usize)
}

/// The color an icon is mostly, its strong colors counted more than its greys and what shows
/// through it not at all.
pub fn icon_color(icon: &cairo::ImageSurface) -> Option<Rgb> {
    let mut copy = cairo::ImageSurface::create(cairo::Format::ARgb32, icon.width(), icon.height()).ok()?;
    {
        let cr = cairo::Context::new(&copy).ok()?;
        cr.set_source_surface(icon, 0.0, 0.0).ok()?;
        cr.paint().ok()?;
    }
    copy.flush();
    let stride = copy.stride() as usize;
    let (width, height) = (copy.width() as usize, copy.height() as usize);
    let data = copy.data().ok()?;
    let mut sum = [0.0; 3];
    let mut weight = 0.0;
    for y in 0..height {
        for pixel in data[y * stride..y * stride + width * 4].chunks_exact(4) {
            // Premultiplied, blue first.
            let alpha = f64::from(pixel[3]) / 255.0;
            if alpha < 0.5 {
                continue;
            }
            let color = [pixel[2], pixel[1], pixel[0]].map(|part| f64::from(part) / alpha);
            let strength = 0.05 + (color.iter().copied().fold(0.0, f64::max) - color.iter().copied().fold(255.0, f64::min)) / 255.0;
            for part in 0..3 {
                sum[part] += color[part] * strength;
            }
            weight += strength;
        }
    }
    (weight > 0.0).then(|| sum.map(|part| (part / weight).round().min(255.0) as u8))
}

/// How loud the computer's sound is, read from what it plays while the effect is on.
struct Listening {
    child: Child,
    level: Arc<AtomicU32>,
}

impl Listening {
    fn start() -> io::Result<Self> {
        let mut child = Command::new("parec")
            .args(["--device=@DEFAULT_MONITOR@", "--format=s16le", "--rate=8000", "--channels=1", "--latency-msec=30", "--raw"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut stdout = child.stdout.take().ok_or_else(|| io::Error::other("no output"))?;
        let level = Arc::new(AtomicU32::new(0));
        let heard = level.clone();
        std::thread::Builder::new().name("nekoland-lights-sound".into()).spawn(move || {
            // A frame's worth of sound at a time.
            let mut chunk = [0u8; 2 * 8000 / 30];
            let mut eased = 0.0f64;
            while stdout.read_exact(&mut chunk).is_ok() {
                let samples = chunk.chunks_exact(2).map(|pair| f64::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0);
                let power = samples.map(|sample| sample * sample).sum::<f64>() / (chunk.len() / 2) as f64;
                let loud = (power.sqrt() * 4.0).min(1.0).sqrt();
                // Up at once, down slowly, as a level meter falls.
                eased = if loud > eased { loud } else { eased * 0.85 + loud * 0.15 };
                heard.store((eased as f32).to_bits(), Ordering::Relaxed);
            }
        })?;
        Ok(Listening { child, level })
    }

    fn level(&self) -> f64 {
        f64::from(f32::from_bits(self.level.load(Ordering::Relaxed)))
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The processor's temperature and how busy it is, each from 0 to 1.
#[derive(Default)]
struct Processor {
    /// The busy and the total time read last, from /proc/stat.
    before: Option<(u64, u64)>,
    load: f64,
    read: Option<Instant>,
    heat: f64,
}

impl Processor {
    fn read(&mut self) -> (f64, f64) {
        if self.read.is_some_and(|read| read.elapsed() < Duration::from_millis(900)) {
            return (self.heat, self.load);
        }
        self.read = Some(Instant::now());
        if let Some((busy, total)) = cpu_times() {
            if let Some((busy_before, total_before)) = self.before {
                let spent = total.saturating_sub(total_before);
                if spent > 0 {
                    self.load = busy.saturating_sub(busy_before) as f64 / spent as f64;
                }
            }
            self.before = Some((busy, total));
        }
        if let Some(celsius) = cpu_temperature() {
            self.heat = ((celsius - engine::COOL) / (engine::HOT - engine::COOL)).clamp(0.0, 1.0);
        }
        (self.heat, self.load)
    }
}

fn cpu_times() -> Option<(u64, u64)> {
    let stat = std::fs::read_to_string("/proc/stat").ok()?;
    let times: Vec<u64> = stat.lines().next()?.split_whitespace().skip(1).filter_map(|word| word.parse().ok()).collect();
    let total: u64 = times.iter().sum();
    // Idle, and waiting for the disks.
    let idle = times.get(3)? + times.get(4).copied().unwrap_or(0);
    Some((total - idle, total))
}

/// The processor package's temperature, from the sensors its maker's driver gives.
fn cpu_temperature() -> Option<f64> {
    const SENSORS: [&str; 5] = ["k10temp", "coretemp", "zenpower", "cpu_thermal", "acpitz"];
    let mut found = Vec::new();
    for entry in std::fs::read_dir("/sys/class/hwmon").ok()?.flatten() {
        let name = std::fs::read_to_string(entry.path().join("name")).unwrap_or_default();
        if let Some(rank) = SENSORS.iter().position(|sensor| *sensor == name.trim()) {
            if let Some(milli) = std::fs::read_to_string(entry.path().join("temp1_input")).ok().and_then(|text| text.trim().parse::<f64>().ok()) {
                found.push((rank, milli / 1000.0));
            }
        }
    }
    found.into_iter().min_by_key(|(rank, _)| *rank).map(|(_, celsius)| celsius)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_screen_is_eased_into() {
        let mut before = Vec::new();
        let mut colors = vec![[200, 0, 100]];
        ease(&mut before, &mut colors, 0.5);
        assert_eq!(colors, vec![[100, 0, 50]]);
        let mut colors = vec![[200, 0, 100]];
        ease(&mut before, &mut colors, 0.5);
        assert_eq!(colors, vec![[150, 0, 75]]);
    }

    #[test]
    fn a_profile_shown_brings_its_effect() {
        let mut lights = Lights::default();
        lights.look.effect = engine::SCREEN;
        lights.saved.insert("遊戲".into(), Look { effect: engine::RIPPLE, ..Look::default() });
        assert_eq!(effect_under(&lights, None), engine::SCREEN);
        assert_eq!(effect_under(&lights, Some("遊戲")), engine::RIPPLE);
        assert_eq!(effect_under(&lights, Some("伺服器的")), engine::STATIC);
    }

    #[test]
    fn the_processor_is_read() {
        let (busy, total) = cpu_times().expect("/proc/stat");
        assert!(busy <= total);
    }
}
