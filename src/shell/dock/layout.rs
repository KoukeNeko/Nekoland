use std::{
    path::Path,
    sync::mpsc,
    time::Instant,
};

use cairo::ImageSurface;
use gio::prelude::AppInfoExt;
use smithay::utils::{IsAlive, Logical, Point, Rectangle};

use crate::{
    config::Sort,
    dbus::LauncherUpdate,
    stacks::{self as folder_stacks, Item},
    text,
    windows::{is_managed, window_names, CONFIRM_APP_ID, KEYBOARD_APP_ID, LAUNCHER_APP_ID, SHOT_THUMBNAIL_APP_ID},
    Nekoland,
};

use super::draw::trimmed;
use super::*;

/// The applications of `windows`, each once, in the order their windows come.
fn window_apps(windows: &mut dyn Iterator<Item = &Window>) -> Vec<String> {
    let mut apps: Vec<String> = Vec::new();
    for window in windows.filter(|window| is_managed(window)) {
        let app_id = window_names(window).1;
        // Nekoland's own launcher and dialogs are part of the desktop, not applications.
        let own = [LAUNCHER_APP_ID, CONFIRM_APP_ID, KEYBOARD_APP_ID, SHOT_THUMBNAIL_APP_ID]
            .contains(&app_id.as_str());
        if !app_id.is_empty() && !own && !apps.contains(&app_id) {
            apps.push(app_id);
        }
    }
    apps
}

impl Nekoland {
    /// The Dock's tiles: all applications, the ones kept, the others running, and the
    /// minimized windows.
    pub(super) fn dock_tiles(&mut self) -> Vec<Tile> {
        let active = self
            .focused_window()
            .filter(is_managed)
            .map(|window| window_names(&window).1);
        // What runs at all, for what quit; and what the Dock shows as running.
        let anywhere = window_apps(&mut self.all_windows());
        let running = window_apps(&mut self.dock_windows().iter());
        let same = |one: &str, other: &str| one.eq_ignore_ascii_case(other);
        self.note_recents(&anywhere);
        self.dock.was_running = anywhere;
        // An application brought forward has been attended to.
        if let Some(launcher) = active
            .as_ref()
            .and_then(|active| self.dock.launchers.get_mut(&active.to_lowercase()))
        {
            launcher.urgent = None;
        }

        self.dock.started.retain(|app_id| running.iter().any(|now| same(now, app_id)));
        for app_id in &running {
            if !self.dock.started.iter().any(|started| same(started, app_id)) {
                self.dock.started.push(app_id.clone());
            }
        }

        let mut tile = |app_id: &str, is_running: bool, kept: bool| {
            let info = self.apps.info(app_id);
            let launcher = self.dock.launchers.get(&app_id.to_lowercase());
            Tile::App {
                app_id: app_id.to_string(),
                name: info
                    .name
                    .clone()
                    .unwrap_or_else(|| app_id.rsplit('.').next().unwrap_or(app_id).to_string()),
                icon: info.icon_name.clone(),
                running: is_running,
                active: active.as_deref().is_some_and(|active| same(active, app_id)),
                kept,
                badge: launcher
                    .filter(|launcher| launcher.count_visible && launcher.count > 0)
                    .map(|launcher| launcher.count.to_string()),
                progress: launcher
                    .filter(|launcher| launcher.progress_visible)
                    .map(|launcher| (launcher.progress.clamp(0.0, 1.0) * 1000.0).round() as u16),
                urgent: launcher.and_then(|launcher| launcher.urgent),
            }
        };
        let kept = &self.config.dock;
        let mut tiles = vec![Tile::Apps];
        for app_id in kept {
            let is_running = running.iter().any(|running| same(running, app_id));
            tiles.push(tile(app_id, is_running, true));
        }
        let others: Vec<String> = self
            .dock
            .started
            .iter()
            .filter(|app_id| !kept.iter().any(|kept| same(kept, app_id)))
            .cloned()
            .collect();
        let recents: Vec<String> = if self.config.dock_recents {
            self.dock
                .recents
                .iter()
                .filter(|app_id| !kept.iter().chain(&others).any(|shown| same(shown, app_id)))
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        if !others.is_empty() || !recents.is_empty() {
            tiles.push(Tile::Separator("running"));
            for app_id in others {
                tiles.push(tile(&app_id, true, false));
            }
            for app_id in recents {
                tiles.push(tile(&app_id, false, false));
            }
        }

        self.push_right_tiles(&mut tiles);
        // What plays, at the far end.
        if let Some(face) = self.dock.media_face.clone() {
            tiles.push(Tile::Separator("media"));
            tiles.push(Tile::Media(face));
        }
        tiles
    }

    /// As the Mac's recent applications: those not kept that ran and were quit, the
    /// latest first, if launchers list them. `anywhere` is what runs now; the list is
    /// written again when it changed.
    fn note_recents(&mut self, anywhere: &[String]) {
        let same = |one: &str, other: &str| one.eq_ignore_ascii_case(other);
        let mut recents_changed = false;
        for app_id in std::mem::take(&mut self.dock.was_running) {
            let quit = !anywhere.iter().any(|now| same(now, &app_id));
            let kept = self.config.dock.iter().any(|kept| same(kept, &app_id));
            // Read only for one that quit: this is every frame, and reading it is the disk.
            let listed = || {
                gio::DesktopAppInfo::new(&format!("{app_id}.desktop")).is_some_and(|info| info.should_show())
            };
            if quit && !kept && listed() {
                self.dock.recents.retain(|recent| !same(recent, &app_id));
                self.dock.recents.insert(0, app_id);
                self.dock.recents.truncate(RECENTS);
                recents_changed = true;
            }
        }
        if recents_changed {
            if let Some(path) = config::config_file(RECENTS_FILE) {
                let text = self.dock.recents.join("\n");
                let sent = self
                    .dock
                    .recents_writer
                    .as_ref()
                    .is_some_and(|tx| tx.send((path.clone(), text.clone())).is_ok());
                if !sent {
                    let (tx, rx) = mpsc::channel::<(PathBuf, String)>();
                    match std::thread::Builder::new().name("nekoland-recents".into()).spawn(move || {
                        while let Ok(mut pending) = rx.recv() {
                            while let Ok(newer) = rx.try_recv() {
                                pending = newer;
                            }
                            let (path, text) = pending;
                            let written = std::fs::create_dir_all(path.parent().unwrap_or(&path))
                                .and_then(|()| config::write_whole(&path, &text));
                            if let Err(err) = written {
                                tracing::warn!("{}: {err}", path.display());
                            }
                        }
                    }) {
                        Ok(_) => {
                            let _ = tx.send((path, text));
                            self.dock.recents_writer = Some(tx);
                        }
                        Err(err) => tracing::warn!("recents save: {err}"),
                    }
                }
            }
        }
    }

    /// The Dock's right end: kept folders, minimized windows, and the Trash last.
    fn push_right_tiles(&mut self, tiles: &mut Vec<Tile>) {
        tiles.push(Tile::Separator("right"));
        for index in 0..self.config.stacks.len() {
            let stack = &self.config.stacks[index];
            let (path, sort, show) = (stack.folder(), stack.sort, stack.show);
            let covers = self
                .folder_items(&path, sort)
                .1
                .iter()
                .take(3)
                .cloned()
                .collect();
            tiles.push(Tile::Stack {
                index,
                name: folder_stacks::folder_name(&path),
                show,
                covers,
                path,
            });
        }
        self.minimized.retain(|(window, _)| window.alive());
        let minimized: Vec<Window> = self.minimized.iter().map(|(window, _)| window.clone()).collect();
        if !self.config.dock_minimize_into_app {
            for window in minimized {
                let (title, app_id) = window_names(&window);
                let info = self.apps.info(&app_id);
                tiles.push(Tile::Window {
                    title: if title.is_empty() {
                        info.name.clone().unwrap_or(app_id)
                    } else {
                        title
                    },
                    icon: info.icon_name.clone(),
                    window,
                });
            }
        }
        tiles.push(Tile::Trash {
            full: self.trash_full(),
        });
    }

    /// What is in a kept folder, read again on a thread when it has changed since it was last
    /// read, and when it changed as of the items given; until the first read is done it is
    /// empty.
    pub(crate) fn folder_items(&mut self, path: &Path, sort: Sort) -> (i64, &[Item]) {
        let index = match self.dock.folders.iter().position(|folder| folder.path == path) {
            Some(index) => index,
            None => {
                self.dock.folders.push(Folder {
                    path: path.to_path_buf(),
                    sort,
                    changed: i64::MIN,
                    checked: Instant::now() - FOLDER_CHECK,
                    items: Vec::new(),
                    reading: None,
                });
                self.dock.folders.len() - 1
            }
        };
        let folder = &mut self.dock.folders[index];
        if let Some(reading) = &folder.reading {
            if let Some((changed, items)) = reading.lock().ok().and_then(|mut read| read.take()) {
                if let Some(mut items) = items {
                    // The order may have been changed while it was read.
                    folder_stacks::sort_items(&mut items, folder.sort);
                    folder.items = items;
                }
                folder.changed = changed;
                folder.reading = None;
            }
        }
        if folder.sort != sort {
            folder_stacks::sort_items(&mut folder.items, sort);
            folder.sort = sort;
        }
        if folder.reading.is_none() && folder.checked.elapsed() >= FOLDER_CHECK {
            folder.reading = Some(folder_stacks::read_folder_on_a_thread(
                path.to_path_buf(),
                sort,
                folder.changed,
            ));
            folder.checked = Instant::now();
        }
        let folder = &self.dock.folders[index];
        (folder.changed, &folder.items)
    }

    /// Whether anything is in the Trash, watched in the background so frames never block.
    fn trash_full(&mut self) -> bool {
        self.dock.trash.full()
    }

    /// A file's or folder's picture, kept for the next frame.
    pub(super) fn file_icon(&mut self, item: &Item, dark: bool) -> Option<ImageSurface> {
        let look = (dark, text::picture_scale());
        let key = (item.path.clone(), look);
        if let Some(icon) = self.dock.file_icons.get(&key) {
            return icon.clone();
        }
        // Its kind's icon until its picture is read.
        let waits = text::icon_waits();
        let icon = folder_stacks::kind_icon(item, 64, ink(dark));
        let picture = folder_stacks::picture_path(item);
        if picture.is_none() && text::icon_waits() != waits {
            return icon;
        }
        self.dock.file_icons.insert(key, icon.clone());
        if let Some(picture) = picture {
            let size = 64 * look.1;
            let read = folder_stacks::read_on_a_thread(picture, Size::from((size, size)));
            self.dock.file_icon_reads.push((item.path.clone(), look, read));
        }
        icon
    }

    /// Pictures read since the last frame take the place of their kinds' icons, and what
    /// shows them is drawn again.
    pub(super) fn take_read_file_icons(&mut self) {
        let mut read = Vec::new();
        self.dock.file_icon_reads.retain(|(path, dark, reading)| {
            match reading.lock().ok().and_then(|mut reading| reading.take()) {
                Some(pixels) => {
                    read.push((path.clone(), *dark, pixels));
                    false
                }
                None => true,
            }
        });
        for (path, dark, pixels) in read {
            let Some(icon) = pixels.and_then(folder_stacks::pixels_surface) else {
                continue;
            };
            if let Some(cached) = self.dock.file_icons.get(&(path, dark)) {
                *cached = Some(icon);
            }
            self.dock.drawn = None;
            if let Some(stack) = self.dock.stack.as_mut() {
                stack.drawn = None;
            }
        }
    }

    /// A folder's own icon, as its file manager shows it, trimmed as an application's is.
    pub(super) fn folder_icon(&mut self, path: &Path, size: i32, dark: bool) -> Option<ImageSurface> {
        let names = folder_stacks::icon_names(path).unwrap_or_default();
        names
            .iter()
            .chain(std::iter::once(&"folder".to_string()))
            .find_map(|name| self.dock_icon(name, size, dark))
    }

    pub(super) fn dock_shown(&self) -> bool {
        self.fullscreen_window().is_none() && self.dock.hidden < 1.0
    }

    /// Whether an auto-hidden Dock is to be in: the pointer at the bottom edge or on it,
    /// or something of it in use.
    pub(super) fn dock_wanted(&self, pointer: Option<Point<f64, Logical>>) -> bool {
        if !self.config.dock_autohide {
            return true;
        }
        let dock_menu = self
            .menu_bar
            .menu()
            .is_some_and(|open| open.title.is_none());
        let in_use = dock_menu
            || self.dock.drag.is_some()
            || self.dock.resizing.is_some()
            || self.dock.press.is_some()
            || self.dock.keyboard.is_some()
            || self.dock.stack.is_some()
            || self.dock.preview.is_some()
            || !self.dock.minimizing.is_empty()
            || !self.dock.restoring.is_empty()
            || self
                .dock
                .incoming
                .as_ref()
                .is_some_and(|(_, slot)| slot.is_some());
        let pointed = pointer.is_some_and(|pos| {
            let at_edge = self
                .dock_frame()
                .is_some_and(|frame| frame.point(pos).y >= f64::from(frame.size().h) - 1.0);
            at_edge || (self.dock.hidden < 1.0 && self.dock_covers(pos))
        });
        in_use || pointed
    }

    pub(super) fn output_rect(&self) -> Option<Rectangle<i32, Logical>> {
        let output = self.space.outputs().next()?;
        self.space.output_geometry(output)
    }

    pub(crate) fn dock_frame(&self) -> Option<Frame> {
        Some(Frame {
            side: self.config.dock_position,
            area: self.output_rect()?,
        })
    }

    /// Where the Dock is in the turned output, `width` long.
    pub(super) fn dock_rect_of(&self, width: i32) -> Option<Rectangle<i32, Logical>> {
        let size = self.dock_frame()?.size();
        let height = self.dock_sizes().height;
        let hidden = (ease_out(self.dock.hidden) * f64::from(height + MARGIN)).round() as i32;
        Some(Rectangle::new(
            ((size.w - width) / 2, size.h - MARGIN - height + hidden).into(),
            (width, height).into(),
        ))
    }

    /// Where the Dock is drawn now in the turned output, longer for its magnified icons.
    pub(super) fn dock_rect(&self) -> Option<Rectangle<i32, Logical>> {
        let (_, extra) = self.magnified_offsets();
        self.dock_rect_of((self.dock.shown_width + extra).round() as i32)
    }

    pub(super) fn dock_sizes(&self) -> Sizes {
        Sizes::of(self.config.dock_size)
    }

    /// How much bigger the icon under the pointer grows; 1 when they do not.
    pub(super) fn magnify_scale(&self) -> f64 {
        if self.config.dock_magnify {
            self.config.dock_magnify_scale.clamp(1.0, MAX_MAGNIFY)
        } else {
            1.0
        }
    }

    /// How far each tile is pushed along by the magnified ones before it, and how much
    /// wider the Dock is for them all.
    pub(super) fn magnified_offsets(&self) -> (Vec<f64>, f64) {
        let mut offsets = Vec::with_capacity(self.dock.motions.len());
        let mut extra = 0.0;
        let s = self.dock_sizes();
        for (tile, motion) in self.dock.tiles.iter().zip(&self.dock.motions) {
            offsets.push(extra);
            extra += f64::from(tile.width(s.art) + s.gap) * (motion.zoom - 1.0);
        }
        (offsets, extra)
    }

    /// How far the icons stand above the Dock: magnified, jumping, and with their badges.
    pub(super) fn dock_rise(&self) -> i32 {
        let zoom = self
            .dock
            .motions
            .iter()
            .map(|motion| motion.zoom)
            .fold(1.0, f64::max);
        let art = f64::from(self.dock_sizes().art);
        let apps = self.dock.tiles.iter().filter_map(|tile| match tile {
            Tile::App { badge, urgent, .. } => Some((badge.is_some(), urgent.is_some())),
            _ => None,
        });
        let (badged, hopping) = apps.fold((false, false), |(badged, hopping), (badge, urgent)| {
            (badged || badge, hopping || urgent)
        });
        let hop = if hopping { self.hop_height(false) } else { 0.0 };
        // Room too for what stands over a magnified icon's top: its badge.
        let overhang = if badged { zoom * BADGE_OVERHANG } else { 0.0 };
        (art * (zoom - 1.0 + overhang) + hop).ceil() as i32
    }

    /// How high an icon asking for attention jumps: in the room between it, lifted or
    /// magnified, and its name over it, which stays where it is, with its badge.
    fn hop_height(&self, badged: bool) -> f64 {
        let s = self.dock_sizes();
        let overhang = if badged {
            f64::from(s.art) * self.magnify_scale() * BADGE_OVERHANG
        } else {
            0.0
        };
        (f64::from(s.pad + POPUP_GAP) - LIFT - overhang - HOP_CLEARANCE).max(0.0)
    }

    /// How high an icon asking for attention is in its jump: it jumps until its
    /// application is brought forward, as the Mac's do.
    pub(super) fn hop(&self, tile: &Tile) -> f64 {
        let Tile::App { urgent: Some(since), badge, .. } = tile else {
            return 0.0;
        };
        let t = (since.elapsed().as_secs_f64() / HOP_TIME).fract();
        self.hop_height(badge.is_some()) * (std::f64::consts::PI * t).sin()
    }

    /// Takes what an application said its icon is to show.
    pub fn dock_launcher(&mut self, sender: String, app_id: &str, update: &LauncherUpdate) {
        let launcher = self.dock.launchers.entry(app_id.to_lowercase()).or_default();
        launcher.sender = sender;
        if let Some(count) = update.count {
            launcher.count = count;
        }
        if let Some(visible) = update.count_visible {
            launcher.count_visible = visible;
        }
        if let Some(progress) = update.progress {
            launcher.progress = progress;
        }
        if let Some(visible) = update.progress_visible {
            launcher.progress_visible = visible;
        }
        match update.urgent {
            Some(true) if launcher.urgent.is_none() => launcher.urgent = Some(Instant::now()),
            Some(false) => launcher.urgent = None,
            _ => {}
        }
    }

    /// How far along the downloads and updates the Dock shows are, the least done of them.
    pub fn dock_progress(&self) -> Option<f64> {
        self.dock
            .launchers
            .values()
            .filter(|launcher| launcher.progress_visible)
            .map(|launcher| launcher.progress.clamp(0.0, 1.0))
            .min_by(f64::total_cmp)
    }

    /// Forgets what the program that had the bus name `sender` said, now that it is gone.
    pub fn dock_launcher_gone(&mut self, sender: &str) {
        self.dock.launchers.retain(|_, launcher| launcher.sender != sender);
    }

    /// Where a tile is drawn now on the output.
    pub(super) fn tile_rect(&self, index: usize) -> Option<Rectangle<i32, Logical>> {
        Some(self.dock_frame()?.rect_i32(self.turned_tile_rect(index)?))
    }

    /// Where a tile is drawn now in the turned output, art and all, lifted or magnified if
    /// it is: a magnified one grows up and out from the middle of its bottom.
    pub(super) fn turned_tile_rect(&self, index: usize) -> Option<Rectangle<i32, Logical>> {
        let dock = self.dock_rect()?;
        let motion = self.dock.motions.get(index)?;
        let s = self.dock_sizes();
        let width = f64::from(self.dock.tiles.get(index)?.width(s.art)) * motion.zoom;
        let art = f64::from(s.art) * motion.zoom;
        let offset = self.magnified_offsets().0.get(index).copied().unwrap_or(0.0);
        Some(Rectangle::new(
            (
                dock.loc.x + (motion.x + offset).round() as i32,
                dock.loc.y + s.pad + s.art - art.round() as i32 - (motion.lift * LIFT).round() as i32,
            )
                .into(),
            (width.round() as i32, art.round() as i32).into(),
        ))
    }

    /// How far a fully magnified icon stands above the Dock, which everything that opens
    /// from a tile stands over, so that it opens as high however magnified the tile is.
    pub(super) fn full_rise(&self) -> i32 {
        (f64::from(self.dock_sizes().art) * (self.magnify_scale() - 1.0)).ceil() as i32
    }

    /// The strip across the Dock at a tile, on the output, from its edge out to the Dock's
    /// far side or, `magnified`, as far as a fully magnified icon stands.
    pub(super) fn dock_anchor(&self, index: usize, magnified: bool) -> Option<Rectangle<i32, Logical>> {
        let frame = self.dock_frame()?;
        let (along, width, out) = if magnified {
            let dock = self.dock_rect()?;
            let tile = self.turned_tile_rect(index)?;
            (tile.loc.x, tile.size.w, dock.loc.y - self.full_rise())
        } else {
            let dock = self.dock_rect_of(self.dock.width)?;
            let (start, width) = *self.dock.spans.get(index)?;
            (dock.loc.x + start, width, dock.loc.y)
        };
        let edge = frame.size().h;
        Some(frame.rect_i32(Rectangle::new((along, out).into(), (width, edge - out).into())))
    }

    /// Where a popup `size` big opens from a tile.
    pub(super) fn popup_loc(
        &self,
        index: usize,
        magnified: bool,
        size: Size<i32, Logical>,
    ) -> Option<Point<i32, Logical>> {
        let area = self.output_rect()?;
        let anchor = self.dock_anchor(index, magnified)?;
        Some(beside(self.config.dock_position, area, anchor, size, POPUP_GAP))
    }

    /// An icon by name, its art trimmed and fitted to `size`, kept for the next frame.
    pub(crate) fn dock_icon(&mut self, name: &str, size: i32, dark: bool) -> Option<ImageSurface> {
        // Calendar's shows the day, so it is kept once for each day.
        let key = if name == text::CALENDAR_ICON {
            format!("{name}@{}", text::today())
        } else {
            name.to_string()
        };
        // Kept by its pixels: what is shown enlarged is drawn denser, and wants its own.
        let key = (key, size * text::picture_scale(), dark);
        if let Some(icon) = self.dock.icons.get(&key) {
            return icon.clone();
        }
        let waits = text::icon_waits();
        let icon =
            text::named_icon(name, "", (size * 3).max(96), ink(dark)).and_then(|icon| trimmed(icon, size));
        if text::icon_waits() == waits {
            self.dock.icons.insert(key, icon.clone());
        }
        icon
    }

    /// Lays the tiles out across the Dock, with room left at `gap` for a dragged icon.
    pub(super) fn lay_out(tiles: &[Tile], gap: Option<usize>, s: Sizes) -> (Vec<(i32, i32)>, i32) {
        let mut spans = Vec::with_capacity(tiles.len());
        let mut x = s.pad;
        for (index, tile) in tiles.iter().enumerate() {
            if gap == Some(index) {
                x += s.art + s.gap;
            }
            spans.push((x, tile.width(s.art)));
            x += tile.width(s.art) + s.gap;
        }
        if gap == Some(tiles.len()) {
            x += s.art + s.gap;
        }
        (spans, x - s.gap + s.pad)
    }

}
