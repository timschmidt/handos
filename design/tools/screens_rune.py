"""The Rune IDE, its reference, and Rune apps in the system.

Code on these screens is real: files from `design/rune`, or short pieces that
were compiled and run with stand-ins for the HandOS functions. The numbers r01
and up sort behind all others and leave those where they are."""
import re

import icons as I
import px
import story
import ui
from keycount import FN, KEYWORDS, ME
from px import B, BOT, Canvas, F, H, ROW, ROWC, TITLE, TOP, W, Wh
from screens_system import screen
from ui import act

RUNE = "Rune"
CODE = px.T["code"]
COLS, ROWS, LINE = CODE["columns"], CODE["rows"], CODE["line"]
SRC = {p.stem: p.read_text().rstrip("\n").split("\n") for p in sorted((px.ROOT / "rune").glob("*.rn"))}
SPROUT = I.png(I.HABITS, 32)


# -- Code ----------------------------------------------------------------------
def fold(s, cols=COLS):
    """A line in pieces that fit; those after the first keep the indent and two more."""
    out, pad = [], len(s) - len(s.lstrip()) + 2
    while len(s) > cols:
        cut = max(s.rfind(" ", pad, cols), s.rfind("(", pad, cols - 1) + 1, s.rfind(".", pad, cols))
        cut = cut if cut > pad else cols
        out.append(s[:cut])
        s = " " * pad + s[cut:].lstrip()
    return out + [s]


def code(c, x, y, s, f="term", ink=B, note=False):
    """One line of Rune. Keywords are struck twice, a pixel apart: Spleen has no bold."""
    cw = F[f].w
    if s.lstrip().startswith("//") or note:
        c.text(x, y, s, f, ink)
        return
    clean = re.sub(r'"[^"]*"?|`[^`]*`?', lambda m: " " * len(m[0]), s)
    c.text(x, y, s, f, ink)
    for m in re.finditer(r"[a-z]\w*", clean):
        if m[0] in KEYWORDS and clean[m.start() - 1:m.start()] != ".":
            c.text(x + m.start() * cw + 1, y, m[0], f, ink)


def zigzag(c, x, y, w, ink=B):
    """The mark under an error: a shape, because the panel has no colour."""
    for i in range(w):
        c.rect(x + i, y + (0, 1, 2, 1)[i % 4], 1, 1, ink)


def text(c, lines, y=TOP + 3, caret=None, wrong=(), focus=None, rows=ROWS, x=1):
    """Lines of code from the top. `caret` is (index, column), `wrong` holds
    (index, from, to), `focus` is a line in black. Gives the y of each line."""
    at, n = {}, 0
    for i, s in enumerate(lines):
        start = 0
        for k, p in enumerate(fold(s)):
            if n == rows:
                return at
            yy = y + n * LINE
            at.setdefault(i, yy)
            if i == focus:
                c.rect(0, yy, W, LINE)
            code(c, x, yy, p, ink=Wh if i == focus else B)
            pad = len(p) - len(p.lstrip()) if k else 0
            if k:  # a small hook: this line goes on from the one above
                hx = x + (pad - 2) * 6 + 3
                c.line([(hx, yy + 2), (hx, yy + 6), (hx + 5, yy + 6)], 1, Wh if i == focus else B)
            body = len(p) - pad
            for j, a, b in wrong:
                if j == i and start <= a < start + body:
                    zigzag(c, x + (a - start + pad) * 6, yy + 10, (b - a) * 6)
            if caret and caret[0] == i and start <= caret[1] <= start + body:
                c.rect(x + (caret[1] - start + pad) * 6, yy - 1, 2, 13)
            start += body
            n += 1
    return at


SIGNS = ("{}", "()", "[]", "||", '""', ";", ":")


def strip(c, on=None, last="play"):
    """Pairs by touch, and Run. By key the same signs follow `mic` or `alt`."""
    c.rect(0, BOT, W, 34, Wh)
    c.rect(0, BOT, W, 1)
    for i, k in enumerate(SIGNS):
        x = 3 + i * CODE["strip_key"]
        c.frame(x, BOT + 5, CODE["strip_key"] - 1, 26, 1, r=4, fill=B if k == on else Wh)
        for j, ch in enumerate(k):  # the two quotes stand apart, or they look like one sign
            c.text(x + 14 - 4 * len(k) + (12 * j - 2 if k == '""' else 8 * j), BOT + 10, ch, "term8", Wh if k == on else B)
    ui.button(c, 200, BOT + 5, 37, None, last)


def info(c, left, call=None, now=0, note=None, y=BOT - 20):
    """The line above the strip: where the caret is, and the call it is in
    with the present argument in bold; or a word on the file."""
    c.rect(0, y, W, 20, Wh)
    c.rect(0, y, W, 1)
    c.text(4, y + 7, left, "small")
    if call:
        name, args = call
        full = name + "(" + ", ".join(args) + ")"
        x = W - 4 - len(full) * 6 - 1
        c.text(x, y + 4, full, "term")
        k = len(name) + 1 + sum(len(a) + 2 for a in args[:now])
        c.text(x + k * 6 + 1, y + 4, args[now], "term")
        c.rect(x + k * 6, y + 17, len(args[now]) * 6, 1)
    elif note:
        c.text(W - 4, y + 7, note, "small", align="r")


# -- Projects ------------------------------------------------------------------
@screen("r01-projects", "The Rune app: your projects. The second line says in words how each one stands. Enter opens the code, sym R runs it. Its menu also has Duplicate, Rename, Versions, Add to launcher, Console, Send and Delete.", RUNE)
def projects(c):
    ui.title(c, "Rune")
    rows = [("Habits", "In the launcher · 52 lines", "10:38", 0), ("Tip", "Changed since its last run", "10:02", 0), ("Weather", "Error in line 10", "Wed", 1),
            ("Places", "Runs · 20 lines", "Tue", 0), ("Dice", "From a template, not run yet", "Mon", 0), ("Week", "Script · prints only", "Sat", 0)]
    for i, (a, b, t, bad) in enumerate(rows):
        ui.row(c, TOP + i * ROW, a, b, corner=t, sel=i == 0, bold=True)
        if bad:
            c.icon(act("alert"), 216, TOP + i * ROW + 15)
    ui.bar(c, "icon:play|Run", "New", right=("Reference",))


TEMPLATES = [("List", "Rows to add, tick and delete", 52), ("Form", "Fields, and a result below them", 18), ("Canvas", "Your own drawing, tap and keys", 39),
             ("Timer", "Counts, and rings in standby", 35), ("Map", "Places on a map, from GPS", 20), ("Empty", "One page with one line of text", 5)]


def tiny(c, x, y, k, ink):
    """A page in miniature, so that a template is known by its shape."""
    pap = B if ink == Wh else Wh
    c.frame(x, y, 23, 29, 1, ink, fill=pap)
    c.rect(x, y, 23, 3, ink)
    if k == 0:
        for i in range(4):
            c.frame(x + 3, y + 6 + i * 5, 4, 4, 1, ink)
            c.rect(x + 9, y + 8 + i * 5, 10 - i % 2 * 3, 1, ink)
    elif k == 1:
        for i in range(2):
            c.frame(x + 3, y + 6 + i * 6, 17, 5, 1, ink)
        c.rect(x + 6, y + 20, 11, 5, ink)
    elif k == 2:
        c.frame(x + 5, y + 8, 13, 13, 1, ink)
        for i, j in ((7, 10), (13, 10), (10, 13), (7, 16), (13, 16)):
            c.rect(x + i, y + j, 3, 3, ink)
    elif k == 3:
        c.d.ellipse((x + 4, y + 7, x + 18, y + 21), outline=ink)
        c.line([(x + 11, y + 10), (x + 11, y + 14), (x + 14, y + 16)], 1, ink)
        c.rect(x + 3, y + 24, 9, 2, ink)
    elif k == 4:
        c.line([(x + 1, y + 20), (x + 8, y + 14), (x + 14, y + 19), (x + 21, y + 9)], 1, ink)
        c.line([(x + 6, y + 4), (x + 9, y + 27)], 1, ink)
        c.d.ellipse((x + 11, y + 8, x + 16, y + 13), fill=ink)
        c.rect(x + 13, y + 13, 2, 4, ink)
    else:
        c.rect(x + 3, y + 7, 12, 1, ink)


@screen("r02-new-project", "A new project. A name and a shape to start from; every template runs as it is. A name nobody typed is taken from the template; it is marked, so the first letter replaces it.", RUNE)
def new_project(c):
    ui.title(c, "New project", back=True)
    c.text(8, TOP + 14, "Name", "smallb")
    ui.field(c, 50, TOP + 6, 182, "Habits", True, 26, sel=True)
    for i, (a, b, n) in enumerate(TEMPLATES):
        y = TOP + 38 + i * 37
        ui.radio(c, 8, y + 12, i == 0)
        tiny(c, 30, y + 4, i, B)
        c.text(62, y + 8, a, "uib")
        c.text(62, y + 23, b, "small")
        c.text(232, y + 9, f"{n} lines", "small", align="r")
        c.dots(8, y, 224)
    ui.bar(c, ("Create", {"default": True}), "Samples", right=("Read it",))


@screen("r02b-samples", "Samples. Whole apps that come with HandOS; each becomes an app of the owner's own.", RUNE)
def samples(c):
    from pathlib import Path
    from PIL import Image
    ui.title(c, "Samples", back=True)
    apps = Path(__file__).resolve().parents[2] / "apps"
    rows = (("tip", "Tip", "Divides a bill"), ("habits", "Habits", "Ticks for every day, and for how long"), ("weather", "Weather", "From a server that you choose"), ("tables", "Tables", "CSV files of the card, row by row"),
            ("track", "Track", "How far, how long and how fast"), ("mines", "Mines", "A game: find the fields without one"))
    for i, (f, a, b) in enumerate(rows):
        y = TOP + i * 38
        c.icon(Image.frombytes("1", (32, 32), bytes(v ^ 255 for v in (apps / f / "icon.bin").read_bytes())).convert("L"), 8, y + 3)
        c.text(50, y + 7, a, "uib")
        if a in ("Habits", "Tip", "Weather"):
            c.text(232, y + 7, "Yours", "small", align="r")
        c.text(50, y + 23, b, "small")
        c.dots(8, y + 37, 224)
    c.para(8, TOP + 6 * 38 + 8, "Each becomes an app of your own, in Home. Here in Rune you can read and change it.", 224, "small", 13)
    ui.bar(c, "Add")


# -- The editor ----------------------------------------------------------------
def editor(c, name="Habits", src=None, sign=None, **kw):
    ui.title(c, name, back=True, sign=sign)
    return text(c, src or SRC["habits"], **kw)


@screen("r03-editor", "The editor, 40 columns by 20 rows. Keywords are bold. Above the strip: line and column, and the call at the caret with its present argument. A strip key types the pair and leaves the caret inside; the last one runs.", RUNE)
def edit(c):
    s = SRC["habits"]
    i = s.index('        .menu("Delete", delete)')
    editor(c, caret=(i, len(s[i]) - 1))
    info(c, f"{i + 1}:{len(s[i])}", (".menu", ["text", "fn"]), 1)
    strip(c)


@screen("r04-editor-menu", "The editor's menu. Copy, cut, paste, undo and select all keep their letters, so none of these uses them.", RUNE)
def edit_menu(c):
    edit(c)
    ui.menu(c, [[("Run", "R"), ("Output", "O"), ("Next error", "E")], [("Find, replace…", "F"), ("Go to function…", "G"), ("Look up word", "L")],
                [("Tidy", "T"), ("Sideways", "W")]], sel=0)


TIDE = """// Tide clock for the pier, by S. Times: harbour office.
const URL = "https://tides.example.org/pier.json";

pub fn start() {
    #{ tides: [], at: 0 }
}

pub fn view(s) {
    let now = clock::now();
    let next = s.tides.iter().filter(|t| t.at > now).next();
    let parts = match next {
        Some(t) => [ui::text(clock::hm(t.at)).big()],
        None => [ui::text("No times yet. Press Fetch.")],
    };
    ui::page("Tide clock", parts).button("Fetch", fetch)
}

async fn fetch(s) {
    let here = gps::here().await?;
    s.tides = http::json(`${URL}?lat=${here.lat}`).await?;
    s.at = clock::now();
}""".split("\n")


@screen("r05-editor-wide", "On its side, for reading and for long lines: 60 columns by 21 rows in 5 x 8, with line numbers. The 4 x 8 face of the terminal would give 75 with them and 80 without, and is not used here. Keys work as before; W turns it back, which the bar says in programs of your own. This one is from someone else.", RUNE)
def edit_wide(c):
    d = Canvas(H, W)
    d.rect(0, 0, H, 14)
    d.text(4, 3, "Tide clock", "smallb", Wh)
    # An app from someone else says so wherever its code is read.
    d.text(4 + F["smallb"].width("Tide clock"), 3, " · from someone else", "small", Wh)
    s = TIDE
    i = next(k for k, x in enumerate(s) if "gps::here" in x)
    d.text(H - 4, 3, f"{i + 1}:{len(s[i]) + 1}   10:41", "small", Wh, "r")
    for k in range(min(21, len(s))):
        yy = 18 + k * 10
        d.text(15, yy, str(k + 1), "term5", align="r")
        code(d, 20, yy, s[k], "term5")
    d.dots_v(17, 15, 225)
    d.rect(20 + len(s[i]) * 5, 18 + i * 10 - 1, 2, 10)
    c.im = d.im.rotate(90, expand=True)


@screen("r06-complete", "Help while typing. The list opens after a dot, after :: and from the first letter of a name. Enter takes the marked line and brings brackets and quotes; Enter again goes to the next argument. More letters narrow it, and it opens above the line when there is no room below.", RUNE)
def complete(c):
    s = SRC["tip"]
    i = next(k for k, x in enumerate(s) if "slider" in x)
    src = s[:i + 1] + ["        ui::p"] + ["    ])", "}"]
    at = editor(c, "Tip", src, caret=(i + 1, 13))
    info(c, f"{i + 2}:14")
    strip(c)
    y = at[i + 1] + 14
    rows = [("page", "title, parts"), ("pick", "label, key, values"), ("progress", "part, whole")]
    lh = CODE["suggestion"]
    x, w, h = 44, 190, 3 * lh + 36
    c.rect(x + 2, y + 2, w, h)
    c.frame(x, y, w, h, 2, r=4, fill=Wh)
    for k, (n, a) in enumerate(rows):
        yy, ink = y + 3 + k * lh, Wh if k == 1 else B
        if k == 1:
            c.rect(x + 3, yy, w - 6, lh)
        for dx in (0, 1):
            c.text(x + 8 + dx, yy + 3, n, "term", ink)
        c.text(x + 8 + 6 * len(n) + 1, yy + 3, f"({a})", "term", ink)
    c.dots(x + 6, y + 55, w - 12)
    c.text(x + 8, y + 59, "One of a few texts.", "small")
    ui.keycap(c, x + 8, y + 69, "⏎")
    c.text(x + 28, y + 73, "takes it", "small")
    c.text(x + w - 8, y + 73, "sym L: read more", "small", align="r")


# After `mic`, by letter. The first row, and ~ ` \\ ^ below it, are those of 08-symbols.
SHEET = {"QWERTYUIOP": "= % & < > [ ] { } |", "ASDFGHJKL": "~ ` \\ ^ == => :: && ||", "ZXCVBNM": "<= >= != .. () #{ ⏎"}


@screen("r07-signs", "Signs for code. Mic is the sign key here, as it is Ctrl in the terminal: mic, then a letter. After a quarter second this sheet shows them; sym twice opens it too. Single signs stand where the symbol sheet has them, the rest are pairs that code is full of. The last one is an Enter without help.", RUNE)
def signs(c):
    s = SRC["habits"]
    i = s.index("        if h.last == day {") if "        if h.last == day {" in s else s.index("    if h.last == day {")
    editor(c, src=s[i - 3:i] + ["    if h.last "], caret=(3, 14), sign="{ }")
    y0 = 164
    c.rect(0, y0, W, H - y0, Wh)
    c.rect(0, y0, W, 2)
    for r, (keys, line) in enumerate(SHEET.items()):
        for q, (k, g) in enumerate(zip(keys, line.split(" "))):
            x, y = q * 24, y0 + 6 + r * 38
            c.frame(x + 1, y, 22, 35, 1, r=3, fill=Wh)
            if g == "⏎":
                c.text(x + 12, y + 8, g, "uib", align="c")
            elif len(g) == 2:
                c.text(x + 6, y + 5, g[0], "term")
                c.text(x + 12, y + 5, g[1], "term")
            else:
                c.text(x + 8, y + 5, g, "term8")
            c.text(x + 12, y + 25, k, "small", align="c")
    strip(c)


WEATHER = """// Weather: the next hours at the hut.
const HUT = "https://wx.example.org/hut";

pub fn start() {
    #{ rows: [] }
}

pub fn view(s) {
    let rows = [];
    for h in hours {
        let t = `${h.temp} °C`;
        let r = ui::row(h.at).value(t);
        rows.push(r);
    }
    let list = ui::list(rows);
    ui::page("Weather", [list])
        .button("Fetch", fetch)
}

async fn fetch(s) {
    s.rows = http::json(HTU).await?;
}""".split("\n")
WRONG = [(9, "hours", "No local variable `hours`"), (20, "HTU", "Missing item HTU")]


def weather(c, **kw):
    w = [(i, WEATHER[i].index(t), WEATHER[i].index(t) + len(t)) for i, t, _ in WRONG]
    return editor(c, "Weather", WEATHER, wrong=w, rows=18, **kw)


@screen("r08-error", "After a Run that failed. The caret stands at the first error, a zigzag marks each one, and Rune's own words are below. E goes to the next. Typing takes the mark away; only the next Run knows better.", RUNE)
def error(c):
    i, t, m = WRONG[0]
    weather(c, caret=(i, WEATHER[i].index(t)))
    y = BOT - 36
    c.rect(0, y, W, 36, Wh)
    c.rect(0, y, W, 2)
    c.icon(act("alert"), 6, y + 11)
    c.text(28, y + 8, f"Line {i + 1}, 1 of 2", "smallb")
    c.text(28, y + 21, m.replace("`", '"'), "ui", w=166)
    ui.button(c, 200, y + 6, 37, None, "down")
    strip(c)


@screen("r09-errors", "The list of errors, from Output after a Run. Enter goes to the place. The old version stays in the launcher until this one runs.", RUNE)
def errors(c):
    ui.title(c, "Weather", back=True)
    ui.tabs(c, TOP, ("Errors 2", "Output", "Console"), 0)
    y = TOP + 26
    for k, (i, t, m) in enumerate(WRONG):
        ink = Wh if k == 0 else B
        if k == 0:
            c.rect(0, y, W, 44)
        c.text(8, y + 8, m.replace("`", '"'), "uib", ink, w=224)
        c.text(20, y + 27, str(i + 1), "small", ink, "r")
        s = WEATHER[i].strip()
        code(c, 26, y + 25, s[:35], ink=ink)
        zigzag(c, 26 + s.index(t) * 6, y + 35, len(t) * 6, ink)
        y += 44
    c.dots(8, y - 1, 224)
    c.para(8, y + 14, "Nothing ran. Rune reads the whole file first, so these are all it could find.", 224, "small", 13)
    ui.bar(c, "Go to line", "icon:play|Run", right=("Copy",))


WEEK = """// Week: how full are the next days?
pub fn main() {
    let day = clock::today();
    let all = 0;
    for d in day..day + 4 {
        let n = calendar::day(d)?.len();
        let name = clock::date(d);
        println!("{name}: {n}");
        all += n;
    }
    println!("{all} in four days");
    Ok(())
}""".split("\n")


@screen("r10-output", "Output beside the code. Each printed line carries the number of the line that printed it; the marked one is black above as well. Apps print here too, and it stays readable after they close. dbg! shows a value as Rune sees it.", RUNE)
def output(c):
    ui.title(c, "Week", back=True)
    text(c, WEEK, focus=7, rows=12)
    y = TOP + 3 + 12 * LINE + 3
    ui.tabs(c, y, ("Errors", "Output", "Console"), 1)
    c.rect(0, y, W, 1)
    names = "Mon Tue Wed Thu Fri Sat Sun".split()
    count = [(d, len(story.events(d))) for d in range(story.DAY, story.DAY + 4)]
    out = [(8, f"{names[(d - 21) % 7]} {d} Dec: {n}") for d, n in count] + [(11, f"{sum(n for _, n in count)} in four days")]
    for k, (n, s) in enumerate(out):
        yy = y + 27 + k * 16
        if k == 2:
            c.rect(0, yy - 1, W, 16)
        ink = Wh if k == 2 else B
        c.text(22, yy + 3, str(n), "small", ink, "r")
        c.text(30, yy + 1, s, "term", ink)
    ui.bar(c, ("icon:play|Run", {}), "Copy", right=("Clear",))


@screen("r11-console", "The console, for single lines. s is the state of the app as it last was. Each line stands alone and changes nothing that is saved. An arrow up at the empty line brings back earlier ones.", RUNE)
def console(c):
    ui.title(c, "Habits", back=True)
    ui.tabs(c, TOP, ("Errors", "Output", "Console"), 2)
    talk = [("s.habits.len()", "4"), ("s.habits[0].name", '"Stretch"'), ("clock::date(clock::today() + 7)", '"Thu 31 Dec"'), ("s.habits.iter().filter(|h| h.days > 5).count()", "2"),
            ("2 * 1.5", "Expected number type, but found `::std::f64`")]
    y = TOP + 33
    for k, (a, b) in enumerate(talk):
        c.text(4, y, ">", "term")
        for p in fold(a, 37):
            code(c, 16, y, p)
            y += LINE
        if k == 4:
            c.icon(act("alert"), 14, y)
            for p in fold(b, 33):
                c.text(36, y + 1, p.strip(), "term")
                y += LINE
        else:
            c.text(16, y, b, "term")
            y += LINE
        y += 5
        c.dots(4, y - 3, 232)
    c.rect(0, BOT - 24, W, 1)
    c.text(4, BOT - 17, ">", "term")
    code(c, 16, BOT - 17, "s.habits[1]")
    c.rect(16 + 11 * 6, BOT - 18, 2, 13)
    strip(c, last="play")


# -- Reference -----------------------------------------------------------------
DOCS = px.ROOT.parent / "docs" / "rune"


def topics():
    """Name, words and number of functions of the pages in the first part, as
    `xtask` puts them into the file for the device."""
    names = [f"language/{n}" for n in ("app", "app-state", "limits", "permissions")]
    names += [f"api/{n}" for n in ("ui", "nav")]
    for n in names:
        lines = (DOCS / f"{n}.md").read_text().split("\n")
        words = next(x for x in lines if x.startswith("Words: "))[7:]
        parts = [re.split(r"[(\s]", re.sub("^(type|async) ", "", x[3:]))[0] for x in lines if x.startswith("## ")]
        yield lines[0][2:], words, str(sum(p.count("::") == 1 for p in parts)) if n.startswith("api") else ""


@screen("r12-reference", "The reference works offline. Typing searches names and texts of all three parts at once; without a search it lists topics, and other words for them. Sym L in the editor opens the page of the word at the caret.", RUNE)
def reference(c):
    ui.title(c, "Reference", back=True)
    ui.field(c, 8, TOP + 6, 224, "", True, 26, ph="Search all pages")
    ui.tabs(c, TOP + 38, ("HandOS", "Language", "Standard"), 0)
    for i, (a, b, n) in enumerate(topics()):
        ui.row(c, TOP + 64 + i * ROW, a, b, corner=n, bold=True)
    count = 4 + len(list((DOCS / "api").glob("*.md")))
    ui.scrollbar(c, 0, 6, count, TOP + 64, BOT - TOP - 64)
    ui.bar(c, ("Open", {"default": True}), right=("Examples",))


def page(c, title, lines):
    """A page of the reference from its source in `docs/rune`: a declaration,
    headings, paragraphs with `code` in them, examples and what they print."""
    ui.title(c, title, back=True)
    c.d.rectangle((0, TOP, W, BOT), fill=Wh)
    y, last, i = TOP + 8, None, 0

    def begin(kind):
        nonlocal y, last
        y += 5 if last else 0
        last = kind

    def prose(s):
        """Words of up to two fonts. A line breaks at spaces only."""
        nonlocal y
        words, f, part = [[]], "ui", ""
        s = re.sub(r"\[([^]]*)\]\([^)]*\)", r"\1", s.removeprefix("N: "))
        for ch in s + "\0":
            if ch in " `\0":
                if part:
                    words[-1].append((part, f))
                part = ""
                if ch == " ":
                    words[-1].append((" ", f))
                    words.append([])
                if ch == "`":
                    f = "term" if f == "ui" else "ui"
            else:
                part += ch
        x = 8
        for w in words:
            wide = sum(F[f].width(t) for t, f in w if t != " ")
            if x > 8 and x + wide > 234:
                x, y = 8, y + 15
            for t, f in w:
                c.text(x, y, t, f)
                x += F[f].width(t)
        y += 15

    while i < len(lines):
        s = lines[i]
        i += 1
        if s.startswith("## ") and "::" in s:
            begin("declaration")
            rest = s[3:]
            c.text(9, y, rest.split("(")[0], "term")
            while rest:
                cut = len(rest) if len(rest) <= 37 else rest.rfind(" ", 0, 38)
                c.text(8, y, rest[:cut], "term")
                rest, y = rest[cut:].lstrip(), y + 13
        elif s.startswith("## "):
            begin("heading")
            c.text(8, y, s[3:], "head")
            y += 22
        elif s.startswith("```rune"):
            begin("code")
            while lines[i] != "```":
                rest, x = lines[i], 14
                while rest or x == 14:
                    cut = len(rest) if len(rest) <= 35 else rest.rfind(" ", 0, 36)
                    c.rect(8, y - 1, 1, LINE)
                    if x > 14:
                        c.line([(15, y + 2), (15, y + 6), (18, y + 6)], 1, B)
                    code(c, x, y, rest[:cut])
                    rest, x, y = rest[cut:].lstrip(), 20, y + LINE
                i += 1
            i += 1
        elif s.startswith("```output"):
            begin("output")
            c.text(8, y + 2, "Prints", "smallb")
            while lines[i] != "```":
                c.text(50, y, lines[i], "term")
                i, y = i + 1, y + LINE
            i += 1
        elif s.startswith("See: "):
            begin("see")
            c.text(8, y, "See", "smallb")
            c.text(32, y, s[5:], "small")
            y += 13
        elif s and not s.startswith("Words: "):
            begin("prose")
            prose(s)
    c.rect(0, BOT, W, H - BOT, Wh)
    ui.bar(c, ("Try", {"default": True}), "Copy", right=("icon:back", "icon:forward"))
    return y - TOP + 6


def source(name, start=None):
    """The lines of a page, or of the part about one function."""
    lines = (DOCS / name).read_text().rstrip("\n").split("\n")[1:]
    if start:
        i = next(k for k, x in enumerate(lines) if x.startswith(f"## {start}("))
        n = next((k for k, x in enumerate(lines[i + 1:]) if x.startswith("## ")), len(lines))
        lines = lines[i:i + 1 + n]
    return lines


@screen("r13-reference-function", "One HandOS function. The form with its types, a sentence or two, an example that runs. Try puts the example in a new project; the arrows go to the next page. Below the example: related pages.", RUNE)
def ref_function(c):
    page(c, "ui::slider", source("api/ui.md", "ui::slider"))


@screen("r14-reference-language", "A page on the language, adapted from Rune's own book, which its last page names. One sentence, one example, and below the example what it prints.", RUNE)
def ref_language(c):
    high = page(c, "Loops", source("language/loops.md"))
    ui.scrollbar(c, 0, BOT - TOP, high)


# -- Into the launcher ---------------------------------------------------------
@screen("r15-add", "Adding an app to the launcher. The cell at the top is what it will look like. What the app may ask for is read from the program, so nobody writes it down and nobody can leave it out.", RUNE)
def add(c):
    ui.title(c, "Add app", back=True)
    c.rect(0, TOP + 82, W, 1)
    c.rrect(92, TOP + 9, 56, 62, 5)
    c.icon(SPROUT, 104, TOP + 15, Wh)
    c.text(120, TOP + 55, "Habits", "small", Wh, "c")
    y = TOP + 92
    c.text(8, y + 9, "Name", "smallb")
    ui.field(c, 70, y, 162, "Habits", True, 26)
    y += 34
    c.text(8, y + 9, "Icon", "smallb")
    ui.button(c, 70, y, 78, "Choose…")
    ui.button(c, 154, y, 78, "Draw…", "edit")
    y += 34
    c.text(8, y + 9, "Category", "smallb")
    ui.popup(c, 74, y + 9, "Organiser")
    y += 30
    c.dots(8, y, 224)
    c.text(8, y + 9, "Asks for", "smallb")
    c.text(74, y + 8, "Nothing")
    c.para(74, y + 24, "It keeps its own data and sees nothing else of yours.", 158, "small", 12)
    ui.bar(c, ("Add", {"default": True}), "Cancel")


@screen("r16-icon-editor", "The icon editor, 32 by 32 in black and white, at seven times its size. A finger draws; the first pixel decides between black and white. By key: E S D F move, space turns the pixel. Below, the icon as it will be, plain and in focus.", RUNE)
def icon_editor(c):
    ui.title(c, "Icon", back=True)
    x0, y0, k = 8, TOP + 3, 7
    for j in range(32):
        for i in range(32):
            if SPROUT.getpixel((i, j)) == 0:
                c.rect(x0 + i * k, y0 + j * k, k, k)
    for j in range(33):
        for i in range(33):
            if i % 8 == 0 or j % 8 == 0:
                for q in range(0, k, 2):
                    for p in ([(x0 + i * k, y0 + j * k + q)] if i % 8 == 0 and j < 32 else []) + ([(x0 + i * k + q, y0 + j * k)] if j % 8 == 0 and i < 32 else []):
                        c.im.putpixel(p, 255 - c.im.getpixel(p))
            elif i < 32 and j < 32:
                p = (x0 + i * k, y0 + j * k)
                c.im.putpixel(p, 255 - c.im.getpixel(p))
    cx, cy = x0 + 11 * k, y0 + 15 * k
    c.frame(cx - 2, cy - 2, k + 5, k + 5, 1, Wh)
    c.frame(cx - 1, cy - 1, k + 3, k + 3, 2)
    y = y0 + 32 * k + 2
    c.icon(SPROUT, 8, y + 1)
    c.rrect(46, y, 34, 34, 4)
    c.icon(SPROUT, 47, y + 1, Wh)
    ui.keycap(c, 92, y + 3, "E S D F")
    c.text(140, y + 7, "move", "small")
    ui.keycap(c, 92, y + 19, "space")
    c.text(140, y + 23, "turns the pixel", "small")
    c.text(232, y + 7, "12, 16", "small", align="r")
    ui.bar(c, "Done", "Undo", right=("Start from…",))


# -- Rune apps in the system ---------------------------------------------------
@screen("r17-permission", "A question at the first use, in plain words: what the app will learn, and what it could do with it. \"Not now\" has the focus; the app then goes on without. The answer can be changed on the app's page.", RUNE)
def permission(c):
    places(c)
    ui.dialog(c, "Places asks", "May it know where you are? It can read GPS while it is open. It does not ask for the network.", [("Not now", {"default": True}), ("Allow", {})], "locate")


def places(c):
    """The Map template as it runs."""
    import screens_apps as A
    A.town(c)
    ui.title(c, "Places", mark="own")
    A.attribution(c)
    ui.bar(c, ("Pin here", {"default": True}))


@screen("r17b-app-asks", "A question that an app asks, one from someone else. Its title stays above it: a white tab with a person. When HandOS asks, as in r17, the line at the top is black from edge to edge and has the hand. No app can draw there.", RUNE)
def app_asks(c):
    tide(c, back=True)
    ui.dialog(c, "Tide clock", "Fetch the tides of next week too?", [("Cancel", {"default": True}), ("Fetch", {})], by_app=True)


def tide(c, back=False):
    ui.title(c, "Tide clock", mark="person", back=back)
    c.text(8, TOP + 11, "14:05", "num24")
    ui.bar(c, ("Fetch", {"default": True}))


@screen("r18-no-answer", "An app that does not answer. HandOS itself is not held up: Home, alarms and messages go on. After five seconds it asks; an app that answers meanwhile takes the question away.", RUNE)
def no_answer(c):
    tide(c)
    ui.dialog(c, "Tide clock does not answer", f"The function in line 10 has been busy for {CODE['no_answer']} seconds. What it had saved is kept.", [("Edit", {}), ("Stop", {}), ("Wait", {"default": True})], "alert", y=134)


# Habits with a slip in one line.
SLIP = [s.replace("let h = s.habits[i];", "let h = s.habits[i + 1];") for s in SRC["habits"]]


@screen("r19-stopped", "An app stopped with an error. Like the page of a built-in app, but the cause is a line you can change: Edit opens it there. An app from someone else has Edit too.", RUNE)
def stopped(c):
    n = next(i for i, s in enumerate(SLIP) if "i + 1" in s) + 1
    stop_page(c, SLIP, n, 12, 15, "Type `::std::vec::Vec` missing integer index `4`")


def stop_page(c, lines, n, column, length, words, way=None):
    ui.title(c, "Habits stopped", back=True)
    c.icon(SPROUT, 10, 34)
    c.para(52, 36, f"Line {n} asked for something that is not there. What it had saved is kept.", 180)
    c.rect(0, 96, W, 1)
    c.text(8, 104, f"Habits, line {n}", "smallb")
    for i, s in enumerate(lines[n - 2:n + 1]):
        y = 122 + i * 15
        c.text(24, y + 2, str(n - 1 + i), "small", align="r")
        code(c, 32, y, s)
    zigzag(c, 32 + column * 6, 122 + 15 + 10, length * 6)
    c.dots_v(27, 118, 48)
    c.text(8, 178, "Rune says", "smallb")
    y = 194
    y = c.para(8, y, words, 224, "term", 14)
    if way:
        c.text(8, y + 8, way, "small")
    ui.bar(c, ("Edit", {"default": True}), "Reopen", right=("Home",))


@screen("r19b-its-data", "An app that stopped before its first page, with data of an earlier version. A line at the bottom names what may help. Clearing asks first, because the data does not come back.", RUNE)
def its_data(c):
    lines = [s.replace("    h.days", "    h.days + h.before") if s == "    h.days" else s for s in SRC["habits"]]
    n = next(i for i, s in enumerate(lines) if "h.before" in s) + 1
    stop_page(c, lines, n, 13, 8, "Missing index by static string slot `10`", "called from line 11")
    c.text(8, BOT - 16, "If its data is the cause: menu, Clear data", "small")


def app_of_others(c, x, y, paper=Wh, ink=B):
    """The tile of an app from someone else: a person in the corner."""
    c.icon(ui.app_icon("runeapp"), x, y, ink)
    c.rect(x + 17, y + 17, 17, 17, paper)
    c.icon(act("person"), x + 18, y + 18, ink)


@screen("r20-launcher", "The launcher, one row further down. Rune and the Habits app stand among the others; nothing marks an app that was written here.", RUNE)
def launcher(c, first=4, sel_at=15, theirs=()):
    from screens_system import LAUNCH
    ui.title(c, "HandOS")
    apps = LAUNCH + [("scope", "Sensors"), ("games", "Games"), ("rune", "Rune"), (None, "Habits"), *theirs]
    for i, (ic, lab) in enumerate(apps[first:]):
        x, y, sel = (i % 4) * 60, TOP + (i // 4) * 66, i == sel_at
        if sel:
            c.rrect(x + 2, y + 2, 56, 62, 5)
        ink = Wh if sel else B
        if ic == "runeapp":
            app_of_others(c, x + 14, y + 8, B if sel else Wh, ink)
        else:
            c.icon(ui.app_icon(ic) if ic else SPROUT, x + 14, y + 8, ink)
        c.text(x + 30, y + 48, lab, "small", ink, "c")
        if ic == "messages":
            c.d.ellipse((x + 37, y + 3, x + 53, y + 19), fill=B, outline=Wh, width=2)
            c.text(x + 45, y + 7, "3", "smallb", Wh, "c")
    ui.scrollbar(c, first // 4, 4, 6 if theirs else 5)
    ui.bar(c, "icon:find|Find", right=("pop:All",))


@screen("r20b-theirs", "An app from someone else in the launcher. A person stands in the corner of its picture, here, in Find and in the app switcher, whatever the picture is.", RUNE)
def theirs(c):
    launcher(c, 8, 12, (("runeapp", "Tide clock"),))


HABITS = [("Stretch", 12, True), ("Walk", 6, True), ("Read 20 pages", 3, False), ("No sugar", 0, False)]


@screen("r21-habits", "Habits, the app itself: 52 lines of Rune, drawn by the same parts as Tasks. Space or a tap on the box ticks a row; holding it offers Delete.", RUNE)
def habits(c):
    ui.title(c, "Habits", mark="own")
    for i, (a, n, on) in enumerate(HABITS):
        ui.row(c, TOP + i * ROW, a, f"{n} days", check=on, sel=i == 2)
    ui.bar(c, "Add")


@screen("r21b-long-toast", "Words that do not fit into one line get up to four, here those of an app. They stay as long as any other toast.", RUNE)
def long_toast(c):
    habits(c)
    ui.toast(c, "This habit is there already. Give it another name, or tick that one.")


@screen("r22-habits-menu", "Its menu. Every Rune app has the two lines below the dots; the diamond in its title says that it is one. The lines above are the app's own, for the row in focus or for the page.", RUNE)
def habits_menu(c):
    habits(c)
    ui.menu(c, [[("Delete", "L")], [("Add", "D")], [("Edit this app", "E"), ("About, access…", "I")]], sel=0)


@screen("r23-app-page", "An app's page, from Settings or its menu. What it may do, each with its switch; what it uses; and the way out. Built-in apps have the same page without Edit and Remove.", RUNE)
def app_page(c):
    ui.title(c, "Places", back=True)
    c.icon(ui.app_icon("runeapp"), 8, 30)
    c.text(50, 32, "Places", "head")
    c.text(50, 52, "Made here · 20 lines · Tue", "small")
    c.rect(0, 70, W, 1)
    y = ui.section(c, 72, "It may")
    ui.row(c, y - 1, "Know where you are", "GPS, while it is open · used Tue", toggle=True)
    y = ui.section(c, y + ROW, "It uses")
    c.text(8, y + 5, "Memory")
    ui.progress(c, 84, y + 6, 76, .3)
    c.text(232, y + 6, "0.3 of 1 MB", "small", align="r")
    c.text(8, y + 23, "Saved")
    c.text(232, y + 24, "2 kB", "small", align="r")
    c.dots(8, y + 38, 224)
    ui.row(c, y + 39, "In the launcher", toggle=False)
    ui.row(c, y + 39 + ROW, "Versions", "3, the last from Tue", chev=True, rule=False)
    ui.bar(c, "Edit", "Send…", right=("Remove…",))


@screen("r24-received", "An app from someone else, by mesh, card or USB. It has not run and will not start by itself. HandOS says what it can ask for and what that adds up to, and that nobody has checked it. Read shows the code first.", RUNE)
def received(c, keep="Keep", whence="Sam Bright, by mesh, 10:39", no="Delete"):
    ui.title(c, "New app", back=True)
    app_of_others(c, 8, 30)
    c.text(50, 32, "Tide clock", "head")
    c.text(50, 52, "From " + whence, "small")
    c.rect(0, 70, W, 1)
    y = ui.section(c, 72, "It can ask to")
    for ic, a, b in (("locate", "Know where you are", "GPS, while it is open"), ("send", "Use the network", "Only tides.example.org")):
        c.icon(act(ic), 8, y + 7)
        c.text(32, y + 5, a)
        c.text(32, y + 19, b, "small")
        y += ROW
    c.dots(8, y, 224)
    c.para(8, y + 9, "Together: it could tell tides.example.org where you are.", 224, lead=15)
    c.rect(0, y + 44, W, 1)
    c.para(8, y + 53, "Nobody has checked this app. It is 22 lines long. While it is open, your vault and what is private stay locked. You are asked again when it first wants something.", 224, "small", 13)
    ui.bar(c, ("Read it", {"default": True}), keep, right=(no,))


@screen("r24b-update", "A newer edition of an app that is here. Update stands where Keep was and asks first. HandOS says whether the same author is proven; only then do the old permissions stay.", RUNE)
def update(c):
    received(c, "Update")
    ui.dialog(c, "Replace the older one?", "“Tide clock” goes, and this one gets its data. It is from the same author. You are asked for new permissions only.", [("Cancel", {"default": True}), ("Update", {})], "alert")


@screen("r24c-from-card", "An app from a file on the card, opened in Files. A file proves nothing, so nobody is named. Cancel, and whatever else leads away from here, leaves nothing of it on the device.", RUNE)
def from_card(c):
    received(c, whence="the card, 10:39 · 662 B", no="Cancel")


@screen("r24d-not-taken", "A file that is no app, or a damaged one. It says why, and nothing of it is on the device.", RUNE)
def not_taken(c):
    ui.title(c, "New app", back=True)
    c.icon(act("alert"), 8, 33)
    c.text(32, 32, "Not taken", "head")
    c.para(8, 60, "The file is damaged. A part of it is missing, or was changed.", 224, lead=16)
    ui.bar(c, ("Back", {"default": True}))


@screen("r27-app-file", "An app wants a file. The sheet is HandOS's own: the app sees nothing of the card, and gets the one text that is chosen here. Cancel gives it nothing.", RUNE)
def app_file(c):
    habits(c)
    x, y, w = ui.dialog(c, "Habits wants a file", "", [("Cancel", {}), ("Open", {})], extra=186)
    app_folder(c, x, y, w, 186, 0)


def app_folder(c, x, y, w, h, sel):
    """The folder that is open on the sheet, `h` high."""
    from screens_apps import ROOT
    c.text(x + 12, y, "Card", "smallb")
    c.rect(x + 2, y + 16, w - 4, 1)
    shown = (h - 17) // 24
    for i, (a, ic, s) in enumerate(ROOT[:shown]):
        ui.row(c, y + 17 + i * 24, a, icon=ic, value=s or None, chev=ic == "folder", h=24, sel=i == sel, x0=x + 2, w=w - 4, rule=False)


@screen("r27b-app-saves", "An app saves a file. It proposes a name; the owner says where, and may change it. Nothing is ever written over: a second one gets a number.", RUNE)
def app_saves(c):
    habits(c)
    x, y, w = ui.dialog(c, "Habits saves a file", "", [("Cancel", {}), ("Save here", {"default": True})], extra=170)
    ui.field(c, x + 12, y - 4, w - 24, "habits.csv", focus=True, h=26, caret="habits")
    app_folder(c, x, y + 32, w, 138, None)


@screen("r28-app-records", "An app records. The sheet stays as long as the microphone is on; whatever covers it, and the lock, ends the recording.", RUNE)
def app_records(c):
    habits(c)
    ui.title(c, "Habits", ("message", "record", "mesh", "wifi"), mark="own")
    x, y, w = ui.dialog(c, "Habits records", "It ends when you leave the app. Afterwards it is in Recorder too.", [("Stop", {"icon": "stop", "default": True})], extra=84)
    c.text(x + w // 2, y + 8, "4:18 of 10:00", "uib", align="c")
    for i, h in enumerate(story.LEVELS):
        c.rect(x + 24 + i * 3, y + 52 - h // 2, 2, h)
    c.dots(x + 24, y + 52, 168)


@screen("r29-app-message", "An app has written a message. Only the owner sends it, to whom they like, after they have changed what they want. Enter alone makes a new line.", RUNE)
def app_message(c):
    habits(c)
    x, y, w = ui.dialog(c, "Habits writes a message", "", [("Cancel", {}), ("Send", {})], extra=152)
    c.text(x + 12, y - 2, "To", "smallb")
    ui.popup(c, x + 44, y - 4, "Sam Bright")
    f = y + 106 - 15
    c.frame(x + 12, f, w - 24, 41, 2, r=3, fill=Wh)
    c.text(x + 19, f + 8, "I have walked 6 days in a")
    end = c.text(x + 19, f + 23, "row.")
    c.rect(end + 1, f + 20, 2, 15)
