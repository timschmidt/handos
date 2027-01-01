"""Measuring the panel with the bench webcam: library for experiments. It needs
firmware built with the feature `glass`.

A `Bench` holds the serial port and the camera. `calibrate` photographs a
factory-white and a fully deepened black panel; `measure` then returns each
region's blackness in percent of that span, position by position, so uneven
light cancels. Exposure, focus and white balance are fixed meanwhile.
"""
import fcntl
import os
import select
import struct
import subprocess
import tempfile
import termios
import time
import tty

import bench

# V4L2 control ids and the values used here (exposure in 0.1 ms).
CONTROLS = ((0x009A0901, 1), (0x009A0903, 0), (0x009A090C, 0), (0x0098090C, 0),
            (0x009A0902, int(os.environ.get("HAND_EXPOSURE", "1000"))), (0x00980913, 128),
            (0x009A090A, 68), (0x0098091A, 4000))
AUTOMATIC = ((0x009A0901, 3), (0x009A0903, 1), (0x009A090C, 1), (0x0098090C, 1))
SCALE = 3


def controls(values):
    fd = os.open(bench.CAMERA, os.O_RDWR)
    try:
        for i, v in values:
            try:
                fcntl.ioctl(fd, 0xC008561C, struct.pack("Ii", i, v))
            except OSError:
                pass  # not every camera has every control
    finally:
        os.close(fd)


class Bench:
    def __init__(self, verbose=False):
        self.held = bench.lock()
        self.verbose = verbose
        self.dir = tempfile.TemporaryDirectory(dir=os.environ.get("HAND_SCRATCH"))
        self.fd = os.open(bench.PORT, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
        tty.setraw(self.fd)
        termios.tcflush(self.fd, termios.TCIFLUSH)
        controls(CONTROLS)
        self.corners = None
        for _ in range(5):  # the first line after a restart can get lost
            try:
                self.cmd("count", 3)
                break
            except TimeoutError:
                pass

    def __enter__(self):
        return self

    def __exit__(self, *_):
        try:
            self.cmd("end", 3)  # back to the interface
        except TimeoutError:
            pass
        controls(AUTOMATIC)
        os.close(self.fd)
        self.dir.cleanup()

    def cmd(self, line, seconds=20):
        """Send one line, wait for its answer."""
        os.write(self.fd, line.encode() + b"\n")
        heard, end = b"", time.monotonic() + seconds
        while (left := end - time.monotonic()) > 0:
            if select.select([self.fd], [], [], left)[0]:
                heard += os.read(self.fd, 4096)
                lines = [x for x in heard.split(b"\n")[:-1] if x.startswith(b"hand_") and b"_charge " not in x]
                if lines:
                    answer = lines[-1].decode(errors="replace").strip()
                    if self.verbose or time.monotonic() - end + seconds > 8 or "error" in answer or "ok=false" in answer:
                        print("  ", line, "->", answer)
                    return answer
        raise TimeoutError(line)

    def run(self, *lines):
        for line in lines:
            self.cmd(line, 90)

    def photo(self, frames=6):
        """Mean luma of a few frames, straightened: rows x columns."""
        import numpy
        from PIL import Image
        for old in os.listdir(self.dir.name):
            os.remove(os.path.join(self.dir.name, old))
        out = os.path.join(self.dir.name, "p%02d.jpg")
        subprocess.run(["ffmpeg", "-y", "-loglevel", "fatal", "-f", "v4l2", "-input_format", "mjpeg", "-video_size",
                        "2592x1944", "-i", bench.CAMERA, "-c", "copy", "-frames:v", str(14 + frames), out], check=True, timeout=40)
        # The first frames are dark while the camera settles.
        names = sorted(os.path.join(self.dir.name, n) for n in os.listdir(self.dir.name))[14:]
        mean = sum(numpy.asarray(Image.open(n).convert("L"), float) for n in names) / len(names)
        self.raw = Image.fromarray(mean.astype("uint8"))
        path = os.path.join(self.dir.name, "mean.png")
        self.raw.save(path)
        if self.corners is None:
            self.corners = bench.corners(path)
        return numpy.asarray(bench.straighten(path, self.corners, SCALE), float)

    def calibrate(self):
        """Black (deepened) and white references; ends on settled white."""
        self.run("pause 0", "f 0 0 240 320 0", "clean", "f 0 0 240 320 1")
        time.sleep(3.5)
        self.corners = None
        self.black = self.photo()
        self.run("f 0 0 240 320 0", "clean")
        self.white = self.photo()
        return self.corners

    def measure(self, regions, margin=2):
        """Blackness in percent for each (x, y, w, h), margin pixels in."""
        return self.blackness(self.photo(), regions, margin)

    def blackness(self, shot, regions, margin=2):
        out = []
        for x, y, w, h in regions:
            s = (slice((y + margin) * SCALE, (y + h - margin) * SCALE),
                 slice((x + margin) * SCALE, (x + w - margin) * SCALE))
            k, p = self.black[s].mean(), self.white[s].mean()
            out.append(round(100 * (p - shot[s].mean()) / (p - k), 1))
        return out
