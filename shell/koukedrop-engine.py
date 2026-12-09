#!/usr/bin/env python3
"""KoukeDrop's engine: what finds the iPhones, iPads and Macs nearby and moves files to and from
them over AirDrop's protocol, for `nekoland-koukedrop`, which shows all of it.

It speaks one JSON object a line: commands on stdin, events on stdout.

Commands:  {"cmd": "browse", "on": true}            look for devices while a window is open
           {"cmd": "discoverable", "on": true}      let devices nearby send here
           {"cmd": "send", "send": "s1", "peer": "<id>", "files": ["/path", ...]}
           {"cmd": "cancel", "send": "s1"}
           {"cmd": "answer", "ask": "<id>", "accept": true}
           {"cmd": "simulate_ask"}                  only with --simulate: a device asks to send
Events:    {"event": "ready", "radio": "awdl" | "simulated" | "none"}
           {"event": "peer", "id", "name", "model"}  {"event": "lost", "id"}
           {"event": "ask", "ask", "sender", "model", "files", "url", "text", "icon", "pin"}
           {"event": "ask_gone", "ask"}             the sender gave up before an answer
           {"event": "receiving", "ask", "done", "total"}
           {"event": "received", "ask", "paths", "url", "text"}
           {"event": "send", "send", "state": "waiting" | "sending" | "sent" | "declined"
                     | "failed" | "cancelled", "done", "total", "pin"}
`text`, `icon` and `pin` may be missing or null; `pin` is the code Quick Share has both screens
show (koukedrop-quickshare speaks these lines too, for Android devices).

With --simulate, devices are made up (four, or KOUKEDROP_SIMULATE_PEERS of them) and every transfer is pretended, so the windows can
be tried without a Wi-Fi card that does AWDL. Otherwise OWL (nekoland-owl@.service) must have
made the AWDL interface, and OpenDrop, vendored in third_party/opendrop, speaks the protocol.
"""

import argparse
import io
import json
import os
import plistlib
import shutil
import struct
import sys
import tempfile
import threading
import time
import uuid
import zlib

OUT = threading.Lock()
# How long a device's request waits for the person, as long as an iPhone waits for an answer.
ASK_TIMEOUT = 120
# How often progress is told, at most.
PROGRESS_EVERY = 0.1


def emit(**event):
    with OUT:
        sys.stdout.write(json.dumps(event, ensure_ascii=False) + "\n")
        sys.stdout.flush()


def unique_path(folder, name):
    """Where `name` goes in `folder` without replacing what is there: "IMG 2.jpg" after
    "IMG.jpg", as Finder names a second copy."""
    stem, ext = os.path.splitext(name)
    if ext and not stem:  # ".hidden"
        stem, ext = name, ""
    path = os.path.join(folder, name)
    number = 2
    while os.path.lexists(path):
        path = os.path.join(folder, f"{stem} {number}{ext}")
        number += 1
    return path


def safe_name(name):
    """A sent archive's member name as a path relative to where it is unpacked, or None for one
    that would land outside it: absolute, through "..", or empty."""
    parts = [part for part in name.replace("\\", "/").split("/") if part not in ("", ".")]
    if not parts or any(part == ".." for part in parts):
        return None
    return os.path.join(*parts)


def png(width, height, pixel):
    """A PNG of `pixel(x, y) -> (r, g, b)`, for the made-up transfers."""
    rows = b"".join(
        b"\0" + bytes(channel for x in range(width) for channel in pixel(x, y))
        for y in range(height)
    )

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(rows, 6))
        + chunk(b"IEND", b"")
    )


def sunset(width, height):
    """A made-up photo: a dusk sky over a sea, with a sun."""

    def pixel(x, y):
        t = y / height
        if t < 0.62:
            sky = t / 0.62
            r, g, b = 255 - 40 * sky, 170 - 60 * sky, 120 + 40 * sky
        else:
            sea = (t - 0.62) / 0.38
            r, g, b = 60 + 40 * (1 - sea), 70 + 30 * (1 - sea), 120 + 20 * (1 - sea)
        dx, dy = x - width * 0.5, y - height * 0.55
        if dx * dx + dy * dy < (height * 0.13) ** 2 and t < 0.62:
            r, g, b = 255, 236, 190
        return int(r), int(g), int(b)

    return png(width, height, pixel)


class Progress:
    """Tells how far a transfer is, no more often than PROGRESS_EVERY."""

    def __init__(self, tell):
        self.tell = tell
        self.last = 0.0

    def __call__(self, done, total, force=False):
        now = time.monotonic()
        if force or now - self.last >= PROGRESS_EVERY:
            self.last = now
            self.tell(done, total)


class Simulated:
    """Made-up devices and pretended transfers."""

    PEERS = [
        ("sim-iphone", "Mika 的 iPhone", "iPhone16,1", 0.6),
        ("sim-pixel", "Aki 的 Pixel 9", "Android phone", 1.2),
        ("sim-ipad", "Yuki 的 iPad", "iPad14,1", 1.7),
        ("sim-mac", "Ren 的 MacBook Air", "Mac15,12", 2.9),
        # More, for KOUKEDROP_SIMULATE_PEERS to fill a sheet.
        ("sim-iphone2", "Sora 的 iPhone 15 Pro", "iPhone16,1", 3.2),
        ("sim-galaxy", "Hana 的 Galaxy S24", "Android phone", 3.4),
        ("sim-imac", "家裡的 iMac", "iMac24,1", 3.6),
        ("sim-tab", "Kai 的 Galaxy Tab", "Android tablet", 3.8),
        ("sim-ipad2", "Nana 的 iPad mini", "iPad14,1", 4.0),
        ("sim-pixel2", "Taro 的 Pixel 8a", "Android phone", 4.2),
        ("sim-mbp", "辦公室的 MacBook Pro", "Mac15,7", 4.4),
        ("sim-iphone3", "Mei 的 iPhone", "iPhone15,4", 4.6),
    ]

    def __init__(self, args):
        self.downloads = args.downloads
        self.browsing = 0  # counts each browse, so that timers of one ended do nothing
        self.discoverable = False
        self.cancelled = set()
        self.asks = {}
        self.asks_made = []

    def start(self):
        emit(event="ready", radio="simulated")

    def browse(self, on):
        self.browsing += 1
        if not on:
            return
        generation = self.browsing
        # How many are found: four unless KOUKEDROP_SIMULATE_PEERS says, 0 for none at all.
        count = int(os.environ.get("KOUKEDROP_SIMULATE_PEERS", "4"))
        for peer, name, model, after in self.PEERS[:count]:
            def found(peer=peer, name=name, model=model):
                if self.browsing == generation:
                    emit(event="peer", id=peer, name=name, model=model)
            threading.Timer(after, found).start()

    def set_discoverable(self, on):
        self.discoverable = on

    def send(self, send, peer, files):
        def run():
            total = sum(os.path.getsize(f) for f in files if os.path.isfile(f)) or 1
            emit(event="send", send=send, state="waiting", done=0, total=total)
            time.sleep(1.6)
            if send in self.cancelled:
                return
            if peer == "sim-mac":
                emit(event="send", send=send, state="declined", done=0, total=total)
                return
            if peer == "sim-pixel":
                emit(event="send", send=send, state="waiting", done=0, total=total, pin="1093")
                time.sleep(1.2)
            steps = 16
            for step in range(1, steps + 1):
                time.sleep(2.4 / steps)
                if send in self.cancelled:
                    return
                emit(event="send", send=send, state="sending", done=total * step // steps, total=total)
            emit(event="send", send=send, state="sent", done=total, total=total)

        threading.Thread(target=run, daemon=True).start()

    def cancel(self, send):
        self.cancelled.add(send)
        emit(event="send", send=send, state="cancelled", done=0, total=0)

    def simulate_ask(self):
        if not self.discoverable:
            return
        ask = uuid.uuid4().hex[:12]
        icon = os.path.join(tempfile.gettempdir(), f"koukedrop-{ask}.png")
        with open(icon, "wb") as f:
            f.write(sunset(96, 96))
        self.asks[ask] = icon
        # Every other ask comes from the Android phone, with the code Quick Share has compared.
        if len(self.asks_made) % 2:
            emit(event="ask", ask=ask, sender="Aki 的 Pixel 9", model="Android phone",
                 files=["PXL_20261210.png"], url=None, icon=icon, pin="4827")
        else:
            emit(event="ask", ask=ask, sender="Mika 的 iPhone", model="iPhone16,1",
                 files=["IMG_0412.png"], url=None, icon=icon)
        self.asks_made.append(ask)

    def answer(self, ask, accept):
        icon = self.asks.pop(ask, None)
        if icon is None or not accept:
            return

        def run():
            picture = sunset(640, 420)
            tell = Progress(lambda done, total: emit(event="receiving", ask=ask, done=done, total=total))
            for step in range(1, 11):
                time.sleep(0.15)
                tell(len(picture) * step // 10, len(picture), force=True)
            os.makedirs(self.downloads, exist_ok=True)
            path = unique_path(self.downloads, "IMG_0412.png")
            with open(path, "wb") as f:
                f.write(picture)
            emit(event="received", ask=ask, paths=[path], url=None)

        threading.Thread(target=run, daemon=True).start()


class Awdl:
    """AirDrop over the AWDL interface OWL made, through OpenDrop."""

    def __init__(self, args):
        self.args = args
        self.config = None
        self.browser = None
        self.server = None
        self.peers = {}  # id -> (address, port)
        self.clients = {}  # send -> AirDropClient, to cancel
        self.asks = {}  # ask -> [threading.Event, accepted, address]
        self.lock = threading.Lock()
        self.wanted_browse = False
        self.wanted_discoverable = False

    def start(self):
        threading.Thread(target=self.wait_for_interface, daemon=True).start()

    def wait_for_interface(self):
        """Says the radio is there once OWL has made the interface, polling until then: it may
        come up after this does, or not at all without a card that does AWDL."""
        try:
            from opendrop.util import AirDropUtil
        except ImportError as err:
            emit(event="ready", radio="none", reason=f"OpenDrop is missing: {err}")
            return
        told = False
        while AirDropUtil.get_ip_for_interface(self.args.interface, ipv6=True) is None:
            if not told:
                emit(event="ready", radio="none", reason=f"{self.args.interface} is not up")
                told = True
            time.sleep(3)
        from opendrop.config import AirDropConfig

        self.config = AirDropConfig(
            computer_name=self.args.name,
            computer_model=self.args.model,
            interface=self.args.interface,
            airdrop_dir=self.args.keys,
        )
        emit(event="ready", radio="awdl")
        self.browse(self.wanted_browse)
        self.set_discoverable(self.wanted_discoverable)

    # Finding devices.

    def browse(self, on):
        self.wanted_browse = on
        if self.config is None:
            return
        if on and self.browser is None:
            from opendrop.client import AirDropBrowser

            engine = self

            class Browser(AirDropBrowser):
                def add_service(self, zeroconf, service_type, name):
                    info = zeroconf.get_service_info(service_type, name)
                    if info is not None:
                        threading.Thread(target=engine.discover, args=(info,), daemon=True).start()

                def remove_service(self, zeroconf, service_type, name):
                    peer = name.split(".")[0]
                    with engine.lock:
                        known = engine.peers.pop(peer, None)
                    if known is not None:
                        emit(event="lost", id=peer)

                def update_service(self, zeroconf, service_type, name):
                    pass

            self.browser = Browser(self.config)
            self.browser.start()
        elif not on and self.browser is not None:
            self.browser.stop()
            self.browser = None
            with self.lock:
                self.peers.clear()

    def discover(self, info):
        from opendrop.client import AirDropClient

        try:
            address = info.parsed_addresses()[0]
        except IndexError:
            return
        peer = info.name.split(".")[0]
        client = AirDropClient(self.config, (address, int(info.port)))
        body = {}
        if self.config.record_data:
            body["SenderRecordData"] = self.config.record_data
        try:
            ok, answer = client.send_POST("/Discover", plistlib.dumps(body, fmt=plistlib.FMT_BINARY))
            reply = plistlib.loads(answer) if ok else {}
        except Exception:  # an unreachable or odd device is just not listed
            return
        name = reply.get("ReceiverComputerName")
        if not name:
            return  # there, but not taking files from everyone
        with self.lock:
            self.peers[peer] = (address, int(info.port))
        emit(event="peer", id=peer, name=name, model=reply.get("ReceiverModelName"))

    # Sending.

    def send(self, send, peer, files):
        threading.Thread(target=self.run_send, args=(send, peer, files), daemon=True).start()

    def run_send(self, send, peer, files):
        from opendrop.client import AirDropClient
        from opendrop.util import AirDropUtil

        with self.lock:
            receiver = self.peers.get(peer)
        if receiver is None:
            emit(event="send", send=send, state="failed", done=0, total=0)
            return
        client = AirDropClient(self.config, receiver)
        self.clients[send] = client
        try:
            archive = archive_of(files)
            total = len(archive)
            emit(event="send", send=send, state="waiting", done=0, total=total)
            ask = {
                "SenderComputerName": self.config.computer_name,
                "BundleID": "com.apple.finder",
                "SenderModelName": self.config.computer_model,
                "SenderID": self.config.service_id,
                "ConvertMediaFormats": False,
                "Files": [
                    {
                        "FileName": os.path.basename(path),
                        "FileType": "public.folder" if os.path.isdir(path) else "public.data",
                        "FileBomPath": os.path.join(".", os.path.basename(path)),
                        "FileIsDirectory": os.path.isdir(path),
                        "ConvertMediaFormats": 0,
                    }
                    for path in files
                ],
            }
            if self.config.record_data:
                ask["SenderRecordData"] = self.config.record_data
            try:
                ask["FileIcon"] = AirDropUtil.generate_file_icon(files[0])
            except Exception:  # not a picture: the receiver shows the file's kind instead
                pass
            accepted, _ = client.send_POST("/Ask", plistlib.dumps(ask, fmt=plistlib.FMT_BINARY))
            if send not in self.clients:
                return
            if not accepted:
                emit(event="send", send=send, state="declined", done=0, total=total)
                return
            tell = Progress(lambda done, total: emit(event="send", send=send, state="sending", done=done, total=total))
            body = Counted(archive, tell)
            sent, _ = client.send_POST("/Upload", body, headers={"Content-Type": "application/x-cpio"})
            state = "sent" if sent else "failed"
            emit(event="send", send=send, state=state, done=total if sent else body.done, total=total)
        except Exception as err:
            if send in self.clients:
                print(f"koukedrop-engine: sending {send}: {err}", file=sys.stderr)
                emit(event="send", send=send, state="failed", done=0, total=0)
        finally:
            self.clients.pop(send, None)

    def cancel(self, send):
        client = self.clients.pop(send, None)
        if client is not None and client.http_conn is not None:
            try:
                client.http_conn.sock.shutdown(2)
            except Exception:
                pass
        emit(event="send", send=send, state="cancelled", done=0, total=0)

    # Receiving.

    def set_discoverable(self, on):
        self.wanted_discoverable = on
        if self.config is None:
            return
        if on and self.server is None:
            import opendrop.server as server

            server.AirDropServerHandler = handler_class(self, server.AirDropServerHandler)
            self.server = server.AirDropServer(self.config)
            self.server.start_service()
            threading.Thread(target=self.server.start_server, daemon=True).start()
        elif not on and self.server is not None:
            self.server.stop()
            self.server = None

    def answer(self, ask, accept):
        with self.lock:
            waiting = self.asks.get(ask)
        if waiting is not None:
            waiting[1] = accept
            waiting[0].set()

    def simulate_ask(self):
        pass


class Counted(io.RawIOBase):
    """The archive being uploaded, read by http.client a block at a time, telling how far."""

    def __init__(self, data, tell):
        super().__init__()
        self.data = io.BytesIO(data)
        self.total = len(data)
        self.done = 0
        self.tell = tell

    def readable(self):
        return True

    def read(self, size=-1):
        block = self.data.read(size)
        self.done += len(block)
        self.tell(self.done, self.total)
        return block


def archive_of(paths):
    """The files and folders as AirDrop carries them: a gzipped cpio archive, each at the top.
    shortcut: built whole in memory as OpenDrop does; stream it once large files matter."""
    import libarchive
    from opendrop.util import AbsArchiveWrite

    stream = io.BytesIO()
    with libarchive.custom_writer(stream.write, "cpio", filter_name="gzip",
                                  archive_write_class=AbsArchiveWrite) as archive:
        for path in paths:
            top = os.path.dirname(os.path.abspath(path))
            for folder, _, names in os.walk(path) if os.path.isdir(path) else [(None, None, [path])]:
                members = [os.path.join(folder, name) for name in names] if folder else names
                if folder:
                    archive.add_abs_file(folder, "./" + os.path.relpath(folder, top))
                for member in members:
                    archive.add_abs_file(member, "./" + os.path.relpath(member, top))
    return stream.getvalue()


def handler_class(engine, base):
    """OpenDrop's request handler, asking the person before taking files and unpacking them
    where they belong, rather than taking everything into the folder it runs in."""

    class Handler(base):
        def handle_ask(self):
            body = self.rfile.read(int(self.headers["Content-Length"]))
            try:
                request = plistlib.loads(body)
            except Exception:
                request = {}
            ask = uuid.uuid4().hex[:12]
            icon = None
            if request.get("FileIcon"):
                icon = os.path.join(tempfile.gettempdir(), f"koukedrop-{ask}.jpg")
                with open(icon, "wb") as f:
                    f.write(request["FileIcon"])
            files = [entry.get("FileName", "") for entry in request.get("Files", [])]
            items = request.get("Items") or []
            waiting = [threading.Event(), False, self.client_address[0]]
            with engine.lock:
                engine.asks[ask] = waiting
            emit(event="ask", ask=ask, sender=request.get("SenderComputerName", ""),
                 model=request.get("SenderModelName"), files=files,
                 url=items[0] if items and not files else None, icon=icon)
            answered = waiting[0].wait(ASK_TIMEOUT)
            if not answered:
                emit(event="ask_gone", ask=ask)
            if not (answered and waiting[1]):
                with engine.lock:
                    engine.asks.pop(ask, None)
                self.send_response(403)
                self.send_header("Content-Length", 0)
                self.end_headers()
                return
            reply = plistlib.dumps({
                "ReceiverModelName": engine.config.computer_model,
                "ReceiverComputerName": engine.config.computer_name,
            }, fmt=plistlib.FMT_BINARY)
            self._set_response(len(reply))
            self.wfile.write(reply)
            if not files and items:
                with engine.lock:
                    engine.asks.pop(ask, None)
                emit(event="received", ask=ask, paths=[], url=items[0])

        def handle_upload(self):
            with engine.lock:
                ask = next((key for key, value in engine.asks.items()
                            if value[1] and value[2] == self.client_address[0]), None)
                if ask is not None:
                    engine.asks.pop(ask)
            if ask is None or self.headers.get("transfer-encoding", "").lower() != "chunked":
                self.send_response(403 if ask is None else 400)
                self.send_header("Content-Length", 0)
                self.send_header("Connection", "close")
                self.end_headers()
                return
            if self.headers.get("expect", "").lower() == "100-continue":
                self.send_response(100)
                self.send_header("Content-Length", 0)
                self.end_headers()
            tell = Progress(lambda done, total: emit(event="receiving", ask=ask, done=done, total=total))
            try:
                paths = unpack(Chunked(self.rfile, tell), engine.args.downloads, ask)
            except Exception as err:
                print(f"koukedrop-engine: receiving {ask}: {err}", file=sys.stderr)
                emit(event="ask_gone", ask=ask)
                self.send_response(500)
                self.send_header("Content-Length", 0)
                self.send_header("Connection", "close")
                self.end_headers()
                return
            self.send_response(200)
            self.send_header("Content-Length", 0)
            self.send_header("Connection", "close")
            self.end_headers()
            emit(event="received", ask=ask, paths=paths, url=None)

    return Handler


class Chunked(io.RawIOBase):
    """An HTTP body sent in chunks, read as one stream, telling how much has come."""

    def __init__(self, rfile, tell):
        super().__init__()
        self.rfile = rfile
        self.chunk = b""
        self.done = 0
        self.ended = False
        self.tell = tell

    def readable(self):
        return True

    def readinto(self, buffer):
        if not self.chunk and not self.ended:
            length = int(self.rfile.readline().split(b";")[0].strip() or b"0", 16)
            if length == 0:
                self.ended = True
                self.rfile.readline()
            else:
                self.chunk = self.rfile.read(length)
                self.rfile.readline()
        length = min(len(self.chunk), len(buffer))
        buffer[:length] = self.chunk[:length]
        self.chunk = self.chunk[length:]
        self.done += length
        self.tell(self.done, None)
        return length


def unpack(stream, downloads, ask):
    """Unpacks a sent archive into a hidden folder in `downloads`, every member kept inside it,
    then moves what is at its top into `downloads` under names not taken. Returns their paths."""
    import libarchive.extract
    import libarchive.read

    staging = os.path.join(downloads, f".koukedrop-{ask}")
    os.makedirs(staging, exist_ok=True)

    def inside(archive):
        for entry in archive:
            relative = safe_name(entry.pathname)
            if relative is None:
                continue  # its data is skipped as the next entry is read
            entry.pathname = os.path.join(staging, relative)
            yield entry

    flags = libarchive.extract.EXTRACT_SECURE_NODOTDOT | libarchive.extract.EXTRACT_SECURE_SYMLINKS
    try:
        with libarchive.read.stream_reader(stream) as archive:
            libarchive.extract.extract_entries(inside(archive), flags)
        paths = []
        for name in sorted(os.listdir(staging)):
            target = unique_path(downloads, name)
            shutil.move(os.path.join(staging, name), target)
            paths.append(target)
        return paths
    finally:
        shutil.rmtree(staging, ignore_errors=True)


def self_test():
    assert safe_name("./IMG.jpg") == "IMG.jpg"
    assert safe_name("/etc/passwd") == os.path.join("etc", "passwd")
    assert safe_name("a/../../b") is None
    assert safe_name("..") is None
    assert safe_name("./") is None
    folder = tempfile.mkdtemp()
    try:
        assert unique_path(folder, "IMG.jpg") == os.path.join(folder, "IMG.jpg")
        open(os.path.join(folder, "IMG.jpg"), "w").close()
        assert unique_path(folder, "IMG.jpg") == os.path.join(folder, "IMG 2.jpg")
        open(os.path.join(folder, ".hidden"), "w").close()
        assert unique_path(folder, ".hidden") == os.path.join(folder, ".hidden 2")
    finally:
        shutil.rmtree(folder)
    assert sunset(4, 3).startswith(b"\x89PNG")
    print("ok")


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--name", default=os.uname().nodename, help="this computer's name, as devices show it")
    parser.add_argument("--model", default="Nekoland", help="this computer's model, as devices show it")
    parser.add_argument("--interface", default="awdl0")
    parser.add_argument("--downloads", default=os.path.expanduser("~/Downloads"))
    parser.add_argument("--keys", default=os.path.join(
        os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share"), "nekoland", "koukedrop"))
    parser.add_argument("--simulate", action="store_true")
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return

    engine = Simulated(args) if args.simulate else Awdl(args)
    engine.start()
    for line in sys.stdin:
        try:
            command = json.loads(line)
            name = command.get("cmd")
            if name == "browse":
                engine.browse(bool(command.get("on")))
            elif name == "discoverable":
                engine.set_discoverable(bool(command.get("on")))
            elif name == "send":
                engine.send(command["send"], command["peer"], list(command["files"]))
            elif name == "cancel":
                engine.cancel(command["send"])
            elif name == "answer":
                engine.answer(command["ask"], bool(command.get("accept")))
            elif name == "simulate_ask":
                engine.simulate_ask()
        except Exception as err:  # one bad line must not end the engine
            print(f"koukedrop-engine: {line.strip()}: {err}", file=sys.stderr)
    # The app is gone: whatever is being sent or received goes with it.
    os._exit(0)


if __name__ == "__main__":
    main()
