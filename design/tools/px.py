"""HandOS design toolkit: a 1-bit canvas, fonts and widgets.

Everything is drawn in whole pixels at the panel's native 240 x 320, black or
white, exactly as the firmware must draw it. Grey levels exist only through
`Canvas.gray_image` (pictures). Sizes come from tokens.toml.
"""
import math
import pathlib
import tomllib

from PIL import Image, ImageDraw, ImageFont

import ft

ROOT = pathlib.Path(__file__).resolve().parent.parent
T = tomllib.loads((ROOT / "tokens.toml").read_text())
W, H = T["screen"]["width"], T["screen"]["height"]
TITLE, BAR = T["layout"]["title_bar"], T["layout"]["command_bar"]
ROW, ROWC = T["layout"]["row"], T["layout"]["row_compact"]
TOP, BOT = TITLE, H - BAR
B, Wh = 0, 255
FD = "/usr/share/fonts/"


def plot(d, glyph, x, y, fill):
    """One glyph of `ft`, with its pen at x on the line y."""
    rows, left, up, _ = glyph
    for j, row in enumerate(rows):
        for i, bit in enumerate(row):
            if bit:
                d.point((x + left + i, y - up + j), fill=fill)


class TTF:
    """An outline font hinted to 1 bit, one integer advance per glyph."""

    def __init__(self, path, size, track=0):
        self.f = ft.Font(FD + path, size)
        # Every page is laid out by these widths.
        self.by = ImageFont.truetype(FD + path, size, layout_engine=ImageFont.Layout.BASIC)
        self.track = track
        self.cap = self.f.glyph("H")[2]

    def has(self, c):
        return self.f.has(c)

    def adv(self, c):
        return max(1, round(self.by.getlength(c, mode="1"))) + self.track

    def width(self, s):
        return sum(self.adv(c) for c in s)

    def draw(self, d, x, y, s, fill):
        for c in s:
            plot(d, self.f.glyph(c), x, y + self.cap, fill)
            x += self.adv(c)
        return x


class Book:
    """Literata for books, cut for a size in points and a weight. The rare letters that it does not have come from
    DejaVu Serif, a little smaller, as its small letters are larger."""

    def __init__(self, size, points, weight, spare):
        self.f = ft.Font(ROOT / "fonts/Literata.ttf", size, (points, weight))
        self.spare = ft.Font(FD + "dejavu-serif-fonts/DejaVuSerifCondensed" + spare, size - 1)
        self.cap = self.f.glyph("H")[2]

    def has(self, c):
        return self.f.has(c) or self.spare.has(c)

    def glyph(self, c):
        return (self.f if self.f.has(c) or not self.spare.has(c) else self.spare).glyph(c)

    def adv(self, c):
        return self.glyph(c)[3]

    def width(self, s):
        return sum(self.adv(c) for c in s)

    def draw(self, d, x, y, s, fill):
        for c in s:
            glyph = self.glyph(c)
            plot(d, glyph, x, y + self.cap, fill)
            x += glyph[3]
        return x


class BDF:
    """A fixed-cell bitmap font (the terminal faces)."""

    def __init__(self, path):
        self.g, cur, rows, on = {}, None, [], False
        for ln in (ROOT / path).read_text().splitlines():
            p = ln.split()
            if not p:
                continue
            if p[0] == "FONTBOUNDINGBOX":
                self.w, self.h = int(p[1]), int(p[2])
            elif p[0] == "ENCODING":
                cur = int(p[1])
            elif p[0] == "BITMAP":
                rows, on = [], True
            elif p[0] == "ENDCHAR":
                self.g[cur], on = rows, False
            elif on:
                rows.append(int(p[0], 16) >> (len(p[0]) * 4 - self.w))
        self.top, self.cap = 0, self.h

    def width(self, s):
        return self.w * len(s)

    def draw(self, d, x, y, s, fill):
        for c in s:
            for j, r in enumerate(self.g.get(ord(c), self.g[63])):
                for i in range(self.w):
                    if r >> (self.w - 1 - i) & 1:
                        d.point((x + i, y + j), fill=fill)
            x += self.w
        return x


DJ, FI = "dejavu-sans-fonts/DejaVuSans", "mozilla-fira/FiraSans"
F = {
    "ui": TTF(DJ + ".ttf", 12),
    "uib": TTF(DJ + "-Bold.ttf", 12),
    "small": TTF(DJ + ".ttf", 10),
    "smallb": TTF(DJ + "-Bold.ttf", 10),
    "head": TTF(DJ + "Condensed-Bold.ttf", 17),
    "large": TTF(DJ + "Condensed.ttf", 17),
    "read": Book(16, 10, 400, ".ttf"),
    "readb": Book(17, 12, 700, "-Bold.ttf"),
    "readl": Book(20, 12, 400, ".ttf"),
    "readlb": Book(21, 18, 700, "-Bold.ttf"),
    "num24": TTF(FI + "-Medium.otf", 26),
    "num48": TTF(FI + "-Medium.otf", 56),
    "num72": TTF(FI + "-Medium.otf", 84),
    "term5": BDF("fonts/spleen-5x8.bdf"),
    "term": BDF("fonts/spleen-6x12.bdf"),
    "term8": BDF("fonts/spleen-8x16.bdf"),
}


def pattern(name, x, y):
    """The five fills. True = black."""
    if name == "p50":
        return (x + y) % 2 == 0
    if name == "p25":
        return (x + y % 2 * 2) % 4 == 0
    if name == "p12":
        return x % 4 == 0 and y % 4 == 0 or x % 4 == 2 and y % 4 == 2
    if name == "hatch":
        return (x + y) % 4 == 0
    if name == "lines":
        return y % 3 == 0
    raise KeyError(name)


class Canvas:
    def __init__(self, w=W, h=H, bg=Wh):
        self.im = Image.new("L", (w, h), bg)
        self.d = ImageDraw.Draw(self.im)
        self.w, self.h = w, h
        self.gray = False

    # -- primitives (x, y, w, h) ------------------------------------------
    def rect(self, x, y, w, h, fill=B):
        if w > 0 and h > 0:
            self.d.rectangle((x, y, x + w - 1, y + h - 1), fill=fill)

    def frame(self, x, y, w, h, t=1, c=B, r=0, fill=None):
        if r:
            self.d.rounded_rectangle((x, y, x + w - 1, y + h - 1), r, fill=fill, outline=c, width=t)
        else:
            self.d.rectangle((x, y, x + w - 1, y + h - 1), fill=fill, outline=c, width=t)

    def rrect(self, x, y, w, h, r, fill=B):
        self.d.rounded_rectangle((x, y, x + w - 1, y + h - 1), r, fill=fill)

    def pat(self, x, y, w, h, name, mask=None):
        for j in range(max(0, y), min(self.h, y + h)):
            for i in range(max(0, x), min(self.w, x + w)):
                if mask is None or mask(i, j):
                    self.im.putpixel((i, j), B if pattern(name, i, j) else Wh)

    def hline(self, x, y, w, c=B):
        self.rect(x, y, w, 1, c)

    def dots(self, x, y, w, c=B):
        for i in range(x, x + w, 2):
            self.im.putpixel((i, y), c)

    def line(self, pts, w=1, c=B):
        self.d.line(pts, fill=c, width=w, joint="curve")

    def invert(self, x, y, w, h):
        box = (x, y, x + w, y + h)
        self.im.paste(self.im.crop(box).point(lambda v: 255 - v), box)

    # -- text: y is the top of the capitals -------------------------------
    def text(self, x, y, s, f="ui", c=B, align="l", w=None):
        ft = F[f]
        if w is not None:
            s = fit(s, f, w)
        if align == "r":
            x -= ft.width(s)
        elif align == "c":
            x -= ft.width(s) // 2
        ft.draw(self.d, x, y, s, c)
        return x + ft.width(s)

    def para(self, x, y, s, w, f="ui", lead=16, c=B, maxl=99):
        for ln in wrap(s, f, w)[:maxl]:
            self.text(x, y, ln, f, c)
            y += lead
        return y

    def icon(self, im, x, y, c=B):
        """Blit a 1-bit icon; white pixels are transparent."""
        self.im.paste(c, (x, y), im.point(lambda v: 255 - v))

    def gray_image(self, im, x, y):
        self.gray = True
        self.im.paste(im, (x, y))


def fit(s, f, w):
    if F[f].width(s) <= w:
        return s
    while s and F[f].width(s + "…") > w:
        s = s[:-1]
    return s.rstrip() + "…"


def wrap(s, f, w):
    out = []
    for para in s.split("\n"):
        ln = ""
        for word in para.split(" "):
            t = f"{ln} {word}".strip() if ln else word
            if F[f].width(t) > w and ln:
                out.append(ln)
                ln = word
            else:
                ln = t
        out.append(ln)
    return out
