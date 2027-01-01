"""Screens with large text, a choice of eight. Same story as the normal ones."""
import screens_apps as A
import screens_system as SY
import story
import ui
from px import B, BOT, F, H, ROW, T, TITLE, TOP, W, Wh, fit, wrap
from screens_system import screen
from ui import act

LARGE = "Large text"
FACE = {"ui": "large", "uib": "head", "small": "ui", "smallb": "uib"}
ROWL = T["layout"]["row_large"]


def face(f, s, w):
    """The larger face, unless the text is whole only in the normal one."""
    big = FACE[f]
    return f if F[big].width(s) > w >= F[f].width(s) else big


def label(c, x, y, w, s, f="ui", ink=B):
    """`y` is the top of normal capitals; larger ones have the same middle."""
    n = face(f, s, w)
    return c.text(x, y - (F[n].cap - F[f].cap) // 2, s, n, ink, w=w)


def label_right(c, x, y, w, s, f="ui", ink=B):
    n = FACE[f] if F[FACE[f]].width(s) <= w else f
    c.text(x, y - (F[n].cap - F[f].cap) // 2, s, n, ink, "r")
    return x - F[n].width(s)


def two_lines(y, h):
    """Where the lines of a row lie: a quarter of the free room above, four
    elevenths between them, the rest below."""
    free = max(11, h - F["large"].cap - F["ui"].cap)
    first = y + free // 4
    second = first + F["large"].cap + free * 4 // 11
    return first + 2, second + 1


def row(c, y, text, sub=None, value=None, icon=None, sel=False, h=ROWL, chev=False, bold=False, toggle=None, corner=None, w=W):
    if sel:
        c.rect(0, y, w, h)
    ink, f = Wh if sel else B, "uib" if bold else "ui"
    x, r, mid = 8, w - 8, y + (h - 9) // 2
    first, second = two_lines(y, h)
    if icon:
        c.icon(act(icon), x, y + (h - 16) // 2, ink)
        x += 22
    if toggle is not None:
        ui.switch(c, r - 28, y + (h - 14) // 2, toggle, ink)
        r -= 34
    if chev:
        c.line([(r - 5, mid), (r - 1, mid + 4), (r - 5, mid + 8)], 2, ink)
        r -= 12
    name = F[FACE[f]].width(text)
    if value:
        r = label_right(c, r, mid, r - x - 8 - max(name, F["small"].width(sub or "")), value, "ui", ink) - 8
    end = r
    if corner:
        end = label_right(c, r, first, r - x - 8 - name, corner, "small", ink) - 8
    label(c, x, first if sub else mid, end - x, text, f, ink)
    if sub:
        label(c, x, second, r - x, sub, "small", ink)
    if not sel:
        c.dots(8, y + h - 1, W - 16)


@screen("l01-settings", "Large text: six rows a page. The second line has the size of a normal first one.", LARGE)
def settings(c):
    ui.title(c, "Settings")
    rows = [("Radios", "Wi-Fi, mesh on", "layers"), ("VPN", "Not set", "shield"), ("Display", "30 fps, normal", "edit"), ("Sound & haptics", "Volume 60 %", "play"),
            ("Keys & touch", "English", "keyboard"), ("Power", "72 %, 5 days left", "alert")]
    for i, (a, b, ic) in enumerate(rows):
        row(c, TOP + i * ROWL, a, b, icon=ic, sel=i == 0, chev=True)
    ui.scrollbar(c, 0, 6, 14)
    ui.bar(c, "icon:find|Find", right=("pop:Device",))


@screen("l02-menu", "Large text: a menu. Its items share the room between the bars, 32 px at most.", LARGE)
def menu(c):
    note_edit(c)
    groups = [[("New note", "N"), ("Duplicate", "D"), ("Delete note…", "T")], [("Find in note", "F"), ("Send by mesh…", "S"), ("Copy all", "C")],
              [("Category…", "K"), ("Private", "P")], [("Record voice", "R")]]
    extra = 5 * 3 + 8
    ih = min(32, (BOT - TITLE - extra) // 9)
    x, y, w, h = 6, TITLE - 2, max(164, max(F["large"].width(a) for g in groups for a, _ in g) + 44), 9 * ih + extra
    ui.scrim(c)
    c.rect(x + 2, y + 2, w, h)
    c.frame(x, y, w, h, 2, r=4, fill=Wh)
    yy = y + 4
    for g in groups:
        if g is not groups[0]:
            c.dots(x + 6, yy + 2, w - 12)
            yy += 5
        for lab, key in g:
            ink = Wh if key == "S" else B
            if key == "S":
                c.rect(x + 3, yy, w - 6, ih)
            c.text(x + 10, yy + (ih - 13 + 1) // 2, lab, "large", ink)
            ui.keycap(c, x + w - 24, yy + (ih - 14 + 1) // 2, key, ink)
            yy += ih


@screen("l03-dialog", "Large text: a question. The dialog grows with its words; one that is too long for the screen keeps the normal size.", LARGE)
def dialog(c):
    notes(c)
    ui.scrim(c)
    ui.system_line(c)
    w, x = 216, (W - 216) // 2
    lines = wrap("Delete “Antenna lengths”? It stays in Trash for 30 days.", "large", w - 48)
    h = TITLE + 10 + 21 * len(lines) + 42
    y = (H - h) // 2
    c.rrect(x - 2, y - 2, w + 4, h + 4, 6, Wh)
    c.frame(x, y, w, h, 2, r=5, fill=Wh)
    c.rrect(x, y, w, TITLE, 5)
    c.rect(x, y + 12, w, 10)
    c.text(x + w // 2, y + 4, "Delete note", "head", Wh, "c")
    c.icon(act("alert"), x + 12, y + 32)
    for i, ln in enumerate(lines):
        c.text(x + 36, y + 33 + 21 * i, ln, "large")
    bx = x + w - 12
    for lab, default in (("Delete", False), ("Cancel", True)):
        bw = max(56, F["large"].width(lab) + 20)
        bx -= bw
        ui.button(c, bx, y + h - 36, bw, default=default)
        c.text(bx + (bw - F["large"].width(lab)) // 2, y + h - 36 + (26 - 13) // 2, lab, "large")
        bx -= 10


@screen("l04-notes", "Large text: a list whose names are bold. The day in the corner grows where there is room beside the name.", LARGE)
def notes(c):
    ui.title(c, "Notes")
    for i, (text, t, _, private) in enumerate(story.NOTES[:6]):
        name, sub = ("Private", "Unlock to read") if private else (text.split("\n")[0], story.preview(text))
        y = TOP + i * ROWL
        row(c, y, name, sub, sel=i == 0, bold=True, corner=t)
        if private:
            c.icon(ui.I.status("lock"), 220, two_lines(y, ROWL)[1] + 3 - 6, Wh if i == 0 else B)
    ui.scrollbar(c, 0, 6, len(story.NOTES))
    ui.bar(c, "New", right=("pop:All",))


@screen("l05-note-edit", "Large text: a note. Lines are 26 px apart instead of 21.", LARGE)
def note_edit(c):
    ui.title(c, "Antenna lengths", back=True)
    lines = wrap_note(story.NOTES[0][0])
    for i in range((BOT - TOP - 10 - 17) // 26 + 1):
        y = TOP + 10 + 26 * i
        c.dots(8, y + 17, 224)
        if i < len(lines):
            c.text(8, y, lines[i], "head" if i == 0 else "large")
    ui.bar(c, "Done", "icon:find", right=("pop:Workshop",))


def wrap_note(s):
    """Lines that begin with spaces keep them."""
    return [ln for part in s.split("\n") for ln in ([part] if F["large"].width(part) <= 224 else wrap(part, "large", 224))]


@screen("l06-conversation", "Large text: a conversation. The newest message stands above the field, the oldest go out at the top.", LARGE)
def conversation(c):
    talk = [("Are you still coming up today?", False, "09:58 · 2 hops · −97 dBm"), ("Yes, leaving after lunch. Snow on the path?", True, "10:00 · Delivered"),
            ("A little, above the trees. Bring the rope?", False, "10:02 · 2 hops"), ("Yes, the long one", True, "10:41 · Heard by Ridge Repeater")]
    y = 248 - 1
    for s, mine, note in reversed(talk):
        ls = wrap(s, "large", 184)
        w, h = max(F["large"].width(q) for q in ls) + 16, 20 * (len(ls) - 1) + 13 + 15
        y -= h + 6 + 16
        x = W - 8 - w if mine else 8
        c.frame(x, y, w, h, 1, r=6, fill=B if mine else Wh)
        for i, q in enumerate(ls):
            c.text(x + 8, y + 8 + i * 20, q, "large", Wh if mine else B)
        (label_right if mine else label)(c, W - 8 if mine else 8, y + h + 4, 224, note, "small")
    c.rect(0, 0, W, TOP, Wh)
    ui.title(c, "Sam Bright", back=True)
    A.answer_below(c, "")
    ui.field(c, 6, 255, 192, "", True, 26)
    c.rect(12, 257, 6, 21, Wh)
    end = c.text(13, 255 + (26 - 13) // 2, "Back before dark?", "large")
    c.rect(end + 1, 255 + (26 - 13) // 2 - 3, 2, 19)


@screen("l07-sound", "Large text: a page with a fixed number of rows. They keep their height; a value or a line that has no room for larger letters keeps its size.", LARGE)
def sound(c):
    ui.title(c, "Sound", back=True)
    rows = [("Volume", None, .6), ("Silent", "Alarms still sound", False), ("Vibrate", "Holds, messages, alarms", True), ("Message sound", None, "Drop"), ("Alarm sound", None, "Bell"),
            ("Recordings", "FLAC 16 kHz, 70 MB an hour", "Speech"), ("Model", "Only Audio has sound", "Audio")]
    for i, (a, b, v) in enumerate(rows):
        y = TOP + i * ROW
        if isinstance(v, float):
            row(c, y, a, h=ROW, w=112)
            ui.slider(c, 108, y + 9, 124, v)
        else:
            row(c, y, a, b, h=ROW, **({"toggle": v} if isinstance(v, bool) else {"value": v}))
    ui.bar(c, "Try")


@screen("l08-reader", "Large text: a book. The larger letters are those of the interface; the place in the book stays the same.", LARGE)
def reader(c):
    A.reader(c)
    c.rect(0, TOP, W, BOT - TOP, Wh)
    c.text(120, TOP + 14, "4", "head", align="c")
    c.text(120, TOP + 36, "The Tide Table", "head", align="c")
    c.para(12, TOP + 64, A.TIDE_TABLE, 216, "large", 23, maxl=8)
