//! The sound: what it plays on and is recorded from, how loud each is, and the programs that
//! play, each with a volume of its own; and the panel under the bar's sound item that shows
//! them, the Mac's Sound menu with the mixer Windows has. It is all asked of `pactl`, which
//! PulseAudio answers and PipeWire does through pipewire-pulse.

use std::{
    io::{BufRead, BufReader},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, OnceLock,
    },
    time::{Duration, Instant},
};

use cairo::ImageSurface;
use smithay::{
    backend::renderer::element::Id,
    reexports::calloop::channel::Sender,
    utils::{Logical, Point, Rectangle},
};

use crate::{
    control::{
        draw_icon, draw_list_row, draw_panel, draw_slider, draw_valued_slider, draw_well, ease_out, rect, rule,
        show_line, slider_row, to_f64, value_layout, Layout, EXPAND_TIME, GAP, GROUP_HEIGHT, INSET, KNOB, LIST_ROW,
        LIST_RULE, PADDING, SET_EVERY, WIDTH,
    },
    dbus::Event,
    glass::Tier,
    menubar::{
        colors, font, show_text, sound_icon, Command as MenuCommand, Overlay, Popup, GAP_BELOW_BAR, MENU_BAR_HEIGHT,
    },
    radius,
    system::Volume,
    text::{self, Picture},
    windows::window_names,
    Nekoland,
};

/// How long after the sound server says something changed it is read: what comes in a burst,
/// as while a slider is dragged, is read once.
const SETTLE: Duration = Duration::from_millis(150);
/// How often a sound server is looked for while there is none to listen to, which takes a
/// process to listen and one to read.
const RETRY: Duration = Duration::from_secs(4);
const APPS: &str = "應用程式";
/// The room a well's title takes at its top.
const TITLE: i32 = 26;
/// A program's row: its name over its slider, beside its icon.
const APP_ROW: i32 = 48;
const APP_ICON: i32 = 28;

/// A device the sound plays on, or is recorded from.
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    /// What pactl knows it by.
    pub name: String,
    pub description: String,
    pub default: bool,
    pub volume: Volume,
}

/// A program that plays, with every stream it plays through, which are set together.
#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    pub inputs: Vec<u32>,
    pub name: String,
    pub pid: Option<i32>,
    /// What may name its desktop entry, the likeliest first.
    pub ids: Vec<String>,
    pub volume: Volume,
}

/// What a slider or a mute button of the sound's panels is for; a program by its place
/// among those that play.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Target {
    Output,
    Input,
    App(usize),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mixer {
    pub sinks: Vec<Device>,
    pub sources: Vec<Device>,
    pub streams: Vec<Stream>,
    /// The programs that record, from an input rather than an output's monitor.
    pub recorders: Vec<Stream>,
}

impl Mixer {
    pub(crate) fn output(&self) -> Option<&Device> {
        self.sinks.iter().find(|device| device.default)
    }

    pub(crate) fn input(&self) -> Option<&Device> {
        self.sources.iter().find(|device| device.default)
    }

    fn volume_mut(&mut self, target: Target) -> Option<&mut Volume> {
        match target {
            Target::Output => self.sinks.iter_mut().find(|device| device.default).map(|device| &mut device.volume),
            Target::Input => self.sources.iter_mut().find(|device| device.default).map(|device| &mut device.volume),
            Target::App(index) => self.streams.get_mut(index).map(|stream| &mut stream.volume),
        }
    }

    fn volume(&self, target: Target) -> Option<Volume> {
        match target {
            Target::Output => self.output().map(|device| device.volume),
            Target::Input => self.input().map(|device| device.volume),
            Target::App(index) => self.streams.get(index).map(|stream| stream.volume),
        }
    }

    /// What pactl calls `target`: the kind of thing, and each one's name or number.
    fn addresses(&self, target: Target) -> (&'static str, Vec<String>) {
        let name = |device: Option<&Device>| device.map(|device| device.name.clone()).into_iter().collect();
        match target {
            Target::Output => ("sink", name(self.output())),
            Target::Input => ("source", name(self.input())),
            Target::App(index) => {
                let inputs = self.streams.get(index).map(|stream| stream.inputs.as_slice()).unwrap_or_default();
                ("sink-input", inputs.iter().map(u32::to_string).collect())
            }
        }
    }
}

/// pactl, answering in English and with a point in its numbers whatever the language is: a
/// comma there is not JSON, and the events are told apart by their words.
fn pactl() -> Command {
    let mut command = Command::new("pactl");
    command.env("LC_ALL", "C.UTF-8");
    command
}

/// The sound as it is now; none without a sound server, or without pactl to ask it.
fn read() -> Option<Mixer> {
    let ask = |what: &str| {
        let output = pactl().args(["-f", "json", what]).stderr(Stdio::null()).output().ok()?;
        output.status.success().then(|| String::from_utf8_lossy(&output.stdout).into_owned())
    };
    parse(&ask("list")?, &ask("info")?)
}

/// The loudest channel's volume, one for them all, as a mixer shows it.
fn volume_of(thing: &serde_json::Value) -> Option<Volume> {
    let percent = |channel: &serde_json::Value| channel["value_percent"].as_str()?.trim().strip_suffix('%')?.parse().ok();
    Some(Volume {
        percent: thing["volume"].as_object()?.values().filter_map(percent).max()?,
        muted: thing["mute"].as_bool()?,
    })
}

/// What `pactl -f json list` and `pactl -f json info` said, as a mixer.
fn parse(list: &str, info: &str) -> Option<Mixer> {
    use serde_json::Value;
    let list: Value = serde_json::from_str(list).ok()?;
    let info: Value = serde_json::from_str(info).ok()?;
    let devices = |kind: &str, default: &Value| -> Vec<Device> {
        let found = list[kind].as_array().into_iter().flatten().filter_map(|device| {
            // A monitor records what an output plays: not something to speak into.
            if device["properties"]["device.class"] == "monitor" {
                return None;
            }
            let name = device["name"].as_str()?;
            Some(Device {
                name: name.to_string(),
                description: device["description"].as_str().unwrap_or(name).to_string(),
                default: device["name"] == *default,
                volume: volume_of(device)?,
            })
        });
        found.collect()
    };
    let streams_of = |kind: &str, keep: &dyn Fn(&Value) -> bool| {
        let mut streams: Vec<Stream> = Vec::new();
        for input in list[kind].as_array().into_iter().flatten().filter(|input| keep(input)) {
            let said = |key: &str| input["properties"][key].as_str().filter(|said| !said.is_empty()).map(str::to_string);
            let index = input["index"].as_u64().and_then(|index| u32::try_from(index).ok());
            let name = said("application.name").or_else(|| said("application.process.binary")).or_else(|| said("media.name"));
            let (Some(index), Some(name), Some(volume)) = (index, name, volume_of(input)) else {
                continue;
            };
            // A browser plays each tab through a stream of its own; they are one row.
            if let Some(known) = streams.iter_mut().find(|known| known.name == name) {
                known.inputs.push(index);
                continue;
            }
            let ids = ["application.id", "application.icon_name", "application.process.binary", "application.name"];
            streams.push(Stream {
                inputs: vec![index],
                pid: said("application.process.id").and_then(|pid| pid.parse().ok()),
                ids: ids.into_iter().filter_map(said).collect(),
                name,
                volume,
            });
        }
        streams
    };
    // A stream that records an output's monitor, as a level meter's, records no one; nor
    // does one held paused.
    let monitors: Vec<&Value> = list["sources"].as_array().into_iter().flatten().filter(|source| source["properties"]["device.class"] == "monitor").collect();
    let records = |output: &Value| {
        output["corked"] != true && !monitors.iter().any(|monitor| monitor["index"] == output["source"] || monitor["name"] == output["source"])
    };
    Some(Mixer {
        sinks: devices("sinks", &info["default_sink_name"]),
        sources: devices("sources", &info["default_source_name"]),
        streams: streams_of("sink_inputs", &|_| true),
        recorders: streams_of("source_outputs", &records),
    })
}

/// The volume after the wheel turned `amount` over its slider: up is louder, two in a hundred
/// for a notch as in Windows, and one for the least a touchpad turns.
fn wheeled(percent: u32, amount: f64) -> u32 {
    const NOTCH: f64 = 15.0;
    let change = -amount * 2.0 / NOTCH;
    let change = if change.abs() < 1.0 { change.signum() } else { change.round() };
    (f64::from(percent.min(100)) + change).clamp(0.0, 100.0) as u32
}

/// Whether a line of `pactl subscribe` tells of something the mixer shows: an output, an
/// input, a stream that plays, or the defaults, which are the server's. Not the clients:
/// each time the sound is read here is one that comes and goes.
fn tells_of_sound(line: &str) -> bool {
    [" on sink", " on source #", " on source-output #", " on server"].iter().any(|what| line.contains(what))
}

/// Asks the watcher to read the sound again.
static LOOK: OnceLock<mpsc::Sender<()>> = OnceLock::new();

/// Whether the sound server is listened to: `pactl subscribe` runs.
static HEARD: AtomicBool = AtomicBool::new(false);

/// Has the sound read again, once it has settled: after a slider is let go, as what was read
/// while it was dragged was behind it and left out.
pub(crate) fn look_again() {
    if let Some(look) = LOOK.get() {
        let _ = look.send(());
    }
}

/// Reads the sound when the server says it changed, and says so when it has: nothing is
/// asked while nothing happens. Without a sound server the menu bar shows no sound item.
pub fn watch(events: Sender<Event>) {
    let (look, looks) = mpsc::channel();
    let _ = LOOK.set(look.clone());
    let listening = std::thread::Builder::new().name("nekoland-sound-events".into()).spawn(move || loop {
        match crate::config::ends_with_us(pactl().arg("subscribe").stdout(Stdio::piped()).stderr(Stdio::null())).spawn() {
            Ok(mut server) => {
                HEARD.store(true, Ordering::Relaxed);
                let lines = server.stdout.take().map(BufReader::new).into_iter().flat_map(BufRead::lines);
                for _ in lines.map_while(Result::ok).filter(|line| tells_of_sound(line)) {
                    if look.send(()).is_err() {
                        return;
                    }
                }
                let _ = server.wait();
                HEARD.store(false, Ordering::Relaxed);
            }
            // Without pactl there is nothing to wait for.
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => {}
        }
        // No server to listen to, or it went away: it is looked for again in a while.
        std::thread::sleep(RETRY);
        if look.send(()).is_err() {
            return;
        }
    });
    let reading = std::thread::Builder::new().name("nekoland-sound".into()).spawn(move || {
        let mut last = None;
        loop {
            let mut now = read();
            // A busy server turns one that asks away now and then; it is not gone for that.
            if now.is_none() && last.is_some() {
                std::thread::sleep(SETTLE);
                now = read();
            }
            if now != last {
                if events.send(Event::Sound(now.clone())).is_err() {
                    return;
                }
                last = now;
            }
            // A server that is listened to yet gave no mixer was too busy to answer, and says
            // nothing when it no longer is: it is asked again in a while.
            let waited = if last.is_none() && HEARD.load(Ordering::Relaxed) {
                looks.recv_timeout(RETRY)
            } else {
                looks.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
            };
            if waited == Err(mpsc::RecvTimeoutError::Disconnected) {
                return;
            }
            std::thread::sleep(SETTLE);
            while looks.try_recv().is_ok() {}
        }
    });
    if let Err(err) = listening.and(reading) {
        tracing::warn!("no sound item: {err}");
    }
}

/// Tells the sound server what is asked of it, one thing after another on a thread of its
/// own, so that what was asked last is what holds. A slider dragged asks faster than a busy
/// server answers, and one asked by many at once turns some away: of what waits, only the
/// last word on each thing is said, and one turned away is said once more.
fn tell(commands: Vec<Vec<String>>) {
    static TELL: OnceLock<mpsc::Sender<Vec<String>>> = OnceLock::new();
    let teller = TELL.get_or_init(|| {
        let (send, asked) = mpsc::channel::<Vec<String>>();
        std::thread::spawn(move || {
            while let Ok(first) = asked.recv() {
                let mut said: Vec<Vec<String>> = Vec::new();
                let waiting: Vec<_> = std::iter::once(first).chain(asked.try_iter()).collect();
                for command in waiting.into_iter().rev() {
                    // The verb and what it is said of, as "set-sink-volume" of a sink.
                    if !said.iter().any(|later| later.get(..2) == command.get(..2)) {
                        said.push(command);
                    }
                }
                for arguments in said.into_iter().rev() {
                    let told = || pactl().args(&arguments).stderr(Stdio::null()).status().is_ok_and(|status| status.success());
                    if !told() {
                        std::thread::sleep(SETTLE);
                        if !told() {
                            tracing::warn!("pactl {}: not done", arguments.join(" "));
                        }
                    }
                }
            }
        });
        send
    });
    for command in commands {
        let _ = teller.send(command);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Mute(Target),
    Volume(Target),
    /// A device to play on, or with `input` to record from, by its place among them.
    Device { input: bool, index: usize },
    Settings,
}

/// What the panel shows; it is drawn again when any of it changes.
#[derive(Clone, PartialEq)]
struct Shown {
    dark: bool,
    mixer: Option<Mixer>,
    /// How far the programs' well is open, in thousandths, and the rows it has room for.
    apps_open: u32,
    rows: usize,
    hovered: Option<Part>,
    scroll: i32,
    /// How tall the panel may be, under the bar.
    room: i32,
}

pub struct Panel {
    /// Its left edge, from the output's.
    x: i32,
    /// Whether programs play, when that last changed, and the rows their well has, or had
    /// as it closes.
    playing: bool,
    toggled: Option<Instant>,
    rows: usize,
    /// How far down what it holds is scrolled, in points.
    scroll: i32,
    pressed: Option<Part>,
    hovered: Option<Part>,
    /// The slider being dragged, and when it last told the sound server.
    dragging: Option<(Target, Instant)>,
    shown: Option<Shown>,
    picture: Option<Picture>,
    id: Id,
}

impl Panel {
    pub(crate) fn dragging(&self) -> bool {
        self.dragging.is_some()
    }

    /// Takes in how many programs play: their well opens as the first comes, and closes
    /// after the last.
    fn follow(&mut self, playing: usize) {
        if (playing > 0) != self.playing {
            self.playing = playing > 0;
            self.toggled = Some(Instant::now());
        }
        if playing > 0 {
            self.rows = playing;
        }
    }

    /// How far the programs' well is open, from 0 to 1.
    fn apps_open(&self, animations: bool) -> f64 {
        let progress = self
            .toggled
            .filter(|_| animations)
            .map_or(1.0, |toggled| ease_out(toggled.elapsed().as_secs_f64() / EXPAND_TIME));
        if self.playing {
            progress
        } else {
            1.0 - progress
        }
    }

    fn layout(&self, mixer: Option<&Mixer>, animations: bool) -> Layout<Part> {
        let inner = WIDTH - PADDING * 2;
        let (mut groups, mut parts) = (Vec::new(), Vec::new());
        let mut y = PADDING;
        let row = |y| rect(PADDING + INSET, y, inner - INSET * 2, LIST_ROW);
        let Some(mixer) = mixer else {
            groups.push((rect(PADDING, y, inner, LIST_ROW + INSET * 2), Some("找不到音效伺服器")));
            return Layout { height: y + LIST_ROW + INSET * 2 + PADDING, groups, parts };
        };
        let devices = [(false, "輸出", &mixer.sinks), (true, "輸入", &mixer.sources)];
        for (input, title, devices) in devices {
            if devices.is_empty() {
                continue;
            }
            let target = if input { Target::Input } else { Target::Output };
            // The title and the slider, as a group of the control center has them, then
            // under a rule the devices to choose among.
            let list = y + GROUP_HEIGHT - 10 + LIST_RULE;
            let height = list - y + LIST_ROW * devices.len() as i32 + INSET;
            groups.push((rect(PADDING, y, inner, height), Some(title)));
            let (icon, track) = slider_row(y + 30);
            parts.push((Part::Mute(target), icon));
            parts.push((Part::Volume(target), track));
            for index in 0..devices.len() {
                parts.push((Part::Device { input, index }, row(list + LIST_ROW * index as i32)));
            }
            y += height + GAP;
        }
        let open = self.apps_open(animations);
        if open > 0.0 {
            let full = TITLE + APP_ROW * self.rows as i32 + INSET;
            let height = (f64::from(full) * open).round() as i32;
            groups.push((rect(PADDING, y, inner, height), Some(APPS)));
            for index in 0..mixer.streams.len() {
                // The name's line, then the slider's, which starts under the name and ends
                // before the mute button at the well's padding.
                let line = y + TITLE + APP_ROW * index as i32 + 22;
                let mute = rect(PADDING + inner - 8 - 24, line, 24, 24);
                let left = PADDING + 12 + APP_ICON + 10 + KNOB;
                parts.push((Part::Mute(Target::App(index)), mute));
                parts.push((Part::Volume(Target::App(index)), rect(left, line, mute.loc.x - 4 - KNOB - left, 24)));
            }
            y += height + (f64::from(GAP) * open).round() as i32;
        }
        groups.push((rect(PADDING, y, inner, LIST_ROW + INSET * 2), None));
        parts.push((Part::Settings, row(y + INSET)));
        Layout { height: y + LIST_ROW + INSET * 2 + PADDING, groups, parts }
    }

    fn part_at(layout: &Layout<Part>, at: Point<i32, Logical>) -> Option<Part> {
        layout.parts.iter().find_map(|(part, area)| {
            // A slider takes the pointer a little past its ends, and its whole row.
            let area = if matches!(part, Part::Volume(_)) {
                Rectangle::new(area.loc - Point::from((8, 2)), area.size + (16, 4).into())
            } else {
                *area
            };
            area.contains(at).then_some(*part)
        })
    }

    /// Draws the panel; `faces` are the names and icons of the programs that play.
    fn draw(&mut self, shown: &Shown, layout: &Layout<Part>, faces: &[(String, Option<ImageSurface>)]) {
        let colors = colors(shown.dark);
        let height = layout.height.min(shown.room);
        let Some((surface, cr)) = draw_panel(WIDTH, height, shown.dark, radius::PANEL) else {
            return;
        };
        // What is scrolled past is cut off at the panel's edge.
        text::rounded_rectangle(&cr, 0.0, 0.0, f64::from(WIDTH), f64::from(height), f64::from(radius::PANEL));
        cr.clip();
        cr.translate(0.0, -f64::from(shown.scroll));
        let (small, label) = (font("", 9.0), font("", 10.0));
        for (group, title) in &layout.groups {
            if group.size.h < 2 {
                continue;
            }
            draw_well(&cr, &colors, *group, f64::from(radius::WELL));
            if let Some(title) = title.filter(|_| group.size.h >= TITLE) {
                let (x, y) = (f64::from(group.loc.x + 12), f64::from(group.loc.y + 18));
                show_text(&cr, title, &small, x, y, colors.ink_3);
            }
        }
        let Some(mixer) = shown.mixer.as_ref() else {
            drop(cr);
            self.picture = text::picture(surface);
            return;
        };
        // The programs' rows show as far as their well has opened.
        let apps = layout.groups.iter().find(|(_, title)| *title == Some(APPS)).map(|(well, _)| to_f64(*well));
        for (part, area) in &layout.parts {
            let (x, y, w, h) = to_f64(*area);
            let center = y + h / 2.0;
            match *part {
                Part::Mute(target) => {
                    let Some(volume) = mixer.volume(target) else {
                        continue;
                    };
                    cr.save().ok();
                    if let Some((x, y, w, h)) = apps.filter(|_| matches!(target, Target::App(_))) {
                        cr.rectangle(x, y, w, h);
                        cr.clip();
                    }
                    if shown.hovered == Some(*part) {
                        draw_well(&cr, &colors, *area, f64::from(radius::INNER));
                    }
                    let silent = volume.muted || volume.percent == 0;
                    let icon = match target {
                        Target::Input if silent => "microphone-disabled-symbolic",
                        Target::Input => "microphone-sensitivity-high-symbolic",
                        _ => sound_icon(volume),
                    };
                    draw_icon(&cr, icon, x + 4.0, center, colors.ink);
                    cr.restore().ok();
                }
                Part::Volume(target) => {
                    let Some(volume) = mixer.volume(target) else {
                        continue;
                    };
                    let level = if volume.muted { 0.0 } else { f64::from(volume.percent.min(100)) / 100.0 };
                    let Target::App(index) = target else {
                        draw_valued_slider(&cr, &colors, shown.dark, *area, level);
                        continue;
                    };
                    cr.save().ok();
                    if let Some((x, y, w, h)) = apps {
                        cr.rectangle(x, y, w, h);
                        cr.clip();
                    }
                    draw_slider(&cr, &colors, shown.dark, (x, center, w), level);
                    // Beside the name's line and the slider's, the icon; on the name's, the
                    // value at the well's padding.
                    let (left, name_center) = (x - f64::from(KNOB), center - 22.0);
                    let icon = f64::from(APP_ICON);
                    let (icon_x, icon_y) = (left - 10.0 - icon, center - 10.0 - icon / 2.0);
                    match faces.get(index).and_then(|(_, icon)| icon.as_ref()) {
                        Some(picture) => {
                            cr.save().ok();
                            cr.translate(icon_x, icon_y);
                            crate::stacks::paint_fitted(&cr, picture, icon, 1.0);
                            cr.restore().ok();
                        }
                        None => {
                            draw_well(&cr, &colors, rect(icon_x as i32, icon_y as i32, APP_ICON, APP_ICON), f64::from(radius::INNER));
                            draw_icon(&cr, "audio-x-generic-symbolic", icon_x + 6.0, center - 10.0, colors.ink_3);
                        }
                    }
                    let value = value_layout(&cr, &format!("{:.0}%", level * 100.0));
                    let (value_width, value_height) = value.pixel_size();
                    let right = f64::from(WIDTH - PADDING - 12);
                    cr.set_source_rgb(colors.ink_3.0, colors.ink_3.1, colors.ink_3.2);
                    cr.move_to(right - f64::from(value_width), name_center - f64::from(value_height) / 2.0);
                    pangocairo::functions::show_layout(&cr, &value);
                    let name = faces.get(index).map_or("", |(name, _)| name.as_str());
                    let width = right - f64::from(value_width) - 8.0 - left;
                    show_line(&cr, name, &label, (left, name_center, width), colors.ink);
                    cr.restore().ok();
                }
                Part::Device { input, index } => {
                    let devices = if input { &mixer.sources } else { &mixer.sinks };
                    let Some(device) = devices.get(index) else {
                        continue;
                    };
                    if index == 0 {
                        rule(&cr, &colors, x, y - f64::from(LIST_RULE) / 2.0, w);
                    }
                    let color = draw_list_row(&cr, &colors, *area, shown.hovered == Some(*part));
                    if device.default {
                        show_text(&cr, "✓", &label, x + 10.0, center, color);
                    }
                    show_line(&cr, &device.description, &label, (x + 34.0, center, w - 44.0), color);
                }
                Part::Settings => {
                    let color = draw_list_row(&cr, &colors, *area, shown.hovered == Some(*part));
                    show_text(&cr, "聲音設定…", &label, x + 8.0, center, color);
                }
            }
        }
        drop(cr);
        self.picture = text::picture(surface);
    }
}

impl Nekoland {
    /// Whether a slider of the sound is being dragged, in its panel or the control center.
    pub(crate) fn sound_dragging(&self) -> bool {
        self.menu_bar.sound_panel().is_some_and(Panel::dragging)
            || self.menu_bar.control().is_some_and(|control| control.dragging())
    }

    /// The bar's own sound item after the mixer changed here, ahead of the sound server.
    fn sound_changed(&mut self) {
        let volume = self.menu_bar.mixer.as_ref().and_then(Mixer::output).map(|device| device.volume);
        if self.menu_bar.sound != volume {
            self.menu_bar.sound = volume;
            self.menu_bar.items_revision += 1;
        }
    }

    /// Sets how loud `target` is: here at once, and at the sound server when `tell`. As on
    /// the Mac, moving a slider unmutes what it is for.
    // shortcut: every channel is set alike, which loses a balance set elsewhere; set each by
    // its share once there is a balance to set here.
    pub(crate) fn set_sound_volume(&mut self, target: Target, percent: u32, tell_server: bool) {
        let Some(mixer) = self.menu_bar.mixer.as_mut() else {
            return;
        };
        let Some(volume) = mixer.volume_mut(target) else {
            return;
        };
        let unmute = volume.muted;
        *volume = Volume { percent, muted: false };
        if tell_server {
            let (kind, names) = mixer.addresses(target);
            let mut commands = Vec::new();
            for name in names {
                commands.push(vec![format!("set-{kind}-volume"), name.clone(), format!("{percent}%")]);
                if unmute {
                    commands.push(vec![format!("set-{kind}-mute"), name, "0".into()]);
                }
            }
            tell(commands);
        }
        self.sound_changed();
    }

    pub(crate) fn toggle_sound_mute(&mut self, target: Target) {
        let Some(mixer) = self.menu_bar.mixer.as_mut() else {
            return;
        };
        let Some(volume) = mixer.volume_mut(target) else {
            return;
        };
        volume.muted = !volume.muted;
        let muted = u8::from(volume.muted).to_string();
        let (kind, names) = mixer.addresses(target);
        tell(names.into_iter().map(|name| vec![format!("set-{kind}-mute"), name, muted.clone()]).collect());
        self.sound_changed();
    }

    /// Plays on the output at `index`, or with `input` records from the input there.
    pub(crate) fn choose_sound_device(&mut self, input: bool, index: usize) {
        let Some(mixer) = self.menu_bar.mixer.as_mut() else {
            return;
        };
        let devices = if input { &mut mixer.sources } else { &mut mixer.sinks };
        let Some(name) = devices.get(index).map(|device| device.name.clone()) else {
            return;
        };
        for (other, device) in devices.iter_mut().enumerate() {
            device.default = other == index;
        }
        let kind = if input { "source" } else { "sink" };
        let mut commands = vec![vec![format!("set-default-{kind}"), name.clone()]];
        if !input {
            // What plays stays on the output it started on unless the server moves it, which
            // not every one does: each stream is moved after the default.
            let inputs = mixer.streams.iter().flat_map(|stream| &stream.inputs);
            commands.extend(inputs.map(|input| vec!["move-sink-input".into(), input.to_string(), name.clone()]));
        }
        tell(commands);
        self.sound_changed();
    }

    /// Opens the sound's panel under the bar's sound item, or closes it.
    pub(crate) fn toggle_sound_panel(&mut self) {
        if self.menu_bar.sound_panel().is_some() {
            self.close_menu();
            return;
        }
        let Some(anchor) = self.sound_anchor() else {
            return;
        };
        let width = self.bar_area().map_or(0, |area| area.size.w);
        let playing = self.menu_bar.mixer.as_ref().map_or(0, |mixer| mixer.streams.len());
        self.menu_bar.show(Popup::Sound(Panel {
            x: (anchor.loc.x + anchor.size.w / 2 - WIDTH / 2).min(width - WIDTH - 6).max(6),
            playing: playing > 0,
            toggled: None,
            rows: playing,
            scroll: 0,
            pressed: None,
            hovered: None,
            dragging: None,
            shown: None,
            picture: None,
            id: Id::new(),
        }));
    }

    /// What a program that plays is called and its icon: those of the window its process
    /// has, or of the desktop entry one of its names finds; else the name it gave.
    fn stream_face(&mut self, stream: &Stream, dark: bool) -> (String, Option<ImageSurface>) {
        self.app_face((stream.pid, &stream.ids, &stream.name), APP_ICON, dark)
    }

    /// What a program is called and its icon, `size` points, from its process, the names it
    /// goes by and the name it gave, as for a program that plays.
    pub(crate) fn app_face(
        &mut self,
        (pid, ids, given): (Option<i32>, &[String], &str),
        size: i32,
        dark: bool,
    ) -> (String, Option<ImageSurface>) {
        let window = self.all_windows().find(|window| pid.is_some() && self.window_pid(window) == pid);
        let window = window.map(|window| window_names(window).1);
        for id in window.iter().chain(ids) {
            let info = self.apps.info(id).clone();
            // Without a desktop entry there is no name.
            if let Some(name) = info.name.filter(|name| !name.is_empty()) {
                let icon = info.icon_name.and_then(|icon| self.dock_icon(&icon, size, dark));
                return (name, icon);
            }
        }
        (given.to_string(), None)
    }

    /// Draws the panel again when anything it shows changed.
    pub(crate) fn refresh_sound_panel(&mut self) {
        let dark = self.menu_bar.dark;
        let animations = self.config.animations;
        let room = self.bar_size().h - (MENU_BAR_HEIGHT + GAP_BELOW_BAR) - crate::notices::MARGIN;
        let mixer = self.menu_bar.mixer.clone();
        let Some(panel) = self.menu_bar.sound_panel_mut() else {
            return;
        };
        panel.follow(mixer.as_ref().map_or(0, |mixer| mixer.streams.len()));
        let layout = panel.layout(mixer.as_ref(), animations);
        panel.scroll = panel.scroll.clamp(0, (layout.height - room).max(0));
        let shown = Shown {
            dark,
            apps_open: (panel.apps_open(animations) * 1000.0).round() as u32,
            rows: panel.rows,
            hovered: panel.hovered,
            scroll: panel.scroll,
            room,
            mixer,
        };
        if panel.shown.as_ref() == Some(&shown) && panel.picture.is_some() {
            return;
        }
        let waits = text::icon_waits();
        let streams = shown.mixer.as_ref().map(|mixer| mixer.streams.as_slice()).unwrap_or_default();
        let faces: Vec<_> = streams.iter().map(|stream| self.stream_face(stream, dark)).collect();
        if let Some(panel) = self.menu_bar.sound_panel_mut() {
            panel.draw(&shown, &layout, &faces);
            panel.shown = (text::icon_waits() == waits).then_some(shown);
        }
    }

    pub(crate) fn sound_panel_overlay(&self) -> Option<Overlay<'_>> {
        let output = self.bar_area()?;
        let panel = self.menu_bar.sound_panel()?;
        let picture = panel.picture.as_ref()?;
        Some(Overlay {
            id: &panel.id,
            rect: Rectangle::new(output.loc + Point::from((panel.x, MENU_BAR_HEIGHT + GAP_BELOW_BAR)), picture.size),
            glass: Some((Tier::Menu, radius::PANEL)),
            alpha: 1.0,
            fade: self.menu_bar.popup_fade(self.config.animations),
            picture,
        })
    }

    /// Where a point of the output is in what the panel holds, scrolled as it is, and whether
    /// it is on the panel.
    fn sound_panel_at(&self, local: Point<i32, Logical>) -> Option<(Point<i32, Logical>, bool)> {
        let panel = self.menu_bar.sound_panel()?;
        let size = panel.picture.as_ref()?.size;
        let at = local - Point::from((panel.x, MENU_BAR_HEIGHT + GAP_BELOW_BAR));
        Some((at + Point::from((0, panel.scroll)), Rectangle::new((0, 0).into(), size).contains(at)))
    }

    /// The part of the panel at a point of the output.
    fn sound_part_at(&self, local: Point<i32, Logical>) -> Option<Part> {
        let (at, _) = self.sound_panel_at(local).filter(|(_, inside)| *inside)?;
        let layout = self.menu_bar.sound_panel()?.layout(self.menu_bar.mixer.as_ref(), self.config.animations);
        Panel::part_at(&layout, at)
    }

    /// A press on the output, at `local`. Returns whether it was on the panel.
    pub(crate) fn sound_press(&mut self, local: Point<i32, Logical>) -> bool {
        if !self.sound_panel_at(local).is_some_and(|(_, inside)| inside) {
            return false;
        }
        let part = self.sound_part_at(local);
        let Some(panel) = self.menu_bar.sound_panel_mut() else {
            return false;
        };
        match part {
            Some(Part::Volume(target)) => {
                panel.dragging = Some((target, Instant::now() - SET_EVERY));
                self.sound_drag(local, false);
            }
            _ => panel.pressed = part,
        }
        true
    }

    pub(crate) fn sound_motion(&mut self, local: Point<i32, Logical>) {
        if self.menu_bar.sound_panel().is_some_and(Panel::dragging) {
            self.sound_drag(local, false);
            return;
        }
        let hovered = self.sound_part_at(local);
        if let Some(panel) = self.menu_bar.sound_panel_mut() {
            panel.hovered = hovered;
        }
    }

    pub(crate) fn sound_release(&mut self, local: Point<i32, Logical>) {
        if self.menu_bar.sound_panel().is_some_and(Panel::dragging) {
            self.sound_drag(local, true);
            if let Some(panel) = self.menu_bar.sound_panel_mut() {
                panel.dragging = None;
            }
            look_again();
            return;
        }
        let under = self.sound_part_at(local);
        let pressed = self.menu_bar.sound_panel_mut().and_then(|panel| panel.pressed.take());
        match pressed.filter(|&part| Some(part) == under) {
            Some(Part::Mute(target)) => self.toggle_sound_mute(target),
            Some(Part::Device { input, index }) => self.choose_sound_device(input, index),
            Some(Part::Settings) => {
                self.close_menu();
                self.run_menu_command(MenuCommand::SettingsPage("聲音"));
            }
            Some(Part::Volume(_)) | None => {}
        }
    }

    /// The wheel over a slider turns it, as on the Mac and in Windows, and elsewhere over the
    /// panel scrolls what it holds. Returns whether it was over it.
    pub fn sound_scroll(&mut self, pos: Point<f64, Logical>, amount: f64) -> bool {
        let inside = self.local(pos).and_then(|local| self.sound_panel_at(local)).is_some_and(|(_, inside)| inside);
        if !inside || !self.menu_bar_shown() {
            return false;
        }
        if let Some(Part::Volume(target)) = self.local(pos).and_then(|local| self.sound_part_at(local)) {
            let volume = self.menu_bar.mixer.as_ref().and_then(|mixer| mixer.volume(target)).map(|volume| volume.percent);
            if let Some(percent) = volume.filter(|_| amount != 0.0) {
                self.set_sound_volume(target, wheeled(percent, amount), true);
            }
            return true;
        }
        // It is kept within what there is to scroll when the panel is drawn next.
        if let Some(panel) = self.menu_bar.sound_panel_mut() {
            panel.scroll += amount.round() as i32;
        }
        true
    }

    /// Moves the dragged slider to the pointer, and tells the sound server every so often,
    /// and when it is let go, `last`.
    fn sound_drag(&mut self, local: Point<i32, Logical>, last: bool) {
        let Some((at, _)) = self.sound_panel_at(local) else {
            return;
        };
        let mixer = self.menu_bar.mixer.as_ref();
        let animations = self.config.animations;
        let Some(panel) = self.menu_bar.sound_panel() else {
            return;
        };
        let Some((target, told)) = panel.dragging else {
            return;
        };
        let Some(track) = panel.layout(mixer, animations).find(Part::Volume(target)) else {
            return;
        };
        let level = (f64::from(at.x - track.loc.x) / f64::from(track.size.w)).clamp(0.0, 1.0);
        let tell_server = last || told.elapsed() >= SET_EVERY;
        if let Some(panel) = self.menu_bar.sound_panel_mut().filter(|_| tell_server) {
            panel.dragging = Some((target, Instant::now()));
        }
        self.set_sound_volume(target, (level * 100.0).round() as u32, tell_server);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // As WSLg's PulseAudio answers, with a browser playing two tabs and paplay a file.
    const LIST: &str = r#"{"modules":[{"name":"module-rdp-sink"}],
        "sinks":[
          {"index":1,"state":"RUNNING","name":"RDPSink","description":"RDP Sink","mute":false,
           "volume":{"front-left":{"value":26214,"value_percent":"40%","db":"-23.88 dB"},
                     "front-right":{"value":32768,"value_percent":"50%","db":"-18.06 dB"}},
           "properties":{"device.description":"RDP Sink","device.class":"abstract"}},
          {"index":2,"state":"SUSPENDED","name":"alsa_output.usb","mute":true,
           "volume":{"mono":{"value":65536,"value_percent":"100%","db":"0.00 dB"}},"properties":{}}],
        "sources":[
          {"index":1,"name":"RDPSink.monitor","description":"Monitor of RDP Sink","mute":false,
           "volume":{"mono":{"value":65536,"value_percent":"100%","db":"0.00 dB"}},
           "properties":{"device.class":"monitor"}},
          {"index":2,"name":"RDPSource","description":"RDP Source","mute":false,
           "volume":{"mono":{"value":49152,"value_percent":" 75%","db":"-7.50 dB"}},
           "properties":{"device.class":"abstract"}}],
        "sink_inputs":[
          {"index":7,"sink":1,"mute":false,
           "volume":{"front-left":{"value":3000,"value_percent":"5%","db":"-80.36 dB"}},
           "properties":{"application.name":"paplay","media.name":"/dev/zero",
                         "application.process.id":"158569","application.process.binary":"pacat"}},
          {"index":9,"sink":1,"mute":true,
           "volume":{"front-left":{"value":65536,"value_percent":"100%","db":"0.00 dB"}},
           "properties":{"application.name":"Firefox","application.id":"org.mozilla.firefox",
                         "application.icon_name":"firefox","application.process.binary":"firefox"}},
          {"index":12,"sink":1,"mute":false,
           "volume":{"front-left":{"value":65536,"value_percent":"100%","db":"0.00 dB"}},
           "properties":{"application.name":"Firefox"}},
          {"index":13,"sink":1,"mute":false,"volume":{},"properties":{"application.name":"Broken"}}],
        "source_outputs":[
          {"index":20,"source":2,"corked":false,"mute":false,
           "volume":{"mono":{"value":65536,"value_percent":"100%","db":"0.00 dB"}},
           "properties":{"application.name":"parecord","application.process.id":"4242"}},
          {"index":21,"source":1,"corked":false,"mute":false,
           "volume":{"mono":{"value":65536,"value_percent":"100%","db":"0.00 dB"}},
           "properties":{"application.name":"Level meter"}},
          {"index":22,"source":2,"corked":true,"mute":false,
           "volume":{"mono":{"value":65536,"value_percent":"100%","db":"0.00 dB"}},
           "properties":{"application.name":"Paused"}}],
        "clients":[],"cards":[]}"#;
    const INFO: &str = r#"{"server_name":"pulseaudio","default_sink_name":"RDPSink","default_source_name":"RDPSource"}"#;

    #[test]
    fn the_wheel_turns_a_volume_up_when_turned_up() {
        assert_eq!(wheeled(50, -15.0), 52);
        assert_eq!(wheeled(50, 30.0), 46);
        // The least a touchpad turns still moves it, and it stays within what a slider shows.
        assert_eq!(wheeled(50, 0.5), 49);
        assert_eq!(wheeled(99, -45.0), 100);
        assert_eq!(wheeled(1, 45.0), 0);
        assert_eq!(wheeled(130, 15.0), 98);
    }

    #[test]
    fn the_mixer_is_read_from_pactl() {
        let mixer = parse(LIST, INFO).unwrap();
        let device = |name: &str, description: &str, default, percent, muted| Device {
            name: name.into(),
            description: description.into(),
            default,
            volume: Volume { percent, muted },
        };
        // The loudest channel is the volume; a device without a description goes by its name.
        assert_eq!(
            mixer.sinks,
            vec![
                device("RDPSink", "RDP Sink", true, 50, false),
                device("alsa_output.usb", "alsa_output.usb", false, 100, true),
            ]
        );
        // The monitor of an output is not an input.
        assert_eq!(mixer.sources, vec![device("RDPSource", "RDP Source", true, 75, false)]);
        assert_eq!(mixer.output().map(|device| device.volume.percent), Some(50));
        assert_eq!(mixer.volume(Target::Input), Some(Volume { percent: 75, muted: false }));
        // What records a monitor, or is paused, records no one.
        let recorders: Vec<_> = mixer.recorders.iter().map(|stream| (stream.name.as_str(), stream.pid)).collect();
        assert_eq!(recorders, [("parecord", Some(4242))]);
    }

    #[test]
    fn the_streams_of_a_program_are_one_row() {
        let mixer = parse(LIST, INFO).unwrap();
        assert_eq!(
            mixer.streams,
            vec![
                Stream {
                    inputs: vec![7],
                    name: "paplay".into(),
                    pid: Some(158569),
                    ids: vec!["pacat".into(), "paplay".into()],
                    volume: Volume { percent: 5, muted: false },
                },
                Stream {
                    inputs: vec![9, 12],
                    name: "Firefox".into(),
                    pid: None,
                    ids: vec!["org.mozilla.firefox".into(), "firefox".into(), "firefox".into(), "Firefox".into()],
                    volume: Volume { percent: 100, muted: true },
                },
            ]
        );
        assert_eq!(mixer.addresses(Target::App(1)), ("sink-input", vec!["9".to_string(), "12".to_string()]));
        assert_eq!(mixer.addresses(Target::Output), ("sink", vec!["RDPSink".to_string()]));
        assert_eq!(mixer.addresses(Target::App(5)), ("sink-input", Vec::new()));
    }

    #[test]
    fn without_a_sound_server_there_is_no_mixer() {
        assert_eq!(parse("", INFO), None);
        assert_eq!(parse(LIST, "Connection failure: Connection refused"), None);
        // One with nothing to play on has a mixer with nothing in it.
        assert_eq!(parse("{}", "{}"), Some(Mixer::default()));
    }

    #[test]
    fn only_what_the_mixer_shows_has_it_read_again() {
        for line in [
            "Event 'change' on sink #1",
            "Event 'new' on sink-input #5",
            "Event 'remove' on sink-input #5",
            "Event 'change' on source #2",
            "Event 'new' on source-output #3",
            "Event 'change' on server #0",
        ] {
            assert!(tells_of_sound(line), "{line}");
        }
        // Reading the sound is itself a client that comes and goes.
        for line in ["Event 'new' on client #14", "Event 'remove' on client #14"] {
            assert!(!tells_of_sound(line), "{line}");
        }
    }
}
