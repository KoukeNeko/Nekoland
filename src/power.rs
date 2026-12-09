//! The power button and the lid, which Nekoland handles instead of logind, as the
//! configuration says, and sleeping, from them, the menu and a time without input.

use std::sync::Mutex;

use smithay::{
    backend::input::{Switch, SwitchState, SwitchToggleEvent},
    reexports::calloop::channel::Sender,
};
use zbus::{blocking::MessageIterator, zvariant::OwnedFd, MatchRule};

use crate::{
    config::{self, PowerAction},
    dbus::Event,
    state::Nekoland,
};

const LOGIND: &str = "org.freedesktop.login1";
const LOGIND_MANAGER: &str = "org.freedesktop.login1.Manager";

/// What logind waits on before it puts the computer to sleep, handed over as it is about to:
/// let go once the lock is on the displays.
static SLEEP_DELAY: Mutex<Option<OwnedFd>> = Mutex::new(None);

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
        if self.lock.as_ref().is_some_and(super::lock::Lock::held) {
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
        if self.lock.as_ref().is_some_and(super::lock::Lock::held) && self.unshown_locked.is_none() {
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
    SLEEP_DELAY.lock().unwrap().take().is_some()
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
                    *SLEEP_DELAY.lock().unwrap() = held.take();
                } else {
                    // One not let go was given up on by logind; the next sleep waits again.
                    SLEEP_DELAY.lock().unwrap().take();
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
