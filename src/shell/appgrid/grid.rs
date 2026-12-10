//! What the grid holds and where: its cells, pages and folders, what is held over it, and
//! how it is kept.

use super::*;

impl AppGrid {
    pub fn style(&self) -> AppsView {
        self.style
    }

    /// How long the view has been coming in, once its first page is there to come in with.
    pub fn shown_for(&self) -> Option<std::time::Duration> {
        self.arrived.then(|| self.opened.elapsed())
    }

    pub(super) fn new(query: &str, style: AppsView) -> Self {
        let listed = LISTED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        let apps = listed.unwrap_or_else(installed);
        let kept: Arrangement = config::config_file(ARRANGEMENT)
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| {
                toml::from_str(&text)
                    .inspect_err(|err| tracing::warn!("{ARRANGEMENT}: {err}"))
                    .ok()
            })
            .unwrap_or_default();
        let ids: Vec<String> = apps.iter().map(|app| app.id.clone()).collect();
        let (entries, folders) = arrange(&ids, &kept);
        Self {
            style,
            recent: kept.recent,
            scroll: 0.0,
            category: 0,
            focus: None,
            list_picture: None,
            list_drawn: None,
            sidebar_picture: None,
            apps,
            entries,
            folders,
            query: query.to_string(),
            preedit: String::new(),
            candidates: None,
            candidates_picture: None,
            ime_focused: false,
            page: 0,
            shown: 0.0,
            turning: 0.0,
            cells: Vec::new(),
            glides: HashMap::new(),
            glided_for: query.to_string(),
            arrived: false,
            hovered: None,
            lifts: Lifts::default(),
            press: None,
            pressed: Instant::now(),
            editing: None,
            held: None,
            target: Target::Nowhere,
            gap: None,
            edge: None,
            open: None,
            closed: None,
            leaving: false,
            opened: Instant::now(),
            last_tick: Instant::now(),
            scrolled: 0.0,
            layout: None,
            dots: None,
            search: None,
            held_picture: None,
            tint: SolidColorBuffer::new((0, 0), TINT),
            ids: std::array::from_fn(|_| Id::new()),
        }
    }

    /// Writes the arrangement where it is kept.
    pub(super) fn save(&self) {
        let arrangement = Arrangement {
            order: self
                .entries
                .iter()
                .map(|entry| match entry {
                    Entry::App(app) => self.apps[*app].id.clone(),
                    Entry::Folder(folder) => format!("folder:{}", self.folders[*folder].id),
                })
                .collect(),
            folders: self
                .folders
                .iter()
                .filter(|folder| !folder.apps.is_empty())
                .map(|folder| SavedFolder {
                    id: folder.id.clone(),
                    name: folder.name.clone(),
                    apps: folder.apps.iter().map(|&app| self.apps[app].id.clone()).collect(),
                })
                .collect(),
            recent: self.recent.clone(),
        };
        let Some(path) = config::config_file(ARRANGEMENT) else {
            return;
        };
        enqueue_arrangement_save(path, arrangement);
    }

    pub(super) fn matches(&self) -> Vec<usize> {
        let words: Vec<(&str, &str)> = self
            .apps
            .iter()
            .map(|app| (app.name.as_str(), app.words.as_str()))
            .collect();
        matching(&words, &self.query)
    }

    /// The entries as they stand, the one being dragged out of the grid left out.
    pub(super) fn remaining(&self) -> Vec<Entry> {
        match &self.held {
            Some(held) => self.without(held.entry, held.from),
            None => self.entries.clone(),
        }
    }

    /// The grid's entries without one being dragged out of it.
    pub(super) fn without(&self, entry: Entry, from: Source) -> Vec<Entry> {
        self.entries
            .iter()
            .copied()
            .filter(|other| !(from == Source::Grid && *other == entry))
            .collect()
    }

    /// What the pages show: what matches what was typed, or the arrangement with room
    /// kept where a dragged icon would go.
    pub(super) fn cells(&self) -> Vec<Cell> {
        if !self.query.is_empty() {
            return self
                .matches()
                .into_iter()
                .map(|app| Cell::Entry(Entry::App(app)))
                .collect();
        }
        let mut cells: Vec<Cell> = self.remaining().into_iter().map(Cell::Entry).collect();
        if let (Some(_), Some(at)) = (&self.held, self.gap) {
            cells.insert(at.min(cells.len()), Cell::Gap);
        }
        cells
    }

    /// What an entry's sprites are drawn from.
    pub(super) fn wanted(&self, entry: Entry) -> Wanted {
        match entry {
            Entry::App(app) => Wanted {
                name: self.apps[app].name.clone(),
                icons: vec![self.apps[app].icons.clone()],
                folder: false,
                icon_key: self.apps[app].icon_key.clone(),
            },
            Entry::Folder(folder) => {
                let folder = &self.folders[folder];
                let icons: Vec<Vec<String>> =
                    folder.apps.iter().take(9).map(|&app| self.apps[app].icons.clone()).collect();
                Wanted {
                    name: folder.name.clone(),
                    icon_key: tiles::icon_key(&icons, true),
                    icons,
                    folder: true,
                }
            }
        }
    }

    /// Where the pages' first place is on screen, turned as far as they are.
    pub(super) fn pages_origin(&self, layout: &Layout) -> Point<f64, Logical> {
        layout.grid.loc.to_f64() - Point::from((self.shown * f64::from(layout.stride), 0.0))
    }

    /// Where the middle of the icon in a place of the pages is on screen.
    pub(super) fn icon_middle(&self, layout: &Layout, index: usize) -> Point<f64, Logical> {
        self.pages_origin(layout)
            + tiles::place(index, layout.pitch, layout.columns, layout.per_page(), f64::from(layout.stride))
            + Point::from((f64::from(layout.pitch.w) / 2.0, f64::from(ICON_TOP + ICON / 2)))
    }

    /// The open folder's applications in their places, room kept where a dragged one
    /// would go.
    pub(super) fn folder_cells(&self) -> Vec<Cell> {
        let Some(open) = &self.open else {
            return Vec::new();
        };
        let mut shown: Vec<usize> = self.folders[open.folder].apps.clone();
        let mut gap = None;
        if let Some(held) = &self.held {
            if let (Entry::App(app), Source::Folder(_)) = (held.entry, held.from) {
                shown.retain(|&other| other != app);
                if let Target::InFolder(at) = self.target {
                    gap = Some(at.min(shown.len()));
                }
            }
        }
        let mut cells: Vec<Cell> = shown.into_iter().map(|app| Cell::Entry(Entry::App(app))).collect();
        if let Some(at) = gap {
            cells.insert(at, Cell::Gap);
        }
        cells
    }

    pub(super) fn pages(&self, layout: &Layout) -> usize {
        self.cells().len().div_ceil(layout.per_page()).max(1)
    }

    pub(super) fn fade(&self) -> f32 {
        fade_since(self.opened)
    }

    /// Fingers that held the view `arrived` of the way in, 0 to 1, let it go in: it goes on
    /// from there as from its own opening.
    pub fn go_on_from(&mut self, arrived: f64) {
        if self.arrived {
            let since = std::time::Duration::from_secs_f64(crate::motion::apps_time_at(arrived));
            let now = Instant::now();
            self.opened = now.checked_sub(since).unwrap_or(now);
        }
    }

    /// For how many seconds the icons have been shaking, while the grid is arranged.
    pub(super) fn shake(&self) -> Option<f64> {
        self.editing
            .filter(|_| self.query.is_empty())
            .map(|since| since.elapsed().as_secs_f64())
    }

    /// Puts every application back where it is with nothing arranged, out of its folder.
    pub(super) fn reset(&mut self) {
        let ids: Vec<String> = self.apps.iter().map(|app| app.id.clone()).collect();
        (self.entries, self.folders) = arrange(&ids, &Arrangement::default());
        self.open = None;
        self.page = 0;
        self.save();
    }

    /// Closes the open folder, which goes back into its icon.
    pub(super) fn close_folder(&mut self) {
        if let Some(open) = self.open.take() {
            self.closed = Some((open, Instant::now()));
        }
    }

    /// Whether no folder is open or still closing.
    pub(super) fn folder_gone(&self) -> bool {
        self.open.is_none()
            && (self.closed.as_ref())
                .is_none_or(|(open, closed)| crate::motion::folder_arrival(open.opened, Some(*closed)).is_none())
    }

    /// The folder to draw, open or on its way back in, and how far the pages have parted
    /// for it, 0 to 1.
    pub(super) fn folder_shown(&self, layout: &Layout) -> Option<(&OpenFolder, FolderPlace, f64)> {
        let (open, closed) = match (&self.open, &self.closed) {
            (Some(open), _) => (open, None),
            (None, Some((open, closed))) => (open, Some(*closed)),
            (None, None) => return None,
        };
        let out = crate::motion::folder_arrival(open.opened, closed)?;
        Some((open, self.folder_place(open.folder, layout)?, out))
    }

    /// Where the open folder is, and its grid of applications.
    pub(super) fn folder_layout(&self, layout: &Layout) -> Option<FolderPlace> {
        self.folder_place(self.open.as_ref()?.folder, layout)
    }

    pub(super) fn folder_place(&self, folder: usize, layout: &Layout) -> Option<FolderPlace> {
        let count = self.folders.get(folder)?.apps.len();
        // Under its icon on the page, or, with no icon there, as while searching, the top row.
        let index = (self.cells.iter())
            .position(|cell| matches!(cell, Cell::Entry(Entry::Folder(other)) if *other == folder))
            .filter(|_| self.query.is_empty());
        let row = index.map_or(0, |index| index % layout.per_page().max(1) / layout.columns.max(1));
        let notch = index.map(|index| self.icon_middle(layout, index).x.round() as i32);
        Some(FolderPlace::under(layout, row, count, notch))
    }

    /// The tint under it all, as large as the output, and the search field.
    pub(super) fn refresh_chrome(&mut self, layout: &Layout, output_size: Option<Size<i32, Logical>>) {
        if let Some(size) = output_size {
            self.tint.resize(size);
        }
        let typed = (self.query.clone(), self.preedit.clone());
        let stale = self
            .search
            .as_ref()
            .is_none_or(|(drawn, picture)| *drawn != typed || picture.size != layout.search.size);
        if stale {
            self.search = draw_search(&typed.0, &typed.1, layout.search.size).map(|picture| (typed, picture));
        }
        if self.candidates.as_ref() != self.candidates_picture.as_ref().map(|(drawn, _)| drawn) {
            self.candidates_picture = self
                .candidates
                .clone()
                .and_then(|candidates| Some((candidates.clone(), draw_candidates(&candidates)?)));
        }
    }

    /// Has an entry let go with the middle of its icon at `let_go` fly to its place from
    /// there, on the pages or in the open folder, shrinking back to its size as it goes.
    pub(super) fn land(&mut self, entry: Entry, let_go: Point<f64, Logical>) {
        let Some(layout) = self.layout else {
            return;
        };
        let middle = Point::from((f64::from(layout.pitch.w) / 2.0, f64::from(ICON_TOP + ICON / 2)));
        let held_size = f64::from(HELD_SIZE) / f64::from(ICON);
        let in_folder = (self.open.as_ref())
            .is_some_and(|open| self.folders[open.folder].apps.iter().any(|&app| Entry::App(app) == entry));
        if let (true, Some(place)) = (in_folder, self.folder_layout(&layout)) {
            if let Some(open) = self.open.as_mut() {
                let at = let_go - place.grid.loc.to_f64() - middle;
                open.glides.insert(entry, Glide::new(at, held_size));
            }
        } else if self.entries.contains(&entry) {
            let at = let_go - self.pages_origin(&layout) - middle;
            self.glides.insert(entry, Glide::new(at, held_size));
        }
    }

    /// Lets a dragged icon go where it is aimed, and keeps the new arrangement.
    pub(super) fn drop_held(&mut self, held: &Held) {
        let Held { entry, from, .. } = *held;
        if self.target == Target::Nowhere {
            return;
        }
        let Entry::App(app) = entry else {
            // A folder only moves among the others.
            if let Target::Between(at) = self.target {
                let mut entries = self.without(entry, from);
                entries.insert(at.min(entries.len()), entry);
                self.entries = entries;
                self.save();
            }
            return;
        };
        if let (Source::Folder(folder), Target::InFolder(at)) = (from, self.target) {
            let apps = &mut self.folders[folder].apps;
            apps.retain(|&other| other != app);
            apps.insert(at.min(apps.len()), app);
            self.save();
            return;
        }
        let mut entries = self.without(entry, from);
        if let Source::Folder(folder) = from {
            self.folders[folder].apps.retain(|&other| other != app);
        }
        match self.target {
            Target::Between(at) => entries.insert(at.min(entries.len()), entry),
            Target::Onto(at) => match entries.get(at).copied() {
                Some(Entry::Folder(folder)) => self.folders[folder].apps.push(app),
                Some(Entry::App(other)) => {
                    // One more name than there are folders: one of them is free.
                    let id = (0..=self.folders.len())
                        .map(|n| format!("folder-{n}"))
                        .find(|id| self.folders.iter().all(|folder| folder.id != *id))
                        .unwrap_or_default();
                    self.folders.push(Folder {
                        id,
                        name: self.apps[other].category.to_string(),
                        apps: vec![other, app],
                    });
                    entries[at] = Entry::Folder(self.folders.len() - 1);
                }
                None => entries.push(entry),
            },
            Target::InFolder(_) | Target::Nowhere => {}
        }
        // A folder its last application left goes too.
        entries
            .retain(|entry| !matches!(entry, Entry::Folder(folder) if self.folders[*folder].apps.is_empty()));
        self.entries = entries;
        self.save();
    }

    /// Turns the page toward the side of the grid a dragged icon has rested at long enough.
    pub(super) fn turn_at_edge(&mut self, layout: &Layout, pointer: Option<Point<f64, Logical>>, pages: usize, now: Instant) {
        if let (Some(_), Some(pos), None) = (&self.held, pointer, &self.open) {
            let grid = layout.grid.to_f64();
            let side = if pos.x < grid.loc.x + EDGE {
                Some(false)
            } else if pos.x > grid.loc.x + grid.size.w - EDGE {
                Some(true)
            } else {
                None
            };
            self.edge = match (side, self.edge) {
                (Some(side), Some((was, since))) if side == was => {
                    if since.elapsed().as_secs_f64() >= EDGE_TIME {
                        self.page = if side {
                            (self.page + 1).min(pages)
                        } else {
                            self.page.saturating_sub(1)
                        };
                        Some((side, now))
                    } else {
                        Some((was, since))
                    }
                }
                (Some(side), _) => Some((side, now)),
                (None, _) => None,
            };
        }
    }

    /// The sprites wanted for what is on the pages in sight, and for what is held.
    pub(super) fn wanted_near(&self, per_page: usize) -> Vec<Wanted> {
        let near = |index: usize| ((index / per_page.max(1)) as f64 - self.shown).abs() < 1.5;
        let mut wanted: Vec<Wanted> = (self.cells.iter().enumerate())
            .filter(|(index, _)| near(*index))
            .filter_map(|(_, cell)| match cell {
                Cell::Entry(entry) => Some(self.wanted(*entry)),
                Cell::Gap => None,
            })
            .collect();
        wanted.extend(self.held.as_ref().map(|held| self.wanted(held.entry)));
        wanted
    }
}
