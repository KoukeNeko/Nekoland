#!/usr/bin/python3
"""Tests conform-electron.py on a small ELF file laid out as Electron's code is: the
Adwaita button style, the call that redraws the buttons, MenuConfig's constructor and
InitCommon(), and padding for the hooks."""
import importlib.util, os, re, struct, tempfile, unittest

spec = importlib.util.spec_from_file_location(
    "conform_electron", os.path.join(os.path.dirname(os.path.abspath(__file__)), "conform-electron.py"))
ce = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ce)

TEXT_OFF, TEXT_ADDR, TEXT_SIZE = 0x200, 0x1200, 0x300  # the code is loaded 0x1000 past its place
BREEZE, ELECTRON_SPACING, NEKOLAND_SPACING = 0x101, 0x110, 0x118
DETECT, CONSTRUCTOR, REDRAW, CAVE = 0x200, 0x240, 0x260, 0x270
INSTANCE, TRAILING, PREFERRED, INIT, MENU_CONSTRUCTOR, MENU_CAVE = 0x300, 0x320, 0x340, 0x380, 0x3e0, 0x400
MIN_WIDTH_READ = PREFERRED + 30  # minimum_preferred_width_'s, in CalculatePreferredSize()
CONFIG = 0x9000  # the static MenuConfig, outside the file
FONT, BODY_3 = INIT + 10, 0x101c  # the style InitCommon() asks the menus' font in, Electron 44's
COMMON = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "crates", "common", "src")


def rel(at_end, target):
    """A rip-relative displacement from the file offset an instruction ends at."""
    return struct.pack("<i", target - (at_end - TEXT_OFF + TEXT_ADDR))


def store(at, opcode, field, imm):
    """A rip-relative store at `at` into MenuConfig's `field`."""
    return opcode + rel(at + len(opcode) + 4 + len(imm), CONFIG + field) + imm


def menu_config(elf):
    """MenuConfig::InitCommon() and the constructor that calls it, as Electron 44 has them."""
    code = b"\x55\x48\x89\xe5"  # push %rbp; mov %rsp, %rbp
    code += b"\xbe\x0b\0\0\0\xba" + struct.pack("<i", BODY_3)  # GetFont(CONTEXT_MENU, STYLE_BODY_3)'s
    for opcode, field, imm in ((b"\x66\xc7\x05", 0x89, b"\0\0"), (b"\x48\xc7\x05", 0x1c, bytes(4)),
                               (b"\xc7\x05", 0x24, 6), (b"\xc7\x05", 0x3c, 12), (b"\xc7\x05", 0x44, 16),
                               (b"\xc7\x05", 0x4c, 17), (b"\xc7\x05", 0x5c, 4)):
        imm = imm if isinstance(imm, bytes) else struct.pack("<i", imm)
        code += store(INIT + len(code), opcode, field, imm)
    code += b"\x5d\xc3"  # pop %rbp; ret
    elf[INIT:INIT + len(code)] = code
    code = b""
    for opcode, field, imm in ((b"\xc7\x05", 0x8c, struct.pack("<i", 12)),
                               (b"\xc7\x05", 0xc0, struct.pack("<i", 11)), (b"\x89\x05", 0xc8, b"")):
        code += store(MENU_CONSTRUCTOR + len(code), opcode, field, imm)
    at = MENU_CONSTRUCTOR + len(code)
    code += b"\xe8" + rel(at + 5, INIT - TEXT_OFF + TEXT_ADDR) + b"\xc3"
    elf[MENU_CONSTRUCTOR:MENU_CONSTRUCTOR + len(code)] = code
    code = b"\x8a\x05" + rel(INSTANCE + 6, CONFIG - 8)  # mov its guard, %al
    code += b"\x84\xc0\x74\x05"  # test %al, %al; je
    code += b"\x48\x8d\x05" + rel(INSTANCE + 17, CONFIG) + b"\xc3"  # lea MenuConfig, %rax; ret
    elf[INSTANCE:INSTANCE + len(code)] = code
    # GetTrailingPadding(), inlined: instance(); mov %rax, %r15; mov 0x34(%rax), %ebx
    code = b"\xe8" + rel(TRAILING + 5, INSTANCE - TEXT_OFF + TEXT_ADDR) + b"\x49\x89\xc7\x8b\x58\x34\xc3"
    elf[TRAILING:TRAILING + len(code)] = code
    # CalculatePreferredSize(), as Electron 44 has it: max_minor_text_width_ (0x360) +=
    # item_horizontal_padding, then minimum_preferred_width_ (0x364) less twice the insets.
    code = b"\xe8" + rel(PREFERRED + 5, INSTANCE - TEXT_OFF + TEXT_ADDR)
    code += b"\x4c\x8b\x7d\xc0\x41\x8b\x8f\x60\x03\0\0\x85\xc9\x7e\x0a"
    code += b"\x03\x48\x34\x41\x89\x8f\x60\x03\0\0"
    code += b"\x41\x8b\x9f\x64\x03\0\0\x44\x29\xf3\x44\x29\xf3\xc3"
    elf[PREFERRED:PREFERRED + len(code)] = code


def electron(menus=True):
    elf = bytearray(TEXT_OFF + TEXT_SIZE)
    elf[:64] = struct.pack("<16sHHIQQQIHHHHHH", b"\x7fELF\x02\x01\x01", 3, 0x3E, 1, 0, 0x40, 0, 0,
                           64, 56, 2, 64, 0, 0)
    elf[0x40:0x40 + 56] = struct.pack("<IIQQQQQQ", 1, 4, 0, 0, 0, TEXT_OFF, TEXT_OFF, 0x1000)
    elf[0x78:0x78 + 56] = struct.pack("<IIQQQQQQ", 1, 5, TEXT_OFF, TEXT_ADDR, TEXT_ADDR, TEXT_SIZE, TEXT_SIZE,
                                      0x1000)
    elf[BREEZE - 1:BREEZE + 7] = b"\0Breeze\0"
    elf[ELECTRON_SPACING:ELECTRON_SPACING + 8] = struct.pack("<ii", 5, 3)
    elf[NEKOLAND_SPACING:NEKOLAND_SPACING + 8] = struct.pack("<ii", 0, 8)
    elf[TEXT_OFF:] = b"\xcc" * TEXT_SIZE
    detect = b"\x55\x48\x89\xe5"  # push %rbp; mov %rsp, %rbp
    detect += b"\x48\x8d\x15" + rel(DETECT + 11, BREEZE)  # lea "Breeze", %rdx
    detect += b"\xc7\x03\x18\x00\x00\x00"  # movl $24, (%rbx)
    detect += b"\xf2\x0f\x10\x05" + rel(DETECT + 25, ELECTRON_SPACING)  # movsd margin and inter
    detect += b"\xb8\x05\x00\x00\x00"  # mov $5, %eax: the end spacing
    detect += b"\x48\x89\xd8\x5d\xc3"  # mov %rbx, %rax; pop %rbp; ret
    elf[DETECT:DETECT + len(detect)] = detect
    elf[CONSTRUCTOR:CONSTRUCTOR + 6] = b"\xe8" + rel(CONSTRUCTOR + 5, TEXT_ADDR) + b"\xc3"
    redraw = b"\x41\x89\xf7"  # mov %esi, %r15d: the title bar's height
    redraw += b"\xe8" + rel(REDRAW + 8, TEXT_ADDR)
    redraw += b"\x41\x83\xff\x11\xc3"  # cmp $0x11, %r15d; ret
    elf[REDRAW:REDRAW + len(redraw)] = redraw
    if menus:
        menu_config(elf)
    return bytes(elf)


def measures():
    """Nekoland's menu measures, as crates/common has them."""
    found = {}
    for name in ("menu_size.rs", "radius.rs"):
        with open(os.path.join(COMMON, name)) as f:
            found.update((k, int(v)) for k, v in re.findall(r"pub const (\w+): i32 = (-?\d+);", f.read()))
    found["MENU"] = found["INNER"] + found["MENU_GAP"]  # radius.rs's around()
    return found


def hook_stores(elf, at):
    """MenuConfig's fields as the hook at `at` sets them, after it has called InitCommon()."""
    assert elf[at:at + 5] == b"\x48\x83\xec\x08\xe8"
    assert at + 9 + struct.unpack_from("<i", elf, at + 5)[0] == INIT
    at += 13
    assert elf[at:at + 3] == b"\x48\x8d\x05"  # lea, %rax
    base = at + 7 - TEXT_OFF + TEXT_ADDR + struct.unpack_from("<i", elf, at + 3)[0] - CONFIG
    at += 7
    fields = {}
    while elf[at] != 0xc3:
        field = base + struct.unpack_from("<b", elf, at + 2)[0]
        if elf[at:at + 2] == b"\xc6\x40":  # movb $imm8, disp8(%rax)
            fields[field] = struct.unpack_from("<b", elf, at + 3)[0]
            at += 4
        else:
            assert elf[at:at + 2] == b"\xc7\x40"  # movl $imm32, disp8(%rax)
            fields[field] = struct.unpack_from("<i", elf, at + 3)[0]
            at += 7
    return fields


class Patch(unittest.TestCase):
    def test_sets_nekoland_spacing_and_hooks_the_redraw(self):
        before = electron()
        after = ce.patch(before, undo=False)
        self.assertEqual(after[DETECT + 21:DETECT + 25], rel(DETECT + 25, NEKOLAND_SPACING))
        self.assertEqual(struct.unpack_from("<i", after, DETECT + 26)[0], ce.NEKOLAND["end"])
        self.assertEqual(after[REDRAW + 4:REDRAW + 8], rel(REDRAW + 8, CAVE - TEXT_OFF + TEXT_ADDR))
        code = ce.hook_code(CAVE - TEXT_OFF + TEXT_ADDR, TEXT_ADDR, 15)
        self.assertEqual(after[CAVE:CAVE + len(code)], code)
        # The constructor's call is left alone.
        self.assertEqual(after[CONSTRUCTOR:CONSTRUCTOR + 5], before[CONSTRUCTOR:CONSTRUCTOR + 5])

    def test_sets_menus_as_nekolands_own(self):
        before = electron()
        after = ce.patch(before, undo=False)
        call = MENU_CONSTRUCTOR + 26  # after the three stores
        self.assertEqual(after[call:call + 5], b"\xe8" + rel(call + 5, MENU_CAVE - TEXT_OFF + TEXT_ADDR))
        fields = hook_stores(after, MENU_CAVE)
        m = measures()
        item_horizontal_padding, check_size = 8, 16  # Chromium's, which are left as they are
        self.assertEqual(fields[0xc8], m["MENU"])  # corner_radius
        self.assertEqual((fields[0x14], fields[0x18]), (m["MENU_GAP"], 1))  # the gap above and below
        self.assertEqual(fields[0x1c], m["MENU_GAP"])  # and at the sides
        self.assertEqual(fields[0x2c], m["ROW_HEIGHT"])
        self.assertEqual(fields[0x98], m["INNER"])  # a row's corners
        self.assertEqual(item_horizontal_padding + fields[0x3c], m["CHECK_INSET"])
        self.assertEqual(m["CHECK_INSET"] + check_size + fields[0x8c], m["CHECK_COLUMN"])
        self.assertEqual(fields[0x90], 1)  # the check mark's room kept in every menu
        self.assertEqual(fields[0x4c], m["SEPARATOR_HEIGHT"])
        self.assertEqual(-fields[0x20], m["MENU_GAP"] - m["SUBMENU_OVERLAP"])
        # The right of a row is read of touchable_item_horizontal_padding: a shortcut ends 10
        # before the row's end, and a submenu's arrow 6, as src/shell/menubar/draw.rs has them.
        self.assertEqual(after[TRAILING + 10], 0x38)
        self.assertEqual(fields[0x3c] + fields[0x38], 10)
        self.assertEqual(fields[0x3c] + fields[0x38] - item_horizontal_padding + fields[0x48], 6)
        # And its width is read of touchable_menu_min_width: the rows', within the gap at
        # either side.
        self.assertEqual(after[MIN_WIDTH_READ:MIN_WIDTH_READ + 3], b"\x40\x8b\x1d")  # mov, %ebx
        self.assertEqual(after[MIN_WIDTH_READ + 3:MIN_WIDTH_READ + 7], rel(MIN_WIDTH_READ + 7, CONFIG + 0xa4))
        self.assertEqual(fields[0xa4] + 2 * fields[0x1c], m["MIN_WIDTH"])
        self.assertEqual(struct.unpack_from("<i", after, FONT)[0], BODY_3 + 1)  # STYLE_BODY_3_MEDIUM
        # InitCommon()'s own are left alone.
        self.assertEqual(after[INIT:FONT] + after[FONT + 4:MENU_CONSTRUCTOR],
                         before[INIT:FONT] + before[FONT + 4:MENU_CONSTRUCTOR])

    def test_runs_again_without_change_and_undoes_exactly(self):
        before = electron()
        once = ce.patch(before, undo=False)
        self.assertEqual(ce.patch(once, undo=False), once)
        self.assertEqual(ce.patch(once, undo=True), before)

    def test_sets_the_buttons_of_an_electron_without_menus(self):
        before = electron(menus=False)
        after = ce.patch(before, undo=False)
        self.assertNotEqual(after, before)
        self.assertEqual(ce.patch(after, undo=True), before)

    def test_leaves_other_programs_alone(self):
        self.assertIsNone(ce.patch(b"\x7fELF" + bytes(0x200), undo=False))
        self.assertIsNone(ce.patch(b"#!/bin/sh\n", undo=False))

    def test_changes_the_file_a_link_points_to(self):
        with tempfile.TemporaryDirectory() as folder:
            real = os.path.join(folder, "app")
            link = os.path.join(folder, "link")
            with open(real, "wb") as f:
                f.write(electron())
            os.chmod(real, 0o755)
            os.symlink("app", link)
            self.assertTrue(ce.conform(link, undo=False))
            self.assertTrue(os.path.islink(link))
            with open(real, "rb") as f:
                self.assertEqual(f.read(), ce.patch(electron(), undo=False))


if __name__ == "__main__":
    unittest.main()
