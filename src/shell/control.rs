//! The control center, as the Mac's: a panel of the menus' glass under its icon in the menu
//! bar, with what is recording; the network, Bluetooth, Do Not Disturb, light or dark, Night
//! Shift and a screenshot; the display's brightness, the volume and the microphone, where the
//! sound plays and is recorded from, and what is playing. A tile that is on is solid ink, as
//! anything chosen is in Nekoland.

use std::{
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

use cairo::{Context, ImageSurface};
use smithay::{
    backend::renderer::element::Id,
    utils::{Logical, Point, Rectangle, Size},
};

use crate::{
    config,
    glass::Tier,
    menubar::{
        colors, font, network_icon, show_text, sound_icon, Colors, Overlay, Popup, MENU_BAR_HEIGHT,
    },
    privacy::{self, InUse},
    radius,
    sound::{self, Device, Target},
    system::{self, Network, Player, Volume, Wifi},
    text::{self, Picture},
    Nekoland,
};

mod draw;
mod input;

pub(crate) use draw::*;

pub(crate) const WIDTH: i32 = 320;
pub(crate) const PADDING: i32 = crate::radius::PANEL_GAP;
pub(crate) const GAP: i32 = 8;
const TILE_HEIGHT: i32 = 52;
pub(crate) const GROUP_HEIGHT: i32 = 64;
/// A group's second slider, under its first.
const SLIDER_ROW: i32 = 32;
const IN_USE_ROW: i32 = 22;
/// The output's row in its group, and the group's padding around it.
const OUTPUT_ROW: i32 = 36;
pub(crate) const INSET: i32 = crate::radius::WELL_GAP;
/// A row of the lists that open, the networks and the outputs, and the rule above the last.
pub(crate) const LIST_ROW: i32 = 30;
pub(crate) const LIST_RULE: i32 = 9;
/// The room a well's title takes at its top.
pub(crate) const WELL_TITLE: i32 = 26;
const PLAYER_HEIGHT: i32 = 64;
const ART: i32 = 40;
const BUTTON: i32 = 28;
pub(crate) const ICON: i32 = 16;
/// A slider's knob, its radius.
pub(crate) const KNOB: i32 = 7;
pub(crate) const OPEN_TIME: f64 = 0.16;
pub(crate) const EXPAND_TIME: f64 = 0.2;
/// How much a tile shrinks while pressed.
const PRESSED_SCALE: f64 = 0.97;
/// How often a dragged slider tells the system, which takes a process each time.
pub(crate) const SET_EVERY: Duration = Duration::from_millis(50);
/// How often what the panel shows is read again while it is open.
const READ_EVERY: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    InUse,
    Network,
    Bluetooth,
    /// Who may find this computer to send it files, as the Mac's AirDrop tile.
    KoukeDrop,
    Quiet,
    Dark,
    Night,
    /// Low Power Mode, with the battery's charge under it, on a computer with a battery.
    LowPower,
    Screenshot,
    Wifi(usize),
    WifiPower,
    WifiSettings,
    Brightness,
    /// The sound's title, which opens its panel.
    Sound,
    Mute,
    Volume,
    MicrophoneMute,
    Microphone,
    Output,
    Sink(usize),
    Input,
    Source(usize),
    Player,
    Previous,
    PlayPause,
    Next,
    /// The lights' title, which opens Settings' 燈光.
    Lights,
    LightsOn,
    LightsBrightness,
    LightsProfile(usize),
}

impl Part {
    fn is_slider(self) -> bool {
        matches!(self, Part::Brightness | Part::Volume | Part::Microphone | Part::LightsBrightness)
    }

    fn is_tile(self) -> bool {
        matches!(
            self,
            Part::Network
                | Part::Bluetooth
                | Part::KoukeDrop
                | Part::Quiet
                | Part::Dark
                | Part::Night
                | Part::LowPower
                | Part::Screenshot
        )
    }
}

/// The lists that open in the panel, one at a time.
#[derive(Clone, Copy, Debug, PartialEq)]
enum List {
    Wifi,
    Output,
    Input,
}

/// What is read off the compositor's thread, when the panel opens and every `READ_EVERY`.
struct Found {
    brightness: Option<u32>,
    wifi: Option<Wifi>,
    player: Option<Player>,
    koukedrop: KoukeDrop,
}

/// KoukeDrop as nekoland-koukedrop last wrote it to its state file; none, as it is while the
/// program is not running, reads as closed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct KoukeDrop {
    everyone: bool,
    /// When finding it by everyone ends, in seconds since 1970; 0 for no end.
    until: u64,
    /// No Wi-Fi card that can do it: clicking explains, in KoukeDrop's window.
    no_radio: bool,
}

/// Reads the state file's `key=value` lines.
fn parse_koukedrop(text: &str) -> KoukeDrop {
    let mut state = KoukeDrop::default();
    for (key, value) in text.lines().filter_map(|line| line.trim().split_once('=')) {
        match key {
            "mode" => state.everyone = value == "everyone",
            "until" => state.until = value.parse().unwrap_or(0),
            "radio" => state.no_radio = value == "none",
            _ => {}
        }
    }
    state
}

fn read_koukedrop() -> KoukeDrop {
    std::env::var_os("XDG_RUNTIME_DIR")
        .and_then(|runtime| std::fs::read_to_string(std::path::Path::new(&runtime).join("nekoland/koukedrop")).ok())
        .map_or_else(KoukeDrop::default, |text| parse_koukedrop(&text))
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Whether the tile is on and what it says under its title, at `now`.
fn koukedrop_face(state: KoukeDrop, now: u64) -> (bool, String) {
    match state {
        KoukeDrop { no_radio: true, .. } => (false, "沒有網卡".into()),
        KoukeDrop { everyone: true, until: 0, .. } => (true, "所有人".into()),
        KoukeDrop { everyone: true, until, .. } if until > now => {
            (true, format!("所有人・{} 分鐘", (until - now).div_ceil(60)))
        }
        _ => (false, "關閉".into()),
    }
}

/// What the panel shows; it is drawn again when any of it changes.
#[derive(Clone, PartialEq)]
struct Shown {
    dark: bool,
    quiet: bool,
    night: bool,
    low_power: bool,
    battery: Option<system::Battery>,
    in_use: InUse,
    network: Option<Network>,
    wifi: Option<Wifi>,
    volume: Option<Volume>,
    microphone: Option<Volume>,
    brightness: Option<u32>,
    sinks: Vec<Device>,
    sources: Vec<Device>,
    player: Option<Player>,
    lights: Option<Lights>,
    koukedrop: (bool, String),
    /// How far each list is open, in thousandths.
    wifi_open: u32,
    output_open: u32,
    input_open: u32,
    pressed: Option<Part>,
    hovered: Option<Part>,
}

/// The lights, once they have been set in Settings: whether on, how bright in thousandths, the
/// effect, the profiles and the one set.
#[derive(Clone, PartialEq)]
struct Lights {
    on: bool,
    brightness: u32,
    effect: &'static str,
    profiles: Vec<String>,
    current: Option<String>,
}

/// A profile's pill, about as wide as its name.
fn profile_width(name: &str) -> i32 {
    let wide: i32 = name.chars().map(|letter| if letter.is_ascii() { 7 } else { 13 }).sum();
    (wide + 20).min(WIDTH - PADDING * 2 - 24)
}

const PROFILE_ROW: i32 = 26;

pub struct ControlCenter {
    /// Its left edge, from the output's.
    x: i32,
    lights: Option<Lights>,
    found: Option<Receiver<Found>>,
    // What decides where everything is, as of the last refresh.
    in_use: InUse,
    night_available: bool,
    has_battery: bool,
    has_volume: bool,
    bluetooth: bool,
    koukedrop: KoukeDrop,
    brightness: Option<u32>,
    sinks: Vec<Device>,
    sources: Vec<Device>,
    wifi: Option<Wifi>,
    microphone: Option<Volume>,
    player: Option<Player>,
    /// The cover of what plays, by the path it was read from.
    art: Option<(String, Option<ImageSurface>)>,
    /// The cover being read, until it is.
    art_read: Option<(String, crate::stacks::Reading)>,
    open: Option<List>,
    /// The list closing as `open` opens, and when that began.
    closing: Option<List>,
    toggled: Option<Instant>,
    pressed: Option<Part>,
    hovered: Option<Part>,
    /// The slider being dragged, and when it last told the system.
    dragging: Option<(Part, Instant)>,
    shown: Option<Shown>,
    picture: Option<Picture>,
    id: Id,
}

/// The wells a panel's parts sit in, each with its title, and the parts, all from the
/// panel's corner.
pub(crate) struct Layout<Part> {
    pub(crate) height: i32,
    pub(crate) groups: Vec<(Rectangle<i32, Logical>, Option<&'static str>)>,
    pub(crate) parts: Vec<(Part, Rectangle<i32, Logical>)>,
}

impl<Part: Copy + PartialEq> Layout<Part> {
    pub(crate) fn find(&self, part: Part) -> Option<Rectangle<i32, Logical>> {
        self.parts
            .iter()
            .find(|(found, _)| *found == part)
            .map(|(_, rect)| *rect)
    }
}

pub(crate) fn rect(x: i32, y: i32, w: i32, h: i32) -> Rectangle<i32, Logical> {
    Rectangle::new((x, y).into(), (w, h).into())
}

/// How far along a slider's `track` the pointer at `x` is, from 0 to 1; 0 on one with no
/// width.
pub(crate) fn slider_level(x: i32, track: Rectangle<i32, Logical>) -> f64 {
    if track.size.w <= 0 {
        return 0.0;
    }
    (f64::from(x - track.loc.x) / f64::from(track.size.w)).clamp(0.0, 1.0)
}

pub(crate) fn ease_out(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// What is recording, in the order the bar's dots are, with each one's colour.
fn recording(in_use: InUse) -> Vec<(&'static str, (f64, f64, f64))> {
    [
        (in_use.microphone, "麥克風", privacy::MICROPHONE),
        (in_use.camera, "相機", privacy::CAMERA),
        (in_use.screen, "螢幕錄製", privacy::SCREEN),
        (in_use.input, "鍵盤與滑鼠", privacy::INPUT),
    ]
    .into_iter()
    .filter(|(on, ..)| *on)
    .map(|(_, name, color)| (name, color))
    .collect()
}

fn read_found() -> Found {
    Found {
        brightness: system::read_brightness(),
        wifi: system::read_wifi(),
        player: system::read_player(),
        koukedrop: read_koukedrop(),
    }
}

impl ControlCenter {
    pub(crate) fn dragging(&self) -> bool {
        self.dragging.is_some()
    }

    fn new(anchor: Rectangle<i32, Logical>, output_width: i32) -> Self {
        let (send, found) = mpsc::channel();
        // It stops once the panel closes and nobody takes what it reads.
        let spawned = std::thread::Builder::new()
            .name("nekoland-control".into())
            .spawn(move || {
                while send.send(read_found()).is_ok() {
                    std::thread::sleep(READ_EVERY);
                }
            });
        if let Err(err) = &spawned {
            tracing::warn!("control center: {err}");
        }
        Self {
            x: (anchor.loc.x + anchor.size.w / 2 - WIDTH / 2)
                .min(output_width - WIDTH - 6)
                .max(6),
            lights: None,
            found: spawned.is_ok().then_some(found),
            in_use: InUse::default(),
            night_available: false,
            has_battery: false,
            has_volume: false,
            bluetooth: system::has_bluetooth(),
            koukedrop: read_koukedrop(),
            brightness: None,
            sinks: Vec::new(),
            sources: Vec::new(),
            wifi: None,
            microphone: None,
            player: None,
            art: None,
            art_read: None,
            open: None,
            closing: None,
            toggled: None,
            pressed: None,
            hovered: None,
            dragging: None,
            shown: None,
            picture: None,
            id: Id::new(),
        }
    }

    /// How far `list` is open, from 0 to 1.
    fn expansion(&self, list: List) -> f64 {
        let progress = self.toggled.map_or(1.0, |toggled| {
            ease_out(toggled.elapsed().as_secs_f64() / EXPAND_TIME)
        });
        if self.open == Some(list) {
            progress
        } else if self.closing == Some(list) {
            1.0 - progress
        } else {
            0.0
        }
    }

    /// Opens `list`, or closes it if it is open, closing any other.
    fn toggle(&mut self, list: List) {
        self.closing = self.open;
        self.open = (self.open != Some(list)).then_some(list);
        self.toggled = Some(Instant::now());
        self.hovered = None;
    }

    /// Does what the Wi-Fi tile, or a row of its list, does when it is clicked.
    fn activate_wifi(&mut self, part: Part) {
        match part {
            Part::Network => {
                // The list read when the panel opens is what was last heard; it is heard again.
                if self.open != Some(List::Wifi) && self.wifi.as_ref().is_some_and(|wifi| wifi.on) {
                    system::run("nmcli", &["device", "wifi", "rescan"]);
                }
                self.toggle(List::Wifi);
            }
            Part::Wifi(index) => {
                let Some(network) = self.wifi.as_ref().and_then(|wifi| wifi.networks.get(index)) else {
                    return;
                };
                if !network.active {
                    system::join_wifi(&network.ssid);
                }
                self.toggle(List::Wifi);
            }
            Part::WifiSettings => {
                config::spawn("NEKOLAND_SETTINGS_PAGE=Wi-Fi nekoland-settings");
                self.toggle(List::Wifi);
            }
            Part::WifiPower => {
                let Some(wifi) = self.wifi.as_mut() else {
                    return;
                };
                wifi.on = !wifi.on;
                if !wifi.on {
                    wifi.networks.clear();
                }
                system::run("nmcli", &["radio", "wifi", if wifi.on { "on" } else { "off" }]);
                self.hovered = None;
            }
            _ => {}
        }
    }

    fn layout(&self) -> Layout<Part> {
        let inner = WIDTH - PADDING * 2;
        let mut groups = Vec::new();
        let mut parts = Vec::new();
        let mut y = PADDING;
        let row = |y| rect(PADDING + INSET, y, inner - INSET * 2, LIST_ROW);

        self.layout_tiles(&mut groups, &mut parts, &mut y);

        // A list that opens: the well grows to it, and what is in it is there once it has.
        let mut list = |y: &mut i32, open: f64, full: i32, fill: &mut dyn FnMut(i32)| {
            if open <= 0.0 {
                return;
            }
            let height = (f64::from(full) * open).round() as i32;
            groups.push((rect(PADDING, *y, inner, height), None));
            if open >= 1.0 {
                fill(*y + INSET);
            }
            *y += height + (f64::from(GAP) * open).round() as i32;
        };
        if let Some(wifi) = &self.wifi {
            let networks = wifi.networks.len() as i32;
            let rule = if networks > 0 { LIST_RULE } else { 0 };
            let full = INSET * 2 + LIST_ROW * (networks + 2) + rule;
            list(&mut y, self.expansion(List::Wifi), full, &mut |top| {
                for index in 0..wifi.networks.len() {
                    parts.push((Part::Wifi(index), row(top + LIST_ROW * index as i32)));
                }
                parts.push((Part::WifiPower, row(top + LIST_ROW * networks + rule)));
                parts.push((Part::WifiSettings, row(top + LIST_ROW * (networks + 1) + rule)));
            });
        }

        let slider = |parts: &mut Vec<_>, icon: Option<Part>, track: Part, row: i32| {
            let (icon_area, track_area) = slider_row(row);
            parts.extend(icon.map(|icon| (icon, icon_area)));
            parts.push((track, track_area));
        };
        if self.brightness.is_some() {
            groups.push((rect(PADDING, y, inner, GROUP_HEIGHT), Some("顯示器")));
            slider(&mut parts, None, Part::Brightness, y + 30);
            y += GROUP_HEIGHT + GAP;
        }
        let sliders = [
            (self.has_volume, Part::Mute, Part::Volume),
            (self.microphone.is_some(), Part::MicrophoneMute, Part::Microphone),
        ];
        let shown = sliders.iter().filter(|(shown, ..)| *shown).count() as i32;
        if shown > 0 {
            let height = GROUP_HEIGHT + SLIDER_ROW * (shown - 1);
            groups.push((rect(PADDING, y, inner, height), Some("聲音")));
            parts.push((Part::Sound, rect(PADDING, y, inner, 28)));
            let mut at = y + 30;
            for (_, icon, track) in sliders.iter().filter(|(shown, ..)| *shown) {
                slider(&mut parts, Some(*icon), *track, at);
                at += SLIDER_ROW;
            }
            y += height + GAP;
        }

        if let Some(lights) = &self.lights {
            let mut chips = Vec::new();
            let mut left = PADDING + 12;
            for (index, name) in lights.profiles.iter().enumerate() {
                let width = profile_width(name);
                if left + width > PADDING + inner - 12 {
                    break;
                }
                chips.push((Part::LightsProfile(index), left, width));
                left += width + 6;
            }
            let height = GROUP_HEIGHT + if chips.is_empty() { 0 } else { PROFILE_ROW + 4 };
            groups.push((rect(PADDING, y, inner, height), None));
            parts.push((Part::Lights, rect(PADDING, y, inner - 56, 28)));
            parts.push((Part::LightsOn, rect(PADDING + inner - 50, y + 6, 38, 20)));
            slider(&mut parts, None, Part::LightsBrightness, y + 30);
            for (part, left, width) in chips {
                parts.push((part, rect(left, y + GROUP_HEIGHT - 4, width, PROFILE_ROW - 4)));
            }
            y += height + GAP;
        }

        self.layout_devices(&mut groups, &mut parts, &mut y);
        if self.player.is_some() {
            layout_player(&mut groups, &mut parts, &mut y);
        }

        Layout {
            height: y - GAP + PADDING,
            groups,
            parts,
        }
    }

    /// The apps using the microphone or camera, then the tiles two to a line, from `y` on.
    fn layout_tiles(
        &self,
        groups: &mut Vec<(Rectangle<i32, Logical>, Option<&'static str>)>,
        parts: &mut Vec<(Part, Rectangle<i32, Logical>)>,
        y: &mut i32,
    ) {
        let inner = WIDTH - PADDING * 2;
        let recording = recording(self.in_use).len() as i32;
        if recording > 0 {
            let height = WELL_TITLE + IN_USE_ROW * recording + INSET;
            groups.push((rect(PADDING, *y, inner, height), Some("使用中")));
            parts.push((Part::InUse, rect(PADDING, *y + WELL_TITLE, inner, IN_USE_ROW * recording)));
            *y += height + GAP;
        }

        let tile = (inner - GAP) / 2;
        let tiles: Vec<Part> = [Part::Network, Part::Bluetooth, Part::KoukeDrop, Part::Quiet, Part::Dark]
            .into_iter()
            .chain(self.night_available.then_some(Part::Night))
            .chain(self.has_battery.then_some(Part::LowPower))
            .chain([Part::Screenshot])
            .collect();
        for (index, part) in tiles.iter().enumerate() {
            let (column, line) = (index as i32 % 2, index as i32 / 2);
            parts.push((
                *part,
                rect(
                    PADDING + column * (tile + GAP),
                    *y + line * (TILE_HEIGHT + GAP),
                    tile,
                    TILE_HEIGHT,
                ),
            ));
        }
        *y += (tiles.len() as i32 + 1) / 2 * (TILE_HEIGHT + GAP);
    }

    /// The output and input devices, each a row that opens to its list, from `y` on.
    fn layout_devices(
        &self,
        groups: &mut Vec<(Rectangle<i32, Logical>, Option<&'static str>)>,
        parts: &mut Vec<(Part, Rectangle<i32, Logical>)>,
        y: &mut i32,
    ) {
        let inner = WIDTH - PADDING * 2;
        let row = |y| rect(PADDING + INSET, y, inner - INSET * 2, LIST_ROW);
        let devices = [
            (
                List::Output,
                &self.sinks,
                Part::Output,
                Part::Sink as fn(usize) -> Part,
            ),
            (List::Input, &self.sources, Part::Input, Part::Source),
        ];
        for (list, devices, current, device) in devices {
            if devices.is_empty() {
                continue;
            }
            let open = self.expansion(list);
            let full = LIST_RULE + LIST_ROW * devices.len() as i32;
            let height = OUTPUT_ROW + INSET * 2 + (f64::from(full) * open).round() as i32;
            groups.push((rect(PADDING, *y, inner, height), None));
            parts.push((
                current,
                rect(PADDING + INSET, *y + INSET, inner - INSET * 2, OUTPUT_ROW),
            ));
            if open >= 1.0 {
                let top = *y + INSET + OUTPUT_ROW + LIST_RULE;
                for index in 0..devices.len() {
                    parts.push((device(index), row(top + LIST_ROW * index as i32)));
                }
            }
            *y += height + GAP;
        }
    }

    fn part_at(&self, local: Point<i32, Logical>) -> Option<Part> {
        let layout = self.layout();
        layout.parts.iter().find_map(|(part, rect)| {
            // A slider takes the pointer a little past its ends, and its whole row.
            let rect = if part.is_slider() {
                Rectangle::new(rect.loc - Point::from((8, 2)), rect.size + (16, 4).into())
            } else {
                *rect
            };
            rect.contains(local).then_some(*part)
        })
    }

    /// The cover of what plays, read again only when it is another picture.
    fn art(&mut self) -> Option<&ImageSurface> {
        let path = self.player.as_ref()?.art.clone()?;
        if self.art.as_ref().map(|(read, _)| read) != Some(&path) {
            let scale = text::picture_scale();
            let pixels = Size::from((ART * scale, ART * scale));
            let reading = match self.art_read.take() {
                Some((asked, reading)) if asked == path => reading,
                _ => crate::stacks::read_on_a_thread(path.clone().into(), pixels),
            };
            let Some(pixels) = reading.lock().ok().and_then(|mut read| read.take()) else {
                text::picture_waited();
                self.art_read = Some((path, reading));
                return None;
            };
            let surface = pixels
                .and_then(crate::stacks::pixels_surface)
                .inspect(|surface| surface.set_device_scale(f64::from(scale), f64::from(scale)));
            self.art = Some((path, surface));
        }
        self.art.as_ref()?.1.as_ref()
    }

    fn draw(&mut self, shown: &Shown) {
        let colors = colors(shown.dark);
        let layout = self.layout();
        let Some((surface, cr)) = draw_panel(WIDTH, layout.height, shown.dark, radius::PANEL) else {
            return;
        };
        let well = |cr: &Context, area: Rectangle<i32, Logical>, radius: f64| draw_well(cr, &colors, area, radius);
        let inner = f64::from(radius::INNER);
        let small = font("", 9.0);
        draw_groups(&cr, &colors, &layout.groups, &small);

        let label = font("", 10.0);
        let list_row = |cr: &Context, part: Part, area: Rectangle<i32, Logical>| {
            draw_list_row(cr, &colors, area, shown.hovered == Some(part))
        };
        for (part, area) in &layout.parts {
            let (x, y, w, h) = to_f64(*area);
            let center = y + h / 2.0;
            match *part {
                Part::InUse => {
                    for (index, (name, (r, g, b))) in recording(shown.in_use).into_iter().enumerate() {
                        let center = y + f64::from(IN_USE_ROW) * (index as f64 + 0.5);
                        cr.arc(x + 16.0, center, 3.5, 0.0, std::f64::consts::TAU);
                        cr.set_source_rgb(r, g, b);
                        let _ = cr.fill();
                        show_text(&cr, name, &label, x + 30.0, center, colors.ink);
                    }
                }
                tile if tile.is_tile() => {
                    let face = tile_face(tile, shown, self.bluetooth);
                    draw_tile(&cr, &colors, shown, (tile, *area), face, &label, &small);
                }
                Part::Wifi(index) => draw_network_row(&cr, &colors, shown, index, *area, &label),
                Part::WifiPower => {
                    if shown.wifi.as_ref().is_some_and(|wifi| !wifi.networks.is_empty()) {
                        rule(&cr, &colors, x, y - f64::from(LIST_RULE) / 2.0, w);
                    }
                    let color = list_row(&cr, *part, *area);
                    let on = shown.wifi.as_ref().is_some_and(|wifi| wifi.on);
                    let text = if on { "關閉 Wi-Fi" } else { "開啟 Wi-Fi" };
                    show_text(&cr, text, &label, x + 34.0, center, color);
                }
                Part::WifiSettings => {
                    let color = list_row(&cr, *part, *area);
                    show_text(&cr, "Wi-Fi 設定…", &label, x + 34.0, center, color);
                }
                Part::Mute => {
                    let icon = shown.volume.map_or("audio-volume-high-symbolic", sound_icon);
                    draw_icon(&cr, icon, x + 4.0, center, colors.ink);
                }
                Part::MicrophoneMute => {
                    let muted = shown
                        .microphone
                        .is_some_and(|volume| volume.muted || volume.percent == 0);
                    let icon = if muted {
                        "microphone-disabled-symbolic"
                    } else {
                        "microphone-sensitivity-high-symbolic"
                    };
                    draw_icon(&cr, icon, x + 4.0, center, colors.ink);
                }
                Part::Lights => {
                    let title = match &shown.lights {
                        Some(lights) if lights.on => format!("燈光 · {}", lights.effect),
                        _ => "燈光 · 已關閉".to_string(),
                    };
                    show_text(&cr, &title, &small, x + 12.0, y + 18.0, colors.ink_3);
                }
                Part::LightsOn => {
                    let on = shown.lights.as_ref().is_some_and(|lights| lights.on);
                    draw_switch(&cr, &colors, (x, y, w, h), on);
                }
                Part::LightsProfile(index) => draw_profile_chip(&cr, &colors, shown, index, *area, &small),
                slider if slider.is_slider() => draw_slider_part(&cr, &colors, shown, slider, *area),
                Part::Sound => draw_chevron(&cr, x + w - 16.0, y + 18.0, 0.0, colors.ink_3),
                Part::Output | Part::Input => draw_current_device(&cr, &colors, shown, *part, *area, &label),
                Part::Sink(index) | Part::Source(index) => {
                    draw_device_row(&cr, &colors, shown, (*part, *area), index, &label);
                }
                Part::Player => self.draw_player(&cr, &colors, shown, *area, &label, &small),
                button @ (Part::Previous | Part::PlayPause | Part::Next) => {
                    if shown.hovered == Some(button) {
                        well(&cr, *area, inner);
                    }
                    let playing = shown.player.as_ref().is_some_and(|player| player.playing);
                    let icon = match button {
                        Part::Previous => "media-skip-backward-symbolic",
                        Part::Next => "media-skip-forward-symbolic",
                        _ if playing => "media-playback-pause-symbolic",
                        _ => "media-playback-start-symbolic",
                    };
                    draw_icon(&cr, icon, x + (w - f64::from(ICON)) / 2.0, center, colors.ink);
                }
                _ => {}
            }
        }
        drop(cr);
        self.picture = text::picture(surface);
    }

    /// What plays: its cover, or a note in a well while there is none, its title and who by.
    fn draw_player(
        &mut self,
        cr: &Context,
        colors: &Colors,
        shown: &Shown,
        area: Rectangle<i32, Logical>,
        label: &pango::FontDescription,
        small: &pango::FontDescription,
    ) {
        let Some(player) = shown.player.as_ref() else {
            return;
        };
        let (x, y, w, h) = to_f64(area);
        let center = y + h / 2.0;
        let inner = f64::from(radius::INNER);
        let art = f64::from(ART);
        match self.art() {
            Some(cover) => {
                let (cover_w, cover_h) = text::points(cover);
                cr.save().ok();
                text::rounded_rectangle(cr, x, y, art, art, inner);
                cr.clip();
                let _ = cr.set_source_surface(
                    cover,
                    x + (art - cover_w) / 2.0,
                    y + (art - cover_h) / 2.0,
                );
                let _ = cr.paint();
                cr.restore().ok();
            }
            None => {
                draw_well(cr, colors, rect(x as i32, y as i32, ART, ART), inner);
                let middle = x + (art - f64::from(ICON)) / 2.0;
                draw_icon(cr, "audio-x-generic-symbolic", middle, center, colors.ink_3);
            }
        }
        let left = x + art + 10.0;
        let width = w - art - 10.0;
        show_line(
            cr,
            &player.title,
            label,
            (left, center - 8.0, width),
            colors.ink,
        );
        let by = if player.artist.is_empty() {
            &player.app
        } else {
            &player.artist
        };
        show_line(cr, by, small, (left, center + 9.0, width), colors.ink_3);
    }
}

/// Takes a picture of the whole screen with 截圖, once the panel is gone from it.
const SCREENSHOT: &str = "sleep 0.2; nekoland-shot full";

impl Nekoland {
    /// Opens the control center under its icon in the bar, or closes it.
    pub(crate) fn toggle_control_center(&mut self, anchor: Rectangle<i32, Logical>) {
        if self.menu_bar.control().is_some() {
            self.close_menu();
        } else {
            let width = self.bar_area().map_or(0, |area| area.size.w);
            self.menu_bar.show(Popup::Control(ControlCenter::new(anchor, width)));
        }
    }

    /// Takes in what was read for it, and draws it again when anything it shows changed.
    pub(crate) fn refresh_control_center(&mut self) {
        let volume = self.menu_bar.sound;
        let dark = self.menu_bar.dark;
        let network = self.menu_bar.network.clone();
        let in_use = self.menu_bar.island_uses();
        let quiet = self.notices.quiet;
        let (night, night_available) = (self.night_shift, self.night_shift_available);
        let (low_power, battery) = (self.menu_bar.low_power, self.menu_bar.battery);
        // The sound is the bar's, which hears of it as it changes.
        let mixer = self.menu_bar.mixer.clone().unwrap_or_default();
        let lights = self.lighting.shown().map(|(on, brightness, effect, profiles, current)| Lights {
            on,
            brightness: (brightness * 1000.0).round() as u32,
            effect,
            profiles,
            current,
        });
        let Some(control) = self.menu_bar.control_mut() else {
            return;
        };
        if control.dragging.map(|(part, _)| part) != Some(Part::LightsBrightness) {
            control.lights = lights;
        }
        control.microphone = mixer.input().map(|device| device.volume);
        (control.sinks, control.sources) = (mixer.sinks, mixer.sources);
        if let Some(found) = control.found.as_ref().and_then(|found| found.try_iter().last()) {
            if control.dragging.map(|(part, _)| part) != Some(Part::Brightness) {
                control.brightness = found.brightness;
            }
            control.wifi = found.wifi;
            control.player = found.player;
            control.koukedrop = found.koukedrop;
            if control.wifi.is_none() && control.open == Some(List::Wifi) {
                control.open = None;
            }
        }
        control.in_use = in_use;
        control.night_available = night_available;
        control.has_battery = battery.is_some();
        control.has_volume = volume.is_some();
        let shown = Shown {
            dark,
            quiet,
            night,
            low_power,
            battery,
            in_use,
            network,
            wifi: control.wifi.clone(),
            volume,
            microphone: control.microphone,
            brightness: control.brightness,
            sinks: control.sinks.clone(),
            sources: control.sources.clone(),
            player: control.player.clone(),
            lights: control.lights.clone(),
            koukedrop: koukedrop_face(control.koukedrop, unix_now()),
            wifi_open: (control.expansion(List::Wifi) * 1000.0).round() as u32,
            output_open: (control.expansion(List::Output) * 1000.0).round() as u32,
            input_open: (control.expansion(List::Input) * 1000.0).round() as u32,
            pressed: control.pressed,
            hovered: control.hovered,
        };
        if control.shown.as_ref() != Some(&shown) || control.picture.is_none() {
            let waits = text::icon_waits();
            control.draw(&shown);
            control.shown = (text::icon_waits() == waits).then_some(shown);
        }
    }

    pub(crate) fn control_center_overlay(&self) -> Option<Overlay<'_>> {
        let output = self.bar_area()?;
        let control = self.menu_bar.control()?;
        let picture = control.picture.as_ref()?;
        let size = picture.size;
        Some(Overlay {
            id: &control.id,
            rect: Rectangle::new(output.loc + Point::from((control.x, MENU_BAR_HEIGHT + 4)), size),
            glass: Some((Tier::Menu, radius::PANEL)),
            alpha: 1.0,
            fade: self.menu_bar.popup_fade(self.config.animations),
            picture,
        })
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn koukedrops_state_file_reads_as_the_tile_says_it() {
        let state = parse_koukedrop("mode=everyone\nuntil=1000\nradio=awdl\n");
        assert_eq!(koukedrop_face(state, 400), (true, "所有人・10 分鐘".to_string()));
        assert_eq!(koukedrop_face(state, 999), (true, "所有人・1 分鐘".to_string()));
        // Its ten minutes up before the program says so: closed.
        assert_eq!(koukedrop_face(state, 1000), (false, "關閉".to_string()));
        assert_eq!(koukedrop_face(parse_koukedrop("mode=everyone\nuntil=0"), 5).1, "所有人");
        assert_eq!(koukedrop_face(parse_koukedrop("mode=off\nuntil=0\nradio=none"), 5).1, "沒有網卡");
        // Quick Share over the network alone is still somewhere to be found.
        assert_eq!(koukedrop_face(parse_koukedrop("mode=everyone\nuntil=0\nradio=lan"), 5).1, "所有人");
        // No file, the program not running: closed, and clicking starts it.
        assert_eq!(parse_koukedrop(""), KoukeDrop::default());
        assert_eq!(koukedrop_face(KoukeDrop::default(), 5), (false, "關閉".to_string()));
    }
}
