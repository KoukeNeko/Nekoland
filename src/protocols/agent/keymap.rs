//! XKB keymap lookups and temporary Unicode keymap generation for background typing.

use std::collections::HashMap;

use shortcuts::Combo;
use smithay::input::keyboard::{xkb, KeyboardHandle, Keycode, KeymapFile, Keysym, ModifiersState};

use crate::Nekoland;

/// Maximum distinct non-layout characters placed in one temporary XKB keymap batch.
pub(crate) const UNICODE_BATCH_LIMIT: usize = 180;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedLayoutKey {
    pub code: Keycode,
    pub shift: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TextSegment {
    /// Keys resolved on the seat's active layout without touching the client's keymap.
    Layout(Vec<ResolvedLayoutKey>),
    /// Codepoints absent from the active layout, typed via a temporary Unicode keymap.
    Unicode(Vec<char>),
}

/// Maps a single character to an XKB keysym, returning `None` for unsupported control chars.
pub(crate) fn char_to_keysym(ch: char) -> Option<Keysym> {
    match ch {
        '\n' | '\r' => Some(Keysym::Return),
        '\t' => Some(Keysym::Tab),
        '\x08' => Some(Keysym::BackSpace),
        '\x1b' => Some(Keysym::Escape),
        c if c.is_control() => None,
        c => {
            let code = u32::from(c);
            let sym = if code < 0x80 { code } else { 0x0100_0000 | code };
            Some(Keysym::new(sym))
        }
    }
}

/// Looks up `sym` on levels `0` and `1` of the active layout in `keymap`.
pub(crate) fn find_in_keymap(keymap: &xkb::Keymap, layout: xkb::LayoutIndex, sym: Keysym) -> Option<ResolvedLayoutKey> {
    if sym.raw() == 0 {
        return None;
    }
    for raw in keymap.min_keycode().raw()..=keymap.max_keycode().raw() {
        let code = Keycode::new(raw);
        if keymap.key_get_syms_by_level(code, layout, 0).contains(&sym) {
            return Some(ResolvedLayoutKey { code, shift: false });
        }
    }
    for raw in keymap.min_keycode().raw()..=keymap.max_keycode().raw() {
        let code = Keycode::new(raw);
        if keymap.key_get_syms_by_level(code, layout, 1).contains(&sym) {
            return Some(ResolvedLayoutKey { code, shift: true });
        }
    }
    None
}

/// Looks up `(modifier_keycodes, main_keycode)` for a `Combo` on the seat's current keymap.
pub(crate) fn resolve_combo(
    keyboard: &KeyboardHandle<Nekoland>,
    state: &mut Nekoland,
    combo: &Combo,
) -> Option<(Vec<Keycode>, Keycode)> {
    let wanted = [
        (combo.ctrl, "Control_L"),
        (combo.alt, "Alt_L"),
        (combo.shift, "Shift_L"),
        (combo.logo, "Super_L"),
    ];
    keyboard.with_xkb_state(state, |context| {
        let xkb = context.xkb().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // SAFETY: `keymap` is only inspected synchronously while the `xkb` lock is held.
        let keymap = unsafe { xkb.keymap() };
        let layout = xkb.active_layout().0;
        let code_of = |name: &str| {
            let sym = xkb::keysym_from_name(name, xkb::KEYSYM_NO_FLAGS);
            find_in_keymap(keymap, layout, sym).map(|resolved| resolved.code)
        };
        let mods: Option<Vec<Keycode>> = wanted
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, name)| code_of(name))
            .collect();
        let main = code_of(&combo.key)?;
        Some((mods?, main))
    })
}

/// Splits `text` into layout-native runs and Unicode-keymap batches without mutating seat state.
pub(crate) fn segment_text(
    keyboard: &KeyboardHandle<Nekoland>,
    state: &mut Nekoland,
    text: &str,
) -> (Vec<TextSegment>, Option<Keycode>) {
    keyboard.with_xkb_state(state, |context| {
        let xkb = context.xkb().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // SAFETY: `keymap` is only inspected synchronously while the `xkb` lock is held.
        let keymap = unsafe { xkb.keymap() };
        let layout = xkb.active_layout().0;
        let shift_code = find_in_keymap(keymap, layout, Keysym::Shift_L).map(|k| k.code);
        let segments = segment_with_keymap(keymap, layout, text);
        (segments, shift_code)
    })
}

pub(crate) fn segment_with_keymap(
    keymap: &xkb::Keymap,
    layout: xkb::LayoutIndex,
    text: &str,
) -> Vec<TextSegment> {
    let mut segments: Vec<TextSegment> = Vec::new();
    for ch in text.chars() {
        let Some(sym) = char_to_keysym(ch) else {
            continue;
        };
        if let Some(resolved) = find_in_keymap(keymap, layout, sym) {
            if let Some(TextSegment::Layout(run)) = segments.last_mut() {
                run.push(resolved);
            } else {
                segments.push(TextSegment::Layout(vec![resolved]));
            }
        } else if let Some(TextSegment::Unicode(run)) = segments.last_mut() {
            run.push(ch);
        } else {
            segments.push(TextSegment::Unicode(vec![ch]));
        }
    }
    segments
}

/// Builds a valid XKB keymap string assigning distinct evdev keycodes `1..=N` (XKB `9..=N+8`)
/// to each character in `chars` via `Uxxxx` Unicode keysyms.
pub(crate) fn build_unicode_keymap_text(chars: &[char]) -> (String, HashMap<char, u32>) {
    let mut unique = Vec::new();
    let mut map = HashMap::new();
    for &ch in chars {
        if !map.contains_key(&ch) && unique.len() < UNICODE_BATCH_LIMIT {
            let evdev_code = (unique.len() as u32) + 1;
            map.insert(ch, evdev_code);
            unique.push(ch);
        }
    }

    let mut keycodes = String::from("  xkb_keycodes \"(unnamed)\" {\n    minimum = 8;\n    maximum = 255;\n");
    let mut symbols = String::from("  xkb_symbols \"(unnamed)\" {\n    name[Group1] = \"Agent Unicode\";\n");
    for (idx, ch) in unique.iter().enumerate() {
        let xkb_code = idx + 9;
        let cp = u32::from(*ch);
        let sym_name = if cp <= 0xFFFF {
            format!("U{cp:04X}")
        } else {
            format!("U{cp:06X}")
        };
        keycodes.push_str(&format!("    <K{idx}> = {xkb_code};\n"));
        symbols.push_str(&format!("    key <K{idx}> {{ [ {sym_name} ] }};\n"));
    }
    keycodes.push_str("  };\n");
    symbols.push_str("  };\n");

    let text = format!(
        "xkb_keymap {{\n{keycodes}\
         \x20 xkb_types \"(unnamed)\" {{\n\
         \x20   virtual_modifiers NumLock,Alt,LevelThree,Super;\n\
         \x20   type \"ONE_LEVEL\" {{ modifiers = none; map[none] = Level1; level_name[Level1] = \"Base\"; }};\n\
         \x20 }};\n\
         \x20 xkb_compatibility \"(unnamed)\" {{\n\
         \x20   interpret.repeat = False;\n\
         \x20   interpret Any+AnyOf(all) {{ action = NoAction(); }};\n\
         \x20 }};\n\
         {symbols}}};\n"
    );
    (text, map)
}

/// Compiles an XKB keymap string into a Smithay `KeymapFile` ready for `wl_keyboard::keymap`.
pub(crate) fn compile_keymap_file(text: &str) -> Option<KeymapFile> {
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let keymap = xkb::Keymap::new_from_string(
        &context,
        text.to_string(),
        xkb::KEYMAP_FORMAT_TEXT_V1,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    )?;
    Some(KeymapFile::new(&keymap))
}

/// Captures the seat's active XKB keymap as a `KeymapFile` for restoring a client's keymap
/// after temporary Unicode typing.
pub(crate) fn capture_seat_keymap(keyboard: &KeyboardHandle<Nekoland>, state: &mut Nekoland) -> KeymapFile {
    keyboard.with_xkb_state(state, |context| {
        let xkb = context.xkb().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // SAFETY: `keymap` is only read synchronously while the `xkb` lock is held.
        let keymap = unsafe { xkb.keymap() };
        KeymapFile::new(keymap)
    })
}

/// Computes serialized modifiers corresponding to a keymap + pressed modifier keycodes.
pub(crate) fn serialized_mods_for(
    keyboard: &KeyboardHandle<Nekoland>,
    state: &mut Nekoland,
    modifier_codes: &[Keycode],
) -> ModifiersState {
    keyboard.with_xkb_state(state, |context| {
        let xkb = context.xkb().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // SAFETY: `keymap` is only used within this lock scope to build a temporary `xkb::State`.
        let keymap = unsafe { xkb.keymap() };
        let mut temp = xkb::State::new(keymap);
        for &code in modifier_codes {
            temp.update_key(code, xkb::KeyDirection::Down);
        }
        let mut mods = ModifiersState::default();
        mods.update_with(&temp);
        mods
    })
}

/// Filters `pressed` down to modifier keycodes, matching `send_combo`.
pub(crate) fn held_modifier_codes(
    keyboard: &KeyboardHandle<Nekoland>,
    state: &mut Nekoland,
    pressed: &[Keycode],
) -> Vec<Keycode> {
    keyboard.with_xkb_state(state, |context| {
        let xkb = context.xkb().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // SAFETY: `keymap` is only read synchronously while the `xkb` lock is held.
        let keymap = unsafe { xkb.keymap() };
        let layout = xkb.active_layout().0;
        pressed
            .iter()
            .copied()
            .filter(|code| {
                let sym = keymap.key_get_syms_by_level(*code, layout, 0).first().copied();
                sym.is_some_and(is_modifier_sym)
            })
            .collect()
    })
}

fn is_modifier_sym(sym: Keysym) -> bool {
    matches!(
        sym,
        Keysym::Shift_L
            | Keysym::Shift_R
            | Keysym::Control_L
            | Keysym::Control_R
            | Keysym::Alt_L
            | Keysym::Alt_R
            | Keysym::Super_L
            | Keysym::Super_R
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_and_shifted_symbols_resolve_on_us_keymap() {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = xkb::Keymap::new_from_names(&context, "", "", "us", "", None, 0).unwrap();
        let segments = segment_with_keymap(&keymap, 0, "Hi! 123\n");
        assert_eq!(segments.len(), 1);
        let TextSegment::Layout(keys) = &segments[0] else {
            panic!("expected ASCII text to stay on US layout");
        };
        assert_eq!(keys.len(), 8);
        assert!(keys[0].shift, "'H' requires shift");
        assert!(!keys[1].shift, "'i' is unshifted");
        assert!(keys[2].shift, "'!' requires shift");
        assert!(!keys[7].shift, "'\\n' maps to Return unshifted");
    }

    #[test]
    fn cjk_and_emoji_segment_into_unicode_and_compile_in_xkbcommon() {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = xkb::Keymap::new_from_names(&context, "", "", "us", "", None, 0).unwrap();
        let segments = segment_with_keymap(&keymap, 0, "ab你好🐱c");
        assert_eq!(segments.len(), 3);
        assert!(matches!(&segments[0], TextSegment::Layout(k) if k.len() == 2));
        let TextSegment::Unicode(chars) = &segments[1] else {
            panic!("expected CJK+emoji segment");
        };
        assert_eq!(chars, &['你', '好', '🐱']);

        let (text, map) = build_unicode_keymap_text(chars);
        let compiled = xkb::Keymap::new_from_string(
            &context,
            text,
            xkb::KEYMAP_FORMAT_TEXT_V1,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .expect("libxkbcommon must compile generated Unicode keymap");
        let xkb_state = xkb::State::new(&compiled);
        for &ch in chars {
            let evdev = map[&ch];
            let utf8 = xkb_state.key_get_utf8(Keycode::new(evdev + 8));
            assert_eq!(utf8, ch.to_string());
        }
    }
}
