#!/usr/bin/env python3
"""Talk to the bench unit over USB and photograph it.

  bench.py log SECONDS             print what the firmware says
  bench.py send COMMAND [SECONDS]  send one line, print the answer
  bench.py snap OUT.jpg            one still from the webcam
  bench.py do 'CMD' 'CMD'...       send several, wait for each to be done;
                                   `sleep S` waits here, `!CMD` waits for nothing
  bench.py put FILE PATH           a file onto the unit's card, for example to
                                   /Music/Song.mp3; replaces nothing
  bench.py shot OUT.png            the pixels the firmware shows, by USB
  bench.py screens OUT.png N...    show screens, photograph them, tile the
                                   straightened panel pictures (needs Pillow
                                   and firmware with the feature `lab`)

Instances wait for each other (lock file). Pictures are written where you
say and nowhere else.
"""
import fcntl
import os
import re
import select
import struct
import subprocess
import sys
import termios
import time
import tty
import zlib
from pathlib import Path

PORT = os.environ.get("HAND_PORT", "/dev/ttyACM0")
CAMERA = os.environ.get("HAND_CAMERA", "/dev/video0")
SCREENS = Path(__file__).resolve().parent.parent / "design/screens"


def lock():
    f = open("/tmp/handos-bench.lock", "w")
    fcntl.flock(f, fcntl.LOCK_EX)
    return f


def talk(command, seconds, until=None):
    """Send `command` (or nothing) and return the lines heard."""
    fd = os.open(PORT, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
    try:
        tty.setraw(fd)
        termios.tcflush(fd, termios.TCIFLUSH)
        if command:
            os.write(fd, command.encode() + b"\n")
        until = tuple(u.encode() for u in ([until] if isinstance(until, str) else until or []))
        heard, end = b"", time.monotonic() + seconds
        while (left := end - time.monotonic()) > 0:
            if select.select([fd], [], [], left)[0]:
                heard += os.read(fd, 4096)
                if until and any(l.startswith(until) for l in heard.split(b"\n")[:-1]):
                    break
        return heard.decode(errors="replace").splitlines()
    finally:
        os.close(fd)


# As in crates/hand-system/src/put.rs.
PIECE = 4096
WHY = ("", "no card, or another one", "the card is read-only or failed", "the card is full",
       "there is such a file already",
       "that cannot be the path of a file", "the line was cut", "what arrived is not the same")


class Line:
    """The port for one session: crates/hand-sync/src/port.rs."""

    def __init__(self, fd):
        self.fd, self.heard = fd, b""

    def send(self, data, seconds=15):
        end = time.monotonic() + seconds
        while data:
            if not select.select([], [self.fd], [], max(0, end - time.monotonic()))[1]:
                sys.exit("the unit takes nothing")
            data = data[os.write(self.fd, data):]

    def until(self, pattern, seconds):
        """The next match, or None. What comes before it is thrown away."""
        end = time.monotonic() + seconds
        while not (m := re.search(pattern, self.heard, re.S)):
            if not select.select([self.fd], [], [], max(0, end - time.monotonic()))[0]:
                return None
            self.heard += os.read(self.fd, 4096)
        self.heard = self.heard[m.end():]
        return m


def put(name, path):
    size = os.path.getsize(name)
    if not re.fullmatch(r"(/[ -.0-~]+)+", path) or len(path) > 100:
        sys.exit("PATH begins with / and has at most 100 characters, all of them ASCII")
    number = os.urandom(4).hex().encode()
    word = lambda kind: b"\xfeHandSync " + kind + number + b"\xfd"  # noqa: E731
    fd = os.open(PORT, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
    line, open_ = Line(fd), False
    try:
        tty.setraw(fd)
        termios.tcflush(fd, termios.TCIFLUSH)
        line.send(f"\nput {path} {size}\n".encode())
        # The card may have to be searched for free space.
        m = line.until(rb"hand_put ready|hand_error put ([^\r\n]*)[\r\n]", 60)
        if not m or m[1]:
            sys.exit(f"the unit says: {m[1].decode() if m else 'nothing'}")
        open_ = True
        for _ in range(8):
            line.send(word(b"?"))
            if m := line.until(re.escape(word(b"!")) + b"|" + re.escape(word(b"-")), 1):
                break
        if not m or m[0] == word(b"-"):
            sys.exit("the unit does not begin")
        began = said = time.monotonic()
        with open(name, "rb") as f:
            place = total = 0
            # How far each check sum goes; a piece may have to be sent again.
            while True:
                f.seek(place)
                piece = f.read(PIECE)
                if piece:
                    line.send(struct.pack("<BBHQI", 0xF5, ord("P"), len(piece), place, zlib.crc32(piece)) + piece)
                else:
                    line.send(struct.pack("<BBHQI", 0xF5, ord("E"), 0, place, total))
                m = line.until(rb"\xf5([KRX])(.{14})|" + re.escape(word(b".")), 30)
                if not m or not m[1]:
                    sys.exit("the unit has ended it" if m else "the unit does not answer")
                why, now, _ = struct.unpack("<HQI", m[2])
                if m[1] == b"X":
                    if why:
                        sys.exit(f"not written: {WHY[why] if why < len(WHY) else why}")
                    break
                if m[1] == b"K" and piece and now == place + len(piece):
                    total, place = zlib.crc32(piece, total), now
                elif m[1] == b"K" or now != place:
                    sys.exit("the unit is somewhere else in the file")
                if time.monotonic() > said + 5:
                    said = time.monotonic()
                    print(f"{place * 100 // size} %, {place / (said - began) / 1000:.0f} kB/s", flush=True)
        took = time.monotonic() - began
        print(f"{size} bytes in {took:.1f} s, {size / took / 1000:.0f} kB/s")
        open_ = not line.until(re.escape(word(b".")), 5)
    finally:
        if open_:
            try:
                os.write(fd, word(b"."))
            except OSError:
                pass
        os.close(fd)
        # Until then the console hears nothing.
        time.sleep(0.5)
    # Everything looks at the card again.
    run(["card"])


def run(commands):
    for c in commands:
        if c.startswith("sleep "):
            time.sleep(float(c[6:]))
            continue
        if c.startswith("!"):
            talk(c[1:], 0.1)
            continue
        ends = "ok stat error clean buzz psram gauge done count shown moved"
        lines = talk(c, 25, ["hand_" + w for w in ends.split()] + ["hand_card done", "hand_rune done"])
        print("\n".join(x for x in lines if x.startswith("hand_")), flush=True)


def shot(out):
    from PIL import Image
    rows = [x.split()[1] for x in talk("shot", 10, "hand_shot_end") if x.startswith("hand_shot ")]
    Image.frombytes("1", (240, 320), bytes.fromhex("".join(rows))).save(out)


def snap(path):
    # The first frames are dark while the camera settles.
    subprocess.run(["ffmpeg", "-y", "-loglevel", "fatal", "-f", "v4l2", "-input_format", "mjpeg", "-video_size", "2592x1944",
                    "-i", CAMERA, "-vf", "select=gte(n\\,14)", "-frames:v", "1", "-q:v", "2", path], check=True, timeout=30)


def corners(path):
    """The panel's corners in a picture of an all-black screen: the extreme
    dark points inside the light bezel."""
    from PIL import Image, ImageFilter
    im = Image.open(path).convert("L").filter(ImageFilter.BoxBlur(3))
    w, h = im.size
    # The unit lies roughly here; the desk around it is dark too.
    box = tuple(int(v) for v in (w * .315, h * .11, w * .595, h * .585))
    px, dark = im.load(), []
    for y in range(box[1], box[3], 2):
        for x in range(box[0], box[2], 2):
            if px[x, y] < 85:
                dark.append((x, y))
    if len(dark) < 20000:
        sys.exit("no black panel found; has the unit moved?")
    pick = lambda f: min(dark, key=f)  # noqa: E731
    return [pick(lambda p: p[0] + p[1]), pick(lambda p: p[1] - p[0]), pick(lambda p: -p[0] - p[1]), pick(lambda p: p[0] - p[1])]


def straighten(path, c, scale=2):
    import numpy
    from PIL import Image
    w, h = 240 * scale, 320 * scale
    rows, right = [], []
    for (x, y), (u, v) in zip(c, ((0, 0), (w, 0), (w, h), (0, h))):
        rows += [[u, v, 1, 0, 0, 0, -u * x, -v * x], [0, 0, 0, u, v, 1, -u * y, -v * y]]
        right += [x, y]
    m = numpy.linalg.solve(numpy.array(rows, float), numpy.array(right, float))
    return Image.open(path).transform((w, h), Image.Transform.PERSPECTIVE, m, Image.Resampling.BICUBIC)


def screens(out, numbers):
    import tempfile
    from PIL import Image
    with tempfile.TemporaryDirectory() as d:
        shot = os.path.join(d, "shot.jpg")
        # 18-alarm is black to every edge. Screens are numbered by file name.
        names = sorted(p.stem for p in SCREENS.glob("*.png"))
        talk(f"show {names.index('18-alarm')}", 8, "hand_shown")
        snap(shot)
        c = corners(shot)
        tiles = []
        for n in numbers:
            print("\n".join(talk(f"show {n}", 8, "hand_shown")))
            snap(shot)
            tiles.append(straighten(shot, c))
        talk("end", 3, "hand_ok")
    cols = min(4, len(tiles))
    w, h = tiles[0].size
    sheet = Image.new("RGB", (cols * (w + 12), -(-len(tiles) // cols) * (h + 12)), "gray")
    for i, t in enumerate(tiles):
        sheet.paste(t, (i % cols * (w + 12), i // cols * (h + 12)))
    sheet.save(out)
    print("corners", c)


def main(a):
    held = lock()  # noqa: F841 - kept open
    if a[:1] == ["log"]:
        print("\n".join(talk("", float(a[1]))))
    elif a[:1] == ["send"]:
        print("\n".join(talk(a[1], float(a[2]) if len(a) > 2 else 3)))
    elif a[:1] == ["do"]:
        run(a[1:])
    elif a[:1] == ["put"] and len(a) == 3:
        put(a[1], a[2])
    elif a[:1] == ["shot"]:
        shot(a[1])
    elif a[:1] == ["snap"]:
        snap(a[1])
    elif a[:1] == ["screens"] and len(a) > 2:
        screens(a[1], [int(n) for n in a[2:]])
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main(sys.argv[1:])
