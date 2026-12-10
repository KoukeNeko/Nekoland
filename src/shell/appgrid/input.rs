//! The applications' page under the pointer and the keys: pressing, dragging and letting
//! go of an icon, its menu, typing to search, and the wheel.

use super::*;

impl Nekoland {
    /// A press in the view. In an open folder: an application, or its name to change it;
    /// outside it, the folder closes. On the grid: an entry, which may be started, opened
    /// or dragged; the search field, which is typed in from anywhere, so that a press on it
    /// does nothing; the pages' dots; anywhere else leaves.
    pub fn apps_press(&mut self, pos: Point<f64, Logical>) {
        if self.apps_style().is_some_and(AppsView::is_list) {
            return self.list_press(pos);
        }
        let pos = self.apps_within(pos);
        let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) else {
            return;
        };
        let Some(layout) = apps.layout else {
            return;
        };
        if let Some(place) = apps.folder_layout(&layout) {
            let panel = place.panel;
            // Its name, and as much again beside it.
            let title = Rectangle::new(
                panel.loc + Point::from((place.title_x() - 12, 0)),
                Size::from((CELL_WIDTH * 2, FOLDER_TITLE)),
            );
            let count = apps
                .open
                .as_ref()
                .map_or(0, |open| apps.folders[open.folder].apps.len());
            if let Some(open) = apps.open.as_mut() {
                if title.to_f64().contains(pos) {
                    open.renaming = true;
                } else if let Some(cell) = place.cell_at(open.page, pos).filter(|cell| *cell < count) {
                    open.renaming = false;
                    apps.press = Some((Pressed::FolderCell(cell), pos));
                    apps.pressed = Instant::now();
                } else if !panel.to_f64().contains(pos) {
                    apps.close_folder();
                    apps.save();
                }
            }
            return;
        }
        if layout.search.to_f64().contains(pos) {
            return;
        }
        let cells = apps.cells().len();
        let index = layout
            .cell_at(pos)
            .map(|(cell, _)| apps.page * layout.per_page() + cell)
            .filter(|&index| index < cells);
        match index {
            Some(index) => {
                apps.press = Some((Pressed::Cell(index), pos));
                apps.pressed = Instant::now();
            }
            // Between the pages' dots: to that page.
            None if pos.y >= f64::from(layout.grid.loc.y + layout.grid.size.h) => {
                let pages = apps.pages(&layout);
                let center = f64::from(layout.grid.loc.x + layout.grid.size.w / 2);
                let first = center - f64::from(pages as i32 - 1) * 9.0;
                let page = ((pos.x - first) / 18.0).round();
                if page >= 0.0 && (page as usize) < pages && (pos.x - (first + page * 18.0)).abs() < 9.0 {
                    apps.page = page as usize;
                } else {
                    self.leave_apps();
                }
            }
            None => self.leave_apps(),
        }
    }

    /// A click beside the icons: arranging ends, or with nothing arranged the view closes.
    pub(super) fn leave_apps(&mut self) {
        let editing = self
            .overview
            .as_mut()
            .and_then(|overview| overview.apps.as_mut())
            .and_then(|apps| apps.editing.take());
        if editing.is_none() {
            self.close_overview(None);
        }
    }

    /// A right click on the grid opens its menu. Returns whether it did.
    pub fn apps_menu(&mut self, pos: Point<f64, Logical>) -> bool {
        let (on_screen, pos) = (pos, self.apps_within(pos));
        let Some(apps) = self.overview.as_ref().and_then(|overview| overview.apps.as_ref()) else {
            return false;
        };
        // Under the desktops' bar only, and not among what was typed for.
        let below_bar = apps.layout.is_some_and(|layout| pos.y >= f64::from(layout.search.loc.y));
        if apps.style.is_list() || !apps.query.is_empty() || !below_bar {
            return false;
        }
        // On an application that came with the system the click is taken, and opens nothing.
        let under = apps.layout.and_then(|layout| layout.cell_at(pos)).and_then(|(cell, _)| {
            let per_page = apps.layout.map_or(1, |layout| layout.per_page());
            apps.cells.get(apps.page * per_page + cell).copied()
        });
        if matches!(under, Some(Cell::Entry(Entry::App(app))) if apps.apps[app].built_in) {
            return true;
        }
        let edit = if apps.editing.is_some() { "完成" } else { "編輯" };
        let command = |command| crate::menubar::Command::Apps(command);
        let mut entries = Vec::new();
        if let Some(Cell::Entry(Entry::App(app))) = under {
            let remove = AppsCommand::Remove(apps.apps[app].id.clone());
            entries.push(crate::menubar::Entry::item("移除", command(remove)));
            entries.push(crate::menubar::Entry::separator());
        }
        entries.push(crate::menubar::Entry::item(edit, command(AppsCommand::Edit)));
        entries.push(crate::menubar::Entry::item("還原預設", command(AppsCommand::Reset)));
        self.open_menu_at(entries, on_screen.to_i32_round());
        true
    }

    pub fn run_apps_command(&mut self, command: &AppsCommand) {
        if let AppsCommand::Remove(id) = command {
            let desktop_id = crate::config::quote(&format!("{id}.desktop"));
            crate::config::spawn(&format!("nekoland-store --remove {desktop_id}"));
            return;
        }
        let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) else {
            return;
        };
        match command {
            AppsCommand::Edit => {
                apps.editing = match apps.editing {
                    Some(_) => None,
                    None => Some(Instant::now()),
                }
            }
            AppsCommand::Reset => apps.reset(),
            AppsCommand::Remove(_) => {}
        }
    }

    /// While an application is dragged, the Dock makes room for it as for its own icons.
    pub(super) fn offer_to_dock(&mut self, id: String) {
        self.dock.incoming = Some((id, self.dock.incoming.take().and_then(|(_, slot)| slot)));
    }

    /// An application let go over the Dock is kept there, where the Dock made room for it;
    /// one kept already moves there. Returns whether it was over the Dock.
    pub(super) fn drop_on_dock(&mut self, id: String, pos: Point<f64, Logical>) -> bool {
        let slot = self.dock.incoming.take().and_then(|(_, slot)| slot);
        if !self.dock_covers(pos) {
            return false;
        }
        self.config.dock.retain(|kept| !kept.eq_ignore_ascii_case(&id));
        let at = slot.unwrap_or(self.config.dock.len()).min(self.config.dock.len());
        self.config.dock.insert(at, id);
        config::save_dock(&self.config.dock);
        true
    }

    /// The pointer moved: a press far enough becomes a drag, and a dragged icon is aimed
    /// where the pointer is.
    pub fn apps_motion(&mut self, pos: Point<f64, Logical>) {
        if self.apps_style().is_some_and(AppsView::is_list) {
            return self.list_motion(pos);
        }
        let pos = self.apps_within(pos);
        let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) else {
            return;
        };
        let Some(layout) = apps.layout else {
            return;
        };
        if let Some((pressed, start)) = apps.press {
            if (pos.x - start.x).hypot(pos.y - start.y) > DRAG_THRESHOLD {
                let held = match pressed {
                    // Dragging rearranges the whole grid only; among matches it starts.
                    Pressed::Cell(index) => match apps.cells().get(index) {
                        Some(Cell::Entry(entry)) => Some((*entry, Source::Grid)),
                        _ => None,
                    },
                    Pressed::FolderCell(index) => apps.open.as_ref().and_then(|open| {
                        let app = *apps.folders[open.folder].apps.get(index)?;
                        Some((Entry::App(app), Source::Folder(open.folder)))
                    }),
                    // The long page's are handled by its own motion.
                    Pressed::App(_) => None,
                };
                if let Some((entry, from)) = held {
                    apps.gap = match from {
                        Source::Grid => apps.entries.iter().position(|other| *other == entry),
                        Source::Folder(_) => None,
                    };
                    // It comes to the pointer from where its icon was.
                    let was = match pressed {
                        Pressed::Cell(index) => Some(apps.icon_middle(&layout, index)),
                        Pressed::FolderCell(index) => apps.folder_layout(&layout).map(|place| {
                            let icon = icon_rect(place.grid, place.pitch, place.columns, index % place.per_page()).to_f64();
                            icon.loc + Point::from((icon.size.w / 2.0, icon.size.h / 2.0))
                        }),
                        Pressed::App(_) => None,
                    };
                    apps.held = Some(Held::new(entry, from, was.unwrap_or(pos)));
                }
                apps.press = None;
            }
        }
        let Some(held) = &apps.held else {
            return;
        };
        let (entry, from) = (held.entry, held.from);
        if let Entry::App(app) = entry {
            let id = apps.apps[app].id.clone();
            self.offer_to_dock(id);
        }
        let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) else {
            return;
        };
        // Inside the open folder, it moves among the folder's; out of it, the folder closes
        // and it goes back to the grid.
        if let Some(place) = apps.folder_layout(&layout) {
            if place.panel.to_f64().contains(pos) && matches!(from, Source::Folder(_)) {
                let (count, page) = (apps.open.as_ref())
                    .map_or((0, 0), |open| (apps.folders[open.folder].apps.len(), open.page));
                apps.target = place.cell_at(page, pos).map_or(Target::Nowhere, |cell| {
                    Target::InFolder(cell.min(count.saturating_sub(1)))
                });
                return;
            }
            apps.close_folder();
        }
        if !apps.query.is_empty() {
            apps.target = Target::Nowhere;
            return;
        }
        let remaining = apps.remaining().len();
        let Some((cell, distance)) = layout.cell_at(pos) else {
            apps.target = Target::Nowhere;
            return;
        };
        let shown = apps.page * layout.per_page() + cell;
        // Past the room kept, the places shown are one further than among the entries.
        let at = match apps.gap {
            Some(gap) if shown > gap => shown - 1,
            _ => shown,
        };
        apps.target =
            if apps.gap != Some(shown) && distance < ONTO && at < remaining && matches!(entry, Entry::App(_))
            {
                // The room stays where it was, so nothing moves under the pointer.
                Target::Onto(at)
            } else {
                let at = at.min(remaining);
                apps.gap = Some(at);
                Target::Between(at)
            };
    }

    /// A button came up: a press let go where it went down starts the application or
    /// opens the folder; a dragged one goes where it is aimed, or starts on a desktop it
    /// was dropped on, or is kept in the Dock.
    pub fn apps_release(&mut self, pos: Point<f64, Logical>) {
        if self.apps_style().is_some_and(AppsView::is_list) {
            return self.list_release(pos);
        }
        let (on_screen, pos) = (pos, self.apps_within(pos));
        let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) else {
            return;
        };
        if let Some((pressed, _)) = apps.press.take() {
            let editing = apps.editing.is_some();
            match pressed {
                Pressed::Cell(index) => {
                    let here = apps.layout.and_then(|layout| {
                        layout
                            .cell_at(pos)
                            .map(|(cell, _)| apps.page * layout.per_page() + cell)
                    });
                    match apps.cells().get(index).copied().filter(|_| here == Some(index)) {
                        Some(Cell::Entry(Entry::App(_))) if editing => {}
                        Some(Cell::Entry(Entry::App(app))) => self.start_grid_app(app, None),
                        Some(Cell::Entry(Entry::Folder(folder))) => {
                            apps.open = Some(OpenFolder::new(folder));
                        }
                        _ => {}
                    }
                }
                Pressed::FolderCell(index) => {
                    let app = apps
                        .open
                        .as_ref()
                        .and_then(|open| apps.folders[open.folder].apps.get(index).copied());
                    if let Some(app) = app.filter(|_| !editing) {
                        self.start_grid_app(app, None);
                    }
                }
                Pressed::App(app) => self.start_grid_app(app, None),
            }
            return;
        }
        let Some(held) = apps.held.take() else {
            return;
        };
        apps.edge = None;
        apps.gap = None;
        if let Entry::App(app) = held.entry {
            let id = apps.apps[app].id.clone();
            if self.drop_on_dock(id, on_screen) {
                return;
            }
            match self.overview_bar_action(on_screen) {
                Some(BarAction::Switch(desktop) | BarAction::Rename(desktop)) => return self.start_grid_app(app, Some(desktop)),
                Some(BarAction::Add) => {
                    let desktop = self.workspaces.count();
                    self.add_workspace();
                    return self.start_grid_app(app, Some(desktop));
                }
                None => {}
            }
        }
        let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) else {
            return;
        };
        let (entry, let_go) = (held.entry, held.at);
        apps.drop_held(&held);
        apps.target = Target::Nowhere;
        apps.gap = None;
        apps.land(entry, let_go);
    }

    /// Starts an application of the grid, on `desktop` if one is given, and leaves.
    pub(super) fn start_grid_app(&mut self, index: usize, desktop: Option<usize>) {
        let Some(apps) = self.overview.as_ref().and_then(|overview| overview.apps.as_ref()) else {
            return;
        };
        let Some(app) = apps.apps.get(index) else {
            return;
        };
        let id = app.id.clone();
        if let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) {
            apps.recent.retain(|recent| *recent != id);
            apps.recent.insert(0, id.clone());
            apps.recent.truncate(list::RECENT);
            apps.save();
        }
        if let Some(desktop) = desktop {
            self.switch_workspace(desktop);
        }
        crate::config::launch(&format!("{id}.desktop"), Vec::new());
        self.dock_launching(&id);
        // From an open folder, the folder shuts first, and the view leaves after it.
        let apps = self.overview.as_mut().and_then(|overview| overview.apps.as_mut());
        match apps.filter(|apps| apps.open.is_some() && self.config.animations) {
            Some(apps) => {
                apps.close_folder();
                apps.leaving = true;
            }
            None => self.close_overview(None),
        }
    }

    /// A key in the view: typing narrows it down, or names the folder being renamed;
    /// Return starts the first match; the arrows turn the pages; Escape stops renaming,
    /// closes the folder, clears what was typed, or leaves. Returns whether it was taken.
    pub fn apps_key(&mut self, sym: smithay::input::keyboard::Keysym, typed: Option<char>) -> bool {
        use smithay::input::keyboard::Keysym;
        if self.apps_style().is_some_and(AppsView::is_list) {
            return self.list_key(sym, typed);
        }
        let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) else {
            return false;
        };
        if let Some(open) = apps.open.as_mut() {
            let folder = open.folder;
            if open.renaming {
                let name = &mut apps.folders[folder].name;
                match (sym, typed) {
                    (Keysym::Return | Keysym::KP_Enter | Keysym::Escape, _) => {
                        open.renaming = false;
                        apps.save();
                    }
                    (Keysym::BackSpace, _) => {
                        name.pop();
                    }
                    (_, Some(character)) if !character.is_control() => name.push(character),
                    _ => return false,
                }
                return true;
            }
            if sym == Keysym::Escape {
                apps.close_folder();
                return true;
            }
            apps.close_folder();
        }
        let pages = apps.layout.map_or(1, |layout| apps.pages(&layout));
        match sym {
            Keysym::Escape if apps.editing.is_some() => apps.editing = None,
            Keysym::Escape if !apps.query.is_empty() => {
                apps.query.clear();
                apps.page = 0;
            }
            Keysym::Escape => self.close_overview(None),
            Keysym::BackSpace => {
                apps.query.pop();
                apps.page = 0;
            }
            Keysym::Return | Keysym::KP_Enter => {
                let cells = apps.cells();
                let first = apps.hovered.unwrap_or(0);
                match cells.get(first) {
                    Some(Cell::Entry(Entry::App(app))) => {
                        let app = *app;
                        self.start_grid_app(app, None);
                    }
                    _ => return false,
                }
            }
            Keysym::Left | Keysym::Page_Up => apps.page = apps.page.saturating_sub(1),
            Keysym::Right | Keysym::Page_Down => apps.page = (apps.page + 1).min(pages - 1),
            _ => match typed {
                Some(character) if !character.is_control() => {
                    apps.query.push(character);
                    apps.page = 0;
                }
                _ => return false,
            },
        }
        true
    }

    /// The wheel turns the pages. Returns whether it was taken.
    pub fn apps_scroll(&mut self, amount: f64) -> bool {
        if self.apps_style().is_some_and(AppsView::is_list) {
            return self.list_scroll(amount);
        }
        let Some(apps) = self.overview.as_mut().and_then(|overview| overview.apps.as_mut()) else {
            return false;
        };
        apps.scrolled += amount;
        if apps.scrolled.abs() >= PAGE_SCROLL {
            let on = apps.scrolled > 0.0;
            apps.scrolled = 0.0;
            // The open folder's pages, which it keeps within what it holds, or the grid's.
            if let Some(open) = apps.open.as_mut() {
                open.page = if on { open.page + 1 } else { open.page.saturating_sub(1) };
                return true;
            }
            let pages = apps.layout.map_or(1, |layout| apps.pages(&layout));
            apps.page = if on { (apps.page + 1).min(pages - 1) } else { apps.page.saturating_sub(1) };
        }
        true
    }
}
