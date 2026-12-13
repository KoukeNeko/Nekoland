//! 燈光: the lights of the boards, memory, graphics cards, fans, strips and keyboards, through
//! OpenRGB's server, which knows most makers' controllers. One effect is set on every device
//! that follows: one the controllers run in their own modes, which goes on without Nekoland, or
//! one Nekoland draws light by light from the desktop, which the compositor runs. A device can
//! be left out, and memory is until asked for, as writing to the wrong address of some modules
//! harms them. Where the devices are in the case is laid out here, for what the drawn effects
//! draw across them; cues over the effect, what the lights do as the computer locks and sleeps,
//! and the rules that switch profiles are set here and kept in lighting.toml, which the
//! compositor reads. Without the server, or the I²C and SMBus access boards need, the page says
//! what is missing and puts it right.

use super::*;
use std::io;
use std::time::{Duration, Instant};

use common::lighting::{engine, sdk};

use engine::{Inputs, Lights, Place, Rule, EFFECTS, KEPT};
use sdk::{Controller, Mode, Rgb, Sdk};

/// The server's unit, written whole with Nekoland's arguments: it listens on this computer only,
/// where OpenRGB's default is every network the computer is on.
const UNIT: &str = "openrgb.service";
/// OpenRGB as the system packages it, which lags behind the boards OpenRGB knows.
const OPENRGB: &str = "/usr/bin/openrgb";
/// OpenRGB from Flathub, which Market updates with the other applications.
const FLATPAK_APP: &str = "org.openrgb.OpenRGB";
/// What runs Flathub's OpenRGB. Its sandbox is in a scope of its own, which stopping the unit
/// leaves running unless it dies with `flatpak`; the documents portal is not always there, and
/// OpenRGB needs none.
const FLATPAK_RUN: [&str; 6] =
    ["/usr/bin/flatpak", "run", "--die-with-parent", "--no-documents-portal", "--command=openrgb", FLATPAK_APP];
/// The udev rules that give the session the devices; Flathub's OpenRGB writes them, as it cannot
/// install them itself.
const RULES: &str = "/etc/udev/rules.d/60-openrgb.rules";
const SERVER_ARGS: [&str; 5] = ["--server", "--server-host", "127.0.0.1", "--profile", KEPT];
/// What makes the board's SMBus readable where its firmware keeps it, added for GRUB to boot with.
const LAX: &str = "acpi_enforce_resources=lax";
const LAX_FILE: &str = "/etc/default/grub.d/nekoland-lighting.cfg";
/// The length a strip is given that its controller cannot measure, as on most boards' addressable
/// headers: about three fans' worth. The lights past a shorter strip's end are sent nowhere.
const UNSIZED_LEDS: u32 = 60;
/// How long the server is waited for after it is started, as it looks for devices first.
const START_WAIT: Duration = Duration::from_secs(20);
/// The most lights of a device the preview draws.
const PREVIEW_LIGHTS: usize = 40;
const PREVIEW_EVERY: Duration = Duration::from_millis(33);
const SPEEDS: [&str; 5] = ["很慢", "慢", "中", "快", "很快"];
/// The other programs that set lights, which would undo what Nekoland sets: the name a process
/// goes by, what it is called here, and the system's unit it runs as, if it does.
const RIVALS: [(&str, &str, Option<&str>); 5] = [
    ("ckb-next", "ckb-next", None),
    ("ckb-next-daemon", "ckb-next", Some("ckb-next-daemon.service")),
    // Names are cut to 15 letters in /proc.
    ("polychromatic-t", "Polychromatic", None),
    ("asusd", "asusctl", Some("asusd.service")),
    ("openrgb", "OpenRGB 視窗", None),
];

/// What stands in the way of the lights, looked for on this computer.
#[derive(Default)]
struct Diagnosis {
    service: Option<Service>,
    i2c: bool,
    grub: bool,
    /// The boot argument has been added, and booted with.
    lax_added: bool,
    lax_booted: bool,
    /// Other programs setting the lights: which of `RIVALS`, and their processes.
    rivals: Vec<(usize, Vec<u32>)>,
}

fn diagnose() -> Diagnosis {
    let i2c = std::fs::read_dir("/dev").is_ok_and(|dir| {
        dir.flatten()
            .any(|entry| entry.file_name().to_string_lossy().starts_with("i2c-"))
    });
    Diagnosis {
        service: installed_service(),
        i2c,
        grub: Path::new("/etc/default/grub").exists(),
        lax_added: Path::new(LAX_FILE).exists(),
        lax_booted: std::fs::read_to_string("/proc/cmdline").is_ok_and(|line| line.contains(LAX)),
        rivals: rivals(),
    }
}

/// The OpenRGB installed: its version, and whether it is Flathub's.
#[derive(Clone)]
struct Service {
    version: String,
    flatpak: bool,
}

fn installed_service() -> Option<Service> {
    if let Some(version) = output("flatpak", &["list", "--app", "--columns=application,version"]).as_deref().and_then(listed_version) {
        return Some(Service { version, flatpak: true });
    }
    Path::new(OPENRGB).exists().then(|| Service {
        version: output("dpkg-query", &["-W", "-f=${Version}", "openrgb"]).map(|version| package_version(&version)).unwrap_or_default(),
        flatpak: false,
    })
}

/// OpenRGB's version in what `flatpak` lists as application and version, a tab apart.
fn listed_version(listed: &str) -> Option<String> {
    listed.lines().find_map(|line| Some(line.strip_prefix(FLATPAK_APP)?.strip_prefix('\t')?.trim().to_string()))
}

/// A package's version as people know it: "0.9" of "0.9+git20251009+ds-1".
fn package_version(version: &str) -> String {
    version.trim().split(['+', '~', '-']).next().unwrap_or_default().to_string()
}

/// The newer OpenRGB Flathub has than `service`, asked of the network; empty where Flathub names
/// no version.
fn newer_service(service: &Service) -> Option<String> {
    if service.flatpak {
        return output("flatpak", &["remote-ls", "--updates", "--app", "--columns=application,version"]).as_deref().and_then(listed_version);
    }
    let info = output("env", &["LC_ALL=C", "flatpak", "remote-info", "--system", "flathub", FLATPAK_APP])?;
    let version = info.lines().find_map(|line| line.trim().strip_prefix("Version:"))?.trim().to_string();
    (version != service.version).then_some(version)
}

fn rivals() -> Vec<(usize, Vec<u32>)> {
    let mut found: Vec<(usize, Vec<u32>)> = Vec::new();
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return found;
    };
    for entry in processes.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else {
            continue;
        };
        let comm = std::fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
        let Some(at) = RIVALS.iter().position(|(process, ..)| *process == comm.trim()) else {
            continue;
        };
        // OpenRGB's server is the one Nekoland talks to; its window is another matter.
        if RIVALS[at].0 == "openrgb" {
            let cmdline = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
            if String::from_utf8_lossy(&cmdline).contains("--server") {
                continue;
            }
        }
        match found.iter_mut().find(|(kept, _)| RIVALS[*kept].1 == RIVALS[at].1) {
            Some((_, pids)) => pids.push(pid),
            None => found.push((at, vec![pid])),
        }
    }
    found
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
    let program: &[&str] = if installed_service().is_some_and(|service| service.flatpak) { &FLATPAK_RUN } else { &[OPENRGB] };
    if has_user_systemd() {
        let units = glib::user_config_dir().join("systemd/user");
        // Whole rather than a drop-in over the packaged unit, which goes with the package as
        // Flathub's OpenRGB replaces it.
        let unit = format!(
            "[Unit]\nDescription=OpenRGB SDK Server\nAfter=network.target\n\n[Service]\nExecStart={} {}\nRestart=always\n\n[Install]\nWantedBy=default.target\n",
            program.join(" "),
            SERVER_ARGS.join(" ")
        );
        let path = units.join(UNIT);
        if let Err(err) = std::fs::create_dir_all(&units).and_then(|_| std::fs::write(&path, unit)) {
            eprintln!("燈光: {}: {err}", path.display());
        }
        let drop_in = units.join(format!("{UNIT}.d/nekoland.conf"));
        if let Err(err) = std::fs::remove_file(&drop_in) {
            if err.kind() != io::ErrorKind::NotFound {
                eprintln!("燈光: {}: {err}", drop_in.display());
            }
        }
        run("systemctl", &["--user", "daemon-reload"]);
        run("systemctl", &["--user", "enable", UNIT]);
        run("systemctl", &["--user", if again { "restart" } else { "start" }, UNIT]);
    } else {
        if again {
            run("pkill", &["-x", "openrgb"]);
            std::thread::sleep(Duration::from_secs(1));
        }
        if let Err(err) = Command::new(program[0]).args(&program[1..]).args(SERVER_ARGS).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
            eprintln!("燈光: {}: {err}", program[0]);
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

/// Sets what `lights` says on every device that follows, and keeps it for the server to load as
/// it starts. The devices that cannot show the effect are named.
fn apply(lights: &Lights) -> io::Result<Vec<String>> {
    let mut sdk = Sdk::connect()?;
    let controllers = sdk.controllers()?;
    engine::apply(&mut sdk, &controllers, lights, &lights.look, true)
}

/// Tells the compositor lighting.toml changed: it draws the effects Nekoland runs, and the cues,
/// rules and the rest.
fn tell_compositor() {
    output("nekoland", &["msg", "lighting"]);
}

/// The accent GTK's applications are given.
fn accent() -> Rgb {
    engine::accent_named(&output("gsettings", &["get", "org.gnome.desktop.interface", "accent-color"]).unwrap_or_default())
}

/// The color the desktop's picture is mostly, as the wallpaper's effect takes it.
fn wallpaper_color() -> Option<Rgb> {
    let config = std::fs::read_to_string(glib::user_config_dir().join("nekoland/config.toml")).ok()?;
    let path = config.parse::<toml::Table>().ok()?.get("wallpaper")?.as_str()?.to_string();
    let picture = gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(path, 48, 48, true).ok()?;
    let size = (picture.width() as usize, picture.height() as usize);
    engine::main_color(&picture.read_pixel_bytes(), size, picture.rowstride() as usize, picture.n_channels() as usize)
}

/// A point picked on the screen, and its color there.
fn pick_from_screen() -> Option<Rgb> {
    let point = Command::new("slurp").arg("-p").output().ok().filter(|out| out.status.success())?;
    let region = String::from_utf8(point.stdout).ok()?;
    let shot = Command::new("grim").args(["-g", region.trim(), "-t", "ppm", "-"]).output().ok().filter(|out| out.status.success())?;
    let pixel = shot.stdout.get(shot.stdout.len().checked_sub(3)?..)?;
    Some([pixel[0], pixel[1], pixel[2]])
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
    /// The newer OpenRGB Flathub has, and whether it is being installed.
    newer: RefCell<Option<String>>,
    updating: Cell<bool>,
    since: Instant,
    accent: Cell<Rgb>,
    wallpaper: Cell<Rgb>,
    title: gtk::Label,
    about: gtk::Label,
    note: gtk::Label,
    switch: gtk::Switch,
    stage: gtk::DrawingArea,
    problems: adw::PreferencesGroup,
    summary: adw::PreferencesGroup,
    profiles_group: adw::PreferencesGroup,
    effects: adw::PreferencesGroup,
    adjust: adw::PreferencesGroup,
    cues: adw::PreferencesGroup,
    devices: adw::PreferencesGroup,
    power: adw::PreferencesGroup,
    /// What `fill` put into the groups above, taken out as it fills them again.
    filled: RefCell<Vec<(adw::PreferencesGroup, gtk::Widget)>>,
    chips: RefCell<Vec<(String, gtk::ToggleButton)>>,
    monitor: RefCell<Option<gio::FileMonitor>>,
}

pub(crate) fn lighting_page() -> adw::PreferencesPage {
    load_css();
    let page = adw::PreferencesPage::new();
    let (lights, kept) = Lights::load();
    let title = gtk::Label::builder().xalign(0.0).css_classes(["title-3"]).build();
    let about = gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["dim-label"]).build();
    let note = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["dim-label", "caption"]).visible(false).build();
    let switch = gtk::Switch::builder().valign(gtk::Align::Center).tooltip_text("燈光").build();
    let stage = gtk::DrawingArea::builder().content_height(200).hexpand(true).build();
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
        newer: RefCell::default(),
        updating: Cell::new(false),
        since: Instant::now(),
        accent: Cell::new(accent()),
        wallpaper: Cell::new(wallpaper_color().unwrap_or([180, 120, 160])),
        title,
        about,
        note,
        switch,
        stage,
        problems: group("需要注意"),
        summary: group(""),
        profiles_group: group("設定檔"),
        effects: group("效果"),
        adjust: group("調整"),
        cues: group("提示燈"),
        devices: group("裝置"),
        power: group("電源與時間"),
        filled: RefCell::default(),
        chips: RefCell::default(),
        monitor: RefCell::default(),
    });
    summary_card(&shown);
    fixed_rows(&shown);

    for group in [
        &shown.problems,
        &shown.summary,
        &shown.profiles_group,
        &shown.effects,
        &shown.adjust,
        &shown.cues,
        &shown.devices,
        &shown.power,
    ] {
        page.add(group);
    }
    shown.problems.set_visible(false);
    // The page holds what it shows for as long as it is kept, as 裝置管理員 does.
    page.connect_map(glib::clone!(
        #[strong]
        shown,
        move |_| {
            reload(&shown);
            look_for_update(&shown);
        }
    ));
    // The control center changes it too; what this page saved itself reads back the same.
    if let Ok(monitor) = gio::File::for_path(engine::path()).monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) {
        monitor.connect_changed(glib::clone!(
            #[weak]
            shown,
            move |_, _, _, _| {
                let (fresh, kept) = Lights::load();
                if kept && *shown.lights.borrow() != fresh {
                    shown.lights.replace(fresh);
                    fill(&shown);
                }
            }
        ));
        shown.monitor.replace(Some(monitor));
    }
    fill(&shown);
    page
}

/// Adds the page's styles to the display.
fn load_css() {
    let css = gtk::CssProvider::new();
    // An effect's tile holds its picture at its padding; a light's button its colour's 16px
    // in its 22px.
    const EFFECT_PADDING: i32 = 8;
    css.load_from_string(&format!(
        ".nk-lights {{ padding: 14px; }}
         .nk-effect {{ padding: {EFFECT_PADDING}px; border-radius: {effect}px; }}
         .nk-effect:checked {{ box-shadow: inset 0 0 0 2px @window_fg_color; }}
         .nk-swatch {{ min-width: 24px; min-height: 24px; padding: 0; border-radius: 12px; }}
         .nk-led {{ min-width: 22px; min-height: 22px; padding: 0; border-radius: {led}px; }}
         .nk-caption {{ margin-top: 4px; }}",
        effect = crate::radius::around(crate::radius::INNER, EFFECT_PADDING),
        led = crate::radius::around(crate::radius::INNER, (22 - 16) / 2),
    ));
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
}

/// The card at the top: the title, the switch and the moving preview of the lights.
fn summary_card(shown: &Rc<Page>) {
    let words = column(2, &[shown.title.upcast_ref(), shown.about.upcast_ref()]);
    words.set_hexpand(true);
    let arrange = gtk::Button::builder().label("編輯配置").valign(gtk::Align::Center).build();
    arrange.connect_clicked(glib::clone!(
        #[weak]
        shown,
        move |button| open_page(button, "編輯配置", &layout_page(&shown))
    ));
    let top = line(12, &[words.upcast_ref(), arrange.upcast_ref(), shown.switch.upcast_ref()]);
    let card = column(14, &[top.upcast_ref(), shown.stage.upcast_ref(), shown.note.upcast_ref()]);
    card.set_css_classes(&["card", "nk-lights"]);
    shown.summary.add(&card);

    let weak = Rc::downgrade(shown);
    shown.stage.set_draw_func(move |_, cr, width, height| {
        if let Some(shown) = weak.upgrade() {
            draw_stage(cr, (f64::from(width), f64::from(height)), &shown, None);
        }
    });
    shown.switch.connect_state_set(glib::clone!(
        #[weak]
        shown,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, on| {
            if shown.lights.borrow().look.on != on {
                change(&shown, |lights| lights.look.on = on);
                fill(&shown);
            }
            glib::Propagation::Proceed
        }
    ));
    // The preview moves as the effect does, while it is shown.
    let last = Cell::new(Instant::now());
    shown.stage.add_tick_callback(move |stage, _| {
        if last.get().elapsed() >= PREVIEW_EVERY {
            last.set(Instant::now());
            stage.queue_draw();
        }
        glib::ControlFlow::Continue
    });
}

/// What the groups always hold, whatever `fill` puts in them: the buttons in their headers, the
/// cues and the power rows.
fn fixed_rows(shown: &Rc<Page>) {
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
        .css_classes(["flat"])
        .label("重新掃描")
        .valign(gtk::Align::Center)
        .build();
    rescan.connect_clicked(glib::clone!(
        #[weak]
        shown,
        move |_| restart(&shown, true)
    ));
    shown.devices.set_header_suffix(Some(&rescan));
    shown.cues.set_description(Some("疊加在目前的效果上，結束後恢復原本的燈光"));
    for row in cue_rows(shown) {
        shown.cues.add(&row);
    }
    for row in power_rows(shown) {
        shown.power.add(&row);
    }
}

/// Opens `page` one level down under `title`, from `from`, as a subpage row does.
fn open_page(from: &impl IsA<gtk::Widget>, title: &str, page: &impl IsA<gtk::Widget>) {
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.set_content(Some(page));
    let subpage = adw::NavigationPage::builder().title(title).child(&view).build();
    if let Some(navigation) = from.ancestor(adw::NavigationView::static_type()).and_downcast::<adw::NavigationView>() {
        navigation.push(&subpage);
    }
}

/// Changes what the lights show, keeps it and sets it on the devices; it is no longer the
/// profile it was.
fn change(shown: &Rc<Page>, how: impl FnOnce(&mut Lights)) {
    retune(shown, |lights| {
        how(lights);
        lights.profile = None;
    });
}

/// Changes how the devices are set, as which follow and how they are tuned, keeps it and sets
/// it on them.
fn retune(shown: &Rc<Page>, how: impl FnOnce(&mut Lights)) {
    save(shown, how);
    shown.kept.set(true);
    show_card(shown);
    mark_profile(shown);
    push(shown);
}

/// Changes what the compositor alone acts on, as the cues and the layout, and keeps it.
fn keep(shown: &Rc<Page>, how: impl FnOnce(&mut Lights)) {
    save(shown, how);
    tell_compositor();
}

fn save(shown: &Rc<Page>, how: impl FnOnce(&mut Lights)) {
    let mut lights = shown.lights.borrow_mut();
    how(&mut lights);
    if let Err(err) = lights.save() {
        eprintln!("燈光: {}: {err}", engine::path().display());
    }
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
                tell_compositor();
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
    // The control center may have changed it.
    if let (fresh, true) = Lights::load() {
        shown.lights.replace(fresh);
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
                        .filter(|controller| {
                            lights.follows(controller) && lights.look.on && engine::effect_mode(controller, lights.look.effect).is_none()
                        })
                        .map(|controller| controller.name.clone())
                        .collect()
                };
                shown.unable.replace(unable);
                size_strips(&shown, &controllers);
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
        tell_compositor();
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
    shown.title.set_label(if lights.look.on { EFFECTS[lights.look.effect].label } else { "燈光已關閉" });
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
    if shown.switch.is_active() != lights.look.on {
        shown.switch.set_active(lights.look.on);
    }
}

fn mark_profile(shown: &Page) {
    let current = shown.lights.borrow().profile.clone();
    for (name, chip) in shown.chips.borrow().iter() {
        chip.set_active(current.as_ref() == Some(name));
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
    for group in [&shown.summary, &shown.profiles_group, &shown.effects, &shown.adjust, &shown.cues, &shown.devices, &shown.power] {
        group.set_visible(working);
    }

    if working {
        filled.push((shown.profiles_group.clone(), profile_chips(shown).upcast()));
        filled.push((shown.profiles_group.clone(), rules_row(shown).upcast()));
        for block in effect_blocks(shown, &controllers) {
            filled.push((shown.effects.clone(), block));
        }
        for row in adjust_rows(shown, &controllers) {
            filled.push((shown.adjust.clone(), row));
        }
        for controller in &controllers {
            filled.push((shown.devices.clone(), device_row(shown, controller).upcast()));
        }
        if let Some(service) = &shown.diagnosis.borrow().service {
            filled.push((shown.devices.clone(), service_row(shown, service, false).upcast()));
        }
    }
    for (group, widget) in &filled {
        group.add(widget);
    }
    shown.filled.replace(filled);
    show_card(shown);
    mark_profile(shown);
}

/// What the preview draws the effects from, made up: the screen's edges warm on one side and cool
/// on the other, music, the processor's heat and load, and a key pressed now and then.
fn preview_inputs(shown: &Page, keyboard: (f64, f64)) -> Inputs {
    let t = shown.since.elapsed().as_secs_f64();
    let wave = |pace: f64| 0.5 + 0.5 * (t * pace).sin();
    let side = |from: f64| (0..8).map(|at| engine::hue(from + at as f64 * 0.02 + t * 0.02)).collect::<Vec<_>>();
    let edges = engine::Edges { top: side(0.05), bottom: side(0.6), left: side(0.0), right: side(0.62) };
    let every = 0.9;
    let ripples = (0..2).map(|back| (t % every + back as f64 * every, keyboard)).collect();
    Inputs {
        t,
        accent: shown.accent.get(),
        wallpaper: shown.wallpaper.get(),
        edges,
        level: (wave(5.3) * (0.6 + 0.4 * wave(1.3))).min(1.0),
        heat: 0.2 + 0.7 * wave(0.4),
        load: 0.25 + 0.6 * wave(0.8),
        ripples,
    }
}

/// The case and the devices in it where they were put, their lights lit as the effect lights
/// them; `selected` is outlined, for the layout's editor.
fn draw_stage(cr: &gtk::cairo::Context, (width, height): (f64, f64), shown: &Page, selected: Option<usize>) {
    let lights = shown.lights.borrow();
    let controllers = shown.controllers.borrow();
    let editing = selected.is_some() || !shown.stage.is_mapped();
    let inset = 14.0;
    let (fx, fy, fw, fh) = (inset, inset, width - inset * 2.0, height - inset * 2.0);
    rounded(cr, (fx - 6.0, fy - 6.0, fw + 12.0, fh + 12.0), f64::from(crate::radius::WELL));
    cr.set_source_rgba(0.5, 0.5, 0.55, 0.12);
    let _ = cr.fill();
    let at = |(x, y): (f64, f64)| (fx + x * fw, fy + y * fh);
    let keyboard = controllers
        .iter()
        .position(|controller| controller.kind == sdk::KEYBOARD)
        .map_or((0.5, 0.5), |index| {
            let place = lights.place(&controllers, index);
            (place.x, place.y)
        });
    let inputs = preview_inputs(shown, keyboard);
    let layout = pangocairo::functions::create_layout(cr);
    layout.set_font_description(Some(&gtk::pango::FontDescription::from_string("Sans 8")));
    for (index, controller) in controllers.iter().enumerate() {
        let follows = lights.follows(controller);
        if !follows && selected.is_none() {
            continue;
        }
        let count = controller.colors.len().max(1);
        let place = lights.place(&controllers, index);
        let spots = engine::spots(&place, count);
        let shown_count = count.min(PREVIEW_LIGHTS);
        let able = engine::effect_mode(controller, lights.look.effect).is_some();
        let (first, last) = (at(spots[0]), at(spots[count - 1]));
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        cr.set_line_width(12.0);
        cr.move_to(first.0, first.1);
        cr.line_to(last.0, last.1);
        if selected == Some(index) {
            cr.set_source_rgba(0.35, 0.6, 1.0, 0.55);
        } else {
            cr.set_source_rgba(0.5, 0.5, 0.55, 0.22);
        }
        let _ = cr.stroke();
        for step in 0..shown_count {
            let light = step * count / shown_count;
            let color = if follows && able {
                engine::shade(&lights.look, &lights, controller, (light, count), spots[light], &inputs)
            } else {
                [70, 70, 76]
            };
            let [r, g, b] = color.map(|part| f64::from(part) / 255.0);
            let (x, y) = at(spots[light]);
            cr.set_source_rgb(r.max(0.12), g.max(0.12), b.max(0.13));
            cr.arc(x, y, 3.2, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        }
        if editing || selected.is_some() {
            layout.set_text(&controller.name);
            let (x, y) = at((place.x, place.y));
            let (text_w, text_h) = layout.pixel_size();
            // Beside a strip standing up, under one lying down.
            if place.turn % 180 == 90 {
                cr.move_to(x + 10.0, y - f64::from(text_h) / 2.0);
            } else {
                cr.move_to(x - f64::from(text_w) / 2.0, y + 9.0);
            }
            cr.set_source_rgba(0.6, 0.6, 0.65, 1.0);
            pangocairo::functions::show_layout(cr, &layout);
        }
    }
}

fn rounded(cr: &gtk::cairo::Context, (x, y, width, height): (f64, f64, f64, f64), corner: f64) {
    use std::f64::consts::{FRAC_PI_2, PI};
    cr.new_sub_path();
    cr.arc(x + width - corner, y + corner, corner, -FRAC_PI_2, 0.0);
    cr.arc(x + width - corner, y + height - corner, corner, 0.0, FRAC_PI_2);
    cr.arc(x + corner, y + height - corner, corner, FRAC_PI_2, PI);
    cr.arc(x + corner, y + corner, corner, PI, 1.5 * PI);
    cr.close_path();
}

/// Where the devices are in the case: dragged there on the picture, or picked and moved with
/// the rows under it, and how each lies.
fn layout_page(shown: &Rc<Page>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let controllers = shown.controllers.borrow().clone();
    let selected: Rc<Cell<usize>> = Rc::new(Cell::new(0));
    let (picture, area, auto) = layout_picture(shown, &selected);
    page.add(&picture);

    let names: Vec<&str> = controllers.iter().map(|controller| controller.name.as_str()).collect();
    let which = adw::ComboRow::builder().title("裝置").model(&gtk::StringList::new(&names)).build();
    let turn_labels: Vec<&str> = engine::TURNS.iter().map(|(_, label)| *label).collect();
    let lie = adw::ComboRow::builder().title("擺放方式").model(&gtk::StringList::new(&turn_labels)).build();
    let across = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.01);
    let down = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 0.01);
    let position = |title: &str, scale: &gtk::Scale| {
        scale.set_width_request(220);
        scale.set_valign(gtk::Align::Center);
        let row = adw::ActionRow::builder().title(title).build();
        row.add_suffix(scale);
        row
    };
    let device = group("所選裝置");
    device.add(&which);
    device.add(&lie);
    device.add(&position("水平位置", &across));
    device.add(&position("垂直位置", &down));
    page.add(&device);

    // The rows show the device picked, and say where it is as it is moved.
    let syncing = Rc::new(Cell::new(false));
    let show_selected: Rc<dyn Fn(usize)> = {
        let (shown, lie, across, down, syncing, controllers) = (shown.clone(), lie.clone(), across.clone(), down.clone(), syncing.clone(), controllers.clone());
        Rc::new(move |index: usize| {
            if controllers.is_empty() {
                return;
            }
            let place = shown.lights.borrow().place(&controllers, index);
            syncing.set(true);
            lie.set_selected(engine::TURNS.iter().position(|(turn, _)| *turn == place.turn).unwrap_or(0) as u32);
            across.set_value(place.x);
            down.set_value(place.y);
            syncing.set(false);
        })
    };
    show_selected(0);
    let set_place: Rc<dyn Fn(&Rc<Page>, usize, Place)> = {
        let controllers = controllers.clone();
        let area = area.clone();
        Rc::new(move |shown: &Rc<Page>, index: usize, place: Place| {
            let Some(controller) = controllers.get(index) else {
                return;
            };
            let key = controller.key();
            save(shown, |lights| {
                // Every device takes the place it is shown in, once one is moved, so that the
                // others stay where they were.
                for (other, controller) in controllers.iter().enumerate() {
                    let kept = lights.place(&controllers, other);
                    lights.layout.entry(controller.key()).or_insert(kept);
                }
                lights.layout.insert(key, place);
            });
            area.queue_draw();
        })
    };
    which.connect_selected_notify(glib::clone!(
        #[strong]
        selected,
        #[strong]
        show_selected,
        #[weak]
        area,
        move |which| {
            selected.set(which.selected() as usize);
            show_selected(selected.get());
            area.queue_draw();
        }
    ));
    connect_place_rows(shown, &controllers, &selected, &syncing, &set_place, &lie, [&across, &down]);
    drag_to_place(shown, &area, &which, &controllers, &set_place, &show_selected);

    auto.connect_clicked(glib::clone!(
        #[weak]
        shown,
        #[strong]
        selected,
        #[strong]
        show_selected,
        #[weak]
        area,
        move |_| {
            keep(&shown, |lights| lights.layout.clear());
            show_selected(selected.get());
            area.queue_draw();
        }
    ));
    page
}

/// The picture of the case the devices are dragged about on, in its group with the button that
/// lays them out by themselves.
fn layout_picture(shown: &Rc<Page>, selected: &Rc<Cell<usize>>) -> (adw::PreferencesGroup, gtk::DrawingArea, gtk::Button) {
    let area = gtk::DrawingArea::builder().content_height(300).hexpand(true).build();
    let weak = Rc::downgrade(shown);
    let chosen = selected.clone();
    area.set_draw_func(move |_, cr, width, height| {
        if let Some(shown) = weak.upgrade() {
            draw_stage(cr, (f64::from(width), f64::from(height)), &shown, Some(chosen.get()));
        }
    });
    let last = Cell::new(Instant::now());
    area.add_tick_callback(move |area, _| {
        if last.get().elapsed() >= PREVIEW_EVERY {
            last.set(Instant::now());
            area.queue_draw();
        }
        glib::ControlFlow::Continue
    });
    let card = gtk::Box::builder().css_classes(["card"]).build();
    card.append(&area);
    let picture = group("");
    picture.set_description(Some("拖曳裝置到它在機殼裡的位置；波浪、螢幕邊緣與按鍵漣漪會依位置流過整台電腦"));
    let auto = gtk::Button::builder().css_classes(["flat"]).label("自動排列").valign(gtk::Align::Center).build();
    picture.set_header_suffix(Some(&auto));
    picture.add(&card);
    (picture, area, auto)
}

/// Moves or turns the device picked as its rows are changed: how it lies, and where it is across
/// and down.
fn connect_place_rows(
    shown: &Rc<Page>,
    controllers: &[Controller],
    selected: &Rc<Cell<usize>>,
    syncing: &Rc<Cell<bool>>,
    set_place: &Rc<dyn Fn(&Rc<Page>, usize, Place)>,
    lie: &adw::ComboRow,
    [across, down]: [&gtk::Scale; 2],
) {
    let place_of = {
        let controllers = controllers.to_vec();
        move |shown: &Page, index: usize| shown.lights.borrow().place(&controllers, index)
    };
    lie.connect_selected_notify(glib::clone!(
        #[weak]
        shown,
        #[strong]
        selected,
        #[strong]
        syncing,
        #[strong]
        set_place,
        #[strong]
        place_of,
        move |lie| {
            if syncing.get() {
                return;
            }
            let turn = engine::TURNS.get(lie.selected() as usize).map_or(0, |(turn, _)| *turn);
            let place = Place { turn, ..place_of(&shown, selected.get()) };
            set_place(&shown, selected.get(), place);
            tell_compositor();
        }
    ));
    for (scale, horizontal) in [(across, true), (down, false)] {
        scale.connect_value_changed(glib::clone!(
            #[weak]
            shown,
            #[strong]
            selected,
            #[strong]
            syncing,
            #[strong]
            set_place,
            #[strong]
            place_of,
            move |scale| {
                if syncing.get() {
                    return;
                }
                let mut place = place_of(&shown, selected.get());
                if horizontal {
                    place.x = scale.value();
                } else {
                    place.y = scale.value();
                }
                set_place(&shown, selected.get(), place);
            }
        ));
        // Told once the slider is let go, rather than at each step.
        let released = gtk::GestureClick::new();
        released.connect_released(|_, _, _, _| tell_compositor());
        scale.add_controller(released);
    }
}

/// Dragged on the picture: the device nearest where the drag began.
fn drag_to_place(
    shown: &Rc<Page>,
    area: &gtk::DrawingArea,
    which: &adw::ComboRow,
    controllers: &[Controller],
    set_place: &Rc<dyn Fn(&Rc<Page>, usize, Place)>,
    show_selected: &Rc<dyn Fn(usize)>,
) {
    let controllers = controllers.to_vec();
    let drag = gtk::GestureDrag::new();
    let began: Rc<Cell<Option<(usize, Place)>>> = Rc::default();
    drag.connect_drag_begin(glib::clone!(
        #[weak]
        shown,
        #[weak]
        which,
        #[strong]
        began,
        #[strong]
        controllers,
        #[weak]
        area,
        move |_, x, y| {
            let (width, height) = (f64::from(area.width()) - 28.0, f64::from(area.height()) - 28.0);
            let lights = shown.lights.borrow();
            let nearest = controllers
                .iter()
                .enumerate()
                .flat_map(|(index, controller)| {
                    let place = lights.place(&controllers, index);
                    engine::spots(&place, controller.colors.len().max(1)).into_iter().map(move |spot| (index, spot))
                })
                .map(|(index, (sx, sy))| (index, (14.0 + sx * width - x).hypot(14.0 + sy * height - y)))
                .min_by(|a, b| a.1.total_cmp(&b.1));
            let picked = nearest.filter(|(_, distance)| *distance < 24.0).map(|(index, _)| index);
            began.set(picked.map(|index| (index, lights.place(&controllers, index))));
            drop(lights);
            if let Some(index) = picked {
                which.set_selected(index as u32);
            }
        }
    ));
    drag.connect_drag_update(glib::clone!(
        #[weak]
        shown,
        #[strong]
        began,
        #[strong]
        set_place,
        #[strong]
        show_selected,
        #[weak]
        area,
        move |_, dx, dy| {
            let Some((index, from)) = began.get() else {
                return;
            };
            let (width, height) = (f64::from(area.width()) - 28.0, f64::from(area.height()) - 28.0);
            let place = Place {
                x: (from.x + dx / width.max(1.0)).clamp(0.0, 1.0),
                y: (from.y + dy / height.max(1.0)).clamp(0.0, 1.0),
                ..from
            };
            set_place(&shown, index, place);
            show_selected(index);
        }
    ));
    drag.connect_drag_end(|_, _, _| tell_compositor());
    area.add_controller(drag);
}

fn profile_chips(shown: &Rc<Page>) -> gtk::Widget {
    let profiles = shown.profiles.borrow().clone();
    // Rows, both: a group puts its rows before anything else in it.
    if profiles.is_empty() {
        shown.chips.replace(Vec::new());
        return adw::ActionRow::builder()
            .title("尚未建立設定檔")
            .subtitle("按＋儲存目前的燈光設定，之後即可快速套用")
            .build()
            .upcast();
    }
    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .column_spacing(8)
        .row_spacing(8)
        .max_children_per_line(8)
        .margin_top(10)
        .margin_bottom(10)
        .margin_start(10)
        .margin_end(10)
        .build();
    let mut chips = Vec::new();
    for name in profiles {
        let chip = gtk::ToggleButton::with_label(&name);
        chip.connect_clicked(glib::clone!(
            #[weak]
            shown,
            #[strong]
            name,
            move |_| {
                // Keep the current profile selected until the device accepts the change.
                mark_profile(&shown);
                load_profile(&shown, name.clone());
            }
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
        chip.connect_destroy(glib::clone!(
            #[weak]
            popover,
            move |_| popover.unparent()
        ));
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
    gtk::ListBoxRow::builder().child(&flow).activatable(false).selectable(false).build().upcast()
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

/// Runs `job` on the device `key` with the server off the main thread, without reading the
/// page again, for what is shown on a device while it is being set up.
fn on_device(key: String, job: impl FnOnce(&mut Sdk, &Controller) -> io::Result<()> + Send + 'static) {
    glib::spawn_future_local(async move {
        let done = gio::spawn_blocking(move || {
            let mut sdk = Sdk::connect()?;
            let found = sdk.controllers()?.into_iter().find(|controller| controller.key() == key);
            match found {
                Some(controller) => job(&mut sdk, &controller),
                None => Ok(()),
            }
        })
        .await;
        if let Ok(Err(err)) = done {
            eprintln!("燈光: {err}");
        }
    });
}

/// Puts `controller` in the mode it is set light by light in, for colors to be shown on it.
fn by_light(sdk: &mut Sdk, controller: &Controller) -> io::Result<()> {
    match engine::find_mode(controller, &engine::DIRECT) {
        Some(at) => sdk.update_mode(controller.index, at, &controller.modes[at]),
        None => Ok(()),
    }
}

/// Sets `controller` back as `lights` say, after it showed something else for a while.
fn set_back(sdk: &mut Sdk, controller: &Controller, lights: &Lights) -> io::Result<()> {
    if !lights.follows(controller) {
        let mode = &controller.modes[controller.active.min(controller.modes.len().saturating_sub(1))];
        sdk.update_mode(controller.index, controller.active, mode)?;
        return sdk.update_leds(controller.index, &controller.colors);
    }
    if lights.look.on {
        engine::light(sdk, controller, lights, &lights.look)?;
    } else {
        engine::darken(sdk, controller)?;
    }
    Ok(())
}

fn load_profile(shown: &Rc<Page>, name: String) {
    let mut lights = shown.lights.borrow().clone();
    let shown = shown.clone();
    glib::spawn_future_local(async move {
        let done = gio::spawn_blocking(move || {
            let mut sdk = Sdk::connect()?;
            engine::switch_profile(&mut sdk, &mut lights, &name, true)?;
            Ok::<_, io::Error>(lights)
        })
        .await;
        match done {
            Ok(Ok(lights)) => {
                save(&shown, |kept| *kept = lights);
                tell_compositor();
            }
            Ok(Err(err)) => {
                eprintln!("燈光: {err}");
                alert::notice(&shown.summary, "無法套用設定檔", Some("燈光服務未回應。"));
            }
            Err(_) => eprintln!("燈光: the server's job stopped"),
        }
        reload(&shown);
    });
}

fn delete_profile(shown: &Rc<Page>, name: String) {
    let asked = name.clone();
    with_server(shown, "無法刪除設定檔", move |sdk| sdk.delete_profile(&asked), move |shown| {
        keep(shown, |lights| {
            lights.saved.remove(&name);
            if lights.profile.as_ref() == Some(&name) {
                lights.profile = None;
            }
            for rule in &mut lights.rules.list {
                if rule.profile == name {
                    rule.profile.clear();
                }
            }
            if lights.rules.otherwise.as_ref() == Some(&name) {
                lights.rules.otherwise = None;
            }
        });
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
                    keep(shown, |lights| {
                        let look = lights.look.clone();
                        lights.saved.insert(name.clone(), look);
                        lights.profile = Some(name);
                    });
                });
            }
        ),
    );
    entry.set_placeholder_text(Some("例如：遊戲"));
}

/// The row that opens the rules switching profiles by themselves.
fn rules_row(shown: &Rc<Page>) -> adw::ActionRow {
    let weak = Rc::downgrade(shown);
    subpage_row(
        "自動切換",
        move || {
            weak.upgrade().map_or_else(String::new, |shown| {
                let rules = &shown.lights.borrow().rules;
                match (rules.on, rules.list.len()) {
                    (false, _) => "依前景應用程式、時段或全螢幕畫面切換設定檔".into(),
                    (true, 0) => "已開啟，尚未新增規則".into(),
                    (true, count) => format!("已開啟 · {count} 條規則"),
                }
            })
        },
        rules_page(shown),
    )
}

fn rules_page(shown: &Rc<Page>) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    let rules = shown.lights.borrow().rules.clone();
    let profiles = shown.profiles.borrow().clone();

    let on = adw::SwitchRow::builder().title("自動切換設定檔").active(rules.on).build();
    on.connect_active_notify(glib::clone!(
        #[weak]
        shown,
        move |on| {
            let active = on.is_active();
            keep(&shown, |lights| lights.rules.on = active);
        }
    ));
    let first = group("");
    first.add(&on);
    page.add(&first);

    let list = group("規則");
    list.set_description(Some("由上往下比對，套用第一條符合的規則"));
    let add = gtk::Button::builder().css_classes(["flat"]).label("新增規則").valign(gtk::Align::Center).build();
    add.set_sensitive(!profiles.is_empty());
    list.set_header_suffix(Some(&add));
    page.add(&list);
    let rows: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::default();
    let refill: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::default();
    let fill_rules = {
        let (shown, list, rows, refill_handle) = (Rc::downgrade(shown), list, rows, Rc::downgrade(&refill));
        move || {
            let Some(shown) = shown.upgrade() else {
                return;
            };
            for row in rows.take() {
                list.remove(&row);
            }
            let rules = shown.lights.borrow().rules.list.clone();
            if rules.is_empty() {
                let none = adw::ActionRow::builder()
                    .title(if shown.profiles.borrow().is_empty() { "請先建立設定檔" } else { "尚未新增規則" })
                    .build();
                list.add(&none);
                rows.borrow_mut().push(none);
            }
            for (at, rule) in rules.iter().enumerate() {
                let row = rule_row(&shown, rule, at, rules.len(), &refill_handle);
                list.add(&row);
                rows.borrow_mut().push(row);
            }
        }
    };
    fill_rules();
    refill.replace(Some(Box::new(fill_rules)));
    add.connect_clicked(glib::clone!(
        #[weak]
        shown,
        #[strong]
        refill,
        move |add| ask_new_rule(&shown, add, refill.clone())
    ));

    let rest = group("");
    let mut choices = vec!["恢復原本的設定".to_string()];
    choices.extend(profiles.iter().map(|name| format!("設定檔「{name}」")));
    let labels: Vec<&str> = choices.iter().map(String::as_str).collect();
    let current = rules.otherwise.as_ref().and_then(|name| profiles.iter().position(|profile| profile == name)).map_or(0, |at| at + 1);
    let otherwise = adw::ComboRow::builder()
        .title("都不符合時")
        .model(&gtk::StringList::new(&labels))
        .selected(current as u32)
        .build();
    otherwise.connect_selected_notify(glib::clone!(
        #[weak]
        shown,
        move |otherwise| {
            let at = otherwise.selected() as usize;
            let name = at.checked_sub(1).and_then(|at| shown.profiles.borrow().get(at).cloned());
            keep(&shown, |lights| lights.rules.otherwise = name);
        }
    ));
    rest.add(&otherwise);
    let games = adw::SwitchRow::builder()
        .title("讓遊戲接手燈光")
        .subtitle("Steam 遊戲在前景時，Nekoland 不變更燈光，由遊戲自行控制")
        .active(rules.games_own)
        .build();
    games.connect_active_notify(glib::clone!(
        #[weak]
        shown,
        move |games| {
            let active = games.is_active();
            keep(&shown, |lights| lights.rules.games_own = active);
        }
    ));
    rest.add(&games);
    page.add(&rest);
    page
}

/// The row of the rule `at` of `count`, with its menu to move it up or down or delete it, after
/// which the list is filled again by `refill`.
fn rule_row(shown: &Rc<Page>, rule: &Rule, at: usize, count: usize, refill: &std::rc::Weak<RefCell<Option<Box<dyn Fn()>>>>) -> adw::ActionRow {
    let target = if rule.profile.is_empty() { "設定檔已刪除".to_string() } else { format!("切換至「{}」", rule.profile) };
    let row = adw::ActionRow::builder().title(rule.describe()).subtitle(target).build();
    let actions = gio::SimpleActionGroup::new();
    for (name, enabled, how) in [
        ("up", at > 0, -1i32),
        ("down", at + 1 < count, 1),
        ("delete", true, 0),
    ] {
        let action = gio::SimpleAction::new(name, None);
        action.set_enabled(enabled);
        let (shown, refill) = (shown.clone(), refill.clone());
        action.connect_activate(move |_, _| {
            keep(&shown, |lights| {
                let list = &mut lights.rules.list;
                if how == 0 {
                    list.remove(at);
                } else {
                    list.swap(at, (at as i32 + how) as usize);
                }
            });
            if let Some(refill) = refill.upgrade() {
                if let Some(refill) = refill.borrow().as_ref() {
                    refill();
                }
            }
        });
        actions.add_action(&action);
    }
    row.insert_action_group("rule", Some(&actions));
    let menu = gio::Menu::new();
    menu.append(Some("上移"), Some("rule.up"));
    menu.append(Some("下移"), Some("rule.down"));
    menu.append(Some("刪除"), Some("rule.delete"));
    let more = gtk::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .menu_model(&menu)
        .valign(gtk::Align::Center)
        .tooltip_text("更多選項")
        .css_classes(["flat"])
        .build();
    row.add_suffix(&more);
    row
}

/// The kinds of rule, as the dialog names them, with what each is kept as.
const WHENS: [(&str, &str); 4] = [
    ("全螢幕播放時", engine::FULLSCREEN),
    ("特定應用程式在前景時", engine::APPS),
    ("Steam 遊戲在前景時", engine::GAMES),
    ("每天的特定時段", engine::HOURS),
];

fn ask_new_rule(shown: &Rc<Page>, from: &gtk::Button, refill: Rc<RefCell<Option<Box<dyn Fn()>>>>) {
    let profiles = shown.profiles.borrow().clone();
    let whens: Vec<&str> = WHENS.iter().map(|(label, _)| *label).collect();
    let when = gtk::DropDown::from_strings(&whens);
    let mut apps: Vec<(String, String)> = gio::AppInfo::all()
        .into_iter()
        .filter(gio::prelude::AppInfoExt::should_show)
        .filter_map(|app| Some((app.display_name().to_string(), app.id()?.trim_end_matches(".desktop").to_string())))
        .collect();
    apps.sort();
    let app_names: Vec<&str> = apps.iter().map(|(name, _)| name.as_str()).collect();
    let app = gtk::DropDown::from_strings(&app_names);
    app.set_enable_search(true);
    let hour = |value: f64| {
        let spin = gtk::SpinButton::with_range(0.0, 23.0, 1.0);
        spin.set_value(value);
        spin
    };
    let (from_hour, to_hour) = (hour(23.0), hour(7.0));
    let hours = line(8, &[from_hour.upcast_ref(), gtk::Label::new(Some("點到")).upcast_ref(), to_hour.upcast_ref(), gtk::Label::new(Some("點")).upcast_ref()]);
    let profile_names: Vec<&str> = profiles.iter().map(String::as_str).collect();
    let profile = gtk::DropDown::from_strings(&profile_names);
    let caption = |text: &str| gtk::Label::builder().label(text).xalign(0.0).css_classes(["caption", "dim-label", "nk-caption"]).build();
    let app_caption = caption("應用程式");
    let hours_caption = caption("時段");
    let body = column(
        6,
        &[
            caption("條件").upcast_ref(),
            when.upcast_ref(),
            app_caption.upcast_ref(),
            app.upcast_ref(),
            hours_caption.upcast_ref(),
            hours.upcast_ref(),
            caption("切換至設定檔").upcast_ref(),
            profile.upcast_ref(),
        ],
    );
    let show_parts = glib::clone!(
        #[weak]
        app,
        #[weak]
        app_caption,
        #[weak]
        hours,
        #[weak]
        hours_caption,
        move |when: &gtk::DropDown| {
            let kind = WHENS.get(when.selected() as usize).map_or("", |(_, kind)| *kind);
            app.set_visible(kind == engine::APPS);
            app_caption.set_visible(kind == engine::APPS);
            hours.set_visible(kind == engine::HOURS);
            hours_caption.set_visible(kind == engine::HOURS);
        }
    );
    show_parts(&when);
    when.connect_selected_notify(show_parts);

    let dialog = adw::AlertDialog::new(Some("新增規則"), None);
    dialog.set_extra_child(Some(&body));
    dialog.add_responses(&[("cancel", "取消"), ("add", "新增")]);
    dialog.set_response_appearance("add", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("add"));
    dialog.set_close_response("cancel");
    dialog.connect_response(
        None,
        glib::clone!(
            #[weak]
            shown,
            move |_, response| {
                if response != "add" {
                    return;
                }
                let kind = WHENS.get(when.selected() as usize).map_or(engine::FULLSCREEN, |(_, kind)| *kind);
                let rule = Rule {
                    when: kind.to_string(),
                    apps: apps.get(app.selected() as usize).filter(|_| kind == engine::APPS).map(|(_, id)| vec![id.clone()]).unwrap_or_default(),
                    from: from_hour.value() as u16 * 60,
                    to: to_hour.value() as u16 * 60,
                    profile: profiles.get(profile.selected() as usize).cloned().unwrap_or_default(),
                };
                keep(&shown, |lights| lights.rules.list.push(rule));
                if let Some(refill) = refill.borrow().as_ref() {
                    refill();
                }
            }
        ),
    );
    dialog.present(Some(from));
}

fn effect_blocks(shown: &Rc<Page>, controllers: &[Controller]) -> Vec<gtk::Widget> {
    let lights = shown.lights.borrow().clone();
    let followed: Vec<&Controller> = controllers.iter().filter(|controller| lights.follows(controller)).collect();
    let mut first: Option<gtk::ToggleButton> = None;
    let mut blocks = Vec::new();
    for (drawn, caption) in [(false, "由控制器執行 · Nekoland 未執行時仍會持續"), (true, "由 Nekoland 執行 · 隨桌面與系統變化")] {
        let tiles = gtk::Grid::builder()
            .column_homogeneous(true)
            .column_spacing(8)
            .row_spacing(8)
            .build();
        for (column_at, (at, effect)) in (0..).zip(EFFECTS.iter().enumerate().filter(|(_, effect)| effect.drawn == drawn)) {
            let swatch = gtk::DrawingArea::builder().content_height(26).build();
            let weak = Rc::downgrade(shown);
            swatch.set_draw_func(move |_, cr, width, height| {
                if let Some(shown) = weak.upgrade() {
                    draw_swatch(cr, at, &shown, f64::from(width), f64::from(height));
                }
            });
            let label = gtk::Label::builder().label(effect.label).xalign(0.0).build();
            let tile = gtk::ToggleButton::builder()
                .child(&column(8, &[swatch.upcast_ref(), label.upcast_ref()]))
                .active(lights.look.effect == at)
                .css_classes(["nk-effect"])
                .build();
            tile.set_group(first.as_ref());
            first.get_or_insert_with(|| tile.clone());
            let able = followed.iter().any(|controller| engine::effect_mode(controller, at).is_some());
            tile.set_sensitive(able && lights.look.on);
            if !able {
                tile.set_tooltip_text(Some("所有裝置皆不支援此效果"));
            }
            tile.connect_toggled(glib::clone!(
                #[weak]
                shown,
                move |tile| {
                    if tile.is_active() && shown.lights.borrow().look.effect != at {
                        change(&shown, |lights| lights.look.effect = at);
                        glib::idle_add_local_once(move || reload(&shown));
                    }
                }
            ));
            tiles.attach(&tile, column_at % 4, column_at / 4, 1, 1);
        }
        let label = gtk::Label::builder().label(caption).xalign(0.0).css_classes(["caption", "dim-label"]).build();
        let block = column(8, &[label.upcast_ref(), tiles.upcast_ref()]);
        block.set_margin_bottom(if drawn { 0 } else { 12 });
        blocks.push(block.upcast());
    }
    blocks
}

fn draw_swatch(cr: &gtk::cairo::Context, effect: usize, shown: &Page, width: f64, height: f64) {
    let color = shown.lights.borrow().look.color;
    let rgb = |color: Rgb| color.map(|part| f64::from(part) / 255.0);
    let [r, g, b] = rgb(color);
    rounded(cr, (0.0, 0.0, width, height), f64::from(crate::radius::INNER));
    cr.clip();
    let fill = gtk::cairo::LinearGradient::new(0.0, 0.0, width, 0.0);
    let stops = |fill: &gtk::cairo::LinearGradient, colors: &[Rgb]| {
        for (step, color) in colors.iter().enumerate() {
            let [r, g, b] = rgb(*color);
            fill.add_color_stop_rgb(step as f64 / (colors.len().max(2) - 1) as f64, r, g, b);
        }
    };
    let dark = [24, 24, 26];
    match effect {
        0 => stops(&fill, &[color, color]),
        1 => stops(&fill, &[engine::dimmed(color, 0.15), color, engine::dimmed(color, 0.15)]),
        2 => stops(&fill, &(0..=6).map(|step| engine::hue(step as f64 / 6.0)).collect::<Vec<_>>()),
        3 => {
            for (step, hue) in [0.95, 0.55, 0.25].into_iter().enumerate() {
                let [r, g, b] = rgb(engine::hue(hue));
                fill.add_color_stop_rgb(step as f64 / 3.0, r, g, b);
                fill.add_color_stop_rgb((step + 1) as f64 / 3.0, r, g, b);
            }
        }
        engine::ACCENT => stops(&fill, &[[242, 241, 238], shown.accent.get()]),
        engine::WALLPAPER => stops(&fill, &[engine::dimmed(shown.wallpaper.get(), 0.6), shown.wallpaper.get(), [75, 63, 143]]),
        engine::SCREEN => {
            fill.add_color_stop_rgb(0.0, 0.88, 0.44, 0.23);
            fill.add_color_stop_rgb(0.3, 0.09, 0.09, 0.1);
            fill.add_color_stop_rgb(0.7, 0.09, 0.09, 0.1);
            fill.add_color_stop_rgb(1.0, 0.29, 0.44, 0.82);
        }
        engine::HEAT => stops(&fill, &[engine::heat_color(0.0), engine::heat_color(0.33), engine::heat_color(0.66), engine::heat_color(1.0)]),
        engine::LOAD => {
            fill.add_color_stop_rgb(0.0, 0.34, 0.78, 0.52);
            fill.add_color_stop_rgb(0.55, 0.34, 0.78, 0.52);
            fill.add_color_stop_rgb(0.55, 0.16, 0.16, 0.18);
            fill.add_color_stop_rgb(1.0, 0.16, 0.16, 0.18);
        }
        _ => stops(&fill, &[dark, dark]),
    }
    let _ = cr.set_source(&fill);
    let _ = cr.paint();
    match effect {
        engine::MUSIC => {
            cr.set_source_rgb(r, g, b);
            for bar in 0..((width / 9.0) as usize) {
                let tall = height * (0.25 + 0.7 * ((bar as f64 * 1.7).sin() * 0.5 + 0.5));
                cr.rectangle(bar as f64 * 9.0 + 2.0, height - tall, 6.0, tall);
            }
            let _ = cr.fill();
        }
        engine::RIPPLE => {
            cr.set_source_rgb(r, g, b);
            cr.set_line_width(2.0);
            for ring in [4.0, 9.0, 14.0] {
                cr.arc(width * 0.3, height / 2.0, ring, 0.0, std::f64::consts::TAU);
                let _ = cr.stroke();
            }
        }
        engine::CUSTOM => {
            for (bar, color) in (0..((width / 10.0) as usize + 1)).zip([[255, 59, 59], [59, 255, 138], [59, 123, 255]].iter().cycle()) {
                let [r, g, b] = rgb(*color);
                cr.set_source_rgb(r, g, b);
                cr.rectangle(bar as f64 * 10.0, 0.0, 10.0, height);
                let _ = cr.fill();
            }
        }
        _ => {}
    }
}

fn color_row(shown: &Rc<Page>, color: Rgb) -> Vec<gtk::Widget> {
    let [r, g, b] = color.map(|part| f32::from(part) / 255.0);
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
            if shown.lights.borrow().look.color != color {
                change(&shown, |lights| {
                    lights.look.color = color;
                    lights.remember(color);
                });
            }
        }
    ));
    let row = adw::ActionRow::builder().title("顏色").build();
    row.add_suffix(&pick);
    row.set_activatable_widget(Some(&pick));

    // The colors offered at a press: chosen lately, the accent and the wallpaper's.
    let quick = adw::ActionRow::builder().title("快速選色").build();
    let swatches = gtk::Box::builder().spacing(6).valign(gtk::Align::Center).build();
    let mut offered: Vec<(Rgb, String)> = vec![(shown.accent.get(), "強調色".into()), (shown.wallpaper.get(), "桌布主色".into())];
    offered.extend(shown.lights.borrow().recent.iter().map(|color| (*color, format!("#{:02X}{:02X}{:02X}", color[0], color[1], color[2]))));
    for (color, name) in offered {
        let dot = gtk::DrawingArea::builder().content_width(18).content_height(18).build();
        dot.set_draw_func(move |_, cr, width, height| {
            let [r, g, b] = color.map(|part| f64::from(part) / 255.0);
            cr.set_source_rgb(r, g, b);
            cr.arc(f64::from(width) / 2.0, f64::from(height) / 2.0, f64::from(width.min(height)) / 2.0, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
        });
        let button = gtk::Button::builder().child(&dot).tooltip_text(&name).css_classes(["flat", "nk-swatch"]).build();
        button.update_property(&[gtk::accessible::Property::Label(&name)]);
        button.connect_clicked(glib::clone!(
            #[weak]
            pick,
            move |_| {
                let [r, g, b] = color.map(|part| f32::from(part) / 255.0);
                pick.set_rgba(&gdk::RGBA::new(r, g, b, 1.0));
            }
        ));
        swatches.append(&button);
    }
    let eyedropper = gtk::Button::builder()
        .icon_name("color-select-symbolic")
        .tooltip_text("從螢幕取色")
        .css_classes(["flat"])
        .valign(gtk::Align::Center)
        .build();
    eyedropper.connect_clicked(glib::clone!(
        #[weak]
        pick,
        move |_| {
            glib::spawn_future_local(async move {
                if let Ok(Some(color)) = gio::spawn_blocking(pick_from_screen).await {
                    let [r, g, b] = color.map(|part| f32::from(part) / 255.0);
                    pick.set_rgba(&gdk::RGBA::new(r, g, b, 1.0));
                }
            });
        }
    ));
    swatches.append(&eyedropper);
    quick.add_suffix(&swatches);
    vec![row.upcast(), quick.upcast()]
}

fn adjust_rows(shown: &Rc<Page>, controllers: &[Controller]) -> Vec<gtk::Widget> {
    let lights = shown.lights.borrow().clone();
    let look = &lights.look;
    let effect = &EFFECTS[look.effect];
    let modes: Vec<&Mode> = controllers
        .iter()
        .filter(|controller| lights.follows(controller))
        .filter_map(|controller| engine::effect_mode(controller, look.effect).map(|at| &controller.modes[at]))
        .collect();
    let any = |flag: u32| !effect.drawn && modes.iter().any(|mode| mode.flags & flag != 0);
    let mut rows: Vec<gtk::Widget> = Vec::new();

    if effect.colored {
        rows.extend(color_row(shown, look.color));
    }
    let brightness = scale_row("亮度", look.brightness, (0.0, 1.0, 0.05), percent, glib::clone!(
        #[weak]
        shown,
        move |value| change(&shown, |lights| lights.look.brightness = value)
    ));
    rows.push(brightness.upcast());
    if any(sdk::HAS_SPEED) || look.effect == engine::RIPPLE {
        let speed = scale_row("速度", look.speed, (0.0, 1.0, 0.25), |value| SPEEDS[(value * 4.0).round() as usize].to_string(), glib::clone!(
            #[weak]
            shown,
            move |value| change(&shown, |lights| lights.look.speed = value)
        ));
        rows.push(speed.upcast());
    }
    // The ways the controllers in use can run it.
    let ways: Vec<usize> = [(sdk::HAS_DIRECTION_LR, [0, 1]), (sdk::HAS_DIRECTION_UD, [2, 3])]
        .into_iter()
        .filter(|(flag, _)| any(*flag))
        .flat_map(|(_, ways)| ways)
        .collect();
    if !ways.is_empty() {
        let labels: Vec<&str> = ways.iter().map(|way| engine::DIRECTIONS[*way]).collect();
        let at = ways.iter().position(|way| *way == look.direction).unwrap_or(0);
        let way = segmented(&labels, at as u32);
        way.set_valign(gtk::Align::Center);
        way.connect_notify_local(
            Some("active"),
            glib::clone!(
                #[weak]
                shown,
                move |way, _| {
                    let chosen = ways.get(way.property::<u32>("active") as usize).copied().unwrap_or(0);
                    if shown.lights.borrow().look.direction != chosen {
                        change(&shown, |lights| lights.look.direction = chosen);
                    }
                }
            ),
        );
        let row = adw::ActionRow::builder().title("方向").build();
        row.add_suffix(&way);
        rows.push(row.upcast());
    }
    if look.effect == engine::SCREEN {
        rows.extend(screen_rows(shown, &lights));
    }
    if look.effect == engine::CUSTOM {
        let row = adw::ActionRow::builder()
            .title("每顆 LED 的顏色")
            .subtitle("請在下方各裝置的頁面中設定")
            .build();
        rows.push(row.upcast());
    }
    for row in &rows {
        row.set_sensitive(look.on);
    }
    rows
}

fn screen_rows(shown: &Rc<Page>, lights: &Lights) -> Vec<gtk::Widget> {
    let mut rows: Vec<gtk::Widget> = Vec::new();
    let mut outputs = Vec::new();
    if let Some(display) = gdk::Display::default() {
        let monitors = display.monitors();
        for at in 0..monitors.n_items() {
            if let Some(monitor) = monitors.item(at).and_downcast::<gdk::Monitor>() {
                if let Some(connector) = monitor.connector() {
                    let name = match monitor.model() {
                        Some(model) => format!("{connector} · {model}"),
                        None => connector.to_string(),
                    };
                    outputs.push((connector.to_string(), name));
                }
            }
        }
    }
    let mut labels = vec!["主要螢幕".to_string()];
    labels.extend(outputs.iter().map(|(_, name)| name.clone()));
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let current = lights.screen.output.as_ref().and_then(|output| outputs.iter().position(|(connector, _)| connector == output)).map_or(0, |at| at + 1);
    let which = adw::ComboRow::builder().title("取樣螢幕").model(&gtk::StringList::new(&labels)).selected(current as u32).build();
    which.connect_selected_notify(glib::clone!(
        #[weak]
        shown,
        move |which| {
            let output = (which.selected() as usize).checked_sub(1).and_then(|at| outputs.get(at)).map(|(connector, _)| connector.clone());
            keep(&shown, |lights| lights.screen.output = output);
        }
    ));
    rows.push(which.upcast());

    let mapping = segmented(&["依配置位置", "整個畫面平均"], u32::from(lights.screen.whole));
    mapping.set_valign(gtk::Align::Center);
    mapping.connect_notify_local(
        Some("active"),
        glib::clone!(
            #[weak]
            shown,
            move |mapping, _| {
                let whole = mapping.property::<u32>("active") == 1;
                keep(&shown, |lights| lights.screen.whole = whole);
            }
        ),
    );
    let row = adw::ActionRow::builder().title("對應方式").build();
    row.add_suffix(&mapping);
    rows.push(row.upcast());

    let smooth = scale_row("平滑", lights.screen.smooth, (0.0, 0.9, 0.1), percent, glib::clone!(
        #[weak]
        shown,
        move |value| keep(&shown, |lights| lights.screen.smooth = value)
    ));
    smooth.set_subtitle("越高越不會閃爍，但反應較慢");
    rows.push(smooth.upcast());

    const RATES: [u32; 3] = [10, 15, 30];
    let rate = adw::ComboRow::builder()
        .title("更新頻率")
        .subtitle("越高越流暢，也越耗用處理器")
        .model(&gtk::StringList::new(&["每秒 10 次", "每秒 15 次", "每秒 30 次"]))
        .selected(RATES.iter().position(|rate| *rate == lights.screen.rate).unwrap_or(1) as u32)
        .build();
    rate.connect_selected_notify(glib::clone!(
        #[weak]
        shown,
        move |rate| {
            let every = RATES.get(rate.selected() as usize).copied().unwrap_or(15);
            keep(&shown, |lights| lights.screen.rate = every);
        }
    ));
    rows.push(rate.upcast());
    rows
}

fn cue_rows(shown: &Rc<Page>) -> Vec<adw::SwitchRow> {
    let cues = shown.lights.borrow().cues.clone();
    let rows: [(&str, &str, bool, fn(&mut engine::Cues) -> &mut bool); 4] = [
        ("麥克風靜音時", "最上方的裝置亮紅燈", cues.mute, |cues| &mut cues.mute),
        ("收到通知時", "以應用程式圖示的顏色閃一下", cues.notify, |cues| &mut cues.notify),
        ("下載與更新進行時", "最上方的裝置顯示進度", cues.progress, |cues| &mut cues.progress),
        ("行事曆提醒時", "所有裝置閃三下", cues.alert, |cues| &mut cues.alert),
    ];
    rows.into_iter()
        .map(|(title, subtitle, active, field)| {
            let row = adw::SwitchRow::builder().title(title).subtitle(subtitle).active(active).build();
            row.connect_active_notify(glib::clone!(
                #[weak]
                shown,
                move |row| {
                    let on = row.is_active();
                    keep(&shown, |lights| *field(&mut lights.cues) = on);
                }
            ));
            row
        })
        .collect()
}

fn power_rows(shown: &Rc<Page>) -> Vec<gtk::Widget> {
    let power = shown.lights.borrow().power.clone();
    let mut rows: Vec<gtk::Widget> = Vec::new();
    let choices: [(&str, Option<&str>, [&str; 2], bool, fn(&mut engine::Power) -> &mut bool); 3] = [
        ("螢幕鎖定時", None, ["關閉燈光", "維持不變"], power.lock, |power| &mut power.lock),
        ("睡眠時", None, ["關閉燈光", "維持不變"], power.sleep, |power| &mut power.sleep),
        (
            "登出或關機時",
            Some("關機後是否繼續亮燈，依主機板而定"),
            ["關閉燈光", "維持目前效果"],
            power.shutdown,
            |power| &mut power.shutdown,
        ),
    ];
    for (title, subtitle, labels, dark, field) in choices {
        let row = adw::ComboRow::builder()
            .title(title)
            .model(&gtk::StringList::new(&labels))
            .selected(u32::from(!dark))
            .build();
        if let Some(subtitle) = subtitle {
            row.set_subtitle(subtitle);
        }
        row.connect_selected_notify(glib::clone!(
            #[weak]
            shown,
            move |row| {
                let dark = row.selected() == 0;
                keep(&shown, |lights| *field(&mut lights.power) = dark);
            }
        ));
        rows.push(row.upcast());
    }
    let night = adw::SwitchRow::builder()
        .title("天黑後調暗")
        .subtitle(format!("日落到日出之間，亮度降至 {:.0}%", engine::NIGHT_BRIGHTNESS * 100.0))
        .active(power.night)
        .build();
    night.connect_active_notify(glib::clone!(
        #[weak]
        shown,
        move |night| {
            let on = night.is_active();
            keep(&shown, |lights| lights.power.night = on);
        }
    ));
    rows.push(night.upcast());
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
    let direct = engine::find_mode(controller, &engine::DIRECT).is_some();
    page.add(&device_head(shown, controller, direct));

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
            retune(&shown, |lights| {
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

    page.add(&zones_group(shown, controller));
    if direct {
        page.add(&tuning_group(shown, controller));
        page.add(&custom_group(shown, controller));
    }

    if controller.modes.iter().any(|mode| mode.flags & sdk::MANUAL_SAVE != 0) {
        let keep_button = gtk::Button::builder().label("儲存至裝置").valign(gtk::Align::Center).build();
        keep_button.connect_clicked(glib::clone!(
            #[weak]
            shown,
            #[strong]
            key,
            move |keep_button| {
                let key = key.clone();
                let keep_button = keep_button.clone();
                with_server(&shown, "無法儲存至裝置", move |sdk| {
                    let found = sdk.controllers()?.into_iter().find(|controller| controller.key() == key);
                    match found.as_ref().and_then(|controller| controller.modes.get(controller.active).map(|mode| (controller, mode))) {
                        Some((controller, mode)) if mode.flags & sdk::MANUAL_SAVE != 0 => sdk.save_mode(controller.index, controller.active, mode),
                        _ => Err(io::Error::new(io::ErrorKind::Unsupported, "this mode is not saved by the device")),
                    }
                }, move |_| {
                    keep_button.set_label("已儲存至裝置");
                    keep_button.set_sensitive(false);
                });
            }
        ));
        let row = adw::ActionRow::builder()
            .title("儲存至裝置")
            .subtitle("燈光服務尚未執行時（例如開機過程或 BIOS 中），裝置仍會顯示目前的效果")
            .build();
        row.add_suffix(&keep_button);
        let saving = group("");
        saving.add(&row);
        page.add(&saving);
    }
    page
}

/// The card at the top of a device's page: its icon, name and maker, and the button that flashes
/// it when its lights can be set one by one.
fn device_head(shown: &Rc<Page>, controller: &Controller, direct: bool) -> adw::PreferencesGroup {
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
    let card = line(12, &[icon.upcast_ref(), words.upcast_ref()]);
    if direct {
        let find = gtk::Button::builder().label("閃爍以識別").valign(gtk::Align::Center).margin_end(12).build();
        find.connect_clicked(glib::clone!(
            #[weak]
            shown,
            #[strong]
            key,
            move |_| identify(&shown, key.clone())
        ));
        card.append(&find);
    } else {
        words.set_margin_end(12);
    }
    card.add_css_class("card");
    let head = group("");
    head.add(&card);
    head
}

/// Flashes the device white three times, so it is seen which it is, and sets it back.
fn identify(shown: &Rc<Page>, key: String) {
    let lights = shown.lights.borrow().clone();
    on_device(key, move |sdk, controller| {
        by_light(sdk, controller)?;
        let count = controller.colors.len();
        for _ in 0..3 {
            sdk.update_leds(controller.index, &vec![[255; 3]; count])?;
            std::thread::sleep(Duration::from_millis(300));
            sdk.update_leds(controller.index, &vec![[0; 3]; count])?;
            std::thread::sleep(Duration::from_millis(250));
        }
        set_back(sdk, controller, &lights)?;
        glib::idle_add_once(tell_compositor);
        Ok(())
    });
}

fn zones_group(shown: &Rc<Page>, controller: &Controller) -> adw::PreferencesGroup {
    let key = controller.key();
    let zones = group("分區");
    if controller.zones.len() > 1 {
        zones.set_description(Some("關閉的分區不亮燈；控制器自行執行的效果不受影響"));
    }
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
                    let (shown, key, cleared) = (shown, key.clone(), pending.clone());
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
        if controller.zones.len() > 1 {
            let zone_key = format!("{key}#{}", zone.name);
            let lit = gtk::Switch::builder()
                .active(!shown.lights.borrow().zones_off.contains(&zone_key))
                .valign(gtk::Align::Center)
                .tooltip_text("亮燈")
                .build();
            lit.connect_active_notify(glib::clone!(
                #[weak]
                shown,
                move |lit| {
                    let on = lit.is_active();
                    retune(&shown, |lights| {
                        lights.zones_off.retain(|off| off != &zone_key);
                        if !on {
                            lights.zones_off.push(zone_key.clone());
                        }
                    });
                }
            ));
            row.add_suffix(&lit);
        }
        zones.add(&row);
    }
    zones
}

fn tuning_group(shown: &Rc<Page>, controller: &Controller) -> adw::PreferencesGroup {
    let key = controller.key();
    let tuning = shown.lights.borrow().tuning(controller);
    let calibration = group("校正");
    calibration.set_description(Some("不同廠牌的燈，同一個顏色看起來可能不同"));

    let gains = |tuning: &engine::Tuning| {
        let [r, g, b] = tuning.gain.map(|gain| (gain * 100.0).round());
        format!("讓白色看起來是白的 · 目前 R {r:.0} G {g:.0} B {b:.0}")
    };
    let white = adw::ActionRow::builder().title("白平衡").subtitle(gains(&tuning)).build();
    let calibrate = gtk::Button::builder().label("校正白色⋯").valign(gtk::Align::Center).build();
    calibrate.connect_clicked(glib::clone!(
        #[weak]
        shown,
        #[weak]
        white,
        #[strong]
        key,
        move |calibrate| {
            ask_white(&shown, calibrate, key.clone(), glib::clone!(
                #[weak]
                white,
                #[weak]
                shown,
                #[strong]
                key,
                move || {
                    let tuning = shown.lights.borrow().tuning.get(&key).cloned().unwrap_or_default();
                    white.set_subtitle(&gains(&tuning));
                }
            ))
        }
    ));
    white.add_suffix(&calibrate);
    calibration.add(&white);

    let order = adw::ComboRow::builder()
        .title("色彩順序")
        .subtitle("選擇紅色卻亮綠色時，請改為 GRB")
        .model(&gtk::StringList::new(&engine::ORDERS))
        .selected(engine::ORDERS.iter().position(|order| *order == tuning.order).unwrap_or(0) as u32)
        .build();
    order.connect_selected_notify(glib::clone!(
        #[weak]
        shown,
        #[strong]
        key,
        move |order| {
            let chosen = engine::ORDERS.get(order.selected() as usize).unwrap_or(&"RGB").to_string();
            retune(&shown, |lights| lights.tuning.entry(key.clone()).or_default().order = chosen);
        }
    ));
    calibration.add(&order);

    let cap = scale_row("白光上限", tuning.white, (0.2, 1.0, 0.05), percent, glib::clone!(
        #[weak]
        shown,
        #[strong]
        key,
        move |value| retune(&shown, |lights| lights.tuning.entry(key.clone()).or_default().white = value)
    ));
    cap.set_subtitle("長燈條全亮白色時降低電流，避免超載");
    calibration.add(&cap);
    calibration
}

/// Shows white on the device while its parts are evened out, and keeps what was chosen.
fn ask_white(shown: &Rc<Page>, from: &gtk::Button, key: String, done: impl Fn() + 'static) {
    let start = shown.lights.borrow().tuning.get(&key).cloned().unwrap_or_default();
    let chosen = Rc::new(RefCell::new(start.clone()));
    let show = {
        let key = key.clone();
        move |tuning: engine::Tuning| {
            on_device(key.clone(), move |sdk, controller| {
                by_light(sdk, controller)?;
                sdk.update_leds(controller.index, &vec![tuning.tune([255; 3]); controller.colors.len()])
            });
        }
    };
    show(start.clone());
    let rows = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    for (part, name) in ["紅", "綠", "藍"].into_iter().enumerate() {
        let (chosen, show) = (chosen.clone(), show.clone());
        let row = scale_row(name, start.gain[part], (0.3, 1.0, 0.01), percent, move |value| {
            chosen.borrow_mut().gain[part] = value;
            show(chosen.borrow().clone());
        });
        rows.append(&row);
    }
    let dialog = adw::AlertDialog::new(Some("校正白色"), Some("裝置現在全亮白色。降低偏多的顏色，直到看起來是純白。"));
    dialog.set_extra_child(Some(&rows));
    dialog.add_responses(&[("cancel", "取消"), ("keep", "儲存")]);
    dialog.set_response_appearance("keep", adw::ResponseAppearance::Suggested);
    dialog.set_close_response("cancel");
    dialog.connect_response(
        None,
        glib::clone!(
            #[weak]
            shown,
            move |_, response| {
                if response == "keep" {
                    let gain = chosen.borrow().gain;
                    save(&shown, |lights| lights.tuning.entry(key.clone()).or_default().gain = gain);
                    done();
                }
                // Back as the lights say, with what was kept.
                let lights = shown.lights.borrow().clone();
                on_device(key.clone(), move |sdk, controller| set_back(sdk, controller, &lights));
                tell_compositor();
            }
        ),
    );
    dialog.present(Some(from));
}

/// Each light's own color, for the effect that shows them: a color is chosen, and lights take it
/// as they are pressed.
fn custom_group(shown: &Rc<Page>, controller: &Controller) -> adw::PreferencesGroup {
    let key = controller.key();
    let count = controller.colors.len();
    let custom = group("逐顆自訂");
    custom.set_description(Some("選擇「逐顆自訂」效果時，每顆 LED 顯示這裡設定的顏色"));
    let brush = gtk::ColorDialogButton::builder()
        .dialog(&gtk::ColorDialog::builder().title("LED 顏色").with_alpha(false).build())
        .rgba(&gdk::RGBA::new(1.0, 0.18, 0.36, 1.0))
        .valign(gtk::Align::Center)
        .build();
    let fill_all = gtk::Button::builder().label("全部套用").valign(gtk::Align::Center).build();
    let row = adw::ActionRow::builder().title("顏色").subtitle("按下 LED 即可套用此顏色").build();
    row.add_suffix(&fill_all);
    row.add_suffix(&brush);
    custom.add(&row);

    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .max_children_per_line(16)
        .min_children_per_line(8)
        .column_spacing(4)
        .row_spacing(4)
        .margin_top(10)
        .margin_bottom(10)
        .margin_start(10)
        .margin_end(10)
        .build();
    let colors = {
        let mut colors = shown.lights.borrow().custom.get(&key).cloned().unwrap_or_default();
        colors.resize(count, [255; 3]);
        Rc::new(RefCell::new(colors))
    };
    let leds: Rc<RefCell<Vec<gtk::DrawingArea>>> = Rc::default();
    let brush_color = move |brush: &gtk::ColorDialogButton| {
        let rgba = brush.rgba();
        [rgba.red(), rgba.green(), rgba.blue()].map(|part| (part * 255.0).round() as u8)
    };
    let keep_colors = {
        let (shown, key, colors) = (Rc::downgrade(shown), key, colors.clone());
        move || {
            if let Some(shown) = shown.upgrade() {
                let kept = colors.borrow().clone();
                retune(&shown, |lights| {
                    lights.custom.insert(key.clone(), kept);
                });
            }
        }
    };
    for at in 0..count {
        let dot = gtk::DrawingArea::builder().content_width(16).content_height(16).build();
        let shown_colors = colors.clone();
        dot.set_draw_func(move |_, cr, width, height| {
            let [r, g, b] = shown_colors.borrow()[at].map(|part| f64::from(part) / 255.0);
            rounded(cr, (0.0, 0.0, f64::from(width), f64::from(height)), f64::from(crate::radius::INNER));
            cr.set_source_rgb(r, g, b);
            let _ = cr.fill();
        });
        let name = format!("LED {}", at + 1);
        let led = gtk::Button::builder().child(&dot).tooltip_text(&name).css_classes(["flat", "nk-led"]).build();
        led.update_property(&[gtk::accessible::Property::Label(&name)]);
        led.connect_clicked(glib::clone!(
            #[weak]
            brush,
            #[weak]
            dot,
            #[strong]
            colors,
            #[strong]
            keep_colors,
            move |_| {
                colors.borrow_mut()[at] = brush_color(&brush);
                dot.queue_draw();
                keep_colors();
            }
        ));
        flow.append(&led);
        leds.borrow_mut().push(dot);
    }
    fill_all.connect_clicked(glib::clone!(
        #[weak]
        brush,
        #[strong]
        colors,
        #[strong]
        leds,
        move |_| {
            let color = brush_color(&brush);
            colors.borrow_mut().iter_mut().for_each(|kept| *kept = color);
            leds.borrow().iter().for_each(gtk::prelude::WidgetExt::queue_draw);
            keep_colors();
        }
    ));
    custom.add(&gtk::ListBoxRow::builder().child(&flow).activatable(false).selectable(false).build());
    custom
}

/// What keeps the lights from working, each with what puts it right.
fn problem_rows(shown: &Rc<Page>, controllers: &[Controller]) -> Vec<adw::ActionRow> {
    let diagnosis = shown.diagnosis.borrow();
    let busy = shown.busy.get();
    let mut rows = Vec::new();
    let row = |title: &str, subtitle: &str| adw::ActionRow::builder().title(title).subtitle(subtitle).build();
    let button = |label: &str| gtk::Button::builder().label(label).valign(gtk::Align::Center).build();

    let Some(service) = &diagnosis.service else {
        let install = row("燈光服務", "尚未安裝 OpenRGB，安裝後即可控制各廠牌的燈光裝置");
        let go = button("安裝");
        go.add_css_class("suggested-action");
        go.connect_clicked(glib::clone!(
            #[weak]
            shown,
            move |go| {
                go.set_sensitive(false);
                install_service(&shown, None);
            }
        ));
        install.add_suffix(&go);
        rows.push(install);
        return rows;
    };
    let working = shown.reachable.get() && !controllers.is_empty();
    if !working && (shown.updating.get() || shown.newer.borrow().is_some()) {
        rows.push(service_row(shown, service, true));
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
    for (at, _) in &diagnosis.rivals {
        rows.push(rival_row(shown, *at));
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

/// Gives the strips found without a length one, once each, so that they light without being
/// measured first, as other makers' programs light them.
fn size_strips(shown: &Rc<Page>, controllers: &[Controller]) {
    let missing: Vec<(String, u32, u32)> = {
        let lights = shown.lights.borrow();
        controllers
            .iter()
            .flat_map(|controller| {
                controller.zones.iter().enumerate().map(move |(at, zone)| (controller, at, zone))
            })
            .filter(|(_, _, zone)| zone.leds == 0 && zone.leds_max > zone.leds_min)
            .map(|(controller, at, zone)| {
                (format!("{}#{}", controller.key(), zone.name), at as u32, UNSIZED_LEDS.clamp(zone.leds_min, zone.leds_max))
            })
            .filter(|(zone_key, ..)| !lights.sized.contains(zone_key))
            .collect()
    };
    if missing.is_empty() {
        return;
    }
    save(shown, |lights| lights.sized.extend(missing.iter().map(|(zone_key, ..)| zone_key.clone())));
    with_server(shown, "無法變更 LED 數量", move |sdk| {
        for controller in sdk.controllers()? {
            let prefix = format!("{}#", controller.key());
            for (zone_key, at, leds) in &missing {
                if zone_key.strip_prefix(&prefix).is_some_and(|name| controller.zones.get(*at as usize).is_some_and(|zone| zone.name == name)) {
                    sdk.resize_zone(controller.index, *at, *leds)?;
                }
            }
        }
        Ok(())
    }, push);
}

/// OpenRGB's version and the update Flathub has; with `problem`, among what needs attention, where
/// the update is the first thing to try.
fn service_row(shown: &Rc<Page>, service: &Service, problem: bool) -> adw::ActionRow {
    let newer = shown.newer.borrow().clone();
    let to = |what: &str| match newer.as_deref() {
        Some("") | None => what.to_string(),
        Some(version) => format!("{what}至 {version}"),
    };
    let row = adw::ActionRow::builder().title("燈光服務").build();
    let installed = format!("OpenRGB {}", service.version);
    if problem {
        row.set_subtitle(&if newer.is_some() { format!("{installed}，{}", to("可更新")) } else { installed.clone() });
    } else {
        row.add_prefix(&gtk::Image::from_icon_name("display-brightness-symbolic"));
        if newer.is_some() {
            row.set_subtitle(&to("可更新"));
        }
        row.add_suffix(&gtk::Label::builder().label(&installed).css_classes(["dim-label"]).build());
    }
    if shown.updating.get() {
        row.set_subtitle(&format!("{}⋯", to("正在更新")));
        row.add_suffix(&gtk::Spinner::builder().spinning(true).build());
        return row;
    }
    if newer.is_none() {
        return row;
    }
    let go = gtk::Button::builder().label("更新").valign(gtk::Align::Center).build();
    if problem {
        go.add_css_class("suggested-action");
    }
    let service = service.clone();
    go.connect_clicked(glib::clone!(
        #[weak]
        shown,
        move |go| {
            if service.flatpak {
                return install_service(&shown, Some(&service));
            }
            let body = format!(
                "將從 Flathub 安裝 OpenRGB {}，並移除系統套件 OpenRGB {}。需要管理員密碼。",
                shown.newer.borrow().clone().unwrap_or_default(),
                service.version
            );
            let service = service.clone();
            alert::confirm(go, "更新燈光服務？", Some(&body), "更新", move || install_service(&shown, Some(&service)));
        }
    ));
    row.add_suffix(&go);
    row
}

/// Installs OpenRGB from Flathub, updates it there, or puts it in place of the system's package
/// (`from`), then writes its udev rules and starts its server again.
fn install_service(shown: &Rc<Page>, from: Option<&Service>) {
    let rules = format!(
        "{} --print-udev-rules > {RULES}.new && mv {RULES}.new {RULES} && udevadm control --reload && udevadm trigger",
        FLATPAK_RUN.join(" ")
    );
    let script = match from {
        Some(service) if service.flatpak => format!("flatpak update --system -y --noninteractive {FLATPAK_APP} && {rules}"),
        _ => {
            let mut script = format!(
                "flatpak remote-add --system --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo && flatpak install --system -y --noninteractive flathub {FLATPAK_APP} && {rules}"
            );
            if from.is_some() {
                script.push_str(&format!(" && {} remove openrgb", apt::quiet_apt_get().join(" ")));
            }
            script
        }
    };
    let (reason, failed) = if from.is_some() { ("更新燈光服務", "無法更新燈光服務") } else { ("安裝燈光服務", "無法安裝 OpenRGB") };
    shown.updating.set(from.is_some());
    fill(shown);
    let shown = shown.clone();
    as_root(reason, &["sh", "-c", &script], None, move |worked| {
        shown.updating.set(false);
        if worked {
            shown.newer.replace(None);
            restart(&shown, true);
        } else {
            alert::notice(&shown.summary, failed, Some("請確認網路連線與密碼是否正確，然後再試一次。"));
            reload(&shown);
        }
    });
}

/// Asks Flathub whether it has a newer OpenRGB, which takes the network, apart from reading the
/// devices.
fn look_for_update(shown: &Rc<Page>) {
    let shown = shown.clone();
    glib::spawn_future_local(async move {
        let newer = gio::spawn_blocking(|| installed_service().and_then(|service| newer_service(&service))).await.ok().flatten();
        if *shown.newer.borrow() != newer {
            shown.newer.replace(newer);
            fill(&shown);
        }
    });
}

/// Another program setting the lights, and what stops it: its system service turned off, or
/// its processes ended.
fn rival_row(shown: &Rc<Page>, at: usize) -> adw::ActionRow {
    let (_, name, unit) = RIVALS[at];
    let row = adw::ActionRow::builder()
        .title("其他燈光程式")
        .subtitle(format!("{name} 正在控制燈光，兩者的設定會互相覆蓋"))
        .build();
    let go = gtk::Button::builder().label("交給 Nekoland").valign(gtk::Align::Center).build();
    go.connect_clicked(glib::clone!(
        #[weak]
        shown,
        move |go| {
            go.set_sensitive(false);
            match unit {
                Some(unit) => {
                    let shown = shown;
                    as_root(&format!("停止 {name}"), &["systemctl", "disable", "--now", unit], None, move |worked| {
                        if !worked {
                            alert::notice(&shown.summary, &format!("無法停止 {name}"), None);
                        }
                        restart(&shown, true);
                    });
                }
                None => {
                    // Looked for again now: one that ended since the page was read may have left
                    // its number to another process.
                    let fresh = rivals().into_iter().filter(|(kept, _)| RIVALS[*kept].1 == name);
                    for pid in fresh.flat_map(|(_, pids)| pids) {
                        run("kill", &[&pid.to_string()]);
                    }
                    restart(&shown, true);
                }
            }
        }
    ));
    row.add_suffix(&go);
    row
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
            let shown = shown;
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

#[cfg(test)]
mod tests {
    use super::*;
    use engine::{Look, STATIC};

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
    fn openrgb_versions_are_read_as_people_know_them() {
        let listed = "org.openrgb.OpenRGB.Plugin.Effects\t5\norg.openrgb.OpenRGB\t1.1\n";
        assert_eq!(listed_version(listed).as_deref(), Some("1.1"));
        assert_eq!(listed_version("org.example.App\t2.0\n"), None);
        assert_eq!(package_version("0.9+git20251009+ds-1"), "0.9");
        assert_eq!(package_version("1.0~rc2-1\n"), "1.0");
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
        assert_eq!(engine::effect_mode(&controller, STATIC), Some(0));
        assert_eq!(engine::effect_mode(&controller, 1), None);
        assert_eq!(engine::effect_mode(&controller, 2), Some(2));
        assert_eq!(engine::effect_mode(&controller, 3), Some(1));
        assert_eq!(engine::effect_mode(&controller, engine::SCREEN), Some(0), "what Nekoland draws is set light by light");
        let mut lights = Lights { look: Look { effect: 2, ..Look::default() }, ..Lights::default() };
        lights.take_from(std::slice::from_ref(&controller));
        assert_eq!(lights.look.effect, STATIC);
        assert!(!lights.look.on, "dark lights in the direct mode are off");
        let lit = Controller { colors: vec![[0; 3], [9, 8, 7]], ..controller };
        lights.take_from(&[lit]);
        assert!(lights.look.on);
        assert_eq!(lights.look.color, [9, 8, 7]);
    }

    #[test]
    fn colors_are_dimmed() {
        assert_eq!(engine::dimmed([10, 200, 30], 0.5), [5, 100, 15]);
    }

    /// Against a server with OpenRGB's debug devices, which have only their direct mode: a still
    /// color reaches the devices that follow and leaves memory as it was, dimmed by the brightness,
    /// and turning the lights off darkens them. A profile Nekoland saved brings its effect back.
    #[test]
    #[ignore = "needs an OpenRGB server on this computer"]
    fn sets_the_lights_through_a_server() {
        let read = || {
            std::thread::sleep(Duration::from_millis(300));
            Sdk::connect().unwrap().controllers().unwrap()
        };
        let before = read();
        let mut lights = Lights { look: Look { effect: STATIC, color: [10, 200, 30], brightness: 0.5, ..Look::default() }, ..Lights::default() };
        for (on, color) in [(true, [5, 100, 15]), (false, [0, 0, 0])] {
            lights.look.on = on;
            assert_eq!(apply(&lights).unwrap(), Vec::<String>::new());
            for (old, new) in before.iter().zip(read()) {
                if lights.follows(&new) {
                    assert!(new.colors.iter().all(|lit| *lit == color), "{}: {:?}", new.name, new.colors);
                } else {
                    assert_eq!(old.colors, new.colors, "{}", new.name);
                }
            }
        }
        // Saved dark, set lit, and switched back to.
        let mut sdk = Sdk::connect().unwrap();
        sdk.save_profile("測試").unwrap();
        lights.saved.insert("測試".into(), lights.look.clone());
        lights.look.on = true;
        apply(&lights).unwrap();
        engine::switch_profile(&mut Sdk::connect().unwrap(), &mut lights, "測試", false).unwrap();
        assert!(!lights.look.on);
        let loaded = read();
        assert!(loaded.iter().filter(|controller| lights.follows(controller)).all(|controller| controller.colors.iter().all(|lit| *lit == [0, 0, 0])));
        // A zone kept dark stays dark as the rest is lit.
        let board = loaded.iter().find(|controller| controller.kind == sdk::MOTHERBOARD).unwrap();
        lights.zones_off.push(format!("{}#{}", board.key(), board.zones[0].name));
        lights.look.on = true;
        apply(&lights).unwrap();
        let lit = read().into_iter().find(|controller| controller.key() == board.key()).unwrap();
        assert_eq!(lit.colors[0], [0, 0, 0]);
        assert_eq!(lit.colors[1], [5, 100, 15]);
        let mut sdk = Sdk::connect().unwrap();
        assert!(sdk.profiles().unwrap().contains(&"測試".to_string()));
        sdk.delete_profile("測試").unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(!Sdk::connect().unwrap().profiles().unwrap().contains(&"測試".to_string()));
    }
}
