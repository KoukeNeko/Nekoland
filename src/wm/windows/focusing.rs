//! Which window has the keyboard, and which is on top.

use super::*;

impl Nekoland {
    /// With `focus_follows_pointer`, the keyboard goes from window to window as the pointer
    /// moves into them, none raised, and stays when it leaves for the desktop or a panel.
    pub fn focus_under_pointer(&mut self, under: Option<&WlSurface>) {
        let grabbed = self.seat.get_pointer().is_some_and(|pointer| pointer.is_grabbed());
        // What has the keyboard besides windows, a launcher or the lock, keeps it.
        let on_window = self.seat.get_keyboard().and_then(|keyboard| keyboard.current_focus()).is_none()
            || self.focused_window().is_some();
        if !self.config.focus_follows_pointer || grabbed || !on_window {
            return;
        }
        let Some(mut root) = under.cloned() else {
            return;
        };
        while let Some(parent) = get_parent(&root) {
            root = parent;
        }
        if let Some(window) = self.window_for_surface(&root).filter(is_managed) {
            if self.focused_window().as_ref() != Some(&window) && !UNFOCUSED_APP_IDS.contains(&app_id(&window).as_str()) {
                self.set_keyboard_focus(Some(key_focus_of(&window)));
            }
        }
    }

    pub fn window_for_surface(&self, surface: &WlSurface) -> Option<Window> {
        self.space
            .elements()
            .find(|window| window.wl_surface().as_deref() == Some(surface))
            .cloned()
    }

    /// Whether a surface is what the keyboard goes to.
    pub fn keyboard_is_on(&self, surface: &WlSurface) -> bool {
        self.seat
            .get_keyboard()
            .and_then(|keyboard| keyboard.current_focus())
            .is_some_and(|focus| focus.wl_surface().as_deref() == Some(surface))
    }

    pub fn focused_window(&self) -> Option<Window> {
        let mut focus = self.seat.get_keyboard()?.current_focus()?;
        // A menu open in a window has the keyboard for it; the window stays the focused one.
        if let KeyFocus::Wayland(surface) = &focus {
            if let Some(root) = self
                .popups
                .find_popup(surface)
                .and_then(|popup| find_popup_root_surface(&popup).ok())
            {
                focus = KeyFocus::Wayland(root);
            }
        }
        self.space
            .elements()
            .find(|window| key_focus_of(window) == focus)
            .cloned()
    }

    /// Closes 截圖's thumbnail, which saves its picture, before another is taken: the
    /// screen is taken as it is drawn, and the thumbnail would be in it.
    pub fn close_shot_thumbnails(&self) {
        for window in self.space.elements() {
            if app_id(window) == SHOT_THUMBNAIL_APP_ID {
                if let Some(toplevel) = window.toplevel() {
                    toplevel.send_close();
                }
            }
        }
    }

    /// Gives the keyboard to a window or a surface, or to nothing, and tells every
    /// window whether it is the active one.
    /// The launcher is for the moment it is asked for: it goes when anything else is
    /// clicked or given the keyboard.
    pub fn close_launcher_unless(&self, keep: Option<&Window>) {
        for window in self.space.elements() {
            if app_id(window) == LAUNCHER_APP_ID && Some(window) != keep {
                if let Some(toplevel) = window.toplevel() {
                    toplevel.send_close();
                }
            }
        }
    }

    pub fn set_keyboard_focus(&mut self, focus: Option<KeyFocus>) {
        // Nothing takes the keyboard from the locker.
        if self.is_locked() {
            return self.focus_lock();
        }
        let keep = self
            .space
            .elements()
            .find(|window| Some(key_focus_of(window)) == focus)
            .cloned();
        self.close_launcher_unless(keep.as_ref());
        for window in self.space.elements() {
            window.set_activated(
                Some(key_focus_of(window)) == focus || self.agent.is_target_activated(window),
            );
            if let Some(toplevel) = window.toplevel() {
                toplevel.send_pending_configure();
            }
        }
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.set_focus(self, focus, SERIAL_COUNTER.next_serial());
        }
    }

    pub fn focus_window(&mut self, window: &Window) {
        // Whatever brought a window forward also picked it from the overview. One already
        // leaving, as after a launch from the app grid, takes no pick: the window is raised.
        if self.overview.as_ref().is_some_and(|overview| !overview.closing) {
            self.close_overview(Some(window.clone()));
            return;
        }
        self.raise_and_focus(window);
    }

    pub fn raise_and_focus(&mut self, window: &Window) {
        // A window brought forward brings back those pushed aside to show the desktop.
        self.put_windows_aside(false);
        self.space.raise_element(window, true);
        if let (Some(xwm), Some(surface)) = (self.xwm.as_mut(), window.x11_surface()) {
            let _ = xwm.raise_window(surface);
        }
        // An X11 program's dialogs are windows of their own that name the one they are for,
        // and that one waits for them: they stay in front of it, and have the keyboard.
        let dialogs: Vec<Window> = window.x11_surface().map_or_else(Vec::new, |surface| {
            let id = surface.window_id();
            self.space
                .elements()
                .filter(|other| other.x11_surface().is_some_and(|dialog| dialog.is_transient_for() == Some(id)))
                .cloned()
                .collect()
        });
        for dialog in &dialogs {
            self.space.raise_element(dialog, true);
            if let (Some(xwm), Some(surface)) = (self.xwm.as_mut(), dialog.x11_surface()) {
                let _ = xwm.raise_window(surface);
            }
        }
        // Unmanaged ones that also name it, as the shadow LINE draws around its window, come
        // forward with it but never take the keyboard, which their program would refuse.
        let window = dialogs
            .iter()
            .rev()
            .find(|dialog| dialog.x11_surface().is_some_and(|surface| !surface.is_override_redirect()))
            .unwrap_or(window);
        self.raise_pins();
        // The on-screen keyboard types into the window that has the keyboard, so it never
        // takes it, whatever asks: a click, its own activation, the switcher.
        if !UNFOCUSED_APP_IDS.contains(&app_id(window).as_str()) {
            self.set_keyboard_focus(Some(key_focus_of(window)));
        }
    }

    /// Puts the pictures 截圖 pinned, browsers' picture-in-picture videos, and the system's
    /// alerts over them, back in front of whatever was raised.
    pub fn raise_pins(&mut self) {
        let mut pins: Vec<Window> = self
            .space
            .elements()
            .filter(|window| {
                let (title, app_id) = window_names(window);
                [PIN_APP_ID, KEYBOARD_APP_ID, SHOT_THUMBNAIL_APP_ID].contains(&app_id.as_str())
                    || ALERT_APP_IDS.contains(&app_id.as_str())
                    || PICTURE_IN_PICTURE_TITLES.contains(&title.as_str())
            })
            .cloned()
            .collect();
        pins.sort_by_key(|window| ALERT_APP_IDS.contains(&app_id(window).as_str()));
        for pin in &pins {
            self.space.raise_element(pin, false);
        }
    }

    /// Hands the keyboard to the topmost window, when whatever had it went away.
    pub fn focus_top_window(&mut self) {
        let top = self
            .space
            .elements()
            .rev()
            .find(|window| {
                window.alive() && is_managed(window) && !UNFOCUSED_APP_IDS.contains(&app_id(window).as_str())
            })
            .cloned();
        match top {
            Some(window) => self.focus_window(&window),
            None => self.set_keyboard_focus(None),
        }
    }

    /// Goes on to the next window of the application that has the keyboard, as ⌘` does on
    /// the Mac: the one furthest back comes forward.
    pub fn focus_next_app_window(&mut self) {
        let Some(focused) = self.focused_window().filter(is_managed) else {
            return;
        };
        let focused_app = app_id(&focused);
        let furthest = self
            .space
            .elements()
            .find(|window| is_managed(window) && app_id(window) == focused_app)
            .cloned();
        if let Some(window) = furthest.filter(|window| *window != focused) {
            self.focus_window(&window);
        }
    }

    /// Sends the window in front to the back and brings forward the one under it, as
    /// Alt+Esc does; `back` brings forward the one at the back instead.
    pub fn cycle_windows(&mut self, back: bool) {
        let stack: Vec<Window> = self.space.elements().filter(|window| is_managed(window)).cloned().collect();
        let [.., under, _] = stack.as_slice() else {
            return;
        };
        let next = if back {
            stack[0].clone()
        } else {
            let under = under.clone();
            // Raised in their order, all but the front one end up over it.
            for window in &stack[..stack.len() - 1] {
                self.space.raise_element(window, false);
            }
            under
        };
        self.focus_window(&next);
    }

    /// Moves on to the next window: minimized ones first, then the one at the bottom of the stack.
    // shortcut: a round robin over the stack, not most-recently-used order with a switcher.
    pub fn focus_next_window(&mut self) {
        self.minimized.retain(|(window, _)| window.alive());
        let next = match self.minimized.first() {
            Some((window, _)) => window.clone(),
            None => match self.space.elements().find(|window| is_managed(window)) {
                Some(window) => window.clone(),
                None => return,
            },
        };
        self.unminimize(&next);
        self.focus_window(&next);
    }
}
