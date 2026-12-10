//! Windows taken elsewhere: dragged and snapped, sent to another display, minimized and
//! brought back.

use super::*;

impl Nekoland {
    /// Where the button held on `window` went down, once the pointer has gone far enough
    /// from there to be dragging it rather than clicking.
    pub(super) fn drag_start_on(&self, window: &Window) -> Option<Point<f64, Logical>> {
        let pointer = self.seat.get_pointer()?;
        if !pointer.is_grabbed() {
            return None;
        }
        let start = pointer.grab_start_data()?;
        let (pressed_on, _) = start.focus.as_ref()?;
        if !pressed_on.id().same_client_as(&window.wl_surface()?.id()) {
            return None;
        }
        let moved = pointer.current_location() - start.location;
        (moved.x.hypot(moved.y) >= DRAG_START_DISTANCE).then_some(start.location)
    }

    /// Brings a window dragged out of a half, or out of the whole display, back to the size
    /// it had before, still under the pointer that started the drag at `grabbed`. Returns
    /// where it is now, if it changed.
    pub fn lift_dragged(&mut self, window: &Window, grabbed: Point<f64, Logical>) -> Option<Point<i32, Logical>> {
        if !data(window).snapped.get() {
            return None;
        }
        let frame = self.frame(window)?;
        let earlier = (*data(window).restore.borrow())?;
        self.snap.vacated = self.vacated_by(window);
        let lifted = Rectangle::new(arrange::lifted(frame, grabbed, earlier.size), earlier.size);
        self.put_window(window, lifted, &[]);
        // Kept as where it goes back to, since the client takes a while to draw it at that
        // size: snapped again before then, the window would remember the size of the half.
        *data(window).restore.borrow_mut() = Some(lifted);
        mark(window, None, false);
        Some(lifted.loc)
    }

    /// With `edge_tiling`, shows where a window being dragged goes if it is let go of with
    /// the pointer at `pos`.
    pub fn preview_snap(&mut self, window: &Window, pos: Point<f64, Logical>) {
        self.snap.target = self.snap_target(window, pos);
        let dark = self.menu_bar.dark;
        let Some(size) = self.snap.target.as_ref().map(|target| target.rect.size) else {
            return;
        };
        let drawn = self.snap.picture.as_ref();
        if drawn.is_some_and(|(drawn, was_dark, _)| *drawn == size && *was_dark == dark) {
            return;
        }
        // As round as the window will be there.
        self.snap.picture = crate::control::draw_panel(size.w, size.h, dark, crate::radius::WINDOW)
            .and_then(|(surface, cr)| {
                drop(cr);
                crate::text::picture(surface)
            })
            .map(|picture| (size, dark, picture));
    }

    pub(super) fn snap_target(&self, window: &Window, pos: Point<f64, Logical>) -> Option<SnapTarget> {
        // The launcher is dragged to where it opens next, never into a half.
        if !self.config.edge_tiling || app_id(window) == LAUNCHER_APP_ID {
            return None;
        }
        let output = self.output_at(pos)?;
        let display = self.space.output_geometry(&output)?;
        let command = arrange::snap_command(display.to_f64(), pos)?;
        let area = self.usable_area_on(&output)?;
        let rect = match arrange::arrangement(command)? {
            Arrangement::Part(part) => {
                arrange::part_rect(area, self.fit_part(&output, part, Some(window)), self.window_gap())
            }
            _ => area,
        };
        Some(SnapTarget {
            window: window.clone(),
            command,
            rect,
        })
    }

    /// Puts a dragged window where its preview showed, when it was let go of over one.
    pub fn drop_dragged(&mut self, window: &Window) {
        if app_id(window) == LAUNCHER_APP_ID {
            self.launcher_place = self.space.element_location(window);
        }
        let vacated = self.snap.vacated.take();
        if let Some(target) = self.snap.target.take().filter(|target| &target.window == window) {
            self.arrange_window(window, target.command, false);
        } else if let Some((output, part)) = vacated {
            self.offer_vacated(&output, part);
            self.snap_assist_without(window);
        }
    }

    pub fn minimize(&mut self, window: &Window) {
        let Some(location) = self.space.element_location(window) else {
            return;
        };
        self.dock_minimizing(window, Rectangle::new(location, window.geometry().size));
        // Out of the space, focus changes no longer reach it; it is let go of here, so being
        // activated again when restored sends the configure Chromium waits for to draw.
        if window.set_activated(false) {
            if let Some(toplevel) = window.toplevel() {
                toplevel.send_pending_configure();
            }
        }
        self.space.unmap_elem(window);
        self.minimized.push((window.clone(), location));
        self.focus_top_window();
        self.repick_pointer();
    }

    /// Brings a window back if it was minimized. Returns whether it was.
    pub fn unminimize(&mut self, window: &Window) -> bool {
        let Some(index) = self
            .minimized
            .iter()
            .position(|(minimized, _)| minimized == window)
        else {
            return false;
        };
        let (window, location) = self.minimized.remove(index);
        self.space.map_element(window.clone(), location, true);
        // Out of the Dock, the Dock draws it growing from its tile.
        if !self.dock_draws(&window) {
            self.motion_reappear(&window);
        }
        true
    }

    /// Moves a window to the nearest display that way of its own, at the same place on it,
    /// smaller where it does not fit; a maximized or fullscreen one fills the other display
    /// instead.
    pub(super) fn move_to_display(&mut self, window: &Window, (dx, dy): (i32, i32)) {
        let Some(from) = self.output_of(window) else {
            return;
        };
        let center = |output: &Output| self.space.output_geometry(output).map(|geometry| geometry.loc + geometry.size.downscale(2).to_point());
        let Some(here) = center(&from) else {
            return;
        };
        // Mostly that way: more along it than across it.
        let to = self
            .space
            .outputs()
            .filter(|output| **output != from)
            .filter_map(|output| Some((output, center(output)? - here)))
            .filter(|(_, d)| {
                (dx != 0 && d.x.signum() == dx && d.x.abs() >= d.y.abs())
                    || (dy != 0 && d.y.signum() == dy && d.y.abs() >= d.x.abs())
            })
            .min_by_key(|(_, d)| i64::from(d.x).pow(2) + i64::from(d.y).pow(2))
            .map(|(output, _)| output.clone());
        let Some(to) = to else {
            return;
        };
        let (Some(old), Some(new), Some(frame)) = (self.usable_area_on(&from), self.usable_area_on(&to), self.frame(window))
        else {
            return;
        };
        let shift = new.loc - old.loc;
        if let Some(restore) = data(window).restore.borrow_mut().as_mut() {
            restore.loc += shift;
        }
        if self.is_fullscreen(window) {
            if let Some(geometry) = self.space.output_geometry(&to) {
                self.put_window(window, geometry, &[ToplevelState::Fullscreen]);
            }
        } else if crate::menubar::is_maximized(window) {
            self.put_window(window, new, &[ToplevelState::Maximized]);
        } else {
            let size = Size::from((frame.size.w.min(new.size.w), frame.size.h.min(new.size.h)));
            let fraction = |at: i32, start: i32, room: i32| f64::from(at - start) / f64::from(room.max(1));
            let place = |at: i32, start: i32, room: i32, new_start: i32, new_room: i32, length: i32| {
                let along = (fraction(at, start, room) * f64::from(new_room)).round() as i32;
                (new_start + along).clamp(new_start, new_start + new_room - length)
            };
            let loc = Point::from((
                place(frame.loc.x, old.loc.x, old.size.w, new.loc.x, new.size.w, size.w),
                place(frame.loc.y, old.loc.y, old.size.h, new.loc.y, new.size.h, size.h),
            ));
            self.put_window(window, Rectangle::new(loc, size), &[]);
            mark(window, None, false);
        }
        self.focus_window(window);
    }

    /// Does what Win+arrow `direction` does on Windows to the window in front; see
    /// `arrange::snap_key`.
    pub fn snap_by_key(&mut self, direction: Direction) {
        let Some(window) = self.focused_window().filter(is_managed) else {
            return;
        };
        if self.is_fullscreen(&window) {
            return;
        }
        // As last asked, not as last drawn, for keys pressed quickly one after another.
        let maximized = match window.underlying_surface() {
            WindowSurface::Wayland(toplevel) => {
                toplevel.with_pending_state(|state| state.states.contains(ToplevelState::Maximized))
            }
            WindowSurface::X11(surface) => surface.is_maximized(),
        };
        let placed = if maximized {
            Placed::Maximized
        } else {
            self.arranged_part(&window).map_or(Placed::Free, Placed::Part)
        };
        match arrange::snap_key(placed, direction) {
            Snap::Put(command) => {
                self.arrange_window(&window, command, false);
            }
            Snap::Beside(command) => {
                let way = if direction == Direction::Left { -1 } else { 1 };
                self.move_to_display(&window, (way, 0));
                self.arrange_window(&window, command, false);
            }
            Snap::Maximize => self.maximize(&window),
            Snap::Restore => self.restore(&window),
            Snap::Minimize => self.minimize(&window),
            Snap::Nothing => {}
        }
    }

    /// Minimizes every window on the desktop but the one in front, as Win+Home does on
    /// Windows; given again, brings them back.
    pub fn minimize_others(&mut self) {
        let focused = self.focused_window();
        let hidden = std::mem::take(&mut self.others_minimized);
        let back = hidden.into_iter().filter(|window| self.unminimize(window)).count();
        if back == 0 {
            self.others_minimized = self
                .space
                .elements()
                .filter(|window| is_managed(window) && Some(*window) != focused.as_ref())
                .cloned()
                .collect();
            for window in self.others_minimized.clone() {
                self.minimize(&window);
            }
        }
        // Brought back, they come up above it; it stays in front.
        if let Some(focused) = focused {
            self.focus_window(&focused);
        }
    }

    /// Minimizes every window on the desktop, as Win+M does on Windows.
    pub fn minimize_all(&mut self) {
        let shown: Vec<Window> = self.space.elements().filter(|window| is_managed(window)).cloned().collect();
        for window in &shown {
            self.minimize(window);
        }
        self.desktop_shown.extend(shown);
    }

    /// Brings back the windows Show Desktop or Win+M put away that are still in the Dock, as
    /// Win+Shift+M does on Windows. Returns whether there were any.
    pub fn restore_minimized(&mut self) -> bool {
        let hidden = std::mem::take(&mut self.desktop_shown);
        let back: Vec<Window> = hidden.into_iter().filter(|window| self.unminimize(window)).collect();
        if let Some(top) = back.last() {
            self.focus_window(top);
        }
        !back.is_empty()
    }

    /// Minimizes every window on the desktop, as Super+D does on Windows; given again, it
    /// brings back the ones it put away that are still in the Dock.
    pub fn toggle_show_desktop(&mut self) {
        if !self.restore_minimized() {
            self.minimize_all();
        }
    }
}
