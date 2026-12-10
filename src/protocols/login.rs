//! Fast user switching, as macOS's: 切換使用者 locks this session and shows the login window,
//! one already waiting at the seat or a new one greetd starts on the next free console, from
//! which someone else logs in beside this session, or whoever is logged in is switched back to.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use zbus::{blocking::Proxy, zvariant::OwnedObjectPath};

use crate::Nekoland;

/// What starts a login window for switching users; install.sh puts it there with greetd.
const SWITCH_CONFIG: &str = "/etc/greetd/nekoland-switch.toml";
/// The unit that runs greetd with it, one instance for each login window.
const LOGIN_UNIT: &str = "nekoland-login@";
const LOGIND: &str = "org.freedesktop.login1";
/// How long after asking the lock may take to cover the screen before the switch is given up.
const LOCK_WAIT: Duration = Duration::from_secs(10);

/// Whether there is a login window to switch to.
pub fn can_switch_user() -> bool {
    std::path::Path::new(SWITCH_CONFIG).exists()
}

/// Formats `登出「Name」⋯` from the passwd GECOS full name, else login name, else generic.
fn format_log_out_label(gecos: Option<&str>, user: Option<&str>) -> String {
    let name = gecos
        .and_then(|gecos| gecos.split(',').next())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .or(user);
    name.map_or_else(|| "登出⋯".to_string(), |name| format!("登出「{name}」⋯"))
}

/// 登出「Name」⋯, as macOS names whom it logs out.
pub fn log_out_label() -> String {
    // SAFETY: getpwuid's record is read before anything else could call it again.
    let (gecos, user) = unsafe {
        let entry = libc::getpwuid(libc::getuid());
        let field = |field: *const libc::c_char| {
            (!field.is_null()).then(|| std::ffi::CStr::from_ptr(field).to_string_lossy().into_owned())
        };
        if entry.is_null() {
            (None, None)
        } else {
            (field((*entry).pw_gecos), field((*entry).pw_name))
        }
    };
    format_log_out_label(gecos.as_deref(), user.as_deref())
}

impl Nekoland {
    /// Locks this session, then shows the login window over it.
    pub fn switch_user(&mut self) {
        if self.greeter || !can_switch_user() {
            return;
        }
        if self.lock.as_ref().is_some_and(crate::lock::Lock::held) {
            show_login_window();
        } else {
            self.switch_user_once_locked = Some(Instant::now());
            self.lock_screen();
        }
    }

    /// The lock covers the screen: the login window shows now, if 切換使用者 waited for it.
    pub fn locked_for_switch(&mut self) {
        if self.switch_user_once_locked.take().is_some_and(|asked| asked.elapsed() < LOCK_WAIT) {
            show_login_window();
        }
    }
}

/// Switches the seat to a login window, off the compositor's thread: logind and systemd may
/// take a moment to answer.
fn show_login_window() {
    let started = std::thread::Builder::new().name("nekoland-switch-user".into()).spawn(|| {
        if let Err(err) = switch_to_login_window() {
            tracing::warn!("no login window to switch to: {err}");
        }
    });
    if let Err(err) = started {
        tracing::warn!("no login window to switch to: {err}");
    }
}

fn switch_to_login_window() -> zbus::Result<()> {
    let bus = zbus::blocking::Connection::system()?;
    let manager = Proxy::new(&bus, LOGIND, "/org/freedesktop/login1", "org.freedesktop.login1.Manager")?;
    // One waiting already, after someone switched from it, is shown again.
    let sessions: Vec<(String, u32, String, String, OwnedObjectPath)> = manager.call("ListSessions", &())?;
    for (id, _, _, seat, path) in sessions {
        if seat != "seat0" {
            continue;
        }
        let session = Proxy::new(&bus, LOGIND, path, "org.freedesktop.login1.Session")?;
        let class: String = session.get_property("Class")?;
        let state: String = session.get_property("State")?;
        if class == "greeter" && state != "closing" {
            tracing::info!("switching to the login window of session {id}");
            return manager.call("ActivateSession", &(id,));
        }
    }
    // Else a new one, greetd on the next free console; polkit lets whoever is at the
    // computer start it (data/system/polkit/50-nekoland-login.rules).
    let systemd = Proxy::new(&bus, "org.freedesktop.systemd1", "/org/freedesktop/systemd1", "org.freedesktop.systemd1.Manager")?;
    let instance = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
    let unit = format!("{LOGIN_UNIT}{instance}.service");
    tracing::info!("starting a login window: {unit}");
    let _: OwnedObjectPath = systemd.call("StartUnit", &(unit.as_str(), "replace"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_log_out_label_prefers_first_gecos_field_then_user_then_fallback() {
        assert_eq!(format_log_out_label(Some("Neko,Room 1,,"), Some("neko")), "登出「Neko」⋯");
        assert_eq!(format_log_out_label(Some(" , , "), Some("neko")), "登出「neko」⋯");
        assert_eq!(format_log_out_label(None, Some("neko")), "登出「neko」⋯");
        assert_eq!(format_log_out_label(None, None), "登出⋯");
    }

    #[test]
    fn log_out_label_uses_expected_chrome() {
        let label = log_out_label();
        assert!(label.starts_with("登出"));
        assert!(label.ends_with('⋯'));
    }
}
