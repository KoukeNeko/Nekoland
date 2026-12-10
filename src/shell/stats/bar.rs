use smithay::utils::{Logical, Point, Rectangle};

use crate::{
    config,
    glass::Tier,
    menubar::{MenuBar, Overlay, Popup, GAP_BELOW_BAR, MENU_BAR_HEIGHT},
    text,
    Nekoland,
};

use super::format::{fan_command, fan_helper};
use super::*;

impl Nekoland {
    /// Passes the settings to the reading thread, takes in what it read, and draws the open
    /// panel again when anything it shows changed.
    /// Tells the readers' threads which process has which application's windows.
    pub(crate) fn share_windows(&self) {
        let windows = self
            .all_windows()
            .filter(|window| crate::windows::is_managed(window))
            .filter_map(|window| Some((self.window_pid(window)?, crate::windows::window_names(window).1)))
            .collect();
        if let Ok(mut shared) = WINDOWS.lock() {
            *shared = windows;
        }
    }

    pub(crate) fn refresh_stats(&mut self) {
        let wanted = self.ask_stats_reader();
        let config = &self.config;
        let combined = config.stats_combined || !config.stats_text.is_empty();
        let animations = config.animations;
        let fahrenheit = config.stats_fahrenheit;
        let fan_control = config.stats_fan_control;
        let stats = &mut self.menu_bar.stats;
        stats.fan_control = fan_control;
        stats.animations = animations;
        let found = stats.poll_samples(wanted);
        if !found.is_empty() && Module::ALL.into_iter().any(|module| module.processes(config) > 0) {
            self.share_windows();
        }
        let address = self.menu_bar.network.as_ref().and_then(|network| network.address).map(|address| address.to_string());
        let stats = &mut self.menu_bar.stats;
        let mut told = Vec::new();
        for sample in found {
            stats.take(sample);
            told.extend(stats.alerts(&self.config, address.as_deref()));
        }
        for (title, body) in told {
            crate::clockbar::notify(ALERT_APP, ALERT_ICON, &title, &body);
        }
        let gone = self.menu_bar.stats_panel().is_some_and(|panel| match panel.view {
            View::Module(module) => wanted & module.bit() == 0,
            View::Summary => !combined || wanted == 0,
        });
        if gone {
            self.close_menu();
        }
        let modules = self.menu_bar.stats.shown(&self.config);
        let dark = self.menu_bar.dark;
        let room = self.bar_size().h - (MENU_BAR_HEIGHT + GAP_BELOW_BAR) - crate::notices::MARGIN;
        let Some((hovered, scroll)) = self.menu_bar.stats_panel().map(|panel| (panel.hovered, panel.scroll)) else {
            return;
        };
        let stats = &mut self.menu_bar.stats;
        let progress = stats.progress(animations);
        let shown = Shown {
            count: stats.count,
            slide: stats.settling(animations),
            dark,
            hovered,
            fahrenheit,
            fan_drag: stats.fan_drag.map(|(index, level)| (index, (level * 1000.0) as u32)),
            fan_reveal: stats.fan_reveals(),
            scroll,
            room,
        };
        if self.menu_bar.stats_panel().is_some_and(|panel| panel.shown.as_ref() == Some(&shown) && panel.picture.is_some()) {
            return;
        }
        // Taken out to be drawn, the bar's other parts lending it what it shows.
        let Some(Popup::Stats(mut panel)) = self.menu_bar.popup.take() else {
            return;
        };
        let stats = &mut self.menu_bar.stats;
        let waits = text::icon_waits();
        match panel.view {
            View::Module(module) => {
                let apps = stats.sample.as_ref().map(|sample| sample.apps.clone()).unwrap_or_default();
                let line = (stats.slide(module, progress), module.history(&self.config));
                if let Some(mut content) = stats.content(module, &self.config, progress, address) {
                    for row in content.processes.iter_mut().flat_map(|(_, rows)| rows).filter(|row| apps.contains(&row.name)) {
                        let info = self.apps.info(&row.name).clone();
                        row.icon = info.icon_name.as_deref().and_then(|icon| self.dock_icon(icon, PROCESS_ICON, dark));
                        if let Some(name) = info.name.filter(|name| !name.is_empty()) {
                            row.name = name;
                        }
                    }
                    panel.draw(module, &content, &shown, line);
                }
            }
            View::Summary => panel.draw_summary(stats, &modules, &shown, (progress, &self.config)),
        }
        // As far as it scrolls, which drawing it found.
        let shown = Shown { scroll: panel.scroll, ..shown };
        panel.shown = (text::icon_waits() == waits).then_some(shown);
        self.menu_bar.popup = Some(Popup::Stats(panel));
    }

    /// Passes the settings to the reading thread: what to read, how often and how much of it.
    /// Returns the modules wanted, a bit each.
    pub(super) fn ask_stats_reader(&self) -> u32 {
        let config = &self.config;
        let wanted = Module::ALL.into_iter().filter(|module| module.enabled(config)).fold(0, |bits, module| bits | module.bit());
        let asked = Asked {
            wanted,
            intervals: Module::ALL.map(|module| module.interval(config)),
            processes: Module::ALL.map(|module| module.processes(config) as usize),
            gpu_shown: self.stats_panel_view() == Some(View::Module(Module::Gpu)),
            listing: self.stats_panel_view().is_some(),
            public_ip: config.stats_network_public_ip,
            interface: config.stats_network_interface.clone(),
            gpu: config.stats_gpu_shown.clone(),
            mount: config.stats_disk_mount.clone(),
            sensor: config.stats_sensors_shown.first().cloned().unwrap_or_else(|| "hottest".into()),
        };
        if let Ok(mut shared) = ASKED.lock() {
            if *shared != asked {
                *shared = asked;
            }
        }
        wanted
    }

    /// Opens a panel under its place in the bar, or closes it if it is open.
    pub(crate) fn toggle_stats_panel(&mut self, view: View, anchor: Rectangle<i32, Logical>) {
        if self.stats_panel_view() == Some(view) {
            self.close_menu();
            return;
        }
        let width = self.bar_area().map_or(0, |area| area.size.w);
        self.menu_bar.show(Popup::Stats(Panel::new(view, Panel::under(anchor, width))));
        self.refresh_stats();
    }

    /// What the open panel shows.
    pub(crate) fn stats_panel_view(&self) -> Option<View> {
        self.menu_bar.stats_panel().map(|panel| panel.view)
    }

    /// The open panel on screen.
    pub(crate) fn stats_overlay(&self) -> Option<Overlay<'_>> {
        let output = self.bar_area()?;
        let panel = self.menu_bar.stats_panel()?;
        let picture = panel.picture.as_ref()?;
        Some(Overlay {
            id: &panel.id,
            rect: Rectangle::new(output.loc + Point::from((panel.x, MENU_BAR_HEIGHT + GAP_BELOW_BAR)), picture.size),
            glass: Some((Tier::Menu, radius::PANEL)),
            alpha: 1.0,
            fade: self.menu_bar.popup_fade(self.config.animations),
            picture,
        })
    }

    /// Where a point of the output is on the open panel, if it is on it.
    pub(super) fn stats_local(&self, local: Point<i32, Logical>) -> Option<Point<i32, Logical>> {
        let panel = self.menu_bar.stats_panel()?;
        let at = local - Point::from((panel.x, MENU_BAR_HEIGHT + GAP_BELOW_BAR));
        Rectangle::new((0, 0).into(), panel.picture.as_ref()?.size).contains(at).then_some(at)
    }

    /// The wheel over the panel scrolls the part of it that scrolls. Returns whether it was
    /// over it.
    pub fn stats_scroll(&mut self, pos: Point<f64, Logical>, amount: f64) -> bool {
        let Some(local) = self.local(pos) else {
            return false;
        };
        if self.stats_local(local).is_none() {
            return false;
        }
        // It is kept within what there is to scroll when the panel is drawn next.
        if let Some(Popup::Stats(panel)) = &mut self.menu_bar.popup {
            panel.scroll += amount.round() as i32;
        }
        true
    }

    /// A press on the output, at `local`. Returns whether it was on the panel.
    pub(crate) fn stats_press(&mut self, local: Point<i32, Logical>) -> bool {
        let Some(at) = self.stats_local(local) else {
            return false;
        };
        let MenuBar { stats, popup, .. } = &mut self.menu_bar;
        if let Some(Popup::Stats(panel)) = popup {
            panel.pressed = panel.part_at(at);
            if let Some(Part::FanSpeed(index)) = panel.pressed {
                stats.fan_drag = Some((index, panel.fan_level(index, at)));
            }
        }
        true
    }

    pub(crate) fn stats_motion(&mut self, local: Point<i32, Logical>) {
        let at = self.stats_local(local);
        let MenuBar { stats, popup, .. } = &mut self.menu_bar;
        if let Some(Popup::Stats(panel)) = popup {
            panel.hovered = at.and_then(|at| panel.part_at(at));
            if let (Some(Part::FanSpeed(index)), Some(at)) = (panel.pressed, at) {
                stats.fan_drag = Some((index, panel.fan_level(index, at)));
            }
        }
    }

    /// Sets a fan as the panel asks: driven at `level`, or given back to its chip or set by
    /// hand at the speed it runs at.
    pub(super) fn set_fan(&mut self, index: usize, level: Option<f64>) {
        let stats = &mut self.menu_bar.stats;
        let Some(fan) = stats.sample.as_mut().and_then(|sample| sample.fans.get_mut(index)) else {
            return;
        };
        let Some((pwm, duty, enable)) = fan.pwm.as_mut() else {
            return;
        };
        let path = pwm.display().to_string();
        let command = match level {
            Some(level) => {
                *duty = level;
                *enable = 1;
                fan_command("speed", &path, (level * 255.0).round() as u32)
            }
            None if *enable == 1 => {
                *enable = stats.automatic.get(pwm).copied().unwrap_or(FAN_AUTOMATIC);
                fan_command("mode", &path, u32::from(*enable))
            }
            None => {
                stats.automatic.insert(pwm.clone(), *enable);
                *enable = 1;
                *duty = duty.max(LEAST_FAN);
                fan_command("speed", &path, (*duty * 255.0).round() as u32)
            }
        };
        let manual = *enable == 1;
        if stats.fan_reveal.get(&index).is_none_or(|(shown, _)| *shown != manual) && fan.pwm.is_some() {
            stats.fan_reveal.insert(index, (manual, Instant::now()));
        }
        if stats.fan_helper.is_none() {
            stats.fan_helper = fan_helper();
        }
        if stats.fan_helper.as_ref().is_some_and(|helper| helper.send(command).is_err()) {
            stats.fan_helper = None;
        }
        // Drawn again at once as asked, the next reading saying whether it took.
        if let Some(panel) = self.menu_bar.stats_panel_mut() {
            panel.shown = None;
        }
    }

    pub(crate) fn stats_release(&mut self, local: Point<i32, Logical>) {
        let under = self.stats_local(local);
        let Some(panel) = self.menu_bar.stats_panel_mut() else {
            return;
        };
        let pressed = panel.pressed.take();
        if let Some(Part::FanSpeed(index)) = pressed {
            let level = self.menu_bar.stats.fan_drag.take().map(|(_, level)| level);
            self.set_fan(index, level);
            return;
        }
        let part = pressed.filter(|part| under.and_then(|at| panel.part_at(at)) == Some(*part));
        match part {
            Some(Part::FanMode(index)) => {
                self.set_fan(index, None);
                return;
            }
            // The reading's own panel takes the place of them all's.
            Some(Part::Row(module)) => {
                let x = panel.x;
                self.menu_bar.show(Popup::Stats(Panel::new(View::Module(module), x)));
                self.refresh_stats();
                return;
            }
            Some(Part::Tasks) => config::spawn(TASKS_COMMAND),
            Some(Part::Settings) => config::spawn(&format!("NEKOLAND_SETTINGS_PAGE={SETTINGS_PAGE} nekoland-settings")),
            Some(Part::FanSpeed(_)) | None => return,
        }
        self.close_menu();
    }
}

