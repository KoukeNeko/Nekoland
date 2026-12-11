use std::time::Instant;

use smithay::desktop::Window;

use crate::{
    config,
    dbus::{AppMenuAddress, Request},
    desktop::DesktopCommand,
    text,
    windows::{is_managed, window_names},
    Nekoland,
};

use super::draw::{is_help, searchable};
use super::*;

impl MenuBar {
    pub(super) fn icon(
        &mut self,
        key: &str,
        name: &str,
        theme_path: &str,
        pixmap: Option<&(i32, i32, Vec<u8>)>,
        tint: Rgb,
    ) -> Option<ImageSurface> {
        let cache_key = format!("{key}|{name}|{tint:?}|{}", text::picture_scale());
        if let Some(icon) = self.icons.get(&cache_key) {
            return icon.clone();
        }
        let waits = text::icon_waits();
        let icon = (!name.is_empty())
            .then(|| text::named_icon(name, theme_path, STATUS_ICON, tint))
            .flatten()
            .or_else(|| {
                let (width, height, argb) = pixmap?;
                text::pixmap_icon(*width, *height, argb)
            });
        // One not found is looked for again as the bar is next drawn, rather than left out
        // until the program changes it, which an input method may never do.
        let found = text::icon_waits() == waits;
        if icon.is_some() && found {
            self.icons.insert(cache_key, icon.clone());
        }
        // Still a place to click for its menu, not a gap, while its own cannot be shown.
        icon.or_else(|| found.then(|| text::named_icon(FALLBACK_STATUS_ICON, "", STATUS_ICON, tint)).flatten())
    }

    /// The network item's menu: what the connection is, and its address.
    pub(super) fn network_entries(&self) -> Vec<Entry> {
        match &self.network {
            Some(network) => {
                let kind = if network.wireless { "Wi-Fi" } else { "乙太網路" };
                let state = if network.connected {
                    "已連線"
                } else {
                    "未連線"
                };
                let mut entries = vec![
                    Entry::note(format!("{kind}：{state}")),
                    Entry::note(network.interface.clone()),
                ];
                if let Some(address) = network.address {
                    entries.push(Entry::note(format!("IP 位址 {address}")));
                }
                entries
            }
            None => Vec::new(),
        }
    }

    /// The battery item's menu, as the Mac's: its charge, the power source and the time left,
    /// Low Power Mode, the applications using significant energy, and the battery's settings.
    pub(super) fn battery_entries(&self) -> Vec<Entry> {
        let Some(battery) = self.battery else {
            return Vec::new();
        };
        let source = if battery.adapter { "電源轉接器" } else { "電池" };
        // Held below full on the adapter, it says so, and until when, as the Mac's does.
        let held = self.charge_note.as_ref().filter(|_| battery.adapter && !battery.charging);
        let time = if held.is_some() { "已暫停充電".to_string() } else { crate::power::time_left_text(&battery) };
        let mut entries = vec![
            Entry::note("電池").shortcut(&format!("{}%", battery.percent)),
            Entry::note(format!("電源：{source}")),
            Entry::note(time),
        ];
        entries.extend(self.charge_note.clone().filter(|_| battery.adapter).map(Entry::note));
        entries.extend([
            Entry::separator(),
            Entry::item("低耗電模式", Command::LowPower(!self.low_power)).checked(self.low_power),
            Entry::separator(),
            Entry::note("大量耗用電量的 App"),
        ]);
        let busy = crate::power::busy_apps();
        if busy.is_empty() {
            entries.push(Entry::note("沒有大量耗用電量的 App"));
        }
        // Each opens 工作管理員, as the Mac's opens Activity Monitor.
        entries.extend(busy.into_iter().map(|app| Entry::item(app, Command::Spawn("nekoland-tasks".into()))));
        entries.extend([Entry::separator(), Entry::item("電池設定⋯", Command::SettingsPage("電源"))]);
        entries
    }

    /// Collects screen-recording state updated by the background watcher every `RECORDING_POLL`.
    pub(super) fn poll_recording(&mut self) {
        let now = Instant::now();
        if self.recording_watch.updates.is_none()
            && self.recording_watch.retry_after.is_none_or(|at| now >= at)
        {
            match RecordingWatcher::spawn() {
                Some(rx) => {
                    self.recording_watch.updates = Some(rx);
                    self.recording_watch.retry_after = None;
                }
                None => self.recording_watch.retry_after = Some(now + WORKER_RETRY),
            }
        }
        let mut disconnected = false;
        if let Some(updates) = self.recording_watch.updates.as_ref() {
            loop {
                match updates.try_recv() {
                    Ok(state) => {
                        self.recording_clicks = state.clicks;
                        self.recording_sound = state.sound;
                        if (state.on, state.paused) != (self.recording, self.recording_paused) {
                            self.recording = state.on;
                            self.recording_paused = state.paused;
                            self.items_revision += 1;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            self.recording_watch.updates = None;
            self.recording_watch.retry_after = Some(now + WORKER_RETRY);
        }
    }

    /// Asks again for the menus of each program on the bus named `bus_name`, which changed.
    pub(super) fn ask_menus_again(&self, bus_name: &str) {
        let addresses: Vec<AppMenuAddress> = self
            .addresses
            .values()
            .chain(self.x11_addresses.values())
            .filter(|address| match address {
                AppMenuAddress::Dbusmenu { bus, .. } | AppMenuAddress::Gtk { bus, .. } => *bus == bus_name,
            })
            .cloned()
            .collect();
        if let Some(bus) = &self.bus {
            for address in addresses {
                bus.send(Request::AppMenus(address));
            }
        }
    }

}

impl Nekoland {
    /// Every menu of the active application but Help, with its title, for searching.
    pub(super) fn all_menus(&mut self) -> Vec<(String, Vec<Entry>)> {
        let titles = self.left_titles();
        titles
            .into_iter()
            .filter(|(source, _)| !matches!(source, Source::System | Source::Help))
            .filter_map(|(source, label)| {
                let label = label?;
                if matches!(source, Source::AppMenu(index) if self.active_menus().get(index).is_some_and(|menu| is_help(&menu.label)))
                {
                    return None;
                }
                Some((label, self.menu_entries(&source)))
            })
            .collect()
    }

    /// Shows what the Help menu's search finds for what was typed.
    pub(super) fn update_search(&mut self) {
        let Some((query, base)) = self.menu_bar.menu().and_then(|open| open.search.clone()) else {
            return;
        };
        let mut entries = vec![Entry::search_field(&query)];
        if query.is_empty() {
            entries.extend(base);
        } else {
            let wanted = query.to_lowercase();
            let found: Vec<Entry> = searchable(&self.all_menus())
                .into_iter()
                .filter(|entry| entry.label.to_lowercase().contains(&wanted))
                .take(MAX_SEARCH_RESULTS)
                .collect();
            if found.is_empty() {
                entries.push(Entry::note("沒有相符的項目"));
            } else {
                entries.extend(found);
            }
        }
        let size = self.bar_size();
        let Some(anchor) = (self.menu_bar.menu())
            .and_then(|open| open.title)
            .and_then(|title| self.menu_bar.titles.get(title))
            .map(|title| title.rect)
        else {
            return;
        };
        let (rect, rows) = MenuBar::place_menu(&entries, anchor, false, size);
        let highlighted = (!query.is_empty())
            .then(|| entries.iter().position(Entry::reachable))
            .flatten();
        if let Some(open) = self.menu_bar.menu_mut() {
            open.levels = vec![Level {
                entries,
                rect,
                rows,
                highlighted,
                picture: None,
                drawn: None,
            }];
        }
    }

    pub(super) fn menu_entries(&mut self, source: &Source) -> Vec<Entry> {
        let app = self.active_app();
        let actions = app
            .as_ref()
            .and_then(|(app_id, _)| self.menu_bar.actions.get(app_id))
            .cloned()
            .unwrap_or_default();
        let has = |action: &str| actions.iter().any(|known| known == action);
        let name = app.as_ref().map(|(_, name)| name.clone()).unwrap_or_default();
        let focused = self.focused_window().filter(is_managed);
        let has_window = focused.is_some();

        match source {
            Source::System => vec![
                Entry::item("系統設定⋯", Command::Settings),
                Entry::submenu("鍵盤快速鍵", self.shortcut_map()),
                Entry::separator(),
                // From an xrdp session, asleep would end the session; see Nekoland::sleep.
                Entry::item("睡眠", Command::Sleep).enabled(!self.remote),
                Entry::item("重新開機⋯", Command::Restart),
                Entry::item("關機⋯", Command::ShutDown),
                Entry::separator(),
                Entry::item("鎖定螢幕", Command::Lock).shortcut(&self.shortcut_label("lock")),
                // Only where there is a login window to switch to.
                Entry::item("切換使用者⋯", Command::SwitchUser).enabled(!self.remote && crate::login::can_switch_user()),
                Entry::item(crate::login::log_out_label(), Command::LogOut),
            ],
            Source::App => self.app_entries(&actions, &name),
            Source::AppMenu(index) => self
                .active_menus()
                .get(*index)
                .map(|menu| menu.children.iter().map(Entry::from_menu).collect())
                .unwrap_or_default(),
            Source::File => {
                let mut entries = Vec::new();
                if has("new-window") {
                    entries.push(Entry::item("新增視窗", Command::Action("new-window".into())));
                }
                entries.push(
                    Entry::item("關閉視窗", Command::CloseWindow)
                        .shortcut(&self.shortcut_label("close-window"))
                        .enabled(has_window),
                );
                entries
            }
            Source::Edit => self.edit_entries(has_window),
            Source::View => {
                let fullscreen = focused.as_ref().is_some_and(|window| self.is_fullscreen(window));
                let label = if fullscreen {
                    "結束全螢幕"
                } else {
                    "進入全螢幕"
                };
                vec![Entry::item(label, Command::FullScreen)
                    .shortcut(&self.shortcut_label("fullscreen"))
                    .enabled(has_window)]
            }
            Source::Window => {
                let app_id = app.as_ref().map(|(app_id, _)| app_id.as_str());
                self.window_entries(app_id, &name, focused.as_ref())
            }
            Source::Help => {
                if has("help") {
                    vec![Entry::item(
                        format!("「{name}」輔助說明"),
                        Command::Action("help".into()),
                    )]
                } else {
                    Vec::new()
                }
            }
            Source::Status(key) => self
                .menu_bar
                .items
                .iter()
                .find(|item| item.key == *key)
                .map(|item| item.menu.iter().map(Entry::from_menu).collect())
                .unwrap_or_default(),
            Source::Network => self.menu_bar.network_entries(),
            Source::Vpn => self.menu_bar.vpn.as_deref().map(crate::vpn::menu).unwrap_or_default(),
            Source::Battery => self.menu_bar.battery_entries(),
            Source::Island
            | Source::Control
            | Source::Sound
            | Source::Notifications
            | Source::Clock
            | Source::Recording
            | Source::RecordingPause
            | Source::Stats(_) => Vec::new(),
        }
    }

    /// The System menu's map of the keyboard shortcuts: Nekoland's actions that have keys,
    /// in the groups Settings lists them in, then the programs' own, each entry doing what
    /// its keys do.
    pub(super) fn shortcut_map(&mut self) -> Vec<Entry> {
        let labels = |keys: &[shortcuts::Combo]| keys.iter().map(shortcuts::Combo::menu_label).collect::<Vec<_>>().join(", ");
        let mut entries: Vec<Entry> = shortcuts::Group::ALL
            .iter()
            .filter_map(|group| {
                let rows: Vec<Entry> = self
                    .shortcut_bindings
                    .iter()
                    .filter(|(action, keys)| action.group == *group && !keys.is_empty())
                    .map(|(action, keys)| Entry::item(action.title, Command::Shortcut(action.id)).shortcut(&labels(keys)))
                    .collect();
                (!rows.is_empty()).then(|| Entry::submenu(group.title(), rows))
            })
            .collect();
        let programs = self.global_shortcut_map();
        if !programs.is_empty() {
            entries.push(Entry::separator());
        }
        for (app_id, name, rows) in programs {
            // A program not running has no one to tell.
            let listened = self.global_shortcuts_listened(&app_id);
            let rows = rows
                .into_iter()
                .map(|(id, description, keys)| {
                    Entry::item(description, Command::GlobalShortcut(app_id.clone(), id)).shortcut(&keys).enabled(listened)
                })
                .collect();
            entries.push(Entry::submenu(name, rows));
        }
        entries.push(Entry::separator());
        entries.push(Entry::item("編輯快速鍵⋯", Command::SettingsPage("鍵盤快速鍵")));
        entries
    }

    /// The application's menu, named `name`, with the actions it exports.
    pub(super) fn app_entries(&self, actions: &[String], name: &str) -> Vec<Entry> {
        let has = |action: &str| actions.iter().any(|known| known == action);
        let mut entries = Vec::new();
        if has("about") {
            entries.push(Entry::item(
                format!("關於「{name}」"),
                Command::Action("about".into()),
            ));
            entries.push(Entry::separator());
        }
        if has("preferences") {
            entries.push(Entry::item("設定⋯", Command::Action("preferences".into())));
        }
        if has("shortcuts") {
            entries.push(Entry::item("鍵盤快速鍵", Command::Action("shortcuts".into())));
        }
        if has("preferences") || has("shortcuts") {
            entries.push(Entry::separator());
        }
        entries.push(Entry::item(format!("隱藏「{name}」"), Command::Hide).shortcut(&self.shortcut_label("hide-app")));
        entries.push(Entry::item("隱藏其他", Command::HideOthers).shortcut(&self.shortcut_label("hide-others")));
        entries.push(
            Entry::item("顯示全部", Command::ShowAll)
                .enabled(!self.minimized.is_empty())
                .shortcut(&self.shortcut_label("show-all")),
        );
        entries.push(Entry::separator());
        entries.push(Entry::item(format!("結束「{name}」"), Command::Quit).shortcut(&self.shortcut_label("quit-app")));
        entries
    }

    /// The Edit menu, for the window in front when there is one.
    pub(super) fn edit_entries(&self, has_window: bool) -> Vec<Entry> {
        // With no window in front, copying, pasting and choosing all act on the
        // desktop's files, as the Finder's do.
        let desktop = self.desktop_edit_targets().filter(|_| !has_window);
        let chosen = desktop.map(<[_]>::to_vec).unwrap_or_default();
        let on_desktop = |id, command| match desktop {
            Some(_) => Command::Desktop(command),
            None => Command::AppAction(id),
        };
        let copy = on_desktop("copy", DesktopCommand::Copy(chosen.clone()));
        let paste = on_desktop("paste", DesktopCommand::Paste);
        let all = on_desktop("select-all", DesktopCommand::SelectAll);
        let label = |id| self.shortcut_label(id);
        vec![
            Entry::item("還原", Command::AppAction("undo"))
                .shortcut(&label("undo"))
                .enabled(has_window),
            Entry::item("重做", Command::AppAction("redo"))
                .shortcut(&label("redo"))
                .enabled(has_window),
            Entry::separator(),
            Entry::item("剪下", Command::AppAction("cut"))
                .shortcut(&label("cut"))
                .enabled(has_window),
            Entry::item("拷貝", copy)
                .shortcut(&label("copy"))
                .enabled(has_window || !chosen.is_empty()),
            Entry::item("貼上", paste)
                .shortcut(&label("paste"))
                .enabled(has_window || desktop.is_some()),
            Entry::item("全選", all)
                .shortcut(&label("select-all"))
                .enabled(has_window || desktop.is_some()),
        ]
    }

    /// The Window menu, for the `focused` window, listing the windows of the application
    /// `app_id`, named `name`.
    pub(super) fn window_entries(&self, app_id: Option<&str>, name: &str, focused: Option<&Window>) -> Vec<Entry> {
        let has_window = focused.is_some();
        let mut entries = vec![
            Entry::item("縮到最小", Command::Minimize)
                .shortcut(&self.shortcut_label("minimize"))
                .enabled(has_window),
            Entry::item("縮放", Command::Zoom)
                .shortcut(&self.shortcut_label("arrange-maximize"))
                .enabled(has_window),
            Entry {
                children: self.arrange_entries(),
                ..Entry::note("移動與調整大小").enabled(has_window)
            },
        ];
        let desktops = self.workspaces.count();
        let active = self.workspaces.active;
        let mut targets: Vec<Entry> = (0..desktops)
            .filter(|&index| index != active)
            .map(|index| Entry::item(self.workspaces.name(index), Command::MoveToDesktop(index)))
            .collect();
        if !targets.is_empty() {
            targets.push(Entry::separator());
        }
        targets.push(Entry::item("新桌面", Command::MoveToNewDesktop));
        entries.push(Entry {
            children: targets,
            ..Entry::note("移到").enabled(has_window)
        });
        let sticky = focused.is_some_and(|window| self.workspaces.is_sticky(window));
        entries.push(
            Entry::item("在所有桌面上顯示", Command::ShowOnAllDesktops)
                .checked(sticky)
                .enabled(has_window),
        );
        entries.push(Entry::separator());
        entries.push(Entry::item("全部移到最前面", Command::BringAllToFront));
        if let Some(app_id) = app_id {
            // Minimized ones too, as the Mac's Window menu lists them.
            let windows: Vec<Window> = self
                .all_windows()
                .filter(|window| is_managed(window) && window_names(window).1 == app_id)
                .cloned()
                .collect();
            if !windows.is_empty() {
                entries.push(Entry::separator());
            }
            for window in windows {
                let title = crate::windows::title_without_app(&window_names(&window).0, name);
                let title = if title.is_empty() { name.to_string() } else { title };
                let current = focused == Some(&window);
                entries.push(Entry::item(title, Command::Focus(window)).checked(current));
            }
        }
        entries
    }

}

impl Nekoland {
    /// Puts what `change` gives in place of entries of the open menu, by their commands,
    /// without closing it. The menu keeps the width it opened with.
    pub fn change_open_menu(&mut self, change: impl Fn(Option<&Command>) -> Option<Entry>) {
        let Some(level) = self.menu_bar.menu_mut().and_then(|open| open.levels.first_mut()) else {
            return;
        };
        for entry in &mut level.entries {
            if let Some(changed) = change(entry.command.as_ref()) {
                *entry = changed;
                level.drawn = None;
            }
        }
    }

    /// Ctrl+F2: the first menu, its first entry lit, for the keyboard.
    pub fn open_first_menu(&mut self) {
        if self.menu_bar_shown() && !self.menu_bar.titles.is_empty() {
            self.open_menu(0, true);
        }
    }

    pub(super) fn choose(&mut self, level: usize, row: usize) {
        let command = self
            .menu_bar
            .menu()
            .and_then(|open| open.levels.get(level))
            .and_then(|level| level.entries.get(row))
            .filter(|entry| entry.children.is_empty())
            .and_then(|entry| entry.command.clone());
        let Some(command) = command else {
            return;
        };
        self.close_menu();
        self.run_menu_command(command);
    }

    /// Pastes into the active window what the launcher put on the clipboard.
    pub(crate) fn paste_into_active(&mut self) {
        if let Some(paste) = shortcuts::action("paste") {
            self.app_action(paste, false);
        }
    }

    /// Opens the Help menu's search over the active application's menus, with `query`
    /// typed in it.
    pub(crate) fn search_menus(&mut self, query: &str) {
        self.refresh_menu_bar();
        let menus = self.active_menus();
        let help = self.menu_bar.titles.iter().rposition(|title| match title.source {
            Source::Help => true,
            Source::AppMenu(index) => menus.get(index).is_some_and(|menu| is_help(&menu.label)),
            _ => false,
        });
        let Some(help) = help else {
            return;
        };
        self.open_menu(help, false);
        if let Some((typed, _)) = self.menu_bar.menu_mut().and_then(|open| open.search.as_mut()) {
            *typed = query.to_string();
        }
        self.update_search();
    }

    /// Ends an application: through its quit action if it exports one, else by closing
    /// every window it has, which is how such a program ends.
    pub(crate) fn quit_app(&self, app_id: &str) {
        let quits = self
            .menu_bar
            .actions
            .get(app_id)
            .is_some_and(|actions| actions.iter().any(|action| action == "quit"));
        match &self.menu_bar.bus {
            Some(bus) if quits => bus.send(Request::Activate {
                app_id: app_id.to_string(),
                action: "quit".into(),
            }),
            _ => self
                .all_windows()
                .filter(|window| is_managed(window) && window_names(window).1 == app_id)
                .for_each(close),
        }
    }

    /// The process behind a window.
    pub(crate) fn window_pid(&self, window: &Window) -> Option<i32> {
        match window.underlying_surface() {
            WindowSurface::Wayland(toplevel) => {
                smithay::reexports::wayland_server::Resource::client(toplevel.wl_surface())?
                    .get_credentials(&self.display_handle)
                    .ok()
                    .map(|credentials| credentials.pid)
            }
            WindowSurface::X11(surface) => surface.pid().and_then(|pid| i32::try_from(pid).ok()),
        }
    }

    /// Ends an application at once, whether it answers or not: the processes behind its
    /// windows are killed.
    pub(crate) fn force_quit_app(&self, app_id: &str) {
        let mut pids: Vec<i32> = self
            .all_windows()
            .filter(|window| is_managed(window) && window_names(window).1 == app_id)
            .filter_map(|window| self.window_pid(window))
            .collect();
        pids.sort_unstable();
        pids.dedup();
        // Never the compositor itself, whose own windows are not an application's.
        let own = i32::try_from(std::process::id()).unwrap_or_default();
        for pid in pids.into_iter().filter(|pid| *pid > 1 && *pid != own) {
            // SAFETY: kill only sends a signal; a process that is already gone is an error
            // it reports, not undefined behaviour.
            if unsafe { libc::kill(pid, libc::SIGKILL) } != 0 {
                tracing::warn!("{app_id}: could not end {pid}: {}", std::io::Error::last_os_error());
            }
        }
    }

    pub(crate) fn run_menu_command(&mut self, command: Command) {
        let app = self.active_app();
        let focused = self.focused_window().filter(is_managed);
        let send = |bar: &MenuBar, request: Request| {
            if let Some(bus) = &bar.bus {
                bus.send(request);
            }
        };
        match command {
            Command::Sleep => self.sleep(),
            Command::LowPower(on) => self.set_low_power(on),
            Command::Lock => self.lock_screen(),
            Command::SwitchUser => self.switch_user(),
            // Asked first, in a dialog of its own: these lose what is not saved.
            Command::Settings => config::spawn_asked("nekoland-settings"),
            Command::SettingsPage(page) => config::spawn_asked(&format!("NEKOLAND_SETTINGS_PAGE={page} nekoland-settings")),
            Command::Restart => config::spawn("nekoland-confirm restart"),
            Command::ShutDown => config::spawn("nekoland-confirm shutdown"),
            Command::LogOut => config::spawn("nekoland-confirm logout"),
            Command::Action(action) => {
                if let Some((app_id, _)) = app {
                    send(&self.menu_bar, Request::Activate { app_id, action });
                }
            }
            Command::Invoke(action) => send(&self.menu_bar, Request::Invoke(action)),
            Command::AppAction(id) => {
                if let Some(action) = shortcuts::action(id) {
                    self.app_action(action, false);
                }
            }
            Command::Shortcut(id) => {
                if let Some(action) = shortcuts::action(id) {
                    self.run_action(action, false);
                }
            }
            Command::GlobalShortcut(app_id, id) => self.run_global_shortcut(&app_id, &id),
            Command::Hide => {
                if let Some((app_id, _)) = app {
                    for window in self.app_windows(&app_id) {
                        self.minimize(&window);
                    }
                }
            }
            Command::HideOthers => {
                let app_id = app.map(|(app_id, _)| app_id).unwrap_or_default();
                let others: Vec<Window> = self
                    .space
                    .elements()
                    .filter(|window| is_managed(window) && window_names(window).1 != app_id)
                    .cloned()
                    .collect();
                for window in others {
                    self.minimize(&window);
                }
                if let Some(window) = focused {
                    self.focus_window(&window);
                }
            }
            Command::ShowAll => {
                let minimized: Vec<Window> =
                    self.minimized.iter().map(|(window, _)| window.clone()).collect();
                for window in minimized {
                    self.unminimize(&window);
                }
            }
            Command::Quit => {
                if let Some((app_id, _)) = app {
                    self.quit_app(&app_id);
                }
            }
            command => self.run_window_menu_command(command, app, focused),
        }
    }

    /// Does what `run_menu_command` leaves to it: the window, desktop and Dock commands, for
    /// `focused` or the windows of `app`.
    pub(super) fn run_window_menu_command(
        &mut self,
        command: Command,
        app: Option<(String, String)>,
        focused: Option<Window>,
    ) {
        match command {
            Command::CloseWindow => {
                if let Some(window) = focused {
                    close(&window);
                }
            }
            Command::FullScreen => {
                if let Some(window) = focused {
                    self.toggle_fullscreen(&window);
                }
            }
            Command::Minimize => {
                if let Some(window) = focused {
                    self.minimize(&window);
                }
            }
            Command::Zoom => {
                if let Some(window) = focused {
                    if is_maximized(&window) {
                        self.restore(&window);
                    } else {
                        self.maximize(&window);
                    }
                }
            }
            Command::Arrange(command) => {
                self.window_command(command);
            }
            Command::MoveToDesktop(index) => {
                if let Some(window) = focused {
                    self.move_to_workspace(&window, index);
                }
            }
            Command::MoveToNewDesktop => {
                if let Some(window) = focused {
                    self.move_to_new_workspace(&window);
                }
            }
            Command::ShowOnAllDesktops => {
                if let Some(window) = focused {
                    self.toggle_sticky(&window);
                }
            }
            Command::Workspace(command) => self.workspace_command(command),
            Command::BringAllToFront => {
                if let Some((app_id, _)) = app {
                    for window in self.app_windows(&app_id).iter().rev() {
                        self.space.raise_element(window, false);
                    }
                }
                if let Some(window) = focused {
                    self.focus_window(&window);
                }
            }
            Command::Focus(window) => self.restore_from_dock(&window),
            Command::Dock(command) => self.run_dock_command(command),
            Command::Desktop(command) => self.run_desktop_command(command),
            Command::Apps(command) => self.run_apps_command(&command),
            Command::Spawn(command) => config::spawn_asked(&command),
            Command::ShowDesktop => self.toggle_show_desktop(),
            // `run_menu_command` does these itself.
            Command::Sleep
            | Command::LowPower(_)
            | Command::Lock
            | Command::SwitchUser
            | Command::Settings
            | Command::SettingsPage(_)
            | Command::Restart
            | Command::ShutDown
            | Command::LogOut
            | Command::Action(_)
            | Command::Invoke(_)
            | Command::AppAction(_)
            | Command::Shortcut(_)
            | Command::GlobalShortcut(..)
            | Command::Hide
            | Command::HideOthers
            | Command::ShowAll
            | Command::Quit => {}
        }
    }
}

/// The Window menu's 移動與調整大小, in groups: each entry's label, window command and shortcut.
const ARRANGEMENTS: [&[(&str, &str)]; 5] = [
    &[
        ("左半邊", "left"),
        ("右半邊", "right"),
        ("上半部", "top"),
        ("下半部", "bottom"),
    ],
    &[
        ("左上角", "top-left"),
        ("右上角", "top-right"),
        ("左下角", "bottom-left"),
        ("右下角", "bottom-right"),
    ],
    &[
        ("左邊三分之一", "first-third"),
        ("中間三分之一", "center-third"),
        ("右邊三分之一", "last-third"),
        ("左邊三分之二", "first-two-thirds"),
        ("右邊三分之二", "last-two-thirds"),
    ],
    &[
        ("最大化高度", "maximize-height"),
        ("置中", "center"),
        ("加大", "larger"),
        ("縮小", "smaller"),
    ],
    &[("回到先前的大小", "restore")],
];

impl Nekoland {
    pub(super) fn arrange_entries(&self) -> Vec<Entry> {
        let mut entries = Vec::new();
        for (index, group) in ARRANGEMENTS.iter().enumerate() {
            if index > 0 {
                entries.push(Entry::separator());
            }
            entries.extend(group.iter().map(|&(label, command)| {
                Entry::item(label, Command::Arrange(command)).shortcut(&self.shortcut_label(&format!("arrange-{command}")))
            }));
        }
        // Moving and sizing with the arrow keys, as Windows' and GNOME's window menus offer.
        entries.extend([
            Entry::separator(),
            Entry::item("以方向鍵移動", Command::Arrange("move")).shortcut(&self.shortcut_label("move-window")),
            Entry::item("以方向鍵調整大小", Command::Arrange("resize")).shortcut(&self.shortcut_label("resize-window")),
        ]);
        entries
    }
}

