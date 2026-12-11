#!/usr/bin/python3
"""Set Electron apps' window buttons and menus as Nekoland's own are.

An Electron app that draws its title bar itself (titleBarOverlay) gets its
minimize, maximize and close buttons from Electron, not from the GTK theme:
Electron 44 and later lay them out as libadwaita's, 13px apart and 10px from
the window's side, in numbers compiled into the app. This rewrites them in
the app's executable to Nekoland's: 24px circles 8px apart, as
gtk/nekoland.css sets them, and as far from the window's side as from its top,
as in a GTK 4 window. The buttons are centred in the title bar, whose height
each app chooses and may change, so the distance from the side is worked out
whenever Electron draws them: a few instructions added to Electron, in
padding between its functions, take half of what the title bar leaves.

The menus Electron opens itself, an app's right-click menu among them, are
Chromium's: their colours come from the GTK theme, but their measures are
compiled in. They are set as Nekoland's own menus are (crates/common's
menu_size.rs and radius.rs): a few instructions added after Chromium's
MenuConfig::InitCommon() set its corners, the gap around the rows, the rows'
height and corners, the room for a check mark kept in every menu, and the
separators; and their words are medium, not regular. Their glass is
libnekoland_menus.so's (crates/menus/src/chromium.rs).

    conform-electron.py [--undo] PATH ...

PATH is an app's Electron executable, its folder, or an AppImage, which is
rebuilt with the executable inside it changed. The file is replaced whole,
so a copy of the app that is running keeps the old one until it restarts;
an update of the app brings Electron's numbers back. --undo sets Electron's
own numbers and code again.
"""
import argparse, os, re, shutil, struct, subprocess, sys, tempfile

# Electron's ButtonStyle: the gap between two circles is 2 * margin + inter,
# a circle's distance from the side is end + margin.
ELECTRON = {"margin": 5, "inter": 3, "end": 5}
# The end spacing until Electron first draws the buttons, which works it out.
NEKOLAND = {"margin": 0, "inter": 8, "end": 10}

# DetectButtonStyle(): `theme starts with "Breeze"`, then for Adwaita
# `movl $24, (reg)`, the margin and inter spacing loaded as one 8-byte
# constant `movsd disp(%rip), %xmm`, and the end spacing `mov $imm, %reg`.
ADWAITA = re.compile(
    rb"\xc7[\x00-\x07]\x18\x00\x00\x00.{0,64}?"
    rb"\xf2\x0f\x10([\x05\x0d\x15\x1d\x25\x2d\x35\x3d])(.{4})[\xb8-\xbf](.{4})",
    re.S)
RIP_LEA = re.compile(rb"[\x48\x4c]\x8d[\x05\x0d\x15\x1d\x25\x2d\x35\x3d]")
# RedrawImages(top_area_height, ...) calls DetectButtonStyle() and soon after
# compares the height, kept in a register the call leaves alone, with 17:
# `cmp $0x11, %reg`, which names that register.
HEIGHT_CMP = re.compile(rb"(\x41)?\x83([\xf8-\xff])\x11")
CALLEE_SAVED = {3, 12, 13, 14, 15}  # rbx, r12-r15

# MenuConfig::InitCommon() on the static MenuConfig, every store rip-relative:
# reserve_dedicated_arrow_column and use_outer_border false, the horizontal
# border and submenu overlap 0, item_vertical_margin 6,
# item_horizontal_border_padding 12, arrow_size 16, separator_height 17 and
# separator_spacing_height 4.
MENU_INIT = re.compile(
    rb"\x66\xc7\x05(.{4})\x00\x00\x48\xc7\x05(.{4})\x00{4}"
    rb"\xc7\x05(.{4})\x06\x00{3}\xc7\x05(.{4})\x0c\x00{3}\xc7\x05(.{4})\x10\x00{3}"
    rb"\xc7\x05(.{4})\x11\x00{3}\xc7\x05(.{4})\x04\x00{3}\x5d\xc3", re.S)
# Where InitCommon()'s stores land in MenuConfig, in the order above.
MENU_INIT_FIELDS = (0x89, 0x1c, 0x24, 0x3c, 0x44, 0x4c, 0x5c)
# What the constructor stores before it calls InitCommon(), which places the
# fields after those: icon_label_spacing 12, footnote_vertical_margin 11, and
# corner_radius, from a call.
MENU_LAYOUT = ((rb"\xc7\x05(.{4})\x0c\x00{3}", 0x8c), (rb"\xc7\x05(.{4})\x0b\x00{3}", 0xc0),
               (rb"\x89\x05(.{4})", 0xc8))
# Nekoland's menus in MenuConfig: (field, bytes, value). The gap around the
# rows is 8 and the corners 14, the rows 32 tall with corners of 6. The check
# mark, Chromium's 16, is 4 into a row and the words 22, in every menu; the
# row's border of -4 keeps Electron's 8 between the words and a shortcut.
# A separator's row is 12; GTK draws its line, 4 in as the GTK 3 theme sets it.
# A submenu's edge is 4 over its menu's, which is 8 past the row it opens from.
NEKOLAND_MENU = (
    (0x14, 4, 8),  # rounded_menu_vertical_border_size
    (0x18, 1, 1),  # ... is set
    (0x1c, 4, 8),  # menu_horizontal_border_size
    (0x20, 4, -4),  # submenu_horizontal_overlap
    (0x24, 4, 4),  # item_vertical_margin
    (0x2c, 4, 32),  # minimum_text_item_height
    (0x3c, 4, -4),  # item_horizontal_border_padding, with item_horizontal_padding 8
    (0x38, 4, 14),  # touchable_item_horizontal_padding, the right side's; see MENU_TRAILING
    (0x48, 4, 4),  # arrow_to_edge_padding
    (0x4c, 4, 12),  # separator_height
    (0x8a, 1, 1),  # use_outer_border, Nekoland's edge in the GTK theme's colour
    (0x8c, 4, 2),  # icon_label_spacing
    (0x90, 1, 1),  # always_reserve_check_region
    (0x98, 4, 6),  # item_corner_radius
    (0xa4, 4, 220 - 2 * 8),  # touchable_menu_min_width, the width's within the gap; see MENU_MINOR
    (0xc8, 4, 14),  # corner_radius
)
# The stores are made from rax pointing this far into MenuConfig, so each
# field is a byte's displacement from it.
MENU_BASE = 0x50
# InitCommon() takes the menus' font from TypographyProvider::GetFont(
# CONTEXT_MENU, STYLE_BODY_3), which sets it regular whatever the system font's
# weight; Nekoland's menus are medium, STYLE_BODY_3_MEDIUM, the next style, of
# the same size. mov $CONTEXT_MENU, %esi; mov $style, %edx.
MENU_FONT = re.compile(rb"\xbe\x0b\x00{3}\xba(.{4})", re.S)
# MenuConfig::instance(): if its guard is set, lea MenuConfig(%rip), %rax; ret.
MENU_INSTANCE = re.compile(rb"\x8a\x05.{4}\x84\xc0\x74.\x48\x8d\x05(.{4})\xc3", re.S)
# The right of a row is GetTrailingPadding(), the row's border and
# item_horizontal_padding, as the left is; nothing tells them apart. So its
# read of item_horizontal_padding, the first thing after it calls instance(),
# is made of touchable_item_horizontal_padding, which only ChromeOS's menus
# read: call instance(); [mov %rax, %reg;] mov|add 0x34(%rax), %reg.
MENU_TRAILING = re.compile(
    rb"\xe8(.{4})(?:[\x48\x49]\x89[\xc0-\xc7])?[\x8b\x03][\x40\x48\x50\x58\x60\x68\x70\x78]([\x34\x38])", re.S)
# SubmenuView::CalculatePreferredSize() keeps a menu's rows as wide as its
# minimum_preferred_width_, less twice its insets, which are none: the gap at
# either side is its container's. Nothing sets it. Its read of it, the field after max_minor_text_width_, is made of
# touchable_menu_min_width, which only ChromeOS's menus read. It follows
# max_minor_text_width_ += item_horizontal_padding, after instance():
# add 0x34(%rax), %reg; mov %reg, disp(%base).
MENU_MINOR = re.compile(rb"\x03[\x40\x48\x50\x58\x60\x68\x70\x78]\x34([\x40-\x4f]?)\x89([\x80-\xbf])(.{4})", re.S)
MENU_MIN_WIDTH = 0xa4


def min_width_read(out, near, delta, instance, config):
    """Where CalculatePreferredSize() reads minimum_preferred_width_, or
    touchable_menu_min_width in its place, as (where, length, reg, base, displacement),
    with REX's bit for each register in its 8."""
    found = []
    for m in MENU_MINOR.finditer(out, *near):
        calls = re.finditer(rb"\xe8(.{4})", out[m.start() - 0x20:m.start()], re.S)
        if not any(m.start() - 0x20 + c.end() + delta + struct.unpack("<i", c.group(1))[0] in instance
                   for c in calls):
            continue
        rex = m.group(1)[0] if m.group(1) else 0
        base = (rex & 1) << 3 | m.group(2)[0] & 7
        disp = struct.unpack("<i", m.group(3))[0] + 4
        for r in re.finditer(rb"\x8b(.)(.{4})", out[m.end():m.end() + 0x80], re.S):
            at = m.end() + r.start()
            modrm, value = r.group(1)[0], struct.unpack("<i", r.group(2))[0]
            prefix = out[at - 1] if 0x40 <= out[at - 1] <= 0x4f else 0
            if modrm >> 6 == 2 and modrm & 7 == base & 7 and value == disp and (prefix & 1) << 3 == base & 8:
                # Chromium's: mov disp(%base), %reg, with REX if either is r8 or above.
                rex = base >= 8 or prefix & 4
                reg = bool(rex and prefix & 4) << 3 | modrm >> 3 & 7
                start = at - 1 if rex else at
            elif modrm & 0xc7 == 5 and at + 6 + delta + value == config + MENU_MIN_WIDTH:
                # This program's, as long: mov field(%rip), %reg, with REX where Chromium's
                # had it. shortcut: below r8 both, a byte 0x44 before it reads as REX; tell
                # them apart if a Chromium is built so.
                rex = prefix in (0x40, 0x44) and (base >= 8 or prefix == 0x44)
                reg = bool(rex and prefix == 0x44) << 3 | modrm >> 3 & 7
                start = at - 1 if rex else at
            else:
                continue
            found.append((start, 7 if base >= 8 or reg >= 8 else 6, reg, base, disp))
    return found


def segments(elf):
    """(flags, file offset, address, size) of each loaded segment."""
    phoff, = struct.unpack_from("<Q", elf, 0x20)
    count, = struct.unpack_from("<H", elf, 0x38)
    out = []
    for i in range(count):
        kind, flags, off, addr, _, size = struct.unpack_from("<IIQQQQ", elf, phoff + i * 56)
        if kind == 1:
            out.append((flags, off, addr, size))
    return out


def address(segs, offset):
    for _, off, addr, size in segs:
        if off <= offset < off + size:
            return addr + offset - off
    return None


def find_constant(elf, segs, value):
    """The address of `value` in a segment that is only read, for a movsd to load."""
    phoff, = struct.unpack_from("<Q", elf, 0x20)
    count, = struct.unpack_from("<H", elf, 0x38)
    headers_end = phoff + count * 56  # the ELF headers are mapped too, but are no data
    for flags, off, addr, size in segs:
        if flags & 3:  # writable or executable
            continue
        at = elf.find(value, max(off, headers_end), off + size)
        if at >= 0:
            return addr + at - off
    return None


def call_aligned(at, func):
    """Code at `at` that calls `func` with the stack aligned, as a hook, called itself, must."""
    code = b"\x48\x83\xec\x08"  # sub $8, %rsp
    code += b"\xe8" + struct.pack("<i", func - (at + len(code) + 5))
    return code + b"\x48\x83\xc4\x08"  # add $8, %rsp


def hook_code(at, detect, reg):
    """Calls DetectButtonStyle() for RedrawImages() and sets the end spacing of the
    style it returns to (height - pill diameter) / 2 - margin, at least 0."""
    code = call_aligned(at, detect)
    code += (b"\x44" if reg >= 8 else b"") + bytes([0x89, 0xc1 | (reg & 7) << 3])  # mov height, %ecx
    code += b"\x2b\x08"  # sub (%rax), %ecx: the pill diameter
    code += b"\xd1\xf9"  # sar %ecx
    code += b"\x2b\x48\x04"  # sub 4(%rax), %ecx: the button margin
    code += b"\x79\x02\x31\xc9"  # jns +2; xor %ecx, %ecx
    code += b"\x89\x48\x0c"  # mov %ecx, 12(%rax): the end spacing
    return code + b"\xc3"


def menu_hook_code(at, init, config):
    """Calls InitCommon() for MenuConfig's constructor, then sets Nekoland's menus in the
    MenuConfig at `config`."""
    code = call_aligned(at, init)
    code += b"\x48\x8d\x05" + struct.pack("<i", config + MENU_BASE - (at + len(code) + 7))  # lea, %rax
    for field, size, value in NEKOLAND_MENU:
        disp = struct.pack("<b", field - MENU_BASE)
        if size == 1:
            code += b"\xc6\x40" + disp + struct.pack("<b", value)  # movb $value, disp(%rax)
        else:
            code += b"\xc7\x40" + disp + struct.pack("<i", value)  # movl $value, disp(%rax)
    return code + b"\xc3"


def calls_of(elf, seg, func_at):
    """The calls near the function at `func_at` of it, or of a hook added here that calls
    it: (where the call is, where the hook is or None)."""
    toff, taddr, tsize = seg
    delta = taddr - toff
    func = func_at + delta
    lo, hi = max(toff, func_at - 0x100000), min(toff + tsize - 5, func_at + 0x100000)
    for call in re.finditer(rb"\xe8", elf[lo:hi]):
        at = lo + call.start()
        if elf[at - 4:at] == b"\x48\x83\xec\x08":  # a hook's own call
            continue
        target = at + delta + 5 + struct.unpack_from("<i", elf, at + 1)[0]
        hooked = None
        if target != func:
            hook_at = target - delta
            if not (toff <= hook_at < toff + tsize - 16 and elf[hook_at:hook_at + 5] == b"\x48\x83\xec\x08\xe8"):
                continue
            if hook_at + delta + 9 + struct.unpack_from("<i", elf, hook_at + 5)[0] != func:
                continue
            hooked = hook_at
        yield at, hooked


def room_for(elf, seg, near, size):
    """Where `size` bytes of added code go, in padding between functions, nearest after `near`."""
    toff, _, tsize = seg
    padding = re.compile(rb"\xcc{%d,}" % max(48, size + 15))
    pad = padding.search(elf, near, toff + tsize) or padding.search(elf, toff, toff + tsize)
    if pad is None:
        raise SystemExit("no room in Electron for the added instructions; nothing changed")
    return (pad.start() + 15) & ~15


def patch_buttons(elf, out, segs, undo):
    """Sets Electron's Adwaita buttons as Nekoland's in `out`, or as Electron's again
    with `undo`; False when `elf` has no such buttons."""
    sites = []
    for flags, toff, taddr, tsize in segs:
        if not flags & 1:
            continue
        for found in re.finditer(rb"\x00Breeze\x00", elf):
            target = address(segs, found.start() + 1)
            for lea in RIP_LEA.finditer(elf, toff, toff + tsize):
                disp, = struct.unpack_from("<i", elf, lea.start() + 3)
                if taddr + lea.start() - toff + 7 + disp != target:
                    continue
                m = ADWAITA.search(elf, lea.end(), lea.end() + 0x60)
                if m:
                    sites.append((m, lea.start(), (toff, taddr, tsize)))
    if not sites:
        return False
    if len(sites) > 1:
        raise SystemExit("more than one place looks like Electron's button style; nothing changed")
    m, lea_at, seg = sites[0]
    toff, taddr, tsize = seg
    delta = taddr - toff
    style = ELECTRON if undo else NEKOLAND

    end_at = m.start(3)
    disp_at = m.start(2)
    disp, = struct.unpack_from("<i", elf, disp_at)
    loaded = disp_at + 4 + delta + disp
    offset = next((off + loaded - addr for _, off, addr, size in segs if addr <= loaded < addr + size), None)
    if offset is None:
        raise SystemExit("the button spacing is loaded from outside the file; nothing changed")
    margin, inter = struct.unpack_from("<ii", elf, offset)
    end, = struct.unpack_from("<i", elf, end_at)
    known = [(s["margin"], s["inter"]) for s in (ELECTRON, NEKOLAND)]
    if (margin, inter) not in known or not 0 <= end <= 64:
        raise SystemExit(f"unexpected button spacing {margin}, {inter}, {end}; nothing changed")
    constant = find_constant(elf, segs, struct.pack("<ii", style["margin"], style["inter"]))
    if constant is None:
        raise SystemExit("no constant to load the new spacing from; nothing changed")
    struct.pack_into("<i", out, disp_at, constant - (disp_at + 4 + delta))
    struct.pack_into("<i", out, end_at, style["end"])

    # DetectButtonStyle() itself, and RedrawImages()'s call of it, or of the hook.
    detect_at = elf.rfind(b"\x55\x48\x89\xe5", lea_at - 0x80, lea_at)  # push %rbp; mov %rsp, %rbp
    if detect_at < 0:
        raise SystemExit("DetectButtonStyle() not found; nothing changed")
    detect = detect_at + delta
    calls = []
    for at, hooked in calls_of(elf, seg, detect_at):
        cmp = HEIGHT_CMP.search(elf, at + 5, at + 0x60)
        if not cmp:
            continue
        reg = (cmp.group(2)[0] & 7) + (8 if cmp.group(1) else 0)
        # `mov %esi, %reg`: the height, RedrawImages()'s first argument after `this`.
        took = (b"\x41" if reg >= 8 else b"") + bytes([0x89, 0xf0 | (reg & 7)])
        if reg in CALLEE_SAVED and elf.find(took, at - 0x80, at) >= 0:
            calls.append((at, reg, hooked))
    if len(calls) != 1:
        raise SystemExit("RedrawImages()'s call of DetectButtonStyle() not found; nothing changed")
    call_at, reg, hooked = calls[0]
    size = len(hook_code(0, 0, reg))
    if hooked is not None:
        out[hooked:hooked + size] = b"\xcc" * size
    if undo:
        struct.pack_into("<i", out, call_at + 1, detect - (call_at + delta + 5))
        return True
    hook_at = room_for(elf, seg, detect_at, size) if hooked is None else hooked
    code = hook_code(hook_at + delta, detect, reg)
    out[hook_at:hook_at + len(code)] = code
    struct.pack_into("<i", out, call_at + 1, hook_at - (call_at + 5))
    return True


def patch_menus(out, segs, undo):
    """Sets Chromium's menus as Nekoland's in `out`, or as Electron's again with `undo`;
    False when it has no MenuConfig to set."""
    sites = [(m, (toff, taddr, tsize)) for flags, toff, taddr, tsize in segs if flags & 1
             for m in MENU_INIT.finditer(out, toff, toff + tsize)]
    if not sites:
        return False
    if len(sites) > 1:
        raise SystemExit("more than one place looks like Chromium's menu measures; nothing changed")
    m, seg = sites[0]
    toff, taddr, tsize = seg
    delta = taddr - toff
    # Each store's address is from the end of its instruction, after the value.
    stores = [m.end(i + 1) + delta + (2 if i == 0 else 4) + struct.unpack("<i", m.group(i + 1))[0]
              for i in range(len(MENU_INIT_FIELDS))]
    config = stores[1] - MENU_INIT_FIELDS[1]
    if tuple(at - config for at in stores) != MENU_INIT_FIELDS:
        raise SystemExit("Chromium's MenuConfig is laid out otherwise; nothing changed")

    # InitCommon() itself, and the constructor's call of it, or of the hook.
    init_at = out.rfind(b"\x55\x48\x89\xe5", m.start() - 0x80, m.start())  # push %rbp; mov %rsp, %rbp
    if init_at < 0:
        raise SystemExit("MenuConfig::InitCommon() not found; nothing changed")
    init = init_at + delta
    fonts = list(MENU_FONT.finditer(out, init_at, m.start()))
    if len(fonts) != 1:
        raise SystemExit("the menus' font not found in MenuConfig::InitCommon(); nothing changed")
    font_at = fonts[0].start(1)
    near = (max(toff, init_at - 0x100000), min(toff + tsize, init_at + 0x100000))
    instance = [i.start() + delta for i in MENU_INSTANCE.finditer(out, *near)
                if i.end(1) + delta + struct.unpack("<i", i.group(1))[0] == config]
    trailing = [t.start(2) for t in MENU_TRAILING.finditer(out, *near)
                if t.end(1) + delta + struct.unpack("<i", t.group(1))[0] in instance]
    if len(trailing) != 1:
        raise SystemExit("the right of Chromium's menu rows not found; nothing changed")
    widths = min_width_read(out, near, delta, instance, config)
    if len(widths) != 1:
        raise SystemExit("the width of Chromium's menus not found; nothing changed")
    width_at, length, reg, base, disp = widths[0]

    def stored_before(call_at, pattern, field):
        imm = 4 if pattern.startswith(rb"\xc7") else 0
        return any(s.end(1) + delta + imm + struct.unpack("<i", s.group(1))[0] == config + field
                   for s in re.compile(pattern, re.S).finditer(out, call_at - 0x200, call_at))

    calls = [(at, hooked) for at, hooked in calls_of(out, seg, init_at)
             if all(stored_before(at, pattern, field) for pattern, field in MENU_LAYOUT)]
    if len(calls) != 1:
        raise SystemExit("MenuConfig's call of InitCommon() not found; nothing changed")
    call_at, hooked = calls[0]
    size = len(menu_hook_code(0, 0, 0))
    # The font is medium exactly while the hook is in.
    body_3 = struct.unpack_from("<i", out, font_at)[0] - (hooked is not None)
    if hooked is not None:
        out[hooked:hooked + size] = b"\xcc" * size
    if undo:
        struct.pack_into("<i", out, call_at + 1, init - (call_at + delta + 5))
        struct.pack_into("<i", out, font_at, body_3)
        out[trailing[0]] = 0x34
        rex = 0x40 | (reg >> 3) << 2 | base >> 3
        out[width_at:width_at + length] = (bytes([rex]) if rex != 0x40 else b"") + bytes(
            [0x8b, 0x80 | (reg & 7) << 3 | base & 7]) + struct.pack("<i", disp)
        return True
    struct.pack_into("<i", out, font_at, body_3 + 1)
    out[trailing[0]] = 0x38
    code = (bytes([0x40 | (reg >> 3) << 2]) if length == 7 else b"") + bytes([0x8b, (reg & 7) << 3 | 5])
    code += struct.pack("<i", config + MENU_MIN_WIDTH - (width_at + length + delta))
    out[width_at:width_at + length] = code
    hook_at = room_for(out, seg, init_at, size) if hooked is None else hooked
    out[hook_at:hook_at + size] = menu_hook_code(hook_at + delta, init, config)
    struct.pack_into("<i", out, call_at + 1, hook_at - (call_at + 5))
    return True


def patch(elf, undo):
    """`elf` with Electron's window buttons and menus set as Nekoland's, or as Electron's
    again with `undo`; None when it has neither."""
    if elf[:4] != b"\x7fELF":
        return None
    segs = segments(elf)
    out = bytearray(elf)
    # The menus go second, so their hook finds the padding the buttons' left.
    buttons = patch_buttons(elf, out, segs, undo)
    menus = patch_menus(out, segs, undo)
    return bytes(out) if buttons or menus else None


def replace(path, data):
    """Writes `data` over `path` as a new file, so a running copy keeps the old one."""
    folder = os.path.dirname(os.path.abspath(path))
    fd, temp = tempfile.mkstemp(dir=folder, prefix=".conform-electron-")
    try:
        with os.fdopen(fd, "wb") as f:
            f.write(data)
        shutil.copymode(path, temp)
        os.replace(temp, path)
    except BaseException:
        os.unlink(temp)
        raise


def conform_file(path, undo):
    with open(path, "rb") as f:
        elf = f.read()
    changed = patch(elf, undo)
    if changed is None:
        return False
    if changed != elf:
        replace(path, changed)
    return True


def conform_appimage(path, elf, undo):
    # The runtime is an ELF file; the squashfs image follows its section headers.
    shoff, = struct.unpack_from("<Q", elf, 0x28)
    shentsize, shnum = struct.unpack_from("<HH", elf, 0x3a)
    start = shoff + shentsize * shnum
    if elf[start:start + 4] != b"hsqs":
        raise SystemExit(f"{path}: no squashfs image after the AppImage runtime")
    compression, = struct.unpack_from("<H", elf, start + 20)
    names = {1: "gzip", 2: "lzma", 3: "lzo", 4: "xz", 5: "lz4", 6: "zstd"}
    with tempfile.TemporaryDirectory(dir=os.path.dirname(os.path.abspath(path))) as work:
        root = os.path.join(work, "root")
        subprocess.run(["unsquashfs", "-q", "-n", "-o", str(start), "-d", root, path],
                       check=True, stdout=subprocess.DEVNULL)
        found = [conform_file(os.path.join(root, name), undo)
                 for name in os.listdir(root)
                 if os.path.isfile(os.path.join(root, name)) and not os.path.islink(os.path.join(root, name))]
        if not any(found):
            return False
        image = os.path.join(work, "image")
        subprocess.run(["mksquashfs", root, image, "-quiet", "-no-progress", "-all-root",
                        "-comp", names[compression]], check=True, stdout=subprocess.DEVNULL)
        with open(image, "rb") as f:
            replace(path, elf[:start] + f.read())
    return True


def conform(path, undo):
    # The file a link points to is the one changed: replacing the link itself would leave a
    # copy of the executable away from the files Electron reads beside it.
    path = os.path.realpath(path)
    if os.path.isdir(path):
        return any([conform_file(os.path.realpath(os.path.join(path, name)), undo)
                    for name in os.listdir(path)
                    if os.path.isfile(os.path.join(path, name)) and os.access(os.path.join(path, name), os.X_OK)])
    with open(path, "rb") as f:
        elf = f.read()
    if elf[8:11] == b"AI\x02":
        return conform_appimage(path, elf, undo)
    return conform_file(path, undo)


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--undo", action="store_true", help="set Electron's own measures again")
    parser.add_argument("paths", nargs="+", metavar="PATH")
    args = parser.parse_args()
    missing = False
    for path in args.paths:
        if conform(path, args.undo):
            print(f"{path}: done")
        else:
            print(f"{path}: no Electron window buttons or menus to set", file=sys.stderr)
            missing = True
    sys.exit(1 if missing else 0)


if __name__ == "__main__":
    main()
