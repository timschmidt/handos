"""HandOS widgets, drawn from the tokens. Each function is the reference
drawing of one component in README.md section 6."""
import icons as I
from px import B, BAR, BOT, Canvas, F, H, ROW, ROWC, T, TITLE, TOP, W, Wh, fit, wrap

CLOCK = "10:41"

# What the status area shows, from the clock outwards. One state for the whole
# packet: three unread messages, mesh and Wi-Fi on. Screens that need another
# one name it.
STATE = ("message", "mesh", "wifi")
ON_4G = ("message", "cell", "mesh", "wifi")
WITH_GPS = ("message", "gps", "mesh", "wifi")


def act(name, cache={}):
    if name not in cache:
        cache[name] = I.png(I.ACTIONS[name], 16)
    return cache[name]


def app_icon(name, cache={}):
    if name not in cache:
        cache[name] = I.png(I.APPS[name], 32)
    return cache[name]


# Set while a screen with large text is drawn: see screens_large.py.
LARGE = False


def status_w(icons, clock=CLOCK, sign=None, large=False, **_):
    return 18 + 5 + F["head" if large else "uib"].width(clock) + 15 * len(icons) + (keycap_w(sign) + 4 if sign else 0)


def status_row(c, right, y, icons=STATE, pct=72, charging=False, clock=CLOCK, ink=B, sign=None, large=None):
    """Right to left: battery, clock, then what is switched on."""
    f = "head" if (LARGE if large is None else large) else "uib"
    x = right - 18
    c.icon(I.battery(pct, charging), x, y, ink)
    x -= 5
    x -= F[f].width(clock)
    c.text(x, y - (F[f].cap - 9) // 2, clock, f, ink)
    for n in icons:
        x -= 15
        c.icon(I.cells(3) if n == "cell" else I.status(n), x, y - 1, ink)
    if sign:
        x -= keycap_w(sign) + 4
        keycap(c, x, y - 2, sign, ink)
    return x


def system_line(c, status=True):
    """The line of HandOS itself, above whatever it asks: black from edge to
    edge, with the hand. No app draws there. The status is that of the title
    which it covers."""
    c.rect(0, 0, W, TITLE)
    c.icon(I.png(I.HAND_SMALL, 16), 6, 3, Wh)
    c.text(27, 4 if LARGE else 5, "HandOS", "head" if LARGE else "uib", Wh)
    if status:
        icons, kw = getattr(c, "status", (STATE, {}))
        status_row(c, W - 4, 5, icons, ink=Wh, **kw)


def title(c, name, icons=STATE, back=False, mark=None, **kw):
    """Tab on the left, 2 px rule, status on the right. The mark is an icon
    before the name, for apps in Rune: "own" for one of the owner, and "person"
    in a white tab for one from someone else."""
    c.status = icons, kw
    before = 20 if mark else 0
    extra = 16 + (12 if back else 0) + before

    def room(large):
        return W - 4 - status_w(icons, large=large, **kw) - 6 - extra

    # The clock is large only where that takes nothing from the name.
    big = LARGE and [F[f].width(name) <= room(True) for f in ("head", "uib")] == [F[f].width(name) <= room(False) for f in ("head", "uib")]
    status_row(c, W - 4, 5, icons, large=big, **kw)
    face = "head" if LARGE and not F["head"].width(name) > room(big) >= F["uib"].width(name) else "uib"
    name = fit(name, face, room(big))
    tw = F[face].width(name) + extra
    c.rrect(0, 0, tw, TITLE, T["layout"]["radius_tab"])
    c.rect(0, 0, 6, TITLE)
    c.rect(0, TITLE - 6, tw, 6)
    c.rect(0, TITLE - 2, W, 2)
    ink = Wh
    if mark == "person":
        ink = B
        c.rrect(2, 2, tw - 4, TITLE - 4, T["layout"]["radius_tab"] - 2, Wh)
        c.rect(2, 2, 6, TITLE - 4, Wh)
        c.rect(2, TITLE - 8, tw - 4, 6, Wh)
    if back:
        c.line([(9, 5), (5, 9), (9, 13)], 2, ink)
    x = 8 + (8 if back else 0)
    if mark:
        c.icon(act(mark), x - 2, (TITLE - 16) // 2, ink)
    c.text(x + before, 5 - (F[face].cap - 9) // 2, name, face, ink)


def button(c, x, y, w, label=None, icon=None, on=False, h=26, default=False, disabled=False, f=None):
    c.frame(x, y, w, h, 1, r=T["layout"]["radius"], fill=B if on else Wh)
    if default:
        c.frame(x - 2, y - 2, w + 4, h + 4, 1, r=6)
        c.frame(x, y, w, h, 1, r=4, fill=B if on else Wh)
    ink = Wh if on else B
    iw = 16 if icon else 0
    if not f:
        f = "large" if LARGE and h >= 20 and label and F["large"].width(label) + (iw + 4 if iw else 0) + 8 <= w else "ui"
    lw = F[f].width(label) if label else 0
    gx = x + (w - iw - lw - (4 if iw and lw else 0)) // 2
    if icon:
        c.icon(act(icon), gx, y + (h - 16) // 2, ink)
        gx += iw + 4
    if label:
        c.text(gx, y + (h - F[f].cap) // 2, label, f, ink)
    if disabled:
        for j in range(y + 1, y + h - 1):
            for i in range(x + 1, x + w - 1):
                if (i + j) % 2:
                    c.im.putpixel((i, j), Wh)
    return x + w


def bar(c, *items, right=()):
    """The command bar: actions from the left, view controls at the right.
    An item is a label, an "icon:name", or (label, options)."""
    c.rect(0, BOT, W, BAR, Wh)
    c.rect(0, BOT, W, 1)

    def norm(it):
        lab, o = it if isinstance(it, tuple) else (it, {})
        ic = None
        if lab.startswith("icon:"):
            ic, _, lab = lab[5:].partition("|")
        fixed = o.pop("w", None)
        w, big = (fixed or (F[f].width(lab) + 18 if lab else 0) + (18 if ic else 0) + (12 if ic and not lab else 0) for f in ("ui", "large"))
        return lab or None, ic, w, big, o

    def need(it):
        if isinstance(it, str) and it.startswith("pop:"):
            return F["ui"].width(it[4:]) + 14, F["large"].width(it[4:]) + 14
        # Widths only: what is taken out of the options stays for the drawing.
        return norm((it[0], dict(it[1])) if isinstance(it, tuple) else it)[2:4]

    # The first ones are large, as far as all still stand beside each other.
    faces = []
    widths = [need(it) for it in (*items, *reversed(right))]
    free = W - 7 - sum(w + 5 for w, _ in widths)
    for w, big in widths:
        faces.append("large" if LARGE and big - w <= free else "ui")
        free -= big - w if faces[-1] == "large" else 0
    faces = iter(faces)

    x = 6
    for it in items:
        lab, ic, w, big, o = norm(it)
        f = next(faces)
        w = big if f == "large" else w
        button(c, x, BOT + 5, w, lab, ic, f=f, **o)
        x += w + 5
    x = W - 6
    for it in reversed(right):
        if isinstance(it, str) and it.startswith("pop:"):
            lab = it[4:]
            f = next(faces)
            w = F[f].width(lab) + 14
            popup(c, x - w, BOT + 14, lab, f=f)
        else:
            lab, ic, w, big, o = norm(it)
            f = next(faces)
            w = big if f == "large" else w
            button(c, x - w, BOT + 5, w, lab, ic, f=f, **o)
        x -= w + 5


def popup(c, x, y, label, ink=B, f="ui"):
    """A pop-up trigger: a triangle, then the current value."""
    for i in range(4):
        c.rect(x + i, y + 3 + i, 7 - 2 * i, 1, ink)
    return c.text(x + 11, y - (F[f].cap - 9) // 2, label, f, ink)


def row(c, y, text, sub=None, value=None, icon=None, sel=False, h=ROW, chev=False, bold=False, x0=0, w=W, rule=True, check=None, toggle=None, status=None, corner=None):
    if sel:
        c.rect(x0, y, w, h)
    ink = Wh if sel else B
    x, r = x0 + 8, x0 + w - 8
    mid = y + (h - 9) // 2
    if check is not None:
        checkbox(c, x, y + (h - 13) // 2, check, ink)
        x += 21
    if icon:
        c.icon(act(icon), x, y + (h - 16) // 2, ink)
        x += 22
    if toggle is not None:
        switch(c, r - 28, y + (h - 14) // 2, toggle, ink)
        r -= 34
    if chev:
        c.line([(r - 5, mid), (r - 1, mid + 4), (r - 5, mid + 8)], 2, ink)
        r -= 12
    if value:
        c.text(r, mid, value, "ui", ink, "r")
        r -= F["ui"].width(value) + 8
    if status:
        c.icon(I.status(status), r - 12, mid - 1, ink)
        r -= 16
    f = "uib" if bold else "ui"
    end = r
    if corner:
        c.text(r, y + 6, corner, "small", ink, "r")
        end -= F["small"].width(corner) + 8
    if sub:
        c.text(x, y + 6, text, f, ink, w=end - x)
        c.text(x, y + 20, sub, "small", ink, w=r - x)
    else:
        c.text(x, mid, text, f, ink, w=r - x)
    if rule and not sel:
        c.dots(x0 + 8, y + h - 1, w - 16)


def checkbox(c, x, y, on, ink=B):
    c.frame(x, y, 13, 13, 1, ink)
    if on:
        c.line([(x + 3, y + 6), (x + 5, y + 9), (x + 10, y + 3)], 2, ink)


def radio(c, x, y, on, ink=B):
    c.d.ellipse((x, y, x + 12, y + 12), outline=ink)
    if on:
        c.d.ellipse((x + 3, y + 3, x + 9, y + 9), fill=ink)


def switch(c, x, y, on, ink=B):
    pap = B if ink == Wh else Wh
    c.frame(x, y, 28, 14, 1, ink, 7, ink if on else pap)
    kx = x + 15 if on else x + 2
    c.d.ellipse((kx, y + 2, kx + 9, y + 11), fill=pap if on else ink)


def slider(c, x, y, w, frac):
    c.rect(x, y + 6, w, 2)
    k = x + round((w - 10) * frac)
    c.rect(x, y + 5, k - x, 4)
    c.frame(k, y, 10, 15, 2, r=3, fill=Wh)


def progress(c, x, y, w, frac, h=8):
    c.frame(x, y, w, h)
    c.rect(x + 2, y + 2, round((w - 4) * frac), h - 4)


def share(n, part, whole):
    """n * part / whole, rounded half up as the firmware does."""
    return (2 * n * part + whole) // (2 * whole)


def scrollbar(c, first, shown, count, y=TOP, h=BOT - TOP, x=W - 4):
    """3 px, drawn only when the content overflows: the rows shown of all."""
    c.rect(x - 1, y, 5, h, Wh)
    c.dots_v(x + 1, y, h)
    c.rect(x, y + share(h, first, count), 3, max(12, share(h, shown, count)))


def dots_v(self, x, y, h):
    for j in range(y, y + h, 2):
        self.im.putpixel((x, j), B)


Canvas.dots_v = dots_v


def field(c, x, y, w, text, focus=False, h=24, ph=None, sel=None, caret=None):
    c.frame(x, y, w, h, 2 if focus else 1, r=3, fill=Wh)
    ty = y + (h - 9) // 2
    if text:
        ex = c.text(x + 7, ty, text, "ui", w=w - 14)
        if caret:
            # Closer than after the last one: on the edge of the letter.
            ex = x + 5 + F["ui"].width(caret)
        if sel:
            c.invert(x + 7, ty - 3, ex - x - 7, 15)
    else:
        ex = x + 7
        if ph:
            # The caret stands before it, not on it.
            c.text(ex + 4, ty, ph, "ui")
            for j in range(ty - 2, ty + 13):
                for i in range(ex, x + w - 3):
                    if (i + j) % 2:
                        c.im.putpixel((i, j), Wh)
    if focus and not sel:
        c.rect(ex + 1, ty - 3, 2, 15)


def scrim(c, y0=TITLE, y1=H):
    """Dim what is under a sheet: every other pixel goes white."""
    for j in range(y0, y1):
        for i in range(W):
            if (i + j) % 2:
                c.im.putpixel((i, j), Wh)


def dialog(c, head, body, buttons, icon=None, y=None, extra=0, w=216, by_app=False):
    """A question of HandOS, under its own line, or one `by_app`."""
    from px import wrap
    lines = wrap(body, "ui", w - 24 - (24 if icon else 0)) if body else []
    h = 22 + 10 + 16 * len(lines) + extra + 42
    y = y if y is not None else (H - h) // 2
    x = (W - w) // 2
    scrim(c)
    if not by_app:
        system_line(c)
    c.rrect(x - 2, y - 2, w + 4, h + 4, 6, Wh)
    c.frame(x, y, w, h, 2, r=5, fill=Wh)
    c.rrect(x, y, w, 22, 5)
    c.rect(x, y + 12, w, 10)
    c.text(x + w // 2, y + 6, head, "uib", Wh, "c")
    tx = x + 12
    if icon:
        c.icon(act(icon), x + 12, y + 32)
        tx += 24
    for i, ln in enumerate(lines):
        c.text(tx, y + 33 + 16 * i, ln)
    bx = x + w - 12
    for lab, o in reversed(buttons):
        bw = max(56, F["ui"].width(lab) + 20 + (20 if o.get("icon") else 0))
        button(c, bx - bw, y + h - 36, bw, lab, **o)
        bx -= bw + 10
    return x, y + 33 + 16 * len(lines), w


def menu(c, groups, x=6, y=TITLE - 2, sel=None, corner=False, mark=None):
    """The menu sheet: groups of (label, letter), below the title tab. With
    `corner`, the list of a pop-up trigger; `mark` is the present choice."""
    w = max(164, max(F["ui"].width(lab) for g in groups for lab, _ in g) + 44)
    n = sum(len(g) for g in groups)
    h = 24 * n + 5 * (len(groups) - 1) + 8
    if corner:
        x, y = W - 6 - w, BOT - h - 2
    scrim(c)
    c.rect(x + 2, y + 2, w, h)
    c.frame(x, y, w, h, 2, r=4, fill=Wh)
    yy, k = y + 4, 0
    for gi, g in enumerate(groups):
        if gi:
            c.dots(x + 6, yy + 2, w - 12)
            yy += 5
        for lab, key in g:
            on = k == sel
            if on:
                c.rect(x + 3, yy, w - 6, 24)
            c.text(x + 10, yy + 8, lab, "ui", Wh if on else B)
            if key:
                keycap(c, x + w - 24, yy + 5, key, Wh if on else B)
            if k == mark:
                c.line([(x + w - 20, yy + 11), (x + w - 18, yy + 14), (x + w - 13, yy + 8)], 2, Wh if on else B)
            yy, k = yy + 24, k + 1


def keycap_f(k):
    return "uib" if LARGE and len(k) == 1 else "smallb"


def keycap_w(k):
    return max(15, F[keycap_f(k)].width(k) + 7)


def keycap(c, x, y, k, ink=B):
    w = keycap_w(k)
    c.frame(x, y, w, 14, 1, ink, 3)
    f = keycap_f(k)
    c.text(x + (w + 1) // 2, y + (15 - F[f].cap) // 2, k, f, ink, "c")
    return x + w


def toast(c, s, y=BOT - 32):
    if F["uib"].width(s) > W - 24:
        # More than a line: up to four, each centred.
        lines = wrap(s, "uib", W - 32)[:4]
        w, h = max(F["uib"].width(ln) for ln in lines) + 24, 9 + 15 * len(lines)
        x, y = (W - w) // 2, y + 24 - h
        c.rrect(x - 2, y - 2, w + 4, h + 4, 8, Wh)
        c.rrect(x, y, w, h, 6)
        for i, ln in enumerate(lines):
            c.text(W // 2, y + 8 + 15 * i, ln, "uib", Wh, "c")
        return
    w = F["uib"].width(s) + 24
    x = (W - w) // 2
    c.rrect(x - 2, y - 2, w + 4, 28, 8, Wh)
    c.rrect(x, y, w, 24, 6)
    c.text(W // 2, y + 8, s, "uib", Wh, "c")


def tabs(c, y, labels, on, h=26):
    w = W // len(labels)
    for i, lab in enumerate(labels):
        x = i * w
        ww = W - x if i == len(labels) - 1 else w
        if i == on:
            c.rect(x, y, ww, h)
        c.text(x + ww // 2, y + (h - 9) // 2, lab, "uib" if i == on else "ui", Wh if i == on else B, "c")
    c.rect(0, y + h - 1, W, 1)


def section(c, y, s):
    c.text(8, y + 5, s, "smallb")
    x = 14 + F["smallb"].width(s)
    c.rect(x, y + 9, W - 8 - x, 1)
    return y + 20


def empty(c, icon, head, body):
    """A page with nothing on it: a picture, what is missing, and a sentence."""
    c.icon(app_icon(icon), 104, 62)
    c.text(120, 142, head, "head", align="c")
    for i, ln in enumerate(wrap(body, "ui", W - 16)):
        c.text(120, 168 + 18 * i, ln, "ui", align="c")


def key_strip(c, on=None):
    """The keys a shell needs and the keyboard lacks, in place of the command bar."""
    c.rect(0, BOT, W, 34, Wh)
    c.rect(0, BOT, W, 1)
    x = 3
    for k in ("Esc", "Tab", "Ctrl", "←", "↓", "↑", "→"):
        w = 40 if len(k) > 1 else 27
        button(c, x, BOT + 5, w, k, on=k == on)
        x += w + 1
