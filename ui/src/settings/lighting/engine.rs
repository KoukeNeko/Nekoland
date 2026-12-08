//! What the lights are set to, kept in `lighting.toml`, and how it is put on the devices. Settings'
//! 燈光 page changes it; the compositor reads it too, to draw the effects Nekoland runs itself
//! light by light, to show cues over the rest, to switch profiles by rule and to put the lights
//! out as the screen locks.

use super::sdk::{self, Controller, Rgb, Sdk};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;

/// The profile the server is told to load as it starts, which every change is kept in.
pub const KEPT: &str = "Nekoland";

pub struct Effect {
    pub label: &'static str,
    /// What controllers call it, the likeliest first; none for one Nekoland draws.
    pub names: &'static [&'static str],
    /// Whether it is in a color of one's choosing.
    pub colored: bool,
    /// Drawn by Nekoland light by light, so it follows the desktop, and stops without it.
    pub drawn: bool,
}

const fn run(label: &'static str, names: &'static [&'static str], colored: bool) -> Effect {
    Effect { label, names, colored, drawn: false }
}

const fn drawn(label: &'static str, colored: bool) -> Effect {
    Effect { label, names: &[], colored, drawn: true }
}

pub const EFFECTS: [Effect; 12] = [
    run("靜態", &["static"], true),
    run("呼吸", &["breathing"], true),
    run("彩虹波浪", &["rainbow wave", "rainbow", "spectrum wave", "wave"], false),
    run("色彩循環", &["spectrum cycle", "color cycle", "colour cycle", "spectrum", "color shift", "cycle"], false),
    drawn("跟隨強調色", false),
    drawn("跟隨桌布", false),
    drawn("螢幕邊緣", false),
    drawn("隨音樂", true),
    drawn("依溫度", false),
    drawn("依負載", false),
    drawn("按鍵漣漪", true),
    drawn("逐顆自訂", false),
];
pub const STATIC: usize = 0;
pub const ACCENT: usize = 4;
pub const WALLPAPER: usize = 5;
pub const SCREEN: usize = 6;
pub const MUSIC: usize = 7;
pub const HEAT: usize = 8;
pub const LOAD: usize = 9;
pub const RIPPLE: usize = 10;
pub const CUSTOM: usize = 11;
/// The modes a controller is set light by light in.
pub const DIRECT: [&str; 2] = ["direct", "custom"];
/// The ways a moving effect runs; up and down only on controllers that have them.
pub const DIRECTIONS: [&str; 4] = ["由左到右", "由右到左", "由下到上", "由上到下"];
/// The orders a strip may take its colors in, which some makers wire other than red first.
pub const ORDERS: [&str; 6] = ["RGB", "RBG", "GRB", "GBR", "BRG", "BGR"];
/// How many colors chosen lately are offered again.
const RECENT: usize = 7;

/// What the lights show: what a profile holds, and a rule switches to.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub on: bool,
    pub effect: usize,
    pub color: Rgb,
    pub brightness: f64,
    pub speed: f64,
    pub direction: usize,
}

impl Default for Look {
    fn default() -> Self {
        Look { on: true, effect: 2, color: [255, 46, 91], brightness: 1.0, speed: 0.5, direction: 0 }
    }
}

impl Look {
    /// Keeps the effect and the direction to ones there are, as they are looked up by.
    fn bound(&mut self) {
        self.effect = self.effect.min(EFFECTS.len() - 1);
        self.direction = self.direction.min(DIRECTIONS.len() - 1);
    }
}

/// Where a device is in the case: its middle, from 0 to 1 across and down, and how it lies, as
/// `TURNS` names them.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    pub x: f64,
    pub y: f64,
    pub turn: u16,
}

impl Default for Place {
    fn default() -> Self {
        Place { x: 0.5, y: 0.5, turn: 0 }
    }
}

/// How a device may lie, by its turn: which way it runs and which end its first light is at.
pub const TURNS: [(u16, &str); 4] = [(0, "橫放，第一顆在左"), (180, "橫放，第一顆在右"), (90, "直放，第一顆在下"), (270, "直放，第一顆在上")];

/// The accent color GNOME keeps by `name`, which GTK's applications take.
pub fn accent_named(name: &str) -> Rgb {
    match name.trim().trim_matches('\'') {
        "teal" => [33, 144, 164],
        "green" => [58, 148, 74],
        "yellow" => [200, 136, 0],
        "orange" => [237, 91, 0],
        "red" => [230, 45, 66],
        "pink" => [213, 97, 153],
        "purple" => [145, 65, 172],
        "slate" => [111, 131, 150],
        _ => [53, 132, 228],
    }
}

/// The color a picture is mostly, its strong colors counted more than its greys: from its
/// pixels, `channels` bytes each, rows `stride` apart.
pub fn main_color(pixels: &[u8], (width, height): (usize, usize), stride: usize, channels: usize) -> Option<Rgb> {
    let mut sum = [0.0; 3];
    let mut weight = 0.0;
    for y in 0..height {
        for x in 0..width {
            let at = y * stride + x * channels;
            let Some(pixel) = pixels.get(at..at + 3) else {
                continue;
            };
            let most = pixel.iter().max().copied().unwrap_or(0);
            let least = pixel.iter().min().copied().unwrap_or(0);
            let strength = 0.1 + f64::from(most - least) / 255.0;
            for part in 0..3 {
                sum[part] += f64::from(pixel[part]) * strength;
            }
            weight += strength;
        }
    }
    (weight > 0.0).then(|| sum.map(|part| (part / weight).round() as u8))
}

/// How a device's colors are corrected: each part's strength for a true white, the order its
/// lights take the parts in, and how much of full white a long strip is let draw.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tuning {
    pub gain: [f64; 3],
    pub order: String,
    pub white: f64,
}

impl Default for Tuning {
    fn default() -> Self {
        Tuning { gain: [1.0; 3], order: ORDERS[0].into(), white: 1.0 }
    }
}

impl Tuning {
    pub fn tune(&self, color: Rgb) -> Rgb {
        let mut parts = [0.0; 3];
        for (part, (value, gain)) in parts.iter_mut().zip(color.iter().zip(self.gain)) {
            *part = f64::from(*value) * gain.clamp(0.0, 1.0);
        }
        let total: f64 = parts.iter().sum();
        let most = 765.0 * self.white.clamp(0.2, 1.0);
        if total > most {
            parts.iter_mut().for_each(|part| *part *= most / total);
        }
        let of = |letter: u8| parts[match letter {
            b'R' => 0,
            b'G' => 1,
            _ => 2,
        }]
        .round() as u8;
        match self.order.as_bytes() {
            &[first, second, third] => [of(first), of(second), of(third)],
            _ => [of(b'R'), of(b'G'), of(b'B')],
        }
    }
}

/// Where the screen-edge effect takes its colors from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Screen {
    /// The display, by its connector; the first one when none is named.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// The whole picture's average on every light, rather than the edge nearest each.
    pub whole: bool,
    /// How much of the color before is kept each time, against flicker.
    pub smooth: f64,
    /// Looks a second.
    pub rate: u32,
}

impl Default for Screen {
    fn default() -> Self {
        Screen { output: None, whole: false, smooth: 0.4, rate: 15 }
    }
}

/// What shows over the effect for a while.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cues {
    pub mute: bool,
    pub notify: bool,
    pub progress: bool,
    pub alert: bool,
}

impl Default for Cues {
    fn default() -> Self {
        Cues { mute: true, notify: true, progress: false, alert: false }
    }
}

/// The lights as the computer locks, sleeps and is shut down, and at night.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Power {
    /// Out while the screen is locked.
    pub lock: bool,
    pub sleep: bool,
    /// Out as the session ends, rather than left to what the controllers keep.
    pub shutdown: bool,
    /// Dimmed from sunset to sunrise.
    pub night: bool,
}

impl Default for Power {
    fn default() -> Self {
        Power { lock: true, sleep: true, shutdown: false, night: false }
    }
}

/// How bright the lights are at night, of what is set.
pub const NIGHT_BRIGHTNESS: f64 = 0.3;

pub const FULLSCREEN: &str = "fullscreen";
pub const APPS: &str = "apps";
pub const GAMES: &str = "games";
pub const HOURS: &str = "hours";

/// When a profile is switched to by itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    /// One of `FULLSCREEN`, `APPS`, `GAMES` and `HOURS`.
    pub when: String,
    /// The applications, by their ids, for `APPS`.
    pub apps: Vec<String>,
    /// The hours, in minutes from midnight, for `HOURS`; through midnight when `to` is earlier.
    pub from: u16,
    pub to: u16,
    pub profile: String,
}

impl Default for Rule {
    fn default() -> Self {
        Rule { when: FULLSCREEN.into(), apps: Vec::new(), from: 23 * 60, to: 7 * 60, profile: String::new() }
    }
}

/// What a rule is matched against.
pub struct Moment<'a> {
    pub app_id: Option<&'a str>,
    pub fullscreen: bool,
    pub minute: u16,
}

/// Whether `app_id` is a game Steam started, which it names after the game's number.
pub fn is_game(app_id: &str) -> bool {
    app_id.starts_with("steam_app_") || app_id == "steam_proton" || app_id.starts_with("gamescope")
}

impl Rule {
    pub fn holds(&self, now: &Moment) -> bool {
        match self.when.as_str() {
            FULLSCREEN => now.fullscreen,
            APPS => now.app_id.is_some_and(|id| self.apps.iter().any(|app| app.eq_ignore_ascii_case(id))),
            GAMES => now.app_id.is_some_and(is_game),
            HOURS if self.from <= self.to => (self.from..self.to).contains(&now.minute),
            HOURS => now.minute >= self.from || now.minute < self.to,
            _ => false,
        }
    }

    /// What it says, as a line in a list.
    pub fn describe(&self) -> String {
        let clock = |minute: u16| format!("{:02}:{:02}", minute / 60, minute % 60);
        match self.when.as_str() {
            FULLSCREEN => "全螢幕播放時".into(),
            APPS => format!("{} 在前景時", if self.apps.is_empty() { "應用程式".into() } else { self.apps.join("、") }),
            GAMES => "Steam 遊戲在前景時".into(),
            _ => format!("每天 {} – {}", clock(self.from), clock(self.to)),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    pub on: bool,
    /// Matched from the first; the first that holds is switched to.
    pub list: Vec<Rule>,
    /// What is switched back to when none holds; what was set before, when none is named.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub otherwise: Option<String>,
    /// Nekoland leaves the lights alone while a game is in front, for games that set them.
    pub games_own: bool,
}

impl Rules {
    /// The profile the rules ask for now, if any holds.
    pub fn wanted(&self, now: &Moment) -> Option<&str> {
        if !self.on {
            return None;
        }
        self.list
            .iter()
            .find(|rule| !rule.profile.is_empty() && rule.holds(now))
            .map(|rule| rule.profile.as_str())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lights {
    pub look: Look,
    /// The profile last loaded or saved, until something is changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Devices left out, by `Controller::key`.
    pub apart: Vec<String>,
    /// Memory let in.
    pub joined: Vec<String>,
    /// Colors chosen lately, the latest first.
    pub recent: Vec<Rgb>,
    pub layout: BTreeMap<String, Place>,
    pub tuning: BTreeMap<String, Tuning>,
    /// Zones kept dark, as `key#zone`.
    pub zones_off: Vec<String>,
    /// Each light's color for `CUSTOM`, by device.
    pub custom: BTreeMap<String, Vec<Rgb>>,
    pub screen: Screen,
    pub cues: Cues,
    pub power: Power,
    pub rules: Rules,
    /// What each profile shows, as profiles keep only what the controllers run.
    pub saved: BTreeMap<String, Look>,
}

pub fn path() -> PathBuf {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"));
    config.join("nekoland/lighting.toml")
}

impl Lights {
    /// What was set, and whether anything was.
    pub fn load() -> (Self, bool) {
        match std::fs::read_to_string(path()) {
            Ok(text) => (Lights::read(&text), true),
            Err(_) => (Lights::default(), false),
        }
    }

    fn read(text: &str) -> Self {
        let mut lights: Lights = toml::from_str(text).unwrap_or_default();
        // A file written by hand, or by a later Nekoland, may name more than there are.
        for look in std::iter::once(&mut lights.look).chain(lights.saved.values_mut()) {
            look.bound();
        }
        lights
    }

    /// Written whole and then moved into place, so the compositor never reads half of it.
    pub fn save(&self) -> io::Result<()> {
        let path = path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = toml::to_string(self).map_err(io::Error::other)?;
        let fresh = path.with_extension("toml.new");
        std::fs::write(&fresh, text)?;
        std::fs::rename(fresh, path)
    }

    pub fn follows(&self, controller: &Controller) -> bool {
        let key = controller.key();
        if controller.kind == sdk::DRAM {
            self.joined.contains(&key)
        } else {
            !self.apart.contains(&key)
        }
    }

    /// Takes on how the devices are lit, as after a profile is loaded.
    pub fn take_from(&mut self, controllers: &[Controller]) {
        let Some((controller, mode)) = controllers
            .iter()
            .filter(|controller| self.follows(controller))
            .find_map(|controller| controller.modes.get(controller.active).map(|mode| (controller, mode)))
        else {
            return;
        };
        let name = mode.name.to_lowercase();
        self.look.on = name != "off";
        if let Some(at) = EFFECTS.iter().position(|effect| effect.names.contains(&name.as_str())) {
            self.look.effect = at;
        } else if DIRECT.contains(&name.as_str()) && !EFFECTS[self.look.effect].drawn {
            self.look.effect = STATIC;
        }
        // A mode set light by light has its color in the lights, and is off when they are dark.
        let lit = mode.colors.first().or_else(|| controller.colors.iter().find(|color| **color != [0; 3]));
        match lit {
            Some(color) if !EFFECTS[self.look.effect].drawn => self.look.color = *color,
            None if DIRECT.contains(&name.as_str()) && !EFFECTS[self.look.effect].drawn => self.look.on = false,
            _ => {}
        }
    }

    pub fn tuning(&self, controller: &Controller) -> Tuning {
        self.tuning.get(&controller.key()).cloned().unwrap_or_default()
    }

    /// Where `controllers[index]` is in the case: where it was put, or one under another.
    pub fn place(&self, controllers: &[Controller], index: usize) -> Place {
        self.layout
            .get(&controllers[index].key())
            .copied()
            .unwrap_or_else(|| arranged(index, controllers.len()))
    }

    /// Keeps `color` first among the recent ones.
    pub fn remember(&mut self, color: Rgb) {
        self.recent.retain(|recent| *recent != color);
        self.recent.insert(0, color);
        self.recent.truncate(RECENT);
    }

    /// Which of `controller`'s lights are in a zone kept dark.
    pub fn dark_lights(&self, controller: &Controller) -> Vec<bool> {
        let key = controller.key();
        let mut dark = Vec::with_capacity(controller.colors.len());
        for zone in &controller.zones {
            let off = self.zones_off.contains(&format!("{key}#{}", zone.name));
            // The server's count, kept to the lights there are left.
            let leds = (zone.leds as usize).min(controller.colors.len() - dark.len());
            dark.extend(std::iter::repeat_n(off, leds));
        }
        dark.resize(controller.colors.len(), false);
        dark
    }
}

/// Where the `index`th of `count` devices goes by itself: one under another, across the middle.
pub fn arranged(index: usize, count: usize) -> Place {
    Place { y: (index as f64 + 0.5) / count.max(1) as f64, ..Place::default() }
}

/// How long a device of `lights` lights is drawn, across the case.
pub fn length(lights: usize) -> f64 {
    (lights as f64 * 0.012).clamp(0.12, 0.7)
}

/// Where each of `lights` lights of a device at `place` is, from its first.
pub fn spots(place: &Place, lights: usize) -> Vec<(f64, f64)> {
    let (dx, dy) = match place.turn % 360 {
        90 => (0.0, -1.0),
        180 => (-1.0, 0.0),
        270 => (0.0, 1.0),
        _ => (1.0, 0.0),
    };
    let long = length(lights);
    (0..lights)
        .map(|at| {
            // The first light is at the end the turn points away from.
            let t = if lights > 1 { at as f64 / (lights - 1) as f64 - 0.5 } else { 0.0 };
            (place.x + dx * t * long, place.y + dy * t * long)
        })
        .collect()
}

pub fn find_mode(controller: &Controller, names: &[&str]) -> Option<usize> {
    let lower: Vec<String> = controller.modes.iter().map(|mode| mode.name.to_lowercase()).collect();
    names
        .iter()
        .find_map(|name| lower.iter().position(|mode| mode == name))
}

/// Where `effect` is set on `controller`: its own mode, or for a still color and what Nekoland
/// draws, the mode it is set light by light in.
pub fn effect_mode(controller: &Controller, effect: usize) -> Option<usize> {
    let by_light = effect == STATIC || EFFECTS[effect].drawn;
    find_mode(controller, EFFECTS[effect].names)
        .or_else(|| by_light.then(|| find_mode(controller, &DIRECT)).flatten())
}

fn between(low: u32, high: u32, at: f64) -> u32 {
    (f64::from(low) + (f64::from(high) - f64::from(low)) * at.clamp(0.0, 1.0)).round() as u32
}

pub fn dimmed(color: Rgb, by: f64) -> Rgb {
    color.map(|part| (f64::from(part) * by.clamp(0.0, 1.0)).round() as u8)
}

/// Sets `look` on every device of `lights` that follows, and with `keep`, keeps it for the server
/// to load as it starts. The devices that cannot show it are named.
pub fn apply(sdk: &mut Sdk, controllers: &[Controller], lights: &Lights, look: &Look, keep: bool) -> io::Result<Vec<String>> {
    let mut unable = Vec::new();
    for controller in controllers.iter().filter(|controller| lights.follows(controller)) {
        let set = if look.on { light(sdk, controller, lights, look)? } else { darken(sdk, controller)? };
        if !set {
            unable.push(controller.name.clone());
        }
    }
    if keep {
        sdk.save_profile(KEPT)?;
    }
    Ok(unable)
}

/// Puts `colors` on `controller`'s lights as they are tuned, but for the zones kept dark.
pub fn paint(sdk: &mut Sdk, controller: &Controller, lights: &Lights, colors: &[Rgb]) -> io::Result<()> {
    let tuning = lights.tuning(controller);
    let dark = lights.dark_lights(controller);
    let painted: Vec<Rgb> = colors
        .iter()
        .zip(&dark)
        .map(|(color, dark)| if *dark { [0; 3] } else { tuning.tune(*color) })
        .collect();
    sdk.update_leds(controller.index, &painted)
}

pub fn light(sdk: &mut Sdk, controller: &Controller, lights: &Lights, look: &Look) -> io::Result<bool> {
    let Some(at) = effect_mode(controller, look.effect) else {
        return Ok(false);
    };
    let effect = &EFFECTS[look.effect];
    let mut mode = controller.modes[at].clone();
    let flags = mode.flags;
    if flags & sdk::HAS_BRIGHTNESS != 0 {
        // What Nekoland sets light by light is dimmed in its colors, so is not dimmed twice.
        mode.brightness = if effect.drawn { mode.brightness_max } else { between(mode.brightness_min, mode.brightness_max, look.brightness) };
    }
    if flags & sdk::HAS_SPEED != 0 {
        mode.speed = between(mode.speed_min, mode.speed_max, look.speed);
    }
    match look.direction {
        0 | 1 if flags & sdk::HAS_DIRECTION_LR != 0 => {
            mode.direction = if look.direction == 0 { sdk::DIRECTION_LEFT } else { sdk::DIRECTION_RIGHT }
        }
        2 | 3 if flags & sdk::HAS_DIRECTION_UD != 0 => {
            mode.direction = if look.direction == 2 { sdk::DIRECTION_UP } else { sdk::DIRECTION_DOWN }
        }
        _ => {}
    }
    // A mode without a brightness of its own is dimmed in its color.
    let color = if flags & sdk::HAS_BRIGHTNESS != 0 { look.color } else { dimmed(look.color, look.brightness) };
    let tuned = lights.tuning(controller).tune(color);
    if !effect.drawn && effect.colored && flags & sdk::HAS_MODE_SPECIFIC_COLOR != 0 && mode.colors_max > 0 {
        mode.color_mode = sdk::COLOR_MODE_SPECIFIC;
        mode.colors = vec![tuned; (mode.colors_min.max(1) as usize).min(sdk::MOST)];
    }
    sdk.update_mode(controller.index, at, &mode)?;
    if mode.color_mode == sdk::COLOR_PER_LED {
        if look.effect == CUSTOM {
            let mut colors = lights.custom.get(&controller.key()).cloned().unwrap_or_default();
            colors.resize(controller.colors.len(), [255; 3]);
            let colors: Vec<Rgb> = colors.into_iter().map(|color| dimmed(color, look.brightness)).collect();
            paint(sdk, controller, lights, &colors)?;
        } else if !effect.drawn && effect.colored {
            paint(sdk, controller, lights, &vec![color; controller.colors.len()])?;
        }
    }
    Ok(true)
}

pub fn darken(sdk: &mut Sdk, controller: &Controller) -> io::Result<bool> {
    if let Some(at) = find_mode(controller, &["off"]) {
        sdk.update_mode(controller.index, at, &controller.modes[at])?;
    } else if let Some(at) = find_mode(controller, &DIRECT) {
        sdk.update_mode(controller.index, at, &controller.modes[at])?;
        sdk.update_leds(controller.index, &vec![[0; 3]; controller.colors.len()])?;
    } else {
        return Ok(false);
    }
    Ok(true)
}

/// Switches to the profile `name`: what it shows where Nekoland keeps that, or else what the
/// controllers kept in it. With `keep` it is what the server loads as it starts, and the
/// profile `lights` names.
pub fn switch_profile(sdk: &mut Sdk, lights: &mut Lights, name: &str, keep: bool) -> io::Result<()> {
    if let Some(look) = lights.saved.get(name).cloned() {
        let controllers = sdk.controllers()?;
        apply(sdk, &controllers, lights, &look, keep)?;
        lights.look = look;
    } else {
        sdk.load_profile(name)?;
        lights.take_from(&sdk.controllers()?);
        if keep {
            sdk.save_profile(KEPT)?;
        }
    }
    if keep {
        lights.profile = Some(name.to_string());
    }
    Ok(())
}

/// What the drawn effects are drawn from, as the desktop is now; the preview makes them up.
#[derive(Clone, Debug, Default)]
pub struct Inputs {
    /// Seconds, from whenever, for what moves by itself.
    pub t: f64,
    pub accent: Rgb,
    pub wallpaper: Rgb,
    pub edges: Edges,
    /// How loud what plays is, from 0 to 1.
    pub level: f64,
    /// How hot and how busy the processor is, from 0 to 1.
    pub heat: f64,
    pub load: f64,
    /// The keys pressed lately: how long ago, in seconds, and where they spread from.
    pub ripples: Vec<(f64, (f64, f64))>,
}

/// The colors along each edge of a display, left to right and top to bottom.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edges {
    pub top: Vec<Rgb>,
    pub bottom: Vec<Rgb>,
    pub left: Vec<Rgb>,
    pub right: Vec<Rgb>,
}

impl Edges {
    fn at(colors: &[Rgb], along: f64) -> Rgb {
        if colors.is_empty() {
            return [0; 3];
        }
        colors[((along.clamp(0.0, 1.0) * colors.len() as f64) as usize).min(colors.len() - 1)]
    }

    /// The color of the edge nearest `(x, y)`, from where along it the point is.
    pub fn nearest(&self, (x, y): (f64, f64)) -> Rgb {
        let near = [y, 1.0 - y, x, 1.0 - x];
        let edge = (0..4).min_by(|a, b| near[*a].total_cmp(&near[*b])).unwrap_or(0);
        match edge {
            0 => Self::at(&self.top, x),
            1 => Self::at(&self.bottom, x),
            2 => Self::at(&self.left, y),
            _ => Self::at(&self.right, y),
        }
    }

    pub fn average(&self) -> Rgb {
        let all: Vec<&Rgb> = self.top.iter().chain(&self.bottom).chain(&self.left).chain(&self.right).collect();
        if all.is_empty() {
            return [0; 3];
        }
        let mut sum = [0u32; 3];
        for color in &all {
            for (total, part) in sum.iter_mut().zip(color.iter()) {
                *total += u32::from(*part);
            }
        }
        sum.map(|total| (total / all.len() as u32) as u8)
    }
}

/// A hue, from 0 to 1 round the wheel, at full strength.
pub fn hue(at: f64) -> Rgb {
    let h = at.rem_euclid(1.0) * 6.0;
    let x = 1.0 - (h % 2.0 - 1.0).abs();
    let (r, g, b) = match h as u32 {
        0 => (1.0, x, 0.0),
        1 => (x, 1.0, 0.0),
        2 => (0.0, 1.0, x),
        3 => (0.0, x, 1.0),
        4 => (x, 0.0, 1.0),
        _ => (1.0, 0.0, x),
    };
    [r, g, b].map(|part: f64| (part * 255.0).round() as u8)
}

fn mix(from: Rgb, to: Rgb, at: f64) -> Rgb {
    let at = at.clamp(0.0, 1.0);
    let mut out = [0; 3];
    for part in 0..3 {
        out[part] = (f64::from(from[part]) + (f64::from(to[part]) - f64::from(from[part])) * at).round() as u8;
    }
    out
}

/// Blue when cool, through cyan and yellow, to red when hot.
pub fn heat_color(at: f64) -> Rgb {
    const STOPS: [Rgb; 4] = [[61, 123, 255], [41, 211, 194], [255, 210, 63], [255, 59, 59]];
    let at = at.clamp(0.0, 1.0) * 3.0;
    let from = (at as usize).min(2);
    mix(STOPS[from], STOPS[from + 1], at - from as f64)
}

/// The processor as a temperature, from 0 at `COOL` to 1 at `HOT`.
pub const COOL: f64 = 35.0;
pub const HOT: f64 = 90.0;

/// How a light at `spot` of the `at`th of `count` lights of `controller` is lit by `look` with
/// `inputs`; the effects the controllers run are as near as a preview needs.
pub fn shade(look: &Look, lights: &Lights, controller: &Controller, (at, count): (usize, usize), spot: (f64, f64), inputs: &Inputs) -> Rgb {
    if !look.on {
        return [0; 3];
    }
    let pace = 0.3 + 1.4 * look.speed;
    let t = inputs.t;
    let bright = look.brightness;
    let along = |(x, y): (f64, f64)| match look.direction {
        1 => 1.0 - x,
        2 => 1.0 - y,
        3 => y,
        _ => x,
    };
    let share = if count > 1 { at as f64 / (count - 1) as f64 } else { 0.0 };
    let color = match look.effect {
        0 => look.color,
        1 => dimmed(look.color, 0.15 + 0.85 * (0.5 + 0.5 * (t * pace * 2.0).sin())),
        2 => hue(along(spot) * 0.8 - t * pace * 0.25),
        3 => hue(t * pace * 0.08),
        ACCENT => inputs.accent,
        WALLPAPER => inputs.wallpaper,
        SCREEN if lights.screen.whole => inputs.edges.average(),
        SCREEN => inputs.edges.nearest(spot),
        MUSIC => {
            if share <= inputs.level {
                look.color
            } else {
                [0; 3]
            }
        }
        HEAT => heat_color(inputs.heat),
        LOAD => {
            if share <= inputs.load {
                mix([87, 199, 133], [255, 59, 59], inputs.load)
            } else {
                [0; 3]
            }
        }
        RIPPLE => {
            let width = 0.08;
            let reach = 0.35 + 0.6 * look.speed;
            let strength = inputs
                .ripples
                .iter()
                .map(|(age, (x, y))| {
                    let distance = ((spot.0 - x).powi(2) + (spot.1 - y).powi(2)).sqrt();
                    let ring = age * reach;
                    let fade = (1.0 - age / 1.5).max(0.0);
                    (1.0 - (distance - ring).abs() / width).max(0.0) * fade
                })
                .fold(0.0, f64::max);
            dimmed(look.color, strength)
        }
        _ => lights.custom.get(&controller.key()).and_then(|colors| colors.get(at)).copied().unwrap_or([255; 3]),
    };
    dimmed(color, bright)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_give_the_nearest_color() {
        let edges = Edges {
            top: vec![[1, 0, 0], [2, 0, 0]],
            bottom: vec![[3, 0, 0]],
            left: vec![[4, 0, 0]],
            right: vec![[5, 0, 0], [6, 0, 0]],
        };
        assert_eq!(edges.nearest((0.9, 0.05)), [2, 0, 0]);
        assert_eq!(edges.nearest((0.5, 0.95)), [3, 0, 0]);
        assert_eq!(edges.nearest((0.02, 0.5)), [4, 0, 0]);
        assert_eq!(edges.nearest((0.98, 0.8)), [6, 0, 0]);
        assert_eq!(hue(0.0), [255, 0, 0]);
        assert_eq!(heat_color(1.0), [255, 59, 59]);
    }

    #[test]
    fn tuning_corrects_and_reorders() {
        let mut tuning = Tuning::default();
        assert_eq!(tuning.tune([255, 10, 0]), [255, 10, 0]);
        tuning.order = "GRB".into();
        assert_eq!(tuning.tune([255, 10, 0]), [10, 255, 0], "red goes where a GRB strip takes it");
        tuning.gain = [1.0, 0.5, 1.0];
        tuning.white = 0.5;
        let white = Tuning { white: 0.5, ..Tuning::default() }.tune([255; 3]);
        // Half of 765, each part rounded.
        assert_eq!(white, [128; 3]);
    }

    #[test]
    fn lights_are_laid_from_the_first() {
        let place = Place { x: 0.5, y: 0.5, turn: 0 };
        let spots = spots(&place, 3);
        assert!(spots[0].0 < spots[2].0 && spots[1] == (0.5, 0.5));
        let turned = super::spots(&Place { turn: 90, ..place }, 3);
        assert!(turned[0].1 > turned[2].1, "turned up, the first is at the bottom");
        let back = super::spots(&Place { turn: 180, ..place }, 3);
        assert_eq!(back[0], spots[2]);
    }

    #[test]
    fn rules_switch_by_the_first_that_holds() {
        let rule = |when: &str, profile: &str| Rule { when: when.into(), profile: profile.into(), ..Rule::default() };
        let rules = Rules {
            on: true,
            list: vec![rule(FULLSCREEN, "影院"), rule(GAMES, "遊戲"), Rule { apps: vec!["org.blender.Blender".into()], ..rule(APPS, "工作") }, rule(HOURS, "夜間")],
            ..Rules::default()
        };
        let at = |app_id, fullscreen, minute| Moment { app_id, fullscreen, minute };
        assert_eq!(rules.wanted(&at(Some("steam_app_570"), true, 600)), Some("影院"));
        assert_eq!(rules.wanted(&at(Some("steam_app_570"), false, 600)), Some("遊戲"));
        assert_eq!(rules.wanted(&at(Some("org.blender.blender"), false, 600)), Some("工作"));
        assert_eq!(rules.wanted(&at(None, false, 23 * 60 + 30)), Some("夜間"));
        assert_eq!(rules.wanted(&at(None, false, 6 * 60)), Some("夜間"));
        assert_eq!(rules.wanted(&at(None, false, 12 * 60)), None);
    }

    #[test]
    fn what_is_set_reads_back() {
        let mut lights = Lights::default();
        lights.layout.insert("Board@here".into(), Place { x: 0.2, ..Place::default() });
        lights.rules.list.push(Rule::default());
        lights.saved.insert("夜間".into(), Look { brightness: 0.3, ..Look::default() });
        lights.remember([1, 2, 3]);
        let text = toml::to_string(&lights).unwrap();
        let back: Lights = toml::from_str(&text).unwrap();
        assert_eq!(back.layout, lights.layout);
        assert_eq!(back.saved, lights.saved);
        assert_eq!(back.rules, lights.rules);
        assert_eq!(back.recent, vec![[1, 2, 3]]);
    }

    #[test]
    fn a_saved_look_past_the_effects_is_kept_to_them() {
        let mut lights = Lights::default();
        lights.saved.insert("壞".into(), Look { effect: 99, direction: 99, ..Look::default() });
        let read = Lights::read(&toml::to_string(&lights).unwrap());
        assert_eq!(read.saved["壞"].effect, EFFECTS.len() - 1);
        assert_eq!(read.saved["壞"].direction, DIRECTIONS.len() - 1);
    }

    #[test]
    fn a_zone_counts_no_more_lights_than_the_device_has() {
        let controller = Controller {
            index: 0,
            kind: sdk::LED_STRIP,
            name: "Strip".into(),
            vendor: String::new(),
            location: String::new(),
            serial: String::new(),
            active: 0,
            modes: Vec::new(),
            zones: vec![sdk::Zone { name: "A".into(), leds_min: 0, leds_max: 0, leds: u32::MAX }],
            colors: vec![[0; 3]; 3],
        };
        let lights = Lights { zones_off: vec![format!("{}#A", controller.key())], ..Lights::default() };
        assert_eq!(lights.dark_lights(&controller), vec![true; 3]);
    }
}
