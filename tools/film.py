#!/usr/bin/env python3
"""How well a list can be read while it scrolls, from a film of the display.

    film.py FILM [FROM TO]

FILM shows nothing but the list, cropped, moving and between that at rest for
a second or more. Printed is, for every tenth of a second, how much the lines
of text stand out from the space between them, in % of the same at rest; with
FROM and TO (seconds) also the mean between them. The lines are looked at as
bands in eight narrow strips, so the sharpness of the film hardly matters, and
exposure is divided out. Old text that fades counts too, so the first tenths
of a movement look better than they read. Needs ffmpeg and numpy. Nothing is
written.
"""
import subprocess
import sys

import numpy as np


def frames(path):
    size = subprocess.run(["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height",
                           "-of", "csv=p=0", path], check=True, capture_output=True, text=True).stdout
    w, h = (int(n) for n in size.strip().split(",")[:2])
    raw = subprocess.run(["ffmpeg", "-v", "error", "-i", path, "-vf", "fps=30", "-pix_fmt", "gray", "-f", "rawvideo",
                          "-"], check=True, capture_output=True).stdout
    return np.frombuffer(raw, np.uint8).reshape(-1, h, w).astype(np.float32)


def rolling(a, n):
    """The mean of the n rows around each one."""
    c = np.cumsum(np.pad(a, ((0, 0), (n // 2 + 1, n // 2), (0, 0)), mode="edge"), 1)
    return (c[:, n:] - c[:, :-n]) / n


def contrast(film):
    _, height, width = film.shape
    # Text passes over every place, so its lightest moments show the paper.
    paper = np.percentile(film[10:], 97, axis=0)
    ink = (paper - film) / np.maximum(paper, 1)
    # Icons and text, not the arrows and the scroll bar on the right.
    left, step = int(width * 0.06), int(width * 0.07)
    strips = np.stack([ink[:, 8:-8, left + i * step:left + (i + 1) * step].mean(2) for i in range(8)], 2)
    lines = rolling(strips, 3) - rolling(strips, int(height * 0.14) | 1)
    e = np.sqrt((lines[:, 6:-6] ** 2).mean((1, 2)))
    noise = np.percentile(e[10:], 2)
    e = np.sqrt(np.maximum(e ** 2 - noise ** 2, 0))
    # The list rests now and then with all its boosts: that is 100.
    return e / np.percentile(e, 95) * 100


def main(args):
    if len(args) not in (1, 3):
        sys.exit(__doc__)
    c = contrast(frames(args[0]))
    print(" ".join(f"{i / 30:.1f}:{c[i:i + 3].mean():.0f}" for i in range(0, len(c) - 2, 3)))
    if len(args) == 3:
        a, b = (int(float(t) * 30) for t in args[1:])
        print(f"mean {args[1]} to {args[2]} s: {c[a:b].mean():.0f} %")


if __name__ == "__main__":
    main(sys.argv[1:])
