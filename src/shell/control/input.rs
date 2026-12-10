//! The Control Center under the pointer: pressing, dragging a slider, and what a part
//! does when it is activated.

use super::*;

impl Nekoland {
    /// Where a point of the output is on the panel, if it is on it.
    pub(super) fn control_local(&self, local: Point<i32, Logical>) -> Option<Point<i32, Logical>> {
        let control = self.menu_bar.control()?;
        let size = control.picture.as_ref()?.size;
        let at = local - Point::from((control.x, MENU_BAR_HEIGHT + 4));
        Rectangle::new((0, 0).into(), size).contains(at).then_some(at)
    }

    /// A press on the output, at `local`. Returns whether it was on the panel.
    pub(crate) fn control_press(&mut self, local: Point<i32, Logical>) -> bool {
        let Some(at) = self.control_local(local) else {
            return false;
        };
        let Some(control) = self.menu_bar.control_mut() else {
            return false;
        };
        let part = control.part_at(at);
        match part {
            Some(slider) if slider.is_slider() => {
                control.dragging = Some((slider, Instant::now() - SET_EVERY));
                self.control_drag(at, false);
            }
            // Nothing to do there: what is recording, Bluetooth, and what plays. The network
            // has its list only with NetworkManager to list it.
            Some(Part::InUse | Part::Bluetooth | Part::Player) => {}
            Some(Part::Network) if control.wifi.is_none() => {}
            _ => control.pressed = part,
        }
        true
    }

    pub(crate) fn control_motion(&mut self, local: Point<i32, Logical>) {
        let at = local
            - self
                .menu_bar
                .control()
                .map_or_else(Point::default, |control| {
                    Point::from((control.x, MENU_BAR_HEIGHT + 4))
                });
        if self
            .menu_bar
            .control()
            .is_some_and(|control| control.dragging.is_some())
        {
            self.control_drag(at, false);
            return;
        }
        let inside = self.control_local(local).is_some();
        if let Some(control) = self.menu_bar.control_mut() {
            control.hovered = inside.then(|| control.part_at(at)).flatten();
        }
    }

    pub(crate) fn control_release(&mut self, local: Point<i32, Logical>) {
        let Some(control) = self.menu_bar.control() else {
            return;
        };
        let at = local - Point::from((control.x, MENU_BAR_HEIGHT + 4));
        if control.dragging.is_some() {
            self.control_drag(at, true);
            if let Some(control) = self.menu_bar.control_mut() {
                control.dragging = None;
            }
            // What was read of the sound while its slider was dragged was left out.
            sound::look_again();
            return;
        }
        let under = self.control_local(local).and_then(|at| control.part_at(at));
        let pressed = self
            .menu_bar
            .control_mut()
            .and_then(|control| control.pressed.take());
        if let Some(part) = pressed.filter(|&part| Some(part) == under) {
            self.control_activate(part);
        }
    }

    /// Moves the dragged slider to the pointer, and tells the system every so often, and
    /// when it is let go, `last`.
    pub(super) fn control_drag(&mut self, at: Point<i32, Logical>, last: bool) {
        let Some(control) = self.menu_bar.control_mut() else {
            return;
        };
        let Some((slider, told)) = control.dragging else {
            return;
        };
        let Some(track) = control.layout().find(slider) else {
            return;
        };
        let level = slider_level(at.x, track);
        let percent = (level * 100.0).round() as u32;
        let tell = last || told.elapsed() >= SET_EVERY;
        if tell {
            control.dragging = Some((slider, Instant::now()));
        }
        match slider {
            Part::Brightness => {
                control.brightness = Some(percent);
                if tell {
                    config::spawn(&format!("brightnessctl --class=backlight set {percent}%"));
                }
            }
            Part::LightsBrightness => {
                if let Some(lights) = control.lights.as_mut() {
                    lights.brightness = (level * 1000.0).round() as u32;
                }
                if tell {
                    self.lighting.set_brightness(level);
                }
            }
            Part::Microphone => self.set_sound_volume(Target::Input, percent, tell),
            _ => self.set_sound_volume(Target::Output, percent, tell),
        }
    }

    pub(super) fn control_activate(&mut self, part: Part) {
        let Some(control) = self.menu_bar.control_mut() else {
            return;
        };
        match part {
            Part::Network | Part::Wifi(_) | Part::WifiSettings | Part::WifiPower => control.activate_wifi(part),
            Part::Quiet => self.notices.quiet = !self.notices.quiet,
            Part::Dark => {
                let dark = !self.menu_bar.dark;
                let scheme = if dark { "prefer-dark" } else { "default" };
                config::spawn(&format!(
                    "gsettings set org.gnome.desktop.interface color-scheme {scheme}"
                ));
                // The portal says so too, a moment later.
                self.menu_bar.dark = dark;
            }
            Part::Night => self.night_shift = !self.night_shift,
            Part::KoukeDrop => {
                let now = unix_now();
                if control.koukedrop.no_radio {
                    // Its window says why there is no KoukeDrop here.
                    self.menu_bar.popup = None;
                    config::spawn("nekoland-koukedrop");
                    return;
                }
                let on = koukedrop_face(control.koukedrop, now).0;
                config::spawn(if on {
                    "nekoland-koukedrop --discoverable off"
                } else {
                    "nekoland-koukedrop --discoverable everyone"
                });
                // Shown at once; the program's own word on it is read again shortly.
                control.koukedrop.everyone = !on;
                control.koukedrop.until = if on { 0 } else { now + 10 * 60 };
            }
            Part::LowPower => self.set_low_power(!self.menu_bar.low_power),
            Part::Screenshot => {
                self.menu_bar.popup = None;
                config::spawn(SCREENSHOT);
            }
            Part::Lights => {
                self.menu_bar.popup = None;
                config::spawn("NEKOLAND_SETTINGS_PAGE=燈光 nekoland-settings");
            }
            Part::LightsOn => {
                let on = control.lights.as_ref().is_some_and(|lights| lights.on);
                if let Some(lights) = control.lights.as_mut() {
                    lights.on = !on;
                }
                self.lighting.set_on(!on);
            }
            Part::LightsProfile(index) => {
                let Some(lights) = control.lights.as_mut() else {
                    return;
                };
                let Some(name) = lights.profiles.get(index).cloned() else {
                    return;
                };
                lights.current = Some(name.clone());
                self.lighting.switch_profile(&name);
            }
            Part::Sound => self.toggle_sound_panel(),
            Part::Mute => self.toggle_sound_mute(Target::Output),
            Part::MicrophoneMute => self.toggle_sound_mute(Target::Input),
            Part::Output => control.toggle(List::Output),
            Part::Input => control.toggle(List::Input),
            Part::Sink(index) | Part::Source(index) => {
                let input = matches!(part, Part::Source(_));
                control.toggle(if input { List::Input } else { List::Output });
                self.choose_sound_device(input, index);
            }
            Part::Previous | Part::PlayPause | Part::Next => {
                let Some(player) = control.player.as_mut() else {
                    return;
                };
                let method = match part {
                    Part::Previous => "Previous",
                    Part::Next => "Next",
                    _ => {
                        player.playing = !player.playing;
                        "PlayPause"
                    }
                };
                let bus = player.bus.clone();
                std::thread::spawn(move || system::player_command(&bus, method));
            }
            Part::InUse
            | Part::Bluetooth
            | Part::Brightness
            | Part::LightsBrightness
            | Part::Volume
            | Part::Microphone
            | Part::Player => {}
        }
    }
}
