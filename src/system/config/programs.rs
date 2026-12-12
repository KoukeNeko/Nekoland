//! Starting programs for the session: the wallpaper, applications by their desktop
//! entries, and commands, none of which outlive it unasked.

use super::*;

/// Draws a wallpaper with swaybg, if there is one; the program is returned, to be stopped
/// when the wallpaper changes.
pub fn start_wallpaper(path: Option<&str>, mode: WallpaperMode) -> Option<std::process::Child> {
    let path = expand_home(path?);
    Command::new("swaybg")
        .args(["-m", mode.name(), "-i", &path])
        .spawn()
        .inspect_err(|err| tracing::warn!("swaybg: {err}"))
        .ok()
}

/// A path with `~` at its start made the home folder's.
pub fn expand_home(path: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    path.replacen('~', &home, 1)
}

/// nerd-dictation, offline: started by the key, ended by it again.
// It types through wtype, which reaches Wayland windows by the virtual keyboard protocol;
// the cookie it leaves in the temporary folder holds the process listening, if one still is.
pub(super) const DICTATION: &str = "if ! command -v nerd-dictation >/dev/null || ! command -v wtype >/dev/null; then \
    notify-send -i audio-input-microphone-symbolic '無法語音輸入' '需要 nerd-dictation 與 wtype'; \
    elif kill -0 \"$(cat \"${TMPDIR:-/tmp}/nerd-dictation.cookie\" 2>/dev/null)\" 2>/dev/null; then nerd-dictation end; \
    else exec nerd-dictation begin --simulate-input-tool=WTYPE; fi";

/// Does what GIO does for a launcher or a file manager on a thread of its own: GIO forks and
/// waits, tens of milliseconds, more for applications started over D-Bus, and a file on a
/// network folder answers at the network's pace.
pub(super) fn gio_on_a_thread(what: &str, work: impl FnOnce() -> Result<(), gio::glib::Error> + Send + 'static) {
    let named = what.to_string();
    let spawned = std::thread::Builder::new()
        .name("nekoland-gio".into())
        .spawn(move || {
            if let Err(err) = work() {
                tracing::warn!("{named}: {err}");
            }
        });
    if let Err(err) = spawned {
        tracing::warn!("could not start a thread for {what}: {err}");
    }
}

/// Starts the application of a desktop entry, as `org.gnome.Calculator.desktop`, with
/// `files` to open, if any.
pub fn launch(desktop_id: &str, files: Vec<PathBuf>) {
    use gio::prelude::*;
    let id = desktop_id.to_string();
    gio_on_a_thread(desktop_id, move || {
        let app = gio::DesktopAppInfo::new(&id)
            .ok_or_else(|| gio::glib::Error::new(gio::IOErrorEnum::NotFound, "no such desktop entry"))?;
        if app.has_key("X-Flatpak") {
            crate::system::flatpak::prepare();
        }
        let files: Vec<gio::File> = files.iter().map(gio::File::for_path).collect();
        mark_started();
        app.launch(&files, None::<&gio::AppLaunchContext>)
    });
}

/// Opens `uri` with the application chosen for its kind.
pub fn open_uri(uri: &str) {
    mark_started();
    let owned = uri.to_string();
    gio_on_a_thread(uri, move || {
        gio::AppInfo::launch_default_for_uri(&owned, None::<&gio::AppLaunchContext>)
    });
}

/// Moves each of `paths` to the trash.
pub fn trash(paths: Vec<PathBuf>) {
    use gio::prelude::*;
    gio_on_a_thread("trash", move || {
        for path in &paths {
            if let Err(err) = gio::File::for_path(path).trash(gio::Cancellable::NONE) {
                tracing::warn!("{}: {err}", path.display());
            }
        }
        Ok(())
    });
}

/// Has a helper that is only listened to end when the thread starting it does, and so when
/// this compositor does however it ends: one with nothing more to write never finds its
/// pipe closed, and stayed behind.
pub fn ends_with_us(command: &mut Command) -> &mut Command {
    // SAFETY: prctl is all that runs between the fork and the exec, and may there.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(command, || {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        })
    }
}

/// Starts a shell command as a client of this compositor.
pub fn spawn(command: &str) {
    spawned(command);
}

/// Starts a shell command the user asked to see something with, as Settings for a page: one
/// already running that it asks may then come forward.
pub fn spawn_asked(command: &str) {
    mark_started();
    spawned(command);
}

/// Runs `command` with `sh`, as `spawn` does, and gives the shell's process id.
pub fn spawned(command: &str) -> Option<u32> {
    let mut shell = Command::new("sh");
    shell.arg("-c").arg(command);
    crate::xsettings::set_qt_style(&mut shell);
    reaped(&mut shell).inspect_err(|err| tracing::warn!("{command}: {err}")).ok()
}

/// Starts `command` and gives its process id, waited for off the compositor's thread, or it
/// would stay a zombie, which a check such as dictation's `kill -0` takes for still running.
pub fn reaped(command: &mut Command) -> std::io::Result<u32> {
    let mut child = command.spawn()?;
    let pid = child.id();
    let waited = std::thread::Builder::new()
        .name("nekoland-spawn".into())
        .spawn(move || child.wait());
    if let Err(err) = waited {
        tracing::warn!("process {pid} not waited for: {err}");
    }
    Ok(pid)
}

/// When the user last had Nekoland start a program or ask one to show something, not yet
/// spent on a window that came forward.
pub(super) static STARTED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// Marks that the user just had Nekoland ask a program, which may already be running, to show
/// something. Only for what the user asked to see: what Nekoland starts on its own, as a
/// reminder's sound, would let any program in the background come forward.
pub fn mark_started() {
    if let Ok(mut started) = STARTED.lock() {
        *started = Some(std::time::Instant::now());
    }
}

/// Whether the user had Nekoland ask a program to show something less than `secs` seconds
/// ago, as Settings for a page or a browser for a link: one already running comes forward with
/// a token it made itself, from no input of the user's. One window may come forward for it,
/// so a true answer spends it.
// shortcut: Nekoland cannot tell which client it asked, so the first one not holding the
// keyboard to ask within `secs` is let in, even a program in the background that was not
// asked; making a token with XdgActivationState::create_external_token and handing it on as
// XDG_ACTIVATION_TOKEN and DESKTOP_STARTUP_ID, and through GIO's AppLaunchContext, ties it to
// the program started, and this can then go.
pub fn take_started(secs: u64) -> bool {
    let Ok(mut started) = STARTED.lock() else {
        return false;
    };
    let lately = started.is_some_and(|at| at.elapsed().as_secs() < secs);
    if lately {
        *started = None;
    }
    lately
}
