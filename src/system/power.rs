//! The power button and the lid, which Nekoland handles instead of logind, as the
//! configuration says, and sleeping, from them, the menu and a time without input. And the
//! battery, as the Mac looks after it: Low Power Mode, the display dimmed on battery, the
//! warnings as it runs low, its history for Settings' chart and the applications using much
//! of it.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use smithay::{
    backend::input::{Switch, SwitchState, SwitchToggleEvent},
    reexports::calloop::channel::Sender,
};
use zbus::{blocking::MessageIterator, zvariant::OwnedFd, MatchRule};

use crate::{
    config::{self, PowerAction},
    dbus::Event,
    state::Nekoland,
    system::Battery,
};

const LOGIND: &str = "org.freedesktop.login1";
const LOGIND_MANAGER: &str = "org.freedesktop.login1.Manager";

/// What logind waits on before it puts the computer to sleep, handed over as it is about to:
/// let go once the lock is on the displays.
static SLEEP_DELAY: Mutex<Option<OwnedFd>> = Mutex::new(None);

/// The charges at which running on the battery is warned of, as the Mac warns, and with what.
const WARNINGS: [(u8, &str, &str); 2] = [
    (20, "電池電量低", "請接上電源轉接器。"),
    (10, "電池電量極低", "若不接上電源，電腦很快就會進入睡眠。"),
];
/// The charge at which the computer sleeps rather than run out.
const CRITICAL: u8 = 3;
const WARNING_APP: &str = "電池";

/// How often a line is added to the battery's history, and how long one is kept.
const HISTORY_EVERY: Duration = Duration::from_secs(300);
// A day past the 30 Settings charts, so the first of them is whole.
const HISTORY_KEPT: u64 = 31 * 24 * 3600;
/// Under the state folder; Settings reads it for its chart.
const HISTORY_FILE: &str = "nekoland/battery-history";

/// How often the applications using much energy are looked for, and how much of one core,
/// in percent, an application kept busy over that time to be one.
const BUSY_EVERY: Duration = Duration::from_secs(30);
const BUSY_SHARE: f64 = 10.0;
/// Those found last, for the battery's menu.
static BUSY: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// What a limited battery is held at, and how long before it is usually pulled Optimized
/// Battery Charging lets the adapter fill it, in minutes.
const HELD_AT: u8 = 80;
const FULL_BEFORE: u32 = 90;
/// How many times, within `USUAL_WITHIN` minutes of the day of each other, the adapter must
/// have been pulled for that to be a usual time.
// shortcut: the Mac learns over about two weeks; this learns over the whole month kept, so an old
// habit takes longer to be forgotten. Learn from the last 14 days only if that bites.
const LEARNT_AFTER: usize = 3;
const USUAL_WITHIN: u32 = 45;
const DAY_MINUTES: u32 = 24 * 60;

/// The profile in use before Low Power Mode, to go back to after it.
static PROFILE_BEFORE: Mutex<Option<String>> = Mutex::new(None);
/// The backlight before it was dimmed for the battery, and what it was dimmed to.
static DIMMED: Mutex<Option<(u32, u32)>> = Mutex::new(None);
/// How much of its brightness the display keeps, dimmed on battery.
const DIM_TO: f64 = 0.75;

/// The applications kept busy since they were last looked for, on the battery's watcher.
#[derive(Default)]
pub struct BusyApps {
    ticks: HashMap<i32, u64>,
    at: Option<Instant>,
}

impl BusyApps {
    /// Looks again, once `BUSY_EVERY` has passed since the last look.
    pub fn read(&mut self) {
        if self.at.is_some_and(|at| at.elapsed() < BUSY_EVERY) {
            return;
        }
        // The first look has nothing to measure from, and only takes the times down.
        let seconds = self.at.map_or(0.0, |at| at.elapsed().as_secs_f64());
        self.at = Some(Instant::now());
        let busy = crate::stats::busy_apps(&mut self.ticks, seconds, BUSY_SHARE);
        if let Ok(mut shared) = BUSY.lock() {
            *shared = busy;
        }
    }
}

/// The applications using significant energy, busiest first, as the battery's menu lists them.
pub fn busy_apps() -> Vec<String> {
    BUSY.lock().map(|busy| busy.clone()).unwrap_or_default()
}

/// Where the battery's history is kept.
pub fn history_path() -> Option<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/state")))?;
    Some(state.join(HISTORY_FILE))
}

/// The history `text` with `line` added, and the lines older than `HISTORY_KEPT` before `now`
/// left out.
fn kept_history(text: &str, line: &str, now: u64) -> String {
    let since = now.saturating_sub(HISTORY_KEPT);
    let mut kept: String = text
        .lines()
        .filter(|old| old.split(' ').next().and_then(|at| at.parse::<u64>().ok()).is_some_and(|at| at >= since))
        .flat_map(|old| [old, "\n"])
        .collect();
    kept.push_str(line);
    kept.push('\n');
    kept
}

/// The minute of the day `at` is, in the local time.
fn minute_of_day(at: i64) -> Option<u32> {
    let time = gio::glib::DateTime::from_unix_local(at).ok()?;
    u32::try_from(time.hour() * 60 + time.minute()).ok()
}

/// When in the day the adapter was pulled, from the history `text`: each line whose
/// sample is off the adapter after one on it, by its minute of the day.
fn unplugged_at(text: &str, minute: impl Fn(i64) -> Option<u32>) -> Vec<u32> {
    let samples: Vec<(i64, bool)> = text
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split(' ').collect();
            Some((fields.first()?.parse().ok()?, *fields.get(2)? == "1"))
        })
        .collect();
    samples.windows(2).filter(|pair| pair[0].1 && !pair[1].1).filter_map(|pair| minute(pair[1].0)).collect()
}

/// How far apart two minutes of the day are, either way round midnight.
fn minutes_apart(a: u32, b: u32) -> u32 {
    let apart = a.abs_diff(b);
    apart.min(DAY_MINUTES - apart)
}

/// The minutes from `now`, a minute of the day, until the adapter is next usually pulled: the
/// soonest of the times it was pulled near as often as `LEARNT_AFTER`; none before it has been.
fn until_unplugged(unplugs: &[u32], now: u32) -> Option<u32> {
    unplugs
        .iter()
        .filter(|at| unplugs.iter().filter(|other| minutes_apart(**at, **other) <= USUAL_WITHIN).count() >= LEARNT_AFTER)
        .map(|at| (at + DAY_MINUTES - now % DAY_MINUTES) % DAY_MINUTES)
        .min()
}

/// Sets every battery's charge limit that this user may to `limit`; where it is held at
/// `HELD_AT` with `charging` full, it goes back to 100. A battery whose limit is left to
/// root, as it is unless Settings gave it to the user, is left as it is.
fn write_charge_limit(limit: u8, charging: config::Charging) {
    let Ok(supplies) = std::fs::read_dir(crate::system::power_supplies()) else {
        return;
    };
    for path in supplies.flatten().map(|entry| entry.path()) {
        let read = |name: &str| std::fs::read_to_string(path.join(name)).unwrap_or_default();
        if read("type").trim() != "Battery" || read("scope").trim() == "Device" {
            continue;
        }
        let file = path.join("charge_control_end_threshold");
        let Ok(now) = std::fs::read_to_string(&file) else {
            continue;
        };
        let now = now.trim().parse::<u8>().ok();
        // Full leaves alone a limit someone else set, such as TLP's, but one it held at.
        let leave = charging == config::Charging::Full && now != Some(HELD_AT);
        if now != Some(limit) && !leave {
            if let Err(err) = std::fs::write(&file, limit.to_string()) {
                tracing::debug!("charge limit of {}: {err}", path.display());
            }
        }
    }
}

/// Runs `program` and gives what it printed, trimmed; none when it could not run or failed.
fn output_of(program: &str, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new(program).args(args).output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Puts power-profiles-daemon on power-saver for Low Power Mode, after keeping the profile it
/// was on; or back on that one after it.
fn set_low_power_profile(on: bool) {
    let spawned = std::thread::Builder::new().name("nekoland-low-power".into()).spawn(move || {
        let Ok(mut before) = PROFILE_BEFORE.lock() else {
            return;
        };
        let profile = if on {
            let current = output_of("powerprofilesctl", &["get"]);
            if current.as_deref() != Some("power-saver") {
                *before = current;
            }
            "power-saver".to_string()
        } else {
            before.take().unwrap_or_else(|| "balanced".into())
        };
        // power-profiles-daemon lets only the active session switch, through polkit.
        if output_of("powerprofilesctl", &["set", &profile]).is_none() {
            tracing::warn!("low power mode: powerprofilesctl could not switch to {profile}");
        }
    });
    if let Err(err) = spawned {
        tracing::warn!("low power mode: {err}");
    }
}

/// Dims the backlight a little as the battery takes over, and brings it back as the adapter
/// does, unless it was set otherwise in between, as the Mac does.
fn dim_for_battery(on_battery: bool) {
    let spawned = std::thread::Builder::new().name("nekoland-dim".into()).spawn(move || {
        let Ok(mut dimmed) = DIMMED.lock() else {
            return;
        };
        let Some(now) = crate::system::read_brightness() else {
            return;
        };
        let target = if on_battery {
            let to = ((f64::from(now) * DIM_TO).round() as u32).max(1);
            *dimmed = Some((now, to));
            to
        } else {
            match dimmed.take() {
                // Within a step of what it was dimmed to, as brightnessctl rounds.
                Some((before, to)) if now.abs_diff(to) <= 1 => before,
                _ => return,
            }
        };
        // The same device as read_brightness reads, not a keyboard's lights.
        if output_of("brightnessctl", &["--class=backlight", "-q", "set", &format!("{target}%")]).is_none() {
            tracing::debug!("brightnessctl could not set the backlight");
        }
    });
    if let Err(err) = spawned {
        tracing::warn!("dim on battery: {err}");
    }
}

/// The minutes left as the Mac's menu words them: "3:05".
pub fn hours_and_minutes(minutes: u32) -> String {
    format!("{}:{:02}", minutes / 60, minutes % 60)
}

/// What the battery's menu and Settings say of how long it lasts or takes to charge.
pub fn time_left_text(battery: &Battery) -> String {
    match battery.minutes {
        Some(minutes) if battery.charging => format!("充飽還需 {}", hours_and_minutes(minutes)),
        Some(minutes) => format!("剩餘 {}", hours_and_minutes(minutes)),
        None if battery.plugged_full => if battery.percent >= 99 { "已充飽" } else { "未在充電" }.into(),
        None => "正在計算剩餘時間⋯".into(),
    }
}

impl Nekoland {
    /// The battery read anew, `before` what it was: warns as it runs low and sleeps before it
    /// runs out, chimes as the adapter is plugged in, dims for the battery, and puts Low Power
    /// Mode as it should be.
    pub fn battery_changed(&mut self, before: Option<Battery>) {
        let Some(now) = self.menu_bar.battery else {
            return;
        };
        if let Some(before) = before {
            let crossed = |level: u8| before.percent > level && now.percent <= level;
            if !now.adapter {
                if let Some((_, title, body)) = WARNINGS.iter().rev().find(|(level, ..)| crossed(*level)) {
                    let body = format!("剩餘 {}% 電量。{body}", now.percent);
                    crate::clockbar::notify(WARNING_APP, "battery-caution-symbolic", title, &body);
                }
                if crossed(CRITICAL) {
                    crate::clockbar::notify(WARNING_APP, "battery-empty-symbolic", "電池電量耗盡", "電腦即將進入睡眠。");
                    self.sleep();
                }
            }
            if before.adapter != now.adapter {
                // The history marks the change at once, for the chart and when it was last charged.
                self.battery_recorded = None;
                if now.adapter {
                    config::spawn(
                        "canberra-gtk-play -i power-plug 2>/dev/null \
                         || paplay /usr/share/sounds/freedesktop/stereo/power-plug.oga 2>/dev/null",
                    );
                }
                if self.config.dim_on_battery || DIMMED.lock().is_ok_and(|dimmed| dimmed.is_some()) {
                    dim_for_battery(!now.adapter);
                }
            }
        }
        self.apply_low_power();
    }

    /// Low Power Mode turned on for good, or off, from the battery's menu or the control
    /// center, as the Mac's toggle does; kept in the settings.
    pub fn set_low_power(&mut self, on: bool) {
        let mode = if on { "always" } else { "never" };
        match config::set(&format!("low_power_mode = \"{mode}\"")) {
            Ok(()) => self.reload_config(),
            Err(err) => tracing::warn!("low power mode: {err}"),
        }
        self.apply_low_power();
    }

    /// Turns Low Power Mode on or off as the configuration says for the power in use.
    pub fn apply_low_power(&mut self) {
        let adapter = self.menu_bar.battery.is_none_or(|battery| battery.adapter);
        let on = self.config.low_power_mode.on(adapter);
        if on != self.menu_bar.low_power {
            self.menu_bar.low_power = on;
            set_low_power_profile(on);
            self.menu_bar.items_revision += 1;
        }
    }

    /// Has the battery's watcher know the windows, for the applications using much energy,
    /// and adds the battery's charge, whether on the adapter and whether the screen is on to
    /// its history every `HISTORY_EVERY`.
    pub fn record_battery(&mut self) {
        let Some(battery) = self.menu_bar.battery else {
            return;
        };
        self.share_windows();
        if self.battery_recorded.is_some_and(|at| at.elapsed() < HISTORY_EVERY) {
            return;
        }
        self.battery_recorded = Some(Instant::now());
        let Some(path) = history_path() else {
            return;
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
        let line = format!("{now} {} {} {}", battery.percent, u8::from(battery.adapter), u8::from(!self.screens_off));
        let text = kept_history(&std::fs::read_to_string(&path).unwrap_or_default(), &line, now);
        let written = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&path, &text));
        if let Err(err) = written {
            tracing::warn!("battery history: {err}");
        }
        self.apply_charging(&battery, &text, now);
    }

    /// Sets how far the battery charges as `charging` says: on the adapter, Optimized Battery
    /// Charging holds it at `HELD_AT` until `FULL_BEFORE` the time the history says it is
    /// usually pulled. The battery's menu says why it does not charge.
    fn apply_charging(&mut self, battery: &Battery, history: &str, now: u64) {
        let now = i64::try_from(now).unwrap_or_default();
        let (limit, note) = match self.config.charging {
            config::Charging::Full => (100, None),
            config::Charging::Limit => (HELD_AT, Some(format!("充電上限 {HELD_AT}%"))),
            config::Charging::Optimized => {
                let until = minute_of_day(now)
                    .and_then(|minute| until_unplugged(&unplugged_at(history, minute_of_day), minute))
                    .filter(|until| battery.adapter && *until > FULL_BEFORE);
                match until {
                    Some(until) => {
                        let full_by = gio::glib::DateTime::from_unix_local(now + i64::from(until) * 60)
                            .and_then(|time| time.format("%H:%M"))
                            .map(String::from)
                            .unwrap_or_default();
                        (HELD_AT, Some(format!("最佳化電池充電：將於 {full_by} 前充飽")))
                    }
                    None => (100, None),
                }
            }
        };
        write_charge_limit(limit, self.config.charging);
        if self.menu_bar.charge_note != note {
            self.menu_bar.charge_note = note;
            self.menu_bar.items_revision += 1;
        }
    }
}

/// How far the picture turns for the way up iio-sensor-proxy says the computer is held.
fn orientation_degrees(orientation: &str) -> u16 {
    match orientation {
        "left-up" => 270,
        "right-up" => 90,
        "bottom-up" => 180,
        _ => 0,
    }
}

impl Nekoland {
    /// Locked as it wakes: it sleeps once the locker has the screen, which the lock handler
    /// tells. From an xrdp session the computer is elsewhere, and asleep would end the
    /// session: it locks only.
    pub fn sleep(&mut self) {
        if self.remote {
            return self.lock_screen();
        }
        if self.lock.as_ref().is_some_and(crate::lock::Lock::held) {
            return config::spawn("systemctl suspend");
        }
        self.sleep_asked = Some(std::time::Instant::now());
        self.lock_screen();
    }

    /// logind is about to put the computer to sleep, as `systemctl suspend` or a battery
    /// running out asked, or woke it. It sleeps locked, as from the menu, without being
    /// put to sleep again; once awake, nothing waits to sleep any more.
    pub fn prepare_for_sleep(&mut self, sleeping: bool) {
        if !sleeping {
            self.sleep_asked = None;
            self.unshown_locked = None;
            return;
        }
        // Locked and shown already: logind need not wait.
        if self.lock.as_ref().is_some_and(crate::lock::Lock::held) && self.unshown_locked.is_none() {
            let_sleep();
            return;
        }
        self.sleep_asked = Some(std::time::Instant::now());
        self.lock_screen();
    }

    pub fn power_action(&mut self, action: PowerAction) {
        match action {
            PowerAction::Sleep => self.sleep(),
            PowerAction::ShutDown => config::spawn("nekoland-confirm shutdown"),
            PowerAction::Lock => self.lock_screen(),
            PowerAction::Ignore => {}
        }
    }

    /// Turns the computer's own display as it is held, unless the rotation is locked, as
    /// Windows' Super+O does; an external one stays as it is set.
    pub fn orientation_changed(&mut self, orientation: String) {
        self.orientation = Some(orientation);
        self.turn_with_orientation();
    }

    /// Puts the computer's own display the way up it is held, in the configuration read
    /// but not in its file, which keeps the rotation set by hand.
    pub fn turn_with_orientation(&mut self) {
        // Locked, the display stays the way it was turned, through the configuration read again.
        if !self.config.rotation_lock {
            self.turned = self.orientation.as_deref().map(orientation_degrees);
        }
        let Some(degrees) = self.turned else {
            return;
        };
        let Ok(rotation) = crate::config::Rotation::try_from(degrees) else {
            return;
        };
        let built_in: Vec<String> =
            self.space.outputs().map(smithay::output::Output::name).filter(|name| is_built_in(name)).collect();
        for name in built_in {
            self.config.display_rotations.insert(name, rotation);
        }
    }

    /// Closing the lid does nothing while another display is connected, as logind's
    /// docked laptop does, and the Mac's.
    pub fn lid_switched<B: smithay::backend::input::InputBackend>(&mut self, event: &impl SwitchToggleEvent<B>) {
        if event.switch() != Some(Switch::Lid) || event.state() != SwitchState::On {
            return;
        }
        // shortcut: the laptop's own panel stays lit with the lid closed; turn it off once
        // displays can be turned off one by one.
        let docked = self.space.outputs().any(|output| !is_built_in(&output.name()));
        if !docked {
            self.power_action(self.config.lid_close);
        }
    }
}

/// Whether a display is a laptop's own panel, by its connector.
pub(crate) fn is_built_in(name: &str) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|kind| name.starts_with(kind))
}

/// Keeps logind from acting on the power button, the lid and the sleep keys for as long as
/// the returned file is open.
pub fn take_power_keys() -> zbus::Result<OwnedFd> {
    let bus = zbus::blocking::Connection::system()?;
    inhibit(
        &bus,
        "handle-power-key:handle-lid-switch:handle-suspend-key:handle-hibernate-key",
        "Nekoland handles them as its settings say",
        "block",
    )
}

/// Holds logind back as `what` and `mode` say for as long as the returned file is open.
fn inhibit(bus: &zbus::blocking::Connection, what: &str, why: &str, mode: &str) -> zbus::Result<OwnedFd> {
    let reply = bus.call_method(
        Some(LOGIND),
        "/org/freedesktop/login1",
        Some(LOGIND_MANAGER),
        "Inhibit",
        &(what, "Nekoland", why, mode),
    )?;
    reply.body().deserialize()
}

/// Lets logind go on to sleep, when it was waiting for the lock; false when it was not.
pub fn let_sleep() -> bool {
    SLEEP_DELAY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
        .is_some()
}

/// Has logind wait, before any sleep, for the screen to be locked, and tells the compositor
/// as it is about to sleep and as it wakes. logind waits no longer than its
/// InhibitDelayMaxSec, five seconds unless set, for a locker that never locks.
pub fn watch_sleep(events: Sender<Event>) {
    let spawned = std::thread::Builder::new().name("nekoland-sleep".into()).spawn(move || {
        let watch = || -> zbus::Result<()> {
            let bus = zbus::blocking::Connection::system()?;
            let rule = MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .sender(LOGIND)?
                .interface(LOGIND_MANAGER)?
                .member("PrepareForSleep")?
                .build();
            let signals = MessageIterator::for_match_rule(rule, &bus, Some(8))?;
            let delay = || {
                inhibit(&bus, "sleep", "Nekoland locks the screen first", "delay")
                    .inspect_err(|err| tracing::warn!("sleep may come before the lock: {err}"))
                    .ok()
            };
            let mut held = delay();
            for message in signals.flatten() {
                let Ok(sleeping) = message.body().deserialize::<bool>() else {
                    continue;
                };
                if sleeping {
                    *SLEEP_DELAY.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = held.take();
                } else {
                    // One not let go was given up on by logind; the next sleep waits again.
                    SLEEP_DELAY.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
                    held = delay();
                }
                if events.send(Event::Sleeping(sleeping)).is_err() {
                    break;
                }
            }
            Ok(())
        };
        if let Err(err) = watch() {
            tracing::warn!("sleep may come before the lock: {err}");
        }
    });
    if let Err(err) = spawned {
        tracing::warn!("sleep may come before the lock: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_laptops_own_panel_is_built_in() {
        assert!(is_built_in("eDP-1"));
        assert!(is_built_in("LVDS-1"));
        assert!(!is_built_in("HDMI-A-1"));
        assert!(!is_built_in("DP-2"));
        assert!(!is_built_in("Virtual-1"));
    }

    #[test]
    fn the_history_keeps_ten_days() {
        let now = HISTORY_KEPT + 1000;
        let text = "500 90 1 1\n999 80 0 1\n1000 70 0 0\n";
        assert_eq!(kept_history(text, "1300 60 0 1", now), "1000 70 0 0\n1300 60 0 1\n");
        assert_eq!(kept_history("", "5 1 1 1", 5), "5 1 1 1\n");
    }

    #[test]
    fn the_usual_time_the_adapter_is_pulled_is_learnt() {
        // Each "day" a hundred minutes long: on the adapter, then pulled at minute 30 of it.
        let text = (0..4)
            .flat_map(|day| [(day * 100 + 20, 1), (day * 100 + 30, 0), (day * 100 + 90, 1)])
            .fold(String::new(), |text, (at, adapter)| text + &format!("{at} 50 {adapter} 1\n"));
        // Minutes of the day here are the seconds, at 07:00 and after.
        let minute = |at: i64| Some(420 + (at % 100) as u32);
        let unplugs = unplugged_at(&text, minute);
        assert_eq!(unplugs, vec![450, 450, 450, 450]);
        assert_eq!(until_unplugged(&unplugs, 300), Some(150));
        // Past it, the next is tomorrow's.
        assert_eq!(until_unplugged(&unplugs, 460), Some(DAY_MINUTES - 10));
        // Twice is not yet usual, and one far from the rest never counts.
        assert_eq!(until_unplugged(&unplugs[..2], 300), None);
        assert_eq!(until_unplugged(&[450, 455, 460, 1200], 1100), Some(790));
        assert_eq!(minutes_apart(10, DAY_MINUTES - 10), 20);
    }

    #[test]
    fn low_power_mode_follows_the_adapter() {
        use crate::config::LowPowerMode;
        assert!(!LowPowerMode::Never.on(false));
        assert!(LowPowerMode::Always.on(true));
        assert!(LowPowerMode::Battery.on(false) && !LowPowerMode::Battery.on(true));
        assert!(LowPowerMode::Adapter.on(true) && !LowPowerMode::Adapter.on(false));
    }

    #[test]
    fn the_time_left_is_worded_as_the_mac_does() {
        let battery = Battery { percent: 50, charging: false, plugged_full: false, adapter: false, minutes: Some(185) };
        assert_eq!(time_left_text(&battery), "剩餘 3:05");
        assert_eq!(time_left_text(&Battery { charging: true, adapter: true, minutes: Some(45), ..battery }), "充飽還需 0:45");
        assert_eq!(time_left_text(&Battery { minutes: None, ..battery }), "正在計算剩餘時間⋯");
        let full = Battery { percent: 100, plugged_full: true, adapter: true, minutes: None, ..battery };
        assert_eq!(time_left_text(&full), "已充飽");
        assert_eq!(time_left_text(&Battery { percent: 80, ..full }), "未在充電");
    }
}

#[cfg(test)]
mod orientation_tests {
    use super::orientation_degrees;

    #[test]
    fn turns_against_the_way_up() {
        assert_eq!(orientation_degrees("normal"), 0);
        assert_eq!(orientation_degrees("left-up"), 270);
        assert_eq!(orientation_degrees("right-up"), 90);
        assert_eq!(orientation_degrees("bottom-up"), 180);
        assert_eq!(orientation_degrees("undefined"), 0);
    }
}
