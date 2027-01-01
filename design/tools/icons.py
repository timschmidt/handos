"""HandOS icons and logo: one list of shapes each, written as SVG and as
1-bit PNG. Lines are 2 px with their centre on whole coordinates, so straight
strokes land exactly on pixels; curves are thresholded from 8x."""
import math

from PIL import Image, ImageDraw

S = 8  # supersampling


def L(*p, w=2):
    return ("line", p, w)


def P(*p, w=2, fill=None, c=1):
    return ("poly", p, w, fill, c)


def R(x, y, x2, y2, r=0, w=2, fill=None, c=1):
    return ("rect", (x, y, x2, y2), r, w, fill, c)


def C(x, y, r, w=2, fill=None, c=1):
    return ("circ", (x, y, r), w, fill, c)


def A(x, y, r, a, b, w=2):
    """Arc from a to b degrees, clockwise from 3 o'clock."""
    return ("arc", (x, y, r, a, b), w)


def X(*p, w=2):
    """A white line (cuts through black)."""
    return ("line", p, w, 0)


def pts(p):
    return list(zip(p[::2], p[1::2]))


def png(ops, size, scale=1):
    k = S * scale
    im = Image.new("L", (size * k, size * k), 255)
    d = ImageDraw.Draw(im)

    def stroke(q, w, col):
        q = [(x * k, y * k) for x, y in q]
        d.line(q, fill=col, width=round(w * k), joint="curve")
        r = w * k / 2
        for x, y in q:
            d.ellipse((x - r, y - r, x + r, y + r), fill=col)

    for o in ops:
        t = o[0]
        if t == "line":
            stroke(pts(o[1]), o[2], 255 if len(o) > 3 else 0)
        elif t == "poly":
            _, p, w, fill, c = o
            q, col = pts(p), 0 if c else 255
            if fill is not None:
                d.polygon([(x * k, y * k) for x, y in q], fill=0 if fill else 255)
            if w:
                stroke(q + [q[0], q[1]], w, col)
        elif t == "rect":
            _, (x, y, a, b), r, w, fill, c = o
            col, h = 0 if c else 255, w / 2
            box = [(x - h) * k, (y - h) * k, (a + h) * k - 1, (b + h) * k - 1]
            f = None if fill is None else (0 if fill else 255)
            d.rounded_rectangle(box, (r + h if r else 0) * k, fill=f, outline=col if w else None,
                                width=round(w * k))
        elif t == "circ":
            _, (x, y, r), w, fill, c = o
            col, h = 0 if c else 255, w / 2
            f = None if fill is None else (0 if fill else 255)
            d.ellipse([(x - r - h) * k, (y - r - h) * k, (x + r + h) * k - 1, (y + r + h) * k - 1],
                      fill=f, outline=col if w else None, width=round(w * k))
        elif t == "arc":
            _, (x, y, r, a, b), w = o
            h = w / 2
            d.arc([(x - r - h) * k, (y - r - h) * k, (x + r + h) * k, (y + r + h) * k], a, b,
                  fill=0, width=round(w * k))
    im = im.resize((size * scale, size * scale), Image.BOX)
    return im.point(lambda v: 0 if v < 128 else 255)


def svg(ops, size, title, tile=False):
    ink, paper = ("#fff", "#000") if tile else ("currentColor", "#fff")
    col = lambda c: ink if c else paper
    out = [f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}" role="img" '
           f'aria-label="{title}" fill="none" stroke-linecap="round" stroke-linejoin="round">',
           f"<title>{title}</title>"]
    for o in ops:
        t = o[0]
        if t == "line":
            s = " ".join(f"{x},{y}" for x, y in pts(o[1]))
            out.append(f'<polyline points="{s}" stroke="{col(len(o) == 3)}" stroke-width="{o[2]}"/>')
        elif t == "poly":
            _, p, w, fill, c = o
            s = " ".join(f"{x},{y}" for x, y in pts(p))
            f = "none" if fill is None else col(fill)
            st = f' stroke="{col(c)}" stroke-width="{w}"' if w else ""
            out.append(f'<polygon points="{s}" fill="{f}"{st}/>')
        elif t == "rect":
            _, (x, y, a, b), r, w, fill, c = o
            f = "none" if fill is None else col(fill)
            st = f' stroke="{col(c)}" stroke-width="{w}"' if w else ""
            out.append(f'<rect x="{x}" y="{y}" width="{a - x}" height="{b - y}" rx="{r}" fill="{f}"{st}/>')
        elif t == "circ":
            _, (x, y, r), w, fill, c = o
            f = "none" if fill is None else col(fill)
            st = f' stroke="{col(c)}" stroke-width="{w}"' if w else ""
            out.append(f'<circle cx="{x}" cy="{y}" r="{r}" fill="{f}"{st}/>')
        elif t == "arc":
            _, (x, y, r, a, b), w = o
            p = lambda g: (round(x + r * math.cos(math.radians(g)), 2),
                           round(y + r * math.sin(math.radians(g)), 2))
            (x1, y1), (x2, y2) = p(a), p(b)
            big = int((b - a) % 360 > 180)
            out.append(f'<path d="M{x1} {y1}A{r} {r} 0 {big} 1 {x2} {y2}" stroke="{ink}" stroke-width="{w}"/>')
    return "\n".join(out + ["</svg>", ""])


def star(cx, cy, r, r2, n=5):
    q = []
    for i in range(2 * n):
        a, k = math.pi * i / n - math.pi / 2, r if i % 2 == 0 else r2
        q += [round(cx + k * math.cos(a), 1), round(cy + k * math.sin(a), 1)]
    return q


def gear(cx, cy, r, r2, n=8):
    q = []
    for i in range(n):
        for da, k in ((-.24, r2), (-.15, r), (.15, r), (.24, r2)):
            a = 2 * math.pi * (i + da) / n
            q += [round(cx + k * math.cos(a), 1), round(cy + k * math.sin(a), 1)]
    return q


# 32 x 32, drawn inside 3..29 -------------------------------------------------
APPS = {
    "calendar": [R(4, 6, 28, 28, 3), R(4, 6, 28, 12, 2, fill=1), L(10, 3, 10, 8), L(22, 3, 22, 8), X(10, 6, 10, 8, w=1), X(22, 6, 22, 8, w=1),
                 R(9, 16, 11, 18, w=0, fill=1), R(15, 16, 17, 18, w=0, fill=1), R(21, 16, 23, 18, w=0, fill=1),
                 R(9, 22, 11, 24, w=0, fill=1), R(14, 21, 18, 25, w=0, fill=1)],
    "contacts": [R(6, 4, 27, 28, 3), C(16.5, 12, 3.5), A(16.5, 24, 6, 180, 360), L(10.5, 24, 22.5, 24),
                 L(3, 9, 8, 9), L(3, 16, 8, 16), L(3, 23, 8, 23)],
    "tasks": [R(4, 4, 28, 28, 3), P(8, 11, 10, 13, 14, 8, 10, 13, w=2), L(17, 11, 24, 11), R(8, 18, 13, 23, 0), L(17, 21, 24, 21)],
    "notes": [P(6, 4, 20, 4, 26, 10, 26, 28, 6, 28), L(20, 4, 20, 10, 26, 10), L(10, 15, 22, 15), L(10, 19, 22, 19), L(10, 23, 17, 23)],
    "messages": [P(4, 5, 28, 5, 28, 21, 15, 21, 9, 27, 9, 21, 4, 21), L(9, 11, 23, 11), L(9, 15, 18, 15)],
    "phone": [P(6, 5, 11, 4, 14, 11, 11, 14, 18, 21, 21, 18, 28, 21, 27, 26, 23, 28, 14, 24, 8, 18, 4, 9, w=2)],
    "maps": [P(4, 7, 12, 4, 20, 7, 28, 4, 28, 25, 20, 28, 12, 25, 4, 28), L(12, 4, 12, 25), L(20, 7, 20, 28)],
    "terminal": [R(3, 5, 29, 27, 3, fill=1), X(8, 11, 13, 16, 8, 21), X(16, 21, 23, 21)],
    "files": [P(4, 26, 4, 7, 12, 7, 15, 10, 28, 10, 28, 26), L(4, 14, 28, 14)],
    "settings": [P(*gear(16, 16, 13, 9.5)), C(16, 16, 4)],
    "music": [L(12, 24, 12, 6, 26, 4, 26, 22), L(12, 11, 26, 9), C(9, 24, 3, fill=1), C(23, 22, 3, fill=1)],
    "recorder": [R(12, 3, 20, 18, 4), A(16, 15, 9, 0, 180), L(16, 24, 16, 28), L(11, 28, 21, 28)],
    "reader": [L(16, 8, 16, 27), P(16, 8, 11, 5, 3, 5, 3, 24, 11, 24, 16, 27, 21, 24, 29, 24, 29, 5, 21, 5), L(7, 11, 12, 11), L(7, 16, 12, 16), L(20, 11, 25, 11), L(20, 16, 25, 16)],
    "pictures": [R(3, 5, 29, 27, 2), C(10, 12, 2), L(4, 24, 12, 17, 17, 22, 22, 14, 28, 21)],
    "calculator": [R(6, 3, 26, 29, 3), R(10, 7, 22, 12), *[R(x, y, x + 2, y + 2, w=0, fill=1) for y in (16, 20, 24) for x in (10, 15, 20)]],
    "clock": [C(16, 16, 12), L(16, 8, 16, 16, 22, 19)],
    "vault": [P(16, 3, 27, 7, 27, 16, 22, 24, 16, 29, 10, 24, 5, 16, 5, 7), C(16, 13, 3, fill=1), L(16, 14, 16, 21)],
    "mesh": [L(16, 7, 6, 24), L(16, 7, 26, 24), L(6, 24, 26, 24), L(16, 7, 16, 18), L(6, 24, 16, 18, 26, 24), C(16, 6, 3, fill=1), C(6, 24, 3, fill=0), C(26, 24, 3, fill=0), C(16, 18, 2, fill=1)],
    "games": [R(3, 10, 29, 24, 6), L(9, 14, 9, 20), L(6, 17, 12, 17), C(21, 19, 1, fill=1), C(25, 15, 1, fill=1)],
    "mail": [R(3, 7, 29, 25, 2), L(4, 9, 16, 18, 28, 9)],
    "satellite": [C(16, 16, 3, fill=1), C(16, 16, 9), L(16, 2, 16, 7), L(16, 25, 16, 30), L(2, 16, 7, 16), L(25, 16, 30, 16)],
    "scope": [R(3, 5, 29, 27, 3), L(6, 20, 10, 20, 12, 10, 16, 24, 19, 13, 21, 18, 26, 18)],
    "sync": [A(16, 16, 11, 200, 340), A(16, 16, 11, 20, 160), P(28, 6, 28, 13, 21, 13, fill=1, w=1), P(4, 26, 4, 19, 11, 19, fill=1, w=1)],
    "find": [C(13, 13, 9), L(20, 20, 28, 28, w=4)],
    "apps": [*[R(x, y, x + 6, y + 6, 1) for y in (5, 13, 21) for x in (5, 13, 21)]],
    "rune": [P(5, 28, 5, 11, 11, 4, 21, 4, 27, 11, 27, 28), L(12, 9, 12, 23), L(12, 9, 20, 13, 13, 17, 20, 23)],
    "runeapp": [R(4, 4, 28, 28, 6), P(16, 10, 22, 16, 16, 22, 10, 16, fill=1)],
}

# 16 x 16, drawn inside 1..15 ----------------------------------------------
ACTIONS = {
    "back": [L(10, 3, 5, 8, 10, 13)],
    "forward": [L(6, 3, 11, 8, 6, 13)],
    "up": [L(3, 10, 8, 5, 13, 10)],
    "down": [L(3, 6, 8, 11, 13, 6)],
    "menu": [L(3, 4, 13, 4), L(3, 8, 13, 8), L(3, 12, 13, 12)],
    "more": [C(3, 8, 1, w=1, fill=1), C(8, 8, 1, w=1, fill=1), C(13, 8, 1, w=1, fill=1)],
    "add": [L(8, 3, 8, 13), L(3, 8, 13, 8)],
    "remove": [L(3, 8, 13, 8)],
    "close": [L(4, 4, 12, 12), L(12, 4, 4, 12)],
    "check": [L(3, 9, 6, 12, 13, 4)],
    "find": [C(7, 7, 4), L(10, 10, 14, 14)],
    "send": [P(2, 3, 14, 8, 2, 13, 4, 8, fill=1, w=1)],
    "trash": [L(3, 4, 13, 4), L(6, 2, 10, 2), P(4, 5, 12, 5, 11, 14, 5, 14)],
    "edit": [P(3, 13, 4, 10, 11, 3, 13, 5, 6, 12, w=1.5)],
    "share": [L(8, 10, 8, 2), L(5, 5, 8, 2, 11, 5), L(3, 9, 3, 14, 13, 14, 13, 9)],
    "locate": [C(8, 8, 4), L(8, 1, 8, 4), L(8, 12, 8, 15), L(1, 8, 4, 8), L(12, 8, 15, 8)],
    "layers": [P(8, 2, 14, 6, 8, 10, 2, 6), L(2, 10, 8, 14, 14, 10)],
    "download": [L(8, 2, 8, 10), L(5, 7, 8, 10, 11, 7), L(3, 14, 13, 14)],
    "play": [P(5, 3, 13, 8, 5, 13, fill=1)],
    "pause": [R(4, 3, 6, 13, w=1, fill=1), R(10, 3, 12, 13, w=1, fill=1)],
    "prev": [P(13, 3, 6, 8, 13, 13, fill=1), L(3, 3, 3, 13)],
    "next": [P(3, 3, 10, 8, 3, 13, fill=1), L(13, 3, 13, 13)],
    "record": [C(8, 8, 5, fill=1)],
    "stop": [R(4, 4, 12, 12, fill=1)],
    "call": [P(3, 3, 6, 2, 7, 6, 6, 7, 9, 10, 10, 9, 14, 10, 13, 13, 11, 14, 6, 11, 3, 7, w=1, fill=1)],
    "keyboard": [R(1, 4, 15, 12, 1, w=1.5), L(4, 7, 5, 7, w=1.5), L(8, 7, 8.5, 7, w=1.5), L(11, 7, 12, 7, w=1.5), L(5, 10, 11, 10, w=1.5)],
    "lock": [R(3, 7, 13, 14, 1, fill=1), A(8, 6, 3, 180, 360), L(5, 6, 5, 7), L(11, 6, 11, 7)],
    "star": [P(*star(8, 8.3, 6.5, 2.8), w=1, fill=1)],
    "folder": [P(2, 13, 2, 3, 6, 3, 8, 5, 14, 5, 14, 13)],
    "file": [P(4, 2, 9, 2, 12, 5, 12, 14, 4, 14)],
    "shield": [P(8, 1, 13, 3, 13, 8, 11, 12, 8, 15, 5, 12, 3, 8, 3, 3, w=1, fill=1), C(8, 6.5, 1.5, w=1, fill=0, c=0), R(7.5, 7.5, 8.5, 10.5, w=1, fill=0, c=0)],
    "own": [P(8, 3, 13, 8, 8, 13, 3, 8, w=1, fill=1)],
    "person": [C(8, 5, 2.5), A(8, 14, 5, 180, 360), L(3, 14, 13, 14)],
    "pin": [P(8, 15, 3, 8, 3, 4, 6, 1, 10, 1, 13, 4, 13, 8, w=1, fill=1), C(8, 6, 1.5, w=1, fill=0, c=0)],
    "alert": [P(8, 1.5, 15, 14, 1, 14), L(8, 6, 8, 9), L(8, 11.5, 8, 11.8)],
    "erase": [P(1, 8, 5, 3, 15, 3, 15, 13, 5, 13, w=1.5), L(7.5, 6, 11.5, 10, w=1.5), L(11.5, 6, 7.5, 10, w=1.5)],
    "repeat": [L(3, 8, 3, 5, 12, 5), L(10, 2, 13, 5, 10, 8, w=1.5), L(13, 9, 13, 12, 4, 12), L(6, 9.5, 3.5, 12, 6, 14.5, w=1.5)],
}

# 12 x 12 status icons, pixel by pixel ----------------------------------------
STATUS_ART = {
    "wifi": "............|..########..|.#........#.|#..######..#|..#......#..|....####....|...#....#...|............|.....##.....|.....##.....|............|............",
    "bluetooth": ".....#......|.....##.....|.....#.#....|..#..#..#...|...#.#.#....|....###.....|....###.....|...#.#.#....|..#..#..#...|.....#.#....|.....##.....|.....#......",
    "mesh": "....###.....|....###.....|....###.....|...#...#....|..#.....#...|..#......#..|.#.......##.|###.....####|#.########.#|###.....####|............|............",
    "gps": ".....#......|.....#......|...#####....|..#.....#...|..#..#..#...|###.###.###.|..#..#..#...|..#.....#...|...#####....|.....#......|.....#......|............",
    "sd": "..######....|..#.....#...|..#.#.#..#..|..#.#.#..#..|..#......#..|..#......#..|..#......#..|..#......#..|..#......#..|..#......#..|..########..|............",
    "usb": ".....#......|....###.....|.....#......|.....#..##..|.##..#..##..|.##..#..#...|..#..#.#....|..#..##.....|...#.#......|....##......|....###.....|....###.....",
    "alarm": ".....#......|....###.....|...#####....|..#######...|..#######...|..#######...|..#######...|..#######...|.#########..|............|....###.....|.....#......",
    "lock": "...####.....|..#....#....|..#....#....|..#....#....|.########...|.########...|.###..###...|.###..###...|.########...|.########...|............|............",
    "mute": "....#.......|...##.......|.####.#...#.|.####..#.#..|.####...#...|.####..#.#..|.####.#...#.|...##.......|....#.......|............|............|............",
    "record": "............|...#####....|..#######...|.#########..|.#########..|.#########..|.#########..|.#########..|..#######...|...#####....|............|............",
    "track": ".........##.|........####|........####|.........##.|....##......|...#..#.....|...#...#..#.|..#.....##..|..#.........|.##.........|####........|.##.........",
    "charge": "......#.....|.....##.....|....##......|...##.......|..#######...|.....##.....|....##......|...##.......|...#........|............|............|............",
    "sync": "...####.#...|..#....##...|.#....###...|.#..........|............|............|........#...|..###...#...|..##...#....|..#.###.....|............|............",
    "night": "....###.....|..###.......|.###........|.##.........|###.........|###.........|###.......#.|.###.....##.|.##########.|..########..|....####....|............",
    "star": ".....#......|.....#......|....###.....|....###.....|###########.|.#########..|..#######...|...#####....|..#######...|..###.###...|.##.....##..|............",
    "message": "###########.|#.........#.|#..######.#.|#.........#.|#..####...#.|#.........#.|###########.|..##........|..#.........|............|............|............",
}


def status(name):
    rows = STATUS_ART[name].split("|")
    im = Image.new("L", (12, 12), 255)
    for y, r in enumerate(rows):
        assert len(r) == 12, (name, y, len(r))
        for x, ch in enumerate(r):
            if ch == "#":
                im.putpixel((x, y), 0)
    assert len(rows) == 12, name
    return im


def cells(n, total=4):
    """Cellular bars."""
    im = Image.new("L", (12, 12), 255)
    d = ImageDraw.Draw(im)
    for i in range(total):
        h = 3 + 2 * i
        box = (i * 3, 9 - h, i * 3 + 1, 9)
        d.rectangle(box, fill=0) if i < n else im.putpixel((i * 3, 9), 0)
    return im


def battery(pct, charging=False):
    """18 x 10, five 2 px segments."""
    im = Image.new("L", (18, 10), 255)
    d = ImageDraw.Draw(im)
    d.rectangle((0, 0, 15, 9), outline=0)
    d.rectangle((16, 3, 17, 6), fill=0)
    d.rectangle((2, 2, 2 + round(11 * pct / 100), 7), fill=0)
    if charging:
        for x, y in ((8, 1), (7, 2), (6, 3), (5, 4), (6, 4), (7, 4), (8, 4), (9, 4), (10, 4), (9, 5), (8, 6), (7, 7), (6, 8)):
            for i, j in ((x - 1, y), (x + 1, y)):
                if 0 < i < 15:
                    im.putpixel((i, j), 255)
        for x, y in ((8, 1), (7, 2), (6, 3), (5, 4), (6, 4), (7, 4), (8, 4), (9, 4), (10, 4), (9, 5), (8, 6), (7, 7), (6, 8)):
            im.putpixel((x, y), 0)
    return im


STATUS_BELL = [P(16, 5, 22, 8, 24, 13, 24, 20, 28, 25, 4, 25, 8, 20, 8, 13, 10, 8, fill=1), C(16, 4, 1.5, fill=1), A(16, 26, 4, 0, 180, w=2.5)]
# The icon that the packet's sample Rune app got from the icon editor: a sprout.
HABITS = [L(16, 28, 16, 13), P(16, 21, 10, 20, 6, 16, 4, 10, 10, 11, 14, 15), P(16, 15, 18, 9, 22, 6, 28, 4, 27, 10, 23, 14, fill=1), L(9, 28, 23, 28)]
CARD = [P(8, 4, 20, 4, 25, 9, 25, 28, 8, 28), L(12, 8, 12, 12), L(16, 8, 16, 12), L(20, 9, 20, 12), L(12, 17, 21, 24), L(21, 17, 12, 24)]

# The logo: an open hand whose fingers are signal bars, holding one pixel.
HAND = [R(8, 9, 11, 22, 1.5, w=0, fill=1), R(12.5, 5, 15.5, 22, 1.5, w=0, fill=1), R(17, 3, 20, 22, 1.5, w=0, fill=1),
        R(21.5, 7, 24.5, 22, 1.5, w=0, fill=1), R(8, 16, 24.5, 29, 5, w=0, fill=1), L(10, 24, 4.5, 17.5, w=3.4),
        R(14, 20, 18.5, 24.5, w=0, fill=0)]
HAND_SMALL = [R(4, 5, 6, 12, .5, w=0, fill=1), R(7, 2, 9, 12, .5, w=0, fill=1), R(10, 1, 12, 12, .5, w=0, fill=1),
              R(13, 4, 15, 12, .5, w=0, fill=1), R(4, 8, 15, 15, 2, w=0, fill=1), L(5, 12, 2, 9, w=2), R(8, 10, 11, 13, w=0, fill=0)]
