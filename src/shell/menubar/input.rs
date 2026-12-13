use std::time::Instant;

use cairo::Context;
use smithay::{
    desktop::Window,
    input::keyboard::Keysym,
    output::Output,
    reexports::wayland_server::protocol::wl_surface::WlSurface,
    utils::{IsAlive, Logical, Point, Rectangle, Size},
    wayland::seat::WaylandFocus,
};

use crate::{
    dbus::{AppMenuAddress, Event, MenuEntry},
    text::{self, Picture},
    windows::{window_names, LAUNCHER_APP_ID},
    Nekoland,
};

use super::draw::{in_triangle, is_help, strip_is_dark};
use super::*;

impl Nekoland {
    /// The main display, where the Dock, the desktop's icons and the overview are.
    pub(crate) fn output_area(&self) -> Option<Rectangle<i32, Logical>> {
        let output = self.space.outputs().next()?;
        self.space.output_geometry(output)
    }

    /// The display whose bar is the one to use, as on the Mac: that of the window last given
    /// the keyboard, or of the bar last clicked. Its menus and panels open there.
    pub(super) fn bar_output(&self) -> Option<Output> {
        let named = self.menu_bar.display.as_deref();
        self.space
            .outputs()
            .find(|output| Some(output.name().as_str()) == named)
            .or_else(|| self.space.outputs().next())
            .cloned()
    }

    pub(crate) fn bar_area(&self) -> Option<Rectangle<i32, Logical>> {
        self.space.output_geometry(&self.bar_output()?)
    }

    /// Makes the bar of the display clicked at `pos` the one to use, if it is another's.
    pub fn menu_bar_claim(&mut self, pos: Point<f64, Logical>) {
        let Some(output) = self.space.output_under(pos).next().cloned() else {
            return;
        };
        let Some(area) = self.space.output_geometry(&output) else {
            return;
        };
        if pos.y >= f64::from(area.loc.y + MENU_BAR_HEIGHT) || Some(&output) == self.bar_output().as_ref() {
            return;
        }
        self.close_menu();
        self.menu_bar.display = Some(output.name());
        self.refresh_menu_bar();
    }

    /// The active application: its ID and the name it goes by.
    pub(super) fn active_app(&mut self) -> Option<(String, String)> {
        let window = self.focused_window().filter(is_managed)?;
        let (_, app_id) = window_names(&window);
        // The launcher is the system's, not an application of its own.
        if app_id.is_empty() || app_id == LAUNCHER_APP_ID {
            return None;
        }
        let name = self
            .apps
            .info(&app_id)
            .name
            .clone()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| app_id.rsplit('.').next().unwrap_or(&app_id).to_string());
        Some((app_id, name))
    }

    /// Where the active window's own menus are, if it said; for a dialog that did not,
    /// where another window of its program said, as the Mac keeps an application's menus.
    pub(super) fn active_address(&self) -> Option<AppMenuAddress> {
        let focused = self.focused_window()?;
        let address_of = |window: &Window| match window.x11_surface() {
            Some(surface) => self.menu_bar.x11_addresses.get(&surface.window_id()).cloned(),
            None => window
                .wl_surface()
                .and_then(|surface| self.menu_bar.addresses.get(&*surface).cloned()),
        };
        address_of(&focused).or_else(|| {
            let app_id = window_names(&focused).1;
            self.space
                .elements()
                .filter(|window| *window != &focused && window_names(window).1 == app_id)
                .find_map(address_of)
        })
    }

    /// The active window's own menus, if it has any.
    pub(super) fn active_menus(&self) -> Vec<MenuEntry> {
        self.active_address()
            .and_then(|address| self.menu_bar.app_menus.get(&address).cloned())
            .unwrap_or_default()
    }

    pub(crate) fn app_windows(&self, app_id: &str) -> Vec<Window> {
        self.space
            .elements()
            .filter(|window| is_managed(window) && window_names(window).1 == app_id)
            .cloned()
            .collect()
    }

    /// A window said where its menus are.
    pub fn set_app_menu_address(&mut self, surface: &WlSurface, address: AppMenuAddress) {
        self.menu_bar.addresses.retain(|surface, _| surface.alive());
        self.menu_bar.addresses.insert(surface.clone(), address.clone());
        // The menus of windows gone go with them, or each program started leaves its own.
        let bar = &mut self.menu_bar;
        bar.app_menus.retain(|kept, _| {
            bar.addresses.values().chain(bar.x11_addresses.values()).any(|known| known == kept)
        });
        if let Some(bus) = &self.menu_bar.bus {
            bus.send(Request::AppMenus(address));
        }
    }

    /// Whether the desktop is dark, as the menu bar learned it.
    pub fn menu_bar_dark(&self) -> bool {
        self.menu_bar.dark
    }

    /// The bar as it was last drawn, for the overview to slide its content away.
    pub fn menu_bar_picture(&self) -> Option<&Picture> {
        self.menu_bar.picture.as_ref()
    }

    /// The bar's tint, which its content does not bring, when it has a background.
    pub fn menu_bar_tint(&self) -> Option<&Picture> {
        self.menu_bar.tint.as_ref().map(|(_, tint)| tint)
    }

    /// Whether the bar is there to see: not in the overview, nor over a fullscreen window.
    pub fn menu_bar_shown(&self) -> bool {
        self.overview.is_none() && self.fullscreen_window().is_none()
    }

    /// Whether the bar or an open menu is at a position, so that it is not a window's. A
    /// menu opened by a right click is there in the overview too, where the bar is not.
    pub fn menu_bar_covers(&self, pos: Point<f64, Logical>) -> bool {
        let Some(output) = self.bar_area() else {
            return false;
        };
        // A pinned panel only takes what is on it, so the windows under it keep working.
        let panel_takes_all = self.menu_bar.clock_panel().is_some() && !self.clock_panel_pinned();
        let on_pinned_panel = self.clock_panel_pinned()
            && self.local(pos).is_some_and(|local| self.clock_panel_holds(local));
        self.alert_shown()
            || self.menu_bar.menu().is_some()
            || (self.menu_bar_shown()
                && (self.menu_bar_panel_open()
                    || panel_takes_all
                    || on_pinned_panel
                    || pos.y < f64::from(output.loc.y + MENU_BAR_HEIGHT)))
    }

    /// Whether the control center, the Notification Center or a reading's panel is open.
    pub(crate) fn menu_bar_panel_open(&self) -> bool {
        self.menu_bar.control().is_some()
            || self.menu_bar.sound_panel().is_some()
            || self.menu_bar.network_panel().is_some()
            || self.menu_bar.island().is_some()
            || self.menu_bar.notification_center().is_some()
            || self.stats_panel_view().is_some()
    }

    /// Opens the clock's panel when the pointer comes to the clock, if the settings ask for it.
    pub(super) fn open_clock_on_hover(&mut self, pos: Point<f64, Logical>) {
        if !(self.config.clock_open_on_hover && self.menu_bar.popup.is_none() && self.menu_bar_shown()) {
            return;
        }
        let Some(local) = self.local(pos) else {
            return;
        };
        if let Some(clock) = self.clock_title_rect().filter(|clock| clock.contains(local)) {
            self.toggle_clock_panel(clock);
        }
    }

    /// Where the clock is in the bar.
    pub(crate) fn clock_title_rect(&self) -> Option<Rectangle<i32, Logical>> {
        self.menu_bar
            .titles
            .iter()
            .find(|title| title.source == Source::Clock)
            .map(|title| title.rect)
    }

    /// The titles of the bar's left side for the active application.
    pub(super) fn left_titles(&mut self) -> Vec<(Source, Option<String>)> {
        let mut titles = vec![(Source::System, None)];
        let Some((app_id, name)) = self.active_app() else {
            // The desktop in front, as the Finder: its Edit menu copies and pastes its files.
            if self.desktop_edit_targets().is_some() {
                titles.push((Source::Edit, Some("編輯".into())));
            }
            return titles;
        };
        titles.push((Source::App, Some(name)));
        let menus = self.active_menus();
        if menus.is_empty() {
            let actions = self.menu_bar.actions.get(&app_id).cloned().unwrap_or_default();
            if actions.iter().any(|action| action == "new-window") || self.focused_window().is_some() {
                titles.push((Source::File, Some("檔案".into())));
            }
            titles.push((Source::Edit, Some("編輯".into())));
            titles.push((Source::View, Some("顯示方式".into())));
            titles.push((Source::Window, Some("視窗".into())));
            titles.push((Source::Help, Some("輔助說明".into())));
            return titles;
        }
        // The program's menus, with Nekoland's Window menu before its Help, as on the Mac.
        let help = menus.iter().position(|menu| is_help(&menu.label));
        for (index, menu) in menus.iter().enumerate() {
            if Some(index) != help && !menu.separator {
                titles.push((Source::AppMenu(index), Some(menu.label.clone())));
            }
        }
        titles.push((Source::Window, Some("視窗".into())));
        match help {
            Some(index) => titles.push((Source::AppMenu(index), Some(menus[index].label.clone()))),
            None => titles.push((Source::Help, Some("輔助說明".into()))),
        }
        titles
    }

    /// Brings the bar and any open menu up to date before a frame.
    /// Whether the wallpaper is dark where the bar is over it, found again only when the
    /// wallpaper, how it is drawn or the output changes. Without a wallpaper, swaybg's black.
    pub(super) fn wallpaper_dark_under_bar(&mut self, output: Size<i32, Logical>) -> bool {
        let key = (self.config.wallpaper.clone(), self.config.wallpaper_mode, output);
        if let Some((found, dark)) = &self.menu_bar.wallpaper_dark {
            if *found == key {
                return *dark;
            }
        }
        // Until the wallpaper is read, the bar stays as it was.
        let before = self.menu_bar.wallpaper_dark.as_ref().map_or(self.menu_bar.dark, |(_, dark)| *dark);
        let Some(path) = key.0.clone() else {
            self.menu_bar.wallpaper_dark = Some((key, true));
            return true;
        };
        let looked = match self.menu_bar.wallpaper_looked.take() {
            Some((looking, looked)) if looking == key => looked,
            _ => {
                let (send, looked) = std::sync::mpsc::channel();
                let mode = key.1;
                crate::stacks::on_the_picture_thread(move || {
                    let home = std::env::var("HOME").unwrap_or_default();
                    let path = path.replacen('~', &home, 1);
                    // A smaller copy is enough to tell light from dark.
                    let image = gdk_pixbuf::Pixbuf::file_info(&path).and_then(|(_, width, height)| {
                        let small = gdk_pixbuf::Pixbuf::from_file_at_scale(&path, 512, -1, true).ok()?;
                        Some((small, (width, height)))
                    });
                    let dark = image.map(|(image, original)| strip_is_dark(&image, original, mode, output));
                    if dark.is_none() {
                        tracing::warn!("{path}: could not read the wallpaper");
                    }
                    let _ = send.send(dark);
                });
                looked
            }
        };
        let dark = match looked.try_recv() {
            Ok(dark) => dark.unwrap_or(self.menu_bar.dark),
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.menu_bar.wallpaper_looked = Some((key, looked));
                return before;
            }
            // Without the pictures' thread, it is never looked at.
            Err(std::sync::mpsc::TryRecvError::Disconnected) => before,
        };
        self.menu_bar.wallpaper_dark = Some((key, dark));
        dark
    }

    pub fn refresh_menu_bar(&mut self) {
        self.refresh_sharing();
        // The bar goes to the display of a window given the keyboard.
        let focused = self.focused_window().filter(is_managed);
        if focused != self.menu_bar.followed {
            if let Some(output) = focused.as_ref().and_then(|window| self.output_of(window)) {
                if self.menu_bar.display.as_ref() != Some(&output.name()) {
                    self.close_menu();
                    self.menu_bar.display = Some(output.name());
                }
            }
            self.menu_bar.followed = focused;
        }
        let Some(output) = self.bar_area() else {
            return;
        };
        let others: Vec<i32> = self
            .space
            .outputs()
            .filter_map(|other| self.space.output_geometry(other))
            .filter(|other| *other != output)
            .map(|other| other.size.w)
            .collect();
        let app = self.active_app();
        if let (Some((app_id, _)), Some(bus)) = (&app, &self.menu_bar.bus) {
            if !self.menu_bar.actions.contains_key(app_id) {
                self.menu_bar.actions.insert(app_id.clone(), Vec::new());
                bus.send(Request::Actions(app_id.clone()));
            }
        }
        self.menu_bar.poll_recording();

        self.refresh_stats();
        let clock = self.clock_face();
        let background = self.config.menu_bar_background;
        let dark = if background {
            self.menu_bar.dark
        } else {
            self.wallpaper_dark_under_bar(output.size)
        };
        let drawn = Drawn {
            width: output.size.w,
            app,
            menus: self.menu_bar.menus_revision,
            open: self.menu_bar.menu().and_then(|open| open.title),
            control: self.menu_bar.control().is_some(),
            sound_panel: self.menu_bar.sound_panel().is_some(),
            network_panel: self.menu_bar.network_panel().is_some(),
            island: self.menu_bar.island().is_some(),
            notification_center: self.menu_bar.notification_center().is_some(),
            clock_panel: self.menu_bar.clock_panel().is_some(),
            stats: (
                self.menu_bar.stats.count,
                self.menu_bar.stats.settling(self.config.animations),
                self.stats_panel_view(),
            ),
            dark,
            background,
            minute: clock.key,
            items: self.menu_bar.items_revision,
            others,
        };
        if self.menu_bar.drawn.as_ref() != Some(&drawn)
            || self.menu_bar.picture.is_none()
            || self.menu_bar.reorder.is_some()
            || !self.menu_bar.slides.is_empty()
            || self.menu_bar.island_stretching()
        {
            self.redraw_bar(drawn, &clock, output.size.w);
        }
        let tint = background.then(|| crate::glass::tint(dark, Tier::Bar));
        let key = tint.map(|tint| (output.size.w, dark, tint.3.to_bits()));
        if self.menu_bar.tint.as_ref().map(|(made, _)| *made) != key {
            self.menu_bar.tint = key.zip(tint).and_then(|(key, (r, g, b, a))| {
                let surface = text::canvas(output.size.w.max(1), MENU_BAR_HEIGHT).ok()?;
                let cr = Context::new(&surface).ok()?;
                cr.set_source_rgba(r, g, b, a);
                cr.paint().ok()?;
                drop(cr);
                Some((key, text::picture(surface)?))
            });
        }

        let dark = self.menu_bar.dark;
        let levels = self.menu_bar.menu().map_or(0, |open| open.levels.len());
        while self.menu_bar.menu_ids.len() < levels {
            self.menu_bar.menu_ids.push(Id::new());
        }
        if let Some(open) = self.menu_bar.menu_mut() {
            for level in &mut open.levels {
                MenuBar::draw_menu(dark, level);
            }
        }
        self.refresh_control_center();
        self.refresh_sound_panel();
        self.refresh_network_panel();
        self.refresh_island();
        self.refresh_notification_center();
        self.menu_bar.agenda.refresh();
        self.refresh_clock_panel();
        self.refresh_alert();
        self.refresh_switcher();
        self.refresh_snap_layouts();
        self.refresh_snap_assist();
        self.refresh_divider();
        self.refresh_widgets();
    }

    /// Draws the bar again as `drawn` describes it, `own_width` wide, and once for each other
    /// display's width, as those bars are drawn.
    pub(super) fn redraw_bar(&mut self, drawn: Drawn, clock: &Face, own_width: i32) {
        let (dark, background) = (drawn.dark, drawn.background);
        // A menu of an application that is no longer active goes with it.
        if self
            .menu_bar
            .drawn
            .as_ref()
            .is_some_and(|before| before.app != drawn.app)
            && self.menu_bar.menu().is_some()
        {
            self.menu_bar.popup = None;
        }
        let titles = self.left_titles();
        // Drawn first, as drawing the bar keeps where its titles are, and without the
        // open menu's title lit, which is the bar in use's.
        let open = self.menu_bar.popup.take();
        let waits = text::icon_waits();
        let mut others = Vec::new();
        for &width in &drawn.others {
            if others.iter().any(|(drawn, _, _)| *drawn == width) {
                continue;
            }
            self.menu_bar.draw_bar(width, titles.clone(), clock, (dark, background), &self.config);
            if let Some(picture) = self.menu_bar.picture.take() {
                others.push((width, picture, Id::new()));
            }
        }
        self.menu_bar.other_pictures = others;
        self.menu_bar.popup = open;
        self.menu_bar.draw_bar(own_width, titles, clock, (dark, false), &self.config);
        self.menu_bar.drawn = (text::icon_waits() == waits).then(|| Drawn {
            open: self.menu_bar.menu().and_then(|open| open.title),
            ..drawn
        });
    }

    /// What the bar and its open menus put on screen, front first.
    pub fn menu_bar_overlays(&self) -> Vec<Overlay<'_>> {
        let Some(output) = self.bar_area() else {
            return Vec::new();
        };
        let bar = &self.menu_bar;
        let mut overlays = Vec::new();
        if let Some(open) = bar.menu() {
            for (level, id) in open.levels.iter().zip(&bar.menu_ids).rev() {
                if let Some(picture) = &level.picture {
                    overlays.push(Overlay {
                        fade: bar.popup_fade(self.config.animations),
                        id,
                        rect: Rectangle::new(level.rect.loc + output.loc, level.rect.size),
                        glass: Some((Tier::Menu, MENU_RADIUS)),
                        alpha: 1.0,
                        picture,
                    });
                }
            }
        }
        // Over a fullscreen window too, as the bar is not.
        if let Some(switcher) = self.switcher_overlay() {
            overlays.insert(0, switcher);
        }
        overlays.extend(self.snap_layouts_overlay());
        overlays.extend(self.snap_assist_overlay());
        overlays.extend(self.divider_overlay());
        overlays.extend(self.widgets_overlay());
        if !self.menu_bar_shown() {
            return overlays;
        }
        overlays.extend(self.control_center_overlay());
        overlays.extend(self.sound_panel_overlay());
        overlays.extend(self.network_panel_overlay());
        overlays.extend(self.island_overlays());
        overlays.extend(self.stats_overlay());
        overlays.extend(self.clock_panel_overlay());
        // An alert is over everything, so it is first.
        if let Some(alert) = self.alert_overlay() {
            overlays.insert(0, alert);
        }
        let rect = Rectangle::new(output.loc, (output.size.w, MENU_BAR_HEIGHT).into());
        // While the desktops slide, the content slides over the glass and tint, which stay.
        if let Some(picture) = bar.picture.as_ref().filter(|_| self.menu_bar_slide(output.size.w).is_none()) {
            overlays.push(Overlay {
                fade: 1.0,
                id: &bar.content_id,
                rect,
                glass: None,
                alpha: 1.0,
                picture,
            });
        }
        if let Some(picture) = self.menu_bar_tint() {
            overlays.push(Overlay {
                fade: 1.0,
                id: &bar.bar_id,
                rect,
                glass: Some((Tier::Bar, 0)),
                alpha: 1.0,
                picture,
            });
        }
        // Under the bar, which what is scrolled up goes behind, as on the Mac.
        overlays.extend(self.notification_center_overlays());
        // The other displays' bars are dimmed, as on the Mac.
        for other in self.space.outputs().filter_map(|other| self.space.output_geometry(other)) {
            let Some((_, picture, id)) = bar.other_pictures.iter().find(|(width, _, _)| *width == other.size.w) else {
                continue;
            };
            if other == output {
                continue;
            }
            overlays.push(Overlay {
                fade: 1.0,
                id,
                rect: Rectangle::new(other.loc, (other.size.w, MENU_BAR_HEIGHT).into()),
                glass: self.config.menu_bar_background.then_some((Tier::Bar, 0)),
                alpha: INACTIVE_BAR_ALPHA,
                picture,
            });
        }
        overlays
    }

    /// Takes in what the D-Bus thread and the sound watcher learned.
    pub fn menu_bar_event(&mut self, event: Event) {
        // A slider of the sound being dragged is ahead of what was read of it, which would
        // pull it back: the sound is read again once it is let go.
        if matches!(event, Event::Sound(_)) && self.sound_dragging() {
            return;
        }
        let bar = &mut self.menu_bar;
        match event {
            Event::Actions { app_id, actions } => {
                bar.actions.insert(app_id, actions);
                bar.menus_revision += 1;
            }
            Event::AppMenus { address, menus } => {
                if bar.app_menus.get(&address) == Some(&menus) {
                    return;
                }
                bar.app_menus.insert(address.clone(), menus);
                bar.menus_revision += 1;
                // An open menu of the program shows what it says now, unless a submenu
                // is open, which would lose its place.
                if self.active_address() == Some(address) {
                    self.reopen_app_menu();
                }
            }
            Event::X11Menu { window, address } => {
                match address {
                    Some(address) => {
                        bar.x11_addresses.insert(window, address.clone());
                        if let Some(bus) = &bar.bus {
                            bus.send(Request::AppMenus(address));
                        }
                    }
                    None => {
                        bar.x11_addresses.remove(&window);
                    }
                }
                bar.menus_revision += 1;
            }
            Event::MenusChanged(bus_name) => bar.ask_menus_again(&bus_name),
            Event::Item(item) => {
                match bar.items.iter_mut().find(|known| known.key == item.key) {
                    Some(known) => *known = item,
                    None => bar.items.push(item),
                }
                bar.items_revision += 1;
                bar.icons.clear();
            }
            Event::ItemGone(key) => {
                bar.items.retain(|item| item.key != key);
                bar.items_revision += 1;
                if bar.menu().is_some() {
                    bar.popup = None;
                }
            }
            Event::Dark(dark) => {
                bar.dark = dark;
                // X11 programs are told to be dark too.
                crate::xsettings::sync();
            }
            // Banners and the Notification Center's list, which the notices take.
            Event::Notify(_) | Event::CloseNotification(_) => {}
            // What is typed into the applications' search field.
            Event::Ime(event) => self.ime_event(event),
            Event::Launcher { sender, app_id, update } => self.dock_launcher(sender, &app_id, &update),
            Event::LauncherGone(sender) => {
                self.dock_launcher_gone(&sender);
                self.portal_gone(&sender);
            }
            Event::Portal(call) => self.portal_call(call),
            Event::Orientation(orientation) => self.orientation_changed(orientation),
            Event::Sleeping(sleeping) => {
                self.lighting.sleeping(sleeping);
                self.prepare_for_sleep(sleeping)
            }
            Event::Sound(mixer) => self.sound_event(mixer),
            Event::Network(network) => {
                bar.network = network;
                bar.items_revision += 1;
            }
            Event::Battery(battery) => {
                let before = std::mem::replace(&mut bar.battery, battery);
                bar.items_revision += 1;
                self.battery_changed(before);
            }
            Event::Vpn(tunnels) => self.vpn_event(tunnels),
            Event::InUse(devices, users) => {
                bar.in_use = crate::privacy::InUse { screen: bar.in_use.screen, ..devices };
                bar.users = users;
                bar.items_revision += 1;
            }
        }
    }

    /// Takes in what the sound watcher read of the mixer: the volume the bar shows, and
    /// whether the microphone is muted or recorded from.
    pub(super) fn sound_event(&mut self, mixer: Option<crate::sound::Mixer>) {
        let volume = mixer.as_ref().and_then(|mixer| mixer.output()).map(|device| device.volume);
        let muted = mixer.as_ref().and_then(|mixer| mixer.input()).is_some_and(|input| input.volume.muted);
        self.lighting.muted(muted);
        let bar = &mut self.menu_bar;
        let recording = |mixer: &Option<crate::sound::Mixer>| mixer.as_ref().is_some_and(|mixer| !mixer.recorders.is_empty());
        if recording(&bar.mixer) != recording(&mixer) {
            bar.items_revision += 1;
        }
        bar.mixer = mixer;
        // The bar shows the default output's volume only.
        if bar.sound != volume {
            bar.sound = volume;
            bar.items_revision += 1;
        }
    }

    /// Takes in the VPN helper's profiles, and asks in Settings about one that came to ask
    /// for a password.
    pub(super) fn vpn_event(&mut self, tunnels: Option<Vec<crate::vpn::Tunnel>>) {
        let bar = &mut self.menu_bar;
        // A profile that comes to ask for a password is asked about in Settings, as
        // Plaitway's app opened its window; Settings open already asks by itself.
        let newly_asks = tunnels.iter().flatten().any(|tunnel| {
            tunnel.asks_for_password()
                && !bar.vpn.iter().flatten().any(|old| old.id == tunnel.id && old.asks_for_password())
        });
        bar.vpn = tunnels;
        bar.items_revision += 1;
        if newly_asks && self.app_windows(crate::vpn::SETTINGS_APP_ID).is_empty() {
            self.run_menu_command(Command::SettingsPage(crate::vpn::SETTINGS_PAGE));
        }
    }

    pub(super) fn reopen_app_menu(&mut self) {
        let Some((open, title)) = self
            .menu_bar
            .menu()
            .and_then(|open| Some((open, open.title?)))
        else {
            return;
        };
        let source = self.menu_bar.titles.get(title).map(|title| title.source.clone());
        if open.levels.len() == 1 && matches!(source, Some(Source::AppMenu(_))) {
            let highlighted = open.levels[0].highlighted;
            let search = open.search.as_ref().map(|(query, _)| query.clone());
            self.open_menu(title, false);
            if let Some(open) = self.menu_bar.menu_mut() {
                if let Some(query) = search {
                    if let Some((typed, _)) = open.search.as_mut() {
                        *typed = query;
                    }
                }
                if let Some(level) = open.levels.first_mut() {
                    level.highlighted =
                        highlighted.filter(|&index| level.entries.get(index).is_some_and(Entry::reachable));
                }
            }
            self.update_search();
        }
    }

    pub(crate) fn local(&self, pos: Point<f64, Logical>) -> Option<Point<i32, Logical>> {
        let output = self.bar_area()?;
        Some(pos.to_i32_floor() - output.loc)
    }

    pub(super) fn title_at(&self, local: Point<i32, Logical>) -> Option<usize> {
        if !self.menu_bar_shown() {
            return None;
        }
        self.menu_bar
            .titles
            .iter()
            .position(|title| title.rect.contains(local))
    }

    /// The deepest open menu at a position, and the entry there if one can be landed on.
    pub(super) fn level_at(&self, local: Point<i32, Logical>) -> Option<(usize, Option<usize>)> {
        let open = self.menu_bar.menu()?;
        open.levels.iter().enumerate().rev().find_map(|(index, level)| {
            level.rect.contains(local).then(|| {
                let row = level
                    .rows
                    .iter()
                    .position(|row| row.contains(local))
                    .filter(|&row| level.entries[row].reachable());
                (index, row)
            })
        })
    }

    /// Closes whatever menu or panel the bar has open, the one place each of them is closed
    /// from, so one opening closes all the others.
    pub fn close_menu(&mut self) {
        match self.menu_bar.popup.take() {
            // The island's list goes back into its capsule.
            Some(Popup::Island(panel)) => self.menu_bar.island_aside = Some(panel.leave()),
            Some(Popup::Notifications(center)) if self.config.animations => {
                self.menu_bar.notifications_aside = Some(center.leave());
            }
            _ => {}
        }
    }

    /// The main display's size.
    pub(crate) fn output_size(&self) -> Size<i32, Logical> {
        self.output_area().map(|area| area.size).unwrap_or_default()
    }

    /// The size of the display whose bar is the one to use.
    pub(crate) fn bar_size(&self) -> Size<i32, Logical> {
        self.bar_area().map(|area| area.size).unwrap_or_default()
    }

    /// Where the control center's icon is in the bar, which the control center opens under.
    pub(crate) fn control_center_anchor(&self) -> Option<Rectangle<i32, Logical>> {
        let title = self.menu_bar.titles.iter().find(|title| matches!(title.source, Source::Control))?;
        Some(title.rect)
    }

    /// Opens the panel of the system reading the bar's order calls `name`, as pressing its
    /// item does, or closes it when open; false where the bar shows no such reading.
    pub(crate) fn toggle_stats_item(&mut self, name: &str) -> bool {
        let found = self.menu_bar.titles.iter().position(|title| matches!(&title.source, Source::Stats(view) if view.order_name() == name));
        found.map(|title| self.open_menu(title, false)).is_some()
    }

    /// Where the sound's panel opens under: the bar's sound item, or with that left out of
    /// the bar, the control center's icon.
    pub(crate) fn sound_anchor(&self) -> Option<Rectangle<i32, Logical>> {
        let find = |source| self.menu_bar.titles.iter().find(|title| title.source == source).map(|title| title.rect);
        find(Source::Sound).or_else(|| find(Source::Control))
    }

    /// Where the network's panel opens under: the bar's network item.
    pub(crate) fn network_anchor(&self) -> Option<Rectangle<i32, Logical>> {
        self.menu_bar.titles.iter().find(|title| title.source == Source::Network).map(|title| title.rect)
    }

    /// Where the island's capsule is in the bar, while it shows.
    pub(crate) fn island_anchor(&self) -> Option<Rectangle<i32, Logical>> {
        self.menu_bar.titles.iter().find(|title| title.source == Source::Island).map(|title| title.rect)
    }

    /// Opens the menu of a title, or for a status item without one, activates it.
    pub(super) fn open_menu(&mut self, title: usize, highlight_first: bool) {
        let Some(source) = self.menu_bar.titles.get(title).map(|title| title.source.clone()) else {
            return;
        };
        match source {
            Source::Stats(view) => {
                self.toggle_stats_panel(view, self.menu_bar.titles[title].rect);
                return;
            }
            Source::Control => {
                self.toggle_control_center(self.menu_bar.titles[title].rect);
                return;
            }
            Source::Sound => {
                self.toggle_sound_panel();
                return;
            }
            Source::Network => {
                self.toggle_network_panel();
                return;
            }
            Source::Island => {
                self.toggle_island();
                return;
            }
            Source::Clock => {
                self.toggle_clock_panel(self.menu_bar.titles[title].rect);
                return;
            }
            Source::Recording => {
                self.close_menu();
                config::spawn("nekoland-shot record-stop");
                return;
            }
            Source::RecordingPause => {
                self.close_menu();
                config::spawn("nekoland-shot record-pause");
                return;
            }
            _ => {}
        }
        if source.opens_notifications() {
            self.toggle_notification_center();
            return;
        }
        let help = match &source {
            Source::Help => true,
            Source::AppMenu(index) => self
                .active_menus()
                .get(*index)
                .is_some_and(|menu| is_help(&menu.label)),
            _ => false,
        };
        let mut entries = self.menu_entries(&source);
        // Help holds the search of every menu, so it opens even with nothing else in it.
        if entries.is_empty() && !help {
            self.close_menu();
            if let (Source::Status(item), Some(bus)) = (&source, &self.menu_bar.bus) {
                let rect = self.menu_bar.titles[title].rect;
                bus.send(Request::ItemActivate {
                    item: item.clone(),
                    x: rect.loc.x,
                    y: MENU_BAR_HEIGHT,
                });
            }
            return;
        }
        // Programs' menus are asked for again on opening, for entries that come and go.
        if matches!(source, Source::AppMenu(_)) {
            if let (Some(address), Some(bus)) = (self.active_address(), &self.menu_bar.bus) {
                bus.send(Request::AppMenus(address));
            }
        }
        let search = help.then(|| {
            let base = entries.clone();
            entries.insert(0, Entry::search_field(""));
            (String::new(), base)
        });
        let anchor = self.menu_bar.titles[title].rect;
        let (rect, rows) = MenuBar::place_menu(&entries, anchor, false, self.bar_size());
        let highlighted = highlight_first
            .then(|| entries.iter().position(Entry::reachable))
            .flatten();
        self.menu_bar.show(Popup::Menu(OpenMenu {
            title: Some(title),
            levels: vec![Level {
                entries,
                rect,
                rows,
                highlighted,
                picture: None,
                drawn: None,
            }],
            search,
            last_pointer: None,
        }));
    }

    /// Opens a menu of these entries beside `anchor`, the strip across the Dock at an icon,
    /// on the side away from the Dock's edge.
    pub fn open_dock_menu(&mut self, entries: Vec<Entry>, anchor: Rectangle<i32, Logical>, gap: i32) {
        let output = self.bar_size();
        let (rect, rows) = MenuBar::place_menu(&entries, anchor, false, output);
        let loc = crate::dock::beside(
            self.config.dock_position,
            Rectangle::from_size(output),
            anchor,
            rect.size,
            gap,
        );
        let shift = loc - rect.loc;
        self.menu_bar.show(Popup::Menu(OpenMenu {
            title: None,
            levels: vec![Level {
                entries,
                rect: Rectangle::new(loc, rect.size),
                rows: rows
                    .into_iter()
                    .map(|row| Rectangle::new(row.loc + shift, row.size))
                    .collect(),
                highlighted: None,
                picture: None,
                drawn: None,
            }],
            search: None,
            last_pointer: None,
        }));
    }

    /// Opens the 視窗 menu at the top left of the window in front, with moving, resizing and
    /// closing it too, as Alt+Space does on Windows.
    pub(crate) fn open_window_menu(&mut self) {
        let Some(window) = self.focused_window().filter(is_managed) else {
            return;
        };
        let Some(at) = self.space.element_location(&window).and_then(|at| self.local(at.to_f64())) else {
            return;
        };
        let mut entries = self.menu_entries(&Source::Window);
        entries.extend([
            Entry::separator(),
            Entry::item("關閉視窗", Command::CloseWindow).shortcut(&self.shortcut_label("close-window")),
        ]);
        self.open_menu_at(entries, at);
        self.highlight_first_entry();
    }

    /// Highlights the first entry that can be chosen in a menu opened from the keyboard,
    /// for the arrow keys to go on from.
    pub(crate) fn highlight_first_entry(&mut self) {
        if let Some(level) = self.menu_bar.menu_mut().and_then(|open| open.levels.first_mut()) {
            level.highlighted = level
                .entries
                .iter()
                .position(|entry| entry.enabled && (entry.command.is_some() || !entry.children.is_empty()));
        }
    }

    /// Opens a menu of these entries with a corner at `point`, as a right click on the
    /// desktop does: its top left one, or, where it would not fit, the one on the other
    /// side, as the Mac's menus turn.
    pub fn open_menu_at(&mut self, entries: Vec<Entry>, point: Point<i32, Logical>) {
        let output = self.bar_size();
        let (rect, rows) =
            MenuBar::place_menu(&entries, Rectangle::new(point, Size::default()), false, output);
        let loc = Point::from((
            menu_side(point.x, rect.size.w, 6, output.w - 6),
            menu_side(point.y, rect.size.h, MENU_BAR_HEIGHT, output.h - 6),
        ));
        let shift = loc - rect.loc;
        self.menu_bar.show(Popup::Menu(OpenMenu {
            title: None,
            levels: vec![Level {
                entries,
                rect: Rectangle::new(loc, rect.size),
                rows: rows
                    .into_iter()
                    .map(|row| Rectangle::new(row.loc + shift, row.size))
                    .collect(),
                highlighted: None,
                picture: None,
                drawn: None,
            }],
            search: None,
            last_pointer: None,
        }));
    }

    /// Opens the submenu of a row of a level beside it, closing any deeper one.
    pub(super) fn open_submenu(&mut self, level: usize, row: usize, highlight_first: bool) {
        let size = self.bar_size();
        let Some(open) = self.menu_bar.menu_mut() else {
            return;
        };
        open.levels.truncate(level + 1);
        let parent = &open.levels[level];
        let entries = parent.entries[row].children.clone();
        if entries.is_empty() {
            return;
        }
        let (rect, rows) = MenuBar::place_menu(&entries, parent.rows[row], true, size);
        let highlighted = highlight_first
            .then(|| entries.iter().position(Entry::reachable))
            .flatten();
        open.levels.push(Level {
            entries,
            rect,
            rows,
            highlighted,
            picture: None,
            drawn: None,
        });
    }

}

impl Nekoland {
    /// Whether the open popup is the one of the bar's title at `title`.
    pub(super) fn popup_is_of(&self, title: usize) -> bool {
        let Some(source) = self.menu_bar.titles.get(title).map(|title| &title.source) else {
            return false;
        };
        match &self.menu_bar.popup {
            Some(Popup::Menu(open)) => open.title == Some(title),
            Some(Popup::Control(_)) => *source == Source::Control,
            Some(Popup::Sound(_)) => *source == Source::Sound,
            Some(Popup::Network(_)) => *source == Source::Network,
            Some(Popup::Island(_)) => *source == Source::Island,
            Some(Popup::Notifications(_)) => source.opens_notifications(),
            Some(Popup::Clock(_)) => *source == Source::Clock,
            Some(Popup::Stats(panel)) => matches!(source, Source::Stats(view) if view.owns(panel.view)),
            None => false,
        }
    }

    /// Whether the open popup gives way to the title the pointer comes to: not one opened
    /// away from the bar, as the Dock's menus, nor while something on it is dragged.
    pub(super) fn popup_follows_pointer(&self) -> bool {
        match &self.menu_bar.popup {
            Some(Popup::Menu(open)) => open.title.is_some(),
            Some(Popup::Control(control)) => !control.dragging(),
            Some(Popup::Sound(panel)) => !panel.dragging(),
            Some(Popup::Stats(_)) => !self.menu_bar.stats.dragging(),
            Some(_) => true,
            None => false,
        }
    }

    /// A button went down, `secondary` for the right one. Returns whether the bar took it.
    pub fn menu_bar_press(&mut self, pos: Point<f64, Logical>, secondary: bool) -> bool {
        if !self.menu_bar_covers(pos) {
            return false;
        }
        if self.alert_shown() {
            self.dismiss_alert();
            return true;
        }
        let Some(local) = self.local(pos) else {
            return false;
        };
        if let Some(title) = self.title_at(local) {
            let ctrl = self
                .seat
                .get_keyboard()
                .is_some_and(|keyboard| keyboard.modifier_state().ctrl);
            if let Some(name) = self.menu_bar.order_name(&self.menu_bar.titles[title].source).filter(|_| ctrl) {
                self.close_menu();
                let rect = self.menu_bar.titles[title].rect;
                self.menu_bar.reorder = Some(Reorder {
                    name,
                    grab: f64::from(local.x - rect.loc.x),
                    pointer: f64::from(local.x - self.bar_size().w),
                    order: self.menu_bar.movable_titles().into_iter().map(|(name, _)| name).collect(),
                });
                self.menu_bar.slid = Instant::now();
                return true;
            }
            if let Source::Status(key) = &self.menu_bar.titles[title].source {
                if crate::xtray::is_icon(key) {
                    let key = key.clone();
                    let rect = self.menu_bar.titles[title].rect;
                    let Some(area) = self.bar_area() else {
                        return true;
                    };
                    self.close_menu();
                    let under = Point::from((
                        f64::from(area.loc.x + rect.loc.x) + f64::from(rect.size.w) / 2.0,
                        f64::from(area.loc.y + MENU_BAR_HEIGHT),
                    ));
                    crate::xtray::click(&key, if secondary { 3 } else { 1 }, under, self.display_scale());
                    return true;
                }
            }
            if self.popup_is_of(title) {
                self.close_menu();
            } else {
                self.open_menu(title, false);
            }
            return true;
        }
        let taken = match &self.menu_bar.popup {
            Some(Popup::Control(_)) => self.control_press(local),
            Some(Popup::Sound(_)) => self.sound_press(local),
            Some(Popup::Network(_)) => self.network_press(local),
            Some(Popup::Island(_)) => self.island_press(local),
            Some(Popup::Stats(_)) => self.stats_press(local),
            Some(Popup::Notifications(_)) => self.notification_center_press(local),
            Some(Popup::Clock(_)) => self.clock_panel_press(local) || self.clock_panel_pinned(),
            // A click anywhere else only dismisses the menus; it does not reach a window.
            Some(Popup::Menu(_)) | None => self.level_at(local).is_some(),
        };
        if !taken {
            self.close_menu();
        }
        true
    }

    /// The pointer moved: open menus follow it across the bar, light the entry under it,
    /// and open the submenu of that entry.
    pub fn menu_bar_motion(&mut self, pos: Point<f64, Logical>) {
        if self.menu_bar.reorder.is_some() {
            if let Some(area) = self.bar_area() {
                self.menu_bar.reorder_to(pos.x - f64::from(area.loc.x), area.size.w);
            }
            return;
        }
        if self.menu_bar.popup.is_none() {
            self.open_clock_on_hover(pos);
            return;
        }
        let menu = self.menu_bar.menu().is_some();
        if !menu && !self.menu_bar_shown() {
            return;
        }
        let Some(local) = self.local(pos) else {
            return;
        };
        // As from one menu to the next on the Mac, the pointer going along the bar opens what
        // is under it in the place of what was open.
        let over = self.title_at(local);
        if let Some(title) = over.filter(|&title| self.popup_follows_pointer() && !self.popup_is_of(title)) {
            self.open_menu(title, false);
            return;
        }
        match &self.menu_bar.popup {
            Some(Popup::Control(_)) => return self.control_motion(local),
            Some(Popup::Sound(_)) => return self.sound_motion(local),
            Some(Popup::Network(_)) => return self.network_motion(local),
            Some(Popup::Island(_)) => return self.island_motion(local),
            Some(Popup::Stats(_)) => return self.stats_motion(local),
            Some(Popup::Notifications(_)) => return self.notification_center_motion(local),
            Some(Popup::Clock(_)) => return self.clock_panel_motion(local),
            Some(Popup::Menu(_)) | None => {}
        }
        if over.is_some() {
            return;
        }
        let Some((level, row)) = self.level_at(local) else {
            return;
        };
        let Some(open) = self.menu_bar.menu_mut() else {
            return;
        };
        let previous = open.last_pointer.replace(local);

        // On the way from a row into its submenu, the pointer may cross other rows; while it
        // heads for the submenu, they do not take over.
        if let (Some(child), Some(from)) = (open.levels.get(level + 1), previous) {
            let parent_row = open.levels[level].highlighted;
            if row != parent_row {
                let edge_x = if child.rect.loc.x > open.levels[level].rect.loc.x {
                    child.rect.loc.x
                } else {
                    child.rect.loc.x + child.rect.size.w
                };
                let top = Point::from((edge_x, child.rect.loc.y));
                let bottom = Point::from((edge_x, child.rect.loc.y + child.rect.size.h));
                if in_triangle(local, from, top, bottom) {
                    return;
                }
            }
        }

        open.levels.truncate(level + 1);
        open.levels[level].highlighted = row;
        let has_children = row.is_some_and(|row| !open.levels[level].entries[row].children.is_empty());
        if let (Some(row), true) = (row, has_children) {
            self.open_submenu(level, row, false);
        }
    }

    /// A button came up: over an entry, that entry is chosen, whether it was clicked or
    /// the press that opened the menu was dragged onto it.
    pub fn menu_bar_release(&mut self, pos: Point<f64, Logical>) {
        if let Some(drag) = self.menu_bar.reorder.take() {
            let order = merged_order(&self.config.menu_bar_order, drag.order);
            if order != self.config.menu_bar_order {
                self.config.menu_bar_order = order;
                config::save_menu_bar_order(&self.config.menu_bar_order);
            }
            return;
        }
        let Some(local) = self.local(pos) else {
            return;
        };
        match &self.menu_bar.popup {
            Some(Popup::Control(_)) => return self.control_release(local),
            Some(Popup::Sound(_)) => return self.sound_release(local),
            Some(Popup::Network(_)) => return self.network_release(local),
            Some(Popup::Island(_)) => return self.island_release(local),
            Some(Popup::Stats(_)) => return self.stats_release(local),
            Some(Popup::Notifications(_)) => return self.notification_center_release(local),
            Some(Popup::Clock(_)) => return self.clock_panel_release(local),
            Some(Popup::Menu(_)) => {}
            None => return,
        }
        if let Some((level, Some(row))) = self.level_at(local) {
            self.choose(level, row);
        }
    }

    /// A key while a menu is open. Every key goes to the menus then; in a Help menu,
    /// typing searches.
    pub fn menu_bar_key(&mut self, sym: Keysym, typed: Option<char>) {
        let Some(open) = self.menu_bar.menu() else {
            return;
        };
        let title = open.title;
        let titles = self.menu_bar.titles.len();
        let depth = open.levels.len() - 1;
        let searching = open.search.is_some() && depth == 0;

        if searching {
            let edit = match (sym, typed) {
                (Keysym::BackSpace, _) => Some(None),
                (Keysym::Return | Keysym::KP_Enter | Keysym::Escape | Keysym::Up | Keysym::Down, _) => None,
                (_, Some(character)) if !character.is_control() => Some(Some(character)),
                _ => None,
            };
            if let Some(edit) = edit {
                if let Some((query, _)) = self.menu_bar.menu_mut().and_then(|open| open.search.as_mut()) {
                    match edit {
                        Some(character) => query.push(character),
                        None => {
                            query.pop();
                        }
                    }
                }
                self.update_search();
                return;
            }
        }

        let step = |level: &Level, forward: bool| {
            let count = level.entries.len();
            let mut index = level.highlighted;
            for _ in 0..count {
                let next = match (index, forward) {
                    (None, true) => 0,
                    (None, false) => count - 1,
                    (Some(at), true) => (at + 1) % count,
                    (Some(at), false) => (at + count - 1) % count,
                };
                if level.entries[next].reachable() {
                    return Some(next);
                }
                index = Some(next);
            }
            level.highlighted
        };
        let current = &open.levels[depth];
        let highlighted = current.highlighted;
        let opens_submenu = highlighted.is_some_and(|row| !current.entries[row].children.is_empty());

        match sym {
            Keysym::Escape | Keysym::Left if depth > 0 => {
                if let Some(open) = self.menu_bar.menu_mut() {
                    open.levels.truncate(depth);
                }
            }
            Keysym::Escape => self.close_menu(),
            Keysym::Left => {
                if let Some(title) = title {
                    self.open_menu((title + titles - 1) % titles, true);
                }
            }
            Keysym::Right if opens_submenu => {
                if let Some(row) = highlighted {
                    self.open_submenu(depth, row, true);
                }
            }
            Keysym::Right => {
                if let Some(title) = title {
                    self.open_menu((title + 1) % titles, true);
                }
            }
            Keysym::Down | Keysym::Up => {
                if let Some(open) = self.menu_bar.menu_mut() {
                    let level = &mut open.levels[depth];
                    level.highlighted = step(level, sym == Keysym::Down);
                }
            }
            Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                if let Some(row) = highlighted {
                    if opens_submenu {
                        self.open_submenu(depth, row, true);
                    } else {
                        self.choose(depth, row);
                    }
                }
            }
            _ => {}
        }
    }

}
