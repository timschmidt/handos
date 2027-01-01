#!/usr/bin/env python3
"""Fonts and icons of hand-ui, from the same sources as the design packet.

    python3 crates/hand-ui/assets/generate.py          write the files
    python3 crates/hand-ui/assets/generate.py --check  fail if they are stale

Needs what design/tools/build.py needs, plus fontTools. The results are
checked in, so a normal build runs no Python. The formats are described in
src/font.rs and src/image.rs."""
import pathlib
import struct
import sys

sys.dont_write_bytecode = True
HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[2] / "design/tools"))
from fontTools.ttLib import TTFont  # noqa: E402
from PIL import Image, ImageDraw  # noqa: E402

import icons as I  # noqa: E402
import px  # noqa: E402

ASCII = range(0x20, 0x7F)
# Latin-1, Latin Extended-A, the Romanian comma letters, Greek, Cyrillic,
# then the punctuation, arrows, mathematics and key signs the interface uses.
FULL = [*ASCII, *range(0xA0, 0x180), *range(0x218, 0x21C), *range(0x370, 0x400), *range(0x400, 0x500), 0x1E9E,
        0x2E3, *range(0x2010, 0x2016), *range(0x2018, 0x201F), 0x2020, 0x2021, 0x2022, 0x2026, 0x2030, 0x2032, 0x2033, 0x2039, 0x203A,
        0x2044, 0x20AC, 0x20BD, 0x20B4, 0x2116, 0x2122, *range(0x2190, 0x219A), 0x21E7, 0x2212, 0x221A, 0x221E, 0x2248,
        0x2260, 0x2264, 0x2265, 0x232B, 0x23CE, 0x2605, 0x2606, 0x2713, 0x2717]
READ = [*ASCII, *range(0xA0, 0x180), *range(0x218, 0x21C), *range(0x370, 0x400), *range(0x400, 0x500), 0x1E9E,
        *range(0x2010, 0x2016), *range(0x2018, 0x201F), 0x2020, 0x2021, 0x2022, 0x2026, 0x2030, 0x2032, 0x2033, 0x2039, 0x203A, 0x2044, 0x20AC, 0x20B4, 0x20BD, 0x2116, 0x2122, *range(0x2190, 0x219A), 0x2212]
FIGURES = [ord(c) for c in " %+,-./0123456789:°−"]
# file: (face of design/tools/px.py, characters)
FACES = {
    "ui": ("ui", FULL), "ui-bold": ("uib", FULL), "small": ("small", FULL), "small-bold": ("smallb", FULL),
    "head": ("head", FULL), "large": ("large", FULL), "read": ("read", READ), "read-bold": ("readb", READ),
    "read-large": ("readl", READ), "read-large-bold": ("readlb", READ),
    "num26": ("num24", [*ASCII, *(ord(c) for c in "°×÷−π€£")]), "num56": ("num48", FIGURES), "num84": ("num72", FIGURES),
    "term5": ("term5", None), "term6": ("term", None), "term8": ("term8", None),
}


def bits(rows):
    """Rows of 0/1 lists, packed without gaps, first pixel in the top bit."""
    flat = [b for r in rows for b in r]
    flat += [0] * (-len(flat) % 8)
    return bytes(sum(b << (7 - i) for i, b in enumerate(flat[k:k + 8])) for k in range(0, len(flat), 8))


def ranges(codes):
    out, n = [], 0
    for c in codes:
        if out and out[-1][0] + out[-1][1] == c:
            out[-1][1] += 1
        else:
            out.append([c, 1, n])
        n += 1
    return out


def pack(codes, cap, cell_w, cell_h, table, data):
    rs = ranges(codes)
    head = struct.pack("<2sBBBBHHH", b"HF", 1, cap, cell_w, cell_h, len(rs), len(codes), codes.index(63) if 63 in codes else 0)
    return head + b"".join(struct.pack("<HHH", *r) for r in rs) + table + data


def outline(face, want):
    ft = px.F[face]
    if isinstance(ft, px.Book):
        have = {c for c in want if ft.has(chr(c))}
    else:
        have = TTFont(ft.f.path).getBestCmap()
    codes = sorted(c for c in set(want) if c in have)
    table, data, seen = b"", b"", {}
    for c in codes:
        m = 8  # glyphs may start left of the pen
        im = Image.new("L", (160, 160), 255)
        ft.draw(ImageDraw.Draw(im), m, 40, chr(c), 0)
        box = im.point(lambda v: 255 - v).getbbox()
        x0, y0, x1, y1 = box or (m, 40, m, 40)
        b = bits([[int(im.getpixel((x, y)) == 0) for x in range(x0, x1)] for y in range(y0, y1)])
        if b not in seen:  # Latin A, Greek Alpha and Cyrillic A share one picture
            seen[b] = len(data)
            data += b
        table += struct.pack("<HBBBbb", seen[b], x1 - x0, y1 - y0, ft.adv(chr(c)), x0 - m, y0 - 40)
    return pack(codes, ft.cap, 0, 0, table, data)


def cell(face):
    ft = px.F[face]
    codes = sorted(c for c in ft.g if 32 <= c < 0x10000 and c != 0x7F)
    data = b"".join(bits([[r >> (ft.w - 1 - i) & 1 for i in range(ft.w)] for r in ft.g[c]]) for c in codes)
    return pack(codes, ft.cap, ft.w, ft.h, b"", data)


def stroke(w, h, *pts, top=0):
    """A small mark that ui.py draws as a 2 px line. The picture starts at
    (0, -top) of the line's own coordinates."""
    c = px.Canvas(w + 8, h + 8)
    c.line([(x + 4, y + 4) for x, y in pts], 2)
    return c.im.crop((4, 4 - top, 4 + w, 4 - top + h))


def icon_files():
    art = [("The app icons, 32 px.", [(f"APP_{n}", I.png(o, 32)) for n, o in I.APPS.items()]),
           ("The action icons, 16 px.", [(n, I.png(o, 16)) for n, o in I.ACTIONS.items()]),
           ("The status icons, 12 px.", [(f"STATUS_{n}", I.status(n)) for n in I.STATUS_ART] + [(f"BARS_{n}", I.cells(n)) for n in range(5)]),
           ("Marks inside widgets.", [("CHEVRON", stroke(6, 9, (0, 0), (4, 4), (0, 8))), ("TICK", stroke(8, 8, (0, 3), (2, 6), (7, 0))),
                                      ("TAB_BACK", stroke(6, 11, (4, 0), (0, 4), (4, 8), top=1))]),
           ("Large pictures.", [("HAND_16", I.png(I.HAND_SMALL, 16)), ("HAND_32", I.png(I.HAND, 32)), ("HAND_128", I.png(I.HAND, 32, 4)),
                                ("BELL_64", I.png(I.STATUS_BELL, 32, 2)), ("CARD_64", I.png(I.CARD, 32, 2))])]
    data, rs = b"", "// Written by assets/generate.py. Do not edit.\n"
    for note, group in art:
        rs += f"\n// {note}\n"
        for n, im in group:
            rs += f"icon!({n.upper()}, {im.width}, {im.height}, {len(data)});\n"
            data += bits([[int(im.getpixel((x, y)) == 0) for x in range(im.width)] for y in range(im.height)])
    return data, rs.encode()


def main():
    out = {HERE / f"{n}.hfnt": outline(f, w) if w else cell(f) for n, (f, w) in FACES.items()}
    out[HERE / "icons.bin"], out[HERE.parent / "src/icon_list.rs"] = icon_files()
    stale = [p for p, b in out.items() if not p.exists() or p.read_bytes() != b]
    if "--check" in sys.argv:
        sys.exit("stale: " + ", ".join(p.name for p in stale) if stale else 0)
    for p, b in out.items():
        p.write_bytes(b)
        n = struct.unpack_from("<H", b, 8)[0] if p.suffix == ".hfnt" else ""
        print(f"{p.name:16} {len(b):6} bytes  {n}")


if __name__ == "__main__":
    main()
