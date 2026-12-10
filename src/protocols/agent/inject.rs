//! Background pointer and keyboard injection scoped to a target window's client.
//!
//! Never moves the human seat pointer, never raises windows, never switches workspaces, and
//! never alters human keyboard focus. When the human is actively interacting with the same
//! Wayland client, pointer/keyboard transitions are either refused (`human_busy` on active grab)
//! or bracketed atomically so human hover and key state are restored immediately.

use std::time::Duration;

use common::agent::{clamp_click_count, clamp_drag_steps, validate_point, ErrorCode, MouseButton};
use shortcuts::Combo;
use smithay::{
    desktop::{Window, WindowSurfaceType},
    input::{
        keyboard::{KeyboardHandle, Keycode, KeymapFile, ModifiersState},
        pointer::PointerHandle,
    },
    reexports::wayland_server::{
        protocol::{wl_keyboard, wl_pointer, wl_surface::WlSurface},
        Client, Resource,
    },
    utils::{IsAlive, Logical, Point, SERIAL_COUNTER},
    wayland::seat::WaylandFocus,
};

use super::keymap::{self, TextSegment};
use crate::Nekoland;

const MULTI_CLICK_STEP_MS: u32 = 25;
const DRAG_STEP_MS: u32 = 8;

struct PointerHit {
    surface: WlSurface,
    client: Client,
    wire: Point<f64, Logical>,
    logical: Point<f64, Logical>,
}

enum HumanPointerBracket {
    SameSurface { wire: Point<f64, Logical> },
    SameClient { surface: WlSurface, wire: Point<f64, Logical> },
    DifferentClient,
}

enum HumanKeyboardBracket {
    SameSurface,
    SameClient { surface: WlSurface },
    DifferentClient,
}

impl Nekoland {
    /// Moves the background agent pointer over `window` at window-local `(x, y)`.
    pub(crate) fn agent_pointer_move(
        &mut self,
        window: &Window,
        x: f64,
        y: f64,
        hold_hover: bool,
        label: &str,
    ) -> Result<(), (ErrorCode, String)> {
        validate_point(x, y).map_err(|e| (ErrorCode::InvalidRequest, e))?;
        let hit = self
            .resolve_pointer_target(window, x, y)
            .ok_or_else(|| (ErrorCode::WindowNotFound, "window has no target surface".into()))?;
        self.with_pointer_bracket(window, &hit, hold_hover, |ptrs, time| {
            for ptr in ptrs {
                send_ptr_motion(ptr, time, hit.wire);
            }
        })?;
        self.agent_record_pointer(window, hit.logical, false, label);
        Ok(())
    }

    /// Sends one or more background clicks at window-local `(x, y)`.
    pub(crate) fn agent_pointer_click(
        &mut self,
        window: &Window,
        x: f64,
        y: f64,
        button: MouseButton,
        count: u8,
        label: &str,
    ) -> Result<(), (ErrorCode, String)> {
        validate_point(x, y).map_err(|e| (ErrorCode::InvalidRequest, e))?;
        let hit = self
            .resolve_pointer_target(window, x, y)
            .ok_or_else(|| (ErrorCode::WindowNotFound, "window has no target surface".into()))?;
        let count = clamp_click_count(count);
        let code = button.evdev_code();
        self.with_pointer_bracket(window, &hit, false, |ptrs, base_time| {
            for idx in 0..u32::from(count) {
                let press_serial = SERIAL_COUNTER.next_serial();
                let release_serial = SERIAL_COUNTER.next_serial();
                let t_press = base_time.wrapping_add(idx * MULTI_CLICK_STEP_MS * 2);
                let t_release = t_press.wrapping_add(MULTI_CLICK_STEP_MS);
                for ptr in ptrs {
                    send_ptr_button(ptr, press_serial, t_press, code, true);
                    send_ptr_button(ptr, release_serial, t_release, code, false);
                }
            }
        })?;
        self.agent_record_pointer(window, hit.logical, true, label);
        Ok(())
    }

    /// Sends an interpolated background pointer drag from `(from_x, from_y)` to `(to_x, to_y)`.
    pub(crate) fn agent_pointer_drag(
        &mut self,
        window: &Window,
        from: (f64, f64),
        to: (f64, f64),
        button: MouseButton,
        steps: u8,
        label: &str,
    ) -> Result<(), (ErrorCode, String)> {
        validate_point(from.0, from.1).map_err(|e| (ErrorCode::InvalidRequest, e))?;
        validate_point(to.0, to.1).map_err(|e| (ErrorCode::InvalidRequest, e))?;
        let start = self
            .resolve_pointer_target(window, from.0, from.1)
            .ok_or_else(|| (ErrorCode::WindowNotFound, "window has no target surface".into()))?;
        let scale = if window.x11_surface().is_some() {
            self.xwayland_client_scale()
        } else {
            1.0
        };
        let end_wire: Point<f64, Logical> = Point::from((
            start.wire.x + (to.0 - from.0) * scale,
            start.wire.y + (to.1 - from.1) * scale,
        ));
        let steps = clamp_drag_steps(steps);
        let code = button.evdev_code();

        self.with_pointer_bracket(window, &start, false, |ptrs, base_time| {
            let press_serial = SERIAL_COUNTER.next_serial();
            for ptr in ptrs {
                send_ptr_button(ptr, press_serial, base_time, code, true);
            }
            for step in 1..=steps {
                let t = f64::from(step) / f64::from(steps);
                let pos = Point::from((
                    start.wire.x + (end_wire.x - start.wire.x) * t,
                    start.wire.y + (end_wire.y - start.wire.y) * t,
                ));
                let step_time = base_time.wrapping_add(u32::from(step) * DRAG_STEP_MS);
                for ptr in ptrs {
                    send_ptr_motion(ptr, step_time, pos);
                }
            }
            let release_serial = SERIAL_COUNTER.next_serial();
            let end_time = base_time.wrapping_add(u32::from(steps + 1) * DRAG_STEP_MS);
            for ptr in ptrs {
                send_ptr_button(ptr, release_serial, end_time, code, false);
            }
        })?;
        self.agent_record_pointer(window, Point::from(to), false, label);
        Ok(())
    }

    /// Sends wheel scroll notches (`dx`, `dy`) at window-local `(x, y)`.
    pub(crate) fn agent_pointer_scroll(
        &mut self,
        window: &Window,
        x: f64,
        y: f64,
        dx: f64,
        dy: f64,
        label: &str,
    ) -> Result<(), (ErrorCode, String)> {
        validate_point(x, y).map_err(|e| (ErrorCode::InvalidRequest, e))?;
        validate_point(dx, dy).map_err(|e| (ErrorCode::InvalidRequest, e))?;
        let hit = self
            .resolve_pointer_target(window, x, y)
            .ok_or_else(|| (ErrorCode::WindowNotFound, "window has no target surface".into()))?;
        self.with_pointer_bracket(window, &hit, false, |ptrs, time| {
            for ptr in ptrs {
                send_ptr_scroll(ptr, time, dx, dy);
            }
        })?;
        self.agent_record_pointer(window, hit.logical, false, label);
        Ok(())
    }

    /// Sends a key combo (e.g., `"Ctrl+S"`, `"Return"`, `"Super+Left"`) to `window` without
    /// stealing human keyboard focus.
    pub(crate) fn agent_key_press(
        &mut self,
        window: &Window,
        combo_text: &str,
        label: &str,
    ) -> Result<(), (ErrorCode, String)> {
        let combo = Combo::parse(combo_text)
            .ok_or_else(|| (ErrorCode::InvalidRequest, format!("unknown key combo: {combo_text}")))?;
        let keyboard = self
            .seat
            .get_keyboard()
            .ok_or_else(|| (ErrorCode::Internal, "seat has no keyboard".into()))?;
        let (mods, main) = keymap::resolve_combo(&keyboard, self, &combo)
            .ok_or_else(|| (ErrorCode::InvalidRequest, format!("key not in active keymap: {combo_text}")))?;

        self.with_keyboard_bracket(window, &keyboard, |state, kbds, time| {
            let mod_state = keymap::serialized_mods_for(&keyboard, state, &mods);
            for &code in &mods {
                send_kbd_key(kbds, code.raw() - 8, true, time);
            }
            if !mods.is_empty() {
                send_kbd_mods(kbds, mod_state);
            }
            send_kbd_key(kbds, main.raw() - 8, true, time);
            send_kbd_key(kbds, main.raw() - 8, false, time.wrapping_add(10));
            for &code in mods.iter().rev() {
                send_kbd_key(kbds, code.raw() - 8, false, time.wrapping_add(15));
            }
            send_kbd_mods(kbds, ModifiersState::default());
        })?;
        self.agent_record_activity(window, label);
        Ok(())
    }

    /// Types arbitrary UTF-8 text (ASCII, punctuation, CJK, emoji) into `window` in the
    /// background without mutating the human seat keymap or focus.
    pub(crate) fn agent_type_text(
        &mut self,
        window: &Window,
        text: &str,
        label: &str,
    ) -> Result<(), (ErrorCode, String)> {
        if text.is_empty() {
            return Ok(());
        }
        let keyboard = self
            .seat
            .get_keyboard()
            .ok_or_else(|| (ErrorCode::Internal, "seat has no keyboard".into()))?;
        let (segments, shift_code) = keymap::segment_text(&keyboard, self, text);
        let shift_mods = shift_code
            .map(|code| keymap::serialized_mods_for(&keyboard, self, &[code]))
            .unwrap_or_default();
        if segments.iter().any(|s| matches!(s, TextSegment::Unicode(_))) {
            self.ensure_agent_seat_keymap(&keyboard);
        }

        self.with_keyboard_bracket(window, &keyboard, |state, kbds, mut time| {
            for segment in &segments {
                match segment {
                    TextSegment::Layout(keys) => {
                        emit_layout_run(kbds, keys, shift_code, shift_mods, &mut time);
                    }
                    TextSegment::Unicode(chars) => {
                        if let Some(restore) = state.agent.seat_keymap.as_ref() {
                            emit_unicode_run(kbds, chars, restore, &mut time);
                        }
                    }
                }
            }
        })?;
        self.agent_record_activity(window, label);
        Ok(())
    }

    /// Sends `wl_pointer::leave` for any lingering `hold_hover` when the human pointer enters
    /// the same client, preventing protocol-invalid duplicate focus on one `WlPointer`.
    pub(crate) fn agent_clear_hover_for(&mut self, surface: Option<&WlSurface>) {
        let Some(client_id) = surface.and_then(Resource::client).map(|c| c.id()) else {
            return;
        };
        if self.agent.hovered.as_ref().is_some_and(|(id, _)| *id == client_id) {
            self.agent_clear_hover();
        }
    }

    /// Ends any active agent `hold_hover` cleanly by sending `wl_pointer::leave`.
    pub(crate) fn agent_clear_hover(&mut self) {
        let Some((_, surface)) = self.agent.hovered.take() else {
            return;
        };
        if !surface.alive() {
            return;
        }
        let (Some(pointer), Some(client)) = (self.seat.get_pointer(), surface.client()) else {
            return;
        };
        let ptrs: Vec<_> = pointer.client_pointers(&client).collect();
        let serial = SERIAL_COUNTER.next_serial();
        for ptr in &ptrs {
            send_ptr_leave(ptr, serial, &surface);
        }
    }

    fn resolve_pointer_target(&self, window: &Window, x: f64, y: f64) -> Option<PointerHit> {
        let geom = window.geometry();
        let tree_point = Point::from((x + f64::from(geom.loc.x), y + f64::from(geom.loc.y)));
        let (surface, surface_local) = window
            .surface_under(tree_point, WindowSurfaceType::ALL)
            .map(|(s, origin)| (s, tree_point - origin.to_f64()))
            .or_else(|| Some((window.wl_surface()?.into_owned(), tree_point)))?;
        let client = surface.client()?;
        let scale = if window.x11_surface().is_some() {
            self.xwayland_client_scale()
        } else {
            1.0
        };
        let wire = Point::from((surface_local.x * scale, surface_local.y * scale));
        Some(PointerHit {
            surface,
            client,
            wire,
            logical: Point::from((x, y)),
        })
    }

    fn with_pointer_bracket(
        &mut self,
        window: &Window,
        hit: &PointerHit,
        hold_hover: bool,
        run: impl FnOnce(&[wl_pointer::WlPointer], u32),
    ) -> Result<(), (ErrorCode, String)> {
        let pointer = self
            .seat
            .get_pointer()
            .ok_or_else(|| (ErrorCode::Internal, "seat has no pointer".into()))?;
        let bracket = self.pointer_bracket(&pointer, hit)?;
        if !hold_hover || !matches!(bracket, HumanPointerBracket::DifferentClient) {
            self.agent_clear_hover();
        }
        let ptrs: Vec<_> = pointer.client_pointers(&hit.client).collect();
        if ptrs.is_empty() {
            return Err((ErrorCode::WindowNotFound, "client has no wl_pointer".into()));
        }
        let time = self.start_time.elapsed().as_millis() as u32;
        self.enter_pointer_bracket(&bracket, &ptrs, hit, time);
        run(&ptrs, time);
        self.leave_pointer_bracket(bracket, &ptrs, hit, hold_hover, time);
        self.wake_target_frames(window);
        Ok(())
    }

    fn enter_pointer_bracket(
        &mut self,
        bracket: &HumanPointerBracket,
        ptrs: &[wl_pointer::WlPointer],
        hit: &PointerHit,
        time: u32,
    ) {
        let serial = SERIAL_COUNTER.next_serial();
        match bracket {
            HumanPointerBracket::SameSurface { .. } => {
                for ptr in ptrs {
                    send_ptr_motion(ptr, time, hit.wire);
                }
            }
            HumanPointerBracket::SameClient { surface, .. } => {
                for ptr in ptrs {
                    send_ptr_leave(ptr, serial, surface);
                    send_ptr_enter(ptr, serial, &hit.surface, hit.wire);
                }
            }
            HumanPointerBracket::DifferentClient => {
                let already_hovering =
                    self.agent.hovered.as_ref().is_some_and(|(_, surf)| *surf == hit.surface);
                if already_hovering {
                    for ptr in ptrs {
                        send_ptr_motion(ptr, time, hit.wire);
                    }
                } else {
                    self.agent_clear_hover();
                    for ptr in ptrs {
                        send_ptr_enter(ptr, serial, &hit.surface, hit.wire);
                    }
                }
            }
        }
    }

    fn leave_pointer_bracket(
        &mut self,
        bracket: HumanPointerBracket,
        ptrs: &[wl_pointer::WlPointer],
        hit: &PointerHit,
        hold_hover: bool,
        time: u32,
    ) {
        let serial = SERIAL_COUNTER.next_serial();
        match bracket {
            HumanPointerBracket::SameSurface { wire } => {
                for ptr in ptrs {
                    send_ptr_motion(ptr, time.wrapping_add(1), wire);
                }
            }
            HumanPointerBracket::SameClient { surface, wire } => {
                for ptr in ptrs {
                    send_ptr_leave(ptr, serial, &hit.surface);
                    send_ptr_enter(ptr, serial, &surface, wire);
                }
            }
            HumanPointerBracket::DifferentClient => {
                if hold_hover {
                    self.agent.hovered = Some((hit.client.id(), hit.surface.clone()));
                } else {
                    for ptr in ptrs {
                        send_ptr_leave(ptr, serial, &hit.surface);
                    }
                }
            }
        }
    }

    fn pointer_bracket(
        &self,
        pointer: &PointerHandle<Self>,
        hit: &PointerHit,
    ) -> Result<HumanPointerBracket, (ErrorCode, String)> {
        let Some(human_surface) = pointer.current_focus() else {
            return Ok(HumanPointerBracket::DifferentClient);
        };
        if human_surface.client().is_none_or(|c| c != hit.client) {
            return Ok(HumanPointerBracket::DifferentClient);
        }
        if pointer.is_grabbed() {
            return Err((
                ErrorCode::HumanBusy,
                "human pointer grab is active on this client".into(),
            ));
        }
        let scale = if self
            .window_for_surface(&human_surface)
            .is_some_and(|w| w.x11_surface().is_some())
        {
            self.xwayland_client_scale()
        } else {
            1.0
        };
        let human_pos = pointer.current_location();
        let origin = self
            .surface_under(human_pos)
            .filter(|(s, _)| *s == human_surface)
            .map(|(_, origin)| origin)
            .unwrap_or_default();
        let local = human_pos - origin;
        let wire = Point::from((local.x * scale, local.y * scale));
        if human_surface == hit.surface {
            Ok(HumanPointerBracket::SameSurface { wire })
        } else {
            Ok(HumanPointerBracket::SameClient {
                surface: human_surface,
                wire,
            })
        }
    }

    fn with_keyboard_bracket(
        &mut self,
        window: &Window,
        keyboard: &KeyboardHandle<Self>,
        run: impl FnOnce(&mut Self, &[wl_keyboard::WlKeyboard], u32),
    ) -> Result<(), (ErrorCode, String)> {
        let surface = window
            .wl_surface()
            .map(std::borrow::Cow::into_owned)
            .ok_or_else(|| (ErrorCode::WindowNotFound, "window has no wl_surface".into()))?;
        let client = surface
            .client()
            .ok_or_else(|| (ErrorCode::WindowNotFound, "window surface has no client".into()))?;
        let kbds: Vec<_> = keyboard.client_keyboards(&client).collect();
        if kbds.is_empty() {
            return Err((ErrorCode::WindowNotFound, "client has no wl_keyboard".into()));
        }

        let human_focus = keyboard.current_focus();
        let bracket = keyboard_bracket(keyboard, human_focus.as_ref(), &client, &surface)?;
        let pressed: Vec<Keycode> = keyboard.pressed_keys().into_iter().collect();
        let held_mods = keymap::held_modifier_codes(keyboard, self, &pressed);
        let human_mods = keyboard.modifier_state();
        let prev_x11 = human_focus.and_then(|f| match f {
            crate::focus::KeyFocus::X11(s) => Some(s),
            crate::focus::KeyFocus::Wayland(_) => None,
        });

        if let Some(x11) = window.x11_surface() {
            if !x11.set_x11_input_focus() {
                return Err((ErrorCode::Denied, "X11 window declines input focus".into()));
            }
        }
        self.agent_activate_window(window);

        enter_keyboard_bracket(&bracket, &kbds, &surface, !held_mods.is_empty());
        let time = self.start_time.elapsed().as_millis() as u32;
        run(self, &kbds, time);
        leave_keyboard_bracket(bracket, &kbds, &surface, &pressed, human_mods);
        restore_x11_input_focus(window, prev_x11.as_ref());

        self.wake_target_frames(window);
        Ok(())
    }

    fn wake_target_frames(&self, window: &Window) {
        if let Some(output) = self.space.outputs().next() {
            window.send_frame(
                output,
                self.start_time.elapsed(),
                Some(Duration::ZERO),
                |_, _| Some(output.clone()),
            );
        }
    }
}

fn emit_layout_run(
    kbds: &[wl_keyboard::WlKeyboard],
    keys: &[keymap::ResolvedLayoutKey],
    shift_code: Option<Keycode>,
    shift_mods: ModifiersState,
    time: &mut u32,
) {
    let shift_evdev = shift_code.map(|c| c.raw() - 8);
    let mut shifted = false;
    for resolved in keys {
        if resolved.shift != shifted {
            if let Some(sc) = shift_evdev {
                send_kbd_key(kbds, sc, resolved.shift, *time);
                send_kbd_mods(kbds, if resolved.shift { shift_mods } else { ModifiersState::default() });
                shifted = resolved.shift;
                *time = time.wrapping_add(4);
            }
        }
        let evdev = resolved.code.raw() - 8;
        send_kbd_key(kbds, evdev, true, *time);
        send_kbd_key(kbds, evdev, false, time.wrapping_add(4));
        *time = time.wrapping_add(8);
    }
    if shifted {
        if let Some(sc) = shift_evdev {
            send_kbd_key(kbds, sc, false, *time);
            send_kbd_mods(kbds, ModifiersState::default());
        }
    }
}

fn emit_unicode_run(
    kbds: &[wl_keyboard::WlKeyboard],
    chars: &[char],
    seat_keymap: &KeymapFile,
    time: &mut u32,
) {
    for chunk in chars.chunks(keymap::UNICODE_BATCH_LIMIT) {
        let (text, map) = keymap::build_unicode_keymap_text(chunk);
        let Some(temp_keymap) = keymap::compile_keymap_file(&text) else {
            continue;
        };
        for kbd in kbds {
            let _ = temp_keymap.send(kbd);
        }
        send_kbd_mods(kbds, ModifiersState::default());
        for ch in chunk {
            let Some(&evdev) = map.get(ch) else {
                continue;
            };
            send_kbd_key(kbds, evdev, true, *time);
            send_kbd_key(kbds, evdev, false, time.wrapping_add(4));
            *time = time.wrapping_add(8);
        }
        for kbd in kbds {
            let _ = seat_keymap.send(kbd);
        }
        send_kbd_mods(kbds, ModifiersState::default());
    }
}

fn keyboard_bracket(
    keyboard: &KeyboardHandle<Nekoland>,
    human_focus: Option<&crate::focus::KeyFocus>,
    client: &Client,
    surface: &WlSurface,
) -> Result<HumanKeyboardBracket, (ErrorCode, String)> {
    let human_surface = human_focus.and_then(WaylandFocus::wl_surface).map(std::borrow::Cow::into_owned);
    let same_client = human_surface.as_ref().is_some_and(|s| s.client().as_ref() == Some(client));
    if same_client && keyboard.is_grabbed() {
        return Err((
            ErrorCode::HumanBusy,
            "human keyboard grab is active on this client".into(),
        ));
    }
    Ok(match human_surface {
        Some(hs) if same_client && hs == *surface => HumanKeyboardBracket::SameSurface,
        Some(hs) if same_client => HumanKeyboardBracket::SameClient { surface: hs },
        _ => HumanKeyboardBracket::DifferentClient,
    })
}

fn enter_keyboard_bracket(
    bracket: &HumanKeyboardBracket,
    kbds: &[wl_keyboard::WlKeyboard],
    surface: &WlSurface,
    clear_mods: bool,
) {
    let serial = SERIAL_COUNTER.next_serial();
    match bracket {
        HumanKeyboardBracket::SameSurface => {
            if clear_mods {
                send_kbd_mods(kbds, ModifiersState::default());
            }
        }
        HumanKeyboardBracket::SameClient { surface: hs } => {
            for kbd in kbds {
                kbd.leave(serial.into(), hs);
                kbd.enter(serial.into(), surface, Vec::new());
            }
            send_kbd_mods(kbds, ModifiersState::default());
        }
        HumanKeyboardBracket::DifferentClient => {
            for kbd in kbds {
                kbd.enter(serial.into(), surface, Vec::new());
            }
            send_kbd_mods(kbds, ModifiersState::default());
        }
    }
}

fn leave_keyboard_bracket(
    bracket: HumanKeyboardBracket,
    kbds: &[wl_keyboard::WlKeyboard],
    surface: &WlSurface,
    pressed: &[Keycode],
    human_mods: ModifiersState,
) {
    let end_serial = SERIAL_COUNTER.next_serial();
    match bracket {
        HumanKeyboardBracket::SameSurface => {
            send_kbd_mods(kbds, human_mods);
        }
        HumanKeyboardBracket::SameClient { surface: hs } => {
            let raw_keys: Vec<u8> = pressed.iter().flat_map(|k| (k.raw() - 8).to_ne_bytes()).collect();
            for kbd in kbds {
                kbd.leave(end_serial.into(), surface);
                kbd.enter(end_serial.into(), &hs, raw_keys.clone());
            }
            send_kbd_mods(kbds, human_mods);
        }
        HumanKeyboardBracket::DifferentClient => {
            for kbd in kbds {
                kbd.leave(end_serial.into(), surface);
            }
        }
    }
}

fn restore_x11_input_focus(window: &Window, prev_x11: Option<&smithay::xwayland::X11Surface>) {
    if let Some(x11) = window.x11_surface() {
        match prev_x11 {
            Some(prev) if prev.alive() => {
                let _ = prev.set_x11_input_focus();
            }
            _ => {
                let _ = x11.clear_x11_input_focus();
            }
        }
    }
}

fn send_ptr_frame(ptr: &wl_pointer::WlPointer) {
    if ptr.version() >= 5 {
        ptr.frame();
    }
}

fn send_ptr_enter(
    ptr: &wl_pointer::WlPointer,
    serial: smithay::utils::Serial,
    surface: &WlSurface,
    pos: Point<f64, Logical>,
) {
    ptr.enter(serial.into(), surface, pos.x, pos.y);
    send_ptr_frame(ptr);
}

fn send_ptr_leave(ptr: &wl_pointer::WlPointer, serial: smithay::utils::Serial, surface: &WlSurface) {
    ptr.leave(serial.into(), surface);
    send_ptr_frame(ptr);
}

fn send_ptr_motion(ptr: &wl_pointer::WlPointer, time: u32, pos: Point<f64, Logical>) {
    ptr.motion(time, pos.x, pos.y);
    send_ptr_frame(ptr);
}

fn send_ptr_button(
    ptr: &wl_pointer::WlPointer,
    serial: smithay::utils::Serial,
    time: u32,
    button: u32,
    pressed: bool,
) {
    let state = if pressed {
        wl_pointer::ButtonState::Pressed
    } else {
        wl_pointer::ButtonState::Released
    };
    ptr.button(serial.into(), time, button, state);
    send_ptr_frame(ptr);
}

fn send_ptr_scroll(ptr: &wl_pointer::WlPointer, time: u32, dx: f64, dy: f64) {
    if ptr.version() >= 5 {
        ptr.axis_source(wl_pointer::AxisSource::Wheel);
    }
    for (axis, notches) in [
        (wl_pointer::Axis::HorizontalScroll, dx),
        (wl_pointer::Axis::VerticalScroll, dy),
    ] {
        if notches == 0.0 {
            continue;
        }
        let v120 = (notches * 120.0).round() as i32;
        if ptr.version() >= 8 && v120 != 0 {
            ptr.axis_value120(axis, v120);
        } else if ptr.version() >= 5 {
            let discrete = notches.round() as i32;
            if discrete != 0 {
                ptr.axis_discrete(axis, discrete);
            }
        }
        ptr.axis(time, axis, notches * 15.0);
    }
    send_ptr_frame(ptr);
}

fn send_kbd_key(kbds: &[wl_keyboard::WlKeyboard], evdev: u32, pressed: bool, time: u32) {
    let serial = SERIAL_COUNTER.next_serial();
    let state = if pressed {
        wl_keyboard::KeyState::Pressed
    } else {
        wl_keyboard::KeyState::Released
    };
    for kbd in kbds {
        kbd.key(serial.into(), time, evdev, state);
    }
}

fn send_kbd_mods(kbds: &[wl_keyboard::WlKeyboard], mods: ModifiersState) {
    let serial = SERIAL_COUNTER.next_serial();
    let s = mods.serialized;
    for kbd in kbds {
        kbd.modifiers(serial.into(), s.depressed, s.latched, s.locked, s.layout_effective);
    }
}
