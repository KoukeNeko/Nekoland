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
Events:    {"event": "ready", "radio": "awdl" | "simulated" | "none", "reason"}   why, when none
           {"event": "peer", "id", "name", "model"}  {"event": "lost", "id"}
           {"event": "ask", "ask", "sender", "model", "files", "url", "text", "icon", "pin"}
           {"event": "ask_gone", "ask"}             the sender gave up before an answer
           {"event": "receiving", "ask", "done", "total"}
           {"event": "received", "ask", "paths", "url", "text"}
           {"event": "send", "send", "state": "waiting" | "sending" | "sent" | "declined"
                     | "failed" | "cancelled", "done", "total", "pin"}
`text`, `icon` and `pin` may be missing or null; `pin` is the code Quick Share has both screens
show (koukedrop-quickshare speaks these lines too, for Android devices).

With --simulate, devices are made up (four, or KOUKEDROP_SIMULATE_PEERS of them) and every
transfer is pretended, so the windows can be tried without a Wi-Fi card that does AWDL.
Otherwise owly (third_party/owly) does it all: `owly radio up` borrows the Wi-Fi card's AWDL
link from owlyd while devices are looked for or this computer may be found, and `owly browse`,
`owly receive` and `owly send` speak AirDrop over it.
"""

import argparse
import io
import itertools
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import time
import uuid
import zlib

OUT = threading.Lock()
# How often progress is told, at most.
PROGRESS_EVERY = 0.1
OWLY = "owly"
# How long each look for devices lasts; one that answers in neither of two in a row is gone.
BROWSE_SECONDS = 10
# How `owly send` tells how far it is, rewriting one line on stderr.
SENT = re.compile(rb"(\d+) / (\d+) bytes")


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


def owly(*args, **popen):
    """Runs `owly` with `args`, sent SIGTERM when the thread that started it ends, as when this
    engine is killed: `owly radio up` keeps the Wi-Fi card lent to AirDrop for as long as it runs,
    which in exclusive mode keeps Wi-Fi down."""
    return subprocess.Popen(["setpriv", "--pdeathsig", "TERM", "--", OWLY, *args], **popen)


def read_json(line):
    try:
        event = json.loads(line)
    except ValueError:
        return {}
    return event if isinstance(event, dict) else {}


def model_of(event, name):
    """The model a device answered with, or else the kind of device its name says, "Mika's
    iPhone" an iPhone, for one that answered with none."""
    model = event.get("model")
    if isinstance(model, str) and model:
        return model
    lower = name.lower()
    return next((model for model in ("iPhone", "iPad", "Mac") if model.lower() in lower), None)


def host(address):
    """An address `owly browse` gives, "[fe80::1%4]:8770", without its port."""
    return re.sub(r":\d+$", "", address) if isinstance(address, str) else None


def match(peers, seen, address, name, model, to):
    """Which of `peers` a device that answered is, or None for a new one: the one at its
    address; or else one of its name and model, not yet seen this round, whose address
    changed, as an iPhone's AWDL address does; or else one of them seen this round the other
    way, by mDNS (an id of its service) or as an AWDL peer (an id that is its MAC address)."""
    for key, peer in peers.items():
        if peer["address"] == address:
            return key
    same = [key for key, peer in peers.items() if (peer["name"], peer["model"]) == (name, model)]
    return next((key for key in same if key not in seen), None) or next(
        (key for key in same if (":" in peers[key]["to"]) != (":" in to)), None)


def offer(items):
    """What a request offers, as (files, url): a link when it offers links only, which a file's
    name, having no "/", cannot look like."""
    links = [item for item in items if "://" in item]
    if items and len(links) == len(items):
        return [], links[0]
    return items, None


def lines(stream):
    """A binary stream's lines as they come, a carriage return ending one too."""
    rest = b""
    for block in iter(lambda: stream.read1(4096), b""):
        *done, rest = re.split(rb"[\r\n]", rest + block)
        yield from done
    if rest:
        yield rest


class Owly:
    """AirDrop through owly. Its processes are started by the threads that wait for them, so
    that each ends with its thread (`owly`), and are started and stopped by `sync` holding the
    lock as what is wanted changes."""

    def __init__(self, args):
        self.args = args
        self.lock = threading.RLock()
        self.browsing = False
        self.discoverable = False
        self.holding = False  # a thread runs `owly radio up`
        self.radio = None  # which, once started
        self.up = False  # and has the link
        self.gave_up = False  # it failed: not again until browsing or discoverable is turned on
        self.said = None  # the radio last told
        self.looking = False  # a thread runs `owly browse` round after round
        self.looker = None  # the round running
        self.receiver = None  # `owly receive`
        self.receivers = itertools.count()
        # Devices by an id of the app's: name, model, address, owly's id for `owly send --to`,
        # and the rounds since each answered (`match`).
        self.peers = {}
        self.keys = itertools.count(1)
        self.sends = {}  # send -> `owly send`
        self.asks = {}  # ask -> (`owly receive`, its request id)
        self.sizes = {}  # ask -> what its files come to, for receiving's progress

    def tell_radio(self, radio, reason=None):
        with self.lock:
            if radio != self.said:
                self.said = radio
                emit(event="ready", radio=radio, reason=reason)

    def start(self):
        if shutil.which(OWLY) is None:
            self.tell_radio("none", "owly is not installed")
            return

        def check():
            # What the card can do here, without taking it: Wi-Fi stays as it is until asked.
            doctor = subprocess.run([OWLY, "doctor", "--json"], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                    stderr=subprocess.DEVNULL, text=True)
            ready = doctor.returncode == 0
            reason = None
            if not ready:
                # What owlyd would say bringing the radio up, as the first thing in the way.
                missing = read_json(doctor.stdout).get("missing") or [{}]
                reason = missing[0].get("say") or f"owly doctor ended with {doctor.returncode}"
            with self.lock:
                if self.said is None:  # the radio has not come up or failed meanwhile, which says more
                    self.tell_radio("awdl" if ready else "none", reason)

        threading.Thread(target=check, daemon=True).start()

    def browse(self, on):
        with self.lock:
            self.gave_up &= not (on and not self.browsing)
            self.browsing = on
            if not on:
                self.peers.clear()
            self.sync()

    def set_discoverable(self, on):
        with self.lock:
            self.gave_up &= not (on and not self.discoverable)
            self.discoverable = on
            self.sync()

    def wanted(self):
        return self.browsing or self.discoverable

    def sync(self):
        with self.lock:
            if self.wanted() and not self.holding and not self.gave_up:
                self.holding = True
                threading.Thread(target=self.hold, daemon=True).start()
            if not self.wanted() and self.radio is not None:
                self.radio.terminate()  # owly gives the card back to Wi-Fi as it ends
            if self.up and self.browsing and not self.looking:
                self.looking = True
                threading.Thread(target=self.look, daemon=True).start()
            if not (self.up and self.browsing) and self.looker is not None:
                self.looker.terminate()
            if self.up and self.discoverable and self.receiver is None:
                os.makedirs(self.args.downloads, exist_ok=True)
                self.receiver = owly("receive", "--json", "--name", self.args.name, "--dir", self.args.downloads,
                                     stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
                threading.Thread(target=self.listen, args=(self.receiver, next(self.receivers)), daemon=True).start()
            if not (self.up and self.discoverable) and self.receiver is not None:
                try:
                    self.receiver.stdin.close()  # which ends it, declining what is not answered
                except OSError:
                    pass
                self.receiver = None

    def hold(self):
        """Borrows the radio until it is not wanted, then gives it back."""
        with self.lock:
            radio = self.radio = owly("radio", "up", "--json", stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                      text=True)
            self.sync()  # not wanted any more since this thread was started
        if radio.stdout.readline():  # {"event": "ready"}, the one line it writes
            with self.lock:
                self.up = True
                self.tell_radio("awdl")
                self.sync()
        radio.wait()
        with self.lock:
            self.radio, self.up, self.holding = None, False, False
            # Given back as asked it ends well; failing to start or the link going down, not.
            if radio.returncode != 0 and self.wanted():
                self.gave_up = True
                self.tell_radio("none", f"owly radio up ended with {radio.returncode}")
            for key in self.peers:
                emit(event="lost", id=key)
            self.peers.clear()
            self.sync()

    def look(self):
        """Looks for devices round after round while wanted."""
        while True:
            with self.lock:
                if not (self.up and self.browsing):
                    self.looking, self.looker = False, None
                    return
                looker = self.looker = owly("browse", "--json", "--seconds", str(BROWSE_SECONDS),
                                            "--name", self.args.name, stdin=subprocess.DEVNULL,
                                            stdout=subprocess.PIPE, text=True)
            seen = set()
            for line in looker.stdout:
                event = read_json(line)
                name, to = event.get("name"), event.get("id")
                if event.get("event") != "receiver" or not all(isinstance(s, str) and s for s in (name, to)):
                    continue
                model, address = model_of(event, name), host(event.get("address")) or to
                with self.lock:
                    key = match(self.peers, seen, address, name, model, to)
                    if key is None:
                        key = f"p{next(self.keys)}"
                        if self.browsing:
                            emit(event="peer", id=key, name=name, model=model)
                    self.peers[key] = {"name": name, "model": model, "address": address, "to": to, "missed": 0}
                    seen.add(key)
            looker.wait()
            with self.lock:
                for key in [key for key in self.peers if key not in seen]:
                    self.peers[key]["missed"] += 1
                    if self.peers[key]["missed"] >= 2:
                        del self.peers[key]
                        emit(event="lost", id=key)

    # Sending.

    def send(self, send, peer, files):
        threading.Thread(target=self.run_send, args=(send, peer, files), daemon=True).start()

    def run_send(self, send, peer, files):
        total = sum(os.path.getsize(f) for f in files if os.path.isfile(f)) or 1
        emit(event="send", send=send, state="waiting", done=0, total=total)
        with self.lock:
            to = self.peers.get(peer, {}).get("to")
            if to is None:  # gone meanwhile
                emit(event="send", send=send, state="failed", done=0, total=total)
                return
            sender = self.sends[send] = owly("send", "--name", self.args.name, "--to", to, "--", *files,
                                             stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                             stderr=subprocess.PIPE)
        whole = [total]  # what it says it sends, the archive's size, once it says

        def tell(done, of):
            whole[0] = of
            emit(event="send", send=send, state="sending", done=done, total=of)

        progress = Progress(tell)
        for line in lines(sender.stderr):
            sent = SENT.fullmatch(line)
            if line == b"accepted":
                progress(0, whole[0], force=True)
            elif sent:
                progress(int(sent[1]), int(sent[2]))
            elif line:
                print(f"koukedrop-engine: owly send: {line.decode(errors='replace')}", file=sys.stderr)
        sender.wait()
        with self.lock:
            if self.sends.pop(send, None) is None:
                return  # cancelled, as told already
        state = {0: "sent", 1: "declined"}.get(sender.returncode, "failed")
        emit(event="send", send=send, state=state, done=whole[0] if state == "sent" else 0, total=whole[0])

    def cancel(self, send):
        with self.lock:
            sender = self.sends.pop(send, None)
        if sender is not None:
            sender.terminate()
        emit(event="send", send=send, state="cancelled", done=0, total=0)

    # Receiving: owly asks for 15 seconds, as an iPhone does, then says the request is withdrawn.

    def listen(self, receiver, run):
        for line in receiver.stdout:
            event = read_json(line)
            kind = event.get("event")
            ask = f"{run}.{event.get('id')}"
            if kind == "request":
                files, url = offer([str(item) for item in event.get("items") or []])
                sender = str(event.get("sender", ""))
                size = event.get("size")
                with self.lock:
                    self.asks[ask] = (receiver, event.get("id"))
                    if isinstance(size, int) and size > 0:
                        self.sizes[ask] = size
                emit(event="ask", ask=ask, sender=sender, model=model_of(event, sender), files=files, url=url)
            elif kind == "progress":
                done, total = event.get("bytes"), self.sizes.get(ask)
                if isinstance(done, int) and total:
                    emit(event="receiving", ask=ask, done=done, total=max(done, total))
            elif kind in ("withdrawn", "failed"):
                if kind == "failed":
                    print(f"koukedrop-engine: receiving {ask}: {event.get('reason')}", file=sys.stderr)
                with self.lock:
                    self.asks.pop(ask, None)
                    self.sizes.pop(ask, None)
                emit(event="ask_gone", ask=ask)
            elif kind == "received":
                self.sizes.pop(ask, None)
                emit(event="received", ask=ask, paths=event.get("paths") or [], url=None)
            elif kind == "urls":
                emit(event="received", ask=ask, paths=[], url=(event.get("urls") or [None])[0])
        receiver.wait()
        with self.lock:
            gone = [ask for ask, (asked, _) in self.asks.items() if asked is receiver]
            for ask in gone:
                del self.asks[ask]
            for ask in [ask for ask in self.sizes if ask.startswith(f"{run}.")]:
                del self.sizes[ask]
        for ask in gone:
            emit(event="ask_gone", ask=ask)

    def answer(self, ask, accept):
        with self.lock:
            asked = self.asks.pop(ask, None)
        if asked is None:
            return
        receiver, request = asked
        try:
            receiver.stdin.write(json.dumps({"id": request, "accept": accept}) + "\n")
            receiver.stdin.flush()
        except (OSError, ValueError):
            pass  # it has ended, and the request with it

    def simulate_ask(self):
        pass


def self_test():
    assert model_of({}, "Mika’s iPhone") == "iPhone" and model_of({"model": ""}, "家裡的 iMac") == "Mac"
    assert model_of({}, "Ren's MacBook Air") == "Mac" and model_of({}, "Yuki") is None
    assert model_of({"model": "iPhone16,1"}, "Yuki") == "iPhone16,1"
    assert host("[fe80::1%4]:8770") == "[fe80::1%4]" and host(None) is None
    peer = lambda address, to, name="Yuki", model="iPhone": dict(name=name, model=model, address=address, to=to)
    peers = {"p1": peer("[fe80::1%4]", "aa:bb:cc:dd:ee:01"), "p2": peer("[fe80::9%4]", "0123456789ab", "Mei")}
    assert match(peers, set(), "[fe80::1%4]", "Renamed", "Mac", "x") == "p1"  # by its address
    assert match(peers, set(), "[fe80::2%4]", "Yuki", "iPhone", "aa:bb:cc:dd:ee:02") == "p1"  # it moved
    # Another of the name, its namesake answered already this round the same way: two devices.
    assert match(peers, {"p1"}, "[fe80::2%4]", "Yuki", "iPhone", "aa:bb:cc:dd:ee:02") is None
    # The same one by mDNS, at another address, after it answered as an AWDL peer.
    assert match(peers, {"p1"}, "[fe80::3%4]", "Yuki", "iPhone", "fedcba987654") == "p1"
    assert match(peers, set(), "[fe80::2%4]", "Yuki", "iPad", "x") is None
    assert offer(["IMG.jpg", "a.pdf"]) == (["IMG.jpg", "a.pdf"], None)
    assert offer(["https://example.com/a"]) == ([], "https://example.com/a")
    assert offer([]) == ([], None)
    assert list(lines(io.BufferedReader(io.BytesIO(b"accepted\n\r1 / 4 bytes\r4 / 4 bytes\nok")))) == [
        b"accepted", b"", b"1 / 4 bytes", b"4 / 4 bytes", b"ok"]
    assert SENT.fullmatch(b"1 / 4 bytes")[2] == b"4" and not SENT.fullmatch(b"accepted")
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
    parser.add_argument("--downloads", default=os.path.expanduser("~/Downloads"))
    parser.add_argument("--simulate", action="store_true")
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return

    engine = Simulated(args) if args.simulate else Owly(args)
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
