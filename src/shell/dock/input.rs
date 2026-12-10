use std::time::Instant;

use smithay::{
    desktop::Window,
    input::{
        keyboard::Keysym,
        pointer::{CursorIcon, CursorImageStatus},
    },
    utils::{Logical, Point, Rectangle, Serial},
};

use crate::{
    config::{self, DockPosition, MinimizeEffect},
    menubar::{close, Command, Entry, MENU_BAR_HEIGHT},
    stacks::{self as folder_stacks, Item},
    windows::{is_managed, window_names},
    Nekoland,
};

use super::stacks::{desktop_file, open_label, tile_picture};
use super::*;

impl Nekoland {
    /// Whether the Dock, or the pictures over it, are at a position, so that it is not a
    /// window's.
    pub(crate) fn stack_hovered_item(&self) -> Option<Item> {
        self.dock.hovered_item().cloned()
    }

    pub fn dock_covers(&self, pos: Point<f64, Logical>) -> bool {
        self.dock_shown()
            && (self
                .dock_area()
                .zip(self.dock_frame())
                .is_some_and(|(rect, frame)| rect.to_f64().contains(frame.point(pos)))
                || self
                    .dock
                    .preview
                    .as_ref()
                    .is_some_and(|preview| preview.rect.to_f64().contains(pos))
                || self
                    .dock
                    .stack
                    .as_ref()
                    .is_some_and(|stack| stack.rect.to_f64().contains(pos))
                || self
                    .dock
                    .card
                    .as_ref()
                    .is_some_and(|card| card.closing.is_none() && card.rect.to_f64().contains(pos)))
    }

    /// The Dock with the icons grown out of the top of it, in the turned output.
    pub(super) fn dock_area(&self) -> Option<Rectangle<i32, Logical>> {
        let rect = self.dock_rect()?;
        let rise = self.dock_rise();
        Some(Rectangle::new(
            (rect.loc.x, rect.loc.y - rise).into(),
            (rect.size.w, rect.size.h + rise).into(),
        ))
    }

    /// The tile drawn where the pointer is, with half the gap on each side of it.
    pub(super) fn dock_tile_at(&self, pos: Point<f64, Logical>) -> Option<usize> {
        self.dock_hit(pos)
            .filter(|&index| !matches!(self.dock.tiles[index], Tile::Separator(_)))
    }

    /// Whether a position is on a line between the Dock's icons.
    fn dock_divider_at(&self, pos: Point<f64, Logical>) -> bool {
        self.dock_hit(pos)
            .is_some_and(|index| matches!(self.dock.tiles[index], Tile::Separator(_)))
    }

    fn dock_hit(&self, pos: Point<f64, Logical>) -> Option<usize> {
        let pos = self.dock_frame()?.point(pos);
        if !self.dock_area()?.to_f64().contains(pos) {
            return None;
        }
        let drawn = (0..self.dock.tiles.len())
            .map(|index| Some((self.turned_tile_rect(index)?, self.dock.motions.get(index)?.zoom)));
        tile_under(pos.x, self.dock_sizes().gap, drawn)
    }

    /// The pointer moved: the icon under it lifts and is named, a press far enough becomes
    /// a drag.
    pub fn dock_motion(&mut self, pos: Point<f64, Logical>) {
        self.dock.pointer = Some(pos);
        if let Some(card) = self.dock.card.as_mut() {
            let on_bar = self
                .dock
                .media
                .as_ref()
                .and_then(|media| card.part_at(pos, media))
                .is_some_and(|part| matches!(part, CardPart::Bar(_)));
            card.hover_bar = on_bar && card.rect.to_f64().contains(pos);
            if card.scrub.is_some() {
                card.scrub = Some(card.through_at(pos));
                return;
            }
        }
        if let Some((_, from, ..)) = &self.dock.stack_press {
            if dragged_far(*from, pos) {
                self.drag_out_of_stack();
                return;
            }
        }
        if let (Some((start_y, start)), Some(frame)) = (self.dock.resizing, self.dock_frame()) {
            self.config.dock_size = resized_art(start, start_y, frame.point(pos).y);
            return;
        }
        let on_divider = self.dock_shown() && self.menu_bar.menu().is_none() && self.dock_divider_at(pos);
        if on_divider != self.dock.on_divider {
            self.dock.on_divider = on_divider;
            self.cursor_status = if on_divider && self.config.dock_position == DockPosition::Bottom {
                CursorImageStatus::Named(CursorIcon::NsResize)
            } else if on_divider {
                CursorImageStatus::Named(CursorIcon::EwResize)
            } else {
                CursorImageStatus::default_named()
            };
        }
        let hovered = if self.dock_shown() && self.menu_bar.menu().is_none() {
            self.dock_tile_at(pos)
        } else {
            None
        };
        if hovered != self.dock.hovered {
            self.dock.hovered_since = Some(Instant::now());
        }
        self.dock.hovered = hovered;

        let Some(press) = &self.dock.press else {
            return;
        };
        if !dragged_far(press.start, pos) {
            return;
        }
        if let Some((what, kept)) = press.tile.dragged() {
            let grab = self
                .dock
                .tiles
                .iter()
                .position(|tile| tile.key() == press.key)
                .and_then(|index| self.tile_rect(index))
                .map_or_else(
                    || {
                        Point::from((
                            f64::from(self.dock_sizes().art) / 2.0,
                            f64::from(self.dock_sizes().art) / 2.0,
                        ))
                    },
                    |rect| press.start - rect.loc.to_f64(),
                );
            self.dock.drag = Some(Drag {
                what,
                kept,
                grab,
                slot: None,
            });
            self.dock.press = None;
            self.dock.preview = None;
        }
    }

    /// A button went down. Returns whether the Dock took it.
    pub fn dock_press(&mut self, pos: Point<f64, Logical>, right: bool, serial: Serial) -> bool {
        self.dock.keyboard = None;
        if !self.dock_shown() {
            return false;
        }
        // The lyrics: a line, the bar or a button on them; anywhere else only closes them.
        if let Some(card) = self.dock.card.as_mut().filter(|card| card.closing.is_none()) {
            if card.rect.to_f64().contains(pos) {
                if !right {
                    let part = self
                        .dock
                        .media
                        .as_ref()
                        .and_then(|media| card.part_at(pos, media));
                    if let Some(CardPart::Bar(through)) = part {
                        card.scrub = Some(through);
                    }
                    self.dock.card_press = part;
                }
                return true;
            }
            let own = self.media_part_at(pos) == Some(media::Part::Cover);
            self.close_media_card();
            if own || !self.dock_covers(pos) {
                return true;
            }
        }
        if self.press_open_stack(pos, right, serial) {
            return true;
        }
        // On the pictures of the windows: the close button, or a picture to go to it.
        if let Some(preview) = self
            .dock
            .preview
            .as_ref()
            .filter(|preview| preview.rect.to_f64().contains(pos))
        {
            let picked = preview
                .cards
                .iter()
                .position(|card| card.to_f64().contains(pos))
                .map(|index| {
                    let on_close = Preview::close_button(preview.cards[index]).to_f64().contains(pos);
                    (preview.windows[index].clone(), on_close)
                });
            match picked {
                Some((window, true)) => close(&window),
                Some((window, false)) if !right => {
                    self.dock.preview = None;
                    self.reveal_window(&window);
                }
                _ => {}
            }
            return true;
        }
        if !self.dock_covers(pos) {
            self.dock.listing = None;
            return false;
        }
        if self.dock_divider_at(pos) {
            if right {
                let entries = self.dock_divider_menu();
                if let Some(index) = self.dock_hit(pos) {
                    self.open_tile_menu(index, entries);
                }
            } else if let Some(frame) = self.dock_frame() {
                self.dock.resizing = Some((frame.point(pos).y, self.dock_sizes().art));
            }
            return true;
        }
        let Some(index) = self.dock_tile_at(pos) else {
            return true;
        };
        let tile = self.dock.tiles[index].clone();
        self.dock.preview = None;
        if right {
            self.open_menu_of_tile(index);
            return true;
        }
        if matches!(tile, Tile::Media(_)) {
            let part = self.media_part_at(pos);
            if let Some(media) = self.dock.media.as_mut() {
                media.press = part.map(|part| (part, Instant::now()));
            }
        }
        self.dock.press = Some(Press {
            key: tile.key(),
            tile,
            start: pos,
            at: Instant::now(),
        });
        true
    }

    /// A press while a folder is open from the Dock: an item opens, or is dragged out, and
    /// the folder closes; anywhere else only closes it. Returns whether the press was taken
    /// with that, and goes no further.
    fn press_open_stack(&mut self, pos: Point<f64, Logical>, right: bool, serial: Serial) -> bool {
        if let Some(stack) = self.dock.stack.take() {
            if stack.rect.to_f64().contains(pos) && !right {
                // What is there, and, for one of the folder's items, the middle of its icon.
                let open = match &stack.view {
                    Opened::Fan { fan, anchor, .. } => fan.hit(pos - *anchor).map(|index| {
                        let (x, y, _) = fan.places[index];
                        stack
                            .items
                            .get(index)
                            .filter(|_| index < folder_stacks::FAN_MAX)
                            .map_or_else(
                                || (stack.folder.clone(), None),
                                |item| (item.path.clone(), Some(*anchor + Point::from((x, y)))),
                            )
                    }),
                    Opened::Grid { grid, scroll } => {
                        let local = (pos - stack.rect.loc.to_f64()).to_i32_round();
                        if grid.button(&open_label(&stack.name)).contains(local) {
                            Some((stack.folder.clone(), None))
                        } else {
                            (0..grid.columns * grid.rows)
                                .find(|&index| grid.cell(index).contains(local))
                                .and_then(|index| {
                                    let item = stack.items.get(scroll * grid.columns + index)?;
                                    let cell = grid.cell(index).loc + stack.rect.loc;
                                    let middle = (folder_stacks::CELL_WIDTH / 2, 6 + folder_stacks::GRID_ICON / 2);
                                    Some((item.path.clone(), Some((cell + Point::from(middle)).to_f64())))
                                })
                        }
                    }
                };
                match open {
                    Some((path, Some(middle))) => {
                        self.dock.stack_press = Some((path, pos, serial, middle));
                        self.dock.stack = Some(stack);
                    }
                    Some((path, None)) => {
                        open_path(&path);
                        self.put_stack_away(stack);
                    }
                    // Between the items of a fan, or on the grid's glass: it stays open.
                    None if matches!(stack.view, Opened::Grid { .. }) => self.dock.stack = Some(stack),
                    None => self.put_stack_away(stack),
                }
                return true;
            }
            // A click on the folder's own icon only closes it.
            let own = self
                .dock_tile_at(pos)
                .and_then(|index| self.dock.tiles.get(index))
                .is_some_and(|tile| matches!(tile, Tile::Stack { path, .. } if *path == stack.folder));
            self.put_stack_away(stack);
            if own || !self.dock_covers(pos) {
                return true;
            }
        }
        false
    }

    /// The menu a right click on the Dock's divider opens: how it magnifies, hides, where
    /// it is and how windows go into it.
    fn dock_divider_menu(&self) -> Vec<Entry> {
        vec![
            Entry::item("放大", Command::Dock(DockCommand::ToggleMagnify)).checked(self.config.dock_magnify),
            Entry::item("自動隱藏", Command::Dock(DockCommand::ToggleAutohide))
                .checked(self.config.dock_autohide),
            Entry::submenu(
                "位置",
                [
                    ("左", DockPosition::Left),
                    ("下", DockPosition::Bottom),
                    ("右", DockPosition::Right),
                ]
                .into_iter()
                .map(|(label, side)| {
                    Entry::item(label, Command::Dock(DockCommand::Position(side)))
                        .checked(self.config.dock_position == side)
                })
                .collect(),
            ),
            Entry::submenu(
                "最小化效果",
                [("精靈效果", MinimizeEffect::Genie), ("縮放效果", MinimizeEffect::Scale)]
                    .into_iter()
                    .map(|(label, effect)| {
                        Entry::item(label, Command::Dock(DockCommand::MinimizeEffect(effect)))
                            .checked(self.config.dock_minimize_effect == effect)
                    })
                    .collect(),
            ),
            Entry::separator(),
            Entry::item("Dock 設定⋯", Command::Settings),
        ]
    }

    /// Where the keyboard is on the Dock, unless the overview came over it.
    pub(super) fn dock_keyboard_index(&self) -> Option<usize> {
        let key = self.dock.keyboard.as_ref().filter(|_| self.overview.is_none())?;
        self.dock.tiles.iter().position(|tile| &tile.key() == key)
    }

    /// Ctrl+F3: the keyboard moves onto the Dock's first icon.
    pub fn focus_dock(&mut self) {
        self.dock.keyboard = self
            .dock
            .tiles
            .iter()
            .find(|tile| !matches!(tile, Tile::Separator(_)))
            .map(Tile::key);
    }

    /// A key while the keyboard is on the Dock: along it moves between icons, outward
    /// opens the icon's menu, Return or space does what a click does, and Escape leaves.
    /// Every key stays with the Dock until then. Returns whether the keyboard is on it.
    pub fn dock_key(&mut self, sym: Keysym) -> bool {
        if self.dock.keyboard.is_none() {
            return false;
        }
        // The tile went away, or the overview came over the Dock: the keyboard goes back.
        let Some(index) = self.dock_keyboard_index() else {
            self.dock.keyboard = None;
            return false;
        };
        let (back, forward, outward) = match self.config.dock_position {
            DockPosition::Bottom => (Keysym::Left, Keysym::Right, Keysym::Up),
            DockPosition::Left => (Keysym::Up, Keysym::Down, Keysym::Right),
            DockPosition::Right => (Keysym::Up, Keysym::Down, Keysym::Left),
        };
        let tiles = &self.dock.tiles;
        let along = |step: isize| {
            let mut at = index as isize + step;
            while let Some(tile) = usize::try_from(at).ok().and_then(|at| tiles.get(at)) {
                if !matches!(tile, Tile::Separator(_)) {
                    return Some(tile.key());
                }
                at += step;
            }
            None
        };
        match sym {
            Keysym::Escape => self.dock.keyboard = None,
            _ if sym == back => self.dock.keyboard = along(-1).or_else(|| self.dock.keyboard.take()),
            _ if sym == forward => self.dock.keyboard = along(1).or_else(|| self.dock.keyboard.take()),
            _ if sym == outward => self.open_menu_of_tile(index),
            Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                self.dock.keyboard = None;
                let tile = self.dock.tiles[index].clone();
                self.open_tile(tile);
            }
            _ => {}
        }
        true
    }

    /// Opens the menu of the tile at `index`, as a right click on it does.
    fn open_menu_of_tile(&mut self, index: usize) {
        let Some(tile) = self.dock.tiles.get(index).cloned() else {
            return;
        };
        let entries = match &tile {
            Tile::App {
                app_id,
                running,
                kept,
                ..
            } => self.dock_menu(app_id, *running, *kept),
            Tile::Stack { index: stack, .. } => self.stack_menu(*stack),
            Tile::Trash { full } => vec![
                Entry::item("打開", Command::Dock(DockCommand::OpenTrash)),
                Entry::separator(),
                Entry::item("清空垃圾桶", Command::Dock(DockCommand::EmptyTrash)).enabled(*full),
            ],
            Tile::Apps | Tile::Window { .. } | Tile::Separator(_) | Tile::Media(_) => return,
        };
        self.open_tile_menu(index, entries);
    }

    /// A button came up: a press let go where it went down is a click; a dragged icon is
    /// put where it was let go, or taken off the Dock.
    pub fn dock_release(&mut self, pos: Point<f64, Logical>) {
        if let Some((path, ..)) = self.dock.stack_press.take() {
            open_path(&path);
            if let Some(stack) = self.dock.stack.take() {
                self.put_stack_away(stack);
            }
            return;
        }
        if self.dock.resizing.take().is_some() {
            if let Err(err) = config::set(&format!("dock_size = {}", self.config.dock_size)) {
                tracing::warn!("{err}");
            }
            return;
        }
        if let Some(drag) = self.dock.drag.take() {
            self.drop_dock_drag(drag, pos);
            return;
        }
        if let Some(part) = self.dock.card_press.take() {
            self.press_card(part, pos);
            return;
        }
        let pressed = self.dock.media.as_mut().and_then(|media| media.press.take());
        let Some(press) = self.dock.press.take() else {
            return;
        };
        if let Tile::Media(_) = press.tile {
            // Let go on what it was pressed on: the cover opens the lyrics, a button plays.
            match pressed
                .map(|(part, _)| part)
                .filter(|part| self.media_part_at(pos) == Some(*part))
            {
                Some(media::Part::Cover) => self.toggle_media_card(),
                Some(part) => {
                    if let Some(media) = self.dock.media.as_mut() {
                        media.command(part);
                    }
                }
                None => {}
            }
            return;
        }
        let here = self
            .dock_tile_at(pos)
            .and_then(|index| self.dock.tiles.get(index))
            .is_some_and(|tile| tile.key() == press.key);
        if !here {
            return;
        }
        // With Super held, as with Command on the Mac: where it is, in the file manager.
        let logo = self
            .seat
            .get_keyboard()
            .is_some_and(|keyboard| keyboard.modifier_state().logo);
        if logo {
            match &press.tile {
                Tile::App { app_id, .. } => {
                    if let Some(path) = desktop_file(app_id) {
                        reveal_path(&path);
                    }
                    return;
                }
                Tile::Stack { path, .. } => {
                    reveal_path(path);
                    return;
                }
                _ => {}
            }
        }
        if self.config.dock_bounce {
            self.dock.bounce = Some((press.key, Instant::now()));
        }
        self.open_tile(press.tile);
    }

    /// A dragged icon let go at `pos`: put where the Dock made room for it, or, let go away
    /// from the Dock, a kept one comes off it, fading where it was let go, and another stays
    /// as it was.
    fn drop_dock_drag(&mut self, drag: Drag, pos: Point<f64, Logical>) {
        if drag.slot.is_none() {
            if !drag.kept {
                return;
            }
            let at = Point::from((
                (pos.x - drag.grab.x * HELD_SCALE).round() as i32,
                (pos.y - drag.grab.y * HELD_SCALE).round() as i32,
            ));
            self.dock.poof = self.dock.held.take().map(|(held, _)| (held, at, Instant::now()));
        }
        match drag.what {
            Dragged::App { app_id, .. } => {
                let others: Vec<String> = self
                    .config
                    .dock
                    .iter()
                    .filter(|kept| !kept.eq_ignore_ascii_case(&app_id))
                    .cloned()
                    .collect();
                let kept = kept_after(others, app_id, drag.slot);
                if kept != self.config.dock {
                    self.config.dock = kept;
                    config::save_dock(&self.config.dock);
                }
            }
            Dragged::Stack { index, .. } if index < self.config.stacks.len() => {
                let mut others = self.config.stacks.clone();
                let stack = others.remove(index);
                let stacks = kept_after(others, stack, drag.slot);
                if stacks != self.config.stacks {
                    self.config.stacks = stacks;
                    config::save_stacks(&self.config.stacks);
                }
            }
            Dragged::Stack { .. } => {}
        }
    }

    /// Does what a click on the `number`th application in the Dock does, counted from 1 as
    /// Super with a digit counts them on Windows.
    pub fn open_dock_app(&mut self, number: usize) {
        let tile = self
            .dock_tiles()
            .into_iter()
            .filter(|tile| matches!(tile, Tile::App { .. }))
            .nth(number.saturating_sub(1));
        if let Some(tile) = tile {
            self.open_tile(tile);
        }
    }

    /// Opens the menu of what a computer is looked after with over the Dock's applications
    /// tile, as Super+X does over Windows' Start button.
    pub fn open_quick_link_menu(&mut self) {
        let settings = |label: &str, page| Entry::item(label, Command::SettingsPage(page));
        let run = |label: &str, command: &str| Entry::item(label, Command::Spawn(command.into()));
        let entries = vec![
            settings("應用程式", "一般"),
            settings("電源選項", "電源"),
            settings("系統", "關於"),
            settings("裝置管理員", "裝置管理員"),
            settings("網路連線", "網路"),
            run("磁碟管理", "nekoland-disks"),
            Entry::separator(),
            run("終端機", &self.config.terminal),
            run("工作管理員", "nekoland-tasks"),
            Entry::item("設定", Command::Settings),
            run("檔案", "nekoland-files"),
            run("搜尋", "nekoland-launcher"),
            Entry::separator(),
            Entry::submenu(
                "關機或登出",
                vec![
                    Entry::item("登出", Command::LogOut),
                    Entry::item("睡眠", Command::Sleep).enabled(!self.remote),
                    Entry::item("關機", Command::ShutDown),
                    Entry::item("重新開機", Command::Restart),
                ],
            ),
            Entry::item("顯示桌面", Command::ShowDesktop),
        ];
        let apps = self.dock.tiles.iter().position(|tile| matches!(tile, Tile::Apps));
        match apps {
            Some(index) => self.open_tile_menu(index, entries),
            None => self.open_menu_at(entries, Point::from((0, MENU_BAR_HEIGHT))),
        }
        self.highlight_first_entry();
    }

    /// Opens another window of the `number`th application in the Dock, as Shift+Super+N
    /// does on Windows, or its menu, as Alt+Super+N does.
    pub fn dock_app_command(&mut self, number: usize, menu: bool) {
        let app_id = self
            .dock_tiles()
            .into_iter()
            .filter_map(|tile| match tile {
                Tile::App { app_id, .. } => Some(app_id),
                _ => None,
            })
            .nth(number.saturating_sub(1));
        let Some(app_id) = app_id else {
            return;
        };
        if !menu {
            self.launch_app(&app_id);
            return;
        }
        let index = self
            .dock
            .tiles
            .iter()
            .position(|tile| matches!(tile, Tile::App { app_id: id, .. } if *id == app_id));
        if let Some(index) = index {
            self.open_menu_of_tile(index);
            self.highlight_first_entry();
        }
    }

    /// Does what a click on `tile` does.
    // The windows to minimize are gathered first: minimizing one changes the space listing them.
    #[allow(clippy::needless_collect)]
    fn open_tile(&mut self, tile: Tile) {
        if !matches!(tile, Tile::Stack { .. }) {
            self.dock.listing = None;
        }
        match tile {
            Tile::Apps => self.show_apps(""),
            Tile::App { app_id, running, .. } => {
                // Already in front with the keyboard: a click puts its windows away, as on
                // Windows' taskbar.
                let in_front = self
                    .focused_window()
                    .is_some_and(|window| window_names(&window).1.eq_ignore_ascii_case(&app_id));
                if in_front {
                    let same = |window: &&Window| window_names(window).1.eq_ignore_ascii_case(&app_id);
                    for window in self.space.elements().filter(same).cloned().collect::<Vec<_>>() {
                        self.minimize(&window);
                    }
                } else if running {
                    self.bring_app(&app_id);
                } else {
                    self.launch_app(&app_id);
                    self.dock.launching.retain(|(id, _)| *id != app_id);
                    self.dock.launching.push((app_id, Instant::now()));
                }
            }
            Tile::Window { window, .. } => self.restore_from_dock(&window),
            Tile::Stack { index, .. } => self.open_stack(index),
            Tile::Trash { .. } => config::open_uri("trash:///"),
            Tile::Media(_) => self.toggle_media_card(),
            Tile::Separator(_) => {}
        }
    }

    /// The menu for an application in the Dock: its windows, then what can be done with it.
    pub(super) fn dock_menu(&mut self, app_id: &str, running: bool, kept: bool) -> Vec<Entry> {
        let focused = self.focused_window();
        let windows: Vec<Window> = self
            .dock_windows()
            .into_iter()
            .filter(|window| is_managed(window) && window_names(window).1 == app_id)
            .collect();
        let mut entries = Vec::new();
        if !windows.is_empty() {
            entries.push(Entry::note("視窗"));
            for window in windows {
                let title = window_names(&window).0;
                let title = if title.is_empty() {
                    self.apps
                        .info(app_id)
                        .name
                        .clone()
                        .unwrap_or_else(|| app_id.to_string())
                } else {
                    title
                };
                let checked = focused.as_ref() == Some(&window);
                entries.push(Entry::item(title, Command::Focus(window)).checked(checked));
            }
            entries.push(Entry::separator());
        }
        let id = app_id.to_string();
        if running {
            entries.push(Entry::item(
                "新增視窗",
                Command::Dock(DockCommand::NewWindow(id.clone())),
            ));
            entries.push(Entry::separator());
        }
        let command = self.launch_command(app_id);
        let at_login = self.config.autostart.contains(&command);
        let mut options = vec![
            Entry::item("釘選到 Dock", Command::Dock(DockCommand::TogglePin(id.clone()))).checked(kept),
            Entry::item("登入時打開", Command::Dock(DockCommand::ToggleLogin(id.clone()))).checked(at_login),
        ];
        if desktop_file(app_id).is_some() {
            options.push(Entry::item("在檔案中顯示", Command::Dock(DockCommand::RevealApp(id.clone()))));
            if !crate::appgrid::is_built_in(app_id, false) {
                let remove = crate::appgrid::AppsCommand::Remove(id.clone());
                options.push(Entry::item("移除", Command::Apps(remove)));
            }
        }
        entries.push(Entry::submenu("選項", options));
        if running {
            entries.push(Entry::separator());
            entries.push(Entry::item(
                "顯示所有視窗",
                Command::Dock(DockCommand::ShowWindows(id.clone())),
            ));
            entries.push(Entry::item("隱藏", Command::Dock(DockCommand::Hide(id.clone()))));
            // With Option held, as on the Mac: an application that does not answer ends anyway.
            let alt = self
                .seat
                .get_keyboard()
                .is_some_and(|keyboard| keyboard.modifier_state().alt);
            entries.push(if alt {
                Entry::item("強制結束", Command::Dock(DockCommand::ForceQuit(id)))
            } else {
                Entry::item("結束", Command::Dock(DockCommand::Quit(id)))
            });
        }
        entries
    }

    /// Option pressed or let go while an application's menu is open: 結束 and 強制結束
    /// trade places, as on the Mac.
    pub fn dock_menu_alt(&mut self, alt: bool) {
        if self.menu_bar.menu().is_none_or(|open| open.title.is_some()) {
            return;
        }
        self.change_open_menu(|command| match command {
            Some(Command::Dock(DockCommand::Quit(id))) if alt => Some(Entry::item(
                "強制結束",
                Command::Dock(DockCommand::ForceQuit(id.clone())),
            )),
            Some(Command::Dock(DockCommand::ForceQuit(id))) if !alt => {
                Some(Entry::item("結束", Command::Dock(DockCommand::Quit(id.clone()))))
            }
            _ => None,
        });
    }

    pub fn run_dock_command(&mut self, command: DockCommand) {
        // Chosen from the keyboard too: the keyboard goes back to the window.
        self.dock.keyboard = None;
        match command {
            DockCommand::NewWindow(app_id) => self.launch_app(&app_id),
            DockCommand::TogglePin(app_id) => {
                let before = self.config.dock.len();
                self.config
                    .dock
                    .retain(|kept| !kept.eq_ignore_ascii_case(&app_id));
                if self.config.dock.len() == before {
                    self.config.dock.push(app_id);
                }
                config::save_dock(&self.config.dock);
            }
            DockCommand::ToggleLogin(app_id) => {
                let command = self.launch_command(&app_id);
                let before = self.config.autostart.len();
                self.config.autostart.retain(|kept| *kept != command);
                if self.config.autostart.len() == before {
                    self.config.autostart.push(command);
                }
                config::save_autostart(&self.config.autostart);
            }
            DockCommand::RevealApp(app_id) => {
                if let Some(path) = desktop_file(&app_id) {
                    reveal_path(&path);
                }
            }
            DockCommand::ShowWindows(app_id) => self.show_app_windows(&app_id),
            DockCommand::Hide(app_id) => {
                for window in self.app_windows(&app_id) {
                    self.minimize(&window);
                }
            }
            DockCommand::Quit(app_id) => self.quit_app(&app_id),
            DockCommand::ForceQuit(app_id) => self.force_quit_app(&app_id),
            DockCommand::Open(path) => open_path(&path),
            DockCommand::StackSort(index, sort) => self.change_stack(index, |stack| stack.sort = sort),
            DockCommand::StackShow(index, show) => self.change_stack(index, |stack| stack.show = show),
            DockCommand::StackView(index, view) => self.change_stack(index, |stack| stack.view = view),
            DockCommand::RemoveStack(index) => {
                if index < self.config.stacks.len() {
                    self.config.stacks.remove(index);
                    config::save_stacks(&self.config.stacks);
                }
            }
            DockCommand::RevealStack(index) => {
                if let Some(stack) = self.config.stacks.get(index) {
                    reveal_path(&stack.folder());
                }
            }
            DockCommand::OpenTrash => config::open_uri("trash:///"),
            // Asked first, in a dialog of its own: what is in the Trash cannot come back.
            DockCommand::EmptyTrash => config::spawn("nekoland-confirm empty-trash"),
            DockCommand::Position(side) => {
                self.config.dock_position = side;
                self.dock.drawn = None;
                if let Err(err) = config::set(&format!("dock_position = {:?}", side.name())) {
                    tracing::warn!("{err}");
                }
            }
            DockCommand::ToggleAutohide => {
                self.config.dock_autohide = !self.config.dock_autohide;
                if let Err(err) = config::set(&format!("dock_autohide = {}", self.config.dock_autohide)) {
                    tracing::warn!("{err}");
                }
            }
            DockCommand::MinimizeEffect(effect) => {
                self.config.dock_minimize_effect = effect;
                if let Err(err) = config::set(&format!("dock_minimize_effect = {:?}", effect.name())) {
                    tracing::warn!("{err}");
                }
            }
            DockCommand::ToggleMagnify => {
                self.config.dock_magnify = !self.config.dock_magnify;
                if let Err(err) = config::set(&format!("dock_magnify = {}", self.config.dock_magnify)) {
                    tracing::warn!("{err}");
                }
            }
        }
    }

    /// Whether a window is drawn by the Dock for now, growing out of it, and not where it is.
    pub fn dock_draws(&self, window: &Window) -> bool {
        self.dock
            .restoring
            .iter()
            .any(|(restoring, ..)| restoring == window)
    }

    /// An application was started elsewhere; its icon breathes until its window shows.
    pub(crate) fn dock_launching(&mut self, app_id: &str) {
        self.dock.launching.retain(|(id, _)| id != app_id);
        self.dock.launching.push((app_id.to_string(), Instant::now()));
    }

    /// The tile a minimized window goes into: its own, or its application's.
    pub(super) fn minimized_tile(&self, window: &Window) -> Option<usize> {
        let app_id = window_names(window).1;
        let tiles = &self.dock.tiles;
        tiles
            .iter()
            .position(|tile| tile.key() == Key::Window(window.clone()))
            .or_else(|| {
                tiles
                    .iter()
                    .position(|tile| matches!(tile, Tile::App { app_id: id, .. } if id.eq_ignore_ascii_case(&app_id)))
            })
    }

    /// Brings a window forward; a minimized one is drawn growing out of the tile it went into.
    pub fn restore_from_dock(&mut self, window: &Window) {
        let minimized = self.minimized.iter().any(|(minimized, _)| minimized == window);
        if let Some(rect) = self
            .minimized_tile(window)
            .filter(|_| minimized)
            .and_then(|index| self.tile_rect(index))
        {
            let into = fit_window(window, tile_picture(rect));
            self.dock.restoring.retain(|(restoring, ..)| restoring != window);
            self.dock.restoring.push((window.clone(), into, Instant::now()));
        }
        self.reveal_window(window);
    }

    /// A window was minimized from `rect`; it is drawn shrinking into the Dock.
    pub fn dock_minimizing(&mut self, window: &Window, rect: Rectangle<i32, Logical>) {
        self.dock
            .minimizing
            .retain(|(minimizing, ..)| minimizing != window);
        self.dock.minimizing.push((window.clone(), rect, Instant::now()));
    }

}
