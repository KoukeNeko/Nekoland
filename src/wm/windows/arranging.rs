//! Windows given a place: maximized, in a part of the display, fullscreen, and back to
//! where they were.

use super::*;

impl Nekoland {
    /// Puts a window in `rect`, which holds the title bar that goes over an X11 window, but
    /// not over one made fullscreen.
    pub(super) fn put_window(&mut self, window: &Window, rect: Rectangle<i32, Logical>, states: &[ToplevelState]) {
        let rect = if states.contains(&ToplevelState::Fullscreen) {
            rect
        } else {
            self.without_title(window, rect)
        };
        self.motion_morph(window, rect);
        match window.underlying_surface() {
            WindowSurface::Wayland(toplevel) => {
                toplevel.with_pending_state(|pending| {
                    for state in PLACEMENT_STATES {
                        pending.states.unset(state);
                    }
                    for state in states {
                        pending.states.set(*state);
                    }
                    pending.size = Some(rect.size);
                });
                toplevel.send_pending_configure();
            }
            WindowSurface::X11(surface) => {
                let _ = surface.set_maximized(states.contains(&ToplevelState::Maximized));
                let _ = surface.set_fullscreen(states.contains(&ToplevelState::Fullscreen));
                let _ = surface.configure(rect);
            }
        }
        self.space.map_element(window.clone(), rect.loc, true);
    }

    pub fn maximize(&mut self, window: &Window) {
        let area = self.output_of(window).and_then(|output| self.usable_area_on(&output));
        let Some(area) = area.filter(|_| !has_fixed_size(window)) else {
            return;
        };
        self.remember_place(window);
        self.put_window(window, area, &[ToplevelState::Maximized]);
        mark(window, None, true);
    }

    /// Where a window is and how large, its shadow left out: the size it was last asked to
    /// be, so that a command given again before it has been drawn at it goes on from there.
    pub(super) fn frame(&self, window: &Window) -> Option<Rectangle<i32, Logical>> {
        let asked = window
            .toplevel()
            .and_then(|toplevel| toplevel.with_pending_state(|pending| pending.size))
            .filter(|size| size.w > 0 && size.h > 0);
        let size = asked.unwrap_or_else(|| window.geometry().size);
        Some(self.with_title(window, Rectangle::new(self.space.element_location(window)?, size)))
    }

    /// The points left between windows put side by side, and around them.
    pub(super) fn window_gap(&self) -> i32 {
        i32::try_from(self.config.window_gap).unwrap_or(MAX_GAP).min(MAX_GAP)
    }

    /// Does to the active window what a window command names, as the launcher, the menu bar
    /// and the shortcuts give them; a half or a quarter given again in a row goes on to its
    /// next size. Returns whether `command` is one.
    pub fn window_command(&mut self, command: &str) -> bool {
        match self.focused_window().filter(is_managed) {
            Some(window) => self.arrange_window(&window, command, true),
            None => arrange::arrangement(command).is_some() || OTHER_COMMANDS.contains(&command),
        }
    }

    pub(super) fn arrange_window(&mut self, window: &Window, command: &str, cycle: bool) -> bool {
        match command {
            "restore" => self.restore(window),
            "minimize" => self.minimize(window),
            "restore-or-minimize" => {
                if data(window).restore.borrow().is_some() {
                    self.restore(window);
                } else {
                    self.minimize(window);
                }
            }
            "display-left" => self.move_to_display(window, (-1, 0)),
            "display-right" => self.move_to_display(window, (1, 0)),
            "display-up" => self.move_to_display(window, (0, -1)),
            "display-down" => self.move_to_display(window, (0, 1)),
            "move" | "resize" => {
                if let Some(start) = self.frame(window).filter(|_| command == "move" || !has_fixed_size(window)) {
                    self.keyboard_frame = Some(KeyboardFrame {
                        window: window.clone(),
                        resize: command == "resize",
                        start,
                    });
                }
            }
            "fullscreen" => self.toggle_fullscreen(window),
            "close" => crate::menubar::close(window),
            _ => {
                let Some(arrangement) = arrange::arrangement(command) else {
                    return false;
                };
                self.apply_arrangement(window, command, arrangement, cycle);
            }
        }
        true
    }

    pub(super) fn apply_arrangement(&mut self, window: &Window, command: &str, arrangement: Arrangement, cycle: bool) {
        let area = self.output_of(window).and_then(|output| self.usable_area_on(&output));
        let (Some(area), Some(frame)) = (area, self.frame(window)) else {
            return;
        };
        let inner = arrange::inset(area, self.window_gap());
        let resizes = !matches!(arrangement, Arrangement::Center | Arrangement::Move(_));
        if resizes && has_fixed_size(window) {
            return;
        }
        match arrangement {
            Arrangement::Maximize => self.maximize(window),
            Arrangement::Part(part) => {
                let step = if cycle { next_step(window, command, frame.loc) } else { 0 };
                let mut part = arrange::cycled(part, step);
                // First given, it fills what the windows already beside it leave.
                if step == 0 {
                    if let Some(output) = self.output_of(window) {
                        part = self.fit_part(&output, part, Some(window));
                    }
                }
                self.place_in_part(window, area, command, part, step);
                // Put in a half or a part of a layout, as Windows does, what is left of it
                // offers the other windows; not as the command goes on to the next size.
                if step == 0 {
                    self.offer_snap_assist(window, command, None);
                }
            }
            Arrangement::MaximizeHeight => self.reframe(window, arrange::full_height(inner, frame), true),
            Arrangement::Center => self.reframe(window, arrange::centered(inner, frame.size), false),
            Arrangement::Resize(by) => self.reframe(window, arrange::resized(inner, frame, by), false),
            Arrangement::Move(direction) => self.reframe(window, arrange::moved(inner, frame, direction), false),
        }
    }

    /// Puts a window in a part of `area`, remembering where it was to go back to when it is
    /// dragged out.
    pub(crate) fn place_in_part(
        &mut self,
        window: &Window,
        area: Rectangle<i32, Logical>,
        command: &str,
        part: Part,
        step: usize,
    ) {
        self.remember_place(window);
        self.put_in_part(window, area, command, part, step);
    }

    /// Puts a window in a part of `area`, as `command` at its `step` named it.
    pub(crate) fn put_in_part(
        &mut self,
        window: &Window,
        area: Rectangle<i32, Logical>,
        command: &str,
        part: Part,
        step: usize,
    ) {
        if has_fixed_size(window) {
            return;
        }
        let rect = arrange::part_rect(area, part, self.window_gap());
        // Without gaps, the sides it is against are tiled, which GTK draws square.
        let states = if self.window_gap() == 0 {
            tiled_states(area, rect)
        } else {
            Vec::new()
        };
        self.put_window(window, rect, &states);
        let arranged = Arranged {
            command: command.to_string(),
            step,
            at: rect.loc,
            part,
        };
        mark(window, Some(arranged), true);
    }

    /// Puts a window a command put in a part of the display back in that part, as the
    /// display now is.
    pub(super) fn rearrange(&mut self, window: &Window, area: Rectangle<i32, Logical>) {
        let Some((command, step, part)) = data(window)
            .arranged
            .borrow()
            .as_ref()
            .map(|arranged| (arranged.command.clone(), arranged.step, arranged.part))
        else {
            return;
        };
        self.put_in_part(window, area, &command, part, step);
    }

    /// A window resized by an edge from `was` to `now`, its own rectangles: one in a part
    /// stays in it, the part now what it covers, so that it is still snapped, as on Windows,
    /// and the next window snapped beside it meets it there.
    // shortcut: takes the size asked for as drawn; a program that draws another (a terminal's
    // whole cells) by its left or top edge comes out of its part. Read the commit if it matters.
    pub(crate) fn resized_in_part(
        &self,
        window: &Window,
        was: Rectangle<i32, Logical>,
        now: Rectangle<i32, Logical>,
    ) {
        let (was, now) = (self.with_title(window, was), self.with_title(window, now));
        let area = self.output_of(window).and_then(|output| self.usable_area_on(&output));
        let Some(area) = area else {
            return;
        };
        let gap = self.window_gap();
        if let Some(arranged) = data(window).arranged.borrow_mut().as_mut().filter(|arranged| arranged.at == was.loc) {
            arranged.at = now.loc;
            arranged.part = arrange::part_of(area, now, gap);
        }
    }

    /// The part of the usable area a window was put in, while it is still there.
    pub(crate) fn arranged_part(&self, window: &Window) -> Option<Part> {
        let at = self.frame(window)?.loc;
        data(window)
            .arranged
            .borrow()
            .as_ref()
            .filter(|arranged| arranged.at == at)
            .map(|arranged| arranged.part)
    }

    /// `part` of `output` fitted to the gap the windows put in parts of it leave, but
    /// `except`; see `arrange::fit_beside`.
    pub(crate) fn fit_part(&self, output: &Output, part: Part, except: Option<&Window>) -> Part {
        let others: Vec<Part> = self
            .space
            .elements()
            .filter(|other| Some(*other) != except && self.output_of(other).as_ref() == Some(output))
            .filter_map(|other| self.arranged_part(other))
            .collect();
        arrange::fit_beside(part, &others)
    }

    /// The points left between windows put side by side, and around them.
    pub(crate) fn gap_between_windows(&self) -> i32 {
        self.window_gap()
    }

    /// Puts a window somewhere a command worked out from where it was.
    pub(super) fn reframe(&mut self, window: &Window, rect: Rectangle<i32, Logical>, snapped: bool) {
        self.remember_place(window);
        self.put_window(window, rect, &[]);
        mark(window, None, snapped);
    }

    pub fn is_fullscreen(&self, window: &Window) -> bool {
        match window.underlying_surface() {
            WindowSurface::Wayland(toplevel) => committed_states(toplevel).contains(ToplevelState::Fullscreen),
            WindowSurface::X11(surface) => surface.is_fullscreen(),
        }
    }

    pub fn toggle_fullscreen(&mut self, window: &Window) {
        if self.is_fullscreen(window) {
            self.restore(window);
        } else {
            self.fullscreen(window);
        }
    }

    /// The window that covers the whole output, panels included: the topmost one, if it is fullscreen.
    pub fn fullscreen_window(&self) -> Option<Window> {
        // The system's alerts ask over a fullscreen window without ending it.
        let top = self
            .space
            .elements()
            .rev()
            .find(|window| !ALERT_APP_IDS.contains(&app_id(window).as_str()))?;
        self.is_fullscreen(top).then(|| top.clone())
    }

    pub fn fullscreen(&mut self, window: &Window) {
        let Some(geometry) = self
            .output_of(window)
            .and_then(|output| self.space.output_geometry(&output))
            .filter(|_| !has_fixed_size(window))
        else {
            return;
        };
        self.remember_place(window);
        self.put_window(window, geometry, &[ToplevelState::Fullscreen]);
    }

    /// Fits the windows to the display once its size, scale or rotation changed: those that
    /// filled it or a part of it fill it again, and the others, with the places they go back
    /// to, are moved and shrunk to lie inside it, so that none is left partly off screen.
    // shortcut: windows on the workspaces not shown are fitted only as they are put back.
    pub fn fit_windows_to_display(&mut self) {
        self.fit_lock_to_displays();
        let windows: Vec<Window> = self.space.elements().filter(|window| is_managed(window)).cloned().collect();
        for window in &windows {
            // One left on no output, its display unplugged, goes to the main one.
            let output = self.output_of(window);
            let display = output.as_ref().and_then(|output| self.space.output_geometry(output));
            let area = output.as_ref().and_then(|output| self.usable_area_on(output));
            let (Some(display), Some(area)) = (display, area) else {
                continue;
            };
            match placement_of(window) {
                Placement::Fullscreen => self.put_window(window, display, &[ToplevelState::Fullscreen]),
                Placement::Maximized => self.put_window(window, area, &[ToplevelState::Maximized]),
                Placement::Arranged => self.rearrange(window, area),
                Placement::Free => {
                    let Some(location) = self.space.element_location(window) else {
                        continue;
                    };
                    let rect = self.with_title(window, Rectangle::new(location, window.geometry().size));
                    let inside = keep_inside(rect, area);
                    if inside != rect {
                        self.put_window(window, inside, &[]);
                    }
                }
            }
            if let Some(rect) = data(window).restore.borrow_mut().as_mut() {
                *rect = keep_inside(*rect, area);
            }
        }
        let minimized: Vec<(Window, Point<i32, Logical>)> = self.minimized.clone();
        for (index, (window, location)) in minimized.iter().enumerate() {
            let rect = Rectangle::new(*location, window.geometry().size);
            let middle = (rect.loc + rect.size.downscale(2).to_point()).to_f64();
            if let Some(area) = self.output_at(middle).and_then(|output| self.usable_area_on(&output)) {
                self.minimized[index].1 = keep_inside(rect, area).loc;
            }
        }
    }

    /// Puts a maximized, tiled or fullscreen window back where it was.
    pub fn restore(&mut self, window: &Window) {
        let Some(rect) = data(window).restore.borrow_mut().take() else {
            return;
        };
        let vacated = self.vacated_by(window);
        self.put_window(window, rect, &[]);
        mark(window, None, false);
        if let Some((output, part)) = vacated {
            self.offer_vacated(&output, part);
            self.snap_assist_without(window);
        }
    }

    /// The display and part `window` fills, as it leaves it.
    pub(super) fn vacated_by(&self, window: &Window) -> Option<(Output, Part)> {
        Some((self.output_of(window)?, self.arranged_part(window)?))
    }

    /// Offers the windows for `part` of `output`, as Windows does once a window comes out of
    /// a layout: beside the window still in a part of the same layout, if one is.
    pub(super) fn offer_vacated(&mut self, output: &Output, part: Part) {
        let beside = self
            .space
            .elements()
            .filter(|other| self.output_of(other).as_ref() == Some(output) && self.arranged_part(other).is_some())
            .filter_map(|other| Some((other.clone(), data(other).arranged.borrow().as_ref()?.command.clone())))
            .filter(|(_, command)| {
                crate::snap_assist::rest_of_layout(command, None)
                    .into_iter()
                    .any(|rest| matches!(arrange::arrangement(rest), Some(Arrangement::Part(other)) if other == part))
            })
            .last();
        if let Some((window, command)) = beside {
            self.offer_snap_assist(&window, &command, None);
        }
    }

    /// Takes a window out of a part of the display or the whole of it, as its program asks
    /// to be no longer maximized or fullscreen. GTK asks as a drag of the title bar begins,
    /// just before asking to move the window: then it comes out at its earlier size under
    /// the pointer, as a drag by Nekoland does.
    pub fn restore_on_request(&mut self, window: &Window) {
        let lifted = self
            .drag_start_on(window)
            .and_then(|pressed| self.lift_dragged(window, pressed));
        if lifted.is_none() {
            self.restore(window);
        }
    }
}
