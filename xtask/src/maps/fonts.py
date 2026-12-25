"""Writes labels.txt: the three map faces of the design packet, in one bit.

    python3 xtask/src/maps/fonts.py        (from the top of the repository)

The faces are rasterised exactly as in design/tools/px.py. A line is: face
(0 small, 1 bold, 2 large), code point in hexadecimal, advance, first row
counted from the top of a capital, then the rows, left pixel in the top bit
of 16. A line with face and "rows" gives the rows above and below the baseline.
"""
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "design" / "tools"))
from PIL import Image, ImageDraw  # noqa: E402
from px import F  # noqa: E402

RANGES = ((0x20, 0x7F), (0xA0, 0x180), (0x218, 0x21C), (0x386, 0x3CF), (0x400, 0x460), (0x490, 0x492),
          (0x1E80, 0x1E86), (0x2013, 0x2015), (0x2018, 0x201F), (0x2026, 0x2027))
out = []
for n, face in enumerate(("small", "smallb", "uib")):
    f = F[face]
    _, _, _, below = f.f.getbbox("p")
    out.append(f"{n} rows {f.cap} {below - f.top - f.cap}")
    for a, b in RANGES:
        for code in range(a, b):
            im = Image.new("1", (40, 40), 1)
            f.draw(ImageDraw.Draw(im), 8, 12, chr(code), 0)
            box = Image.eval(im.convert("L"), lambda v: 255 - v).getbbox()
            rows, top = [], 0
            if box:
                top = box[1] - 12
                rows = [f"{sum((im.getpixel((8 + i, y)) == 0) << (15 - i) for i in range(16)):04x}" for y in range(box[1], box[3])]
            out.append(" ".join([str(n), f"{code:x}", str(f.adv(chr(code))), str(top)] + rows))
(pathlib.Path(__file__).parent / "labels.txt").write_text("\n".join(out) + "\n")
