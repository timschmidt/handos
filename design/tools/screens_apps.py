"""App screens. All names, numbers, places and messages are invented."""
import math
import random

import icons as I
import story
import ui
from px import B, BOT, Canvas, F, H, ROW, ROWC, TITLE, TOP, W, Wh, wrap
from screens_system import screen
from ui import act

PIM, COM, NAV, TOOL, MED = "Organiser", "Communication", "Maps", "Tools", "Media"
SETTINGS = "Settings pages"


# -- Organiser -----------------------------------------------------------------
@screen("20-calendar-day", "Day view. Hours scroll by whole rows. Free hours collapse when a day would not fit.", PIM)
def calendar_day(c, more=()):
    ui.title(c, "Thu 24 Dec")
    days = "M T W T F S S".split()
    for i, d in enumerate(days):
        x = 8 + i * 32
        on = i == 3
        if on:
            c.rrect(x, TOP + 4, 32, 26, 4)
        c.text(x + 16, TOP + 7, d, "small", Wh if on else B, "c")
        c.text(x + 16, TOP + 18, str(21 + i), "smallb", Wh if on else B, "c")
        if i != 3 and story.events(21 + i):
            c.rect(x + 14, TOP + 30, 4, 2)
    y0 = TOP + 36
    c.rect(0, y0 - 1, W, 1)
    for i in range(8):
        y = y0 + i * 28
        c.text(6, y + 4, f"{9 + i:02d}:00", "small")
        c.dots(40, y, 196)

    def ev(h0, h1, a, b=None, busy=False, x=40, w=196):
        y = y0 + round((h0 - 9) * 28)
        h = round((h1 - h0) * 28)
        c.rect(x, y, w, h, Wh)
        c.frame(x, y + 1, w, h - 1, 1, r=3)
        c.pat(x + 1, y + 2, 5, h - 3, "p50" if not busy else "hatch")
        c.rect(x + 6, y + 1, 1, h - 1)
        c.text(x + 12, y + ((h - 8) // 2 if h < 20 else 6), a, "uib", w=w - 18)
        if b:
            c.text(x + 12, y + 20, b, "small", w=w - 18)
    for _, a, b, what, place, note, _ in story.events(story.DAY):
        beside = [e for e in more if e[0] < b and e[1] > a]
        w = 198 // (len(beside) + 1)
        ev(a / 60, b / 60, what, " · ".join(filter(None, (place, note))), x=40, w=w - 2)
        for i, (a, b, what) in enumerate(beside):
            ev(a / 60, b / 60, what, x=40 + (i + 1) * w, w=w - 2)
    y = y0 + round((10.68 - 9) * 28)
    c.rect(36, y, 204, 2)
    c.d.ellipse((32, y - 3, 39, y + 4), fill=B)
    ui.bar(c, "New", "Today", right=("pop:Day",))


@screen("20b-calendar-no-time", "The day view while the time is not known. No day is today: the frame is only where the arrows are. Today leads to the page where the time is set, and New asks for the day.", PIM)
def calendar_no_time(c):
    ui.title(c, "Fri 1 Jan", clock="--:--")
    for i, d in enumerate("MTWTFSS"):
        x = 8 + i * 32
        if i == 4:
            c.frame(x, TOP + 4, 32, 26, 1, r=4)
        c.text(x + 16, TOP + 7, d, "small", align="c")
        c.text(x + 16, TOP + 18, str((28, 29, 30, 31, 1, 2, 3)[i]), "smallb", align="c")
        if i < 4 and story.events(28 + i):
            c.rect(x + 14, TOP + 30, 4, 2)
    y0 = TOP + 36
    c.rect(0, y0 - 1, W, 1)
    for i in range(8):
        y = y0 + i * 28
        c.text(6, y + 4, f"{9 + i:02d}:00", "small")
        c.dots(40, y, 196)
    ui.bar(c, "New", "Today", right=("pop:Day",))


@screen("20c-calendar-overlap", "Events at one time stand beside each other, three at most. The others of the day keep the whole width.", PIM)
def calendar_overlap(c):
    calendar_day(c, ((720, 750, "Call Sam"), (735, 780, "Oven")))


@screen("21-calendar-month", "Month. Bars under a date show morning, midday and evening; the picked day is listed below.", PIM)
def calendar_month(c, sel=None):
    ui.title(c, "December 2026")
    for i, d in enumerate(("M", "T", "W", "T", "F", "S", "S")):
        c.text(9 + i * 32 + 15, TOP + 5, d, "smallb", align="c")
    y0, ch = TOP + 16, 31
    for n in range(35):
        d = n  # 1 December 2026 is a Tuesday
        x, y = 8 + (n % 7) * 32, y0 + (n // 7) * ch
        if n % 7 > 4:
            c.pat(x, y, 32, ch, "p12")
        c.frame(x, y, 33, ch + 1)
        if 1 <= d <= 31:
            on = d == 24
            c.rect(x + 2, y + 2, 17, 12, B if on else Wh)
            c.text(x + 4, y + 4, str(d), "smallb" if on else "small", Wh if on else B)
            for b in range(3):
                if story.parts(d) >> b & 1:
                    c.rect(x + 4 + b * 9, y + 20, 7, 6)
    day_rows(c, y0 + 5 * ch + 3, sel)
    ui.bar(c, "New", "Today", right=("pop:Month",))


def day_rows(c, y, sel=None):
    """What the picked day holds, below a week or a month."""
    for i, (_, t, _, s, *_) in enumerate(story.events(story.DAY)):
        if y + ROWC > BOT + 6:
            break
        if i == sel:
            c.rect(0, y, W, ROWC)
        ink = Wh if i == sel else B
        c.text(8, y + 8, story.hm(t), "smallb", ink)
        c.text(48, y + 7, s, "ui", ink)
        if i != sel:
            c.dots(8, y + ROWC - 1, 224)
        y += ROWC


@screen("21b-calendar-week", "Week. All hours that are taken fit; the picked event is black, and named below with what else the day holds.", PIM)
def calendar_week(c):
    ui.title(c, "21 – 27 Dec")
    y0, h, first, last = TOP + 36, 168, 8, 18
    for i, d in enumerate("MTWTFSS"):
        x, on = 30 + i * 30, i == 3
        if on:
            c.rrect(x, TOP + 4, 30, 26, 4)
        c.text(x + 15, TOP + 7, d, "small", Wh if on else B, "c")
        c.text(x + 15, TOP + 18, str(21 + i), "smallb", Wh if on else B, "c")
        if i > 4:
            c.pat(x, y0, 30, h, "p12")

    def at(m):
        return y0 + ui.share(h, m - 60 * first, 60 * (last - first))
    for hour in range(first, last, 2):
        c.text(1, at(60 * hour) + 3, f"{hour:02d}:00", "small")
        c.dots(30, at(60 * hour), 210)
    for i in range(7):
        c.dots_v(30 + i * 30, y0, h)
        picked = i == 3
        for k, (_, a, b, *_) in enumerate(story.events(21 + i)):
            y, end = at(a), max(at(b), at(a) + 6)
            c.rect(32 + i * 30, y, 28, end - y + 1, Wh)
            c.frame(33 + i * 30, y + 1, 26, end - y - 1)
            c.pat(34 + i * 30, y + 2, 24, end - y - 3, "p50")
            if picked and k == 0:
                c.rect(33 + i * 30, y + 1, 26, end - y - 1)
    c.rect(120, at(641), 30, 2)
    c.rect(0, y0 - 1, W, 1)
    c.rect(0, y0 + h, W, 1)
    day_rows(c, y0 + h + 6, 0)
    ui.scrollbar(c, 0, 2, 3, y=y0 + h + 6, h=2 * ROWC)
    ui.bar(c, "New", "Today", right=("pop:Week",))


@screen("21c-month-list", "Enter goes from the month to the picked day's events: up and down choose there, Enter opens, back returns.", PIM)
def month_list(c):
    calendar_month(c, 1)


@screen("21d-repeating", "Deleting an event that repeats asks how much of it. Undo brings either back.", PIM)
def repeating(c):
    calendar_week(c)
    ui.menu(c, [[("Leave out Thu 24 Dec", None), ("Delete all of them", None)]], sel=0, corner=True)


@screen("22-event-edit", "Editing an event. No Save button: closing keeps it. Undo is sym Z, or in the menu of a held word.", PIM)
def event_edit(c, time="11:30 – 13:00"):
    ui.title(c, "Event", back=True)
    ui.field(c, 8, TOP + 8, 224, "Lunch with Priya", True, 28)
    y = TOP + 42
    for a, v in (("When", "Thu 24 Dec"), ("Time", time), ("Repeat", "Never"), ("Alarm", "15 min before"), ("Place", "Café Lindqvist")):
        c.text(8, y + 8, a, "smallb")
        ui.field(c, 70, y, 162, v, h=24) if a == "Place" else ui.popup(c, 70, y + 8, v)
        c.dots(8, y + 26, 224)
        y += 28
    c.text(8, y + 8, "Notes", "smallb")
    c.para(70, y + 8, next(e[5] for e in story.events(story.DAY) if e[4]), 162, lead=15)
    ui.bar(c, "Done", "icon:trash", right=("icon:share|Send",))


@screen("23-contacts", "Contacts. Typing filters at once: the look-up line is always ready. A star marks a favourite, and the order stays that of the names. Right column: how to reach them.", PIM)
def contacts(c):
    ui.title(c, "Contacts")
    rows = [("Amsel, Jonas", "+49 555 0142", None), ("Bright, Sam", "mesh", "mesh"), ("Café Lindqvist", "+46 555 0118", None),
            ("Costa, Marina", "marina@example.org", None), ("Devi, Priya", "mesh", "mesh"), ("Hut warden", "+47 555 0177", None),
            ("Okafor, Chidi", "+44 555 0190", None), ("Ridge Repeater", "4.2 km", "mesh"), ("Tanaka, Yui", "yui@example.net", None)]
    for i, (a, v, s) in enumerate(rows):
        y = TOP + i * ROWC
        sel = i == 4
        if sel:
            c.rect(0, y, W, ROWC)
        ink = Wh if sel else B
        star = a.startswith(("Bright", "Devi"))
        end = c.text(8, y + 8, a, "uib" if sel else "ui", ink, w=115 if star else 130)
        if star:
            c.icon(I.status("star"), end + 3, y + 6, ink)
        c.text(222, y + 8, v, "small", ink, "r")
        if s and v == "mesh":
            c.icon(I.status("mesh"), 180, y + 6, ink)
        if not sel:
            c.dots(8, y + ROWC - 1, 220)
    ui.scrollbar(c, 0, 9, 12, h=9 * ROWC)
    c.rect(0, TOP + 9 * ROWC, W, 1)
    c.text(8, TOP + 9 * ROWC + 21, "Look up", "smallb")
    ui.field(c, 62, TOP + 9 * ROWC + 12, 170, "", True)
    ui.bar(c, "New", right=("pop:All",))


@screen("24-contact", "One person, every way to reach them. Only the ways this device can use now are offered as buttons.", PIM)
def contact(c):
    ui.title(c, "Contact", back=True)
    c.frame(8, 32, 52, 52, 2, r=6)
    c.text(34, 48, "PD", "head", align="c")
    c.text(70, 36, "Priya Devi", "head")
    c.text(70, 58, "Lindqvist Instruments", "small")
    c.text(70, 73, "Mesh: heard 6 min ago, 2 hops", "small")
    for i, (ic, lab) in enumerate((("send", "Message"), ("locate", "Find"), ("share", "Share"))):
        ui.button(c, 8 + i * 76, 94, 72, lab, None, h=28, default=i == 0)
    y = 130
    for a, v in (("Mobile", "+44 555 0163"), ("Email", "priya@example.org"), ("Mesh", "a41f 09c2 77be"), ("Birthday", "3 March"), ("Note", "Has the spare 18650s.")):
        c.dots(8, y, 224)
        c.text(8, y + 10, a, "smallb")
        c.text(70, y + 10, v)
        y += 28
    ui.bar(c, "Edit", right=(("icon:star", {"on": True}), "pop:Friends"))


@screen("25-tasks", "Tasks. Space ticks the focused one. A dot marks what is late.", PIM)
def tasks(c):
    ui.title(c, "Tasks")
    rows = [(0, "Charge the head torch", "Today", 1), (0, "Reply to Marina", "Today", 2), (1, "Order SMA adapters", "Done", 2), (0, "Renew library card", "Late, 21 Dec", 1),
            (0, "Update repeater firmware", "28 Dec", 2), (0, "Map: download the ridge", "28 Dec", 3), (0, "Clean the bike chain", None, 3), (1, "Back up the card", "Done", 3)]
    for i, (d, s, due, pr) in enumerate(rows):
        y = TOP + i * ROW
        sel = i == 1
        if sel:
            c.rect(0, y, W, ROW)
        ink = Wh if sel else B
        ui.checkbox(c, 9, y + 10, d, ink)
        c.text(32, y + 12, str(pr), "smallb", ink)
        e = c.text(46, y + (6 if due else 12), s, "ui", ink, w=184)
        if d:
            c.rect(46, y + 11, e - 46, 1, ink)
        if due:
            c.text(46, y + 20, due, "smallb" if "Late" in due else "small", ink)
            if "Late" in due:
                c.d.ellipse((224, y + 13, 230, y + 19), fill=ink)
        if not sel:
            c.dots(8, y + ROW - 1, 224)
    ui.bar(c, "New", "Show…", right=("pop:All",))


@screen("26-notes", "Notes. First line is the title. A lock marks private ones, here as in the other three apps: listed as “Private” until unlocked.", PIM)
def notes(c):
    ui.title(c, "Notes")
    for i, (text, t, _, private) in enumerate(story.NOTES):
        name, sub = ("Private", "Unlock to read") if private else (text.split("\n")[0], story.preview(text))
        y, ink = TOP + i * ROW, Wh if i == 0 else B
        ui.row(c, y, name, sub, sel=i == 0, bold=True, corner=t)
        if private:
            c.icon(I.status("lock"), 220, y + 17, ink)
    ui.bar(c, "New", right=("pop:All",))


@screen("27-note-edit", "A note. Plain text on ruled lines, saved as it is typed. The caret stops blinking after 5 s so the panel can rest.", PIM)
def note_edit(c, caret=True):
    ui.title(c, "Antenna lengths", back=True)
    lines = story.NOTES[0][0].split("\n")
    for i in range(12):
        y = TOP + 22 + i * 21
        if y < BOT:
            c.dots(8, y, 224)
        if i < len(lines):
            e = c.text(8, y - 12, lines[i], "uib" if i == 0 else "ui")
    if caret:
        c.rect(e + 1, TOP + 22 + 11 * 21 - 15, 2, 15)
    ui.bar(c, "Done", "icon:find", right=("pop:Workshop",))


def find_line(c, what):
    """Looks for words in the text above it, in place of the command bar."""
    ui.bar(c, right=(("Next", {"default": True}), "icon:close"))
    w = 224 - 10 - (F["ui"].width("Next") + 18) - 30
    ui.field(c, 8, BOT + 5, w, what, True, 26)


@screen("27b-find-in-note", "Finding in a note. Enter goes to the next place and round to the beginning; Backspace in the empty line ends it.", PIM)
def note_find(c):
    note_edit(c, False)
    y = TOP + 22 + 3 * 21 - 12
    x = 8 + F["ui"].width("  433 ")
    c.invert(x, y - 3, F["ui"].width("MHz"), 15)
    find_line(c, "mhz")


@screen("27c-voice-note", "A recording in a note is a line that names its file. With the caret there the bar has Play, and while it is recorded, Stop.", PIM)
def note_voice(c):
    lines = ["Voice note 24 Dec 10:41", "[REC-20261224-104100.flac]", "Ask for the long bolts"]
    ui.title(c, lines[0], back=True)
    for i in range(12):
        y = TOP + 22 + i * 21
        if y < BOT:
            c.dots(8, y, 224)
        if i < len(lines):
            c.text(8, y - 12, lines[i], "uib" if i == 0 else "ui")
    # Below it the caret stood behind the last word.
    f, below = F["ui"], F["ui"].width(lines[2])
    at = min(range(len(lines[1])), key=lambda i: abs(f.width(lines[1][:i]) - below))
    c.rect(7 + f.width(lines[1][:at]), TOP + 22 + 21 - 15, 2, 15)
    ui.bar(c, "Done", "icon:find", right=("icon:play|Play",))


# -- Communication -------------------------------------------------------------
@screen("30-messages", "Messages. One inbox for mesh and, on the 4G model drawn here, SMS; the icon says how each one travels.", COM)
def messages(c, only_heard=None):
    ui.title(c, "Messages", ui.ON_4G)
    rows = [("Ridge group", "Sam: at the hut, 2 °C and clear", "10:39", "mesh", 2), ("Sam Bright", "A little, above the trees. Bring the rope?", "10:02", "mesh", 1),
            ("Priya Devi", "You: see you at half past", "09:51", "mesh", 0), ("Public", "Fox: anyone hear me from the pier?", "08:20", "mesh", 0),
            ("+44 555 0190", "Your parcel arrives today", "Wed", "message", 0), ("Marina Costa", "Photos are on the card", "Tue", "message", 0), ("Weather bot", "Wind 6 m/s NW, dry until 18:00", "Tue", "mesh", 0)]
    for i, (a, b, t, ic, n) in enumerate(rows):
        y = TOP + i * 37
        sel = i == 0
        if only_heard and i in (1, 2):
            # Two who go by the same name, each with the end of the key.
            a = "Sam Bright …" + ("07c1e4", "5a90d2")[i - 1]
            b = b if i == 1 else "only heard · " + only_heard
        if sel:
            c.rect(0, y, W, 37)
        ink = Wh if sel else B
        c.icon(I.status(ic), 8, y + 7, ink)
        c.text(26, y + 8, a, "uib" if n else "ui", ink, w=150)
        c.text(232, y + 9, t, "small", ink, "r")
        c.text(26, y + 23, b, "small", ink, w=184 if n else 206)
        if n:
            c.rrect(216, y + 21, 16, 13, 6, ink)
            c.text(224, y + 24, str(n), "smallb", B if sel else Wh, "c")
        if not sel:
            c.dots(8, y + 36, 224)
    ui.bar(c, "New", "Nodes", right=("pop:All",))


@screen("30b-only-heard", "Somebody whom the owner has never written to is marked where no name can push it out of sight. If two have the same name, each has the end of the key behind it.", COM)
def impostor(c):
    messages(c, "I lost my key, open the hut")


def bubble(c, y, s, mine, note, sent=None, more=None):
    """A message, the line below it, and one more if it was sent at another
    time than it came. `more` leads to the rest of a long one. Returns where
    the next one begins."""
    from px import wrap
    ls = wrap(s, "ui", 160)
    w = max(F["ui"].width(q) for q in ls) + 16
    if more:
        w = max(w, F["uib"].width(more) + 16)
    h = 15 * (len(ls) + (more is not None)) + 9
    x = W - 8 - w if mine else 8
    c.frame(x, y, w, h, 1, r=6, fill=B if mine else Wh)
    for i, q in enumerate(ls):
        c.text(x + 8, y + 8 + i * 15, q, "ui", Wh if mine else B)
    if more:
        c.text(x + 8, y + 8 + 15 * len(ls), more, "uib", Wh if mine else B)
    c.text(W - 8 if mine else 8, y + h + 4, note, "small", align="r" if mine else "l")
    if sent:
        c.text(8, y + h + 17, sent, "smallb")
    return y + h + (32 if sent else 19)


def talk(c, y=TOP + 8):
    ui.title(c, "Sam Bright", back=True)
    y = bubble(c, y, "Are you still coming up today?", False, "09:58 · 2 hops · −97 dBm")
    y = bubble(c, y, "Yes, leaving after lunch. Snow on the path?", True, "10:00 · Delivered")
    return bubble(c, y, "A little, above the trees. Bring the rope?", False, "10:02 · 2 hops")


def answer_below(c, text):
    """The field and the bar. How much room is left is only said when it gets short."""
    c.rect(0, 248, W, 1)
    ui.field(c, 6, 255, 192, text, True, 26, ph="Message")
    ui.button(c, 203, 255, 31, None, "send", on=True)
    ui.bar(c, "icon:locate|Position", "Quick…")


@screen("31-conversation", "A conversation. Delivery is stated in words: sent, heard by a repeater, or delivered.", COM)
def conversation(c):
    bubble(c, talk(c), "Yes, the long one", True, "10:41 · Heard by Ridge Repeater")
    answer_below(c, "Back before dark?")


@screen("31c-only-heard", "A conversation with somebody who was only heard. The line goes with the first answer.", COM)
def only_heard(c):
    ui.title(c, "Sam Bright …5a90d2", back=True)
    c.text(8, TOP + 5, "Only heard, never written to", "smallb")
    c.text(W - 8, TOP + 5, "…5a90d2", "small", align="r")
    c.rect(0, TOP + 18, W, 1)
    bubble(c, TOP + 27, "I lost my key, open the hut", False, "09:51 · 2 hops")
    answer_below(c, "")


@screen("31b-sent-earlier", "A message that was long on its way. It stands where it came in; the bold line says when it was sent by the sender's clock. The same line tells of a clock that is wrong.", COM)
def sent_earlier(c):
    # The last one stands at the bottom, and the first reaches behind the title.
    bubble(c, talk(c, TOP - 5), "Left the car at the bridge", False, "10:41 · 3 hops", "Sent earlier, or a copy: 07:55")
    c.rect(0, 0, W, TOP, Wh)
    ui.title(c, "Sam Bright", back=True)
    answer_below(c, "")


@screen("31d-only-listens", "A conversation of the mesh while the radio only listens. There is no field, so that nobody waits for an answer to what was never sent.", COM)
def only_listens(c):
    ui.title(c, "Priya Devi", back=True)
    bubble(c, TOP + 8, "see you at half past", True, "09:51 · Delivered · 1 hop")
    c.rect(0, BOT - 36, W, 1)
    c.text(8, BOT - 29, "The radio only listens.", "smallb")
    c.text(8, BOT - 15, "Nothing can be sent to the mesh.", "small")
    ui.bar(c)


@screen("31e-not-checked", "A message by Reticulum whose sender's key is not known yet: anybody could have written it. Who has said no name has the ends of the address.", COM)
def not_checked(c):
    ui.title(c, "5c0be210…44d17a09", back=True)
    c.text(8, TOP + 5, "Only heard, never written to", "smallb")
    c.rect(0, TOP + 18, W, 1)
    bubble(c, TOP + 27, "The path is clear up to the hut", False, "sender not checked · 10:12 · 3 hops")
    answer_below(c, "")


def nora(c):
    ui.title(c, "Nora Finch", back=True)


def beginning():
    """What a bubble shows of the long message."""
    s = story.LETTER[:200]
    return s[:s.rindex(" ")]


@screen("31f-long-message", "A long message by Reticulum. The bubble has its beginning; a tap on it, or O, opens the whole.", COM)
def long_message(c):
    h = 15 * 2 + 9 + 19
    from px import wrap
    n = len(wrap(beginning(), "ui", 160)) + 1
    bubble(c, 247 - h + 15 - 15 * n - 9 - 19, beginning(), False, "10:12 · 3 hops", more="Read all · 1 kB")
    bubble(c, 247 - h + 15, "Tomorrow at seven, then", True, "10:41 · Delivered")
    c.rect(0, 0, W, TOP, Wh)
    nora(c)
    answer_below(c, "")


@screen("31g-long-going", "A long message on its way says how far it is. It is only called delivered once the other device has it.", COM)
def long_going(c):
    nora(c)
    bubble(c, TOP + 8, beginning(), True, "10:41 · Being sent 40 %", more="Read all · 1 kB")
    answer_below(c, "")


@screen("31h-letter", "The whole message, read like a note: it scrolls, words are marked and copied, and nothing in it changes.", COM)
def letter(c):
    from px import wrap
    nora(c)
    lines = wrap(story.LETTER, "ui", 224)
    for i in range(12):
        y = TOP + 22 + i * 21
        if y < BOT:
            c.dots(8, y, 224)
        if i < len(lines):
            c.text(8, y - 12, lines[i], "ui")
    c.rect(7, TOP + 22 - 15, 2, 15)
    ui.bar(c, "Done")


@screen("31j-with-picture", "Messages with a picture, by Reticulum. Nothing of it is read before a tap on it, or O, opens it.", COM)
def with_picture(c):
    nora(c)
    y = bubble(c, TOP + 8, "The ridge, just now", False, "10:12 · 3 hops", more="Picture · 4 kB")
    more = "Picture · 4 kB"
    w = F["uib"].width(more) + 16
    c.frame(W - 8 - w, y, w, 24, 1, r=6, fill=B)
    c.text(W - w, y + 8, more, "uib", Wh)
    c.text(W - 8, y + 28, "10:41 · Delivered", "small", align="r")
    answer_below(c, "")


def dots(c, x0, y0, w, h):
    """The ridge in black and white, as it goes into a message."""
    e = [[0.0] * (w + 2) for _ in range(h + 1)]
    for y in range(h):
        for x in range(w):
            u, v = x * 240 // w, y * 236 // h
            far = 118 + 26 * math.sin(u / 31) + 12 * math.sin(u / 11 + 1)
            near = 160 + 16 * math.sin(u / 40 + 2) + 6 * math.sin(u / 9)
            grey = 70 - (v - near) * .4 if v > near else 150 - (v - far) * .5 if v > far else 250 - 60 * (1 - min(v, 130) / 130)
            o = grey + e[y][x + 1]
            n = 255 if o >= 128 else 0
            if not n:
                c.rect(x0 + x, y0 + y, 1, 1)
            d = (o - n) * .9
            e[y][x + 2 if x + 2 < w + 2 else x + 1] += d * 7 / 16
            e[y + 1][x] += d * 3 / 16
            e[y + 1][x + 1] += d * 5 / 16


@screen("31k-picture", "The picture of a message. A small one is not made larger, and one that this device cannot read says so.", COM)
def picture_of_message(c):
    nora(c)
    dots(c, 24, TOP + 46, 192, 144)
    ui.bar(c, "Done")


@screen("73d-send-picture", "S in a picture sends it by Reticulum. It is shown as it goes: small, and in black and white, so that it fits into one message.", MED)
def send_picture(c):
    ui.title(c, "Send picture", back=True)
    c.text(8, 33, "To", "smallb")
    ui.popup(c, 50, 33, "Nora Finch")
    x, y, w, h = 36, 69, 168, 165
    dots(c, x, y, w, h)
    c.frame(x - 1, y - 1, w + 2, h + 2, 1)
    c.para(8, 256, "It goes small and in black and white, as you see it.", 224, "small", 13)
    ui.bar(c, ("icon:send|Send", {"on": True}))


@screen("31i-not-arrived", "What did not arrive says why, and R sends it again. What a friend could not send is told without a bubble, as nobody wrote it.", COM)
def not_arrived(c):
    from px import wrap
    nora(c)
    for i, q in enumerate(wrap("Refused: a message of 52 kB. The most here is 4 kB.", "ui", 224)):
        c.text(8, TOP + 16 + i * 15, q, "ui")
    c.text(8, TOP + 8 + 15 * 2 + 9 + 4, "10:12", "small")
    bubble(c, TOP + 8 + 15 * 2 + 9 + 19, "That was too long. Can you say it in two?", True, "10:41 · No answer for a day")
    answer_below(c, "")


@screen("32-nodes", "Who is out there. Sorted by when they were last heard; bars show the signal of the last packet.", COM)
def nodes(c, focus=1, only_heard=None):
    ui.title(c, "Mesh nodes", back=True)
    ui.tabs(c, TOP, ("Heard", "Map", "Channels"), 0)
    rows = [("Ridge Repeater", "Repeater · 4.2 km NE", "1 min", 4), ("Sam Bright", "Companion · 5.0 km N", "2 min", 3), ("Priya Devi", "Companion · 1.9 km SW", "6 min", 3),
            ("Pier Room", "Room server · 7.7 km E", "14 min", 2), ("Fox", "Companion · no position", "2 h", 1), ("Weather bot", "Sensor · 4.2 km NE", "3 h", 3), ("Harbour 2", "Repeater · 9.1 km S", "5 h", 1)]
    for i, (a, b, t, s) in enumerate(rows):
        y = TOP + 26 + i * 34
        sel = i == focus
        if i == only_heard:
            b = b.replace(" ·", ", only heard ·", 1)
        if sel:
            c.rect(0, y, W, 34)
        ink = Wh if sel else B
        c.icon(I.cells(s), 9, y + 11, ink)
        c.text(28, y + 6, a, "ui", ink)
        c.text(28, y + 20, b, "small", ink)
        c.text(232, y + 7, t, "small", ink, "r")
        if not sel:
            c.dots(8, y + 33, 224)
    ui.scrollbar(c, 0, 7, 14, TOP + 26, 238)
    ui.bar(c, "Message", "Trace", right=("pop:All",))


@screen("32c-stranger", "A node that was only heard makes room for others when the list is full. Keep in its menu, or a message to it, makes it stay.", COM)
def stranger(c):
    nodes(c, 4, 4)


@screen("32d-nobody", "Nobody was heard. Who was only heard is forgotten at a restart, so the page says since when, and what the radio does.", COM)
def nobody(c):
    ui.title(c, "Mesh nodes", back=True)
    ui.tabs(c, TOP, ("Heard", "Map", "Channels"), 0)
    c.icon(ui.app_icon("mesh"), 104, 62)
    c.text(120, 142, "Nobody heard", "head", align="c")
    c.text(120, 168, "since the last start", align="c")
    c.text(120, 186, "The radio has listened for 3 h.", align="c")
    ui.bar(c)


@screen("33-phone", "Phone (4G model). Digits come from the number keys without alt; tapping works too.", COM)
def phone(c):
    ui.title(c, "Phone", ui.ON_4G)
    ui.tabs(c, TOP, ("Keypad", "Recent", "Contacts"), 0)
    c.text(120, 62, "+44 555 0163", "num24", align="c")
    c.text(120, 92, "Priya Devi", "uib", align="c")
    for i, k in enumerate("123456789*0#"):
        x, y = 12 + (i % 3) * 74, 108 + (i // 3) * 43
        c.frame(x, y, 68, 39, 1, r=5)
        c.text(x + 34, y + 11, k, "num24", align="c")
    ui.bar(c, ("icon:call|Call", {"on": True, "w": 90}), "SMS", right=("icon:erase",))


@screen("34-call", "In a call. The largest target ends it. The rest of the system stays usable; the title bar then shows the call.", COM)
def call(c):
    ui.title(c, "Call", ui.ON_4G)
    c.frame(84, 40, 72, 72, 2, r=8)
    c.text(120, 62, "PD", "num24", align="c")
    c.text(120, 126, "Priya Devi", "head", align="c")
    c.text(120, 148, "+44 555 0163", "ui", align="c")
    c.text(120, 172, "02:14", "num24", align="c")
    for i, (a, on) in enumerate((("Mute", 0), ("Speaker", 1), ("Keypad", 0))):
        ui.button(c, 8 + i * 76, 206, 72, a, on=bool(on), h=34)
    ui.button(c, 8, 248, 224, "End call", "close", on=True, h=34)
    ui.bar(c, "Note", "Home")


def keypad(c, state):
    """The keypad before anything is typed: how far the modem is, and what nobody promises."""
    ui.title(c, "Phone", ui.ON_4G)
    ui.tabs(c, TOP, ("Keypad", "Recent", "Contacts"), 0)
    c.text(120, 66, state, "uib", align="c")
    c.text(120, 90, "Do not count on it for emergency calls", "small", align="c")
    for i, k in enumerate("123456789*0#"):
        x, y = 12 + (i % 3) * 74, 108 + (i // 3) * 43
        c.frame(x, y, 68, 39, 1, r=5)
        c.text(x + 34, y + 11, k, "num24", align="c")


@screen("33e-no-network", "Phone (4G model) before there is a network. A call says why it cannot be made.", COM)
def no_network(c):
    keypad(c, "Looking for a network")
    ui.bar(c, ("icon:call|Call", {"on": True, "w": 90}), "SMS", right=("icon:erase",))


@screen("33f-cellular-ask", "Switching on Cellular (4G model). A modem that looks for a network sends, so the owner hears that first.", COM)
def cellular_ask(c):
    ui.title(c, "Radios", back=True)
    rows = [("Wi-Fi", "Attic · 192.168.4.23", 1), ("Bluetooth", "Off", 0), ("LoRa mesh", "MeshCore · 869.6 MHz · 14 nodes", 1),
            ("Cellular", "Off", 0), ("GPS", "Off · last fix 09:12", 0)]
    for i, (a, b, on) in enumerate(rows):
        ui.row(c, TOP + 35 + i * ROW, a, b, toggle=on, chev=True)
    ui.row(c, TOP, "Aeroplane mode", toggle=False, bold=True)
    c.rect(0, TOP + 33, W, 2)
    c.rect(0, TOP + 35 + 5 * ROW, W, 1)
    ui.row(c, TOP + 36 + 5 * ROW, "In use", "What is on, and for whom", chev=True)
    ui.bar(c, "Region…", right=("Reticulum",))
    ui.dialog(c, "Cellular", "The modem looks for a network and says which SIM card it has. Calls and texts can cost money.",
              [("Cancel", {"default": True}), ("Switch on", {})], "alert")


@screen("33c-sim-pin", "The PIN of the SIM card (4G model). Each try is the owner's: nothing is tried by itself.", COM)
def sim_pin(c):
    keypad(c, "The SIM card wants its PIN")
    ui.bar(c, ("SIM PIN", {"on": True}), right=("icon:erase",))
    x, y, w = ui.dialog(c, "The SIM card wants its PIN", "3 tries left", [("Cancel", {}), ("Unlock", {"default": True, "disabled": True})], extra=46, y=150)
    c.text(x + 12, y - 2, "SIM PIN", "smallb")
    ui.field(c, x + 12, y + 12, w - 24, "12", True, 26)


@screen("33d-sim-puk", "After three wrong ones the card wants its PUK, and gets a new PIN with it.", COM)
def sim_puk(c):
    keypad(c, "The SIM card wants its PUK")
    ui.bar(c, ("SIM PIN", {"on": True}), right=("icon:erase",))
    x, y, w = ui.dialog(c, "The SIM card wants its PUK", "9 tries left", [("Cancel", {}), ("Unlock", {"default": True, "disabled": True})], extra=92, y=118)
    for i, label in enumerate(("PUK, 8 digits", "New PIN, 4 to 8 digits")):
        c.text(x + 12, y - 2 + 46 * i, label, "smallb")
        ui.field(c, x + 12, y + 12 + 46 * i, w - 24, "", i == 0, 26)


@screen("34b-incoming", "Somebody calls. The page comes over the lock too, and then leads nowhere else. No key answers by chance.", COM)
def incoming(c):
    ui.title(c, "Call", ui.ON_4G, back=True)
    c.frame(84, 40, 72, 72, 2, r=8)
    c.text(120, 62, "PD", "num24", align="c")
    c.text(120, 126, "Priya Devi", "head", align="c")
    c.text(120, 148, "+44 555 0163", "ui", align="c")
    c.text(120, 172, "Calls you", "head", align="c")
    ui.button(c, 8, 232, 108, "Decline", "close", h=50)
    ui.button(c, 124, 232, 108, "Answer", "call", on=True, h=50)


# -- Maps ----------------------------------------------------------------------
def town(c, y0=TOP, y1=BOT, ox=0, oy=0, labels=True, z=1.0):
    """An invented place, in the 1-bit map style."""
    rnd = random.Random(7)
    clip = Canvas()

    def P(pts):
        return [(round((x - 120) * z + 120 + ox), round((y - 150) * z + 150 + oy)) for x, y in pts]

    def poly_mask(pts):
        from PIL import Image, ImageDraw
        m = Image.new("1", (W, H), 0)
        ImageDraw.Draw(m).polygon(P(pts), fill=1)
        return m

    def area(pts, pat, edge=True):
        m = poly_mask(pts)
        px = m.load()
        clip.pat(0, 0, W, H, pat, lambda i, j: px[i, j])
        if edge:
            clip.line(P(pts) + [P(pts)[0]], 1)
    lake = [(-90, 330), (-60, 210), (-10, 188), (30, 200), (52, 232), (40, 262), (70, 300), (60, 360), (-60, 400)]
    area(lake, "p25")
    area([(150, 30), (232, 18), (330, 40), (330, 118), (214, 112), (168, 92)], "p12", False)
    for bx, by in [(70, 60), (92, 58), (60, 92), (86, 96), (112, 88), (70, 128), (98, 132), (150, 132), (176, 142), (204, 136), (146, 170), (178, 176), (210, 170), (112, 186), (150, 212), (184, 214), (96, 226), (120, 250), (160, 252), (200, 250)]:
        w, h = rnd.randint(9, 17), rnd.randint(8, 14)
        (a, b), (d, e) = P([(bx, by), (bx + w, by + h)])
        clip.rect(a, b, d - a, e - b, Wh)
        clip.pat(a, b, d - a, e - b, "hatch")
        clip.frame(a, b, d - a, e - b)

    def road(pts, k):
        q = P(pts)
        w = {0: 1, 1: 3, 2: 5, 3: 7}[k]
        roads.append((q, w, k))
    roads = []
    road([(-60, 170), (30, 176), (130, 160), (240, 154), (330, 160)], 3)
    road([(132, -40), (134, 60), (130, 160), (140, 240), (128, 380)], 2)
    road([(50, 40), (54, 110), (44, 176)], 1)
    road([(54, 110), (134, 116), (240, 122)], 1)
    road([(134, 60), (50, 46), (-40, 60)], 1)
    road([(138, 204), (240, 200), (320, 214)], 1)
    road([(140, 240), (226, 236), (320, 260)], 1)
    road([(88, 170), (92, 210), (138, 232)], 1)
    road([(192, 156), (194, 236)], 1)
    road([(134, 60), (200, 74), (262, 52), (330, 70)], 0)
    road([(200, 74), (214, 112), (210, 156)], 0)
    for q, w, k in roads:
        if k:
            clip.line(q, w + 2, B)
    for q, w, k in roads:
        if k:
            clip.line(q, w, Wh)
        else:
            for a in range(0, 1):
                n = 0
                for (xa, ya), (xb, yb) in zip(q, q[1:]):
                    L = max(abs(xb - xa), abs(yb - ya))
                    for s in range(L):
                        if (n // 3) % 2 == 0:
                            clip.rect(xa + (xb - xa) * s // L, ya + (yb - ya) * s // L, 2, 2)
                        n += 1
    q = [r for r in roads if r[2] == 3][0][0]
    clip.line(q, 1, B)
    if labels:
        def lab(x, y, s, f="small"):
            (x, y), = P([(x, y)])
            w = F[f].width(s)
            for dx in (-1, 0, 1):
                for dy in (-1, 0, 1):
                    clip.text(x - w // 2 + dx, y + dy, s, f, Wh)
            clip.text(x - w // 2, y, s, f)
        lab(24, 222, "Lake")
        lab(22, 235, "Orrin")
        lab(178, 40, "Hallow Wood", "smallb")
        lab(82, 74, "Ferrow", "uib")
        lab(196, 162, "Station Road")
        lab(190, 226, "Mill Lane")
    c.im.paste(clip.im.crop((0, y0, W, y1)), (0, y0))


def me(c, x, y, heading=None):
    if heading is not None:
        a = math.radians(heading)
        for k, col in ((24, Wh), (21, B)):
            g = k * .52
            q = [(x + k * math.sin(a), y - k * math.cos(a)), (x + g * math.sin(a + 1), y - g * math.cos(a + 1)), (x + g * math.sin(a - 1), y - g * math.cos(a - 1))]
            c.d.polygon(q, fill=col)
    c.d.ellipse((x - 9, y - 9, x + 9, y + 9), fill=Wh, outline=B)
    c.d.ellipse((x - 6, y - 6, x + 6, y + 6), fill=B)


def attribution(c):
    s = "© OpenStreetMap contributors"
    w = F["small"].width(s) + 8
    c.rect(W - w, BOT - 13, w, 13, Wh)
    c.text(W - 4, BOT - 10, s, "small", align="r")


def scale(c, x=8, y=BOT - 24, s="200 m", w=52):
    c.rect(x - 3, y - 12, w + 8, 17, Wh)
    c.text(x, y - 9, s, "small")
    c.rect(x, y + 2, w, 2)
    c.rect(x, y - 1, 1, 4)
    c.rect(x + w - 1, y - 1, 1, 4)


def pin(c, x, y, name):
    c.icon(act("pin"), x - 8, y - 16)
    w = F["smallb"].width(name) + 6
    c.frame(x - w // 2, y + 1, w, 13, 1, r=3, fill=Wh)
    c.text(x, y + 4, name, "smallb", align="c")


@screen("40-map", "Map. Drag pans at 30 fps from ready-made 1-bit tiles; plus and minus on the O and I keys zoom. Attribution is always visible.", NAV)
def map_(c):
    town(c)
    ui.title(c, "Maps", ui.WITH_GPS)
    me(c, 128, 168, 40)
    for x, y, n in ((186, 104, "Sam"), (60, 142, "Priya")):
        pin(c, x, y, n)
    for i, s in enumerate(("add", "remove")):
        ui.button(c, 206, TOP + 8 + i * 32, 28, None, s, h=28)
    scale(c)
    attribution(c)
    ui.bar(c, "icon:locate", "icon:find", "icon:layers", right=("icon:record|Track",))


@screen("41-map-download", "Save an area. The size, and the source's own permission for offline use, are stated before anything is fetched.", NAV)
def map_dl(c, sub="17 × 10 km, with paths", size="8.4 MB", free="card: 21 GB free", name="Ferrow and the lake"):
    town(c, z=.7)
    ui.title(c, "Save area", back=True)
    x, y, w, h = 34, 42, 172, 104
    for (a, b, d, e) in ((0, TOP, W, y - TOP), (0, y + h, W, 40), (0, y, x, h), (x + w, y, W - x - w, h)):
        for j in range(b, b + e):
            for i in range(a, a + d):
                if (i + j) % 2:
                    c.im.putpixel((i, j), Wh)
    c.frame(x, y, w, h, 2)
    for i, j in ((x, y), (x + w, y), (x, y + h), (x + w, y + h)):
        c.rect(i - 4, j - 4, 9, 9)
        c.rect(i - 2, j - 2, 5, 5, Wh)
    c.rect(0, 162, W, BOT - 162, Wh)
    c.rect(0, 162, W, 2)
    c.text(8, 172, name, "uib")
    c.text(8, 189, sub, "small")
    c.text(232, 172, size, "uib", align="r")
    c.text(232, 189, free, "small", align="r")
    c.dots(8, 204, 224)
    c.text(8, 213, "Detail", "ui")
    ui.slider(c, 70, 210, 162, .75)
    c.dots(8, 232, 224)
    c.text(8, 241, "From", "ui")
    ui.popup(c, 70, 241, "Home map server")
    c.text(81, 257, "Offline copies allowed", "small")
    c.dots(8, 270, 224)
    c.text(8, 274, "Data © OpenStreetMap contributors, ODbL", "small")
    ui.bar(c, ("icon:download|Save", {"default": True, "w": 78}), "Cancel", right=("Areas",))


@screen("41b-map-server", "The owner's own server for maps; none is built in. It is asked only after this, and the line below the field says how it answers.", NAV)
def map_server(c):
    ui.title(c, "Map server", back=True)
    ui.field(c, 8, 34, 224, "http://192.168.1.20:8000/", focus=True, h=26)
    c.text(8, 70, "1 map file", "smallb")
    c.dots(8, 88, 224)
    y = c.para(8, 98, "The address of a list of map files on a server of your own. On a computer in this network, “cargo xtask maps serve” offers a folder. HandOS has no server of its own.", 224, "small", 13)
    c.para(8, y + 9, "tile.openstreetmap.org does not allow offline copies, so it cannot be used here.", 224, "small", 13)
    ui.bar(c, ("Done", {"default": True}), "Cancel")


@screen("41c-map-large", "A large area. Where the lines would touch, the free room goes without its “card:” first, and then the area without its detail: the slider below shows that too.", NAV)
def map_large(c):
    map_dl(c, "4156 × 2587 km, with paths", "about 96 GB", "126 GB free", "Lake region")


@screen("42-gps", "Satellites. For when a fix is slow: shows what is heard, so “go outside” is a fact and not a guess.", NAV)
def gps(c):
    ui.title(c, "GPS", ui.WITH_GPS, back=True)
    cx, cy, r = 74, 104, 62
    for k in (62, 41, 20):
        c.d.ellipse((cx - k, cy - k, cx + k, cy + k), outline=B)
    c.dots(cx - r, cy, 2 * r)
    c.dots_v(cx, cy - r, 2 * r)
    for a, s in ((0, "N"), (90, "E"), (180, "S"), (270, "W")):
        x, y = cx + (r) * math.sin(math.radians(a)), cy - (r) * math.cos(math.radians(a))
        c.rect(round(x) - 5, round(y) - 5, 11, 11, Wh)
        c.text(round(x) + 1, round(y) - 3, s, "smallb", align="c")
    for a, e, u in ((20, 32, 1), (75, 61, 1), (130, 15, 1), (200, 46, 1), (290, 35, 1), (45, 10, 1), (250, 7, 0), (330, 9, 0), (160, 6, 0)):
        far = (90 - e) * 62 / 90
        x, y = cx + round(far * math.sin(math.radians(a))), cy - round(far * math.cos(math.radians(a)))
        c.d.ellipse((x - 5, y - 5, x + 5, y + 5), fill=B if u else Wh, outline=B)
    for i, (a, b) in enumerate((("Fix", "3D, 6 used"), ("Accuracy", "4 m"), ("Height", "212 m"), ("Speed", "4.1 km/h"), ("Course", "38° NE"))):
        c.text(150, 34 + i * 28, a, "smallb")
        c.text(150, 46 + i * 28, b)
    c.rect(0, 178, W, 1)
    sats = [(5, 42), (12, 38), (15, 31), (18, 35), (24, 40), (29, 28), (68, 22), (71, 18), (75, 12)]
    for i, (n, s) in enumerate(sats):
        x = 14 + i * 24
        h = s
        (c.rect if s >= 25 else lambda *q: c.pat(*q, "p50"))(x, 240 - h, 14, h)
        c.text(x + 7, 244, str(n), "small", align="c")
    c.text(8, 184, "Signal, dB-Hz", "smallb")
    c.rect(8, 240, 224, 1)
    c.text(8, 264, "51.00412, -0.99127", "term")
    c.text(232, 266, "from sky, 38 s", "small", align="r")
    ui.bar(c, "Copy", "Send", right=("Restart",))


@screen("43-track", "Recording a track. Large numbers for walking pace; the track is written to the card every ten seconds.", NAV)
def track(c):
    town(c, y1=170, oy=-46)
    ui.title(c, "Track", ("message", "track", "gps", "mesh", "wifi"), back=True)
    c.line([(36, 160), (52, 132), (88, 124), (124, 114), (130, 96), (131, 78)], 5, Wh)
    c.line([(36, 160), (52, 132), (88, 124), (124, 114), (130, 96), (131, 78)], 3)
    me(c, 131, 76, 5)
    track_numbers(c, "Speed", "4.1")
    ui.bar(c, ("icon:pause|Pause", {}), "icon:pin|Mark", right=("Finish",))


def track_numbers(c, word, fast):
    c.rect(0, 168, W, BOT - 168, Wh)
    c.rect(0, 168, W, 2)
    c.rect(120, 170, 1, 116)
    c.rect(0, 228, W, 1)
    for i, (a, b, u) in enumerate((("Distance", "3.42", "km"), ("Time", "0:52", "h"), (word, fast, "km/h"), ("Climb", "148", "m"))):
        x, y = (i % 2) * 121 + 10, 176 + (i // 2) * 58
        c.text(x, y, a, "smallb")
        e = c.text(x, y + 18, b, "num24")
        c.text(e + 4, y + 29, u, "small")


# -- Terminal ------------------------------------------------------------------
CONSOLE = ["pi@attic:~$ uptime", " 10:41:07 up 12 days, 3:18, 1 user,", "  load average: 0.08, 0.05, 0.01", "pi@attic:~$ ls -l logs", "total 48",
           "-rw-r--r-- 1 pi pi 18231 Dec 24 mesh.lo", "g", "-rw-r--r-- 1 pi pi  9042 Dec 23 wx.csv", "pi@attic:~$ tail -4 logs/wx.csv", "10:10,1.8,71,1013.2", "10:20,1.9,70,1013.2",
           "10:30,2.0,70,1013.1", "10:40,2.0,69,1013.1", "pi@attic:~$ git -C site status -sb", "## main...origin/main", " M map/style.toml", "?? notes/ridge.md", "pi@attic:~$ "]


@screen("50-terminal", "Terminal. 40 columns by 21 rows at 6 x 12; the strip holds the keys a shell needs and the keyboard lacks.", TOOL)
def terminal(c):
    ui.title(c, "pi@attic")
    y = TOP + 3
    for i, s in enumerate(CONSOLE):
        c.text(0, y + i * 12, s[:40], "term")
    x = len(CONSOLE[-1]) * 6
    c.rect(x, y + 17 * 12, 6, 12)
    ui.key_strip(c)


@screen("50b-terminal-menu", "The menu of the terminal. Two connections can be open, here a shell and the files of another host: S goes to the other one.", TOOL)
def terminal_menu(c):
    terminal(c)
    ui.menu(c, [[("On its side", "W"), ("Columns…", "K"), ("Copy", "C"), ("Paste", "V")],
                [("To files of build", "S"), ("Snippets", "P"), ("Hosts", "H"), ("Disconnect", "D")]], sel=0)


@screen("50c-snippets", "Lines that are typed often. One goes into the terminal as if it was typed; Enter is up to the person.", TOOL)
def snippets(c):
    ui.title(c, "Snippets", back=True)
    for i, s in enumerate(("tmux new -A -s main", "df -h", "tail -f logs/mesh.log", "sudo systemctl restart wx")):
        ui.row(c, TOP + i * ROW, s, sel=i == 0)
    c.text(8, BOT - ROW // 2 + 5, "It is typed, and Enter is up to you.", "small")
    ui.bar(c, "Insert", "New", "icon:menu")


@screen("51-terminal-wide", "Terminal on its side: 80 columns by 24 rows in a 4 x 8 face, for what will not wrap. Drawn here with 5 x 8 at 64 columns; the face of the device is in crates/hand-term/fonts.", TOOL)
def terminal_wide(c):
    d = Canvas(H, W)
    d.rect(0, 0, H, 14)
    d.text(4, 3, "pi@attic: htop", "smallb", Wh)
    d.text(H - 4, 3, "64 x 27   10:41", "small", Wh, "r")
    rows = ["  CPU[||||||||                 21.4%]  Tasks: 48, 91 thr; 1 run", "  Mem[|||||||||||||||     312M/924M]  Load average: 0.08 0.05", "  Swp[|                    2M/100M]  Uptime: 12 days, 03:18:44", "",
            "  PID USER   PRI  NI  VIRT   RES S CPU% MEM%   TIME+  Command", " 1893 pi      20   0 41200 18024 S  6.0  1.9  1:04.12 meshlog", "  612 root    20   0 14220  6100 S  2.0  0.6  9:41.80 wpa_suppl",
            " 2207 pi      20   0  8120  3204 R  1.3  0.3  0:00.41 htop", "  701 root    20   0 28110  9020 S  0.7  1.0  4:12.03 python3 w", "  398 root    20   0 18330  7224 S  0.0  0.8  0:21.55 systemd-j", "  645 avahi   20   0  6110  2901 S  0.0  0.3  0:58.17 avahi-dae",
            "  731 root    20   0 12004  5510 S  0.0  0.6  0:01.92 sshd", " 2188 pi      20   0 12330  4412 S  0.0  0.5  0:00.08 sshd: pi@", "    1 root    20   0 33020  8100 S  0.0  0.9  0:14.36 init"]
    for i, s in enumerate(rows):
        yy = 18 + i * 10
        if i == 4:
            d.rect(0, yy - 1, H, 10)
        d.text(0, yy, s[:64], "term5", Wh if i == 4 else B)
        if i == 5:
            d.invert(0, yy - 1, H, 10)
    x = 0
    for n, s in zip("1 2 3 4 5 6 7 8 9".split(), "Help Setup Search Filter Tree Sort Nice- Nice+ Kill".split()):
        x = d.text(x, 228, "F" + n, "term5")
        ww = len(s) * 5
        d.rect(x, 226, ww, 12)
        x = d.text(x, 228, s, "term5", Wh)
    c.im = d.im.rotate(90, expand=True)


@screen("52-ssh-hosts", "Saved hosts. A tick means the host key is known; keys live in the vault and never leave it.", TOOL)
def hosts(c, sel=0):
    ui.title(c, "Hosts")
    rows = [("attic", "pi@192.168.4.10 · key “handos”", "check"), ("build", "me@build.example.org:2222", "check"), ("nas", "admin@192.168.4.2 · password", "check"),
            ("ridge-gw", "root@10.8.0.5 · via attic", "alert"), ("USB serial", "115200 8N1", None), ("This device", "HandOS shell", None)]
    for i, (a, b, ic) in enumerate(rows):
        y = TOP + i * ROW
        ui.row(c, y, a, b, sel=i == sel, bold=True)
        if ic:
            c.icon(act(ic), 216, y + 9, Wh if i == sel else B)
    ui.bar(c, "Connect", "New", right=("Keys",))


@screen("52b-host", "How to reach a host. Beside the port, the host that leads to it if it is not reached directly. The last row names how the last connection agreed on its keys, and whether that protects against quantum computers.", TOOL)
def host(c, telnet=False):
    ui.title(c, "Edit host", back=True)
    texts = ("switch", "10.0.0.2", "", None) if telnet else ("build", "build.example.org", "2222", "me", None, "")
    labels = ("Name", "Address", "Port", "User", "Log in by", "Command")
    shown = [(i, t) for i, t in enumerate(labels) if not (telnet and t in ("User", "Command"))]
    for (i, label), text in zip(shown, texts):
        y = TOP + 6 + i * 32
        c.text(8, y + 9, label, "smallb")
        if text is None:
            ui.popup(c, 78, y + 9, "Telnet, unprotected" if telnet else "Password")
        else:
            ui.field(c, 74, y, 60 if label == "Port" else 158, text, i == 0, 26, ph="23" if telnet else "The usual shell")
        if label == "Port":
            ui.popup(c, 145, y + 9, "Via: none")
    if telnet:
        c.para(8, TOP + 166, "Everybody on the way can read and change all of it, passwords too. Only for old equipment close by.", 224, "small", lead=13)
    else:
        c.para(8, TOP + 198, "The password is asked for each time, also if the host does not take the key.", 224, "small", lead=13)
        ui.row(c, BOT - ROW, "Warn if not quantum-safe", "Last: not safe · curve25519-sha256", toggle=True, rule=False)
    ui.bar(c, "Done", "icon:trash")


@screen("52c-telnet", "The same page for old equipment that knows no SSH. User and command go away, as the host asks for what it wants, and the page says what Telnet does not protect.", TOOL)
def telnet_host(c):
    host(c, telnet=True)


@screen("53-host-key", "First contact with a host. The key is shown in full; a changed key gets a stronger warning and no default button.", TOOL)
def hostkey(c):
    hosts(c, 3)
    x, y, w = ui.dialog(c, "New host", "First time connecting to ridge-gw. Compare its key:", [("Cancel", {"default": True}), ("Trust", {})], extra=62)
    for i, s in enumerate(("ED25519 SHA256:", "q7Yw2mXc0PZ5tB9dLkVh", "R1sGf8uNa3JeTi6WoQx4", "EbK")):
        c.text(x + 14, y + 6 + i * 13, s, "term")


@screen("53b-old-exchange", "The host is known, but its SSH agrees on keys in a way that a quantum computer could undo later. Asked before any password; Enter cancels. The box keeps it from being asked again for this host.", TOOL)
def old_exchange(c):
    hosts(c, 1)
    x, y, w = ui.dialog(c, "Not quantum-safe", "build needs an update. Who records this connection today may read it one day, with a quantum computer.",
                        [("Cancel", {"default": True}), ("Connect", {})], extra=ROW + 6)
    ui.row(c, y + 2, "Do not warn for this host", x0=x + 4, w=w - 8, check=False, rule=False)


FAR = [("logs", "folder", ""), ("maps", "folder", ""), ("site", "folder", ""), ("backup.tar", "file", "48 MB"), ("latest.log", "forward", ""), ("north-coast.hmap", "file", "21 MB"), ("notes.txt", "file", "2 kB")]


def far(c, sel, left="Download"):
    ui.title(c, "pi@attic")
    c.text(8, TOP + 8, "/home/pi", "smallb")
    c.text(232, TOP + 8, f"{len(FAR)} items", "small", align="r")
    c.rect(0, TOP + 23, W, 1)
    for i, (a, ic, s) in enumerate(FAR):
        ui.row(c, TOP + 24 + i * 30, a, icon=ic, value=s or None, chev=ic == "folder", h=30, sel=i == sel)
    ui.bar(c, left, "icon:menu")


@screen("54-host-files", "The files of a host, over the same SSH. As in Files, one folder at a time; the arrow marks a link.", TOOL)
def host_files(c):
    far(c, 3)


@screen("54b-host-download", "A file on its way to the card. It is not in Downloads before all of it is there. Stop keeps what has come: the same file again goes on from there.", TOOL)
def host_download(c):
    far(c, 3, "Stop")
    carried(c, "Downloading", "backup.tar", "43 %")
    c.rect(0, BOT - 23, 240 * 208 // 483, 3)


@screen("54c-host-upload", "What was picked up with Copy in Files can be put down on the host.", TOOL)
def host_upload(c):
    far(c, 0, "Put here")
    carried(c, "To copy:", "ferrow.hmap")


@screen("54d-host-replace", "The host has a file of that name. Nothing is replaced without this question.", TOOL)
def host_replace(c):
    far(c, 0, "Open")
    ui.dialog(c, "Replace the file?", "The host has “notes.txt” already. The old one goes for good.", [("Cancel", {"default": True}), ("Replace", {})])


# -- Reticulum -----------------------------------------------------------------
def post(c, state, on, server, address, said, by_itself, focus):
    ui.title(c, "Reticulum", back=True)
    ui.row(c, TOP, "Connect over Wi-Fi", state, bold=True, toggle=on)
    y = TOP + ROW + 5
    c.text(8, y + 9, "Server", "smallb")
    ui.field(c, 56, y, 112, server, focus, 26, ph="Host name")
    ui.field(c, 172, y, 60, "", False, 26, ph="4242")
    c.text(8, y + 40, "Name", "smallb")
    ui.field(c, 56, y + 31, 176, "Heron", False, 26)
    c.dots(8, y + 64, 224)
    c.text(8, y + 72, "Your address", "smallb")
    if address:
        c.text(232, y + 72, said, "small", align="r")
        for i, half in enumerate(address):
            c.text(8, y + 87 + 15 * i, half, "uib")
    else:
        c.para(8, y + 86, "Others need it to write to you. Its key stays on this device.", 130, "small", lead=12)
        ui.button(c, 146, y + 86, 86, "Make one")
    y += 124
    c.dots(8, y - 1, 224)
    ui.row(c, y, "Announce by itself", "At each connection", toggle=by_itself)
    ui.row(c, y + ROW, "Messages of strangers", "Of people you never wrote to", toggle=True, rule=False)


@screen("36-reticulum", "Messages by Reticulum. The owner enters a server; nothing connects before that and the switch. The address stands in fours, to be read out.", COM)
def reticulum(c):
    post(c, "Connected", True, "rns.example.org", ("9f3a 21c4 d001 0203", "0405 0607 0809 abcd"), "announced 12 min ago", True, False)
    ui.bar(c, "Announce", right=("Write to…",))


@screen("36b-no-address", "The same before anything was entered. The second line of the switch says what is missing.", COM)
def no_address(c):
    post(c, "Enter a server first", False, "", None, "", False, True)
    ui.bar(c, ("Announce", {"disabled": True}), right=("Write to…",))


@screen("36c-write-to", "Writes to somebody whose address was read out. The digits stand again in fours, to compare them.", COM)
def write_to(c):
    ui.title(c, "Write to…", back=True)
    c.text(8, 32, "Their address", "smallb")
    ui.field(c, 8, 46, 224, "9f3a21c4d00102030405", True, 26)
    c.text(232, 78, "20 of 32", "small", align="r")
    c.text(8, 78, "9f3a 21c4 d001 0203")
    c.text(8, 93, "0405")
    c.text(8, 130, "Their name", "smallb")
    ui.field(c, 8, 144, 224, "", False, 26)
    c.para(8, 180, "The name is for you. They are not told of it.", 224, "small", lead=13)
    ui.bar(c, ("Write", {"disabled": True, "default": True}))


# -- Tools ---------------------------------------------------------------------
@screen("60-calculator", "Calculator. The physical keys do the typing, so the screen keeps the tape and the functions.", TOOL)
def calc(c):
    ui.title(c, "Calculator")
    for i, (a, b) in enumerate((("299792458 / 868E3", "345.38"), ("ANS / 4", "86.35"), ("ANS × 0.97", "83.76"))):
        c.text(8, TOP + 9 + i * 18, a, "small")
        c.text(232, TOP + 8 + i * 18, b, "ui", align="r")
    c.dots(8, 88, 224)
    c.text(8, 96, "deg", "small")
    c.text(232, 98, "83.76", "num48", align="r")
    c.rect(0, 146, W, 2)
    k = ["sin", "cos", "tan", "x²", "√", "ln", "log", "eˣ", ".", "π", "(", ")", "AC", "÷", "×", "7", "8", "9", "−", "M+", "4", "5", "6", "+", "MR", "1", "2", "3", "=", "0"]
    for i, s in enumerate(k):
        x, y = 4 + (i % 5) * 47, 151 + (i // 5) * 22 + (0 if i < 10 else 1)
        c.frame(x, y, 44, 20, 1, r=3, fill=B if s == "=" else Wh)
        c.text(x + 22, y + 6, s, "uib" if s.isdigit() else "ui", Wh if s == "=" else B, "c")
    ui.bar(c, "Copy", "Clear tape", right=("pop:Standard",))


HEX = ["A", "B", "C", "D", "E", "F", "&", "|", "^", "~", "(", ")", "<<", ">>", "AC", "7", "8", "9", "÷", "×", "4", "5", "6", "−", "+", "1", "2", "3", "0", "="]


@screen("60b-calculator-hex", "Whole numbers in four bases at once. A tap on a base is where typing goes on; the line shows its value before it is finished.", TOOL)
def calc_hex(c):
    ui.title(c, "Calculator")
    v = 0x3F8C0080
    for (y, a, b) in ((24, "HEX", f"{v:X}"), (44, "DEC", str(v)), (64, "OCT", f"{v:o}"), (84, "BIN", None)):
        on = a == "HEX"
        if on:
            c.rect(4, y + 2, 28, 15)
        c.text(18, y + 5, a, "smallb", Wh if on else B, "c")
        if b:
            c.text(232, y + 5, b, "uib" if on else "ui", align="r")
    for i, bit in enumerate(reversed(f"{v:b}")):
        c.text(226 - i * 6 - i // 4 * 2, 89, bit, "small")
    c.dots(8, 114, 224)
    c.text(8, 128, "Signed", "small")
    c.text(232, 122, "3F8C0000 | 1<<7", "head", align="r")
    c.rect(0, 146, W, 2)
    for i, s in enumerate(HEX):
        x, y = 4 + (i % 5) * 47, 151 + (i // 5) * 22 + (0 if i < 10 else 1)
        c.frame(x, y, 44, 20, 1, r=3, fill=B if s == "=" else Wh)
        c.text(x + 22, y + 6, s, "uib" if len(s) == 1 and s in "0123456789ABCDEF" else "ui", Wh if s == "=" else B, "c")
    ui.bar(c, "Copy", right=("pop:32 bits", "pop:Hex"))


@screen("60c-calculator-units", "One value in every unit of its kind. The black row is the one that is typed in.", TOOL)
def calc_units(c):
    ui.title(c, "Calculator")
    c.icon(act("back"), 8, 30)
    c.icon(act("forward"), 216, 30)
    c.text(120, 33, "Length", "uib", align="c")
    x = 232 - F["uib"].width("km")
    c.text(232, 54, "km", "uib", align="r")
    c.text(x - 6, 50, "42.195", "head", align="r")
    c.rect(0, 76, W, 2)
    rows = (("m", "42195"), ("km", "42.195"), ("cm", "4219500"), ("mm", "42195000"), ("in", "1661220.472"), ("ft", "138435.0394"), ("yd", "46145.01312"), ("mi", "26.21875746"), ("nmi", "22.78347732"))
    for i, (a, b) in enumerate(rows):
        y, on = 78 + i * 22, i == 1
        if on:
            c.rect(0, y, W, 22)
        c.text(8, y + 6, a, "uib" if on else "ui", Wh if on else B)
        c.text(232, y + 6, b, "uib" if on else "ui", Wh if on else B, "r")
        if not on:
            c.dots(8, y + 21, 224)
    ui.bar(c, "Copy", right=("pop:Units",))


@screen("61-clock", "Clock. Alarms, timer, stopwatch and world time behind four tabs.", TOOL)
def clock(c, sel=None):
    ui.title(c, "Clock")
    ui.tabs(c, TOP, ("World", "Alarm", "Timer", "Watch"), 0)
    c.text(120, 62, "10:41", "num72", align="c")
    c.text(120, 134, "Thursday 24 December · from GPS", "small", align="c")
    for i, (a, b, t) in enumerate((("Oslo", "+1 h", "11:41"), ("New York", "−5 h", "05:41"), ("Tokyo", "+9 h", "19:41"), ("Auckland", "+13 h", "23:41"))):
        y, ink = 152 + i * ROW, Wh if i == sel else B
        if i == sel:
            c.rect(0, y, W, ROW)
        else:
            c.dots(8, y, 224)
        c.text(8, y + 13, a, c=ink)
        c.text(110, y + 14, b, "small", ink, "c")
        c.text(232, y + 8, t, "num24", ink, "r")
    ui.bar(c, "Add", right=("pop:24 h",))


@screen("62-files", "Files. Card and internal store side by side; opening a file picks the right app.", TOOL)
def files(c):
    folder(c)
    ui.bar(c, "Open", "icon:menu", right=("pop:Card",))


MAPS = [("areas", "folder", ""), ("tracks", "folder", ""), ("ferrow.hmap", "file", "8.4 MB"), ("north-coast.hmap", "file", "61 MB"), ("ridge walk.gpx", "file", "212 kB"), ("places.csv", "file", "4 kB"), ("style.toml", "file", "2 kB")]
ROOT = [("Books", "folder", ""), ("Maps", "folder", ""), ("Music", "folder", ""), ("Pictures", "folder", ""), ("readme.txt", "file", "512 B")]


def folder(c, path="Card / Maps", rows=MAPS, sel=2):
    ui.title(c, "Files")
    c.text(8, TOP + 8, path, "smallb")
    c.text(232, TOP + 8, f"{len(rows)} items", "small", align="r")
    c.rect(0, TOP + 23, W, 1)
    for i, (a, ic, s) in enumerate(rows):
        ui.row(c, TOP + 24 + i * 30, a, icon=ic, value=s or None, chev=ic == "folder", h=30, sel=i == sel)


def carried(c, what, name, done=None):
    y = BOT - 23
    c.rect(0, y, W, 23, Wh)
    c.rect(0, y, W, 1)
    x = c.text(8, y + 8, what, "small") + 5
    c.text(x, y + 8, name, "smallb")
    if done:
        c.text(232, y + 8, done, "small", align="r")


@screen("62b-files-move", "What was picked up waits at the foot of the list until it is put down in another folder.", TOOL)
def files_move(c):
    folder(c, "Card", ROOT, 0)
    carried(c, "To move:", "ferrow.hmap")
    ui.bar(c, "Put here", "icon:menu", right=("pop:Card",))


@screen("62c-files-copying", "A long copy goes on while one does other things, also in other apps. Stop leaves nothing half done.", TOOL)
def files_copying(c):
    folder(c, "Card", ROOT, 0)
    carried(c, "Copying", "north-coast.hmap", "24 MB")
    ui.bar(c, "Stop", "icon:menu", right=("pop:Card",))


@screen("62d-files-rename", "A new name. The caret stands before the ending, which mostly stays.", TOOL)
def files_rename(c):
    folder(c)
    ui.bar(c, "Open", "icon:menu", right=("pop:Card",))
    x, y, w = ui.dialog(c, "Rename", "", [("Cancel", {}), ("Done", {"default": True})], extra=30)
    ui.field(c, x + 12, y - 2, w - 24, "ferrow north.hmap", True, 26, caret="ferrow north")


@screen("62e-files-full", "On a full card the trash has no room for the note that it keeps with each thing. So nothing was deleted, and the owner may do it for good.", TOOL)
def files_full(c):
    folder(c)
    ui.bar(c, "Open", "icon:menu", right=("pop:Card",))
    ui.dialog(c, "The card is full", "“ferrow.hmap” does not fit into the trash. Delete it for good? It cannot be brought back.",
              [("Cancel", {"default": True}), ("Delete", {})], "alert")


@screen("62f-files-open-with", "Open with. The app that the name stands for, if there is one, and any file as text. An unknown file asks this by itself.", TOOL)
def files_open_with(c):
    folder(c, sel=4)
    ui.bar(c, "Open", "icon:menu", right=("pop:Card",))
    ui.menu(c, [[("Maps", None), ("Books, as text", None), ("Notes, as a note", None)]], sel=0, corner=True)


@screen("62g-files-not-copied", "What failed, with which file, and why. In another app the same comes as a line above the bar.", TOOL)
def files_not_copied(c):
    folder(c)
    ui.bar(c, "Open", "icon:menu", right=("pop:Card",))
    ui.dialog(c, "Not copied", "“north-coast.hmap”: The card is full.", [("OK", {"default": True})], "alert")


def exchange(c, title, head, small, rows=()):
    ui.title(c, title, back=True)
    c.text(8, 32, head, "head")
    c.text(8, 54, small, "small")
    c.rect(0, 84, W, 1)
    y = 94
    for name, n in rows:
        c.text(8, y, name, "ui")
        c.text(232, y, str(n), "uib", align="r")
        y += 20
    return y


TAKEN_IN = [("New", 196), ("Newer in the file", 4), ("Here already", 12), ("Newer here, stays so", 1), ("Left out", 2)]
CUT = "Of some of them a part is left out, as it is too long or unknown here."


@screen("62h-import", "A calendar, contacts or tasks from the card. The whole file is read first, and compared with what is there; until the owner agrees nothing is stored.", TOOL)
def taking_in(c):
    y = exchange(c, "Import", "Work calendar.ics", "212 events, 3 tasks", TAKEN_IN)
    y = c.para(8, y + 6, "Nothing of yours is deleted.", 224, "small", 13)
    c.para(8, y + 4, CUT, 224, "small", 13)
    ui.bar(c, ("Import", {"default": True}))


@screen("62i-imported", "What became of it. The same file once more would bring nothing.", TOOL)
def taken_in(c):
    y = exchange(c, "Import", "Everything is stored", "212 events, 3 tasks", TAKEN_IN)
    c.para(8, y + 10, CUT, 224, "small", 13)
    ui.bar(c, ("Done", {"default": True}))


@screen("62j-export", "From the menus of calendar, contacts, tasks and notes. Private ones never go into a file that anybody can read.", TOOL)
def handing_out(c):
    exchange(c, "Export", "Calendar", "212 events")
    y = c.para(8, 94, "One .ics file in the folder HandOS/Export of the card. The calendars of phones and computers open it.", 224, "ui", 16)
    y = c.para(8, y + 8, "Whoever has the card can read it.", 224, "ui", 16)
    c.para(8, y + 8, "3 private ones are not in it.", 224, "ui", 16)
    ui.bar(c, ("Export", {"default": True}))


@screen("62k-exported", "Where it is. Nothing that lay there is replaced: a second one of a day gets a number.", TOOL)
def handed_out(c):
    exchange(c, "Export", "It is on the card", "212 events")
    c.para(8, 94, "HandOS/Export/Calendar 2026-12-24.ics", 224, "ui", 16)
    ui.bar(c, ("Done", {"default": True}))


@screen("63-vault", "Vault. Passwords, SSH keys and one-time codes behind the PIN. The bar runs down with the code.", TOOL)
def vault(c):
    ui.title(c, "Vault")
    ui.tabs(c, TOP, ("Codes", "Logins", "Keys"), 0)
    for i, (a, b, k, f) in enumerate((("Forge", "me@example.org", "408 278", .7), ("Mail", "me@example.org", "775 825", .7), ("Bank", "Card reader", "228 460", .7), ("Attic", "root", "330 510", .7))):
        y = TOP + 32 + i * 58
        c.text(8, y + 6, a, "uib")
        c.text(8, y + 24, b, "small")
        c.text(232, y + 7, k, "num24", align="r")
        ui.progress(c, 140, y + 36, 92, f, 6)
        c.dots(8, y + 52, 224)
    ui.bar(c, "Copy", "New", right=("icon:lock|Lock",))


# -- Media ---------------------------------------------------------------------
@screen("70-music", "Now playing (audio model). The progress line moves once a second: enough to see, cheap to draw.", MED)
def music(c):
    ui.title(c, "Music")
    c.frame(60, 34, 120, 120, 2)
    for r in range(56, 0, -7):
        c.d.ellipse((120 - r, 94 - r, 120 + r, 94 + r), fill=B if (r // 7) % 2 == 0 else Wh)
    c.text(120, 166, "Slow Weather", "head", align="c", w=None)
    c.text(120, 188, "The Paper Lanterns", "ui", align="c")
    c.text(120, 205, "Lowlands · 3 of 11 · FLAC", "small", align="c")
    ui.progress(c, 8, 224, 224, .37)
    c.text(8, 237, "1:34", "small")
    c.text(232, 237, "−2:41", "small", align="r")
    for i, s in enumerate(("prev", "pause", "next")):
        ui.button(c, 38 + i * 56, 250, 52, None, s, on=s == "pause", h=30)
    ui.bar(c, "Library", "Queue", right=("icon:repeat",))


@screen("71-recorder", "Recorder. A steady level meter, elapsed time and what is left on the card.", MED)
def recorder(c):
    ui.title(c, "Recorder", ("message", "record", "mesh", "wifi"))
    c.text(120, 44, "04:18", "num72", align="c")
    c.text(120, 116, "Hut meeting 24 Dec · FLAC 16 kHz", "small", align="c")
    for i, h in enumerate(story.LEVELS):
        c.rect(8 + i * 4, 166 - h // 2, 2, h)
    c.dots(8, 166, 224)
    c.text(8, 200, "Left on card: 12 days", "small")
    for i, (t, s) in enumerate((("02:10", "Gas bottle is new"), ("03:44", "Key is with the warden"))):
        c.dots(8, 214 + i * 24, 224)
        c.icon(act("star"), 8, 218 + i * 24)
        c.text(30, 222 + i * 24, t, "smallb")
        c.text(72, 222 + i * 24, s)
    ui.bar(c, ("icon:stop|Stop", {"on": True}), "icon:pause", right=("icon:star|Mark",))


TIDE_TABLE = "Nobody in Orrin owned a clock that agreed with another, so the town kept time by the ferry. When its bell came over the water the bakers opened and the school shut, and if there was fog, the day simply waited. Ida had the only tide table. She had ruled it herself, in pencil, on the back of a chart of some other sea."


@screen("72-reader", "Reader. A page is a page: no scrolling. Space turns it; the panel then settles to full black.", MED)
def reader(c):
    ui.title(c, "The Glass Ferry")
    c.text(120, TOP + 14, "4", "readb", align="c")
    c.text(120, TOP + 36, "The Tide Table", "readb", align="c")
    c.para(12, TOP + 64, TIDE_TABLE, 216, "read", 19, maxl=10)
    c.rect(0, BOT, W, 1)
    ui.progress(c, 8, BOT + 9, 224, .31, 6)
    c.text(8, BOT + 21, "Page 62 of 201", "small")
    c.text(232, BOT + 21, "12 min left in chapter", "small", align="r")


@screen("72c-find-in-book", "Finding in the open book, from this page on. It goes through the whole text on the card; the page turns to what it finds.", MED)
def book_find(c):
    reader(c)
    lines = wrap(TIDE_TABLE, "read", 216)
    row = next(i for i, ln in enumerate(lines) if "the ferry" in ln)
    x, y = 12 + F["read"].width(lines[row].split("the ferry")[0]), TOP + 64 + row * 19
    w = F["read"].width("the ferry")
    c.rect(x - 1, y - 3, w + 2, 19)
    c.text(x, y, "the ferry", "read", Wh)
    find_line(c, "the ferry")


@screen("73-pictures", "Pictures, the only place that uses the panel's four grey levels. Shown with the driver's exact mode after the page has settled. The bin deletes the picture, and the next one takes its place.", MED)
def pictures(c, zoom=1):
    from PIL import Image
    w, h = W, 236
    im = Image.new("L", (w, h))
    p = im.load()
    r = random.Random(5)
    ridge = [118 + 26 * math.sin(x / 31) + 12 * math.sin(x / 11 + 1) for x in range(w)]
    ridge2 = [160 + 16 * math.sin(x / 40 + 2) + 6 * math.sin(x / 9) for x in range(w)]
    for sy in range(h):
        for sx in range(w):
            x, y = (w - w // zoom) // 2 + sx // zoom, (h - h // zoom) // 2 + sy // zoom
            v = 250 - 60 * (1 - y / 130) if y < 130 else 220
            if (x - 178) ** 2 + (y - 48) ** 2 < 18 ** 2:
                v = 255
            if y > ridge[x]:
                v = 150 - (y - ridge[x]) * .5 + 18 * math.sin((x + y) / 7)
            if y > ridge2[x]:
                v = 70 - (y - ridge2[x]) * .4 + 12 * math.sin(x / 5)
            p[sx, sy] = max(0, min(255, int(v)))
    pal = [0, 85, 170, 255]
    e = [[float(p[x, y]) for x in range(w)] for y in range(h)]
    for y in range(h):
        for x in range(w):
            o = e[y][x]
            n = min(pal, key=lambda q: abs(q - o))
            p[x, y] = n
            d = (o - n) * .85
            for dx, dy, k in ((1, 0, 7), (-1, 1, 3), (0, 1, 5), (1, 1, 1)):
                if 0 <= x + dx < w and y + dy < h:
                    e[y + dy][x + dx] += d * k / 16
    c.gray_image(im, 0, TOP)
    ui.title(c, "ridge.jpg", back=True)
    c.rect(0, TOP + h, W, BOT - TOP - h, Wh)
    c.text(8, TOP + h + 10, "1 of 14 · 22 Dec 2026, 15:06", "small")
    if zoom > 1:
        c.text(232, TOP + h + 10, f"{zoom}.0 ×", "small", align="r")
    ui.bar(c, "icon:back", "icon:forward", "icon:trash", right=("icon:share|Send",))


@screen("73c-picture-near", "A picture twice as near, by two fingers, by O or by Enter. A finger or the arrows move it then, and the edge of the picture stops at the edge of the page. The file is read again for it, so it is as sharp as it can be.", MED)
def picture_near(c):
    pictures(c, 2)


@screen("35-channel", "A channel. Shows what protects it in plain words, and who can read it.", COM)
def channel(c):
    ui.title(c, "Ridge group", back=True)
    c.icon(ui.app_icon("mesh"), 8, 30)
    c.text(50, 33, "Ridge group", "head")
    c.text(50, 53, "MeshCore · private channel", "small")
    c.rect(0, 72, W, 1)
    c.text(8, 80, "Who can read this", "smallb")
    c.para(8, 95, "Anyone who has the channel key: 4 people you added. Repeaters pass it on but cannot read it.", 224, lead=15)
    y = 146
    for a, v in (("Key", "128-bit, made here"), ("Heard", "Today, 10:39"), ("Notify", "Vibrate")):
        c.dots(8, y, 224)
        c.text(8, y + 11, a, "smallb")
        ui.popup(c, 74, y + 11, v) if a == "Notify" else c.text(74, y + 11, v)
        y += 28
    c.dots(8, y, 224)
    ui.bar(c, "Invite", "New key…", right=("Leave",))


@screen("44-map-areas", "Saved areas. Size, age and source of each; Update fetches only what changed.", NAV)
def areas(c):
    ui.title(c, "Saved areas", back=True)
    rows = [("Ferrow and the lake", "8.4 MB · 12 Dec 2026", "check"), ("North coast", "61 MB · 3 Nov 2026", "check"), ("Ridge walk", "Downloading, 62 %", None), ("World overview", "Built in · zoom 0 to 5", "lock")]
    for i, (a, b, ic) in enumerate(rows):
        y = TOP + i * 40
        ui.row(c, y, a, b, h=40, sel=i == 0, bold=True)
        if ic:
            c.icon(act(ic), 216, y + 11, Wh if i == 0 else B)
        if i == 2:
            ui.progress(c, 142, y + 20, 88, .62)
    y = TOP + 172
    c.text(8, y, "Card", "smallb")
    ui.progress(c, 44, y, 188, 11 / 32, 9)
    c.text(8, y + 18, "Maps 69 MB · other 11 GB · free 21 GB", "small")
    c.text(8, y + 44, "Map data © OpenStreetMap contributors,", "small")
    c.text(8, y + 57, "available under the Open Database Licence", "small")
    ui.bar(c, "Update", "icon:trash", right=("New area",))


@screen("44b-map-places", "Places that the owner has kept, with the way there. They are a GPX file on the card.", NAV)
def places(c):
    ui.title(c, "Places", ui.WITH_GPS, back=True)
    ui.tabs(c, TOP, ("Places", "Tracks"), 0)
    rows = (("Bench with a view", "2.0 km NE"), ("Where the car is", "2.0 km W"), ("Harbour steps", "5.4 km S"))
    for i, (a, b) in enumerate(rows):
        ui.row(c, TOP + 26 + i * 36, a, b, icon="pin", h=36, sel=i == 0)
    ui.bar(c, "New", "icon:trash")


@screen("44c-map-tracks", "Finished tracks, the newest first. The line below says so until the last one is really on the card.", NAV)
def tracks(c):
    ui.title(c, "Places", back=True)
    ui.tabs(c, TOP, ("Places", "Tracks"), 1)
    rows = (("2026-12-24 10.41", "24 Dec 2026 · 182 kB"), ("2026-12-19 14.05", "19 Dec 2026 · 96 kB"), ("Ridge walk", "6 Dec 2026 · 1.2 MB"))
    for i, (a, b) in enumerate(rows):
        ui.row(c, TOP + 26 + i * 36, a, b, h=36, sel=i == 0, chev=True)
    c.rect(0, BOT - 20, W, 1)
    c.text(8, BOT - 14, "The track is being written…", "smallb")
    ui.bar(c, "icon:trash")


@screen("44d-map-track", "A finished track with its numbers. Pauses count neither as way nor as time.", NAV)
def track_show(c):
    ui.title(c, "Track", back=True)
    way = [(66, 147), (82, 119), (118, 111), (154, 101), (160, 83), (161, 43), (173, 57)]
    c.line(way, 5, Wh)
    c.line(way, 3)
    c.rect(0, TOP, F["smallb"].width("2026-12-24 10.41") + 14, 17, Wh)
    c.text(8, TOP + 5, "2026-12-24 10.41", "smallb")
    track_numbers(c, "Average", "3.9")
    ui.bar(c, "icon:trash")


@screen("44e-map-file", "A GPX file that was opened in Files, with the places that are marked in it. Up to 16 get their names. It is deleted in Files, so nothing here does that.", NAV)
def map_file(c):
    ui.title(c, "Track", back=True)
    way = [(66, 147), (82, 119), (118, 111), (154, 101), (160, 83), (161, 43), (173, 57)]
    c.line(way, 5, Wh)
    c.line(way, 3)
    for x, y, name in ((82, 119, "Ridge hut"), (161, 43, "Spring"), (173, 147, "Ford")):
        pin(c, x, y, name)
    c.rect(0, TOP, F["smallb"].width("ridge walk") + 14, 17, Wh)
    c.text(8, TOP + 5, "ridge walk", "smallb")
    w = F["smallb"].width("3 places") + 8
    c.rect(W - w, TOP, w, 17, Wh)
    c.text(W - 4, TOP + 5, "3 places", "smallb", align="r")
    track_numbers(c, "Average", "3.9")


def desk(c):
    from screens_system import launcher
    launcher(c, None, icons=("message", "usb", "mesh", "wifi"), charging=True)


def change_table(c, x, y, rows):
    """What a computer is about to do: kind, new, changed, deleted."""
    for right, head in ((102, "New"), (154, "Changed"), (204, "Deleted")):
        c.text(x + right, y + 4, head, "smallb", align="r")
    for i, (kind, *n) in enumerate(rows):
        yy = y + 18 + 14 * i
        c.text(x + 12, yy, kind)
        for right, v in zip((102, 154, 204), n):
            c.text(x + right, yy, str(v) if v else "–", align="r")
    return y + 22 + 14 * len(rows)


def warn(c, x, y, head, sub):
    c.icon(act("alert"), x + 12, y + 5)
    c.text(x + 36, y + 2, head, "uib")
    c.text(x + 36, y + 16, sub, "small")
    return y + 32


def private_too(c, x, y):
    ui.checkbox(c, x + 12, y + 10, False)
    c.text(x + 36, y + 6, "Private entries too", "uib")
    c.text(x + 36, y + 21, "If off, they stay here", "small")


NO = ("No", {"default": True})


@screen("64-sync", "Before a computer changes anything, the device says what. No has the focus, and is the answer after two minutes. Keys and touches of the first second do not count.", TOOL)
def sync(c):
    desk(c)
    x, y, _ = ui.dialog(c, "Change entries?", "“workbench”, paired 12 Dec, wants to change:", [NO, ("Change", {})], extra=92)
    y = change_table(c, x, y, (("Events", 3, 1, 0), ("Contacts", 0, 2, 0), ("Tasks", 4, 0, 1), ("Notes", 1, 1, 0)))
    c.text(x + 12, y, "9 go to the computer", "small")


@screen("64b-computers", "Computers, from Settings: who may ask for a sync, and since when. Removing one takes effect at once, also in the middle of a sync.", SETTINGS)
def computers(c):
    ui.title(c, "Computers", back=True)
    ui.row(c, TOP, "workbench", "Last sync: Wed", corner="Paired 12 Dec", sel=True)
    ui.row(c, TOP + ROW, "attic-pc", "No sync yet", corner="Paired 20 Dec")
    c.para(8, 238, "A sync begins at the computer, with handsync. This device then asks here each time.", 224, "small", 13)
    ui.bar(c, "Pair…", "icon:trash")


@screen("64c-pair", "Pairing. The code holds for one try, and only while this page is open and in front.", SETTINGS)
def pair(c):
    ui.title(c, "Pair", back=True)
    c.text(8, 34, "Run this at the computer:")
    c.text(8, 54, "handsync pair FOLDER", "term")
    c.text(8, 80, "and type this code there:")
    c.text(113, 116, "482", "num48", align="r")
    c.text(127, 116, "913", "num48")
    c.para(8, 200, "It holds for one try, and only while this page is open. Do not tell it to anybody else.", 224, "small", 13)
    ui.bar(c, "Cancel")


@screen("64d-code-used", "A try that failed uses the code up. Nobody can pair before the owner asks for another code, and Close has the focus.", SETTINGS)
def code_used(c):
    ui.title(c, "Pair", back=True)
    c.icon(act("alert"), 8, 34)
    c.text(32, 38, "The code did not fit", "uib")
    c.para(8, 64, "Somebody has tried it, or the line was cut. The code is used up. If that was you, take a new one. If not, close this page.", 224)
    ui.bar(c, ("Close", {"default": True}), "New code")


@screen("64e-connect", "A paired computer wants to sync. Private entries are asked for anew each time, and the tick is off.", TOOL)
def connect(c):
    desk(c)
    x, y, _ = ui.dialog(c, "Sync", "“workbench”, paired 12 Dec, wants to read events, contacts, tasks and notes.", [NO, ("Allow", {})], extra=40)
    private_too(c, x, y)


@screen("64f-restore", "Putting a backup back is no sync, and does not look like one.", TOOL)
def restore(c):
    desk(c)
    x, y, _ = ui.dialog(c, "Restore a backup", "“workbench”, paired 12 Dec, wants to put back a backup. What was written here since may be replaced or deleted.", [NO, ("Go on", {})], "alert", extra=40)
    private_too(c, x, y)


@screen("64g-warnings", "What the owner may regret stands on lines of its own: entries that are private no longer, and old versions for which the trash has no room.", TOOL)
def sync_warnings(c):
    desk(c)
    x, y, _ = ui.dialog(c, "Restore a backup", "“workbench”, paired 12 Dec, wants to change:", [NO, ("Restore", {})], extra=170)
    y = change_table(c, x, y, (("Events", 12, 31, 4), ("Contacts", 0, 7, 2), ("Tasks", 3, 0, 9), ("Notes", 5, 18, 1), ("Categories", 1, 0, 0)))
    y = warn(c, x, y, "Private no longer", "1 event, 2 notes")
    y = warn(c, x, y, "Old versions not kept", "The trash has no room for them")
    c.text(x + 12, y, "Nothing goes to the computer", "small")


@screen("64h-broke-off", "The cable was pulled or the device locked after some of the changes were made. The owner reads it at the next unlocking, and it stays until OK.", TOOL)
def broke_off(c):
    desk(c)
    ui.dialog(c, "Sync not finished", "“workbench” had changed some entries when it broke off. Sync again: it goes on from there. What was replaced is in the trash.", [("OK", {"default": True})], "alert")


@screen("64i-files", "A paired computer wants to copy files onto the card. The owner sees how many, how large and where to, and agrees to just that.", TOOL)
def files(c):
    desk(c)
    ui.dialog(c, "Files for the card", "“workbench”, paired 12 Dec, wants to put 12 files (48 MB) into “Music” on the card.", [NO, ("Allow", {})])


@screen("64j-receiving", "Files on their way. They come also while the device is locked; Stop ends it, and what has come whole stays.", SETTINGS)
def receiving(c):
    ui.title(c, "Computers", back=True)
    ui.row(c, TOP, "workbench", "Last sync: Wed", corner="Paired 12 Dec", sel=True)
    ui.row(c, TOP + ROW, "attic-pc", "No sync yet", corner="Paired 20 Dec")
    c.hline(0, 236, 240)
    c.text(8, 244, "Files from “workbench”", "smallb")
    c.text(232, 244, "24 MB of 48 MB", "small", align="r")
    ui.progress(c, 8, 260, 224, 24 / 48)
    ui.bar(c, "Stop", "Pair…", "icon:trash")


@screen("64k-replace", "The same with --replace: the device has counted how many files would be replaced. They go to the trash of the card.", TOOL)
def files_replace(c):
    desk(c)
    x, y, _ = ui.dialog(c, "Files for the card", "“workbench”, paired 12 Dec, wants to put 12 files (48 MB) into “Music” on the card.", [NO, ("Allow", {})], extra=32)
    warn(c, x, y, "Replaces 3 files", "What is there goes to the trash")


@screen("64l-recordings", "A paired computer wants to read files of the card. Recordings and tracks have a question of their own, with a warning. Locking the device ends it.", TOOL)
def files_out(c):
    desk(c)
    x, y, _ = ui.dialog(c, "Files from the card", "“workbench”, paired 12 Dec, wants to read 2 files (3.4 MB) in “Recordings” on the card.", [NO, ("Allow", {})], extra=32)
    warn(c, x, y, "Your recordings", "Anybody there can hear them")


@screen("74-game", "Games carry over from Orpheus: 4096, Solitaire, Blocks, Bricks and Salvo, re-laid for this screen.", MED)
def game(c):
    ui.title(c, "4096", back=True)
    board_4096(c)
    ui.bar(c, "New", "Undo", right=("Scores",))


def board_4096(c, g=((2, 4, 0, 2), (16, 8, 4, 0), (64, 32, 8, 2), (256, 128, 32, 4))):
    c.text(8, 32, "Score", "smallb")
    c.text(8, 45, "3,268", "num24")
    c.text(232, 32, "Best", "smallb", align="r")
    c.text(232, 45, "12,804", "num24", align="r")
    for j, r in enumerate(g):
        for i, v in enumerate(r):
            x, y = 14 + i * 54, 72 + j * 53
            if not v:
                c.pat(x, y, 50, 49, "p12")
                continue
            dark = v >= 128
            c.frame(x, y, 50, 49, 2 if v >= 16 else 1, r=5, fill=B if dark else Wh)
            f = "num24" if v < 1000 else "head"
            c.text(x + 25, y + 16, str(v), f, Wh if dark else B, "c")
