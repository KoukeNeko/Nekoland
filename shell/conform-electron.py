#!/usr/bin/python3
"""Set Electron apps' window buttons as Nekoland's own windows have them.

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
PADDING = re.compile(rb"\xcc{48,}")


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


def hook_code(at, detect, reg):
    """Calls DetectButtonStyle() for RedrawImages() and sets the end spacing of the
    style it returns to (height - pill diameter) / 2 - margin, at least 0."""
    code = b"\x48\x83\xec\x08"  # sub $8, %rsp: the stack stays aligned for the call
    code += b"\xe8" + struct.pack("<i", detect - (at + len(code) + 5))
    code += b"\x48\x83\xc4\x08"  # add $8, %rsp
    code += (b"\x44" if reg >= 8 else b"") + bytes([0x89, 0xc1 | (reg & 7) << 3])  # mov height, %ecx
    code += b"\x2b\x08"  # sub (%rax), %ecx: the pill diameter
    code += b"\xd1\xf9"  # sar %ecx
    code += b"\x2b\x48\x04"  # sub 4(%rax), %ecx: the button margin
    code += b"\x79\x02\x31\xc9"  # jns +2; xor %ecx, %ecx
    code += b"\x89\x48\x0c"  # mov %ecx, 12(%rax): the end spacing
    return code + b"\xc3"


def patch(elf, undo):
    """`elf` with Electron's Adwaita buttons set as Nekoland's, or as Electron's again
    with `undo`; None when it has no such buttons."""
    if elf[:4] != b"\x7fELF":
        return None
    segs = segments(elf)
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
        return None
    if len(sites) > 1:
        raise SystemExit("more than one place looks like Electron's button style; nothing changed")
    m, lea_at, (toff, taddr, tsize) = sites[0]
    delta = taddr - toff
    style = ELECTRON if undo else NEKOLAND
    out = bytearray(elf)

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
    lo, hi = max(toff, detect_at - 0x100000), min(toff + tsize - 5, detect_at + 0x100000)
    for call in re.finditer(rb"\xe8", elf[lo:hi]):
        at = lo + call.start()
        target = at + delta + 5 + struct.unpack_from("<i", elf, at + 1)[0]
        hooked = None
        if target != detect:
            hook_at = target - delta
            if not (toff <= hook_at < toff + tsize - 16 and elf[hook_at:hook_at + 5] == b"\x48\x83\xec\x08\xe8"):
                continue
            if hook_at + delta + 9 + struct.unpack_from("<i", elf, hook_at + 5)[0] != detect:
                continue
            hooked = hook_at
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
    if hooked is not None:
        out[hooked:hooked + len(hook_code(0, 0, reg))] = b"\xcc" * len(hook_code(0, 0, reg))
    if undo:
        struct.pack_into("<i", out, call_at + 1, detect - (call_at + delta + 5))
        return bytes(out)
    hook_at = hooked
    if hook_at is None:
        size = len(hook_code(0, 0, reg))
        pad = PADDING.search(elf, detect_at, toff + tsize) or PADDING.search(elf, toff, toff + tsize)
        if pad is None:
            raise SystemExit("no room in Electron for the added instructions; nothing changed")
        hook_at = (pad.start() + 15) & ~15
        if hook_at + size > pad.end():
            raise SystemExit("no room in Electron for the added instructions; nothing changed")
    code = hook_code(hook_at + delta, detect, reg)
    out[hook_at:hook_at + len(code)] = code
    struct.pack_into("<i", out, call_at + 1, hook_at - (call_at + 5))
    return bytes(out)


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
    parser.add_argument("--undo", action="store_true", help="set Electron's own spacing again")
    parser.add_argument("paths", nargs="+", metavar="PATH")
    args = parser.parse_args()
    missing = False
    for path in args.paths:
        if conform(path, args.undo):
            print(f"{path}: done")
        else:
            print(f"{path}: no Electron window buttons to set", file=sys.stderr)
            missing = True
    sys.exit(1 if missing else 0)


if __name__ == "__main__":
    main()
