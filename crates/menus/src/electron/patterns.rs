//! What is changed in Electron's code, found by how Chromium's compiler lays it out.
//!
//! An Electron app that draws its title bar itself (titleBarOverlay) gets its minimize,
//! maximize and close buttons from Electron, not from the GTK theme: Electron 44 and later lay
//! them out as libadwaita's, 13px apart and 10px from the window's side, in numbers compiled
//! into the app. They are set to Nekoland's: 24px circles 8px apart, as gtk/nekoland.css sets
//! them, and as far from the window's side as from its top, as in a GTK 4 window. The buttons
//! are centred in the title bar, whose height each app chooses and may change, so the distance
//! from the side is worked out whenever Electron draws them: a few instructions added to
//! Electron, in padding between its functions, take half of what the title bar leaves.
//!
//! The menus Electron opens itself, an app's right-click menu among them, are Chromium's: their
//! colours come from the GTK theme, but their measures are compiled in. They are set as
//! Nekoland's own menus are (`menu_size` and `radius`): a few instructions added after
//! Chromium's MenuConfig::InitCommon() set its corners, the gap around the rows, the rows'
//! height and corners, the room for a check mark kept in every menu, and the separators; their
//! words are medium, not regular; and the row under the pointer is drawn on the screen's
//! pixels, smoothed, not stretched. Their glass is `chromium`'s.
//!
//! In owl, the Chromium ChatGPT's app is built on, the menus' colours would not be the GTK
//! theme's: its windows take Chromium's own, opaque. GTK's are added for every window there.
//!
//! Found already changed, as the old nekoland-conform-electron changed executables on disk,
//! the changes are made again over the old ones.

use common::{menu_size, radius};
use regex::bytes::Regex;

/// `PF_X` and `PF_W`.
const EXECUTABLE: u32 = 1;
const WRITABLE: u32 = 2;

/// A loaded segment: its flags, where it is linked, and its bytes as the file has them.
pub struct Segment<'a> {
    pub flags: u32,
    pub vaddr: usize,
    pub bytes: &'a [u8],
}

/// An executable as loaded: its segments, and where its ELF headers end, which are loaded too
/// but are no data.
pub struct Image<'a> {
    pub segments: Vec<Segment<'a>>,
    pub headers_end: usize,
}

/// One change: where, as linked, and the bytes there before and after.
pub type Change = (usize, Vec<u8>, Vec<u8>);

/// Electron's ButtonStyle: the gap between two circles is 2 * margin + inter, a circle's
/// distance from the side is end + margin.
struct ButtonStyle {
    margin: i32,
    inter: i32,
    end: i32,
}
const ELECTRON: ButtonStyle = ButtonStyle {
    margin: 5,
    inter: 3,
    end: 5,
};
/// The end spacing until Electron first draws the buttons, which works it out.
const NEKOLAND: ButtonStyle = ButtonStyle {
    margin: 0,
    inter: 8,
    end: 10,
};
const CALLEE_SAVED: [u8; 5] = [3, 12, 13, 14, 15]; // rbx, r12-r15

/// Where InitCommon()'s stores land in MenuConfig, in MENU_INIT's order.
const MENU_INIT_FIELDS: [i64; 7] = [0x89, 0x1c, 0x24, 0x3c, 0x44, 0x4c, 0x5c];
/// The fields `menu_layout` finds stored before the constructor's call of InitCommon().
const MENU_LAYOUT_FIELDS: [i64; 3] = [0x8c, 0xc0, 0xc8];
/// Chromium's item_horizontal_padding and check mark, which are left as they are.
const ITEM_HORIZONTAL_PADDING: i32 = 8;
const CHECK_SIZE: i32 = 16;
/// Where a row's shortcut and submenu arrow end, from its end, as src/shell/menubar/draw.rs
/// draws them.
const SHORTCUT_END: i32 = 10;
const ARROW_END: i32 = 6;
/// The stores are made from rax pointing this far into MenuConfig, so each field is a byte's
/// displacement from it.
const MENU_BASE: i64 = 0x50;
const MENU_MIN_WIDTH: i64 = 0xa4;

/// Nekoland's menus in MenuConfig: (field, bytes, value). The check mark, Chromium's 16, is
/// CHECK_INSET into a row and the words CHECK_COLUMN, in every menu; the row's border less
/// than none keeps Chromium's item_horizontal_padding between the words and a shortcut. A
/// separator's line is GTK's, 4 in as the GTK 3 theme sets it. A submenu's edge is
/// SUBMENU_OVERLAP over its menu's, which is MENU_GAP past the row it opens from.
fn nekoland_menu() -> [(i64, usize, i32); 16] {
    let border = menu_size::CHECK_INSET - ITEM_HORIZONTAL_PADDING;
    // GetTrailingPadding() reads touchable_item_horizontal_padding in its place; see MENU_TRAILING.
    let trailing = SHORTCUT_END - border;
    [
        (0x14, 4, radius::MENU_GAP), // rounded_menu_vertical_border_size
        (0x18, 1, 1),                // ... is set
        (0x1c, 4, radius::MENU_GAP), // menu_horizontal_border_size
        (0x20, 4, -(radius::MENU_GAP - menu_size::SUBMENU_OVERLAP)), // submenu_horizontal_overlap
        (0x24, 4, 4),                // item_vertical_margin
        (0x2c, 4, menu_size::ROW_HEIGHT), // minimum_text_item_height
        (0x3c, 4, border),           // item_horizontal_border_padding
        (0x38, 4, trailing),         // touchable_item_horizontal_padding, the right side's
        (0x48, 4, ARROW_END - (border + trailing - ITEM_HORIZONTAL_PADDING)), // arrow_to_edge_padding
        (0x4c, 4, menu_size::SEPARATOR_HEIGHT), // separator_height
        (0x8a, 1, 1),                // use_outer_border, Nekoland's edge in the GTK theme's colour
        (
            0x8c,
            4,
            menu_size::CHECK_COLUMN - menu_size::CHECK_INSET - CHECK_SIZE,
        ), // icon_label_spacing
        (0x90, 1, 1),                // always_reserve_check_region
        (0x98, 4, radius::INNER),    // item_corner_radius
        // touchable_menu_min_width, the rows' width within the gap; see MENU_MINOR.
        (0xa4, 4, menu_size::MIN_WIDTH - 2 * radius::MENU_GAP),
        (0xc8, 4, radius::MENU), // corner_radius
    ]
}

struct Patterns {
    /// DetectButtonStyle(): `theme starts with "Breeze"`, then for Adwaita `movl $24, (reg)`,
    /// the margin and inter spacing loaded as one 8-byte constant `movsd disp(%rip), %xmm`,
    /// and the end spacing `mov $imm, %reg`.
    adwaita: Regex,
    rip_lea: Regex,
    /// RedrawImages(top_area_height, ...) calls DetectButtonStyle() and soon after compares the
    /// height, kept in a register the call leaves alone, with 17: `cmp $0x11, %reg`.
    height_cmp: Regex,
    /// MenuConfig::InitCommon() on the static MenuConfig, every store rip-relative:
    /// reserve_dedicated_arrow_column and use_outer_border false, the horizontal border and
    /// submenu overlap 0, item_vertical_margin 6, item_horizontal_border_padding 12, arrow_size
    /// 16, separator_height 17 and separator_spacing_height 4.
    menu_init: Regex,
    /// The same on the MenuConfig it is given, as Chromium 159 has it: every store from a
    /// register, the fields in the displacements.
    menu_init_this: Regex,
    /// What the constructor stores before it calls InitCommon(), which places the fields after
    /// those: icon_label_spacing 12, or from a call as Chrome 159 has it, footnote_vertical_margin
    /// 11, and corner_radius, from a call. Each field is found by any of its patterns.
    menu_layout: [(Regex, i64, i64); 4],
    /// The same from a register, icon_label_spacing from a call.
    menu_layout_this: [Regex; 3],
    /// InitCommon() takes the menus' font from TypographyProvider::GetFont(CONTEXT_MENU,
    /// STYLE_BODY_3), which sets it regular whatever the system font's weight; Nekoland's menus
    /// are medium, STYLE_BODY_3_MEDIUM, the next style, of the same size.
    menu_font: Regex,
    /// MenuConfig::instance(): if its guard is set, lea MenuConfig(%rip), %rax; ret.
    menu_instance: Regex,
    /// And where it is not: lea MenuConfig(%rip), %rdi; call MenuConfig::MenuConfig().
    menu_construct: Regex,
    /// The right of a row is GetTrailingPadding(), the row's border and item_horizontal_padding,
    /// as the left is; nothing tells them apart. So its read of item_horizontal_padding, the
    /// first thing after it calls instance(), is made of touchable_item_horizontal_padding,
    /// which only ChromeOS's menus read: call instance(); [mov %rax, %reg;] mov|add 0x34(%rax).
    menu_trailing: Regex,
    /// SubmenuView::CalculatePreferredSize() keeps a menu's rows as wide as its
    /// minimum_preferred_width_, less twice its insets, which are none: the gap at either side
    /// is its container's. Nothing sets it. Its read of it, the field after
    /// max_minor_text_width_, is made of touchable_menu_min_width, which only ChromeOS's menus
    /// read. It follows max_minor_text_width_ += item_horizontal_padding, after instance(): add
    /// 0x34(%reg), %reg; mov %reg, disp(%base); and is mov disp+4(%base), %reg, from any base.
    menu_minor: Regex,
    call: Regex,
    load: Regex,
    /// The row under the pointer is GTK's on Linux, NativeThemeGtk::PaintMenuItemBackground(),
    /// drawn into a bitmap the row's size at a scale of 1, which Chromium stretches to the
    /// screen's without smoothing: its corners come out in steps at 1.5 and 2. Chromium's own,
    /// NativeTheme::PaintMenuItemBackground(), draws the rounded row on the screen's pixels,
    /// item_corner_radius round, but leaves its edge unsmoothed: so GTK's jumps to it, and its
    /// cc::PaintFlags are set antialiased once made. Chromium's: cvtsi2ss 4(%r9), or mov
    /// 4(%r9), %reg, (the radius); call PaintFlags(); cmp $1, the state; the colour chosen,
    /// cmove; call *0x108(%rax).
    menu_hover: Regex,
    /// GTK's: push %rbp; mov %rsp, %rbp; push %r15, or a jmp over the first five bytes; then
    /// base::StrCat() of three pieces, and PaintWidget(..., false, true): the PaintWidget()
    /// PaintMenuPopupBackground() calls too, with (..., true, false).
    gtk_hover: Regex,
    gtk_popup_paint: Regex,
    /// PaintFlags::PaintFlags() followed by setAntiAlias(true) and setStyle(kFill_Style), which
    /// names the field antialiasing is bit 0 of: and $~0xc1, disp(%reg), %eax; inc %eax.
    antialias: Regex,
    /// AddGtkNativeColorMixer() returns at once unless the ColorProviderKey it is given is GTK's:
    /// cmp $1 (SystemTheme::kGtk), 0xc(%reg); je, to the rest.
    gtk_colours: Regex,
}

impl Patterns {
    fn new() -> Patterns {
        let re = |pattern: &str| Regex::new(&format!("(?s-u){pattern}")).expect("a valid pattern");
        Patterns {
            adwaita: re(
                r"\xc7[\x00-\x07]\x18\x00\x00\x00.{0,64}?\xf2\x0f\x10([\x05\x0d\x15\x1d\x25\x2d\x35\x3d])(.{4})[\xb8-\xbf](.{4})",
            ),
            rip_lea: re(r"[\x48\x4c]\x8d[\x05\x0d\x15\x1d\x25\x2d\x35\x3d]"),
            height_cmp: re(r"(\x41)?\x83([\xf8-\xff])\x11"),
            menu_init: re(concat!(
                r"\x66\xc7\x05(.{4})\x00\x00\x48\xc7\x05(.{4})\x00{4}",
                r"\xc7\x05(.{4})\x06\x00{3}\xc7\x05(.{4})\x0c\x00{3}\xc7\x05(.{4})\x10\x00{3}",
                r"\xc7\x05(.{4})\x11\x00{3}\xc7\x05(.{4})\x04\x00{3}\x5d\xc3"
            )),
            menu_init_this: re(concat!(
                r"\x66\xc7[\x80-\x87]\x89\x00{3}\x00\x00\x48\xc7[\x40-\x47]\x1c\x00{4}",
                r"\xc7[\x40-\x47]\x24\x06\x00{3}\xc7[\x40-\x47]\x3c\x0c\x00{3}\xc7[\x40-\x47]\x44\x10\x00{3}",
                r"\xc7[\x40-\x47]\x4c\x11\x00{3}\xc7[\x40-\x47]\x5c\x04\x00{3}"
            )),
            menu_layout: [
                (re(r"\xc7\x05(.{4})\x0c\x00{3}"), 0x8c, 4),
                (re(r"\xc7\x05(.{4})\x0b\x00{3}"), 0xc0, 4),
                (re(r"\x89\x05(.{4})"), 0xc8, 0),
                (re(r"\x89\x05(.{4})"), 0x8c, 0),
            ],
            menu_layout_this: [
                re(r"[\x89\xc7][\x80-\xbf]\x8c\x00{3}"),
                re(r"\xc7[\x80-\x87]\xc0\x00{3}\x0b\x00{3}"),
                re(r"\x89[\x80-\xbf]\xc8\x00{3}"),
            ],
            menu_font: re(r"\xbe\x0b\x00{3}\xba(.{4})"),
            menu_instance: re(r"(?:\x8a\x05.{4}\x84\xc0|\x80\x3d.{4}\x00)\x74.\x48\x8d\x05(.{4})\xc3"),
            menu_construct: re(r"\x48\x8d\x3d(.{4})\xe8(.{4})"),
            menu_trailing: re(
                r"\xe8(.{4})(?:[\x48\x49]\x89[\xc0-\xc7])?[\x8b\x03][\x40\x48\x50\x58\x60\x68\x70\x78]([\x34\x38])",
            ),
            menu_minor: re(r"\x03([\x40-\x7f])\x34[\x40-\x4f]?\x89([\x80-\xbf])(.{4})"),
            call: re(r"\xe8(.{4})"),
            load: re(r"\x8b(.)"),
            menu_hover: re(concat!(
                r"(?:\xf3\x41\x0f\x2a\x41\x04|\x41\x8b[\x41\x49\x51\x59\x61\x69\x71\x79]\x04)",
                r".{0,64}?\xe8(.{4})\x41\x83[\xf8-\xff]\x01.{0,16}?\x0f\x44.{0,160}?\xff\x90\x08\x01\x00\x00"
            )),
            gtk_hover: re(
                r"(?:\x55\x48\x89\xe5\x41|\xe9(.{4}))\x57.{0,192}?\xba\x03\x00{3}.{0,160}?\x31\xc9\x41\xb8\x01\x00{3}\xe8",
            ),
            gtk_popup_paint: re(r"\xb9\x01\x00{3}\x45\x31\xc0\xe8(.{4})"),
            antialias: re(r"\xe8(.{4})\xb8\x3e\xff\xff\xff\x41?\x23(?:\x44\x24|[\x40-\x47])(.)\xff\xc0"),
            gtk_colours: re(r"\x83[\x78-\x7f]\x0c\x01\x0f\x84(.{4})"),
        }
    }
}

/// A match, its groups' places from the start of the code.
struct Found {
    start: usize,
    end: usize,
    groups: Vec<Option<(usize, usize)>>,
}

impl Found {
    fn group(&self, i: usize) -> Option<(usize, usize)> {
        self.groups[i]
    }
    fn start_of(&self, i: usize) -> usize {
        self.groups[i].expect("a group that took part").0
    }
}

/// The code segment being changed, a copy of it, and where it is linked.
struct Code {
    out: Vec<u8>,
    vaddr: i64,
}

const PROLOGUE: &[u8] = b"\x55\x48\x89\xe5"; // push %rbp; mov %rsp, %rbp
const ALIGNED_CALL: &[u8] = b"\x48\x83\xec\x08"; // sub $8, %rsp

impl Code {
    fn find_all(&self, re: &Regex, lo: usize, hi: usize) -> Vec<Found> {
        let (lo, hi) = (lo.min(self.out.len()), hi.min(self.out.len()));
        if lo >= hi {
            return Vec::new();
        }
        re.captures_iter(&self.out[lo..hi])
            .map(|caps| {
                let whole = caps.get(0).expect("the whole match");
                Found {
                    start: lo + whole.start(),
                    end: lo + whole.end(),
                    groups: caps
                        .iter()
                        .skip(1)
                        .map(|g| g.map(|g| (lo + g.start(), lo + g.end())))
                        .collect(),
                }
            })
            .collect()
    }
    fn find_first(&self, re: &Regex, lo: usize, hi: usize) -> Option<Found> {
        self.find_all(re, lo, hi).into_iter().next()
    }
    fn i32_at(&self, at: usize) -> i32 {
        i32::from_le_bytes(self.out[at..at + 4].try_into().expect("four bytes"))
    }
    fn put_i32(&mut self, at: usize, value: i64) {
        self.out[at..at + 4].copy_from_slice(&(value as i32).to_le_bytes());
    }
    /// Where code at `at` is linked.
    fn address(&self, at: usize) -> i64 {
        self.vaddr + at as i64
    }
    /// What a rip-relative displacement at `at`, of an instruction ending `after` past it,
    /// reaches.
    fn target(&self, at: usize, after: usize) -> i64 {
        self.address(at + after) + i64::from(self.i32_at(at))
    }
    /// The last place of `needle` that lies wholly within lo..hi.
    fn rfind(&self, needle: &[u8], lo: usize, hi: usize) -> Option<usize> {
        let (lo, hi) = (lo.min(self.out.len()), hi.min(self.out.len()));
        (lo..hi.saturating_sub(needle.len() - 1))
            .rev()
            .find(|&at| self.out[at..].starts_with(needle))
    }
    fn contains(&self, needle: &[u8], lo: usize, hi: usize) -> bool {
        self.rfind(needle, lo, hi).is_some()
    }
    /// The calls near the function at `func_at` of it, or of a hook added here that calls it:
    /// (where the call is, where the hook is if it is through one).
    fn calls_of(&self, func_at: usize) -> Vec<(usize, Option<usize>)> {
        let func = self.address(func_at);
        let (lo, hi) = (
            func_at.saturating_sub(0x100000),
            (func_at + 0x100000).min(self.out.len() - 5),
        );
        let mut calls = Vec::new();
        for at in lo..hi {
            if self.out[at] != 0xe8 || (at >= 4 && &self.out[at - 4..at] == ALIGNED_CALL) {
                continue;
            }
            let target = self.target(at + 1, 4);
            if target == func {
                calls.push((at, None));
                continue;
            }
            let hook_at = target - self.vaddr;
            if hook_at < 0 || hook_at as usize + 16 >= self.out.len() {
                continue;
            }
            let hook_at = hook_at as usize;
            if self.out[hook_at..].starts_with(b"\x48\x83\xec\x08\xe8") && self.target(hook_at + 5, 4) == func
            {
                calls.push((at, Some(hook_at)));
            }
        }
        calls
    }
    /// Where `size` bytes of added code go, in padding between functions, nearest after `near`.
    fn room_for(&self, near: usize, size: usize) -> Result<usize, String> {
        let wanted = (size + 15).max(48);
        let run_from = |lo: usize| {
            let mut run = 0;
            for at in lo..self.out.len() {
                run = if self.out[at] == 0xcc { run + 1 } else { 0 };
                if run == wanted {
                    return Some(at + 1 - wanted);
                }
            }
            None
        };
        let start = run_from(near)
            .or_else(|| run_from(0))
            .ok_or("no room in Electron for the added instructions")?;
        Ok((start + 15) & !15)
    }
    fn write(&mut self, at: usize, code: &[u8]) {
        self.out[at..at + code.len()].copy_from_slice(code);
    }
    fn fill(&mut self, at: usize, size: usize) {
        self.out[at..at + size].fill(0xcc);
    }
}

fn rel32(from_end: i64, target: i64) -> [u8; 4] {
    ((target - from_end) as i32).to_le_bytes()
}

/// Code at `at` that calls `func` with the stack aligned, as a hook, called itself, must.
fn call_aligned(at: i64, func: i64) -> Vec<u8> {
    let mut code = ALIGNED_CALL.to_vec();
    code.push(0xe8);
    code.extend(rel32(at + 9, func));
    code.extend(b"\x48\x83\xc4\x08"); // add $8, %rsp
    code
}

/// Calls DetectButtonStyle() for RedrawImages() and sets the end spacing of the style it
/// returns to (height - pill diameter) / 2 - margin, at least 0.
fn hook_code(at: i64, detect: i64, reg: u8) -> Vec<u8> {
    let mut code = call_aligned(at, detect);
    if reg >= 8 {
        code.push(0x44);
    }
    code.extend([0x89, 0xc1 | (reg & 7) << 3]); // mov height, %ecx
    code.extend(b"\x2b\x08"); // sub (%rax), %ecx: the pill diameter
    code.extend(b"\xd1\xf9"); // sar %ecx
    code.extend(b"\x2b\x48\x04"); // sub 4(%rax), %ecx: the button margin
    code.extend(b"\x79\x02\x31\xc9"); // jns +2; xor %ecx, %ecx
    code.extend(b"\x89\x48\x0c"); // mov %ecx, 12(%rax): the end spacing
    code.push(0xc3);
    code
}

/// Calls InitCommon() for MenuConfig's constructor, then sets Nekoland's menus in the
/// MenuConfig at `config`.
fn menu_hook_code(at: i64, init: i64, config: i64) -> Vec<u8> {
    let mut code = call_aligned(at, init);
    code.extend(b"\x48\x8d\x05"); // lea config+MENU_BASE(%rip), %rax
    code.extend(rel32(at + code.len() as i64 + 4, config + MENU_BASE));
    for (field, size, value) in nekoland_menu() {
        let disp = (field - MENU_BASE) as u8;
        if size == 1 {
            code.extend([0xc6, 0x40, disp, value as u8]); // movb $value, disp(%rax)
        } else {
            code.extend([0xc7, 0x40, disp]); // movl $value, disp(%rax)
            code.extend(value.to_le_bytes());
        }
    }
    code.push(0xc3);
    code
}

/// Makes PaintFlags for PaintMenuItemBackground(), then sets them antialiased.
fn hover_hook_code(at: i64, flags: i64, field: u8) -> Vec<u8> {
    let mut code = vec![0x57, 0xe8]; // push %rdi: the flags, and the stack aligned for the call
    code.extend(rel32(at + 6, flags));
    code.extend([0x5f, 0x80, 0x4f, field, 0x01, 0xc3]); // pop %rdi; orb $1, field(%rdi); ret
    code
}

/// The changes that set Electron's window buttons and menus as Nekoland's in `image`; none when
/// it has neither, or has them already.
pub fn changes(image: &Image) -> Result<Vec<Change>, String> {
    let Some(text) = image
        .segments
        .iter()
        .filter(|s| s.flags & EXECUTABLE != 0)
        .max_by_key(|s| s.bytes.len())
    else {
        return Ok(Vec::new());
    };
    let patterns = Patterns::new();
    let mut code = Code {
        out: text.bytes.to_vec(),
        vaddr: text.vaddr as i64,
    };
    // The menus go second, so their hook finds the padding the buttons' left.
    patch_buttons(image, &patterns, &mut code)?;
    if patch_menus(&patterns, &mut code)? {
        patch_menu_hover(&patterns, &mut code)?;
        patch_gtk_colours(image, &patterns, &mut code);
    }
    Ok(differences(text.bytes, &code.out, text.vaddr))
}

/// The runs of bytes that differ, where they are linked.
fn differences(before: &[u8], after: &[u8], vaddr: usize) -> Vec<Change> {
    let mut changes = Vec::new();
    let mut at = 0;
    while at < before.len() {
        if before[at] == after[at] {
            at += 1;
            continue;
        }
        let end = (at..before.len())
            .find(|&end| before[end] == after[end])
            .unwrap_or(before.len());
        changes.push((vaddr + at, before[at..end].to_vec(), after[at..end].to_vec()));
        at = end;
    }
    changes
}

/// The bytes linked at `address`, in whichever segment has them.
fn read<'a>(image: &Image<'a>, address: i64, len: usize) -> Option<&'a [u8]> {
    let address = usize::try_from(address).ok()?;
    image.segments.iter().find_map(|s| {
        let at = address.checked_sub(s.vaddr)?;
        s.bytes.get(at..at + len)
    })
}

/// Where `text` is linked as a string of its own, a NUL before and after it.
fn find_strings(image: &Image, text: &[u8]) -> Vec<i64> {
    let bounded = [b"\0", text, b"\0"].concat();
    image
        .segments
        .iter()
        .flat_map(|s| {
            s.bytes
                .windows(bounded.len())
                .enumerate()
                .filter(|(_, w)| *w == bounded)
                .map(|(at, _)| (s.vaddr + at + 1) as i64)
        })
        .collect()
}

/// Where `value` is linked in a segment that is only read, for a movsd to load.
fn find_constant(image: &Image, value: &[u8]) -> Option<i64> {
    image
        .segments
        .iter()
        .filter(|s| s.flags & (WRITABLE | EXECUTABLE) == 0)
        .find_map(|s| {
            let from = image.headers_end.saturating_sub(s.vaddr).min(s.bytes.len());
            let at = s.bytes[from..].windows(value.len()).position(|w| w == value)?;
            Some((s.vaddr + from + at) as i64)
        })
}

/// Sets Electron's Adwaita buttons as Nekoland's; false when it has no such buttons.
fn patch_buttons(image: &Image, patterns: &Patterns, code: &mut Code) -> Result<bool, String> {
    let breeze = find_strings(image, b"Breeze");
    if breeze.is_empty() {
        return Ok(false);
    }
    let mut sites = Vec::new();
    for lea in code.find_all(&patterns.rip_lea, 0, code.out.len()) {
        if lea.start + 7 > code.out.len() || !breeze.contains(&code.target(lea.start + 3, 4)) {
            continue;
        }
        if let Some(m) = code.find_first(&patterns.adwaita, lea.end, lea.end + 0x60) {
            sites.push((m, lea.start));
        }
    }
    let (m, lea_at) = match sites.len() {
        0 => return Ok(false),
        1 => sites.remove(0),
        _ => return Err("more than one place looks like Electron's button style".into()),
    };
    let (disp_at, end_at) = (m.start_of(1), m.start_of(2));
    let loaded = read(image, code.target(disp_at, 4), 8)
        .ok_or("the button spacing is loaded from outside the file")?;
    let margin = i32::from_le_bytes(loaded[..4].try_into().expect("four bytes"));
    let inter = i32::from_le_bytes(loaded[4..].try_into().expect("four bytes"));
    let end = code.i32_at(end_at);
    let known = [ELECTRON, NEKOLAND]
        .iter()
        .any(|s| (s.margin, s.inter) == (margin, inter));
    if !known || !(0..=64).contains(&end) {
        return Err(format!("unexpected button spacing {margin}, {inter}, {end}"));
    }
    let mut spacing = NEKOLAND.margin.to_le_bytes().to_vec();
    spacing.extend(NEKOLAND.inter.to_le_bytes());
    let constant = find_constant(image, &spacing).ok_or("no constant to load the new spacing from")?;
    code.put_i32(disp_at, constant - code.address(disp_at + 4));
    code.put_i32(end_at, NEKOLAND.end.into());

    // DetectButtonStyle() itself, and RedrawImages()'s call of it, or of the hook.
    let detect_at = code
        .rfind(PROLOGUE, lea_at.saturating_sub(0x80), lea_at)
        .ok_or("DetectButtonStyle() not found")?;
    let detect = code.address(detect_at);
    let mut calls = Vec::new();
    for (at, hooked) in code.calls_of(detect_at) {
        let Some(cmp) = code.find_first(&patterns.height_cmp, at + 5, at + 0x60) else {
            continue;
        };
        let reg = (code.out[cmp.start_of(1)] & 7) + if cmp.group(0).is_some() { 8 } else { 0 };
        // `mov %esi, %reg`: the height, RedrawImages()'s first argument after `this`.
        let mut took = if reg >= 8 { vec![0x41] } else { Vec::new() };
        took.extend([0x89, 0xf0 | (reg & 7)]);
        if CALLEE_SAVED.contains(&reg) && code.contains(&took, at.saturating_sub(0x80), at) {
            calls.push((at, reg, hooked));
        }
    }
    let [(call_at, reg, hooked)] = calls[..] else {
        return Err("RedrawImages()'s call of DetectButtonStyle() not found".into());
    };
    let size = hook_code(0, 0, reg).len();
    if let Some(hooked) = hooked {
        code.fill(hooked, size);
    }
    let hook_at = match hooked {
        Some(hooked) => hooked,
        None => code.room_for(detect_at, size)?,
    };
    let hook = hook_code(code.address(hook_at), detect, reg);
    code.write(hook_at, &hook);
    code.put_i32(call_at + 1, hook_at as i64 - (call_at as i64 + 5));
    Ok(true)
}

/// Where CalculatePreferredSize() reads minimum_preferred_width_, or touchable_menu_min_width
/// in its place: (where its opcode is, its length from there, the register's low three bits,
/// whether it is changed already). A REX before it is left as it is: it keeps the register's
/// high bit, and a base's means nothing to a rip-relative read.
fn min_width_read(
    patterns: &Patterns,
    code: &Code,
    near: (usize, usize),
    instance: &[i64],
    config: i64,
) -> Vec<(usize, usize, u8, bool)> {
    let mut found = Vec::new();
    for m in code.find_all(&patterns.menu_minor, near.0, near.1) {
        let lo = m.start.saturating_sub(0x20);
        let after_instance = code
            .find_all(&patterns.call, lo, m.start)
            .iter()
            .any(|c| instance.contains(&code.target(c.start_of(0), 4)));
        // Neither through a SIB byte, which would move the displacement.
        let plain = |modrm: u8| modrm & 7 != 4;
        if !after_instance || !plain(code.out[m.start_of(0)]) || !plain(code.out[m.start_of(1)]) {
            continue;
        }
        let disp = code.i32_at(m.start_of(2)) + 4;
        for r in code.find_all(&patterns.load, m.end, m.end + 0x80) {
            let (at, modrm) = (r.start, code.out[r.start_of(0)]);
            let reg = modrm >> 3 & 7;
            if modrm >> 6 == 2 {
                // Chromium's: mov disp(%base), %reg, through a SIB byte of no index for r12.
                let sib = modrm & 7 == 4;
                if sib && code.out.get(at + 2) != Some(&0x24) {
                    continue;
                }
                let length = if sib { 7 } else { 6 };
                if at + length <= code.out.len() && code.i32_at(at + length - 4) == disp {
                    found.push((at, length, reg, false));
                }
            } else if modrm & 0xc7 == 5
                && at + 6 <= code.out.len()
                && code.target(at + 2, 4) == config + MENU_MIN_WIDTH
            {
                found.push((at, 6, reg, true));
            }
        }
    }
    found
}

/// Where the static MenuConfig is: from InitCommon()'s stores into it, or, when they are made
/// on the MenuConfig it is given, as the one instance() makes with the constructor that calls
/// InitCommon().
fn menu_config_at(
    patterns: &Patterns,
    code: &Code,
    init: &Found,
    this_form: bool,
    near: (usize, usize),
    init_calls: &[(usize, Option<usize>)],
) -> Result<i64, String> {
    if this_form {
        let mut made: Vec<i64> = Vec::new();
        for i in code.find_all(&patterns.menu_instance, near.0, near.1) {
            let config = code.target(i.start_of(0), 4);
            let constructs = code
                .find_all(&patterns.menu_construct, i.end, i.end + 0x40)
                .iter()
                .any(|c| {
                    let constructor = code.target(c.start_of(1), 4);
                    code.target(c.start_of(0), 4) == config
                        && init_calls
                            .iter()
                            .any(|&(at, _)| (constructor..constructor + 0x300).contains(&code.address(at)))
                });
            if constructs && !made.contains(&config) {
                made.push(config);
            }
        }
        let [config] = made[..] else {
            return Err("Chromium's MenuConfig not found".into());
        };
        return Ok(config);
    }
    // Each store's address is from the end of its instruction, after the value.
    let stores: Vec<i64> = (0..MENU_INIT_FIELDS.len())
        .map(|i| code.target(init.start_of(i), if i == 0 { 6 } else { 8 }))
        .collect();
    let config = stores[1] - MENU_INIT_FIELDS[1];
    if stores
        .iter()
        .zip(MENU_INIT_FIELDS)
        .any(|(at, field)| at - config != field)
    {
        return Err("Chromium's MenuConfig is laid out otherwise".into());
    }
    Ok(config)
}

/// Sets Chromium's menus as Nekoland's; false when it has no MenuConfig to set.
fn patch_menus(patterns: &Patterns, code: &mut Code) -> Result<bool, String> {
    let mut sites: Vec<_> = code.find_all(&patterns.menu_init, 0, code.out.len());
    let this_form = sites.is_empty();
    if this_form {
        sites = code.find_all(&patterns.menu_init_this, 0, code.out.len());
    }
    let m = match sites.len() {
        0 => return Ok(false),
        1 => sites.remove(0),
        _ => return Err("more than one place looks like Chromium's menu measures".into()),
    };

    // InitCommon() itself, and the constructor's call of it, or of the hook.
    let init_at = code
        .rfind(PROLOGUE, m.start.saturating_sub(0x80), m.start)
        .ok_or("MenuConfig::InitCommon() not found")?;
    let init = code.address(init_at);
    let fonts = code.find_all(&patterns.menu_font, init_at, m.start);
    let [font] = &fonts[..] else {
        return Err("the menus' font not found in MenuConfig::InitCommon()".into());
    };
    let font_at = font.start_of(0);
    let near = (init_at.saturating_sub(0x100000), init_at + 0x100000);
    let init_calls = code.calls_of(init_at);
    let config = menu_config_at(patterns, code, &m, this_form, near, &init_calls)?;
    let instance: Vec<i64> = code
        .find_all(&patterns.menu_instance, near.0, near.1)
        .iter()
        .filter(|i| code.target(i.start_of(0), 4) == config)
        .map(|i| code.address(i.start))
        .collect();
    let trailing: Vec<usize> = code
        .find_all(&patterns.menu_trailing, near.0, near.1)
        .iter()
        .filter(|t| instance.contains(&code.target(t.start_of(0), 4)))
        .map(|t| t.start_of(1))
        .collect();
    let [trailing] = trailing[..] else {
        return Err("the right of Chromium's menu rows not found".into());
    };
    let widths = min_width_read(patterns, code, near, &instance, config);
    let [(width_at, length, reg, width_changed)] = widths[..] else {
        return Err("the width of Chromium's menus not found".into());
    };

    let stored_before = |call_at: usize, (pattern, field, imm): &(Regex, i64, i64)| {
        code.find_all(pattern, call_at.saturating_sub(0x200), call_at)
            .iter()
            .any(|s| code.target(s.start_of(0), 4) + imm == config + field)
    };
    let stored_from_register = |call_at: usize, pattern: &Regex| {
        !code
            .find_all(pattern, call_at.saturating_sub(0x200), call_at)
            .is_empty()
    };
    let calls: Vec<_> = init_calls
        .into_iter()
        .filter(|&(at, _)| {
            if this_form {
                patterns
                    .menu_layout_this
                    .iter()
                    .all(|layout| stored_from_register(at, layout))
            } else {
                MENU_LAYOUT_FIELDS.iter().all(|&field| {
                    patterns
                        .menu_layout
                        .iter()
                        .filter(|layout| layout.1 == field)
                        .any(|layout| stored_before(at, layout))
                })
            }
        })
        .collect();
    let [(call_at, hooked)] = calls[..] else {
        return Err("MenuConfig's call of InitCommon() not found".into());
    };
    let size = menu_hook_code(0, 0, 0).len();
    // The font is medium exactly while the hook is in.
    let body_3 = code.i32_at(font_at) - i32::from(hooked.is_some());
    if let Some(hooked) = hooked {
        code.fill(hooked, size);
    }
    code.put_i32(font_at, i64::from(body_3) + 1);
    code.out[trailing] = 0x38;
    if !width_changed {
        // mov field(%rip), %reg, and nop where Chromium's was longer.
        let mut read = vec![0x8b, reg << 3 | 5];
        read.extend(rel32(code.address(width_at + 6), config + MENU_MIN_WIDTH));
        read.resize(length, 0x90);
        code.write(width_at, &read);
    }
    let hook_at = match hooked {
        Some(hooked) => hooked,
        None => code.room_for(init_at, size)?,
    };
    let hook = menu_hook_code(code.address(hook_at), init, config);
    code.write(hook_at, &hook);
    code.put_i32(call_at + 1, hook_at as i64 - (call_at as i64 + 5));
    Ok(true)
}

/// Has the row under the pointer drawn by Chromium, smoothed; false where not found as it
/// should be, and the rows are then GTK's, as Chromium draws them.
fn patch_menu_hover(patterns: &Patterns, code: &mut Code) -> Result<bool, String> {
    let found = code.find_all(&patterns.menu_hover, 0, code.out.len());
    let [m] = &found[..] else {
        return Ok(false);
    };
    let Some(base_at) = code.rfind(PROLOGUE, m.start.saturating_sub(0x40), m.start) else {
        return Ok(false);
    };
    let call_at = m.start_of(0) - 1;
    let target = code.target(call_at + 1, 4);
    // PaintFlags(), as the code that sets flags antialiased calls it most; the first found of
    // as many.
    let mut made: Vec<((i64, u8), usize)> = Vec::new();
    for a in code.find_all(&patterns.antialias, 0, code.out.len()) {
        let key = (code.target(a.start_of(0), 4), code.out[a.start_of(1)]);
        match made.iter_mut().find(|(k, _)| *k == key) {
            Some((_, count)) => *count += 1,
            None => made.push((key, 1)),
        }
    }
    let Some(&((paint_flags, field), _)) = made.iter().rev().max_by_key(|(_, count)| *count) else {
        return Ok(false);
    };
    let size = hover_hook_code(0, 0, 0).len();
    // Called through the hook already, which is made again.
    let hooked = if target == paint_flags {
        None
    } else {
        let is_hook = |at: usize| {
            at + size <= code.out.len()
                && code.out[at..].starts_with(b"\x57\xe8")
                && code.target(at + 2, 4) == paint_flags
        };
        match usize::try_from(target - code.vaddr)
            .ok()
            .filter(|&at| is_hook(at))
        {
            Some(at) => Some(at),
            None => return Ok(false),
        }
    };
    let base = code.address(base_at);
    let mut gtk = Vec::new();
    for g in code.find_all(
        &patterns.gtk_hover,
        base_at.saturating_sub(0x4000000),
        base_at + 0x4000000,
    ) {
        if g.group(0).is_some_and(|(s, _)| code.target(s, 4) != base) {
            continue;
        }
        let paint_widget = code.target(g.end, 4);
        let near = (paint_widget - code.vaddr).max(0) as usize;
        if code
            .find_all(
                &patterns.gtk_popup_paint,
                near.saturating_sub(0x2000),
                near + 0x2000,
            )
            .iter()
            .any(|p| code.target(p.start_of(0), 4) == paint_widget)
        {
            gtk.push(g.start);
        }
    }
    let [gtk_at] = gtk[..] else {
        return Ok(false);
    };
    if let Some(hooked) = hooked {
        code.fill(hooked, size);
    }
    let hook_at = match hooked {
        Some(hooked) => hooked,
        None => code.room_for(base_at, size)?,
    };
    let hook = hover_hook_code(code.address(hook_at), paint_flags, field);
    code.write(hook_at, &hook);
    code.put_i32(call_at + 1, hook_at as i64 - (call_at as i64 + 5));
    let mut jump = vec![0xe9];
    jump.extend(rel32(code.address(gtk_at + 5), base));
    code.write(gtk_at, &jump);
    Ok(true)
}

/// Adds GTK's colours to every window of owl's: AddGtkNativeColorMixer(), the one function that
/// reads "button.text-button:disabled", jumps past its check of the window's theme. Left as it
/// is where the program is not owl's, or the check is not found as it should be.
fn patch_gtk_colours(image: &Image, patterns: &Patterns, code: &mut Code) {
    if find_strings(image, b"owl-electron-scheme-replay").is_empty() {
        return;
    }
    let disabled = find_strings(image, b"button.text-button:disabled");
    let mut checks: Vec<Found> = Vec::new();
    for lea in code.find_all(&patterns.rip_lea, 0, code.out.len()) {
        if lea.start + 7 > code.out.len() || !disabled.contains(&code.target(lea.start + 3, 4)) {
            continue;
        }
        let Some(start) = code.rfind(PROLOGUE, lea.start.saturating_sub(0x1000), lea.start) else {
            continue;
        };
        if let Some(check) = code.find_first(&patterns.gtk_colours, start, start + 0x40) {
            if checks.iter().all(|c| c.start != check.start) {
                checks.push(check);
            }
        }
    }
    let [check] = &checks[..] else {
        return;
    };
    // jmp to the rest, and nop where the check was longer.
    let mut jump = vec![0xe9];
    jump.extend(rel32(
        code.address(check.start + 5),
        code.target(check.start_of(0), 4),
    ));
    jump.resize(check.end - check.start, 0x90);
    code.write(check.start, &jump);
}

/// A small executable laid out as Electron's code is: the Adwaita button style, the call that
/// redraws the buttons, MenuConfig's constructor and InitCommon(), the rows' painting, and
/// padding for the hooks.
#[cfg(test)]
mod tests {
    use super::*;

    const TEXT_OFF: usize = 0x200;
    const TEXT_ADDR: usize = 0x1200; // the code is linked 0x1000 past its place in the file
    const TEXT_SIZE: usize = 0x500;
    const HEADERS_END: usize = 0x40 + 2 * 56;
    const BREEZE: usize = 0x101;
    const ELECTRON_SPACING: usize = 0x110;
    const NEKOLAND_SPACING: usize = 0x118;
    const DETECT: usize = 0x200;
    const CONSTRUCTOR: usize = 0x240;
    const REDRAW: usize = 0x260;
    const CAVE: usize = 0x270;
    const INSTANCE: usize = 0x300;
    const TRAILING: usize = 0x320;
    const PREFERRED: usize = 0x340;
    const INIT: usize = 0x380;
    const MENU_CONSTRUCTOR: usize = 0x3e0;
    const MENU_CAVE: usize = 0x400;
    /// minimum_preferred_width_'s read, in CalculatePreferredSize().
    const MIN_WIDTH_READ: usize = PREFERRED + 30;
    /// The rows' painting: Chromium's, GTK's, GTK's PaintWidget(), PaintMenuPopupBackground()'s
    /// call of it, cc::PaintFlags::PaintFlags(), and flags made antialiased.
    const HOVER: usize = 0x500;
    const GTK_HOVER: usize = 0x540;
    const PAINT_WIDGET: usize = 0x580;
    const POPUP: usize = 0x590;
    const PAINT_FLAGS: usize = 0x5b0;
    const ANTIALIASED: usize = 0x5c0;
    /// The static MenuConfig, outside the file.
    const CONFIG: usize = 0x9000;
    /// The style InitCommon() asks the menus' font in, Electron 44's.
    const FONT: usize = INIT + 10;
    const BODY_3: i32 = 0x101c;
    /// The string that marks owl, the one AddGtkNativeColorMixer() reads, and that function:
    /// its check of the window's theme and the rest.
    const OWL: usize = 0x141;
    const DISABLED: usize = 0x171;
    const GTK_MIXER: usize = 0x600;
    const GTK_CHECK: usize = GTK_MIXER + 11;
    const GTK_REST: usize = GTK_MIXER + 30;

    /// Where code at `at` in the file is linked.
    fn linked(at: usize) -> usize {
        at - TEXT_OFF + TEXT_ADDR
    }

    /// A rip-relative displacement from the file offset an instruction ends at.
    fn rel(at_end: usize, target: usize) -> [u8; 4] {
        rel32(linked(at_end) as i64, target as i64)
    }

    fn put(file: &mut [u8], at: usize, code: &[u8]) {
        file[at..at + code.len()].copy_from_slice(code);
    }

    fn i32_at(file: &[u8], at: usize) -> i32 {
        i32::from_le_bytes(file[at..at + 4].try_into().unwrap())
    }

    /// A rip-relative store at `at` into MenuConfig's `field`.
    fn store(at: usize, opcode: &[u8], field: usize, imm: &[u8]) -> Vec<u8> {
        let mut code = opcode.to_vec();
        code.extend(rel(at + opcode.len() + 4 + imm.len(), CONFIG + field));
        code.extend(imm);
        code
    }

    /// MenuConfig::InitCommon() and the constructor that calls it, and the rows' painting, as
    /// Electron 44 has them.
    fn menu_config(file: &mut [u8]) {
        let mut code = PROLOGUE.to_vec();
        code.extend(b"\xbe\x0b\0\0\0\xba"); // GetFont(CONTEXT_MENU, STYLE_BODY_3)'s
        code.extend(BODY_3.to_le_bytes());
        let stores: [(&[u8], usize, &[u8]); 7] = [
            (b"\x66\xc7\x05", 0x89, b"\0\0"),
            (b"\x48\xc7\x05", 0x1c, &[0; 4]),
            (b"\xc7\x05", 0x24, &6i32.to_le_bytes()),
            (b"\xc7\x05", 0x3c, &12i32.to_le_bytes()),
            (b"\xc7\x05", 0x44, &16i32.to_le_bytes()),
            (b"\xc7\x05", 0x4c, &17i32.to_le_bytes()),
            (b"\xc7\x05", 0x5c, &4i32.to_le_bytes()),
        ];
        for (opcode, field, imm) in stores {
            code.extend(store(INIT + code.len(), opcode, field, imm));
        }
        code.extend(b"\x5d\xc3"); // pop %rbp; ret
        put(file, INIT, &code);

        let mut code = Vec::new();
        let stores: [(&[u8], usize, &[u8]); 3] = [
            (b"\xc7\x05", 0x8c, &12i32.to_le_bytes()),
            (b"\xc7\x05", 0xc0, &11i32.to_le_bytes()),
            (b"\x89\x05", 0xc8, b""),
        ];
        for (opcode, field, imm) in stores {
            code.extend(store(MENU_CONSTRUCTOR + code.len(), opcode, field, imm));
        }
        let at = MENU_CONSTRUCTOR + code.len();
        code.push(0xe8);
        code.extend(rel(at + 5, linked(INIT)));
        code.push(0xc3);
        put(file, MENU_CONSTRUCTOR, &code);

        let mut code = b"\x8a\x05".to_vec(); // mov its guard, %al
        code.extend(rel(INSTANCE + 6, CONFIG - 8));
        code.extend(b"\x84\xc0\x74\x05"); // test %al, %al; je
        code.extend(b"\x48\x8d\x05"); // lea MenuConfig, %rax; ret
        code.extend(rel(INSTANCE + 17, CONFIG));
        code.push(0xc3);
        put(file, INSTANCE, &code);

        // GetTrailingPadding(), inlined: instance(); mov %rax, %r15; mov 0x34(%rax), %ebx
        let mut code = vec![0xe8];
        code.extend(rel(TRAILING + 5, linked(INSTANCE)));
        code.extend(b"\x49\x89\xc7\x8b\x58\x34\xc3");
        put(file, TRAILING, &code);

        // CalculatePreferredSize(), as Electron 44 has it: max_minor_text_width_ (0x360) +=
        // item_horizontal_padding, then minimum_preferred_width_ (0x364) less twice the insets.
        let mut code = vec![0xe8];
        code.extend(rel(PREFERRED + 5, linked(INSTANCE)));
        code.extend(b"\x4c\x8b\x7d\xc0\x41\x8b\x8f\x60\x03\0\0\x85\xc9\x7e\x0a");
        code.extend(b"\x03\x48\x34\x41\x89\x8f\x60\x03\0\0");
        code.extend(b"\x41\x8b\x9f\x64\x03\0\0\x44\x29\xf3\x44\x29\xf3\xc3");
        put(file, PREFERRED, &code);

        // cvtsi2ss 4(%r9), %xmm0; mov %rbx, %rdi; PaintFlags(); the colour by the state;
        // drawRoundRect().
        let mut code = b"\x55\x48\x89\xe5\xf3\x41\x0f\x2a\x41\x04\x48\x89\xdf\xe8".to_vec();
        code.extend(rel(HOVER + code.len() + 4, linked(PAINT_FLAGS)));
        code.extend(b"\x41\x83\xfc\x01\xb8\x77\x01\0\0\xbe\x6c\x01\0\0\x0f\x44\xf0");
        code.extend(b"\x49\x8b\x06\xff\x90\x08\x01\0\0\x5d\xc3");
        put(file, HOVER, &code);

        // StrCat(3); PaintWidget(..., false, true)
        let mut code = b"\x55\x48\x89\xe5\x41\x57\xba\x03\0\0\0\x31\xc9\x41\xb8\x01\0\0\0\xe8".to_vec();
        code.extend(rel(GTK_HOVER + code.len() + 4, linked(PAINT_WIDGET)));
        code.extend(b"\x41\x5f\x5d\xc3");
        put(file, GTK_HOVER, &code);
        put(file, PAINT_WIDGET, b"\x55\x48\x89\xe5\x5d\xc3");
        let mut code = b"\xb9\x01\0\0\0\x45\x31\xc0\xe8".to_vec(); // true, false
        code.extend(rel(POPUP + 13, linked(PAINT_WIDGET)));
        code.push(0xc3);
        put(file, POPUP, &code);
        file[PAINT_FLAGS] = 0xc3;
        let mut code = vec![0xe8];
        code.extend(rel(ANTIALIASED + 5, linked(PAINT_FLAGS)));
        code.extend(b"\xb8\x3e\xff\xff\xff\x41\x23\x44\x24\x18\xff\xc0\xc3"); // and 0x18(%r12), %eax; inc %eax
        put(file, ANTIALIASED, &code);
    }

    /// The same as Chromium 159 has them: InitCommon() and the constructor on the MenuConfig
    /// they are given (in %rbx), instance()'s guard compared in memory, the width read from
    /// another register than it is stored from, through a SIB byte, and the radius loaded, not
    /// converted, before the rows' PaintFlags are made.
    fn chromium_159(file: &mut [u8]) {
        file[INSTANCE..TRAILING].fill(0xcc);
        file[PREFERRED..MENU_CAVE].fill(0xcc);
        let mut code = PROLOGUE.to_vec();
        code.extend(b"\xbe\x0b\0\0\0\xba"); // GetFont(CONTEXT_MENU, STYLE_BODY_3)'s
        code.extend(BODY_3.to_le_bytes());
        code.extend(b"\x66\xc7\x83\x89\0\0\0\0\0\x48\xc7\x43\x1c\0\0\0\0\xc7\x43\x24\x06\0\0\0");
        code.extend(
            b"\xc7\x43\x3c\x0c\0\0\0\xc7\x43\x44\x10\0\0\0\xc7\x43\x4c\x11\0\0\0\xc7\x43\x5c\x04\0\0\0",
        );
        code.extend(b"\x5d\xc3");
        put(file, INIT, &code);

        // icon_label_spacing and corner_radius from calls, footnote_vertical_margin 11.
        let mut code = b"\x89\x83\x8c\0\0\0\xc7\x83\xc0\0\0\0\x0b\0\0\0\x89\x83\xc8\0\0\0\xe8".to_vec();
        code.extend(rel(MENU_CONSTRUCTOR + 27, linked(INIT)));
        code.push(0xc3);
        put(file, MENU_CONSTRUCTOR, &code);

        let mut code = b"\x80\x3d".to_vec(); // cmpb $0, its guard
        code.extend(rel(INSTANCE + 7, CONFIG - 8));
        code.extend(b"\0\x74\x08\x48\x8d\x05"); // je; lea MenuConfig, %rax; ret
        code.extend(rel(INSTANCE + 16, CONFIG));
        code.extend(b"\xc3\x48\x8d\x3d"); // lea MenuConfig, %rdi; call MenuConfig::MenuConfig()
        code.extend(rel(INSTANCE + 24, CONFIG));
        code.push(0xe8);
        code.extend(rel(INSTANCE + 29, linked(MENU_CONSTRUCTOR)));
        code.push(0xc3);
        put(file, INSTANCE, &code);

        // instance(); mov %rax, %r13; add 0x34(%r13), %eax; mov %eax, 0x35c(%rcx);
        // mov 0x360(%r12), %eax
        let mut code = vec![0xe8];
        code.extend(rel(PREFERRED + 5, linked(INSTANCE)));
        code.extend(b"\x49\x89\xc5\x41\x03\x45\x34\x89\x81\x5c\x03\0\0\x41\x8b\x84\x24\x60\x03\0\0\xc3");
        put(file, PREFERRED, &code);

        put(file, HOVER + 4, b"\x41\x8b\x41\x04\x90\x90"); // mov 4(%r9), %eax
    }

    /// AddGtkNativeColorMixer(), as owl has it, in an executable that is owl's or not.
    fn gtk_colours(file: &mut [u8], owl: bool) {
        if owl {
            put(file, OWL - 1, b"\0owl-electron-scheme-replay\0");
        }
        put(file, DISABLED - 1, b"\0button.text-button:disabled\0");
        let mut code = PROLOGUE.to_vec();
        code.extend(b"\x48\x81\xec\x08\x03\0\0"); // sub $0x308, %rsp
        code.extend(b"\x83\x7e\x0c\x01\x0f\x84"); // cmpl $1, 0xc(%rsi); je the rest
        code.extend(rel(GTK_CHECK + 10, linked(GTK_REST)));
        code.extend(b"\x48\x81\xc4\x08\x03\0\0\x5d\xc3"); // add $0x308, %rsp; pop %rbp; ret
        code.extend(b"\x48\x8d\x05"); // lea "button.text-button:disabled", %rax
        code.extend(rel(GTK_REST + 7, DISABLED));
        code.push(0xc3);
        put(file, GTK_MIXER, &code);
    }

    fn electron(menus: bool) -> Vec<u8> {
        let mut file = vec![0; TEXT_OFF + TEXT_SIZE];
        put(&mut file, BREEZE - 1, b"\0Breeze\0");
        put(
            &mut file,
            ELECTRON_SPACING,
            &[5i32.to_le_bytes(), 3i32.to_le_bytes()].concat(),
        );
        put(
            &mut file,
            NEKOLAND_SPACING,
            &[0i32.to_le_bytes(), 8i32.to_le_bytes()].concat(),
        );
        file[TEXT_OFF..].fill(0xcc);
        let mut detect = PROLOGUE.to_vec();
        detect.extend(b"\x48\x8d\x15"); // lea "Breeze", %rdx
        detect.extend(rel(DETECT + 11, BREEZE));
        detect.extend(b"\xc7\x03\x18\x00\x00\x00"); // movl $24, (%rbx)
        detect.extend(b"\xf2\x0f\x10\x05"); // movsd margin and inter
        detect.extend(rel(DETECT + 25, ELECTRON_SPACING));
        detect.extend(b"\xb8\x05\x00\x00\x00"); // mov $5, %eax: the end spacing
        detect.extend(b"\x48\x89\xd8\x5d\xc3"); // mov %rbx, %rax; pop %rbp; ret
        put(&mut file, DETECT, &detect);
        let mut code = vec![0xe8];
        code.extend(rel(CONSTRUCTOR + 5, TEXT_ADDR));
        code.push(0xc3);
        put(&mut file, CONSTRUCTOR, &code);
        let mut redraw = b"\x41\x89\xf7\xe8".to_vec(); // mov %esi, %r15d: the title bar's height
        redraw.extend(rel(REDRAW + 8, TEXT_ADDR));
        redraw.extend(b"\x41\x83\xff\x11\xc3"); // cmp $0x11, %r15d; ret
        put(&mut file, REDRAW, &redraw);
        if menus {
            menu_config(&mut file);
        }
        file
    }

    fn changes_in(file: &[u8]) -> Vec<Change> {
        let image = Image {
            segments: vec![
                Segment {
                    flags: 4,
                    vaddr: 0,
                    bytes: &file[..TEXT_OFF],
                },
                Segment {
                    flags: 5,
                    vaddr: TEXT_ADDR,
                    bytes: &file[TEXT_OFF..],
                },
            ],
            headers_end: HEADERS_END,
        };
        changes(&image).unwrap()
    }

    /// `file` with the changes made, each on the bytes it expects.
    fn changed(file: &[u8]) -> Vec<u8> {
        let mut made = file.to_vec();
        for (at, before, after) in changes_in(file) {
            let at = at - TEXT_ADDR + TEXT_OFF;
            assert_eq!(made[at..at + before.len()], before);
            made[at..at + after.len()].copy_from_slice(&after);
        }
        made
    }

    /// MenuConfig's fields as the hook at `at` sets them, after it has called InitCommon().
    fn hook_stores(file: &[u8], mut at: usize) -> Vec<(usize, i32)> {
        assert_eq!(file[at..at + 5], *b"\x48\x83\xec\x08\xe8");
        assert_eq!(
            linked(at + 9) as i64 + i64::from(i32_at(file, at + 5)),
            linked(INIT) as i64
        );
        at += 13;
        assert_eq!(file[at..at + 3], *b"\x48\x8d\x05"); // lea, %rax
        let base = linked(at + 7) as i64 + i64::from(i32_at(file, at + 3)) - CONFIG as i64;
        at += 7;
        let mut fields = Vec::new();
        while file[at] != 0xc3 {
            let field = (base + i64::from(file[at + 2] as i8)) as usize;
            if file[at..at + 2] == *b"\xc6\x40" {
                fields.push((field, i32::from(file[at + 3] as i8))); // movb $imm8, disp8(%rax)
                at += 4;
            } else {
                assert_eq!(file[at..at + 2], *b"\xc7\x40"); // movl $imm32, disp8(%rax)
                fields.push((field, i32_at(file, at + 3)));
                at += 7;
            }
        }
        fields
    }

    #[test]
    fn sets_nekoland_spacing_and_hooks_the_redraw() {
        let before = electron(true);
        let after = changed(&before);
        assert_eq!(
            after[DETECT + 21..DETECT + 25],
            rel(DETECT + 25, NEKOLAND_SPACING)
        );
        assert_eq!(i32_at(&after, DETECT + 26), NEKOLAND.end);
        assert_eq!(after[REDRAW + 4..REDRAW + 8], rel(REDRAW + 8, linked(CAVE)));
        let code = hook_code(linked(CAVE) as i64, TEXT_ADDR as i64, 15);
        assert_eq!(after[CAVE..CAVE + code.len()], code);
        // The constructor's call is left alone.
        assert_eq!(
            after[CONSTRUCTOR..CONSTRUCTOR + 5],
            before[CONSTRUCTOR..CONSTRUCTOR + 5]
        );
    }

    #[test]
    fn sets_menus_as_nekolands_own() {
        let before = electron(true);
        let after = changed(&before);
        let call = MENU_CONSTRUCTOR + 26; // after the three stores
        assert_eq!(after[call], 0xe8);
        assert_eq!(after[call + 1..call + 5], rel(call + 5, linked(MENU_CAVE)));
        let stores = hook_stores(&after, MENU_CAVE);
        let field = |at: usize| stores.iter().find(|(f, _)| *f == at).unwrap().1;
        assert_eq!(field(0xc8), radius::MENU); // corner_radius
        assert_eq!((field(0x14), field(0x18)), (radius::MENU_GAP, 1)); // the gap above and below
        assert_eq!(field(0x1c), radius::MENU_GAP); // and at the sides
        assert_eq!(field(0x2c), menu_size::ROW_HEIGHT);
        assert_eq!(field(0x98), radius::INNER); // a row's corners
        assert_eq!(ITEM_HORIZONTAL_PADDING + field(0x3c), menu_size::CHECK_INSET);
        assert_eq!(
            menu_size::CHECK_INSET + CHECK_SIZE + field(0x8c),
            menu_size::CHECK_COLUMN
        );
        assert_eq!(field(0x90), 1); // the check mark's room kept in every menu
        assert_eq!(field(0x4c), menu_size::SEPARATOR_HEIGHT);
        assert_eq!(-field(0x20), radius::MENU_GAP - menu_size::SUBMENU_OVERLAP);
        // The right of a row is read of touchable_item_horizontal_padding: a shortcut ends 10
        // before the row's end, and a submenu's arrow 6.
        assert_eq!(after[TRAILING + 10], 0x38);
        assert_eq!(field(0x3c) + field(0x38), SHORTCUT_END);
        assert_eq!(
            field(0x3c) + field(0x38) - ITEM_HORIZONTAL_PADDING + field(0x48),
            ARROW_END
        );
        // And its width is read of touchable_menu_min_width: the rows', within the gap at
        // either side.
        assert_eq!(after[MIN_WIDTH_READ..MIN_WIDTH_READ + 3], *b"\x41\x8b\x1d"); // mov, %ebx, REX left
        assert_eq!(
            after[MIN_WIDTH_READ + 3..MIN_WIDTH_READ + 7],
            rel(MIN_WIDTH_READ + 7, CONFIG + 0xa4)
        );
        assert_eq!(field(0xa4) + 2 * field(0x1c), menu_size::MIN_WIDTH);
        assert_eq!(i32_at(&after, FONT), BODY_3 + 1); // STYLE_BODY_3_MEDIUM
                                                      // InitCommon()'s own are left alone.
        assert_eq!(after[INIT..FONT], before[INIT..FONT]);
        assert_eq!(
            after[FONT + 4..MENU_CONSTRUCTOR],
            before[FONT + 4..MENU_CONSTRUCTOR]
        );
    }

    #[test]
    fn sets_chrome_159s_menus_as_electron_44s() {
        // Chrome 159's constructor stores icon_label_spacing from a call, not as 12.
        let mut before = electron(true);
        let mut code = store(MENU_CONSTRUCTOR, b"\x89\x05", 0x8c, b"");
        code.resize(10, 0x90);
        put(&mut before, MENU_CONSTRUCTOR, &code);
        let after = changed(&before);
        let call = MENU_CONSTRUCTOR + 26;
        assert_eq!(after[call + 1..call + 5], rel(call + 5, linked(MENU_CAVE)));
    }

    #[test]
    fn draws_the_rows_as_chromium_does_antialiased() {
        let after = changed(&electron(true));
        assert_eq!(after[GTK_HOVER], 0xe9);
        assert_eq!(
            after[GTK_HOVER + 1..GTK_HOVER + 5],
            rel(GTK_HOVER + 5, linked(HOVER))
        );
        let call = HOVER + 13; // PaintFlags()'s
        let hook = (call as i64 + 5 + i64::from(i32_at(&after, call + 1))) as usize;
        assert_ne!(hook, PAINT_FLAGS);
        let code = hover_hook_code(linked(hook) as i64, linked(PAINT_FLAGS) as i64, 0x18);
        assert_eq!(after[hook..hook + code.len()], code);
    }

    #[test]
    fn gives_owls_windows_the_gtk_themes_colours() {
        let mut before = electron(true);
        gtk_colours(&mut before, true);
        let after = changed(&before);
        assert_eq!(after[GTK_CHECK], 0xe9);
        assert_eq!(
            after[GTK_CHECK + 1..GTK_CHECK + 5],
            rel(GTK_CHECK + 5, linked(GTK_REST))
        );
        assert_eq!(after[GTK_CHECK + 5..GTK_CHECK + 10], [0x90; 5]);
        assert_eq!(changes_in(&after), []);

        // Other Electrons' windows have the GTK theme's colours already.
        let mut other = electron(true);
        gtk_colours(&mut other, false);
        let after = changed(&other);
        assert_eq!(after[GTK_MIXER..GTK_REST], other[GTK_MIXER..GTK_REST]);
    }

    #[test]
    fn finds_nothing_more_once_changed() {
        let once = changed(&electron(true));
        assert_eq!(changes_in(&once), []);
    }

    #[test]
    fn sets_chromium_159s_menus_as_electron_44s() {
        let mut before = electron(true);
        chromium_159(&mut before);
        let after = changed(&before);
        let call = MENU_CONSTRUCTOR + 22; // after the three stores
        assert_eq!(after[call + 1..call + 5], rel(call + 5, linked(MENU_CAVE)));
        assert_eq!(
            hook_stores(&after, MENU_CAVE),
            hook_stores(&changed(&electron(true)), MENU_CAVE)
        );
        assert_eq!(after[TRAILING + 10], 0x38);
        let read = PREFERRED + 19; // mov field(%rip), %eax; nop, the REX left
        assert_eq!(after[read - 1..read + 2], *b"\x41\x8b\x05");
        assert_eq!(after[read + 2..read + 6], rel(read + 6, CONFIG + 0xa4));
        assert_eq!(after[read + 6], 0x90);
        assert_eq!(i32_at(&after, FONT), BODY_3 + 1);
        assert_eq!(after[GTK_HOVER], 0xe9);
        assert_ne!(after[HOVER + 14..HOVER + 18], before[HOVER + 14..HOVER + 18]);
        assert_eq!(changes_in(&after), []);
    }

    #[test]
    fn sets_the_buttons_of_an_electron_without_menus() {
        let before = electron(false);
        let after = changed(&before);
        assert_ne!(after, before);
        assert_eq!(changes_in(&after), []);
    }

    #[test]
    fn leaves_other_programs_alone() {
        let mut file = vec![0; TEXT_OFF + TEXT_SIZE];
        file[TEXT_OFF..].fill(0xcc);
        assert_eq!(changes_in(&file), []);
    }
}
