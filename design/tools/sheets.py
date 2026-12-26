"""The packet's overview sheets and index.html."""
import base64
import html
import pathlib
import shutil
import subprocess

from PIL import Image

import icons as I
import px
import ui
from px import B, Canvas, F, T, Wh

R = px.ROOT
KEYS = [list(zip("QWERTYUIOP", "#123()_-+@")), list(zip("ASDFGHJKL", "*456/:;'\"")) + [("⌫", "")],
        [("alt", "")] + list(zip("ZXCVBNM", "789?!,.")) + [("$", "vol"), ("⏎", "")],
        [("⇧", ""), ("mic", "0"), ("space", ""), ("sym", ""), ("⇧", "")]]


def save(c, name, k=2):
    im = c.im if isinstance(c, Canvas) else c
    im.resize((im.width * k, im.height * k), Image.NEAREST).save(R / f"sheets/{name}.png", optimize=True)


def head(c, y, s, note=""):
    c.rect(12, y, c.w - 24, 2)
    c.text(12, y + 9, s, "head")
    if note:
        c.text(c.w - 12, y + 13, note, "small", align="r")
    return y + 36


def icon_sheet():
    c = Canvas(560, 566)
    y = head(c, 10, "App icons", "32 px, 2 px stroke")
    for i, n in enumerate(I.APPS):
        x, yy = 12 + (i % 9) * 60, y + (i // 9) * 60
        c.icon(ui.app_icon(n), x + 14, yy)
        c.text(x + 30, yy + 39, n, "small", align="c")
    y = head(c, y + 190, "Actions", "16 px, 2 px stroke")
    for i, n in enumerate(I.ACTIONS):
        x, yy = 12 + (i % 9) * 60, y + (i // 9) * 36
        c.icon(ui.act(n), x + 22, yy)
        c.text(x + 30, yy + 21, n, "small", align="c")
    y = head(c, y + 152, "Status", "12 px, 1 px stroke")
    for i, n in enumerate(I.STATUS_ART):
        x, yy = 12 + (i % 9) * 60, y + (i // 9) * 32
        c.icon(I.status(n), x + 24, yy)
        c.text(x + 30, yy + 17, n, "small", align="c")
    save(c, "icons")


def type_sheet():
    c = Canvas(560, 590)
    y = head(c, 10, "Type", "integer advances, no antialiasing")
    rows = [("num72", "Clock face, recorder", "10:41"), ("num48", "Calculator, battery", "83.76"), ("num24", "Secondary figures", "408 278  +44 555"),
            ("head", "Names, dialog-size titles", "Priya Devi, Radio region"), ("uib", "Titles, unread, primary", "Lunch with Priya 11:30"), ("ui", "Everything else", "The quick brown fox, 0123456789 äéñøß"),
            ("smallb", "Labels, sections", "Who can read this"), ("small", "Second lines, captions", "Companion · 1.9 km, heard 6 min ago"), ("readb", "Reader headings", "The Tide Table"),
            ("read", "Reader text", "so the town kept time by the ferry."), ("term8", "Terminal, 30 columns", "pi@attic:~$ ls -l"), ("term", "Terminal, 40 columns", "pi@attic:~$ tail -4 wx.csv | sort"), ("term5", "Terminal, 48 or 64 columns", "pi@attic:~$ tail -4 logs/wx.csv | sort -t, -k2")]
    for n, use, s in rows:
        h = max(F[n].cap, 8)
        c.text(12, y + h - 8, n, "smallb")
        c.text(62, y + h - 8, use, "small")
        c.text(220, y, s, n)
        y += h + (17 if h > 14 else 15)
        c.dots(12, y - 8, c.w - 24)
    y += 6
    ps = ("p12", "p25", "p50", "hatch", "lines")
    y = head(c, y, "Fills", "never behind text")
    for i, p in enumerate(ps):
        c.pat(12 + i * 108, y, 100, 40, p)
        c.frame(12 + i * 108, y, 100, 40)
        c.text(12 + i * 108, y + 46, p, "smallb")
        c.text(12 + i * 108, y + 58, T["fills"][p].split(",")[0], "small")
    save(c, "type-and-fills")


def component_sheet():
    c = Canvas(560, 590)
    y = head(c, 10, "Components", "heights and radii from tokens.toml")
    t = Canvas(240, 24)
    ui.title(t, "Title tab")
    c.im.paste(t.im, (12, y))
    t = Canvas(240, 24)
    ui.title(t, "With back", ("cell", "gps", "wifi"), back=True, charging=True)
    c.im.paste(t.im, (300, y))
    y += 40

    def cap(x, yy, s):
        c.text(x, yy, s, "small")
    ui.button(c, 14, y, 70, "Button")
    ui.button(c, 98, y, 70, "Default", default=True)
    ui.button(c, 182, y, 70, "Pressed", on=True)
    ui.button(c, 300, y, 70, "Disabled", disabled=True)
    ui.button(c, 384, y, 70, "Icon", "add")
    ui.button(c, 468, y, 32, None, "find")
    for x, s in ((14, "26 px high"), (98, "Enter takes it"), (182, "2 frames min."), (300, "p50 over ink"), (384, "16 px icon"), (468, "34 px target")):
        cap(x, y + 34, s)
    y += 60
    ui.field(c, 14, y, 154, "Field with focus", True)
    ui.field(c, 182, y, 104, "Field")
    ui.field(c, 300, y, 104, "", ph="Hint")
    ui.popup(c, 420, y + 8, "Pop-up trigger")
    y += 42
    ui.checkbox(c, 14, y, False)
    ui.checkbox(c, 34, y, True)
    ui.radio(c, 64, y, False)
    ui.radio(c, 84, y, True)
    ui.switch(c, 116, y, False)
    ui.switch(c, 152, y, True)
    ui.slider(c, 200, y - 1, 120, .4)
    ui.progress(c, 340, y + 2, 120, .6)
    ui.keycap(c, 480, y, "S")
    y += 30
    for i, (k, kw) in enumerate((("Row, 33 px", {}), ("Row in focus", {"sel": True}))):
        ui.row(c, y + i * 33, k, "Second line", icon="file", chev=True, x0=12, w=250, **kw)
    ui.row(c, y, "Compact row, 24 px", value="value", h=24, x0=300, w=248)
    ui.row(c, y + 24, "Compact with switch", toggle=True, h=24, x0=300, w=248)
    y += 84
    y = head(c, y, "Layout", "240 x 320, native pixels")
    x0, s = 40, 1
    c.frame(x0, y, 120, 160)
    for a, b, lab in ((0, 11, "Title bar 22"), (11, 143, "Content 264 = 8 x 33 = 11 x 24 = 4 x 66"), (143, 160, "Command bar 34")):
        c.rect(x0, y + a, 120, 1)
        c.rect(x0 + 124, y + a + 1, 2, b - a - 2)
        c.text(x0 + 134, y + (a + b) // 2 - 4, lab, "ui")
    for i in range(1, 8):
        c.dots(x0, y + 11 + round(i * 16.5), 120)
    for i, ln in enumerate(("One title tab: tap it for the menu.", "Status at the right, never tappable", "one by one: it opens the quick panel.", "Actions left, view choice right.")):
        c.text(x0 + 134, y + 90 + i * 13, ln, "small")
    y = head(c, y + 178, "Signs", "left of the status: what the next key means")
    for i, (s, note) in enumerate((("⇧", "Next letter is a capital"), ("⇧⇧", "Capitals stay on"), ("alt", "Next key: its small sign"), ("123", "alt stays on, in text"),
                                   ("←→", "alt stays on: E S D F move"), ("sym", "Waits for a command"), ("ctrl", "Next key with Ctrl"))):
        x, yy = 14 + i % 3 * 180, y + i // 3 * 20
        ui.keycap(c, x, yy, s)
        c.text(x + 4 + ui.keycap_w(s), yy + 4, note, "small", w=140)
    save(c, "components")


def overview(meta):
    cols, gap = 9, 12
    rows = -(-len(meta) // cols)
    im = Image.new("L", (cols * (240 + gap) + gap, rows * (320 + gap) + gap), 176)
    for i, m in enumerate(meta):
        im.paste(Image.open(R / f"screens/{m['id']}.png").convert("L"), (gap + (i % cols) * (240 + gap), gap + (i // cols) * (320 + gap)))
    im.save(R / "sheets/overview.png", optimize=True)


def keyboard_svg(x0, y0, w, cw=46, ch=40, roles=False):
    """The keycaps, in the order printed on the device."""
    o, gx, gy = [], (w - 10 * cw) / 9, 9
    for r, row in enumerate(KEYS):
        x, y = x0, y0 + r * (ch + gy)
        widths = [cw] * 10
        if r == 3:
            widths = [cw, cw, cw * 3 + 2 * gx, cw, cw]
            x += (w - sum(widths) - 4 * gx) / 2
        for (k, alt), kw in zip(row, widths):
            sp = {"space": "", "mic": "mic"}.get(k, k)
            o.append(f'<rect x="{x:.1f}" y="{y}" width="{kw:.1f}" height="{ch}" rx="9" fill="#1b1b1b"/>')
            big = 17 if len(sp) == 1 else 13
            o.append(f'<text x="{x + kw / 2:.1f}" y="{y + ch * .74:.1f}" font-size="{big}" font-weight="600" fill="#fff" text-anchor="middle">{html.escape(sp)}</text>')
            if alt:
                o.append(f'<text x="{x + kw / 2:.1f}" y="{y + ch * .33:.1f}" font-size="11" fill="#cfcfcf" text-anchor="middle">{html.escape(alt)}</text>')
            if k == "space":
                o.append(f'<path d="M{x + kw * .32:.1f} {y + ch * .45}v8h{kw * .36:.1f}v-8" stroke="#fff" stroke-width="2" fill="none"/>')
            x += kw + gx
    return "\n".join(o), 4 * ch + 3 * gy


def svg_png(svg, name, w):
    p = R / f"sheets/{name}.svg"
    p.write_text(svg)
    if shutil.which("inkscape"):
        subprocess.run(["inkscape", str(p), "-o", str(R / f"sheets/{name}.png"), "-w", str(w)], check=True, capture_output=True)


FONT = 'font-family="DejaVu Sans, Verdana, sans-serif"'


def device():
    def one(x, scr):
        b = base64.b64encode((R / f"screens/{scr}.png").read_bytes()).decode()
        kb, kh = keyboard_svg(x + 26, 520, 368, 31.5, 31)
        return (f'<rect x="{x}" y="20" width="420" height="700" rx="40" fill="#c9ccc9"/><rect x="{x + 6}" y="26" width="408" height="484" rx="34" fill="#dfe1de"/>'
                f'<rect x="{x + 43}" y="50" width="334" height="444" fill="#eceae3"/>'
                f'<image x="{x + 45}" y="52" width="330" height="440" href="data:image/png;base64,{b}" style="image-rendering:pixelated"/>{kb}')
    body = "".join(one(20 + i * 450, s) for i, s in enumerate(("02-launcher", "40-map", "50-terminal", "20-calendar-day")))
    svg_png(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1810 740" {FONT}><rect width="1810" height="740" fill="#f3f2ee"/>{body}</svg>\n', "device", 1810)


def keyboard():
    kb, kh = keyboard_svg(40, 80, 620, 54, 46)
    notes = [("alt", "Tap, then a key: the small printed character. Tap twice: stays on. Hold in lists: page keys."),
             ("sym", "Tap: menu. A letter within a quarter second: that command. Twice in text: symbols. Hold: quick panel."),
             ("⇧", "Tap: next letter capital. Tap twice: caps lock. Either side is the same key."),
             ("mic", "Hold: record a voice note into the open note or event. In the terminal: Ctrl. In code: signs."),
             ("$ / vol", "alt then $: volume. Hold: silent."), ("⏎", "Open or accept. In text: new line; ⇧⏎ sends a message."),
             ("⌫", "Delete left, and again while held. In lists and on empty fields: back. Hold outside text: Home."),
             ("sym ⌫", "Back from anywhere, also out of a text."), ("space", "Tick, play or pause, next page. On the lock screen: unlock."),
             ("E S D F", "After alt twice, unless a text has the focus: up, left, down, right (the 2 4 5 6 block)."),
             ("sym C X V Z A", "In text: copy, cut, paste, undo, select all. Without a selection, copy takes everything."), ("mic mic", "In text: E S D F move the caret, W and R go to the ends of the line, ⇧ first selects. Any other key ends it."),
             ("In code", "mic, then a letter: { } [ ] | = < > and signs of two characters (r07-signs). $ alone writes =."), ("BOOT", "Side key. Tap: lock and sleep, or wake. Hold 2 s: power menu.")]
    t = []
    y = 80 + kh + 46
    for k, s in notes:
        t.append(f'<text x="40" y="{y}" font-size="14" font-weight="700">{html.escape(k)}</text><text x="160" y="{y}" font-size="14">{html.escape(s)}</text>')
        y += 25
    svg_png(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 900 {y + 10}" {FONT}><rect width="900" height="{y + 10}" fill="#fff"/>'
            f'<text x="40" y="46" font-size="22" font-weight="700">Keys</text>{kb}{"".join(t)}</svg>\n', "keyboard", 1800)


def navigation():
    def box(x, y, w, s, sub="", dark=False):
        f, k = ("#111", "#fff") if dark else ("#fff", "#111")
        r = f'<rect x="{x}" y="{y}" width="{w}" height="46" rx="6" fill="{f}" stroke="#111" stroke-width="2"/><text x="{x + w / 2}" y="{y + (20 if sub else 28)}" font-size="14" font-weight="700" fill="{k}" text-anchor="middle">{s}</text>'
        return r + (f'<text x="{x + w / 2}" y="{y + 36}" font-size="11" fill="{k}" text-anchor="middle">{sub}</text>' if sub else "")

    def arr(x1, y1, x2, y2, s="", tx=0, ty=0, both=False):
        m = ' marker-start="url(#b)"' if both else ""
        return (f'<line x1="{x1}" y1="{y1}" x2="{x2}" y2="{y2}" stroke="#111" stroke-width="2" marker-end="url(#a)"{m}/>'
                + (f'<text x="{(x1 + x2) / 2 + tx}" y="{(y1 + y2) / 2 + ty}" font-size="11.5" text-anchor="middle">{s}</text>' if s else ""))
    b = [box(40, 150, 150, "Standby", "image held, no power"), box(300, 150, 150, "Home", "launcher", True), box(560, 150, 150, "App", "list view"), box(820, 150, 150, "Record", "detail or edit"),
         box(300, 30, 150, "Quick panel", "over anything"), box(560, 30, 150, "Menu", "over any app"), box(820, 30, 150, "Dialog", "one question"), box(560, 270, 150, "Find", "all apps"), box(300, 270, 150, "App switcher", "last six"),
         arr(190, 166, 296, 166, "space, PIN", 0, -7), arr(300, 184, 194, 184, "BOOT, time-out", 0, 17), arr(450, 166, 556, 166, "tap, ⏎, letter", 0, -7), arr(560, 184, 454, 184, "back, hold ⌫", 0, 17),
         arr(710, 166, 816, 166, "tap, ⏎", 0, -7), arr(820, 184, 714, 184, "back, ⌫", 0, 17), arr(375, 150, 375, 80, "hold sym", 32, 4, True), arr(635, 150, 635, 80, "sym", 20, 4, True), arr(710, 53, 816, 53, "“…” items", 0, -7),
         arr(600, 196, 600, 266, "Find", -20, 4), arr(706, 280, 826, 200, "opens the record", 62, 12), arr(375, 196, 375, 266, "hold title tab", 44, 4, True), arr(450, 284, 556, 200, "", 0, 0),
         '<text x="40" y="392" font-size="16" font-weight="700">Rune: from an idea to an app in the launcher</text><line x1="40" y1="366" x2="970" y2="366" stroke="#111" stroke-width="2"/>',
         box(40, 480, 150, "Projects", "the Rune app"), box(300, 480, 150, "Editor", "one project", True), box(560, 480, 150, "Your app", "as it will run"), box(820, 480, 150, "Home", "among the others"),
         box(300, 600, 150, "Reference", "offline, with Try"), box(560, 600, 150, "Output", "errors, prints, console"), box(300, 410, 150, "New project", "name, template"),
         arr(190, 496, 296, 496, "tap, ⏎", 0, -7), arr(300, 514, 194, 514, "back", 0, 17), arr(450, 496, 556, 496, "Run, sym R", 0, -7), arr(560, 514, 454, 514, "back, Edit", 0, 17),
         arr(710, 503, 816, 503, "Add app", 0, -7), arr(130, 480, 296, 440, "New", -10, -8), arr(375, 456, 375, 476), arr(375, 526, 375, 596, "sym L", 24, 4, True), arr(450, 526, 556, 610, "sym O", -26, 14, True), arr(635, 526, 635, 596, "stopped, errors", 54, 4)]
    svg_png('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1010 670" ' + FONT + '><defs><marker id="a" viewBox="0 0 8 8" refX="7" refY="4" markerWidth="6" markerHeight="6" orient="auto"><path d="M0 0L8 4L0 8z"/></marker>'
            '<marker id="b" viewBox="0 0 8 8" refX="1" refY="4" markerWidth="6" markerHeight="6" orient="auto"><path d="M8 0L0 4L8 8z"/></marker></defs><rect width="1010" height="670" fill="#fff"/>' + "".join(b) + "</svg>\n", "navigation", 2020)


CSS = """:root{color-scheme:light}*{box-sizing:border-box}body{margin:0;background:#f3f2ee;color:#151515;font:16px/1.5 "DejaVu Sans",Verdana,sans-serif}
main{max-width:1320px;margin:0 auto;padding:32px 20px 80px}header{display:flex;gap:20px;align-items:center}header img{width:72px}h1{margin:0;font-size:32px}h2{margin:56px 0 4px;padding-top:12px;border-top:3px solid #151515;font-size:22px}
p{max-width:70ch}nav{display:flex;flex-wrap:wrap;gap:6px 18px;margin:20px 0}a{color:inherit}.g{display:grid;grid-template-columns:repeat(auto-fill,minmax(260px,1fr));gap:28px 24px;margin-top:20px}
figure{margin:0}figure img{display:block;width:240px;height:320px;image-rendering:pixelated;background:#fff;outline:1px solid #bbb}figcaption{font-size:13px;margin-top:8px;max-width:250px}figcaption b{display:block;font-size:14px}
.w{display:block;width:100%;height:auto;margin-top:16px;background:#fff}.s{overflow-x:auto}.s img{max-width:none;image-rendering:pixelated}"""


def index(meta):
    groups = []
    for m in meta:
        if m["group"] not in groups:
            groups.append(m["group"])
    o = [f'<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>HandOS design packet</title><link rel="icon" href="logo/handos-mark-small.svg"><style>{CSS}</style></head><body><main>',
         '<header><img src="logo/handos-mark.svg" alt=""><div><h1>HandOS design packet</h1>240 × 320, one bit. The rules are in <a href="README.md">README.md</a>.</div></header><nav>',
         "".join(f'<a href="#{g.lower()}">{g}</a>' for g in groups) + '<a href="#navigation">Navigation</a><a href="#keys">Keys</a><a href="#components">Components</a><a href="#type">Type</a><a href="#icons">Icons</a></nav>',
         '<img class="w" src="sheets/device.png" alt="Four HandOS screens drawn on the T-Deck Pro">']
    for g in groups:
        o.append(f'<h2 id="{g.lower()}">{g}</h2><div class="g">')
        for m in meta:
            if m["group"] == g:
                o.append(f'<figure><img src="screens/{m["id"]}.png" alt="{m["id"].partition("-")[2].replace("-", " ")}" loading="lazy"><figcaption><b>{m["id"]}</b>{html.escape(m["note"])}</figcaption></figure>')
        o.append("</div>")
    for a, t, f, k in (("navigation", "Navigation", "navigation.svg", "w"), ("keys", "Keys", "keyboard.svg", "w"), ("components", "Components", "components.png", "s"), ("type", "Type and fills", "type-and-fills.png", "s"), ("icons", "Icons", "icons.png", "s")):
        im = f'<img src="sheets/{f}" alt="{t}">'
        o.append(f'<h2 id="{a}">{t}</h2>' + (im.replace("<img", '<img class="w"') if k == "w" else f'<div class="s">{im}</div>'))
    (R / "index.html").write_text("\n".join(o) + "</main></body></html>\n")


def build(meta):
    icon_sheet()
    type_sheet()
    component_sheet()
    overview(meta)
    device()
    keyboard()
    navigation()
    index(meta)
