#!/usr/bin/python3
"""Tests conform-electron.py on a small ELF file laid out as Electron's code is: the
Adwaita button style, the call that redraws the buttons, and padding for the hook."""
import importlib.util, os, struct, tempfile, unittest

spec = importlib.util.spec_from_file_location(
    "conform_electron", os.path.join(os.path.dirname(os.path.abspath(__file__)), "conform-electron.py"))
ce = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ce)

TEXT_OFF, TEXT_ADDR = 0x200, 0x1200  # the code is loaded 0x1000 past its place in the file
BREEZE, ELECTRON_SPACING, NEKOLAND_SPACING = 0x101, 0x110, 0x118
DETECT, CONSTRUCTOR, REDRAW, CAVE = 0x200, 0x240, 0x260, 0x270


def rel(at_end, target):
    """A rip-relative displacement from the file offset an instruction ends at."""
    return struct.pack("<i", target - (at_end - TEXT_OFF + TEXT_ADDR))


def electron():
    elf = bytearray(0x300)
    elf[:64] = struct.pack("<16sHHIQQQIHHHHHH", b"\x7fELF\x02\x01\x01", 3, 0x3E, 1, 0, 0x40, 0, 0,
                           64, 56, 2, 64, 0, 0)
    elf[0x40:0x40 + 56] = struct.pack("<IIQQQQQQ", 1, 4, 0, 0, 0, TEXT_OFF, TEXT_OFF, 0x1000)
    elf[0x78:0x78 + 56] = struct.pack("<IIQQQQQQ", 1, 5, TEXT_OFF, TEXT_ADDR, TEXT_ADDR, 0x100, 0x100, 0x1000)
    elf[BREEZE - 1:BREEZE + 7] = b"\0Breeze\0"
    elf[ELECTRON_SPACING:ELECTRON_SPACING + 8] = struct.pack("<ii", 5, 3)
    elf[NEKOLAND_SPACING:NEKOLAND_SPACING + 8] = struct.pack("<ii", 0, 8)
    elf[TEXT_OFF:] = b"\xcc" * 0x100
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
    return bytes(elf)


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

    def test_runs_again_without_change_and_undoes_exactly(self):
        before = electron()
        once = ce.patch(before, undo=False)
        self.assertEqual(ce.patch(once, undo=False), once)
        self.assertEqual(ce.patch(once, undo=True), before)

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
