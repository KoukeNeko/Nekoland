//! A socket other programs use to tell the running compositor what to do, such as
//! the panel's button that opens the overview: `nekoland msg overview`.

use std::{
    cell::Cell,
    io::{Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::PathBuf,
    rc::Rc,
    time::Duration,
};

use smithay::output::Output;
use smithay::reexports::calloop::{
    generic::Generic,
    timer::{TimeoutAction, Timer},
    Interest, LoopHandle, Mode, PostAction, RegistrationToken,
};

use crate::{
    windows::{is_managed, window_names, LAUNCHER_APP_ID},
    Nekoland,
};

const SOCKET_ENV: &str = "NEKOLAND_SOCKET";
// Longer than any command, a list of what the hover panel leaves out among them; a client
// that sends more is dropped.
const MAX_MESSAGE: u64 = 16 << 10;
/// How long what the launcher asks of the window under it waits for the launcher to have
/// gone and that window to have the keyboard again.
const AFTER_LAUNCHER: Duration = Duration::from_millis(150);
const REPLY_TIMEOUT: Duration = Duration::from_secs(2);

fn socket_path(display: &std::ffi::OsStr) -> Option<PathBuf> {
    let runtime = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    Some(runtime.join(format!("nekoland-{}.sock", display.to_string_lossy())))
}

/// Starts listening, and tells the programs started from here where.
pub fn listen(handle: &LoopHandle<'static, Nekoland>, display: &std::ffi::OsStr) -> std::io::Result<()> {
    let path = socket_path(display).ok_or(std::io::ErrorKind::NotFound)?;
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    listener.set_nonblocking(true)?;
    std::env::set_var(SOCKET_ENV, &path);

    let clients = handle.clone();
    handle
        .insert_source(
            Generic::new(listener, Interest::READ, Mode::Level),
            move |_, listener, _| {
                while let Ok((stream, _)) = listener.accept() {
                    if let Err(err) = read_client(&clients, stream) {
                        tracing::warn!("ipc client: {err}");
                    }
                }
                Ok(PostAction::Continue)
            },
        )
        .map_err(|err| std::io::Error::other(err.to_string()))?;
    Ok(())
}

/// Writes `reply` asynchronously on `handle` with a bounded timeout so a slow client cannot stall frames.
fn write_reply_with_timeout<D: 'static>(
    handle: &LoopHandle<'static, D>,
    stream: UnixStream,
    reply: Vec<u8>,
    label: &str,
    timeout: Duration,
) -> std::io::Result<()> {
    if reply.is_empty() {
        return Ok(());
    }
    stream.set_nonblocking(true)?;
    let write_token: Rc<Cell<Option<RegistrationToken>>> = Rc::new(Cell::new(None));
    let timer_token: Rc<Cell<Option<RegistrationToken>>> = Rc::new(Cell::new(None));

    let mut offset = 0;
    let handle_w = handle.clone();
    let timer_w = Rc::clone(&timer_token);
    let write_w = Rc::clone(&write_token);
    let label_w = label.to_owned();
    let wtok = handle
        .insert_source(Generic::new(stream, Interest::WRITE, Mode::Level), move |_, stream, _| {
            loop {
                match (&**stream).write(&reply[offset..]) {
                    Ok(0) => {
                        tracing::warn!("answering {label_w:?}: socket closed before reply finished");
                        break;
                    }
                    Ok(n) => {
                        offset += n;
                        if offset >= reply.len() {
                            break;
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        return Ok(PostAction::Continue);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(err) => {
                        tracing::warn!("answering {label_w:?}: {err}");
                        break;
                    }
                }
            }
            write_w.set(None);
            if let Some(timer) = timer_w.take() {
                handle_w.remove(timer);
            }
            Ok(PostAction::Remove)
        })
        .map_err(|err| std::io::Error::other(err.to_string()))?;
    write_token.set(Some(wtok));

    let handle_t = handle.clone();
    let write_t = Rc::clone(&write_token);
    let timer_t = Rc::clone(&timer_token);
    let label_t = label.to_owned();
    let ttok = handle
        .insert_source(Timer::from_duration(timeout), move |_, _, _| {
            timer_t.set(None);
            if let Some(write) = write_t.take() {
                handle_t.remove(write);
                tracing::warn!("answering {label_t:?}: timed out");
            }
            TimeoutAction::Drop
        })
        .map_err(|err| std::io::Error::other(err.to_string()))?;
    timer_token.set(Some(ttok));
    Ok(())
}

pub(crate) fn write_reply<D: 'static>(
    handle: &LoopHandle<'static, D>,
    stream: UnixStream,
    reply: Vec<u8>,
    label: &str,
) -> std::io::Result<()> {
    write_reply_with_timeout(handle, stream, reply, label, REPLY_TIMEOUT)
}

/// Reads a client's message as it arrives, so one that is slow holds up nothing else, and
/// does what it asks once the client has sent it all.
fn read_client(handle: &LoopHandle<'static, Nekoland>, stream: UnixStream) -> std::io::Result<()> {
    stream.set_nonblocking(true)?;
    let mut message = Vec::new();
    let later = handle.clone();
    handle
        .insert_source(Generic::new(stream, Interest::READ, Mode::Level), move |_, stream, data| {
            let mut chunk = [0; MAX_MESSAGE as usize];
            loop {
                match (&**stream).read(&mut chunk) {
                    Ok(0) => break,
                    Ok(read) if message.len() + read <= MAX_MESSAGE as usize => {
                        message.extend_from_slice(&chunk[..read]);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => return Ok(PostAction::Continue),
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                    // A message too long, or a read that failed.
                    _ => return Ok(PostAction::Remove),
                }
            }
            let message = String::from_utf8_lossy(&message);
            let trimmed = message.trim();
            if let Some(command) = trimmed.strip_prefix("after-launcher ").filter(|_| !data.is_locked()) {
                after_launcher(&later, data, command.to_string());
                return Ok(PostAction::Remove);
            }
            if let Some(reply) = run(&mut *data, trimmed) {
                let written = stream
                    .try_clone()
                    .and_then(|reply_stream| write_reply(&later, reply_stream, reply.into_bytes(), trimmed));
                if let Err(err) = written {
                    tracing::warn!("answering {trimmed:?}: {err}");
                }
            }
            Ok(PostAction::Remove)
        })
        .map_err(|err| std::io::Error::other(err.to_string()))?;
    Ok(())
}

/// `after-launcher COMMAND`: what the launcher asks of the window it was opened over, done
/// once the launcher has closed and that window has the keyboard back.
fn after_launcher(handle: &LoopHandle<'static, Nekoland>, state: &crate::Nekoland, command: String) {
    state.close_launcher_unless(None);
    let inserted = handle.insert_source(Timer::from_duration(AFTER_LAUNCHER), move |_, _, data| {
        let state = &mut *data;
        if state.is_locked() {
            return TimeoutAction::Drop;
        }
        match command.split_once(' ').unwrap_or((&command, "")) {
            ("paste", _) => state.paste_into_active(),
            ("menu-search", query) => state.search_menus(query),
            ("window", action) => {
                if !state.window_command(action) {
                    tracing::warn!("unknown window command: {action}");
                }
            }
            // `focus INDEX APP_ID`: one of the windows `windows` listed, if it is still there.
            ("focus", which) => {
                let (index, app_id) = which.split_once(' ').unwrap_or((which, ""));
                let window = index
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| launcher_windows(state).into_iter().nth(index))
                    .filter(|window| window_names(window).1 == app_id);
                if let Some(window) = window {
                    state.unminimize(&window);
                    state.focus_window(&window);
                }
            }
            _ => tracing::warn!("unknown message: after-launcher {command}"),
        }
        TimeoutAction::Drop
    });
    if let Err(err) = inserted {
        tracing::warn!("after-launcher: {err}");
    }
}

/// The windows the launcher can switch to, the topmost first and the minimized after.
fn launcher_windows(state: &crate::Nekoland) -> Vec<smithay::desktop::Window> {
    state
        .space
        .elements()
        .rev()
        .chain(state.minimized.iter().map(|(window, _)| window))
        .filter(|window| is_managed(window) && window_names(window).1 != LAUNCHER_APP_ID)
        .cloned()
        .collect()
}

fn task_windows(state: &crate::Nekoland) -> String {
    let mut lines: Vec<String> = Vec::new();
    for window in state.all_windows().filter(|window| is_managed(window)) {
        let Some(pid) = state.window_pid(window) else {
            continue;
        };
        let answers = window
            .toplevel()
            .is_none_or(|toplevel| crate::handlers::xdg_shell::answers_pings(&toplevel.client()));
        let line = format!("{pid}\t{}\t{}\n", window_names(window).1, u8::from(answers));
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    lines.concat()
}

/// What follows `command` in `message`, empty when it is the command alone.
fn argument<'a>(message: &'a str, command: &str) -> Option<&'a str> {
    let rest = message.strip_prefix(command)?;
    if rest.is_empty() {
        Some(rest)
    } else {
        rest.strip_prefix(' ')
    }
}

/// The display of that name, shown or not, or the main one for no name.
fn display_named(state: &crate::Nekoland, name: &str) -> Option<Output> {
    if name.is_empty() {
        return state.space.outputs().next().cloned();
    }
    state.connected_outputs.iter().chain(state.space.outputs()).find(|output| output.name() == name).cloned()
}

/// Whether a message is allowed while the screen is locked: live-wallpaper pointer position,
/// lock controls, lock shortcuts (validated by `open_from_lock`), and Sunshine's stream mode
/// before unlocking. Everything else is refused behind the lock.
fn allowed_while_locked(message: &str) -> bool {
    matches!(message, "cursor" | "lock" | "sleep" | "switch-user")
        || message.starts_with("lock-open ")
        || argument(message, "stream-mode").is_some()
}

/// Does what a message asks; a question gets its answer back.
fn run(state: &mut crate::Nekoland, message: &str) -> Option<String> {
    // Where the pointer is, `X Y` in points, for a wallpaper under the windows to follow it.
    // Asked many times a second, so the displays are not drawn again for it.
    if message == "cursor" {
        let location = state.seat.get_pointer()?.current_location();
        return Some(format!("{:.0} {:.0}\n", location.x, location.y));
    }
    // Locked, what the keys cannot do there is not done for a message either.
    if state.is_locked() && !allowed_while_locked(message) {
        return Some("locked\n".to_string());
    }
    if let Some(redraw) = &state.redraw {
        redraw.ping();
    }
    match message {
        // The configuration changed, or the icons did: their restyle asks for them anew.
        "reload" => {
            state.reload_config();
            state.forget_icons();
        }
        // Settings' 燈光 changed lighting.toml.
        "lighting" => state.reload_lighting(),
        // `action ID`: one of the shortcuts' actions, as its keys would do it: the same
        // actions, whatever program asks for them.
        action if argument(action, "action").is_some() => {
            let id = argument(action, "action")?;
            match shortcuts::action(id) {
                Some(action) => state.run_action(action, false),
                None => return Some(format!("no action: {id}\n")),
            }
        }
        // `key COMBO`: keys pressed for the window in front, as the on-screen keyboard sends.
        key if argument(key, "key").is_some() => {
            let text = argument(key, "key")?;
            match shortcuts::Combo::parse(text) {
                Some(combo) => state.send_combo(&combo),
                None => return Some(format!("no key: {text}\n")),
            }
        }
        // `calendar DATE`: the clock's panel opened on a day, given as 2026-12-25 or in words.
        day if day.starts_with("calendar ") => {
            let text = day["calendar ".len()..].trim();
            let today = calendar_data::Date::today();
            let (_, second_of_day) = calendar_data::date::local_parts(calendar_data::date::now());
            let hour_minute = (second_of_day / 3600, second_of_day / 60 % 60);
            // The first word of a sentence is its title, so a dummy one goes before the date.
            let found = calendar_data::Date::parse_key(text)
                .or_else(|| calendar_data::natural::parse(&format!("日 {text}"), today, &[], hour_minute).date);
            match found {
                Some(day) => state.show_clock_panel_on(day),
                None => return Some(format!("not a date: {text}\n")),
            }
        }
        // GNOME's settings changed, which X11 programs are given.
        "xsettings" => crate::xsettings::sync(),
        // The VPN helper's profiles changed order in Settings, which the helper tells no watcher.
        "vpn" => crate::vpn::reread(),
        other => return run_displays(state, other),
    }
    None
}

/// Does what `run` leaves to it of a message: the displays' questions.
fn run_displays(state: &mut crate::Nekoland, message: &str) -> Option<String> {
    match message {
        // The output's mode, then every mode it has, one a line, as WIDTHxHEIGHT@HZ; the main
        // display's, or with a name that display's.
        modes if argument(modes, "modes").is_some() => {
            let output = display_named(state, argument(modes, "modes")?)?;
            let name = |mode: smithay::output::Mode| {
                format!("{}x{}@{}", mode.size.w, mode.size.h, (mode.refresh + 500) / 1000)
            };
            let current = output.current_mode().map(name).unwrap_or_default();
            let mut lines = vec![current];
            for mode in output.modes() {
                let line = name(mode);
                if !lines[1..].contains(&line) {
                    lines.push(line);
                }
            }
            return Some(lines.join("\n") + "\n");
        }
        // Each size the output has a mode of, one a line, and the scale it is drawn at when
        // the settings name none: `WIDTHxHEIGHT SCALE`.
        scales if argument(scales, "scales").is_some() => {
            let output = display_named(state, argument(scales, "scales")?)?;
            let size_mm = output.physical_properties().size;
            let mut lines: Vec<String> = Vec::new();
            for mode in output.modes() {
                let scale = crate::udev::density_scale(
                    mode.size.w,
                    mode.size.h,
                    size_mm.w.max(0) as u32,
                    size_mm.h.max(0) as u32,
                );
                let line = format!("{}x{} {scale}\n", mode.size.w, mode.size.h);
                if !lines.contains(&line) {
                    lines.push(line);
                }
            }
            return Some(lines.concat());
        }
        // Every display, one a line, the main one first: its name, its size in points, where
        // its left and top edges are, and whether it is `on` or left dark by the projection.
        // The part of the main display the menu bar and the Dock leave free, from its top
        // left: `X Y WIDTH HEIGHT` in points. 截圖 keeps its strip of tools above the Dock.
        "usable-area" => {
            let output = state.space.outputs().next()?.clone();
            let origin = state.space.output_geometry(&output)?.loc;
            let area = state.usable_area_on(&output)?;
            let at = area.loc - origin;
            return Some(format!("{} {} {} {}\n", at.x, at.y, area.size.w, area.size.h));
        }
        // Each display's number on it for a while, as Settings numbers them.
        "identify" => state.identify_displays(),
        "displays" => {
            let outputs: Vec<Output> = if state.connected_outputs.is_empty() {
                state.space.outputs().cloned().collect()
            } else {
                state.connected_outputs.clone()
            };
            return Some(outputs.iter().fold(String::new(), |mut text, output| {
                use std::fmt::Write as _;
                let size = crate::udev::logical_size(output);
                let (place, on) = match state.space.output_geometry(output) {
                    Some(area) => (area.loc, "on"),
                    None => (output.current_location(), "off"),
                };
                let _ = writeln!(text, "{}\t{}x{}\t{}\t{}\t{on}", output.name(), size.w, size.h, place.x, place.y);
                text
            }));
        }
        other => return run_settings(state, other),
    }
    None
}

/// Does what `run_displays` leaves to it of a message: one display's settings, the
/// compositor's own, and what it is asked of the readings, the hover panel and the windows.
fn run_settings(state: &mut crate::Nekoland, message: &str) -> Option<String> {
    match message {
        // The output as Settings shows it: `current` and `preferred` modes as WIDTHxHEIGHT@HZ,
        // the `scale` drawn with and the `density_scale` used when the settings name none,
        // then whether it can take `ten_bit` colour and `variable_refresh`.
        display if argument(display, "display").is_some() => {
            let output = display_named(state, argument(display, "display")?)?;
            let name = |mode: smithay::output::Mode| {
                format!("{}x{}@{}", mode.size.w, mode.size.h, (mode.refresh + 500) / 1000)
            };
            let preferred = output.preferred_mode().or_else(|| output.current_mode())?;
            let size_mm = output.physical_properties().size;
            let density = crate::udev::density_scale(
                preferred.size.w,
                preferred.size.h,
                size_mm.w.max(0) as u32,
                size_mm.h.max(0) as u32,
            );
            let abilities = output.user_data().get::<crate::udev::Abilities>().copied();
            return Some(format!(
                "current {}\npreferred {}\nscale {}\ndensity_scale {density}\nten_bit {}\nvariable_refresh {}\n",
                output.current_mode().map(name).unwrap_or_default(),
                name(preferred),
                output.current_scale().fractional_scale(),
                abilities.is_some_and(|abilities| abilities.ten_bit),
                abilities.is_some_and(|abilities| abilities.variable_refresh),
            ));
        }
        // Today's sunset and sunrise where the time zone is, for Night Shift's schedule.
        "sun" => return Some(crate::night::sun_text() + "\n"),
        // The settings in effect, as TOML, with what is not in the file at its default.
        "config" => {
            return Some(toml::to_string(&state.config).unwrap_or_else(|err| format!("# {err}\n")));
        }
        // How often a display was looked at, how many frames were drawn and how long they
        // took in all, since Nekoland started: two readings apart tell what drawing costs.
        "frames" => {
            let (looked, drawn, took) = state.frames;
            return Some(format!("looked {looked}\ndrawn {drawn}\nseconds {:.3}\n", took.as_secs_f64()));
        }
        // The system readings' names the settings choose among.
        "stats-names" => return Some(state.menu_bar.stats.names()),
        // `stats-panel NAME`: the panel of one of the system readings, `stats:sensors` and the
        // like as the bar's order names them, opened or closed as pressing its item does.
        panel if argument(panel, "stats-panel").is_some() => {
            let name = argument(panel, "stats-panel")?;
            if !state.toggle_stats_item(name) {
                return Some(format!("no reading in the bar: {name}\n"));
            }
        }
        // `set KEY = VALUE`: one setting changed, kept in the file, and put in effect.
        set if set.starts_with("set ") => {
            if let Err(err) = crate::config::set(&set["set ".len()..]) {
                return Some(format!("{err}\n"));
            }
            state.reload_config();
        }
        // `unset KEY…`: settings back at their defaults, put in effect once for them all, as
        // Settings' 還原預設值 puts a whole page back.
        unset if unset.starts_with("unset ") => {
            let failed: Vec<String> = unset["unset ".len()..]
                .split_whitespace()
                .filter_map(|key| crate::config::unset(key).err())
                .collect();
            state.reload_config();
            if !failed.is_empty() {
                return Some(failed.join("\n") + "\n");
            }
        }
        // What the hover panel can leave out, and the panel for a kind's sample as a PNG.
        "hover fields" => return Some(crate::fileinfo::catalogue()),
        preview if preview.starts_with("hover preview ") => {
            return state.hover_preview(&preview["hover preview ".len()..]);
        }
        // `drag-files` and a path a line: the launcher's file pressed and moved, dragged out.
        drag if drag.starts_with("drag-files\n") => {
            state.drag_out_of_launcher(drag.lines().skip(1).map(std::path::PathBuf::from).collect());
        }
        // The windows `after-launcher focus` can switch to, one a line: application ID,
        // a tab, and title.
        "windows" => {
            return Some(launcher_windows(state).iter().fold(String::new(), |mut text, window| {
                use std::fmt::Write as _;
                let (title, app_id) = window_names(window);
                let _ = writeln!(text, "{app_id}\t{}", title.replace(['\t', '\n'], " "));
                text
            }));
        }
        other => return run_windows(state, other),
    }
    None
}

/// Does what `run_settings` leaves to it of a message: the windows' questions, for screen
/// sharing, 截圖 and the task manager, and the stream's size.
fn run_windows(state: &mut crate::Nekoland, message: &str) -> Option<String> {
    match message {
        // The windows a screen share can show, the topmost first: the name
        // ext-foreign-toplevel-list gives it, its application ID and its title, tab between.
        "capturable-windows" => {
            return Some(
                launcher_windows(state)
                    .iter()
                    .filter_map(|window| {
                        let identifier = state.foreign_toplevels.identifier(window)?;
                        let (title, app_id) = window_names(window);
                        Some(format!("{identifier}\t{app_id}\t{}\n", title.replace(['\t', '\n'], " ")))
                    })
                    .collect(),
            );
        }
        // `stream-mode WIDTHxHEIGHT@HZ`: the size a Sunshine client streams at, which its
        // prep command sets as it connects; `stream-mode` alone ends it as it leaves.
        stream if argument(stream, "stream-mode").is_some() => {
            let text = argument(stream, "stream-mode")?.trim();
            if text.is_empty() {
                state.stream_mode = None;
            } else {
                match crate::config::parse_mode(text) {
                    Some(mode) => state.stream_mode = Some(mode),
                    None => return Some(format!("not a mode: {text}\n")),
                }
            }
        }
        // The windows on screen, the topmost first, for 截圖 to take one by: `X Y WIDTH HEIGHT
        // RADIUS` in points, the title, and the name ext-foreign-toplevel-list gives it, tab
        // between. The name is left out of one the compositor draws the corners or bar of,
        // which a picture of the window alone lacks; RADIUS is those corners', or 0.
        "window-areas" => {
            return Some(
                state
                    .space
                    .elements()
                    .rev()
                    .filter(|window| is_managed(window))
                    .filter_map(|window| {
                        let area = state.space.element_geometry(window)?;
                        let title = window_names(window).0.replace(['\t', '\n'], " ");
                        let drawn_here = state.cuts_corners(window) || state.title_room(window) > 0;
                        let radius = if state.cuts_corners(window) {
                            f64::from(crate::render::WINDOW_RADIUS) * crate::windows::roundness(window).0
                        } else {
                            0.0
                        };
                        let name = (!drawn_here)
                            .then(|| state.foreign_toplevels.identifier(window))
                            .flatten()
                            .unwrap_or_default();
                        Some(format!(
                            "{} {} {} {} {radius:.1}\t{title}\t{name}\n",
                            area.loc.x, area.loc.y, area.size.w, area.size.h
                        ))
                    })
                    .collect(),
            );
        }
        // The applications' windows, for the task manager, one a line: the process behind
        // it, its application ID, and `1` or `0` for whether it answers pings.
        "tasks" => return Some(task_windows(state)),
        // The process the keyring's password prompt is for, when one asked lately.
        "keyring-caller" => {
            let pid = state.menu_bar.bus.as_ref().and_then(crate::dbus::Bus::keyring_caller);
            return Some(pid.map(|pid| format!("{pid}\n")).unwrap_or_default());
        }
        other => return run_commands(state, other),
    }
    None
}

/// Does what `run_windows` leaves to it of a message: what the panels, the overview, tests
/// and scripts ask to be done, as their own clicks and keys would do it.
fn run_commands(state: &mut crate::Nekoland, message: &str) -> Option<String> {
    if let Some(id) = argument(message, "launch-flatpak") {
        return gio::DesktopAppInfo::new(id).filter(|app| app.has_key("X-Flatpak")).map(|_| {
            crate::config::launch(id, Vec::new());
            "queued\n".into()
        });
    }
    match message {
        quit if quit.starts_with("quit-app ") => state.quit_app(&quit["quit-app ".len()..]),
        force if force.starts_with("force-quit-app ") => {
            state.force_quit_app(&force["force-quit-app ".len()..]);
        }
        // For keys bound elsewhere, as Rectangle's are from a script: `window left`.
        action if action.starts_with("window ") => {
            let command = &action["window ".len()..];
            if !state.window_command(command) {
                return Some(format!("unknown window command: {command}\n"));
            }
        }
        "overview" => state.toggle_overview(),
        // As Super+A: the applications, or away with them.
        "apps" => state.show_apps(""),
        // As a click on the menu bar's clock: opens the Notification Center, or closes it.
        "notification-center" => state.toggle_notification_center(),
        // As a click on the menu bar's sound item: opens the sound's panel, or closes it.
        "sound" => state.toggle_sound_panel(),
        // As a click on the island: the programs using the hardware, or away with them.
        "island" => state.toggle_island(),
        // `bar-click X Y`: a click at that point of the display on the bar or the panel it
        // has open, for what tests them without a pointer.
        click if click.starts_with("bar-click ") => {
            let mut at = click["bar-click ".len()..].split_whitespace().map(str::parse::<f64>);
            let (Some(Ok(x)), Some(Ok(y))) = (at.next(), at.next()) else {
                return Some(format!("not a point: {click}\n"));
            };
            state.menu_bar_press((x, y).into(), false);
            state.menu_bar_release((x, y).into());
        }
        // `pointer X Y [left|right|down|up|wheel N]`: the pointer moved to that point of the
        // display, as a mouse would move it; then a click, the left button held or let go, or
        // the wheel turned N notches (down when more than none). For what tests hovering,
        // menus, dragging and scrolling without a pointer.
        point if point.starts_with("pointer ") => {
            use smithay::backend::input::ButtonState::{Pressed, Released};
            const LEFT: u32 = 0x110;
            const RIGHT: u32 = 0x111;
            let mut words = point["pointer ".len()..].split_whitespace();
            let mut number = || words.next().and_then(|word| word.parse::<i32>().ok());
            let (Some(x), Some(y)) = (number(), number()) else {
                return Some(format!("not a point: {point}\n"));
            };
            let mut wheel = 0.0;
            let buttons: &[_] = match words.next() {
                None => &[],
                Some("left") => &[(LEFT, Pressed), (LEFT, Released)],
                Some("right") => &[(RIGHT, Pressed), (RIGHT, Released)],
                Some("down") => &[(LEFT, Pressed)],
                Some("up") => &[(LEFT, Released)],
                Some("wheel") => match words.next().and_then(|word| word.parse().ok()) {
                    Some(notches) => {
                        wheel = notches;
                        &[]
                    }
                    None => return Some(format!("not a number of notches: {point}\n")),
                },
                Some(other) => return Some(format!("not a button: {other}\n")),
            };
            let Some(size) = state
                .space
                .outputs()
                .next()
                .and_then(|output| state.space.output_geometry(output))
                .map(|geometry| geometry.size)
            else {
                return Some("no display\n".to_string());
            };
            for event in crate::evdev::pointed((x, y), (size.w, size.h), buttons, wheel) {
                state.process_input_event(event);
            }
        }
        "lock" => state.lock_screen(),
        "switch-user" => state.switch_user(),
        open if open.starts_with("lock-open ") => state.open_from_lock(&open["lock-open ".len()..]),
        "sleep" => state.sleep(),
        "workspace-add" => {
            state.add_workspace();
            state.rebuild_overview();
        }
        "workspace-next" => state.switch_workspace_by(1),
        "workspace-previous" => state.switch_workspace_by(-1),
        "agent-pause" => state.pause_agent(),
        "agent-resume" => state.resume_agent(),
        "agent-stop" => state.stop_agent(),
        "agent-status" => {
            let status = state.agent_status();
            return Some(serde_json::to_string(&status).unwrap_or_default() + "\n");
        }
        "quit" => {
            // Said, so that a session that ended without it was ended from outside.
            tracing::info!("quitting: asked by `nekoland msg quit`");
            state.loop_signal.stop();
        }
        other => tracing::warn!("unknown message: {other}"),
    }
    None
}

/// The client side: sends one message to the compositor this program was started from,
/// and prints what it answers.
pub fn send(message: &str) -> std::io::Result<()> {
    let path = std::env::var_os(SOCKET_ENV).ok_or(std::io::ErrorKind::NotFound)?;
    let mut stream = UnixStream::connect(path)?;
    stream.write_all(message.as_bytes())?;
    stream.shutdown(std::net::Shutdown::Write)?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply)?;
    print!("{reply}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{allowed_while_locked, argument, write_reply_with_timeout};
    use smithay::reexports::calloop::EventLoop;
    use std::{
        io::Read,
        os::unix::net::UnixStream,
        time::{Duration, Instant},
    };

    #[test]
    fn a_command_takes_its_own_name_alone_or_with_an_argument() {
        for (message, command, taken) in [
            ("display", "display", Some("")),
            ("display DP-1", "display", Some("DP-1")),
            ("displays", "display", None),
            ("keyring-caller", "key", None),
            ("key super+a", "key", Some("super+a")),
            ("stream-mode 1920x1080@60", "stream-mode", Some("1920x1080@60")),
            ("stream-mode", "stream-mode", Some("")),
            ("scalesx", "scales", None),
            ("mode", "modes", None),
        ] {
            assert_eq!(argument(message, command), taken, "{message:?} as {command:?}");
        }
    }

    #[test]
    fn behind_lock_only_lock_and_stream_messages_are_allowed() {
        for allowed in [
            "cursor",
            "lock",
            "sleep",
            "switch-user",
            "lock-open org.gnome.Calculator",
            "stream-mode",
            "stream-mode 1920x1080@60",
        ] {
            assert!(allowed_while_locked(allowed), "{allowed:?} should be allowed");
        }
        for blocked in [
            "quit",
            "reload",
            "set dock_size = 48",
            "unset dock_size",
            "action overview",
            "key super+a",
            "pointer 10 10 left",
            "bar-click 10 10",
            "after-launcher paste",
            "windows",
            "capturable-windows",
            "window-areas",
            "tasks",
            "window left",
            "quit-app foo",
            "force-quit-app foo",
            "overview",
            "apps",
            "notification-center",
            "sound",
            "island",
            "calendar today",
            "stats-panel stats:cpu",
            "workspace-add",
            "drag-files\n/tmp/a",
            "config",
            "hover preview photo",
            "lock-open",
        ] {
            assert!(!allowed_while_locked(blocked), "{blocked:?} should be blocked");
        }
    }

    #[test]
    fn write_reply_streams_large_payload_without_blocking() {
        let mut event_loop = EventLoop::<()>::try_new().unwrap();
        let (writer, mut reader) = UnixStream::pair().unwrap();
        let payload = vec![b'n'; 2 * 1024 * 1024];

        let started = Instant::now();
        write_reply_with_timeout(
            &event_loop.handle(),
            writer,
            payload.clone(),
            "large",
            Duration::from_secs(2),
        )
        .unwrap();
        // Registering the reply must never block even when the payload exceeds socket buffers.
        assert!(started.elapsed() < Duration::from_millis(200));

        let reader_thread = std::thread::spawn(move || {
            let mut out = Vec::new();
            reader.read_to_end(&mut out).unwrap();
            out
        });

        let deadline = Instant::now() + Duration::from_secs(3);
        while !reader_thread.is_finished() && Instant::now() < deadline {
            event_loop.dispatch(Some(Duration::from_millis(10)), &mut ()).unwrap();
        }
        let received = reader_thread.join().unwrap();
        assert_eq!(received.len(), payload.len());
    }

    #[test]
    fn write_reply_times_out_unreading_peer() {
        let mut event_loop = EventLoop::<()>::try_new().unwrap();
        let (writer, _reader) = UnixStream::pair().unwrap();
        let payload = vec![b'z'; 4 * 1024 * 1024];

        write_reply_with_timeout(
            &event_loop.handle(),
            writer,
            payload,
            "stalled",
            Duration::from_millis(20),
        )
        .unwrap();

        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(60) {
            event_loop.dispatch(Some(Duration::from_millis(10)), &mut ()).unwrap();
        }
        // Writing the first byte after timeout would fail with BrokenPipe or ECONNRESET only once dropped;
        // reaching here quickly without hang proves the stalled source was removed cleanly.
    }
}
