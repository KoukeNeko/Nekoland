//! The screen lock. A locker, nekoland-lock unless the configuration names another, asks for it
//! through ext-session-lock; while it holds it, only its surfaces are drawn and take input,
//! and only it lets go. Nekoland starts the locker from the menu, Super+L,
//! `nekoland msg lock`, before sleeping, and after `lock_after` seconds without input,
//! unless a program such as a video player keeps the screen awake.

use std::time::{Duration, Instant};

use smithay::{
    delegate_idle_inhibit, delegate_session_lock,
    desktop::{layer_map_for_output, LayerSurface, Window, WindowSurfaceType},
    input::keyboard::{FilterResult, Keysym},
    output::Output,
    reexports::{
        calloop::{
            timer::{TimeoutAction, Timer},
            LoopHandle,
        },
        wayland_protocols::ext::session_lock::v1::server::ext_session_lock_v1::ExtSessionLockV1,
        wayland_server::{
            protocol::{wl_output::WlOutput, wl_surface::WlSurface},
            Resource,
        },
    },
    utils::{Logical, Point, SERIAL_COUNTER},
    wayland::{
        idle_inhibit::IdleInhibitHandler,
        session_lock::{LockSurface, SessionLockHandler, SessionLockManagerState, SessionLocker},
    },
};

use crate::{
    config,
    focus::KeyFocus,
    text::named_icon,
    windows::{key_focus_of, window_names},
    Nekoland,
};

/// How often the time without input is looked at.
const IDLE_CHECK: Duration = Duration::from_secs(5);
/// How long a locker is given to lock the screen before another may be started.
const LOCKER_START: Duration = Duration::from_secs(3);
/// How long sleep waits for a locker to lock: one that locks later is not followed by sleep,
/// which would come as a surprise then.
const SLEEP_LOCK_WAIT: Duration = Duration::from_secs(10);
/// The longest sleep waits for every display to show the lock: one turned off shows nothing.
const LOCKED_FRAME_WAIT: Duration = Duration::from_secs(1);
/// The layer namespaces of live wallpapers, Nekoland Paper Engine's renderers, which alone of
/// what is under the windows the lock shows: any other may show what the lock hides.
const LIVE_WALLPAPERS: [&str; 2] = ["linux-wallpaperengine", "nekoland-paper-engine"];

/// Whether `surface` is a live wallpaper.
pub fn is_live_wallpaper(surface: &LayerSurface) -> bool {
    LIVE_WALLPAPERS.contains(&surface.namespace())
}

pub struct Lock {
    /// The locker's hold on the session.
    lock: ExtSessionLockV1,
    /// The locker's surfaces, each with the output it covers.
    pub surfaces: Vec<(Output, LockSurface)>,
    /// The lock's shortcut opened without the password: its windows, and only they, stand
    /// above the lock until they close.
    guest: Option<String>,
    /// When, since boot, the shortcut was asked for. Only windows of a process started since
    /// are its: one running before, as a program kept open with no windows or another naming
    /// itself as the shortcut's app, would show what the lock hides.
    guest_since: Duration,
    /// Whether it has shown a window yet: once its last one closes, it is let go.
    guest_shown: bool,
    /// When it locked, which the displays' going dark while locked counts from.
    since: Instant,
}

impl Lock {
    /// False once the locker has gone without unlocking: the screen stays locked, and
    /// another locker may take over.
    pub fn held(&self) -> bool {
        self.lock.is_alive()
    }
}

/// Where the notifications that came in while locked are kept for nekoland-lock to show, one
/// to a line: the program, a tab, what it says. Only in the user's own runtime directory: a
/// shared one such as /tmp would let others read them or plant a link in their place.
fn locker_notices() -> Option<std::path::PathBuf> {
    Some(std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("nekoland-lock-notices"))
}

/// Nekoland's own folder in the state folder, which outlives Nekoland ending, the login with
/// it and a restart.
fn state_folder() -> Option<std::path::PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| Some(std::path::PathBuf::from(std::env::var_os("HOME")?).join(".local/state")))?;
    Some(state.join("nekoland"))
}

/// Where nekoland-lock counts the wrong PINs of a lock, so that a locker started again, or
/// after a restart, does not get fresh tries. Only an unlock clears it.
fn locker_pin_tries() -> Option<std::path::PathBuf> {
    Some(state_folder()?.join("pin-tries"))
}

/// Where nekoland-lock counts the unknown fingers of a lock, as it does the wrong PINs.
fn locker_finger_misses() -> Option<std::path::PathBuf> {
    Some(state_folder()?.join("finger-misses"))
}

/// Marks the session at the computer locked, from its lock to its unlock, in the state folder.
/// Settings' autologin looks for it too, in crates/ui/src/settings/users.rs.
fn locked_marker() -> Option<std::path::PathBuf> {
    Some(state_folder()?.join("locked"))
}

/// The same mark again in the person's own folder that Settings' autologin makes in
/// /var/lib/nekoland, where root sees it before login: a home folder encrypted until then
/// hides the first from getty. Only where that folder is; the first is the one read here.
fn system_locked_marker() -> Option<std::path::PathBuf> {
    Some(std::path::Path::new("/var/lib/nekoland").join(std::env::var_os("USER")?).join("locked"))
}

/// Whether the session at the computer ended locked. When it did not, a copy left in
/// /var/lib, as after the state folder was cleared, goes too: it would keep autologin off.
pub fn ended_locked() -> bool {
    let ended = locked_marker().is_some_and(|path| path.exists());
    if !ended {
        if let Some(path) = system_locked_marker() {
            let _ = std::fs::remove_file(path);
        }
    }
    ended
}

/// The time since boot, as /proc/uptime has it.
fn since_boot() -> Option<Duration> {
    let uptime = std::fs::read_to_string("/proc/uptime").ok()?;
    Duration::try_from_secs_f64(uptime.split_whitespace().next()?.parse().ok()?).ok()
}

/// When, since boot, a process started: the 22nd field of its stat, in clock ticks.
fn process_started(pid: i32) -> Option<Duration> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The program's name, in parentheses, may hold spaces; what follows it is field 3 on.
    let ticks: u64 = stat.rsplit_once(')')?.1.split_whitespace().nth(19)?.parse().ok()?;
    let per_second = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).ok().filter(|&hz| hz > 0)?;
    Some(Duration::from_millis(ticks * 1000 / per_second))
}

pub fn tell_locker(app: &str, said: &str) {
    use std::io::Write;
    let plain = |words: &str| words.replace(['\t', '\n', '\r'], " ");
    let Some(path) = locker_notices() else { return };
    let line = format!("{}\t{}\n", plain(app), plain(said));
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| file.write_all(line.as_bytes()));
    if let Err(err) = written {
        tracing::warn!("{}: {err}", path.display());
    }
}

impl Nekoland {
    /// Starts the locker, unless one holds the screen already. swaylock is given the
    /// wallpaper, as the desktop has it; nekoland-lock reads it itself.
    /// A frame drawn while locked has reached `output`; the computer sleeps once every
    /// display has one.
    pub fn locked_frame_shown(&mut self, output: &Output) {
        let Some(unshown) = self.unshown_locked.as_mut() else {
            return;
        };
        unshown.remove(&output.name());
        if unshown.is_empty() {
            self.suspend_once_locked();
        }
    }

    /// Sleeps, once, for the sleep that waited for the lock to be shown; logind, when it
    /// was already putting the computer to sleep, goes on with it instead.
    fn suspend_once_locked(&mut self) {
        if self.unshown_locked.take().is_some() && !crate::power::let_sleep() {
            config::spawn("systemctl suspend");
        }
    }

    pub fn lock_screen(&mut self) {
        // One started a moment ago is still coming up.
        let starting = self.locker_started.is_some_and(|at| at.elapsed() < LOCKER_START);
        if starting || self.lock.as_ref().is_some_and(Lock::held) {
            return;
        }
        self.locker_started = Some(Instant::now());
        self.draw_lock_shortcuts();
        if let Some(path) = locker_notices() {
            if let Err(err) = std::fs::remove_file(&path) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!("{}: {err}", path.display());
                }
            }
        }
        let mut command = self.config.lock.clone();
        // A live wallpaper shows under nekoland-lock, when it shows the desktop's wallpaper.
        self.lock_live = !self.greeter
            && command.contains("nekoland-lock")
            && self.config.lock_wallpaper
            && self.config.lock_wallpaper_file.is_empty()
            && self.config.lock_wallpaper_folder.is_empty()
            && self
                .space
                .outputs()
                .any(|output| layer_map_for_output(output).layers().any(is_live_wallpaper));
        if self.lock_live {
            command = format!("export NEKOLAND_LIVE_WALLPAPER=1; {command}");
        }
        if let Some(wallpaper) = self.config.wallpaper.as_ref().filter(|_| command.starts_with("swaylock")) {
            let home = std::env::var("HOME").unwrap_or_default();
            let path = wallpaper.replacen('~', &home, 1);
            let mode = self.config.wallpaper_mode.name();
            command += &format!(" -i {} -s {mode}", config::quote(&path));
        }
        // In a process group of its own, as config::spawned starts it otherwise, so that one
        // that never locks can be ended with whatever its shell started.
        // greetd may supply no PATH. Start the bundled login client beside the compositor.
        let mut shell = if self.greeter {
            let client = std::env::current_exe()
                .map(|exe| exe.with_file_name("nekoland-lock"))
                .unwrap_or_else(|_| "/usr/local/bin/nekoland-lock".into());
            command = format!("{} --greeter", client.display());
            let mut login = std::process::Command::new(client);
            login.arg("--greeter");
            login
        } else {
            let mut shell = std::process::Command::new("/bin/sh");
            shell.arg("-c").arg(&command);
            shell
        };
        std::os::unix::process::CommandExt::process_group(&mut shell, 0);
        crate::xsettings::set_qt_style(&mut shell);
        self.locker = match shell.spawn() {
            Ok(mut child) => {
                let ended = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                let marked = ended.clone();
                let pid = child.id();
                let waited = std::thread::Builder::new().name("nekoland-locker".into()).spawn(move || {
                    let _ = child.wait();
                    marked.store(true, std::sync::atomic::Ordering::Release);
                });
                waited.inspect_err(|err| tracing::warn!("locker {pid} not waited for: {err}")).ok().map(|_| (pid, ended))
            }
            Err(err) => {
                tracing::warn!("{command}: {err}");
                None
            }
        };
    }

    /// The locker's surface on an output.
    /// Sizes the lock's surfaces to their displays again, after a display's size changed.
    pub fn fit_lock_to_displays(&mut self) {
        let Some(lock) = &self.lock else {
            return;
        };
        for (output, surface) in &lock.surfaces {
            let Some(geometry) = self.space.output_geometry(output) else {
                continue;
            };
            let size = (geometry.size.w as u32, geometry.size.h as u32).into();
            if surface.with_pending_state(|state| state.size) != Some(size) {
                surface.with_pending_state(|state| state.size = Some(size));
                surface.send_configure();
            }
        }
    }

    pub fn lock_surface(&self, output: &Output) -> Option<&LockSurface> {
        let lock = self.lock.as_ref()?;
        lock.surfaces
            .iter()
            .find(|(on, surface)| on == output && surface.alive())
            .map(|(_, surface)| surface)
    }

    /// The windows of the shortcut opened over the lock, back to front.
    pub fn lock_guests(&self) -> Vec<Window> {
        let Some(lock) = self.lock.as_ref() else {
            return Vec::new();
        };
        let Some(guest) = lock.guest.as_deref() else {
            return Vec::new();
        };
        // X11 windows all come through XWayland, which started before: none is a guest.
        let started_since = |window: &Window| {
            window
                .toplevel()
                .and_then(|toplevel| toplevel.wl_surface().client())
                .and_then(|client| client.get_credentials(&self.display_handle).ok())
                .and_then(|credentials| process_started(credentials.pid))
                .is_some_and(|started| started >= lock.guest_since)
        };
        self.space
            .elements()
            .filter(|window| window_names(window).1.eq_ignore_ascii_case(guest))
            .filter(|window| started_since(window))
            .cloned()
            .collect()
    }

    /// `nekoland msg lock-open APP`, from the lock's shortcuts: only an app set as one opens.
    /// Locked, it opens over the lock if the shortcuts need no password; unlocked, as the
    /// lock let go with the password given, it simply opens.
    pub fn open_from_lock(&mut self, app_id: &str) {
        if !self.config.lock_shortcuts.iter().any(|shortcut| shortcut == app_id) {
            return tracing::warn!("lock-open: {app_id} is not a lock shortcut");
        }
        if let Some(lock) = self.lock.as_mut() {
            if !self.config.lock_shortcuts_unlocked {
                return;
            }
            lock.guest = Some(app_id.to_string());
            lock.guest_shown = false;
            let Some(now) = since_boot() else {
                return tracing::warn!("lock-open: no uptime to tell the shortcut's windows by");
            };
            lock.guest_since = now;
        }
        self.launch_app(app_id);
    }

    /// The shortcuts' icons, for nekoland-lock, which has no icon themes of its own to find
    /// them in: `nekoland-lock-shortcut-0.png` and `-1.png` in the runtime directory.
    pub fn draw_lock_shortcuts(&mut self) {
        let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from) else {
            return;
        };
        // As many as nekoland-lock shows in a row.
        for at in 0..6 {
            let file = runtime.join(format!("nekoland-lock-shortcut-{at}.png"));
            let icon = self
                .config
                .lock_shortcuts
                .get(at)
                .cloned()
                .and_then(|app_id| self.apps.info(&app_id).icon_name.clone())
                .and_then(|name| named_icon(&name, "", 64, (1.0, 1.0, 1.0)));
            let written = match icon {
                Some(icon) => std::fs::File::create(&file)
                    .map_err(|err| err.to_string())
                    .and_then(|mut out| icon.write_to_png(&mut out).map_err(|err| err.to_string())),
                None => match std::fs::remove_file(&file) {
                    Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err.to_string()),
                    _ => Ok(()),
                },
            };
            if let Err(err) = written {
                tracing::warn!("{}: {err}", file.display());
            }
        }
    }

    /// While locked, what is under the pointer: the shortcut opened over the lock, else the
    /// locker's surface on that output, if any.
    pub fn lock_surface_under(&self, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
        for window in self.lock_guests().iter().rev() {
            // Where its surfaces are, as Space::element_under has it: its shadow is outside it.
            let location = self.space.element_location(window)? - window.geometry().loc;
            if let Some((surface, at)) = window.surface_under(pos - location.to_f64(), WindowSurfaceType::ALL) {
                return Some((surface, (at + location).to_f64()));
            }
        }
        let output = self.space.output_under(pos).next()?;
        let origin = self.space.output_geometry(output)?.loc.to_f64();
        Some((self.lock_surface(output)?.wl_surface().clone(), origin))
    }

    /// Keeps the keyboard on the locker, or on the shortcut opened over it.
    pub fn focus_lock(&mut self) {
        let guests = self.lock_guests();
        if let Some(lock) = self.lock.as_mut() {
            if !guests.is_empty() {
                lock.guest_shown = true;
            } else if lock.guest_shown {
                lock.guest = None;
            }
        }
        let guest = guests.last().map(key_focus_of);
        let focus = guest.or_else(|| self.lock.as_ref().and_then(|lock| {
            lock.surfaces
                .iter()
                .find(|(_, surface)| surface.alive())
                .map(|(_, surface)| KeyFocus::Wayland(surface.wl_surface().clone()))
        }));
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        // An input method holding the keyboard would take the password, or compose it into
        // something else: it is let go, and the locker gets the keys as typed.
        if keyboard.is_grabbed() {
            keyboard.unset_grab(self);
        }
        if keyboard.current_focus() != focus {
            keyboard.set_focus(self, focus, SERIAL_COUNTER.next_serial());
        }
    }

    /// A key while locked goes to the locker, but for switching the virtual terminal, which
    /// leaves the session behind the lock. Quitting is not let through: with autologin it
    /// would come back unlocked. Any key brings back a locker that went away.
    pub fn locked_key(&mut self, sym: Keysym, pressed: bool) -> FilterResult<()> {
        if pressed {
            if self.vt_key(sym) {
                return FilterResult::Intercept(());
            }
            // The Super key puts a shortcut opened over the lock back behind it, open, for
            // after the lock.
            if matches!(sym, Keysym::Super_L | Keysym::Super_R)
                && self.lock.as_mut().and_then(|lock| lock.guest.take()).is_some()
            {
                self.focus_lock();
                return FilterResult::Intercept(());
            }
            self.lock_screen();
        }
        self.focus_lock();
        FilterResult::Forward
    }
}

impl SessionLockHandler for Nekoland {
    fn lock_state(&mut self) -> &mut SessionLockManagerState {
        &mut self.protocols.session_lock
    }

    fn lock(&mut self, confirmation: SessionLocker) {
        // A second locker is refused: dropping its confirmation tells it so.
        if self.lock.as_ref().is_some_and(Lock::held) {
            return;
        }
        self.stop_agent();
        let lock = confirmation.ext_session_lock().clone();
        let surfaces = self.lock.take().map(|lock| lock.surfaces).unwrap_or_default();
        self.lock = Some(Lock { lock, surfaces, guest: None, guest_since: Duration::MAX, guest_shown: false, since: Instant::now() });
        self.must_lock = false;
        self.lighting.locked(true);
        if let Some(path) = locked_marker().filter(|_| self.keeps_lock) {
            let written = std::fs::create_dir_all(path.parent().unwrap_or(&path))
                .and_then(|()| std::fs::write(&path, ""));
            if let Err(err) = written {
                tracing::warn!("{}: {err}", path.display());
            }
        }
        if let Some(path) = system_locked_marker().filter(|_| self.keeps_lock) {
            if let Err(err) = std::fs::write(&path, "") {
                if err.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!("{}: {err}", path.display());
                }
            }
        }
        self.focus_lock();
        // The pointer leaves what it was over as well, so that a click or scroll without
        // moving it first reaches nothing behind the lock.
        if let Some(pointer) = self.seat.get_pointer() {
            if pointer.is_grabbed() {
                pointer.unset_grab(self, SERIAL_COUNTER.next_serial(), 0);
            }
        }
        self.repick_pointer();
        // shortcut: confirmed before the next frame, the first without windows, is shown;
        // wait for that frame's presentation if a locker relies on it.
        confirmation.lock();
        self.locked_for_switch();
        // Sleep waits for the lock to be on the displays too, or they would wake showing the
        // windows until they are next drawn.
        if self.sleep_asked.take().is_some_and(|at| at.elapsed() < SLEEP_LOCK_WAIT) {
            self.unshown_locked = Some(self.space.outputs().map(smithay::output::Output::name).collect());
            let inserted = self.loop_handle.insert_source(Timer::from_duration(LOCKED_FRAME_WAIT), |_, _, data| {
                data.suspend_once_locked();
                TimeoutAction::Drop
            });
            if let Err(err) = inserted {
                tracing::warn!("sleeping without waiting for the lock to be shown: {err}");
                self.suspend_once_locked();
            }
        }
    }

    fn unlock(&mut self) {
        if self.greeter {
            // Someone logged in: greetd starts their session once the login window is gone.
            tracing::info!("logged in; the login window ends");
            self.loop_signal.stop();
        }
        self.lock = None;
        self.lighting.locked(false);
        self.unshown_locked = None;
        let markers = [locked_marker(), system_locked_marker()].map(|path| path.filter(|_| self.keeps_lock));
        for path in [locker_pin_tries(), locker_finger_misses()].into_iter().chain(markers).flatten() {
            if let Err(err) = std::fs::remove_file(&path) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!("{}: {err}", path.display());
                }
            }
        }
        match self.space.elements().last().cloned() {
            Some(window) => self.focus_window(&window),
            None => self.set_keyboard_focus(None),
        }
    }

    fn new_surface(&mut self, surface: LockSurface, output: WlOutput) {
        let Some(output) = Output::from_resource(&output) else {
            return;
        };
        let Some(geometry) = self.space.output_geometry(&output) else {
            return;
        };
        let Some(lock) = self.lock.as_mut() else {
            return;
        };
        // A refused locker's surface would take the held lock's place, and the password typed
        // into it.
        let owner = |resource: Option<smithay::reexports::wayland_server::Client>| resource.map(|client| client.id());
        if owner(lock.lock.client()) != owner(surface.wl_surface().client()) {
            return;
        }
        surface.with_pending_state(|state| {
            state.size = Some((geometry.size.w as u32, geometry.size.h as u32).into());
        });
        surface.send_configure();
        lock.surfaces.retain(|(on, old)| on != &output && old.alive());
        lock.surfaces.push((output, surface));
        self.focus_lock();
    }
}
delegate_session_lock!(Nekoland);

impl IdleInhibitHandler for Nekoland {
    fn inhibit(&mut self, surface: WlSurface) {
        self.idle_inhibitors.push(surface);
    }

    fn uninhibit(&mut self, surface: WlSurface) {
        self.idle_inhibitors.retain(|inhibitor| inhibitor != &surface);
    }
}
delegate_idle_inhibit!(Nekoland);

/// How often a session that starts locked looks whether its locker is still there.
const LOCKER_RETRY: Duration = Duration::from_secs(1);
/// How long a locker of a session that starts locked runs without locking before another
/// takes its place.
const LOCKER_STUCK: Duration = Duration::from_secs(10);

/// Until a locker has locked a session that starts locked, starts another whenever the last
/// one ended without locking: nothing else would, and until then only black is shown.
pub fn lock_until_locked(handle: &LoopHandle<'static, Nekoland>) {
    let inserted = handle.insert_source(Timer::from_duration(LOCKER_RETRY), |_, _, data| {
        if !data.must_lock {
            return TimeoutAction::Drop;
        }
        let running = data.locker.as_ref().is_some_and(|(_, ended)| !ended.load(std::sync::atomic::Ordering::Acquire));
        // One still running that has not locked by now is taken for stuck, as one waiting
        // for something that never comes, and ended for another. Not yet waited for, its
        // group is still its own.
        let stuck = running && data.locker_started.is_some_and(|at| at.elapsed() > LOCKER_STUCK);
        if let Some((pid, _)) = data.locker.as_ref().filter(|_| stuck) {
            tracing::warn!("ending a locker that has not locked in {LOCKER_STUCK:?}");
            unsafe { libc::kill(-(*pid as libc::pid_t), libc::SIGTERM) };
        }
        // Only the standalone greeter may exit to greetd's text fallback.
        if data.greeter && (!running || stuck) {
            data.loop_signal.stop();
            return TimeoutAction::Drop;
        }
        if !running || stuck {
            // One that went a moment ago is not started again at once: lock_screen waits.
            data.lock_screen();
        }
        TimeoutAction::ToDuration(LOCKER_RETRY)
    });
    if let Err(err) = inserted {
        tracing::warn!("a locker that ends before locking is not started again: {err}");
    }
}

/// Once there has been no input for as long as the configuration says, locks the screen,
/// turns the displays off and sleeps, unless a program keeps the screen awake.
pub fn watch_idle(handle: &LoopHandle<'static, Nekoland>) {
    // The input each was last done after: each is done once until there is more, so that a
    // locker that does not start is not started every few seconds.
    let (mut locked_after, mut slept_after) = (None, None);
    let inserted = handle.insert_source(Timer::from_duration(IDLE_CHECK), move |_, _, data| {
        let state = &mut *data;
        // Low Power Mode follows the settings as they change, and the history goes on.
        state.apply_low_power();
        state.record_battery();
        state.idle_inhibitors.retain(Resource::is_alive);
        // shortcut: a program keeps the screen awake while it lives, seen or not.
        if !state.idle_inhibitors.is_empty() {
            return TimeoutAction::ToDuration(IDLE_CHECK);
        }
        let idle = state.last_input.elapsed();
        let past = |seconds: u64| seconds != 0 && idle >= Duration::from_secs(seconds);
        // On battery the display goes off and the computer sleeps as set for the battery.
        let on_battery = state.menu_bar.battery.is_some_and(|battery| !battery.adapter);
        let (screen_off_after, sleep_after) = if on_battery {
            (state.config.screen_off_after_battery, state.config.sleep_after_battery)
        } else {
            (state.config.screen_off_after, state.config.sleep_after)
        };
        if past(state.config.lock_after) && !state.is_locked() && locked_after != Some(state.last_input) {
            locked_after = Some(state.last_input);
            state.lock_screen();
        }
        // While locked, after as long again since it locked or was last touched, as a phone's
        // lock screen goes dark sooner than the phone does.
        let locked_idle = state.lock.as_ref().map(|lock| idle.min(lock.since.elapsed()));
        let off_while_locked = state.config.lock_screen_off_after != 0
            && locked_idle.is_some_and(|idle| idle >= Duration::from_secs(state.config.lock_screen_off_after));
        // The locker shows the time dimly instead, as an always-on display.
        let always_on = state.lock.is_some() && state.config.lock_always_on;
        if (past(screen_off_after) || off_while_locked) && !always_on {
            state.screens_off = true;
        }
        if past(sleep_after) && slept_after != Some(state.last_input) {
            slept_after = Some(state.last_input);
            state.sleep();
        }
        TimeoutAction::ToDuration(IDLE_CHECK)
    });
    if let Err(err) = inserted {
        tracing::warn!("idle: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_started_before_now_and_not_after() {
        let now = since_boot().expect("uptime");
        let started = process_started(std::process::id() as i32).expect("own stat");
        assert!(started <= now, "{started:?} after {now:?}");
        assert!(process_started(-1).is_none());
    }
}
