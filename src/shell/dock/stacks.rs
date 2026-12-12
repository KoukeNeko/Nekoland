use std::{
    io::Read,
    os::fd::{FromRawFd, OwnedFd},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};

use gio::prelude::*;
use smithay::{
    backend::renderer::element::Id,
    desktop::Window,
    input::{dnd::Source, keyboard::Keysym},
    utils::{Logical, Point, Rectangle, Size},
};

use crate::{
    config::{self, Show, Sort, Stack, View},
    media::{self, Card, CardPart},
    menubar::{Command, Entry},
    stacks::{self as folder_stacks, Item},
    text,
    windows::window_names,
    Nekoland,
};

use super::*;

impl Nekoland {
    pub(super) fn change_stack(&mut self, index: usize, change: impl FnOnce(&mut Stack)) {
        if let Some(stack) = self.config.stacks.get_mut(index) {
            change(stack);
            config::save_stacks(&self.config.stacks);
        }
    }

    /// Opens a menu over a tile of the Dock, as high as its name and windows open.
    pub(super) fn open_tile_menu(&mut self, index: usize, entries: Vec<Entry>) {
        self.dock.listing = None;
        // The Dock's tiles are where they are in the whole layout; menus are placed on the
        // menu bar's display, which need not start at its top left.
        if let (Some(anchor), Some(bar)) = (self.dock_anchor(index, false), self.bar_area()) {
            let anchor = Rectangle::new(anchor.loc - bar.loc, anchor.size);
            self.open_dock_menu(entries, anchor, self.full_rise() + POPUP_GAP);
        }
    }

    /// The menu of a kept folder: how its items are sorted, how it shows in the Dock and
    /// how it opens, and the way to open it.
    pub(super) fn stack_menu(&self, index: usize) -> Vec<Entry> {
        let Some(stack) = self.config.stacks.get(index).cloned() else {
            return Vec::new();
        };
        let item = |label: &str, command: DockCommand, checked: bool| {
            Entry::item(label, Command::Dock(command)).checked(checked)
        };
        let mut entries = vec![Entry::note("排序方式")];
        for (sort, label) in [
            (Sort::Name, "名稱"),
            (Sort::Added, "加入日期"),
            (Sort::Modified, "修改日期"),
            (Sort::Created, "建立日期"),
            (Sort::Kind, "種類"),
        ] {
            entries.push(item(
                label,
                DockCommand::StackSort(index, sort),
                stack.sort == sort,
            ));
        }
        entries.push(Entry::separator());
        entries.push(Entry::note("顯示為"));
        for (show, label) in [(Show::Folder, "檔案夾"), (Show::Stack, "疊放")] {
            entries.push(item(
                label,
                DockCommand::StackShow(index, show),
                stack.show == show,
            ));
        }
        entries.push(Entry::separator());
        entries.push(Entry::note("檢視內容為"));
        for (view, label) in [
            (View::Fan, "扇形"),
            (View::Grid, "格狀"),
            (View::List, "列表"),
            (View::Auto, "自動"),
        ] {
            entries.push(item(
                label,
                DockCommand::StackView(index, view),
                stack.view == view,
            ));
        }
        entries.push(Entry::separator());
        entries.push(Entry::submenu(
            "選項",
            vec![
                Entry::item("從 Dock 移除", Command::Dock(DockCommand::RemoveStack(index))),
                Entry::item("在檔案中顯示", Command::Dock(DockCommand::RevealStack(index))),
            ],
        ));
        entries.push(Entry::separator());
        let folder = stack.folder();
        entries.push(Entry::item(
            open_label(&folder_stacks::folder_name(&folder)),
            Command::Dock(DockCommand::Open(folder)),
        ));
        entries
    }

    /// Opens a kept folder over its icon, as its view asks.
    pub(super) fn open_stack(&mut self, index: usize) {
        let Some(stack) = self.config.stacks.get(index).cloned() else {
            return;
        };
        let folder = stack.folder();
        let items = self.folder_items(&folder, stack.sort).1.to_vec();
        let name = folder_stacks::folder_name(&folder);
        let Some(tile) = self
            .dock
            .tiles
            .iter()
            .position(|tile| matches!(tile, Tile::Stack { index: at, .. } if *at == index))
        else {
            return;
        };
        let Some(anchor) = self.dock_anchor(tile, true) else {
            return;
        };
        self.dock.preview = None;
        // A fan rises only from a Dock at the bottom; at a side it opens as a grid, as the
        // Mac's does.
        let bottom = self.config.dock_position == DockPosition::Bottom;
        let view = match stack.view {
            View::Auto | View::Fan if !bottom => View::Grid,
            View::Auto if items.len() <= folder_stacks::AUTO_FAN => View::Fan,
            View::Auto => View::Grid,
            view => view,
        };
        let (opened, rect) = match view {
            View::List => {
                if self.dock.listing.as_ref().is_some_and(|(at, _)| *at == index) {
                    self.dock.listing = None;
                    return;
                }
                // Each item's icon is asked of GIO and each subfolder read: on a thread, as a
                // network folder that stopped answering would hold the screen.
                let listing = Listing::default();
                let into = listing.clone();
                let sort = stack.sort;
                let spawned = std::thread::Builder::new().name("nekoland-list".into()).spawn(move || {
                    let entries = Self::list_entries(&items, &folder, &name, sort);
                    if let Ok(mut listed) = into.lock() {
                        *listed = Some(entries);
                    }
                    text::redraw_soon();
                });
                match spawned {
                    Ok(_) => self.dock.listing = Some((index, listing)),
                    Err(err) => tracing::warn!("a folder is not listed: {err}"),
                }
                return;
            }
            View::Fan => {
                self.dock.listing = None;
                let shown = items.len().min(folder_stacks::FAN_MAX);
                let mut labels: Vec<String> = items[..shown].iter().map(|item| item.name.clone()).collect();
                labels.push(if items.len() > shown {
                    format!(
                        "在檔案中打開其他 {} 個項目",
                        folder_stacks::count_text(items.len() - shown)
                    )
                } else {
                    "在檔案中打開".to_string()
                });
                // As high as the tile's name stands: over the fully magnified icon.
                let anchor = Point::from((
                    f64::from(anchor.loc.x + anchor.size.w / 2),
                    f64::from(anchor.loc.y - POPUP_GAP),
                ));
                let Some(icon) = self.tile_rect(tile) else {
                    return;
                };
                let middle = icon.to_f64().loc + icon.to_f64().size.to_point().downscale(2.0) - anchor;
                let fan = Fan::new(&labels, (middle.x, middle.y));
                let rect = Rectangle::new((anchor + fan.origin).to_i32_round(), fan.size);
                (Opened::Fan { fan, anchor, labels }, rect)
            }
            View::Grid | View::Auto => {
                self.dock.listing = None;
                let grid = Grid::new(items.len());
                let Some(loc) = self.popup_loc(tile, false, grid.size) else {
                    return;
                };
                let rect = Rectangle::new(loc, grid.size);
                (Opened::Grid { grid, scroll: 0 }, rect)
            }
        };
        self.dock.stack = Some(OpenStack {
            folder,
            name,
            items,
            view: opened,
            rect,
            opened: Instant::now(),
            closed: None,
            hovered: None,
            button_hovered: false,
            picture: None,
            drawn: None,
        });
    }

    /// Opens the list a thread has made of a kept folder over its icon, if it is still there.
    pub(super) fn open_listed_stack(&mut self) {
        if self.dock.listing.is_none() {
            return;
        }
        if self.is_locked() || self.overview.is_some() || self.menu_bar.menu().is_some() || !self.dock_shown() {
            self.dock.listing = None;
            return;
        }
        let Some((index, listing)) = &self.dock.listing else {
            return;
        };
        let Some(entries) = listing.lock().ok().and_then(|mut listed| listed.take()) else {
            return;
        };
        let index = *index;
        self.dock.listing = None;
        let tile = self
            .dock
            .tiles
            .iter()
            .position(|tile| matches!(tile, Tile::Stack { index: at, .. } if *at == index));
        if let Some(tile) = tile {
            self.open_tile_menu(tile, entries);
        }
    }

    /// A folder's items as menu entries with their icons, a subfolder's as its submenu.
    pub(super) fn list_entries(items: &[Item], folder: &Path, name: &str, sort: Sort) -> Vec<Entry> {
        let mut entries: Vec<Entry> = items
            .iter()
            .take(LIST_MAX)
            .map(|item| {
                let icon = folder_stacks::icon_names_now(&item.path);
                if item.is_dir {
                    let mut children = vec![
                        Entry::item(
                            open_label(&item.name),
                            Command::Dock(DockCommand::Open(item.path.clone())),
                        ),
                        Entry::separator(),
                    ];
                    children.extend(
                        folder_stacks::read_folder(&item.path, sort)
                            .into_iter()
                            .take(LIST_MAX)
                            .map(|child| {
                                Entry::item(
                                    child.name.clone(),
                                    Command::Dock(DockCommand::Open(child.path.clone())),
                                )
                                .with_icon(folder_stacks::icon_names_now(&child.path))
                            }),
                    );
                    Entry::submenu(item.name.clone(), children).with_icon(icon)
                } else {
                    Entry::item(
                        item.name.clone(),
                        Command::Dock(DockCommand::Open(item.path.clone())),
                    )
                    .with_icon(icon)
                }
            })
            .collect();
        if !entries.is_empty() {
            entries.push(Entry::separator());
        }
        let rest = items.len().saturating_sub(LIST_MAX);
        let open = if rest > 0 {
            format!("在檔案中打開其他 {} 個項目", folder_stacks::count_text(rest))
        } else {
            open_label(name)
        };
        entries.push(Entry::item(
            open,
            Command::Dock(DockCommand::Open(folder.to_path_buf())),
        ));
        entries
    }

    /// Lights what the pointer is on in the open folder, or the `closing` one, and draws it
    /// again when that, or how far it has come out, changed. A closed one is let go once it
    /// is back in its tile.
    pub(super) fn refresh_stack(&mut self, pointer: Option<Point<f64, Logical>>, dark: bool, closing: bool) {
        if closing
            && self
                .dock
                .closing
                .as_ref()
                .and_then(|stack| stack.closed)
                .is_some_and(|closed| closed.elapsed().as_secs_f64() >= FAN_TIME)
        {
            self.dock.closing = None;
        }
        let Some(stack) = self.dock.stack_mut(closing) else {
            return;
        };
        let progress = stack.out(FAN_TIME);
        let (hovered, button_hovered, scroll) = match &stack.view {
            Opened::Fan { fan, anchor, .. } => (pointer.and_then(|pos| fan.hit(pos - *anchor)), false, 0),
            Opened::Grid { grid, scroll } => {
                let local = pointer.map(|pos| (pos - stack.rect.loc.to_f64()).to_i32_round());
                let cell = local.and_then(|local| {
                    (0..grid.columns * grid.rows)
                        .find(|&index| grid.cell(index).contains(local))
                        .filter(|index| scroll * grid.columns + index < stack.items.len())
                });
                let on_button =
                    local.is_some_and(|local| grid.button(&open_label(&stack.name)).contains(local));
                (cell, on_button, *scroll)
            }
        };
        stack.hovered = hovered;
        stack.button_hovered = button_hovered;
        let key = (
            hovered,
            button_hovered,
            dark,
            scroll,
            (progress * 40.0).round() as u8,
        );
        if stack.drawn == Some(key) && stack.picture.is_some() {
            return;
        }
        stack.drawn = Some(key);
        let fan_folder = matches!(stack.view, Opened::Fan { .. }).then(|| stack.folder.clone());
        let shown: Vec<Item> = match &stack.view {
            Opened::Fan { labels, .. } => stack.items.iter().take(labels.len() - 1).cloned().collect(),
            Opened::Grid { grid, scroll } => stack
                .items
                .iter()
                .skip(scroll * grid.columns)
                .take(grid.columns * grid.rows)
                .cloned()
                .collect(),
        };
        let waits = text::icon_waits();
        let mut icons: Vec<Option<ImageSurface>> = shown.iter().map(|item| self.file_icon(item, dark)).collect();
        // The fan's last line opens the folder, beside the folder's own icon.
        if let Some(folder) = fan_folder {
            icons.push(self.folder_icon(&folder, 64, dark));
        }
        let Some(stack) = self.dock.stack_mut(closing) else {
            return;
        };
        if text::icon_waits() != waits {
            stack.drawn = None;
        }
        stack.picture = match &stack.view {
            Opened::Fan { fan, labels, .. } => fan.draw(labels, &icons, progress, hovered, dark),
            Opened::Grid { grid, .. } => {
                let cells: Vec<(String, Option<ImageSurface>)> =
                    shown.iter().map(|item| item.name.clone()).zip(icons).collect();
                grid.draw(
                    &stack.name,
                    &open_label(&stack.name),
                    &cells,
                    hovered,
                    button_hovered,
                    dark,
                )
            }
        };
    }

    /// The wheel over an open grid turns its pages, a row at a time. Returns whether it
    /// was taken.
    pub fn dock_scroll(&mut self, pos: Point<f64, Logical>, amount: f64) -> bool {
        if let Some(card) = self
            .dock
            .card
            .as_mut()
            .filter(|card| card.rect.to_f64().contains(pos))
        {
            card.wheel(amount);
            return true;
        }
        let Some(stack) = self
            .dock
            .stack
            .as_mut()
            .filter(|stack| stack.rect.to_f64().contains(pos))
        else {
            return false;
        };
        if let Opened::Grid { grid, scroll } = &mut stack.view {
            let rows = stack.items.len().div_ceil(grid.columns);
            let last = rows.saturating_sub(grid.rows);
            *scroll = if amount > 0.0 {
                (*scroll + 1).min(last)
            } else if amount < 0.0 {
                scroll.saturating_sub(1)
            } else {
                *scroll
            };
        }
        true
    }

    /// Where on the media tile a position is.
    pub(super) fn media_part_at(&self, pos: Point<f64, Logical>) -> Option<media::Part> {
        let index = self.dock_tile_at(pos)?;
        let Tile::Media(face) = self.dock.tiles.get(index)? else {
            return None;
        };
        if face.side {
            return Some(media::Part::Cover);
        }
        let rect = self.turned_tile_rect(index)?;
        let pos = self.dock_frame()?.point(pos);
        media::part_at(pos.x - f64::from(rect.loc.x), f64::from(self.dock_sizes().art))
    }

    /// Reads what plays, from the first time the Dock is shown.
    pub(super) fn refresh_media(&mut self, now: Instant, dt: f64) {
        if !self.dock.media_tried {
            self.dock.media_tried = true;
            self.dock.media = NowPlaying::start();
        }
        let animations = self.config.animations;
        self.dock.media_face = self.dock.media.as_mut().and_then(|media| {
            media.refresh(now);
            media.face(now, animations, dt)
        });
        if let Some(face) = self.dock.media_face.as_mut() {
            face.side = self.config.dock_position != DockPosition::Bottom;
        }
    }

    /// The card over the media tile, its cover in the middle of what of the tile shows.
    fn card_place(&self) -> Option<(Rectangle<i32, Logical>, Point<i32, Logical>)> {
        let index = self
            .dock
            .tiles
            .iter()
            .position(|tile| matches!(tile, Tile::Media(_)))?;
        let mode = self.dock.media.as_ref()?.lyrics().map(|lyrics| lyrics.mode());
        let size = Card::size(mode);
        let loc = self.popup_loc(index, false, size)?;
        let tile = self.tile_rect(index)?;
        let art = self.dock_sizes().art;
        let cover = tile.loc + Point::from((art / 2, art / 2));
        Some((Rectangle::new(loc, size), cover))
    }

    pub(super) fn toggle_media_card(&mut self) {
        if self.dock.card.as_ref().is_some_and(|card| card.closing.is_none()) {
            self.close_media_card();
            return;
        }
        let Some(song) = self
            .dock
            .media
            .as_ref()
            .and_then(|media| media.player.as_ref())
            .map(media::song_key)
        else {
            return;
        };
        if let Some((rect, cover)) = self.card_place() {
            self.dock.card = Some(Card::new(song, rect, cover));
        }
    }

    /// Puts the lyrics away into the cover. Returns whether they were open.
    pub fn close_media_card(&mut self) -> bool {
        let Some(card) = self.dock.card.as_mut().filter(|card| card.closing.is_none()) else {
            return false;
        };
        card.closing = Some(Instant::now());
        card.scrub = None;
        self.dock.card_press = None;
        true
    }

    /// Escape: leaves aligning the lyrics first, then puts them away.
    pub fn media_card_escape(&mut self) -> bool {
        if let Some(card) = self.dock.card.as_mut().filter(|card| card.closing.is_none()) {
            if card.menu.take().is_some() {
                return true;
            }
            if card.aligning {
                card.aligning = false;
                return true;
            }
        }
        self.close_media_card()
    }

    pub(super) fn refresh_card(&mut self, dark: bool, now: Instant, dt: f64) {
        let animations = self.config.animations;
        let place = self.card_place();
        let (Some(card), Some(media)) = (self.dock.card.as_mut(), self.dock.media.as_mut()) else {
            return;
        };
        if card.openness(animations).1 {
            self.dock.card = None;
            return;
        }
        // Another song, or none: the card is put away.
        let same = media.player.as_ref().map(media::song_key);
        match place {
            Some((rect, cover)) if card.closing.is_none() => {
                if same.as_deref() != Some(card.song()) {
                    card.closing = Some(now);
                }
                card.rect = rect;
                card.from = cover;
            }
            None if card.closing.is_none() => card.closing = Some(now),
            _ => {}
        }
        card.refresh(media, now, dt, dark, animations);
    }

    /// Lets go of a press on the lyrics: a line is played from, or tapped while sung to align
    /// them; the bar plays from where it was let go.
    pub(super) fn press_card(&mut self, part: CardPart, pos: Point<f64, Logical>) {
        let (Some(card), Some(media)) = (self.dock.card.as_mut(), self.dock.media.as_mut()) else {
            return;
        };
        match part {
            CardPart::Bar(_) => {
                let through = card.scrub.take().unwrap_or_else(|| card.through_at(pos));
                if let Some(length) = media.player.as_ref().and_then(|player| player.length) {
                    media.seek(through * length);
                }
            }
            CardPart::Cancel => card.aligning = false,
            CardPart::Realign => card.aligning = true,
            CardPart::Away => card.menu = None,
            CardPart::Source => {
                // It opens on the version chosen.
                let checked = media.lyrics().and_then(|lyrics| {
                    let player = media.player.as_ref()?;
                    media::menu(&lyrics, player)
                        .1
                        .iter()
                        .position(|entry| entry.checked)
                });
                card.menu = if card.menu.is_some() {
                    None
                } else {
                    Some(checked.unwrap_or(0))
                };
            }
            CardPart::Menu(action) => self.choose_in_card_menu(action),
            CardPart::Row(row) => {
                if card.part_at(pos, media) == Some(part) {
                    self.activate_card_row(row);
                }
            }
        }
    }

    fn choose_in_card_menu(&mut self, action: media::MenuAction) {
        let (Some(card), Some(media)) = (self.dock.card.as_mut(), self.dock.media.as_mut()) else {
            return;
        };
        card.menu = None;
        match action {
            media::MenuAction::Choose(index) => {
                media.set(|_, choice| *choice = Some(media::Choice::Candidate(index)))
            }
            media::MenuAction::Plain => media.set(|_, choice| *choice = Some(media::Choice::Plain)),
            media::MenuAction::Align => {
                media.set(|_, choice| {
                    if *choice == Some(media::Choice::Plain) {
                        *choice = None;
                    }
                });
                card.aligning = true;
            }
            media::MenuAction::ResetAlignment => {
                media.set(|alignment, _| alignment.anchors.clear());
                card.aligning = false;
            }
            media::MenuAction::Earlier => media.set(|alignment, _| alignment.offset -= 0.5),
            media::MenuAction::Later => media.set(|alignment, _| alignment.offset += 0.5),
        }
    }

    /// A line of the lyrics chosen: played from, or, while aligning or unaligned, the line
    /// heard now.
    fn activate_card_row(&mut self, row: usize) {
        let (Some(card), Some(media)) = (self.dock.card.as_mut(), self.dock.media.as_mut()) else {
            return;
        };
        let Some(lyrics) = media.lyrics() else {
            return;
        };
        let mode = lyrics.mode();
        let Some(start) = lyrics.rows().get(row).map(|row| row.start) else {
            return;
        };
        if mode == media::Mode::Plain {
            return;
        }
        if card.aligning || mode == media::Mode::Unaligned {
            let Some(position) = media.position(Instant::now()) else {
                return;
            };
            media.set(|alignment, _| alignment.tap(start, position));
            card.aligning = false;
        } else {
            let to = lyrics.playback_time(start);
            media.seek(to);
        }
    }

    /// Keys while the lyrics are open: up and down along the lines or the menu, Return to
    /// choose, left and right 5 seconds, Page Up and Page Down 30, Home and End.
    pub fn media_card_key(&mut self, sym: Keysym) -> bool {
        let Some(card) = self.dock.card.as_mut().filter(|card| card.closing.is_none()) else {
            return false;
        };
        if let Some(focused) = card.menu {
            let entries = card.menu_entries();
            let step = |from: usize, by: isize| {
                let mut at = from as isize;
                loop {
                    at += by;
                    match entries.get(usize::try_from(at).ok()?) {
                        Some(entry) if entry.enabled => return Some(at as usize),
                        Some(_) => {}
                        None => return None,
                    }
                }
            };
            match sym {
                Keysym::Up => card.menu = Some(step(focused, -1).unwrap_or(focused)),
                Keysym::Down => card.menu = Some(step(focused, 1).unwrap_or(focused)),
                Keysym::Tab => card.menu = None,
                Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                    if let Some(entry) = entries.get(focused).filter(|entry| entry.enabled) {
                        let action = entry.action;
                        self.choose_in_card_menu(action);
                    }
                }
                _ => return false,
            }
            return true;
        }
        let rows = card.row_count();
        let from = card.focus.or(card.active);
        let by = match sym {
            Keysym::Up => Some(-1),
            Keysym::Down => Some(1),
            _ => None,
        };
        if let Some(by) = by {
            if rows > 0 {
                let row = match from {
                    Some(from) if card.focus.is_some() => from.saturating_add_signed(by).min(rows - 1),
                    Some(from) => from,
                    None => 0,
                };
                card.focus = Some(row);
                card.show_row(row);
            }
            return true;
        }
        let Some(media) = self.dock.media.as_mut() else {
            return false;
        };
        let position = media.position(Instant::now()).unwrap_or(0.0);
        let length = media
            .player
            .as_ref()
            .and_then(|player| player.length)
            .unwrap_or(0.0);
        let to = match sym {
            Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                if let Some(row) = card.focus {
                    self.activate_card_row(row);
                }
                return true;
            }
            Keysym::Left => position - 5.0,
            Keysym::Right => position + 5.0,
            Keysym::Page_Up => position - 30.0,
            Keysym::Page_Down => position + 30.0,
            Keysym::Home => 0.0,
            Keysym::End => length,
            _ => return false,
        };
        media.seek(to.clamp(0.0, length.max(0.0)));
        true
    }

    /// How large the lyrics are drawn while they grow out of the cover and back into it.
    pub fn dock_zoom_of(&self, id: &Id) -> Option<f64> {
        let card = self.dock.card.as_ref()?;
        let ids = self.dock.ids.as_ref()?;
        (ids.card == *id && self.config.animations).then(|| card.shown(true).1)
    }

    /// Closes an open folder, which goes back into its tile. Returns whether one was open.
    pub fn close_dock_stack(&mut self) -> bool {
        let had_listing = self.dock.listing.take().is_some();
        let Some(stack) = self.dock.stack.take() else {
            return had_listing;
        };
        self.put_stack_away(stack);
        true
    }

    pub(super) fn put_stack_away(&mut self, mut stack: OpenStack) {
        stack.closed = Some(Instant::now());
        stack.hovered = None;
        stack.button_hovered = false;
        self.dock.closing = Some(stack);
    }

    /// The pressed item of the open folder is dragged out of it, as a file, and the
    /// folder closes.
    pub(super) fn drag_out_of_stack(&mut self) {
        let Some((path, from, serial, middle)) = self.dock.stack_press.take() else {
            return;
        };
        let Some(stack) = self.dock.stack.take() else {
            return;
        };
        let item = stack.items.iter().find(|item| item.path == path).cloned();
        let dark = self.menu_bar_dark();
        let picture = item
            .and_then(|item| self.file_icon(&item, dark))
            .and_then(|icon| crate::desktop::dragged_alone(&icon, (middle - from).to_i32_round()));
        self.put_stack_away(stack);
        self.start_file_drag(vec![path], picture, from, serial, false);
    }

    /// A file manager started dragging: what it drags is asked for at once, as a list of
    /// files, so that the Dock knows it if it is dropped there.
    pub fn dock_drag_started(&mut self, source: &impl Source) {
        self.dock.dnd = None;
        self.dock.copy_only = source.metadata().is_some_and(|meta| {
            !meta.dnd_actions.is_empty() && !meta.dnd_actions.contains(&smithay::input::dnd::DndAction::Move)
        });
        self.dock.bookmark = source
            .metadata()
            .is_some_and(|meta| meta.mime_types.iter().any(|mime| mime == BOOKMARK));
        let offers = source.metadata().is_some_and(|meta| {
            (meta.mime_types.iter())
                .any(|mime| mime == "text/uri-list" || mime == BOOKMARK || dragged_data_name(mime).is_some())
        });
        if offers {
            self.read_dragged_files(source);
        }
    }

    /// Asks what is dragged for its files, as a `text/uri-list`, which comes when the
    /// program gets to it; an X11 program's drag is asked before it says what it offers.
    pub(crate) fn read_dragged_files(&mut self, source: &impl Source) {
        let mimes = source.metadata().map(|meta| meta.mime_types).unwrap_or_default();
        // What X11 programs offer is not known yet: their files are asked for regardless.
        // A bookmark says its folder as a `text/uri-list` under a type of its own.
        let list = match mimes.iter().find(|mime| *mime == "text/uri-list" || *mime == BOOKMARK) {
            Some(mime) => Some(mime.as_str()),
            None => mimes.is_empty().then_some("text/uri-list"),
        };
        let uris = list.and_then(|mime| asked(source, mime));
        // A picture dragged out of a web page comes as its bytes, with no file to it.
        let data = mimes
            .iter()
            .find_map(|mime| Some((mime, dragged_data_name(mime)?)))
            .and_then(|(mime, name)| Some((asked(source, mime)?, name)));
        let found = Arc::new(Mutex::new(None));
        let into = found.clone();
        // The program writes them when it reads its socket, after this frame's events go out.
        std::thread::spawn(move || {
            let mut paths = if let Some(read) = uris {
                let mut text = String::new();
                if let Err(err) = std::fs::File::from(read).take(URI_LIST_LIMIT).read_to_string(&mut text) {
                    tracing::warn!("reading a drag's files: {err}");
                }
                uri_paths(&text)
            } else {
                Vec::new()
            };
            if let Some((read, name)) = data.filter(|_| paths.is_empty()) {
                match save_dragged_data(read, &name) {
                    Ok(path) => paths.push(path),
                    Err(err) => tracing::warn!("keeping a dragged {name}: {err}"),
                }
            }
            if let Ok(mut found) = into.lock() {
                *found = Some(paths);
            }
        });
        self.dock.dnd = Some(found);
    }

    /// A drag ended. Dropped on the Dock, where no program took it, the files go where
    /// `drop_files_on_dock` puts them.
    pub fn dock_dropped(&mut self, validated: bool) {
        let found = self.dock.dnd.take();
        if validated {
            return;
        }
        let paths = found
            .and_then(|found| found.lock().ok().and_then(|found| found.clone()))
            .unwrap_or_default();
        // A bookmark's folder is kept on the Dock and nothing else: never moved, trashed or
        // opened by where it is let go. Files takes the bookmark off when the Dock did not.
        if std::mem::take(&mut self.dock.bookmark) {
            let pos = self.desktop_pointer();
            if self.dock_covers(pos) && self.dock_keeps_at(pos) {
                self.keep_folders(&paths);
            }
            return;
        }
        self.files_dropped_here(&paths);
    }

    /// Nekoland itself drags `paths`, known from the start.
    pub(crate) fn dock_files_dragged(&mut self, paths: Vec<PathBuf>) {
        self.dock.dnd = Some(Arc::new(Mutex::new(Some(paths))));
    }

    /// Whether files are being dragged, by Nekoland or a program, once it has said which.
    pub(crate) fn dock_files_dragged_now(&self) -> bool {
        self.dock.dnd.as_ref().is_some_and(|found| {
            found
                .lock()
                .is_ok_and(|found| found.as_ref().is_some_and(|paths| !paths.is_empty()))
        })
    }

    /// Whether what is dropped is copied: with Ctrl held, or when its source lets go only
    /// of copies.
    pub(crate) fn copying(&self) -> bool {
        self.modifiers().ctrl || self.dock.copy_only
    }

    /// Nekoland's own drag lets go only of copies, as the launcher's.
    pub(crate) fn dock_copy_only(&mut self, copy: bool) {
        self.dock.copy_only = copy;
    }

    pub(crate) fn dock_drag_ended(&mut self) {
        self.dock.copy_only = false;
        self.dock.bookmark = false;
        self.dock.dnd = None;
        self.dock.spring = None;
    }

    /// Files dropped at `pos`: on an application, they open in it; on the Trash, they go
    /// there; on a kept folder, into it; elsewhere on the Dock, folders are kept. Returns
    /// whether the Dock was there to take them.
    pub(crate) fn drop_files_on_dock(&mut self, pos: Point<f64, Logical>, paths: &[PathBuf]) -> bool {
        if paths.is_empty() || !self.dock_covers(pos) {
            return false;
        }
        let tile = self
            .dock_tile_at(pos)
            .and_then(|index| self.dock.tiles.get(index))
            .cloned();
        match tile {
            Some(Tile::App { app_id, .. }) => config::launch(&format!("{app_id}.desktop"), paths.to_vec()),
            Some(Tile::Trash { .. }) => {
                config::trash(paths.to_vec());
                self.dock.trash.recheck();
            }
            // Into a kept folder, as onto a folder in a file manager.
            Some(Tile::Stack { path: folder, .. }) => drop_into(paths, &folder, self.copying()),
            _ => self.keep_folders(paths),
        }
        true
    }

    /// Whether what is let go at `pos` is kept there as a folder, not given to a tile.
    fn dock_keeps_at(&self, pos: Point<f64, Logical>) -> bool {
        let tile = self.dock_tile_at(pos).and_then(|index| self.dock.tiles.get(index));
        !matches!(tile, Some(Tile::App { .. } | Tile::Trash { .. } | Tile::Stack { .. }))
    }

    /// Keeps the folders among `paths` on the Dock, after those it keeps.
    fn keep_folders(&mut self, paths: &[PathBuf]) {
        let home = std::env::var("HOME").unwrap_or_default();
        let before = self.config.stacks.len();
        for path in paths.iter().filter(|path| path.is_dir()) {
            let written = match path.strip_prefix(&home) {
                Ok(rest) if !home.is_empty() => format!("~/{}", rest.display()),
                _ => path.display().to_string(),
            };
            if !self.config.stacks.iter().any(|stack| stack.folder() == *path) {
                self.config.stacks.push(Stack::new(written));
            }
        }
        if self.config.stacks.len() != before {
            config::save_stacks(&self.config.stacks);
        }
    }

    /// Starts an application from its desktop entry, or by its ID when it has none.
    pub fn launch_app(&mut self, app_id: &str) {
        if let Some(id) = &self.apps.info(app_id).flatpak_id {
            config::launch(&format!("{id}.desktop"), Vec::new());
        } else {
            config::spawn_asked(&self.launch_command(app_id));
        }
    }

    /// The command that starts an application: its desktop entry's, or its ID.
    pub(super) fn launch_command(&mut self, app_id: &str) -> String {
        self.apps.info(app_id).exec.clone().unwrap_or_else(|| app_id.to_string())
    }

    /// Brings an application's windows forward, on whichever desktop they are, and gives
    /// the keyboard to the one on top.
    pub(super) fn bring_app(&mut self, app_id: &str) {
        let same = |window: &Window| window_names(window).1.eq_ignore_ascii_case(app_id);
        let on_screen: Vec<Window> = self
            .space
            .elements()
            .filter(|window| same(window))
            .cloned()
            .collect();
        if let Some(top) = on_screen.last().cloned() {
            for window in &on_screen {
                self.space.raise_element(window, false);
            }
            self.focus_window(&top);
            return;
        }
        let elsewhere = self.all_windows().find(|window| same(window)).cloned();
        if let Some(window) = elsewhere {
            self.restore_from_dock(&window);
        }
    }

}

/// Where a minimized window's picture goes in its tile, inside its rounded backing.
pub(super) fn tile_picture(tile: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let inset = 3;
    Rectangle::new(
        tile.loc + Point::from((inset, inset)),
        tile.size - Size::from((inset * 2, inset * 2)),
    )
}

/// The part of `rect` a window fills when fitted to it, in the middle.
pub(crate) fn fit_window(window: &Window, rect: Rectangle<i32, Logical>) -> Rectangle<i32, Logical> {
    let size = window.geometry().size;
    if size.w <= 0 || size.h <= 0 {
        return rect;
    }
    let scale = (f64::from(rect.size.w) / f64::from(size.w)).min(f64::from(rect.size.h) / f64::from(size.h));
    let fitted = Size::from((
        (f64::from(size.w) * scale).round() as i32,
        (f64::from(size.h) * scale).round() as i32,
    ));
    Rectangle::new(
        rect.loc + Point::from(((rect.size.w - fitted.w) / 2, (rect.size.h - fitted.h) / 2)),
        fitted,
    )
}

/// The menu entry and button that open a folder in the file manager.
pub(super) fn open_label(name: &str) -> String {
    format!("打開「{name}」")
}

/// Where an application's desktop entry is, to show it in the file manager.
pub(super) fn desktop_file(app_id: &str) -> Option<PathBuf> {
    gio::DesktopAppInfo::new(&format!("{app_id}.desktop"))?.filename()
}

/// Opens a file or folder in the program the desktop opens it with.
/// Moves files into a folder, as pasting what was cut does.
pub(crate) fn move_into(paths: &[PathBuf], folder: &Path) {
    file_op("move", paths, folder);
}

/// Files dropped on a folder: moved there on the same disk and copied to another, as the
/// Finder does, so that the only copy does not leave for a removable drive unasked; all
/// copied with `copy`, as Ctrl held does in the file manager.
pub(crate) fn drop_into(paths: &[PathBuf], folder: &Path, copy: bool) {
    if copy {
        file_op("copy", paths, folder);
        return;
    }
    use std::os::unix::fs::MetadataExt;
    let disk = |path: &Path| std::fs::metadata(path).map(|meta| meta.dev()).ok();
    let (same, other): (Vec<PathBuf>, Vec<PathBuf>) = paths
        .iter()
        .cloned()
        .partition(|path| disk(path).is_some() && disk(path) == disk(folder));
    file_op("move", &same, folder);
    file_op("copy", &other, folder);
}

/// A program of its own copies or moves, which shows how far it is and asks when a name is
/// taken there.
fn file_op(verb: &str, paths: &[PathBuf], folder: &Path) {
    let paths: Vec<&PathBuf> = paths
        .iter()
        .filter(|path| *path != folder && path.parent() != Some(folder))
        .collect();
    if paths.is_empty() {
        return;
    }
    let spawned = config::reaped(
        std::process::Command::new("nekoland-fileop")
            .arg(verb)
            .arg(folder)
            .args(paths),
    );
    if let Err(err) = spawned {
        tracing::warn!("nekoland-fileop: {err}");
    }
}

/// Has the file manager show `path` selected in the folder it is in.
pub(crate) fn reveal_path(path: &Path) {
    ask_file_manager("ShowItems", &[path.to_path_buf()]);
}

/// Calls a method of the file manager's D-Bus interface on `paths`: `ShowItems` or
/// `ShowItemProperties`. The names go as a GVariant, never through a shell, as a file may
/// be named anything.
pub(crate) fn ask_file_manager(method: &str, paths: &[PathBuf]) {
    let uris: Vec<String> = paths.iter().map(|path| gio::File::for_path(path).uri().into()).collect();
    config::mark_started();
    let spawned = config::reaped(
        std::process::Command::new("gdbus")
            .args(["call", "--session", "--dest", "org.freedesktop.FileManager1"])
            .args(["--object-path", "/org/freedesktop/FileManager1"])
            .args(["--method", &format!("org.freedesktop.FileManager1.{method}")])
            .args([uris.to_variant().print(false).as_str(), "''"]),
    );
    if let Err(err) = spawned {
        tracing::warn!("gdbus: {err}");
    }
}

pub(crate) fn open_path(path: &Path) {
    config::open_uri(&gio::File::for_path(path).uri());
}

/// The local files in a `text/uri-list`, as dragged out of a file manager.
/// Asks a drag's source for `mime`, which comes through the returned pipe.
fn asked(source: &impl Source, mime: &str) -> Option<OwnedFd> {
    let mut fds = [0; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        tracing::warn!("pipe: {}", std::io::Error::last_os_error());
        return None;
    }
    // SAFETY: pipe2 just made these two descriptors, which nothing else owns.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    source.send(mime, write);
    Some(read)
}

/// The file name for data a drag offers as `mime`, when it is a file's bytes or a picture:
/// Chromium names the file, `application/octet-stream;name="cat.png"`.
fn dragged_data_name(mime: &str) -> Option<String> {
    if let Some(name) = mime.strip_prefix("application/octet-stream;name=") {
        let name = name.trim_matches('"');
        // Only a name: the program says it, not where it goes.
        return Path::new(name).file_name().map(|name| name.to_string_lossy().into_owned());
    }
    let kind = mime.strip_prefix("image/")?.split(';').next()?;
    let extension = match kind {
        "jpeg" => "jpg",
        "svg+xml" => "svg",
        "x-icon" | "vnd.microsoft.icon" => "ico",
        kind if kind.chars().all(|c| c.is_ascii_alphanumeric()) => kind,
        _ => return None,
    };
    Some(format!("圖片.{extension}"))
}

/// Writes what was dragged into a folder of its own under the runtime directory, as a
/// file for the Dock and the desktop to take as any other. Folders of earlier drags go
/// once they are old enough for whatever took their files to have copied them.
fn save_dragged_data(read: OwnedFd, name: &str) -> std::io::Result<PathBuf> {
    const KEPT: std::time::Duration = std::time::Duration::from_secs(600);
    const LARGEST: u64 = 1 << 30;
    let dragged = gio::glib::user_runtime_dir().join("nekoland-dragged");
    if let Ok(entries) = std::fs::read_dir(&dragged) {
        for entry in entries.flatten() {
            let old = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .is_ok_and(|at| at.elapsed().is_ok_and(|age| age > KEPT));
            if old {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let folder = dragged.join(nanos.to_string());
    std::fs::create_dir_all(&folder)?;
    let path = folder.join(name);
    let mut file = std::fs::File::create(&path)?;
    std::io::copy(&mut std::fs::File::from(read).take(LARGEST), &mut file)?;
    Ok(path)
}

pub(crate) fn uri_paths(text: &str) -> Vec<PathBuf> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|uri| gio::File::for_uri(uri).path())
        .collect()
}
