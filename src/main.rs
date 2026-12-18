#![allow(irrefutable_let_patterns)]

use common::{menu_size, rest, radius};

mod backend;
mod protocols;
mod render;
mod session_locale;
mod shell;
mod system;
mod wm;

pub(crate) use backend::{cursor, evdev, headless, icc, lighting, night, udev, uevent, winit};
pub(crate) use protocols::{agent, handlers, image_capture, ipc, lock, login, screencopy};
pub(crate) use render::{clicks, fps, frame, glass, identify, kept, motion, rounded, sprite, text};
pub(crate) use shell::{
    agenda, appgrid, clockbar, clockmenu, control, desktop, dock, fileinfo, hover, island,
    lyric_sources, lyrics, media, menubar, network, notices, notification_center, overview, stacks, stats,
    switcher, widgets,
};
pub(crate) use system::{config, dbus, helper, ime, nautilus, power, privacy, qrc, sound, vpn, xtray};
pub(crate) use wm::{
    arrange, focus, gestures, grabs, input, snap_assist, snap_layouts, split, state, touchpad,
    windows, workspaces, x11, xsettings,
};

use smithay::reexports::{
    calloop::EventLoop,
    wayland_server::Display,
};
pub use state::Nekoland;

/// Where a nested Nekoland keeps the outer session's X display, which XWayland's replaces;
/// `data/programs/xrdp-clipboard.sh` reads it.
const HOST_DISPLAY: &str = "NEKOLAND_HOST_DISPLAY";

/// Where the kernel lists the GPUs; one that can draw has a render node, `renderD128` and on.
const DRI_DIRECTORY: &str = "/dev/dri";
const RENDER_NODE_PREFIX: &str = "renderD";
const GTK_RENDERER: &str = "GSK_RENDERER";
const GTK_RENDERER_WITHOUT_GL: &str = "cairo";
const SESSION_TYPE: &str = "XDG_SESSION_TYPE";
const SESSION_TYPE_WAYLAND: &str = "wayland";
/// `data/services/nekoland-session.target`, which brings up systemd's graphical session.
const SESSION_TARGET: &str = "nekoland-session.target";
/// Runs the compositor for Sunshine, with no display: see `headless`.
const HEADLESS_FLAG: &str = "--headless";
const GREETER_FLAG: &str = "--greeter";

/// Without a GPU, GTK 4 draws with OpenGL on llvmpipe, whose buffers and compiled shaders
/// cost each program of it some 150 MB more than Cairo does (243 MB against 89 MB for the
/// task manager on a Hyper-V VM). A choice already made is kept.
fn draw_gtk_without_gl_when_gpuless() {
    if !has_render_node() {
        draw_gtk_without_gl();
    }
}

/// Has the programs started from here draw with Cairo, unless a choice was made. Also where
/// there is a GPU that programs cannot hand buffers over from, as in WSL and where its node
/// is not this user's to open: GTK then draws with Vulkan and OpenGL on the CPU all the same
/// (273 MB against 87 MB for Files in WSL).
pub(crate) fn draw_gtk_without_gl() {
    if std::env::var_os(GTK_RENDERER).is_none() {
        std::env::set_var(GTK_RENDERER, GTK_RENDERER_WITHOUT_GL);
    }
}

/// A zsh login on Ubuntu skips /etc/profile.d, where Flatpak and Snap add their apps'
/// folders to XDG_DATA_DIRS, so the app grid and launcher would miss those apps. The user's
/// systemd manager has them from its environment generators; a value already set is kept.
fn find_flatpak_and_snap_apps() {
    if std::env::var_os("XDG_DATA_DIRS").is_some() {
        return;
    }
    let shown = match std::process::Command::new("systemctl").args(["--user", "show-environment"]).output() {
        Ok(shown) if shown.status.success() => shown,
        other => {
            tracing::warn!("Flatpak and Snap apps may be missing; no systemd environment: {other:?}");
            return;
        }
    };
    let dirs = String::from_utf8_lossy(&shown.stdout)
        .lines()
        .find_map(|line| line.strip_prefix("XDG_DATA_DIRS=").map(str::to_owned));
    if let Some(dirs) = dirs {
        std::env::set_var("XDG_DATA_DIRS", dirs);
    }
}

fn has_render_node() -> bool {
    std::fs::read_dir(DRI_DIRECTORY).is_ok_and(|nodes| {
        nodes
            .flatten()
            .any(|node| node.file_name().to_string_lossy().starts_with(RENDER_NODE_PREFIX))
    })
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // `nekoland lyrics …`, `nekoland fileinfo …`: a helper the compositor started; see `helper`.
    // Before the arguments are read as text, which a file's name need not be.
    if helper::run() {
        return Ok(());
    }
    // `nekoland msg WORDS` talks to the compositor that is already running. Words given apart
    // are one message, as when quoted: unquoted, they once started a second compositor.
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments == ["flatpak-driver"] {
        system::flatpak::prepare();
        return Ok(());
    }
    if let [command, words @ ..] = arguments.as_slice() {
        if command == "msg" {
            return Ok(ipc::send(&words.join(" "))?);
        }
    }

    prepare_process();

    let mut event_loop: EventLoop<'static, Nekoland> = EventLoop::try_new()?;

    let display: Display<Nekoland> = Display::new()?;
    let mut state = Nekoland::new(&mut event_loop, display);
    // For the lock's preview in Settings as much as for the lock.
    state.draw_lock_shortcuts();

    let mut data = state;

    // `--greeter`: the login window greetd runs as its own user before anyone has logged in:
    // the lock as nekoland-lock's login window over an empty desktop, and nothing else.
    let greeter = arguments.first().is_some_and(|flag| flag == GREETER_FLAG);
    let arguments = &arguments[usize::from(greeter)..];
    data.greeter = greeter;
    if !greeter {
        listen_to_dbus(&event_loop, &mut data)?;
    }

    // `--headless`: a session of its own for Sunshine to stream, beside whatever the
    // computer shows. Inside another session, be a window in it; on a bare console, drive
    // the display.
    let headless = arguments.first().is_some_and(|flag| flag == HEADLESS_FLAG);
    let arguments = &arguments[usize::from(headless)..];
    let nested = !headless && (std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some());
    // An xrdp session is Nekoland's own, though it is drawn in the X server xrdp started; a
    // headless one leaves the D-Bus services to the session at the computer.
    let owns_session = !greeter && !headless && (!nested || data.remote);
    data.keeps_lock = !greeter && !headless && !nested;
    // A remote session is open to whoever can connect to Sunshine: it starts locked, for the
    // account's password. One at the computer that ended locked starts locked too, or
    // autologin would open it. Until a locker has locked it, it is kept as locked from the
    // first frame and key, before anything starts behind it.
    data.must_lock = greeter || headless || data.keeps_lock && lock::ended_locked();
    if owns_session {
        // Portals pick their backends by the desktop's name.
        std::env::set_var("XDG_CURRENT_DESKTOP", "Nekoland");
        // GTK 3 opens and saves files in its own old window unless told to ask the portal,
        // which shows Nekoland's; GTK 4 asks it already.
        std::env::set_var("GTK_USE_PORTAL", "1");
        // A session logged into on a console is "tty" to logind, and Chrome, Electron and
        // others choose X11 then, as XWayland's DISPLAY is there too: drawn through XWayland,
        // Chrome has no window buttons and its menus' shadows take glass.
        std::env::set_var(SESSION_TYPE, SESSION_TYPE_WAYLAND);
        xsettings::choose_qt_style();
        xsettings::find_cursor_stand_ins();
    }
    if headless {
        crate::headless::init_headless(&event_loop, &mut data)?;
    } else if nested {
        // XWayland takes DISPLAY; the clipboard of xrdp's client is on this one.
        if let Some(host) = std::env::var_os("DISPLAY") {
            std::env::set_var(HOST_DISPLAY, host);
        }
        crate::winit::init_winit(&event_loop, &mut data)?;
    } else {
        crate::udev::init_udev(&event_loop, &mut data)?;
    }

    let command = match arguments {
        [flag, command] if flag == "-c" || flag == "--command" => Some(command.clone()),
        _ => None,
    };

    watch_and_serve(&event_loop, &mut data)?;

    if greeter {
        data.lock_screen();
        lock::lock_until_locked(&data.loop_handle);
    } else {
        // X11 programs find XWayland through the environment, so everything else starts after it.
        x11::start(&event_loop.handle(), &mut data, None, move |data| {
            start_programs(data, owns_session, command.as_deref());
        });
    }

    event_loop.run(None, &mut data, move |data| {
        // Replies go out now rather than with the next frame, which a window hidden on the
        // host may never get: a program starting meanwhile would wait on its first roundtrip.
        let _ = data.display_handle.flush_clients();
    })?;
    data.lighting.finish();
    if greeter && data.must_lock {
        return Err("login window failed to acquire the session lock".into());
    }
    if owns_session {
        // The graphical session ends with it, and the units bound to it.
        let stopped = std::process::Command::new("systemctl")
            .args(["--user", "stop", SESSION_TARGET])
            .status();
        if !stopped.as_ref().is_ok_and(std::process::ExitStatus::success) {
            tracing::warn!("{SESSION_TARGET} is left running: {stopped:?}");
        }
    }

    Ok(())
}

/// Sets up logging and what the process and everything it starts inherit, before the
/// compositor starts.
fn prepare_process() {
    session_locale::initialize();
    if let Ok(env_filter) = tracing_subscriber::EnvFilter::try_from_default_env() {
        tracing_subscriber::fmt().with_env_filter(env_filter).init();
    } else {
        tracing_subscriber::fmt().init();
    }

    // Logging in on a seat gives the session CAP_WAKE_ALARM as an ambient capability, which
    // everything started from here would inherit; bubblewrap, which the image loaders run in,
    // will not start with any, so no icon or picture could be read.
    // SAFETY: only clears this process's ambient set.
    if unsafe { libc::prctl(libc::PR_CAP_AMBIENT, libc::PR_CAP_AMBIENT_CLEAR_ALL, 0, 0, 0) } != 0 {
        tracing::warn!("could not clear the ambient capabilities: {}", std::io::Error::last_os_error());
    }

    // The Mac thickens the outlines of all its text. FreeType can do so only for CFF fonts,
    // which Noto Sans CJK is: here by 0.4px at any stem width, where its own curve leaves
    // stems as wide as those at 2x alone. Latin is set heavier instead; see
    // text::TEXT_WEIGHT. FreeType reads this as it starts, here and in what starts here.
    if std::env::var_os("FREETYPE_PROPERTIES").is_none() {
        std::env::set_var(
            "FREETYPE_PROPERTIES",
            "cff:no-stem-darkening=0 cff:darkening-parameters=500,400,1000,400,3000,400,8000,400",
        );
    }
    draw_gtk_without_gl_when_gpuless();
    find_flatpak_and_snap_apps();
    // Once the data folders are known, to be read while the rest starts.
    text::read_applications();
}

/// Starts the threads that watch D-Bus, and hands what they hear to the compositor.
fn listen_to_dbus(
    event_loop: &EventLoop<'static, Nekoland>,
    data: &mut Nekoland,
) -> Result<(), Box<dyn std::error::Error>> {
    // The menu bar's application menus and status items come over D-Bus, on a thread.
    let (dbus_events, dbus_channel) = smithay::reexports::calloop::channel::channel();
    event_loop
        .handle()
        .insert_source(dbus_channel, |event, _, data| {
            if let smithay::reexports::calloop::channel::Event::Msg(event) = event {
                data.notice_event(&event);
                data.menu_bar_event(event);
                // What it changed is drawn at once, rather than at the next look.
                if let Some(redraw) = &data.redraw {
                    redraw.ping();
                }
            }
        })
        .map_err(|err| err.error)?;
    sound::watch(dbus_events.clone());
    system::watch_network_and_battery(dbus_events.clone());
    system::watch_orientation(dbus_events.clone());
    vpn::watch(dbus_events.clone());
    privacy::watch_devices(dbus_events.clone());
    data.events = Some(dbus_events.clone());
    data.menu_bar.bus = dbus::start(dbus_events)
        .inspect_err(|err| tracing::warn!("the menu bar has no D-Bus: {err}"))
        .ok();
    Ok(())
}

/// Starts what serves and watches the session beside drawing it: the control socket, the
/// idle timer, the lights, handing memory back, and the applications' folders.
fn watch_and_serve(
    event_loop: &EventLoop<'static, Nekoland>,
    data: &mut Nekoland,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Err(err) = ipc::listen(&event_loop.handle(), &data.socket_name) {
        tracing::warn!("no control socket: {err}");
    }
    let socket_name = data.socket_name.clone();
    if let Err(err) = agent::listen(&event_loop.handle(), &socket_name, data) {
        tracing::warn!("no background agent socket: {err}");
    }
    lock::watch_idle(&event_loop.handle());
    lighting::watch(&event_loop.handle());
    // glibc keeps what was freed inside its heap: after the graphics driver has compiled the
    // shaders that is 4 MB, and more once windows have come and gone. And the driver's
    // compiler, which ran for those shaders alone, stays mapped: over 100 MB of it.
    {
        use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
        const EVERY: std::time::Duration = std::time::Duration::from_secs(60);
        let trim = event_loop.handle().insert_source(Timer::from_duration(EVERY), |_, _, _| {
            rest::hand_back();
            TimeoutAction::ToDuration(EVERY)
        });
        if let Err(err) = trim {
            tracing::warn!("nothing is handed back at rest: {err}");
        }
    }
    text::watch_applications();
    // So that what is started from here finds `nekoland msg`.
    if let Some(directory) = std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(std::path::Path::parent)
    {
        let path = std::env::var_os("PATH").unwrap_or_default();
        let joined = std::env::join_paths(
            std::iter::once(directory.to_path_buf()).chain(std::env::split_paths(&path)),
        )?;
        std::env::set_var("PATH", joined);
        // GTK's submenus open beside their menus, as the Mac's do; see crates/menus/src/lib.rs.
        let menus = directory.join("libnekoland_menus.so");
        if menus.exists() {
            let mut preload = menus.into_os_string();
            if let Some(others) = std::env::var_os("LD_PRELOAD").filter(|others| !others.is_empty()) {
                preload.push(" ");
                preload.push(others);
            }
            std::env::set_var("LD_PRELOAD", preload);
        }
    }
    Ok(())
}

/// The script that tells D-Bus services of this display and starts the portal again, for a
/// session that is Nekoland's own.
fn portal_restart(remote: bool) -> String {
    let renderer = std::env::var_os(GTK_RENDERER).map_or("", |_| GTK_RENDERER);
    // Told in the script that starts the portal again, rather than waited for here,
    // where systemd, busy at login, can take a second to answer. The session's class is
    // what the content index's unit waits for, as it is told in GNOME.
    let environment = format!(
        "dbus-update-activation-environment --systemd LANG WAYLAND_DISPLAY DISPLAY XDG_CURRENT_DESKTOP \
         {SESSION_TYPE} XDG_SESSION_CLASS LD_PRELOAD FREETYPE_PROPERTIES NEKOLAND_SOCKET NEKOLAND_AGENT_SOCKET QT_STYLE_OVERRIDE XCURSOR_PATH {renderer} \
         || echo 'D-Bus services will not find this display' >&2"
    );
    // The portal, and units such as the person's own, start in a graphical session
    // only. The menu bar's question of dark or light started the portal before it could
    // know the desktop's name, and it picks its backends once, as it starts: the file
    // chooser would be GTK's. GTK's backend, which answers dark or light, may have hit
    // its start limit while the last session's display was gone, and would answer
    // nothing until systemd let it start again.
    let restart = format!(
        "{environment}\n\
         systemctl --user start {SESSION_TARGET}; \
         systemctl --user reset-failed xdg-desktop-portal-gtk.service; \
         systemctl --user try-restart xdg-desktop-portal.service"
    );
    // Sunshine, when Settings set it to stream this desktop, started with the user's
    // services, before there was a display to find; an xrdp session is not streamed.
    if remote {
        restart
    } else {
        format!("{restart}\nsystemctl --user try-restart {} &", headless::DESKTOP_UNIT)
    }
}

/// Starts the session's programs once XWayland is there: the services, the lock if it must
/// be, what starts at login or `command`, and the wallpaper.
fn start_programs(data: &mut Nekoland, owns_session: bool, command: Option<&str>) {
    // Services D-Bus starts, such as the portal that tells programs whether to be dark,
    // have to find this display, and the screen-share picker the portal runs, Nekoland's
    // socket; a nested compositor leaves the outer session's alone.
    let portal_restart = owns_session.then(|| portal_restart(data.remote));
    if data.remote {
        // shortcut: text only, and xrdp's side is looked at twice a second; bridge the
        // selections in the compositor once other kinds of content are wanted across.
        data.clipboard_services.extend(config::spawned(include_str!("../data/programs/xrdp-clipboard.sh")));
    }
    // The launcher's clipboard history; it ends with the display it watches. Without a
    // type, wl-paste takes one from the name of the file its output goes to, and the log
    // would make it skip pictures.
    data.clipboard_services.extend(config::spawned("wl-paste --watch nekoland-launcher --remember-clipboard > /dev/null"));
    // The polkit agent, which asks for the password when a program, such as Bitwarden's
    // system authentication, asks polkit.
    config::spawn("exec nekoland-polkit-agent");
    if owns_session {
        config::spawn("exec nekoland flatpak-driver");
    }
    // The screen reader, when Settings' 協助工具 turned it on, as GNOME starts it.
    config::spawn(
        "[ \"$(gsettings get org.gnome.desktop.a11y.applications screen-reader-enabled 2>/dev/null)\" = true ] && exec orca",
    );
    // Nekoland comes with no web browser: Market asks for one until there is one or the
    // person skips it, and otherwise ends at once.
    config::spawn("nekoland-store --choose-browser");
    // The servers set to mount at login; it ends once they are, or after a few minutes.
    config::spawn("nekoland-files --mount-at-login");
    if data.must_lock {
        data.lock_screen();
        lock::lock_until_locked(&data.loop_handle);
    }
    let config = &data.config;
    let mut apps = config.autostart.clone();
    match command {
        Some(command) => apps.push(command.to_owned()),
        // Something to start from, when nothing else was asked for.
        None if config.autostart.is_empty() => apps.push(config.terminal.clone()),
        None => {}
    }
    for app in &mut apps {
        if system::flatpak::starts_app(app) {
            app.insert_str(0, "nekoland flatpak-driver\n");
        }
    }
    match portal_restart {
        // A program asks the portal whether to be dark as it starts, and keeps the answer:
        // these start once the portal is back.
        Some(restart) => {
            use std::fmt::Write as _;
            let started = apps.iter().fold(String::new(), |mut started, app| {
                let _ = write!(started, "(\n{app}\n) &\n");
                started
            });
            config::spawn(&format!("{restart}\n{started}"));
        }
        None => apps.iter().for_each(|app| config::spawn(app)),
    }
    data.wallpaper = config::start_wallpaper(
        data.desktop_wallpaper(data.workspaces.active).as_deref(),
        config.wallpaper_mode,
    );
}
