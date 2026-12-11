//! The desktop under the pointer: pressing its icons, dragging them about and out, and what is
//! dropped on it.

use super::*;

impl Nekoland {
    /// A press anywhere ends typing a name, and, off the desktop's items and the panel,
    /// Quick Look.
    pub fn desktop_pointer_pressed(&mut self, pos: Point<f64, Logical>) {
        self.end_rename();
        let on_panel = self
            .quick_look_area()
            .is_some_and(|area| area.to_f64().contains(pos));
        let on_item = self.space.element_under(pos).is_none() && self.desktop_item_at(pos).is_some();
        if !on_panel && !on_item {
            self.desktop.looking = false;
        }
    }

    /// The item under `pos` while nothing goes on there: no window, menu bar panel, banner
    /// or Dock over it, no press, box or drag, no name being typed and no Quick Look.
    pub(crate) fn desktop_resting_item(&self, pos: Point<f64, Logical>) -> Option<Item> {
        let desktop = &self.desktop;
        let busy = desktop.press.is_some()
            || desktop.band.is_some()
            || desktop.drag_picture.is_some()
            || desktop.renaming.is_some()
            || desktop.looking;
        if busy
            || self.space.element_under(pos).is_some()
            || self.menu_bar_covers(pos)
            || self.notice_covers(pos)
            || self.dock_covers(pos)
        {
            return None;
        }
        self.desktop_item_at(pos)
    }

    pub(super) fn desktop_item_at(&self, pos: Point<f64, Logical>) -> Option<Item> {
        let pos = pos.to_i32_round();
        self.desktop
            .items
            .iter()
            .find(|(_, rect)| rect.contains(pos))
            .map(|(item, _)| item.clone())
    }

    pub(crate) fn modifiers(&self) -> ModifiersState {
        self.seat
            .get_keyboard()
            .map(|keyboard| keyboard.modifier_state())
            .unwrap_or_default()
    }

    /// A press on the desktop, where no window is: an item is chosen, opened on the second
    /// click, or given its menu; the desktop itself gets its own menu, or starts a box.
    /// Returns whether the desktop takes the keyboard: whenever it shows items or a menu.
    pub fn desktop_press(&mut self, pos: Point<f64, Logical>, right: bool, serial: Serial) -> bool {
        if !right && self.quick_look_area().is_some_and(|area| area.to_f64().contains(pos)) {
            self.desktop.look_press = Some((pos, serial));
            return true;
        }
        let item = self.desktop_item_at(pos);
        let modifiers = self.modifiers();
        let adding = (modifiers.shift || modifiers.ctrl) && !right;
        let selected = &mut self.desktop.selected;
        match &item {
            Some(item) if adding => match selected.iter().position(|path| *path == item.path) {
                Some(at) => {
                    selected.remove(at);
                }
                None => selected.push(item.path.clone()),
            },
            // Pressing on what is already chosen keeps the rest chosen with it, to drag.
            Some(item) if !selected.contains(&item.path) => *selected = vec![item.path.clone()],
            None if !adding => selected.clear(),
            Some(_) | None => {}
        }
        if right {
            let entries = match &item {
                Some(_) => self.item_menu(),
                None => self.desktop_menu(),
            };
            self.open_menu_at(entries, pos.to_i32_round());
            return true;
        }
        self.desktop.press = Some(Press {
            from: pos,
            item: item.as_ref().map(|item| item.path.clone()),
            serial,
            kept: if adding {
                self.desktop.selected.clone()
            } else {
                Vec::new()
            },
        });
        let Some(item) = item else {
            self.desktop.last_click = None;
            // The desktop takes the keyboard as the Mac's Finder does, for pasting there.
            return !self.desktop.items.is_empty();
        };
        let twice = self
            .desktop
            .last_click
            .take()
            .is_some_and(|(path, at)| path == item.path && at.elapsed() < DOUBLE_CLICK);
        if twice && !adding {
            self.run_desktop_command(DesktopCommand::Open(self.desktop.selected.clone()));
        } else {
            self.desktop.last_click = Some((item.path, Instant::now()));
        }
        true
    }

    /// The pointer moved: a press far enough on an item drags what is chosen, and on the
    /// desktop draws a box choosing what it touches.
    pub fn desktop_motion(&mut self, pos: Point<f64, Logical>) {
        self.desktop.pointer = pos;
        if self.dock_files_dragged_now() {
            self.desktop.drop_target = self.desktop_folder_at(pos).map(|folder| folder.path);
        }
        if let Some((from, serial)) = self.desktop.look_press {
            let moved = pos - from;
            if moved.x.hypot(moved.y) >= DRAG_DISTANCE {
                self.desktop.look_press = None;
                self.drag_out_of_quick_look(from, serial);
            }
            return;
        }
        let Some(press) = &self.desktop.press else {
            return;
        };
        let moved = pos - press.from;
        if moved.x.hypot(moved.y) < DRAG_DISTANCE && self.desktop.band.is_none() {
            return;
        }
        if press.item.is_some() {
            let press = self.desktop.press.take().expect("a press");
            self.start_desktop_drag(press);
            return;
        }
        let rect = band(press.from, pos);
        let mut selected = press.kept.clone();
        for (item, cell) in &self.desktop.items {
            if body(*cell).overlaps(rect) && !selected.contains(&item.path) {
                selected.push(item.path.clone());
            }
        }
        self.desktop.selected = selected;
        self.desktop.band = draw_band(rect.size).map(|picture| (rect, picture));
    }

    pub fn desktop_release(&mut self) {
        self.desktop.band = None;
        self.desktop.look_press = None;
        let Some(press) = self.desktop.press.take() else {
            return;
        };
        // A click on one of several chosen, not dragged, chooses it alone.
        let modifiers = self.modifiers();
        if let Some(path) = press.item.filter(|_| !(modifiers.shift || modifiers.ctrl)) {
            self.desktop.selected = vec![path];
        }
    }

    /// Drags what is chosen as files, for a window, the Dock or a folder on the desktop to
    /// take where it is dropped.
    pub(super) fn start_desktop_drag(&mut self, press: Press) {
        let Some(path) = press.item else {
            return;
        };
        let Some((item, cell)) = self.desktop.items.iter().find(|(item, _)| item.path == path) else {
            return;
        };
        let paths = self.desktop.selected.clone();
        let icon_at = cell.loc + Point::from(((CELL_WIDTH - ICON) / 2, ICON_TOP));
        let icon = self.desktop.icons.iter().find(|(known, _)| known == item);
        let picture = icon
            .and_then(|(_, icon)| draw_dragged(icon, paths.len()))
            .map(|picture| (picture, icon_at - press.from.to_i32_round()));
        self.start_file_drag(paths, picture, press.from, press.serial, false);
        self.desktop.drag_from = Some(press.from);
    }

    /// What Quick Look shows dragged out of its panel, as a file, as on the Mac.
    pub(super) fn drag_out_of_quick_look(&mut self, from: Point<f64, Logical>, serial: Serial) {
        let Some(((path, ..), _)) = &self.desktop.quick_look else {
            return;
        };
        let path = path.clone();
        let picture = (self.desktop.icons.iter())
            .find(|(item, _)| item.path == path)
            .and_then(|(_, icon)| dragged_alone(icon, Point::default()));
        self.start_file_drag(vec![path], picture, from, serial, false);
    }

    /// A file found by the launcher, pressed and moved there: dragged out of it as Spotlight's
    /// are, and copied wherever it is let go of. Only while the launcher holds the left button
    /// down, so that nothing else can start a drag of files.
    pub(crate) fn drag_out_of_launcher(&mut self, paths: Vec<PathBuf>) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let held = pointer.grab_start_data().is_some_and(|start| {
            start.button == BUTTON_LEFT
                && start.focus.as_ref().is_some_and(|(surface, _)| {
                    self.window_for_surface(surface)
                        .is_some_and(|window| crate::windows::app_id(&window) == crate::windows::LAUNCHER_APP_ID)
                })
        });
        let paths: Vec<PathBuf> = paths.into_iter().filter(|path| path.is_absolute() && path.exists()).collect();
        if !held || paths.is_empty() {
            return;
        }
        let from = pointer.current_location();
        let picture = stacks::icon_names_now(&paths[0])
            .iter()
            .find_map(|name| text::named_icon(name, "", ICON, (1.0, 1.0, 1.0)))
            .and_then(|icon| draw_dragged(&icon, paths.len()))
            .map(|picture| (picture, Point::from((-ICON / 2, -ICON / 2))));
        self.start_file_drag(paths, picture, from, smithay::utils::SERIAL_COUNTER.next_serial(), true);
        // The launcher is for the moment it was asked for, and goes as the drag starts.
        self.close_launcher_unless(None);
    }

    /// Drags `paths` as files from `from`, with `picture` under the pointer, for a window,
    /// the Dock or the desktop to take where they are let go of; only copied, when `copy`.
    pub(crate) fn start_file_drag(
        &mut self,
        paths: Vec<PathBuf>,
        picture: Option<(Picture, Point<i32, Logical>)>,
        from: Point<f64, Logical>,
        serial: Serial,
        copy: bool,
    ) {
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        let start = GrabStartData {
            focus: None,
            button: BUTTON_LEFT,
            location: from,
        };
        self.desktop.dragged.clone_from(&paths);
        self.desktop.drag_from = None;
        self.desktop.drag_start = from;
        self.desktop.flying_back = None;
        self.desktop.sinking = None;
        self.desktop.drag_picture = picture.map(|(picture, offset)| (Dragged::Drawn(picture), offset));
        self.desktop.dragging = true;
        self.dock_files_dragged(paths.clone());
        self.dock_copy_only(copy);
        let grab = DnDGrab::new_pointer(&self.display_handle, start, DesktopDrag(paths, copy), self.seat.clone());
        pointer.set_grab(self, grab, serial, Focus::Clear);
    }

    /// Where the pointer last moved to, dragging or not.
    pub(crate) fn desktop_pointer(&self) -> Point<f64, Logical> {
        self.desktop.pointer
    }

    pub fn desktop_dragging(&self) -> bool {
        self.desktop.dragging
    }

    /// A drag of files ended, Nekoland's or a program's, taken by a window or not.
    pub fn desktop_drag_ended(&mut self) {
        self.desktop.dragging = false;
        self.desktop.dragged.clear();
        self.desktop.drag_from = None;
        self.desktop.drag_picture = None;
        self.desktop.drop_target = None;
        self.dock_drag_ended();
    }

    /// A program started a drag at `from`, offering `mimes`.
    pub fn desktop_drag_started_at(&mut self, from: Point<f64, Logical>, mimes: &[String]) {
        self.desktop.drag_start = from;
        self.desktop.vanishes = mimes.iter().any(|mime| mime == VANISHES);
        self.desktop.flying_back = None;
        self.desktop.sinking = None;
    }

    /// A program's drag ended, its icon as it was: shown going into what takes it, or back;
    /// what comes off where nothing takes it goes where it was let go.
    pub fn desktop_program_dropped(&mut self, picture: Option<(Dragged, Point<i32, Logical>)>, validated: bool) {
        self.desktop.drag_picture = picture;
        if !validated && self.desktop.vanishes {
            self.sink();
        }
    }

    /// No window took what Nekoland dragged: on the Dock, it goes where the Dock puts
    /// files; on the desktop, where `drop_files_on_desktop` puts them.
    pub fn desktop_dropped_here(&mut self) {
        let paths = self.desktop.dragged.clone();
        self.files_dropped_here(&paths);
    }

    /// No window took `paths`: they go into the Dock or onto the desktop, shown sinking into
    /// a folder, the Trash or an application; what nothing takes goes back.
    pub(crate) fn files_dropped_here(&mut self, paths: &[PathBuf]) {
        let pos = self.desktop.pointer;
        let paths = paths.to_vec();
        if paths.is_empty() {
            self.fly_back();
            return;
        }
        let on_folder = self.space.element_under(pos).is_none() && self.desktop_folder_at(pos).is_some();
        if self.drop_files_on_dock(pos, &paths) {
            self.sink();
        } else if self.drop_files_on_desktop(pos, &paths) {
            // Put about the desktop, they are already where they were let go of.
            if on_folder {
                self.sink();
            }
        } else {
            self.fly_back();
        }
    }

    /// What a folder, the Trash or an application took shrinks into it, as on the Mac.
    pub(super) fn sink(&mut self) {
        let Some((picture, offset)) = self.desktop.drag_picture.take() else {
            return;
        };
        if self.config.animations {
            self.desktop.sinking = Some((picture, self.desktop.pointer, offset, Instant::now()));
        }
    }

    /// What nothing took goes back where it was taken from, as on the Mac.
    pub(super) fn fly_back(&mut self) {
        let Some((picture, offset)) = self.desktop.drag_picture.take() else {
            return;
        };
        if !self.config.animations {
            return;
        }
        let offset = offset.to_f64();
        let (from, to) = (self.desktop.pointer + offset, self.desktop.drag_start + offset);
        self.desktop.flying_back = Some((picture, from, to, Instant::now()));
    }

    /// Files let go of on the desktop, as on the Mac's: on a folder there, into it; dragged
    /// about the desktop, where they were let go of if it keeps them where they are put;
    /// from anywhere else, into the Desktop folder. Returns whether they went anywhere.
    pub(crate) fn drop_files_on_desktop(&mut self, pos: Point<f64, Logical>, paths: &[PathBuf]) -> bool {
        if self.space.element_under(pos).is_some()
            || self.dock_covers(pos)
            || self.overview.is_some()
            || pos.y < f64::from(MENU_BAR_HEIGHT)
        {
            return false;
        }
        let copy = self.copying();
        if let Some(folder) = self.desktop_folder_at(pos) {
            drop_into(paths, &folder.path, copy);
        } else if let Some(from) = self.desktop.drag_from.filter(|_| self.config.desktop_free) {
            self.place_dragged((pos - from).to_i32_round());
        } else if let Some(folder) = desktop_folder() {
            // Already there, they only go back to their places.
            if !copy && paths.iter().all(|path| path.parent() == Some(folder.as_path())) {
                return false;
            }
            drop_into(paths, &folder, copy);
        } else {
            return false;
        }
        true
    }

    /// What was dragged stays as far from where it was as it was dragged, in the cells
    /// nearest, unless one of them is taken or off the desktop.
    pub(super) fn place_dragged(&mut self, by: Point<i32, Logical>) {
        let size = self.output_size();
        let [columns, rows] = grid(size);
        let desktop = &mut self.desktop;
        let dragged = |item: &Item| desktop.dragged.contains(&item.path);
        let moved: Vec<(String, [i32; 2])> = desktop
            .items
            .iter()
            .filter(|(item, _)| dragged(item))
            .map(|(item, rect)| (item.name.clone(), cell_of(rect.loc + by, size)))
            .collect();
        let others: Vec<[i32; 2]> = desktop
            .items
            .iter()
            .filter(|(item, _)| !dragged(item))
            .map(|(_, rect)| cell_of(rect.loc, size))
            .collect();
        let refused = moved.iter().any(|(_, cell @ [column, row])| {
            !(0..columns).contains(column) || !(0..rows).contains(row) || others.contains(cell)
        });
        if refused {
            return;
        }
        // Every item is kept where it is now, so that only what was dragged moves.
        let mut places: Places = desktop
            .items
            .iter()
            .map(|(item, rect)| (item.name.clone(), cell_of(rect.loc, size)))
            .collect();
        places.extend(moved);
        write_places(&places);
        desktop.places = Some(places);
        desktop.checked = None;
    }

    /// A folder on the desktop at `pos`, not under a window or the Dock, that what is
    /// dragged could go into.
    pub(super) fn desktop_folder_at(&self, pos: Point<f64, Logical>) -> Option<Item> {
        if self.space.element_under(pos).is_some() || self.dock_covers(pos) {
            return None;
        }
        self.desktop_item_at(pos)
            .filter(|item| item.is_dir && !self.desktop.dragged.contains(&item.path))
    }
}
