//! 燈光: the lights of the boards, memory, graphics cards, fans, strips and keyboards, through
//! OpenRGB's server, which knows most makers' controllers. One effect is set on every device
//! that follows, in the controllers' own modes so it goes on without Nekoland; a device can be
//! left out, and memory is until asked for, as writing to the wrong address of some modules
//! harms them. What is set is kept in the server as a profile it loads as it starts, so the
//! lights come back after a restart. Without the server, or the I²C and SMBus access boards
//! need, the page says what is missing and puts it right.

use super::*;
use std::io;
use std::time::{Duration, Instant};

#[path = "lighting/sdk.rs"]
mod sdk;

use sdk::{Controller, Mode, Rgb, Sdk};

/// The profile the server is told to load as it starts, which every change is kept in.
const KEPT: &str = "Nekoland";
/// The server's own unit, given Nekoland's arguments by a drop-in: it listens on this computer
/// only, where OpenRGB's default is every network the computer is on.
const UNIT: &str = "openrgb.service";
const OPENRGB: &str = "/usr/bin/openrgb";
const SERVER_ARGS: [&str; 5] = ["--server", "--server-host", "127.0.0.1", "--profile", KEPT];
/// What makes the board's SMBus readable where its firmware keeps it, added for GRUB to boot with.
const LAX: &str = "acpi_enforce_resources=lax";
const LAX_FILE: &str = "/etc/default/grub.d/nekoland-lighting.cfg";
/// How long the server is waited for after it is started, as it looks for devices first.
const START_WAIT: Duration = Duration::from_secs(20);
/// The most lights a device's line in the preview shows.
const PREVIEW_LIGHTS: usize = 24;
const PREVIEW_EVERY: Duration = Duration::from_millis(33);

struct Effect {
    label: &'static str,
    /// What controllers call it, the likeliest first.
    names: &'static [&'static str],
    /// Whether it is in a color of one's choosing.
    colored: bool,
}

const EFFECTS: [Effect; 4] = [
    Effect { label: "靜態", names: &["static"], colored: true },
    Effect { label: "呼吸", names: &["breathing"], colored: true },
    Effect { label: "彩虹波浪", names: &["rainbow wave", "rainbow", "spectrum wave", "wave"], colored: false },
    Effect {
        label: "色彩循環",
        names: &["spectrum cycle", "color cycle", "colour cycle", "spectrum", "color shift", "cycle"],
        colored: false,
    },
];
const STATIC: usize = 0;
/// The modes a controller is set light by light in, for a still color where it has no static mode.
const DIRECT: [&str; 2] = ["direct", "custom"];
const SPEEDS: [&str; 5] = ["很慢", "慢", "中", "快", "很快"];

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Lights {
    on: bool,
    effect: usize,
    color: Rgb,
    brightness: f64,
    speed: f64,
    reverse: bool,
    /// The profile last loaded or saved, until something is changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
    /// Devices left out, by `Controller::key`.
    apart: Vec<String>,
    /// Memory let in.
    joined: Vec<String>,
}

impl Default for Lights {
    fn default() -> Self {
        Lights {
            on: true,
            effect: 2,
            color: [255, 46, 91],
            brightness: 1.0,
            speed: 0.5,
            reverse: false,
            profile: None,
            apart: Vec::new(),
            joined: Vec::new(),
        }
    }
}

impl Lights {
    fn path() -> PathBuf {
        glib::user_config_dir().join("nekoland/lighting.toml")
    }

    /// What was set, and whether anything was.
    fn load() -> (Self, bool) {
        match std::fs::read_to_string(Self::path()) {
            Ok(text) => {
                let mut lights: Lights = toml::from_str(&text).unwrap_or_default();
                lights.effect = lights.effect.min(EFFECTS.len() - 1);
                (lights, true)
            }
            Err(_) => (Lights::default(), false),
        }
    }

    fn save(&self) {
        let path = Self::path();
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::write(&path, toml::to_string(self).unwrap_or_default()));
        if let Err(err) = written {
            eprintln!("燈光: {}: {err}", path.display());
        }
    }

    fn follows(&self, controller: &Controller) -> bool {
        let key = controller.key();
        if controller.kind == sdk::DRAM {
            self.joined.contains(&key)
        } else {
            !self.apart.contains(&key)
        }
    }

    /// Takes on how the devices are lit, as after a profile is loaded.
    fn take_from(&mut self, controllers: &[Controller]) {
        let Some((controller, mode)) = controllers
            .iter()
            .filter(|controller| self.follows(controller))
            .find_map(|controller| controller.modes.get(controller.active).map(|mode| (controller, mode)))
        else {
            return;
        };
        let name = mode.name.to_lowercase();
        self.on = name != "off";
        if let Some(at) = EFFECTS.iter().position(|effect| effect.names.contains(&name.as_str())) {
            self.effect = at;
        } else if DIRECT.contains(&name.as_str()) {
            self.effect = STATIC;
        }
        // A mode set light by light has its color in the lights, and is off when they are dark.
        let lit = mode.colors.first().or_else(|| controller.colors.iter().find(|color| **color != [0; 3]));
        match lit {
            Some(color) => self.color = *color,
            None if DIRECT.contains(&name.as_str()) => self.on = false,
            None => {}
        }
    }
}

fn find_mode(controller: &Controller, names: &[&str]) -> Option<usize> {
    let lower: Vec<String> = controller.modes.iter().map(|mode| mode.name.to_lowercase()).collect();
    names
        .iter()
        .find_map(|name| lower.iter().position(|mode| mode == name))
}

/// Where `effect` is set on `controller`: its own mode, or for a still color the mode it is
/// set light by light in.
fn effect_mode(controller: &Controller, effect: usize) -> Option<usize> {
    find_mode(controller, EFFECTS[effect].names)
        .or_else(|| (effect == STATIC).then(|| find_mode(controller, &DIRECT)).flatten())
}

fn between(low: u32, high: u32, at: f64) -> u32 {
    (f64::from(low) + (f64::from(high) - f64::from(low)) * at.clamp(0.0, 1.0)).round() as u32
}

fn dimmed(color: Rgb, by: f64) -> Rgb {
    color.map(|part| (f64::from(part) * by.clamp(0.0, 1.0)).round() as u8)
}

/// Sets what `lights` says on every device that follows, and keeps it for the server to load as
/// it starts. The devices that cannot show the effect are named.
fn apply(lights: &Lights) -> io::Result<Vec<String>> {
    let mut sdk = Sdk::connect()?;
    let mut unable = Vec::new();
    for controller in sdk.controllers()?.iter().filter(|controller| lights.follows(controller)) {
        let set = if lights.on { light(&mut sdk, controller, lights)? } else { darken(&mut sdk, controller)? };
        if !set {
            unable.push(controller.name.clone());
        }
    }
    sdk.save_profile(KEPT)?;
    Ok(unable)
}

fn light(sdk: &mut Sdk, controller: &Controller, lights: &Lights) -> io::Result<bool> {
    let Some(at) = effect_mode(controller, lights.effect) else {
        return Ok(false);
    };
    let mut mode = controller.modes[at].clone();
    let flags = mode.flags;
    if flags & sdk::HAS_BRIGHTNESS != 0 {
        mode.brightness = between(mode.brightness_min, mode.brightness_max, lights.brightness);
    }
    if flags & sdk::HAS_SPEED != 0 {
        mode.speed = between(mode.speed_min, mode.speed_max, lights.speed);
    }
    if flags & sdk::HAS_DIRECTION_LR != 0 {
        mode.direction = if lights.reverse { sdk::DIRECTION_RIGHT } else { sdk::DIRECTION_LEFT };
    }
    let colored = EFFECTS[lights.effect].colored;
    // A mode without a brightness of its own is dimmed in its color.
    let color = if flags & sdk::HAS_BRIGHTNESS != 0 { lights.color } else { dimmed(lights.color, lights.brightness) };
    if colored && flags & sdk::HAS_MODE_SPECIFIC_COLOR != 0 && mode.colors_max > 0 {
        mode.color_mode = sdk::COLOR_MODE_SPECIFIC;
        mode.colors = vec![color; mode.colors_min.max(1) as usize];
    }
    sdk.update_mode(controller.index, at, &mode)?;
    if colored && mode.color_mode == sdk::COLOR_PER_LED {
        sdk.update_leds(controller.index, &vec![color; controller.colors.len()])?;
    }
    Ok(true)
}

fn darken(sdk: &mut Sdk, controller: &Controller) -> io::Result<bool> {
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

/// What stands in the way of the lights, looked for on this computer.
#[derive(Default)]
struct Diagnosis {
    installed: bool,
    i2c: bool,
    grub: bool,
    /// The boot argument has been added, and booted with.
    lax_added: bool,
    lax_booted: bool,
}

fn diagnose() -> Diagnosis {
    let i2c = std::fs::read_dir("/dev").is_ok_and(|dir| {
        dir.flatten()
            .any(|entry| entry.file_name().to_string_lossy().starts_with("i2c-"))
    });
    Diagnosis {
        installed: Path::new(OPENRGB).exists(),
        i2c,
        grub: Path::new("/etc/default/grub").exists(),
        lax_added: Path::new(LAX_FILE).exists(),
        lax_booted: std::fs::read_to_string("/proc/cmdline").is_ok_and(|line| line.contains(LAX)),
    }
}

struct Reading {
    found: io::Result<(Vec<Controller>, Vec<String>)>,
    diagnosis: Diagnosis,
}

fn read() -> Reading {
    let found = Sdk::connect().and_then(|mut sdk| Ok((sdk.controllers()?, sdk.profiles()?)));
    Reading { found, diagnosis: diagnose() }
}

/// Whether the session has systemd to start the server with; WSL's and unkernel's need not.
fn has_user_systemd() -> bool {
    Command::new("systemctl")
        .args(["--user", "is-system-running"])
        .output()
        .is_ok_and(|out| !out.stdout.is_empty())
}

/// Starts the server, or starts it again to look for devices anew, and waits for it to listen.
fn start_server(again: bool) -> bool {
    if has_user_systemd() {
        let drop_in = glib::user_config_dir().join(format!("systemd/user/{UNIT}.d/nekoland.conf"));
        let unit = format!("[Service]\nExecStart=\nExecStart={OPENRGB} {}\n", SERVER_ARGS.join(" "));
        if let Err(err) = drop_in.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&drop_in, unit)) {
            eprintln!("燈光: {}: {err}", drop_in.display());
        }
        run("systemctl", &["--user", "daemon-reload"]);
        run("systemctl", &["--user", "enable", UNIT]);
        run("systemctl", &["--user", if again { "restart" } else { "start" }, UNIT]);
    } else {
        if again {
            run("pkill", &["-x", "openrgb"]);
            std::thread::sleep(Duration::from_secs(1));
        }
        if let Err(err) = Command::new(OPENRGB).args(SERVER_ARGS).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
            eprintln!("燈光: {OPENRGB}: {err}");
            return false;
        }
    }
    let started = Instant::now();
    // It listens once it has looked for devices, which takes a few seconds.
    std::thread::sleep(Duration::from_secs(2));
    while started.elapsed() < START_WAIT {
        if Sdk::connect().and_then(|mut sdk| sdk.controllers()).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

struct Page {
    lights: RefCell<Lights>,
    /// Whether anything was set before, or the devices are to be taken as they are lit.
    kept: Cell<bool>,
    controllers: RefCell<Vec<Controller>>,
    profiles: RefCell<Vec<String>>,
    reachable: Cell<bool>,
    diagnosis: RefCell<Diagnosis>,
    /// The devices that cannot show the effect set last.
    unable: RefCell<Vec<String>>,
    /// One change is applied at a time, and the latest again after it.
    applying: Cell<bool>,
    again: Cell<bool>,
    /// Something slow is under way, as the server starting.
    busy: Cell<bool>,
    since: Instant,
    title: gtk::Label,
    about: gtk::Label,
    note: gtk::Label,
    switch: gtk::Switch,
    lanes: gtk::Grid,
    problems: adw::PreferencesGroup,
    summary: adw::PreferencesGroup,
    profiles_group: adw::PreferencesGroup,
    effects: adw::PreferencesGroup,
    adjust: adw::PreferencesGroup,
    devices: adw::PreferencesGroup,
    /// What `fill` put into the groups above, taken out as it fills them again.
    filled: RefCell<Vec<(adw::PreferencesGroup, gtk::Widget)>>,
    chips: RefCell<Vec<(String, gtk::Button)>>,
}

pub(crate) fn lighting_page() -> adw::PreferencesPage {
    let css = gtk::CssProvider::new();
    css.load_from_string(
        ".nk-lights { padding: 14px; }
         .nk-effect { padding: 8px; border-radius: 10px; }
         .nk-effect:checked { box-shadow: inset 0 0 0 2px @window_fg_color; }
         .nk-profile.current { background: @window_fg_color; color: @window_bg_color; }",
    );
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }

    let page = adw::PreferencesPage::new();
    let (lights, kept) = Lights::load();
    let title = gtk::Label::builder().xalign(0.0).css_classes(["title-3"]).build();
    let about = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["dim-label"]).build();
    let note = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["dim-label", "caption"]).visible(false).build();
    let switch = gtk::Switch::builder().valign(gtk::Align::Center).tooltip_text("燈光").build();
    let lanes = gtk::Grid::builder().column_spacing(12).row_spacing(8).build();
    let shown = Rc::new(Page {
        lights: RefCell::new(lights),
        kept: Cell::new(kept),
        controllers: RefCell::default(),
        profiles: RefCell::default(),
        reachable: Cell::new(true),
        diagnosis: RefCell::default(),
        unable: RefCell::default(),
        applying: Cell::new(false),
        again: Cell::new(false),
        busy: Cell::new(false),
        since: Instant::now(),
        title,
        about,
        note,
        switch,
        lanes,
        problems: group("需要注意"),
        summary: group(""),
        profiles_group: group("設定檔"),
        effects: group("效果"),
        adjust: group("調整"),
        devices: group("裝置"),
        filled: RefCell::default(),
        chips: RefCell::default(),
    });

    let words = column(2, &[shown.title.upcast_ref(), shown.about.upcast_ref()]);
    words.set_hexpand(true);
    let top = line(12, &[words.upcast_ref(), shown.switch.upcast_ref()]);
    let card = column(14, &[top.upcast_ref(), shown.lanes.upcast_ref(), shown.note.upcast_ref()]);
    card.set_css_classes(&["card", "nk-lights"]);
    shown.summary.add(&card);

    shown.switch.connect_state_set(glib::clone!(
        #[weak]
        shown,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, on| {
            if shown.lights.borrow().on != on {
                change(&shown, |lights| lights.on = on);
                fill(&shown);
            }
            glib::Propagation::Proceed
        }
    ));
    // The preview moves as the effect does, while it is shown.
    let last = Cell::new(Instant::now());
    shown.lanes.add_tick_callback(move |lanes, _| {
        if last.get().elapsed() >= PREVIEW_EVERY {
            last.set(Instant::now());
            let mut child = lanes.first_child();
            while let Some(next) = child {
                next.queue_draw();
                child = next.next_sibling();
            }
        }
        glib::ControlFlow::Continue
    });

    let new_profile = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("以目前的燈光新增設定檔")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    new_profile.connect_clicked(glib::clone!(
        #[weak]
        shown,
        move |button| ask_new_profile(&shown, button)
    ));
    shown.profiles_group.set_header_suffix(Some(&new_profile));
    let rescan = gtk::Button::builder()
        .label("重新掃描")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    rescan.connect_clicked(glib::clone!(
        #[weak]
        shown,
        move |_| restart(&shown, true)
    ));
    shown.devices.set_header_suffix(Some(&rescan));

    for group in [&shown.problems, &shown.summary, &shown.profiles_group, &shown.effects, &shown.adjust, &shown.devices] {
        page.add(group);
    }
    shown.problems.set_visible(false);
    // The page holds what it shows for as long as it is kept, as 裝置管理員 does.
    page.connect_map(glib::clone!(
        #[strong]
        shown,
        move |_| reload(&shown)
    ));
    fill(&shown);
    page
}

/// Changes what is set, keeps it and sets it on the devices.
fn change(shown: &Rc<Page>, how: impl FnOnce(&mut Lights)) {
    {
        let mut lights = shown.lights.borrow_mut();
        how(&mut lights);
        lights.profile = None;
        lights.save();
    }
    shown.kept.set(true);
    show_card(shown);
    mark_profile(shown);
    push(shown);
}

fn push(shown: &Rc<Page>) {
    if shown.applying.replace(true) {
        shown.again.set(true);
        return;
    }
    let lights = shown.lights.borrow().clone();
    let shown = shown.clone();
    glib::spawn_future_local(async move {
        let applied = gio::spawn_blocking(move || apply(&lights)).await;
        shown.applying.set(false);
        match applied {
            Ok(Ok(unable)) => {
                shown.unable.replace(unable);
                show_card(&shown);
            }
            Ok(Err(err)) => {
                eprintln!("燈光: {err}");
                reload(&shown);
            }
            Err(_) => eprintln!("燈光: setting the lights stopped"),
        }
        if shown.again.take() {
            push(&shown);
        }
    });
}

fn reload(shown: &Rc<Page>) {
    if shown.busy.get() {
        return;
    }
    let shown = shown.clone();
    glib::spawn_future_local(async move {
        let Ok(reading) = gio::spawn_blocking(read).await else {
            return eprintln!("燈光: reading the devices stopped");
        };
        shown.diagnosis.replace(reading.diagnosis);
        match reading.found {
            Ok((controllers, profiles)) => {
                if !shown.kept.replace(true) {
                    shown.lights.borrow_mut().take_from(&controllers);
                }
                let unable = {
                    let lights = shown.lights.borrow();
                    controllers
                        .iter()
                        .filter(|controller| lights.follows(controller) && lights.on && effect_mode(controller, lights.effect).is_none())
                        .map(|controller| controller.name.clone())
                        .collect()
                };
                shown.unable.replace(unable);
                shown.controllers.replace(controllers);
                shown.profiles.replace(profiles.into_iter().filter(|name| name != KEPT).collect());
                shown.reachable.set(true);
            }
            Err(err) => {
                eprintln!("燈光: {err}");
                shown.controllers.replace(Vec::new());
                shown.reachable.set(false);
            }
        }
        fill(&shown);
    });
}

/// Starts the server, or again to look for devices anew, then reads what it found.
fn restart(shown: &Rc<Page>, again: bool) {
    if shown.busy.replace(true) {
        return;
    }
    fill(shown);
    let shown = shown.clone();
    glib::spawn_future_local(async move {
        let started = gio::spawn_blocking(move || start_server(again)).await.unwrap_or(false);
        shown.busy.set(false);
        if !started {
            alert::notice(&shown.summary, "無法啟動燈光服務", Some("OpenRGB 未回應，請重新啟動電腦後再試一次。"));
        }
        reload(&shown);
    });
}

fn kind_name(kind: i32) -> &'static str {
    match kind {
        sdk::MOTHERBOARD => "主機板",
        sdk::DRAM => "記憶體",
        sdk::GPU => "顯示卡",
        sdk::COOLER => "散熱器",
        sdk::LED_STRIP => "燈條",
        sdk::KEYBOARD => "鍵盤",
        sdk::MOUSE => "滑鼠",
        7 => "滑鼠墊",
        8 => "耳機",
        9 => "耳機架",
        10 => "遊戲控制器",
        11 => "燈具",
        12 => "喇叭",
        14 => "儲存裝置",
        15 => "機殼",
        16 => "麥克風",
        18 => "數字鍵盤",
        _ => "其他裝置",
    }
}

fn kind_icon(kind: i32) -> &'static str {
    match kind {
        sdk::MOTHERBOARD => "computer-symbolic",
        sdk::DRAM => "media-flash-symbolic",
        sdk::GPU => "video-display-symbolic",
        sdk::KEYBOARD | 18 => "input-keyboard-symbolic",
        sdk::MOUSE | 7 => "input-mouse-symbolic",
        8 | 9 | 12 => "audio-headphones-symbolic",
        10 => "input-gaming-symbolic",
        16 => "audio-input-microphone-symbolic",
        _ => "display-brightness-symbolic",
    }
}

fn show_card(shown: &Page) {
    let lights = shown.lights.borrow();
    let controllers = shown.controllers.borrow();
    let followed: Vec<&Controller> = controllers.iter().filter(|controller| lights.follows(controller)).collect();
    shown.title.set_label(if lights.on { EFFECTS[lights.effect].label } else { "燈光已關閉" });
    let lit: usize = followed.iter().map(|controller| controller.colors.len()).sum();
    let mut about = format!("{} 個裝置 · {lit} 顆 LED", followed.len());
    if let Some(profile) = &lights.profile {
        about.push_str(&format!(" · 設定檔「{profile}」"));
    }
    shown.about.set_label(&about);
    let unable = shown.unable.borrow();
    let note = match unable.as_slice() {
        [] => String::new(),
        [one] => format!("「{one}」不支援此效果，燈光維持不變。"),
        [first, rest @ ..] => format!("「{first}」等 {} 個裝置不支援此效果，燈光維持不變。", rest.len() + 1),
    };
    shown.note.set_label(&note);
    shown.note.set_visible(!note.is_empty());
    if shown.switch.is_active() != lights.on {
        shown.switch.set_active(lights.on);
    }
}

fn mark_profile(shown: &Page) {
    let current = shown.lights.borrow().profile.clone();
    for (name, chip) in shown.chips.borrow().iter() {
        if current.as_ref() == Some(name) {
            chip.add_css_class("current");
        } else {
            chip.remove_css_class("current");
        }
    }
}

fn fill(shown: &Rc<Page>) {
    for (group, widget) in shown.filled.take() {
        group.remove(&widget);
    }
    let mut filled: Vec<(adw::PreferencesGroup, gtk::Widget)> = Vec::new();
    let controllers = shown.controllers.borrow().clone();
    let working = shown.reachable.get() && !controllers.is_empty();

    for row in problem_rows(shown, &controllers) {
        filled.push((shown.problems.clone(), row.upcast()));
    }
    shown.problems.set_visible(filled.iter().any(|(group, _)| group == &shown.problems));
    for group in [&shown.summary, &shown.profiles_group, &shown.effects, &shown.adjust, &shown.devices] {
        group.set_visible(working);
    }

    while let Some(child) = shown.lanes.first_child() {
        shown.lanes.remove(&child);
    }
    if working {
        fill_lanes(shown, &controllers);
        filled.push((shown.profiles_group.clone(), profile_chips(shown).upcast()));
        filled.push((shown.effects.clone(), effect_tiles(shown, &controllers).upcast()));
        for row in adjust_rows(shown, &controllers) {
            filled.push((shown.adjust.clone(), row));
        }
        for controller in &controllers {
            filled.push((shown.devices.clone(), device_row(shown, controller).upcast()));
        }
    }
    for (group, widget) in &filled {
        group.add(widget);
    }
    shown.filled.replace(filled);
    show_card(shown);
    mark_profile(shown);
}

/// One line of the preview for each device that follows, its lights lit as the effect lights them.
fn fill_lanes(shown: &Rc<Page>, controllers: &[Controller]) {
    let lights = shown.lights.borrow();
    for (row, controller) in controllers.iter().filter(|controller| lights.follows(controller)).enumerate() {
        let name = gtk::Label::builder()
            .label(&controller.name)
            .xalign(0.0)
            .width_chars(12)
            .max_width_chars(12)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["dim-label", "caption"])
            .build();
        let area = gtk::DrawingArea::builder().content_height(12).hexpand(true).build();
        let count = controller.colors.len().clamp(1, PREVIEW_LIGHTS);
        let able = effect_mode(controller, lights.effect).is_some();
        let weak = Rc::downgrade(shown);
        area.set_draw_func(move |_, cr, width, height| {
            let Some(shown) = weak.upgrade() else {
                return;
            };
            let lights = shown.lights.borrow();
            let t = shown.since.elapsed().as_secs_f64();
            let gap = f64::from(width) / count as f64;
            let radius = (gap / 2.0 - 1.0).clamp(1.5, 4.0);
            for at in 0..count {
                let x = (at as f64 + 0.5) / count as f64;
                let (r, g, b) = if able { shade(&lights, x, t) } else { (0.3, 0.3, 0.32) };
                cr.set_source_rgb(r, g, b);
                cr.arc(gap * (at as f64 + 0.5), f64::from(height) / 2.0, radius, 0.0, std::f64::consts::TAU);
                let _ = cr.fill();
            }
        });
        shown.lanes.attach(&name, 0, row as i32, 1, 1);
        shown.lanes.attach(&area, 1, row as i32, 1, 1);
    }
}

/// The color a light at `x` along its device shows `t` seconds in, as the effect would show it.
fn shade(lights: &Lights, x: f64, t: f64) -> (f64, f64, f64) {
    if !lights.on {
        return (0.2, 0.2, 0.22);
    }
    let pace = 0.3 + 1.4 * lights.speed;
    let [r, g, b] = lights.color.map(|part| f64::from(part) / 255.0);
    let bright = 0.15 + 0.85 * lights.brightness;
    match lights.effect {
        0 => (r * bright, g * bright, b * bright),
        1 => {
            let breath = bright * (0.15 + 0.85 * (0.5 + 0.5 * (t * pace * 2.0).sin()));
            (r * breath, g * breath, b * breath)
        }
        2 => {
            let along = if lights.reverse { 1.0 - x } else { x };
            hsv((along - t * pace * 0.25).rem_euclid(1.0), bright)
        }
        _ => hsv((t * pace * 0.08).rem_euclid(1.0), bright),
    }
}

fn hsv(hue: f64, value: f64) -> (f64, f64, f64) {
    let rgb = gtk::hsv_to_rgb(hue as f32, 0.9, value as f32);
    (f64::from(rgb.0), f64::from(rgb.1), f64::from(rgb.2))
}

fn profile_chips(shown: &Rc<Page>) -> gtk::Widget {
    let profiles = shown.profiles.borrow().clone();
    if profiles.is_empty() {
        let none = adw::ActionRow::builder()
            .title("尚未建立設定檔")
            .subtitle("按＋儲存目前的燈光設定，之後即可快速套用")
            .build();
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        list.append(&none);
        shown.chips.replace(Vec::new());
        return list.upcast();
    }
    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .column_spacing(8)
        .row_spacing(8)
        .max_children_per_line(8)
        .build();
    let mut chips = Vec::new();
    for name in profiles {
        let chip = gtk::Button::builder().label(&name).css_classes(["pill", "nk-profile"]).build();
        chip.connect_clicked(glib::clone!(
            #[weak]
            shown,
            #[strong]
            name,
            move |_| load_profile(&shown, name.clone())
        ));
        let delete = gio::SimpleAction::new("delete", None);
        delete.connect_activate(glib::clone!(
            #[weak]
            shown,
            #[weak]
            chip,
            #[strong]
            name,
            move |_, _| {
                let asked = name.clone();
                alert::confirm(&chip, &format!("要刪除設定檔「{asked}」嗎？"), None, "刪除", move || delete_profile(&shown, asked))
            }
        ));
        let actions = gio::SimpleActionGroup::new();
        actions.add_action(&delete);
        chip.insert_action_group("profile", Some(&actions));
        let menu = gio::Menu::new();
        menu.append(Some("刪除⋯"), Some("profile.delete"));
        let popover = gtk::PopoverMenu::from_model(Some(&menu));
        popover.set_parent(&chip);
        popover.set_has_arrow(false);
        let press = gtk::GestureClick::builder().button(3).build();
        press.connect_pressed(move |_, _, _, _| popover.popup());
        chip.add_controller(press);
        flow.append(&chip);
        chips.push((name, chip));
    }
    let mut cell = flow.first_child();
    while let Some(child) = cell {
        child.set_focusable(false);
        cell = child.next_sibling();
    }
    shown.chips.replace(chips);
    flow.upcast()
}

/// Runs `job` with the server off the main thread; `then` gets whether it worked, and the page
/// is read again.
fn with_server(shown: &Rc<Page>, failed: &'static str, job: impl FnOnce(&mut Sdk) -> io::Result<()> + Send + 'static, then: impl FnOnce(&Rc<Page>) + 'static) {
    let shown = shown.clone();
    glib::spawn_future_local(async move {
        let done = gio::spawn_blocking(move || Sdk::connect().and_then(|mut sdk| job(&mut sdk))).await;
        match done {
            Ok(Ok(())) => then(&shown),
            Ok(Err(err)) => {
                eprintln!("燈光: {err}");
                alert::notice(&shown.summary, failed, Some("燈光服務未回應。"));
            }
            Err(_) => eprintln!("燈光: the server's job stopped"),
        }
        reload(&shown);
    });
}

fn load_profile(shown: &Rc<Page>, name: String) {
    let asked = name.clone();
    with_server(
        shown,
        "無法套用設定檔",
        move |sdk| {
            sdk.load_profile(&asked)?;
            sdk.save_profile(KEPT)
        },
        move |shown| {
            let mut lights = shown.lights.borrow_mut();
            // Read again once loaded, the devices tell the effect the profile has.
            lights.profile = Some(name);
            lights.save();
            drop(lights);
            shown.kept.set(false);
        },
    );
}

fn delete_profile(shown: &Rc<Page>, name: String) {
    let asked = name.clone();
    with_server(shown, "無法刪除設定檔", move |sdk| sdk.delete_profile(&asked), move |shown| {
        let mut lights = shown.lights.borrow_mut();
        if lights.profile.as_ref() == Some(&name) {
            lights.profile = None;
            lights.save();
        }
    });
}

fn ask_new_profile(shown: &Rc<Page>, button: &gtk::Button) {
    let entry = alert::prompt(
        button,
        "新增設定檔",
        "",
        -1,
        "新增",
        glib::clone!(
            #[weak]
            shown,
            #[weak]
            button,
            move |name| {
                // The server keeps a profile as a file named after it.
                if name == KEPT || name.contains(['/', '\\']) || shown.profiles.borrow().contains(&name) {
                    return alert::notice(&button, "無法使用此名稱", Some("已有同名的設定檔，或名稱包含「/」等不支援的字元。"));
                }
                let asked = name.clone();
                with_server(&shown, "無法新增設定檔", move |sdk| sdk.save_profile(&asked), move |shown| {
                    let mut lights = shown.lights.borrow_mut();
                    lights.profile = Some(name);
                    lights.save();
                });
            }
        ),
    );
    entry.set_placeholder_text(Some("例如：遊戲"));
}

fn effect_tiles(shown: &Rc<Page>, controllers: &[Controller]) -> gtk::Grid {
    let tiles = gtk::Grid::builder()
        .column_homogeneous(true)
        .column_spacing(8)
        .build();
    let lights = shown.lights.borrow();
    let followed: Vec<&Controller> = controllers.iter().filter(|controller| lights.follows(controller)).collect();
    let mut first: Option<gtk::ToggleButton> = None;
    for (at, effect) in EFFECTS.iter().enumerate() {
        let swatch = gtk::DrawingArea::builder().content_height(26).build();
        let weak = Rc::downgrade(shown);
        swatch.set_draw_func(move |_, cr, width, height| {
            let color = weak.upgrade().map_or([255, 46, 91], |shown| shown.lights.borrow().color);
            draw_swatch(cr, at, color, f64::from(width), f64::from(height));
        });
        let label = gtk::Label::builder().label(effect.label).xalign(0.0).build();
        let tile = gtk::ToggleButton::builder()
            .child(&column(8, &[swatch.upcast_ref(), label.upcast_ref()]))
            .active(lights.effect == at)
            .css_classes(["nk-effect"])
            .build();
        tile.set_group(first.as_ref());
        first.get_or_insert_with(|| tile.clone());
        let able = followed.iter().any(|controller| effect_mode(controller, at).is_some());
        tile.set_sensitive(able && lights.on);
        if !able {
            tile.set_tooltip_text(Some("所有裝置皆不支援此效果"));
        }
        tile.connect_toggled(glib::clone!(
            #[weak]
            shown,
            move |tile| {
                if tile.is_active() && shown.lights.borrow().effect != at {
                    change(&shown, |lights| lights.effect = at);
                    glib::idle_add_local_once(move || reload(&shown));
                }
            }
        ));
        tiles.attach(&tile, at as i32, 0, 1, 1);
    }
    tiles
}

fn draw_swatch(cr: &gtk::cairo::Context, effect: usize, color: Rgb, width: f64, height: f64) {
    let [r, g, b] = color.map(|part| f64::from(part) / 255.0);
    let corner = 6.0;
    cr.new_sub_path();
    cr.arc(width - corner, corner, corner, -std::f64::consts::FRAC_PI_2, 0.0);
    cr.arc(width - corner, height - corner, corner, 0.0, std::f64::consts::FRAC_PI_2);
    cr.arc(corner, height - corner, corner, std::f64::consts::FRAC_PI_2, std::f64::consts::PI);
    cr.arc(corner, corner, corner, std::f64::consts::PI, 1.5 * std::f64::consts::PI);
    cr.close_path();
    let fill = gtk::cairo::LinearGradient::new(0.0, 0.0, width, 0.0);
    match effect {
        0 => {
            fill.add_color_stop_rgb(0.0, r, g, b);
            fill.add_color_stop_rgb(1.0, r, g, b);
        }
        1 => {
            fill.add_color_stop_rgb(0.0, r * 0.15, g * 0.15, b * 0.15);
            fill.add_color_stop_rgb(0.5, r, g, b);
            fill.add_color_stop_rgb(1.0, r * 0.15, g * 0.15, b * 0.15);
        }
        2 => {
            for step in 0..=6 {
                let (r, g, b) = hsv(step as f64 / 6.0, 1.0);
                fill.add_color_stop_rgb(step as f64 / 6.0, r, g, b);
            }
        }
        _ => {
            for (step, hue) in [0.95, 0.55, 0.25].into_iter().enumerate() {
                let (r, g, b) = hsv(hue, 1.0);
                fill.add_color_stop_rgb(step as f64 / 3.0, r, g, b);
                fill.add_color_stop_rgb((step + 1) as f64 / 3.0, r, g, b);
            }
        }
    }
    let _ = cr.set_source(&fill);
    let _ = cr.fill();
}

fn adjust_rows(shown: &Rc<Page>, controllers: &[Controller]) -> Vec<gtk::Widget> {
    let lights = shown.lights.borrow().clone();
    let modes: Vec<&Mode> = controllers
        .iter()
        .filter(|controller| lights.follows(controller))
        .filter_map(|controller| effect_mode(controller, lights.effect).map(|at| &controller.modes[at]))
        .collect();
    let any = |flag: u32| modes.iter().any(|mode| mode.flags & flag != 0);
    let mut rows: Vec<gtk::Widget> = Vec::new();

    if EFFECTS[lights.effect].colored {
        let [r, g, b] = lights.color.map(|part| f32::from(part) / 255.0);
        let pick = gtk::ColorDialogButton::builder()
            .dialog(&gtk::ColorDialog::builder().title("燈光顏色").with_alpha(false).build())
            .rgba(&gdk::RGBA::new(r, g, b, 1.0))
            .valign(gtk::Align::Center)
            .build();
        pick.connect_rgba_notify(glib::clone!(
            #[weak]
            shown,
            move |pick| {
                let rgba = pick.rgba();
                let color = [rgba.red(), rgba.green(), rgba.blue()].map(|part| (part * 255.0).round() as u8);
                if shown.lights.borrow().color != color {
                    change(&shown, |lights| lights.color = color);
                }
            }
        ));
        let row = adw::ActionRow::builder().title("顏色").build();
        row.add_suffix(&pick);
        row.set_activatable_widget(Some(&pick));
        rows.push(row.upcast());
    }

    let brightness = scale_row("亮度", lights.brightness, (0.0, 1.0, 0.05), percent, glib::clone!(
        #[weak]
        shown,
        move |value| change(&shown, |lights| lights.brightness = value)
    ));
    rows.push(brightness.upcast());
    if any(sdk::HAS_SPEED) {
        let speed = scale_row("速度", lights.speed, (0.0, 1.0, 0.25), |value| SPEEDS[(value * 4.0).round() as usize].to_string(), glib::clone!(
            #[weak]
            shown,
            move |value| change(&shown, |lights| lights.speed = value)
        ));
        rows.push(speed.upcast());
    }
    if any(sdk::HAS_DIRECTION_LR) {
        let way = segmented(&["由左到右", "由右到左"], u32::from(lights.reverse));
        way.set_valign(gtk::Align::Center);
        way.connect_notify_local(
            Some("active"),
            glib::clone!(
                #[weak]
                shown,
                move |way, _| {
                    let reverse = way.property::<u32>("active") == 1;
                    if shown.lights.borrow().reverse != reverse {
                        change(&shown, |lights| lights.reverse = reverse);
                    }
                }
            ),
        );
        let row = adw::ActionRow::builder().title("方向").build();
        row.add_suffix(&way);
        rows.push(row.upcast());
    }
    for row in &rows {
        row.set_sensitive(lights.on);
    }
    rows
}

fn device_summary(controller: &Controller, follows: bool) -> String {
    let mut about = format!("{} · ", kind_name(controller.kind));
    if controller.zones.len() > 1 {
        about.push_str(&format!("{} 個分區 · ", controller.zones.len()));
    }
    about.push_str(&format!("{} 顆 LED", controller.colors.len()));
    if !follows {
        about.push_str(if controller.kind == sdk::DRAM { " · 未啟用" } else { " · 未同步" });
    }
    about
}

fn device_row(shown: &Rc<Page>, controller: &Controller) -> adw::ActionRow {
    let weak = Rc::downgrade(shown);
    let kept = controller.clone();
    let row = subpage_row(
        &controller.name,
        move || {
            let follows = weak.upgrade().is_some_and(|shown| shown.lights.borrow().follows(&kept));
            device_summary(&kept, follows)
        },
        device_page(shown, controller),
    );
    row.add_prefix(&gtk::Image::from_icon_name(kind_icon(controller.kind)));
    row
}

fn device_page(shown: &Rc<Page>, controller: &Controller) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let key = controller.key();

    let icon = gtk::Image::builder()
        .icon_name(kind_icon(controller.kind))
        .pixel_size(48)
        .margin_start(12)
        .margin_top(12)
        .margin_bottom(12)
        .build();
    let name = gtk::Label::builder()
        .label(&controller.name)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["title-3"])
        .build();
    let maker = if controller.vendor.is_empty() { String::new() } else { format!("{} · ", controller.vendor) };
    let about = gtk::Label::builder()
        .label(format!("{maker}{}", kind_name(controller.kind)))
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .css_classes(["dim-label"])
        .build();
    let words = column(2, &[name.upcast_ref(), about.upcast_ref()]);
    words.set_valign(gtk::Align::Center);
    words.set_hexpand(true);
    words.set_margin_end(12);
    let card = line(12, &[icon.upcast_ref(), words.upcast_ref()]);
    card.add_css_class("card");
    let head = group("");
    head.add(&card);
    page.add(&head);

    let memory = controller.kind == sdk::DRAM;
    let follow = adw::SwitchRow::builder()
        .title(if memory { "允許 Nekoland 控制" } else { "與其他裝置同步" })
        .subtitle(if memory {
            "寫入錯誤的位址可能導致部分記憶體模組損壞。請先確認 OpenRGB 支援此型號再開啟。"
        } else {
            "關閉後，變更效果時此裝置的燈光將維持不變"
        })
        .active(shown.lights.borrow().follows(controller))
        .build();
    follow.connect_active_notify(glib::clone!(
        #[weak]
        shown,
        #[strong]
        key,
        move |row| {
            let on = row.is_active();
            change(&shown, |lights| {
                let list = if memory { &mut lights.joined } else { &mut lights.apart };
                list.retain(|kept| kept != &key);
                if on == memory {
                    list.push(key.clone());
                }
            });
            reload(&shown);
        }
    ));
    let following = group("");
    following.add(&follow);
    page.add(&following);

    let zones = group("分區");
    for (at, zone) in controller.zones.iter().enumerate() {
        let row = adw::ActionRow::builder().title(&zone.name).subtitle(format!("{} 顆 LED", zone.leds)).build();
        if zone.leds_min != zone.leds_max {
            row.set_subtitle("無法偵測燈條長度，請輸入實際的 LED 數量");
            let count = gtk::SpinButton::with_range(f64::from(zone.leds_min), f64::from(zone.leds_max), 1.0);
            count.set_value(f64::from(zone.leds));
            count.set_valign(gtk::Align::Center);
            let pending: Rc<Cell<Option<glib::SourceId>>> = Rc::default();
            count.connect_value_changed(glib::clone!(
                #[weak]
                shown,
                #[strong]
                key,
                move |count| {
                    let leds = count.value() as u32;
                    if let Some(waiting) = pending.take() {
                        waiting.remove();
                    }
                    let (shown, key, cleared) = (shown.clone(), key.clone(), pending.clone());
                    // Set once the typing or clicking stops, as each size is a change to the device.
                    pending.set(Some(glib::timeout_add_local_once(Duration::from_millis(600), move || {
                        cleared.take();
                        with_server(&shown, "無法變更 LED 數量", move |sdk| {
                            let found = sdk.controllers()?.into_iter().find(|controller| controller.key() == key);
                            match found {
                                Some(controller) => sdk.resize_zone(controller.index, at as u32, leds),
                                None => Ok(()),
                            }
                        }, push);
                    })));
                }
            ));
            row.add_suffix(&count);
        }
        zones.add(&row);
    }
    if !controller.zones.is_empty() {
        page.add(&zones);
    }

    if controller.modes.iter().any(|mode| mode.flags & sdk::MANUAL_SAVE != 0) {
        let keep = gtk::Button::builder().label("儲存至裝置").valign(gtk::Align::Center).build();
        keep.connect_clicked(glib::clone!(
            #[weak]
            shown,
            #[strong]
            key,
            move |keep| {
                let key = key.clone();
                let keep = keep.clone();
                with_server(&shown, "無法儲存至裝置", move |sdk| {
                    let found = sdk.controllers()?.into_iter().find(|controller| controller.key() == key);
                    match found.as_ref().and_then(|controller| controller.modes.get(controller.active).map(|mode| (controller, mode))) {
                        Some((controller, mode)) if mode.flags & sdk::MANUAL_SAVE != 0 => sdk.save_mode(controller.index, controller.active, mode),
                        _ => Err(io::Error::new(io::ErrorKind::Unsupported, "this mode is not saved by the device")),
                    }
                }, move |_| {
                    keep.set_label("已儲存至裝置");
                    keep.set_sensitive(false);
                });
            }
        ));
        let row = adw::ActionRow::builder()
            .title("儲存至裝置")
            .subtitle("燈光服務尚未執行時（例如開機過程或 BIOS 中），裝置仍會顯示目前的效果")
            .build();
        row.add_suffix(&keep);
        let saving = group("");
        saving.add(&row);
        page.add(&saving);
    }
    page
}

/// What keeps the lights from working, each with what puts it right.
fn problem_rows(shown: &Rc<Page>, controllers: &[Controller]) -> Vec<adw::ActionRow> {
    let diagnosis = shown.diagnosis.borrow();
    let busy = shown.busy.get();
    let mut rows = Vec::new();
    let row = |title: &str, subtitle: &str| adw::ActionRow::builder().title(title).subtitle(subtitle).build();
    let button = |label: &str| gtk::Button::builder().label(label).valign(gtk::Align::Center).build();

    if !diagnosis.installed {
        let install = row("燈光服務", "尚未安裝 OpenRGB。Nekoland 需透過 OpenRGB 控制各廠牌的燈光裝置");
        let go = button("安裝");
        go.add_css_class("suggested-action");
        go.connect_clicked(glib::clone!(
            #[weak]
            shown,
            move |go| {
                go.set_sensitive(false);
                as_root("安裝燈光服務", &["apt-get", "install", "-y", "openrgb"], None, move |worked| {
                    if worked {
                        restart(&shown, false);
                    } else {
                        alert::notice(&shown.summary, "無法安裝 OpenRGB", Some("請確認網路連線與密碼是否正確，然後再試一次。"));
                        reload(&shown);
                    }
                });
            }
        ));
        install.add_suffix(&go);
        rows.push(install);
        return rows;
    }
    if busy {
        let waiting = row("燈光服務", "正在啟動並偵測裝置，請稍候⋯");
        waiting.add_suffix(&gtk::Spinner::builder().spinning(true).build());
        rows.push(waiting);
        return rows;
    }
    if !shown.reachable.get() {
        let start = row("燈光服務", "OpenRGB 未在執行");
        let go = button("啟動");
        go.add_css_class("suggested-action");
        go.connect_clicked(glib::clone!(
            #[weak]
            shown,
            move |_| restart(&shown, false)
        ));
        start.add_suffix(&go);
        rows.push(start);
    }
    if !diagnosis.i2c {
        let load = row("I²C 介面", "核心模組 i2c-dev 未載入，將無法偵測主機板與記憶體的燈光");
        let go = button("載入");
        go.connect_clicked(glib::clone!(
            #[weak]
            shown,
            move |go| {
                go.set_sensitive(false);
                let script = "modprobe i2c-dev && echo i2c-dev > /etc/modules-load.d/nekoland-i2c.conf";
                as_root("載入 I²C 介面", &["sh", "-c", script], None, move |worked| {
                    if worked {
                        restart(&shown, true);
                    } else {
                        alert::notice(&shown.summary, "無法載入 I²C 介面", None);
                        reload(&shown);
                    }
                });
            }
        ));
        load.add_suffix(&go);
        rows.push(load);
    }
    let board = controllers.iter().any(|controller| controller.kind == sdk::MOTHERBOARD);
    if shown.reachable.get() && !board && diagnosis.i2c && diagnosis.grub {
        rows.push(smbus_row(shown, &diagnosis));
    }
    if shown.reachable.get() && controllers.is_empty() {
        let none = row("未偵測到燈光裝置", "連接燈條或控制器後，請按「重新掃描」");
        let go = button("重新掃描");
        go.connect_clicked(glib::clone!(
            #[weak]
            shown,
            move |_| restart(&shown, true)
        ));
        none.add_suffix(&go);
        rows.push(none);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(name: &str) -> Mode {
        Mode {
            name: name.into(),
            value: 0,
            flags: 0,
            speed_min: 0,
            speed_max: 0,
            brightness_min: 0,
            brightness_max: 0,
            colors_min: 0,
            colors_max: 0,
            speed: 0,
            brightness: 0,
            direction: 0,
            color_mode: 0,
            colors: Vec::new(),
        }
    }

    #[test]
    fn effects_are_found_by_what_controllers_call_them() {
        let controller = Controller {
            index: 0,
            kind: sdk::MOTHERBOARD,
            name: "Board".into(),
            vendor: String::new(),
            location: String::new(),
            serial: String::new(),
            active: 0,
            modes: ["Direct", "Spectrum Cycle", "Rainbow", "Off"].map(mode).to_vec(),
            zones: Vec::new(),
            colors: Vec::new(),
        };
        assert_eq!(effect_mode(&controller, STATIC), Some(0));
        assert_eq!(effect_mode(&controller, 1), None);
        assert_eq!(effect_mode(&controller, 2), Some(2));
        assert_eq!(effect_mode(&controller, 3), Some(1));
        let mut lights = Lights { effect: 2, ..Lights::default() };
        lights.take_from(&[controller.clone()]);
        assert_eq!(lights.effect, STATIC);
        assert!(!lights.on, "dark lights in the direct mode are off");
        let lit = Controller { colors: vec![[0; 3], [9, 8, 7]], ..controller };
        lights.take_from(&[lit]);
        assert!(lights.on);
        assert_eq!(lights.color, [9, 8, 7]);
    }

    #[test]
    fn ranges_run_either_way() {
        assert_eq!(between(0, 255, 0.5), 128);
        assert_eq!(between(4, 0, 0.25), 3);
        assert_eq!(dimmed([10, 200, 30], 0.5), [5, 100, 15]);
    }

    /// Against a server with OpenRGB's debug devices, which have only their direct mode: a still
    /// color reaches the devices that follow and leaves memory as it was, dimmed by the brightness,
    /// and turning the lights off darkens them.
    #[test]
    #[ignore = "needs an OpenRGB server on this computer"]
    fn sets_the_lights_through_a_server() {
        let read = || {
            std::thread::sleep(Duration::from_millis(300));
            Sdk::connect().unwrap().controllers().unwrap()
        };
        let before = read();
        let mut lights = Lights { effect: STATIC, color: [10, 200, 30], brightness: 0.5, ..Lights::default() };
        for (on, color) in [(true, [5, 100, 15]), (false, [0, 0, 0])] {
            lights.on = on;
            assert_eq!(apply(&lights).unwrap(), Vec::<String>::new());
            for (old, new) in before.iter().zip(read()) {
                if lights.follows(&new) {
                    assert!(new.colors.iter().all(|lit| *lit == color), "{}: {:?}", new.name, new.colors);
                } else {
                    assert_eq!(old.colors, new.colors, "{}", new.name);
                }
            }
        }
        // A profile keeps the lights as they are, and loading it brings them back.
        let mut sdk = Sdk::connect().unwrap();
        sdk.save_profile("測試").unwrap();
        lights.on = true;
        apply(&lights).unwrap();
        Sdk::connect().unwrap().load_profile("測試").unwrap();
        let loaded = read();
        assert!(loaded.iter().filter(|controller| lights.follows(controller)).all(|controller| controller.colors.iter().all(|lit| *lit == [0, 0, 0])));
        let mut sdk = Sdk::connect().unwrap();
        assert!(sdk.profiles().unwrap().contains(&"測試".to_string()));
        sdk.delete_profile("測試").unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(!Sdk::connect().unwrap().profiles().unwrap().contains(&"測試".to_string()));
    }
}

/// For a board whose firmware keeps its SMBus from Linux: the boot argument that opens it, added
/// for GRUB in a file of its own, so that it is taken out as simply.
fn smbus_row(shown: &Rc<Page>, diagnosis: &Diagnosis) -> adw::ActionRow {
    let (subtitle, label) = match (diagnosis.lax_added, diagnosis.lax_booted) {
        (false, _) => (format!("部分主機板的韌體會鎖定 SMBus，需加入開機參數 {LAX} 才能偵測"), "加入⋯"),
        (true, false) => ("已加入開機參數，將於重新開機後生效".to_string(), "移除"),
        (true, true) => ("已加入開機參數，但仍未偵測到。OpenRGB 可能尚未支援此主機板".to_string(), "移除"),
    };
    let row = adw::ActionRow::builder().title("未偵測到主機板燈光").subtitle(subtitle).build();
    let go = gtk::Button::builder().label(label).valign(gtk::Align::Center).build();
    let adding = !diagnosis.lax_added;
    go.connect_clicked(glib::clone!(
        #[weak]
        shown,
        move |go| {
            let script = if adding {
                format!(
                    "mkdir -p /etc/default/grub.d && printf '%s\\n' 'GRUB_CMDLINE_LINUX_DEFAULT=\"$GRUB_CMDLINE_LINUX_DEFAULT {LAX}\"' > {LAX_FILE} && update-grub"
                )
            } else {
                format!("rm -f {LAX_FILE} && update-grub")
            };
            let shown = shown.clone();
            let run_it = move || {
                as_root(
                    if adding { "加入開機參數" } else { "移除開機參數" },
                    &["sh", "-c", &script],
                    None,
                    move |worked| {
                        if !worked {
                            alert::notice(&shown.summary, "無法變更開機參數", None);
                        }
                        reload(&shown);
                    },
                )
            };
            if adding {
                alert::confirm(
                    go,
                    "加入開機參數？",
                    Some(&format!("將在開機參數中加入 {LAX}，讓 Linux 能存取主機板的 SMBus。此操作需要管理員密碼，並於重新開機後生效；之後可隨時在此移除。")),
                    "加入",
                    run_it,
                );
            } else {
                run_it();
            }
        }
    ));
    row.add_suffix(&go);
    row
}
