"""System screens. All names, numbers and messages are invented."""
import icons as I
import story
import ui
from px import B, BOT, Canvas, F, H, ROW, ROWC, TITLE, TOP, W, Wh

SCREENS = {}


def calendar_below(c):
    import screens_apps as A
    A.calendar_day(c)


def screen(name, note, group="System"):
    def deco(fn):
        SCREENS[name] = (fn, note, group)
        return fn
    return deco


LAUNCH = [("calendar", "Calendar"), ("contacts", "Contacts"), ("tasks", "Tasks"), ("notes", "Notes"),
          ("messages", "Messages"), ("pictures", "Pictures"), ("maps", "Maps"), ("terminal", "Terminal"),
          ("files", "Files"), ("music", "Music"), ("recorder", "Recorder"), ("reader", "Reader"),
          ("calculator", "Calculator"), ("clock", "Clock"), ("vault", "Vault"), ("settings", "Settings")]


@screen("01-boot", "Start-up. Shown while the panel does its one factory refresh, so it is also the reference image for that refresh.")
def boot(c):
    c.icon(I.png(I.HAND, 32, 4), 52, 66)
    c.text(120, 214, "HandOS", "num24", align="c")
    c.text(120, 246, "0.1.0", "small", align="c")
    ui.progress(c, 60, 282, 120, .4)


@screen("02-launcher", "Home on the audio model. Four by four, the rest below. Type a letter to jump; the badge counts unread messages. Apps whose hardware is not fitted are absent, so the 4G model shows Phone and not Music.")
def launcher(c, sel=7, **kw):
    ui.title(c, "HandOS", **kw)
    for i, (ic, lab) in enumerate(LAUNCH):
        x, y = (i % 4) * 60, TOP + (i // 4) * 66
        if i == sel:
            c.rrect(x + 2, y + 2, 56, 62, 5)
        ink = Wh if i == sel else B
        c.icon(ui.app_icon(ic), x + 14, y + 8, ink)
        c.text(x + 30, y + 48, lab, "small", ink, "c")
        if ic == "messages":
            c.d.ellipse((x + 37, y + 3, x + 53, y + 19), fill=B, outline=Wh, width=2)
            c.text(x + 45, y + 7, "3", "smallb", Wh, "c")
    # Sensors and Games are on a fifth row.
    ui.scrollbar(c, 0, 4, 5)
    ui.bar(c, "icon:find|Find", right=("pop:All",))


@screen("03-lock", "Standby. The panel keeps this image with no power, so it shows what is worth a glance. Private items are never drawn here, and Wi-Fi is off.")
def lock(c):
    ui.system_line(c, status=False)
    c.text(120, 34, "10:41", "num72", align="c")
    c.text(120, 112, "Thursday 24 December", "uib", align="c")
    c.rect(16, 138, 208, 2)
    c.icon(ui.app_icon("calendar"), 16, 152)
    c.text(58, 154, "11:30  Lunch with Priya", "uib")
    c.text(58, 172, "Café Lindqvist · in 49 min", "small")
    c.icon(ui.app_icon("messages"), 16, 196)
    c.text(58, 198, "3 new messages", "uib")
    c.text(58, 216, "Ridge group, Sam", "small")
    c.dots(16, 244, 208)
    c.icon(I.status("alarm"), 16, 254)
    c.text(34, 256, "Sat 07:00", "small")
    ui.status_row(c, 224, 255, ("mesh",), clock="72 %")
    c.icon(ui.act("lock"), 112, 276)
    c.text(120, 300, "Press space to unlock", "small", align="c")


@screen("03b-lock-picture", "Standby with a picture of the owner's. It is the middle of what Pictures showed when it was chosen, and it lies in the device, not on the card. Everybody can see it, which was said before.")
def lock_picture(c):
    ui.system_line(c, status=False)
    for y in range(160):
        for x in range(W):
            if story.hills(0, x, y + 38):
                c.im.putpixel((x, TITLE + y), B)
    c.rect(0, TITLE + 160, W, 2)
    x = 28 + F["num48"].width("10:41")
    c.text(16, 190, "10:41", "num48")
    c.text(x, 197, "Thursday", "uib")
    c.text(x, 213, "24 December", "small")
    c.text(16, 238, "11:30  Lunch with Priya", "uib")
    c.text(16, 254, "3 new messages", "uib")
    c.text(24 + F["uib"].width("3 new messages"), 255, "Ridge group, Sam", "small", w=208 - F["uib"].width("3 new messages"))
    c.icon(I.status("alarm"), 16, 274)
    c.text(34, 276, "Sat 07:00", "small")
    ui.status_row(c, 224, 275, ("mesh",), clock="72 %")
    c.text(120, 300, "Press space to unlock", "small", align="c")


@screen("04-quick-panel", "Quick panel. Swipe down from the title bar or hold sym. Radios are switched here, never buried; one that the device cannot work has no tile.")
def quick(c, light="Screen light"):
    launcher(c, None)
    ui.scrim(c, TITLE)
    ui.title(c, "HandOS")
    c.rect(0, TOP, W, 216, Wh)
    tiles = [("wifi", "Wi-Fi", "Attic", 1), ("bluetooth", "Bluetooth", "Off", 0), ("mesh", "Mesh", "14 near", 1),
             ("gps", "GPS", "Off", 0), ("night", "Night", "Off", 0), ("mute", "Silent", "Off", 0)]
    for i, (ic, a, b, on) in enumerate(tiles):
        x, y = 6 + (i % 3) * 77, TOP + 8 + (i // 3) * 58
        c.frame(x, y, 74, 52, 1, r=5, fill=B if on else Wh)
        ink = Wh if on else B
        c.icon(I.cells(0) if ic == "cell" else I.status(ic), x + 8, y + 7, ink)
        c.text(x + 8, y + 24, a, "ui", ink, w=64)
        c.text(x + 8, y + 38, b, "small", ink)
    y = TOP + 130
    c.text(8, y, light, "ui")
    ui.slider(c, 100, y - 3, 130, .35)
    y += 26
    c.text(8, y, "Volume", "ui")
    ui.slider(c, 100, y - 3, 130, .6)
    y += 20
    c.rect(0, y, W, 1)
    ui.button(c, 6, y + 7, 72, "Lock", "lock")
    ui.button(c, 83, y + 7, 74, "Clean")
    ui.button(c, 162, y + 7, 72, "Sleep")
    c.rect(0, TOP + 215, W, 2)


@screen("04b-quick-panel-keys", "Quick panel where the screen has no light. The slider is that of the keys then; with neither light the row is gone.")
def quick_keys(c):
    quick(c, "Keyboard light")


@screen("05-menu", "Menu. Tap the title tab or press sym. Every item has a letter: sym then the letter does it without opening the menu.")
def menu(c):
    import screens_apps as A
    A.note_edit(c)
    ui.menu(c, [[("New note", "N"), ("Duplicate", "D"), ("Delete note…", "T")],
                [("Find in note", "F"), ("Send by mesh…", "S"), ("Copy all", "C")],
                [("Category…", "K"), ("Private", "P")], [("Record voice", "R")]], sel=4)


@screen("06-dialog", "A question. The safe answer has the focus; Enter takes it, Back is the same as Cancel.")
def dialog(c):
    import screens_apps as A
    A.notes(c)
    ui.dialog(c, "Delete note", "Delete “Antenna lengths”? It stays in Trash for 30 days.",
              [("Cancel", {"default": True}), ("Delete", {})], "alert")


@screen("07-find", "Find. Searches every app's records and the map index as you type; results are grouped by app.")
def find(c):
    ui.title(c, "Find")
    ui.field(c, 8, TOP + 7, 224, "ridge", True, 26)
    y = TOP + 40
    for head, rows in (("Contacts", [("Ridge Repeater", "Mesh node · 4.2 km", "person")]),
                       ("Messages", [("Ridge group", "Sam: on the ridge by noon", "send")]),
                       ("Calendar", [("Ridge walk", "Sat 26 Dec, 09:00", "file")]),
                       ("Maps", [("Ridge Road", "1.1 km north-east", "pin")])):
        y = ui.section(c, y, head)
        for i, (a, b, ic) in enumerate(rows):
            ui.row(c, y - 1, a, b, icon=ic, sel=head == "Contacts", rule=False)
            y += 36
    ui.bar(c, "Open", right=("pop:All apps",))


@screen("08-symbols", "Symbol sheet. Tap sym twice in any text field. It holds what the keycaps lack; the shown letter types the symbol.")
def symbols(c):
    import screens_apps as A
    A.terminal(c)
    y0 = 160
    c.rect(0, y0, W, H - y0, Wh)
    c.rect(0, y0, W, 2)
    grid = ["= % & < > [ ] { } |".split(), "~ ` \\ ^ € £ ° § • ©".split(), "→ ← ↑ ↓ … – « » ¿ ¡".split()]
    keys = ["QWERTYUIOP", "ASDFGHJKL", "ZXCVBNM"]
    for r, line in enumerate(grid):
        for i, s in enumerate(line):
            x, y = i * 24, y0 + 6 + r * 38
            sel = r == 0 and i == 9
            c.frame(x + 1, y, 22, 35, 1, r=3, fill=B if sel else Wh)
            ink = Wh if sel else B
            F["head"].draw(c.d, x + 12 - F["head"].width(s) // 2, y + 6, s, ink)
            if i < len(keys[r]):
                c.text(x + 12, y + 25, keys[r][i], "small", ink, "c")
    ui.key_strip(c)


@screen("09-settings", "Settings. One flat list, eight rows a page; each row shows its present value.")
def settings(c):
    ui.title(c, "Settings")
    rows = [("Radios", "Wi-Fi, mesh on", "satellite"), ("VPN", "Not set", None), ("Display", "30 fps, normal", None), ("Sound & haptics", "Volume 60 %", None),
            ("Keys & touch", "English", None), ("Power", "72 %, 5 days left", None), ("Security", "PIN, 5 min", None),
            ("Storage", "SD 21 GB free", None)]
    ic = ["layers", "shield", "screen", "play", "keyboard", "battery", "lock", "folder"]
    for i, (a, b, _) in enumerate(rows):
        ui.row(c, TOP + i * ROW, a, b, icon=ic[i], sel=i == 0, chev=True)
    ui.scrollbar(c, 0, 8, 15)
    ui.bar(c, "icon:find|Find", right=("pop:Device",))


@screen("10-radios", "Radios. Every transmitter in one place, with what it is doing. A row opens its page; only the switch switches.")
def radios(c):
    ui.title(c, "Radios", back=True)
    rows = [("Wi-Fi", "Attic · 192.168.4.23", 1), ("Bluetooth", "Off", 0), ("LoRa mesh", "MeshCore · 869.6 MHz · 14 nodes", 1),
            ("Cellular", "Not fitted (audio model)", None), ("GPS", "Off · last fix 09:12", 0)]
    for i, (a, b, on) in enumerate(rows):
        ui.row(c, TOP + 35 + i * ROW, a, b, toggle=on, sel=False, chev=on is not None)
    ui.row(c, TOP, "Aeroplane mode", toggle=False, bold=True)
    c.rect(0, TOP + 33, W, 2)
    y = TOP + 35 + 5 * ROW
    c.rect(0, y, W, 1)
    ui.row(c, y + 1, "In use", "What is on, and for whom", chev=True)
    ui.bar(c, "Region…", right=("Reticulum",))


BLUETOOTH_NOTE = "The device does not sleep while Bluetooth runs. On battery it stops after 5 minutes without a key or a touch."


def bluetooth(c, detail, rows, *actions, on=True):
    ui.title(c, "Bluetooth", ui.STATE + (("bluetooth",) if on else ()), back=True)
    ui.row(c, TOP, "Bluetooth", detail, toggle=on, bold=True)
    c.rect(0, TOP + 32, W, 2)
    if on:
        y = BOT - 46
        c.rect(0, y, W, 1)
        c.para(8, y + 5, BLUETOOTH_NOTE, 224, "small", 13)
    for i, (a, b, bars) in enumerate(rows):
        y = TOP + 34 + i * ROW
        ui.row(c, y, a, b, bold=b == "Connected", sel=b == "Connected")
        if bars:
            c.icon(I.cells(bars), 220, y + 10)
    ui.bar(c, *actions, right=("pop:US",) if on else ())


FOUND = (("Travel keys", "Not paired", 4), ("Keyboard without a name", "Not paired", 2))


@screen("10b-bluetooth-off", "Bluetooth switched off: no controller, no memory and no current are used. It serves external keyboards only.")
def bluetooth_off(c):
    bluetooth(c, None, (), on=False)
    ui.empty(c, "satellite", "Bluetooth is off", "Switched on, it connects\nkeyboards with Bluetooth LE.")


@screen("10c-bluetooth", "Keyboards that are paired. One is connected at a time, and comes back by itself. What this costs stands below. At the right: what is printed on the keys.")
def bluetooth_paired(c):
    bluetooth(c, "Desk keyboard", (("Desk keyboard", "Connected", 0), ("Folding keyboard", "Pair it again", 0)))


@screen("10d-bluetooth-looking", "Looking for keyboards, for a minute at most and only while the page is open.")
def bluetooth_looking(c):
    bluetooth(c, "No keyboard paired", FOUND)


@screen("10e-keyboard-passkey", "Pairing. The number is typed on the new keyboard, which proves that nobody stands in between. Until then it can type nothing here.")
def keyboard_passkey(c):
    bluetooth(c, "No keyboard paired", FOUND, "Look for keyboards")
    x, y, w = ui.dialog(c, "Pair keyboard", "Type this on “Travel keys”, then Enter:", [("Cancel", {})], extra=62)
    c.text(x + w // 2 - 6, y + 10, "047", "num48", align="r")
    c.text(x + w // 2 + 6, y + 10, "110", "num48")


@screen("10f-keyboard-unchecked", "A keyboard that cannot type a number is a question of its own, and Cancel has the focus.")
def keyboard_unchecked(c):
    bluetooth(c, "No keyboard paired", FOUND, "Look for keyboards")
    ui.dialog(c, "Not checked", "“Travel keys” cannot type a number. So nobody can tell if somebody stands in between and reads or types along. "
              "Pair only if you are sure who is near.", [("Cancel", {"default": True}), ("Pair", {})], icon="alert")


@screen("10g-keyboard-failed", "What went wrong, and why. A keyboard without LE Secure Connections is not paired in the older way.")
def keyboard_failed(c):
    bluetooth(c, "No keyboard paired", FOUND, "Look for keyboards")
    ui.dialog(c, "Pair keyboard", "It cannot pair in the safe way (LE Secure Connections). HandOS does not use an older one.",
              [("Close", {"default": True})], icon="alert")


@screen("11-setup", "First start. Six steps, all skippable except the radio region, without which LoRa stays off.")
def setup(c):
    c.icon(I.png(I.HAND, 32), 8, 10)
    c.text(48, 14, "Radio region", "head")
    c.text(48, 34, "Step 3 of 6", "small")
    c.rect(0, 50, W, 2)
    c.para(8, 62, "LoRa rules differ by country. HandOS will not transmit until you choose.", 224)
    for i, (a, b) in enumerate((("Europe 868", "869.4–869.65 MHz, 10 % duty"), ("North America 915", "902–928 MHz"),
                                ("Australia, NZ 915", "915–928 MHz"), ("Receive only", "Never transmits"))):
        y = 116 + i * 38
        if i == 0:
            c.frame(6, y - 2, 228, 36, 2, r=5)
        ui.radio(c, 14, y + 9, i == 0)
        c.text(36, y + 5, a, "uib")
        c.text(36, y + 20, b, "small")
    ui.bar(c, "Back", right=(("Next", {"default": True, "w": 64}),))


# The charge so many hours ago; between two of these it goes evenly. And from and to so many hours ago, what was on.
CHARGE = ((168, 81), (150, 74), (130, 66), (112, 52), (96, 41), (94, 45), (90, 97), (72, 88), (60, 66)) + tuple(zip(range(48, -1, -2), (
    38, 34, 30, 28, 27, 26, 24, 22, 40, 62, 84, 98, 97, 95, 94, 93, 90, 88, 86, 85, 84, 82, 78, 74, 72)))
WAS = (("Used", ((165, 158), (142, 134), (118, 110), (93, 86), (70, 60), (46, 38), (20, 12), (3, 0))),
       ("Wi-Fi", ((168, 150), (118, 100), (94, 84), (72, 58), (32, 0))), ("Bluetooth", ()), ("LoRa", ((140, 96), (60, 0))),
       ("GPS", ((117, 113), (69, 61), (8, 6))), ("Sound", ((141, 138), (64, 62), (16, 14), (2, 2))), ("USB", ((95, 90), (33, 26))))


def charge(ago):
    i = next(i for i, k in enumerate(CHARGE) if k[0] <= ago)
    (a, va), (b, vb) = CHARGE[max(0, i - 1)], CHARGE[i]
    return vb + (va - vb) * (ago - b) // max(1, a - b)


def battery_chart(c, x0, y0, w, h, v):
    c.frame(x0, y0, w, h)
    for i, s in enumerate(("100", "50", "0")):
        c.text(x0 - 4, y0 + i * (h - 8) // 2, s, "small", align="r")
    c.dots(x0, y0 + h // 2, w)
    n = len(v) - 1
    p = [(x0 + 1 + (2 * i * (w - 3) + n - 1) // (2 * n), y0 + h - 2 - round((h - 4) * q / 100)) for i, q in enumerate(v)]
    for (xa, ya), (xb, yb) in zip(p, p[1:]):
        for x in range(xa, xb):
            yy = ya + (yb - ya) * (x - xa) // max(1, xb - xa)
            c.pat(x, yy, 1, y0 + h - 1 - yy, "p25")
    for a, b in zip(p, p[1:]):
        c.line([a, b], 2)


@screen("12-battery", "Power. Real numbers from the fuel gauge; the estimate names the load it assumes.")
def battery(c):
    ui.title(c, "Power", back=True)
    c.text(10, 36, "72%", "num48")
    c.text(134, 40, "5 days 4 h", "uib")
    c.text(134, 56, "by the last 24 h", "small")
    c.text(134, 72, "3.91 V   −8 mA", "small")
    c.rect(0, 92, W, 1)
    c.text(8, 100, "Last 48 hours", "smallb")
    battery_chart(c, 30, 116, 200, 76, [charge(48 - i) for i in range(49)])
    c.text(30, 196, "Tue", "small")
    c.text(130, 196, "Wed", "small", align="c")
    c.text(230, 196, "Now", "small", align="r")
    ui.row(c, 211, "Battery saver", "Radios off. By itself at 15 %", toggle=True)
    ui.row(c, 244, "Storage mode…", "Cuts the battery; USB wakes it", chev=True, rule=False)
    ui.bar(c, "Use by app", "In use", right=("History",))


@screen("12b-use-by-app", "Use by app, the hungriest first. Nobody can measure one app alone, so the page says how it counts.")
def battery_use(c):
    ui.title(c, "Use by app", back=True)
    y = ui.section(c, TOP, "1 day 22 h without USB")
    day = (("Maps", 48, 62), ("Messages", 95, 31), ("Locked", 41 * 60, 2), ("Reader", 160, 14), ("HandOS", 22, 24), ("Calendar", 17, 22), ("Habits", 6, 38))
    whole = sum(m * a for _, m, a in day)
    for i, (name, m, a) in enumerate(sorted(day, key=lambda d: -d[1] * d[2])):
        time = {2460: "1 day 17 h", 95: "1 h 35 min", 160: "2 h 40 min"}.get(m, f"{m} min")
        ui.row(c, y + i * ROW, name, f"{time} · {m * a // 60} mAh", corner=f"{(200 * m * a + whole) // (2 * whole)} %", bold=True, sel=i == 0)
    c.rect(0, BOT, W, 1)
    c.text(8, BOT + 13, "Radios and music count with the app in front.", "small")


@screen("12c-battery-history", "What the battery did in the last week, and below it what was on meanwhile. An hour counts as on if it was so at any time in it. Where the device was off there is a gap.")
def battery_history(c):
    ui.title(c, "History", back=True)
    ui.tabs(c, TOP, ("2 days", "Week"), 1)
    x0 = 61
    battery_chart(c, x0 - 1, 58, 170, 76, [charge(167 - i) for i in range(168)])
    for i, d in enumerate(("Thu", "Fri", "Sat", "Sun", "Mon", "Tue")):
        c.text(x0 + 24 * i, 138, d, "small")
    c.text(x0 + 169, 138, "Now", "small", align="r")
    for i, (name, when) in enumerate(WAS):
        y = 158 + 15 * i
        c.text(8, y, name, "small")
        c.dots(x0, y + 9, 168)
        for a, b in when:
            a = min(a, 167)
            c.rect(x0 + 167 - a, y, a - b + 1, 9)
    c.rect(0, BOT, W, 1)
    c.text(8, BOT + 6, "The gauge counts nothing below 5 mA.", "small")
    c.text(8, BOT + 19, "Sleep may take more than you see here.", "small")


@screen("12d-in-use", "What is on now, and who needs it. Something that is on by its switch alone can be switched off: a radio's row opens its page.")
def in_use(c):
    ui.title(c, "In use", back=True)
    rows = (("Processor", "Wi-Fi", 1), ("Wi-Fi", "Terminal, Messages", 1), ("Bluetooth", "At rest", 0), ("LoRa", "Messages", 1),
            ("GPS", "At rest", 0), ("Sound", "At rest", 0), ("Card", "At rest", 0))
    for i, (a, b, on) in enumerate(rows):
        ui.row(c, TOP + i * ROW, a, b, corner="On" if on else "Off", bold=True, sel=i == 0)


@screen("13-usb", "USB connected. Charging is the default; the card is only handed to the computer on request.")
def usb(c):
    launcher(c, None, icons=("message", "usb", "mesh", "wifi"), charging=True)
    x, y, w = ui.dialog(c, "USB connected", "", [("Cancel", {}), ("Use", {"default": True})], extra=112)
    for i, (a, b) in enumerate((("Charge only", "Computer sees nothing"), ("Sync and developer", "Backup, install, console"),
                                ("Card reader", "The computer owns the SD card"))):
        yy = y - 8 + i * 38
        ui.radio(c, x + 14, yy + 10, i == 1)
        c.text(x + 36, yy + 6, a, "uib")
        c.text(x + 36, yy + 21, b, "small")


@screen("14-crash", "Something failed. One app stops, the system does not. Plain words first, details for the bug report below.")
def crash(c):
    ui.title(c, "Maps stopped")
    c.icon(ui.app_icon("maps"), 10, 34)
    c.para(52, 36, "Maps hit an error and was closed. Your track was saved up to 10:40.", 180)
    c.rect(0, 96, W, 1)
    c.text(8, 104, "For a bug report", "smallb")
    for i, s in enumerate(("map/tile.rs:214", "arena full: 1,572,864 B", "tile 14/8514/5504", "build 0.1.0+3f2a91c",
                           "task maps  core 1", "saved as crash-0007")):
        c.text(8, 122 + i * 14, s, "term")
    c.para(8, 218, "The report holds no messages, contacts or positions.", 224, "small", 13)
    ui.bar(c, ("Reopen", {"default": True}), "Home", right=("Save to card",))


@screen("15-night", "Night. The same screens inverted, chosen by hand or by the light sensor. Costs more panel wear, so it is not the default.")
def night(c):
    settings(c)
    c.invert(0, 0, W, H)


@screen("16-notification", "A message arrives. The banner covers the title bar and one line below it for 5 s. It never moves the content and never takes the focus.")
def notif(c):
    import screens_apps as A
    A.calendar_day(c)
    c.rect(0, 0, W, 44)
    c.icon(I.status("message"), 8, 9, Wh)
    c.text(28, 8, "Ridge group", "uib", Wh)
    c.text(232, 9, "now", "small", Wh, "r")
    c.text(28, 26, "Sam: at the hut, 2 °C and clear", "ui", Wh, w=204)
    c.rect(0, 44, W, 2, Wh)


def vpn_row(c, state):
    ui.row(c, TOP + ROW, "VPN", state, chev=True, rule=False)
    c.rect(0, TOP + 2 * ROW - 1, W, 2)


@screen("17-wifi", "Joining a network. The password is visible as typed: the keyboard is small and the screen is private.")
def wifi(c):
    networks(c, "Connected")
    x, y, w = ui.dialog(c, "Join ridge-hut", "Password", [("Cancel", {}), ("Join", {"default": True})], extra=30, y=150)
    ui.field(c, x + 12, y - 2, w - 24, "cold-boots-7", True, 26)


@screen("17p-wifi-sign-in", "A network that leads to a web page first, as in hotels. The owner tapped it to test it. What helps without a browser, and the address that somebody may have to let in.")
def sign_in(c):
    networks(c, "Wants a sign-in")
    ui.dialog(c, "It wants a sign-in", "This network leads to a web page first, and HandOS has no browser. Use the hotspot of your phone, or ask whoever runs the network to let in 00:11:22:33:44:55.",
              [("Cancel", {"default": True}), ("Test again", {})])


def networks(c, state):
    ui.title(c, "Wi-Fi", back=True)
    ui.row(c, TOP, "Wi-Fi", toggle=True, bold=True)
    vpn_row(c, "Off")
    for i, (a, b, n, lk) in enumerate((("Attic", state, 4, 1), ("Harbour Guest", "Open", 3, 0), ("lindqvist-5", "Saved", 2, 1), ("Printer 4F", "WPA2", 2, 1), ("ridge-hut", "WPA3", 1, 1))):
        y = TOP + 2 * ROW + 1 + i * ROW
        ui.row(c, y, a, b, bold=i == 0)
        c.icon(I.cells(n), 220, y + 10)
        if lk:
            c.icon(I.status("lock"), 203, y + 10)


def no_wifi(c, on, head, why, icons=ui.STATE):
    ui.title(c, "Wi-Fi", icons, back=True)
    ui.row(c, TOP, "Wi-Fi", toggle=on, bold=True)
    vpn_row(c, "Off")
    ui.empty(c, "satellite", head, why)


@screen("17b-wifi-off", "Wi-Fi switched off, and what switching it on does: nothing is sent before a network is joined.")
def wifi_off(c):
    no_wifi(c, False, "Wi-Fi is off", "Switched on, it only listens\nuntil a network is joined.", ("message", "mesh"))


@screen("17c-wifi-looking", "The first look takes two seconds.")
def wifi_looking(c):
    no_wifi(c, True, "Looking for networks…", "")


@screen("17d-wifi-none", "Nothing is around. It goes on looking while the page is open.")
def wifi_none(c):
    no_wifi(c, True, "No networks found", "It goes on looking\nwhile this page is open.")


# -- The tunnel ----------------------------------------------------------------
KEY = ("HIgo9xNzJMWLKASShiTqIy", "bxZ0U3wGLiUeJ1PKf8ykw=")


def facts(c, y, lines):
    for name, what in lines:
        c.text(8, y, name, "smallb")
        c.text(112, y, what, "small")
        y += 15
    return y


def draw_key(c, y):
    c.text(8, y, "Public key of this device", "smallb")
    for i, s in enumerate(KEY):
        c.text(8, y + 15 * (i + 1), s)


def vpn(c, state, agreed, came, went, why=""):
    ui.title(c, "VPN", back=True)
    ui.row(c, TOP, "VPN", state, bold=True, toggle=True, sel=True)
    ui.row(c, TOP + ROW, "Nothing beside it", "It leads to every address", toggle=True, rule=False)
    c.rect(0, TOP + 2 * ROW - 1, W, 2)
    y = facts(c, TOP + 2 * ROW + 11, (("Endpoint", "vpn.example.org:51820"), ("IP addresses", "10.9.0.2"), ("Latest handshake", agreed),
                                         ("Data received", came), ("Data transmitted", went), ("Preshared key", "yes, quantum-safe")))
    draw_key(c, y)
    if why:
        c.dots(8, y + 48, 224)
        c.para(8, y + 55, why, 224, "small", lead=13)
    ui.bar(c, "Change…", right=("From card…",))


@screen("17e-vpn", "The tunnel, over WireGuard. The switch at the top holds it; the second keeps everything from going beside it. A tap on the key copies it. The words are those of OpenWrt, for whoever has its page beside this one.")
def vpn_up(c):
    vpn(c, "Connected", "1 min ago", "1.2 MB", "310 kB")


@screen("17f-vpn-down", "The server does not answer. The page says why nothing works, and what helps.")
def vpn_down(c):
    vpn(c, "The server does not answer", "never", "0 B", "0 B", "It is tried again. Does the server know this device’s public key? Was the clock wrong here? Then set it.")


@screen("17g-vpn-none", "Before there is a tunnel: a file from the card, or by hand.")
def vpn_none(c):
    ui.title(c, "VPN", back=True)
    ui.empty(c, "vault", "No VPN yet", "It works with WireGuard.\nEnter it by hand, or take the\n.conf file from the card.")
    ui.bar(c, "By hand…", right=("From card…",))


def vpn_fields(c, tab, lines):
    ui.title(c, "VPN", back=True)
    ui.tabs(c, TOP, ("Interface", "Peer"), tab)
    for i, (name, text, ph) in enumerate(lines):
        y = TOP + 32 + 31 * i
        c.text(8, y + 9, name, "smallb")
        ui.field(c, 98, y, 134, text, False, 26, ph=ph)
    ui.bar(c, "Save")
    return TOP + 32 + 31 * len(lines)


INTERFACE = (("Private key", "", "stays as it is"), ("IP addresses", "10.9.0.2/24", ""), ("DNS servers", "10.9.0.1", ""), ("MTU", "", "1420"))


@screen("17h-vpn-form", "Entered by hand, or changed: this side of it. Two tabs with the words of OpenWrt. A key that is kept is never shown again.")
def vpn_form(c):
    y = vpn_fields(c, 0, INTERFACE) + 4
    c.dots(8, y, 224)
    draw_key(c, y + 10)


@screen("17i-vpn-file", "A .conf file of the card: what it says, before it is used.")
def vpn_file(c):
    ui.title(c, "New VPN", back=True)
    y = facts(c, TOP + 12, (("Endpoint", "vpn.example.org:51820"), ("IP addresses", "10.9.0.2"), ("Allowed IPs", "everything"), ("Preshared key", "yes, quantum-safe")))
    c.dots(8, y + 2, 224)
    c.para(8, y + 12, "It is stored on this device and switched on.", 224, lead=15)
    ui.bar(c, ("Use it", {"default": True}), right=("Cancel",))


@screen("17j-vpn-taken", "The file has served its purpose, and still holds the keys. Enter deletes it.")
def vpn_taken(c):
    ui.title(c, "New VPN", back=True)
    ui.empty(c, "vault", "The VPN is set up", "The file on the card still has its\nkeys. Whoever takes the card can\nread them.")
    ui.bar(c, ("Delete file", {"default": True}), right=("Keep",))


@screen("17k-vpn-refused", "A file that is no tunnel, and the line that is wrong.")
def vpn_refused(c):
    ui.title(c, "New VPN", back=True)
    ui.empty(c, "vault", "Not a VPN", "Line 7 is not understood.")
    ui.bar(c, ("Back", {"default": True}))


@screen("17l-vpn-peer", "The other side. Empty fields show what is usual.")
def vpn_peer(c):
    y = vpn_fields(c, 1, (("Public key", "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=", ""), ("Preshared key", "", "stays as it is"), ("Allowed IPs", "10.9.0.0/24", ""),
                          ("Endpoint host", "vpn.example.org", ""), ("Endpoint port", "", "51820")))
    c.text(8, y + 9, "Persistent keep alive", "smallb")
    ui.field(c, 176, y, 56, "25", False, 26)


@screen("17m-vpn-new", "A new one. Whoever has no private key needs none: the device makes it.")
def vpn_new(c):
    y = vpn_fields(c, 0, [(n, "", p) for n, p in zip([i[0] for i in INTERFACE], ("optional", "10.0.0.2/24", "optional", "1420"))]) + 4
    ui.field(c, 98, TOP + 32, 134, "", True, 26, ph="optional")
    c.dots(8, y, 224)
    c.para(8, y + 8, "Without a private key this device makes its own. When you have saved, the page VPN shows its public key. The server needs it, as that of a peer.", 224, "small", lead=14)


@screen("17n-vpn-files", "From card: the .conf files that lie in no folder, or one folder deep.")
def vpn_files(c):
    ui.title(c, "VPN files", back=True)
    ui.row(c, TOP, "home.conf", "Card", chev=True, sel=True)
    ui.row(c, TOP + ROW, "phone-7.conf", "VPN", chev=True)
    c.para(8, TOP + 2 * ROW + 10, "Nothing changes until you say so on the next page.", 224, "small", lead=13)


@screen("17o-vpn-no-files", "There is no such file, and where it would be found.")
def vpn_no_files(c):
    ui.title(c, "VPN files", back=True)
    ui.empty(c, "vault", "No .conf file", "Copy it to the card: into no\nfolder, or into one that lies in\nnone.")
    ui.bar(c, "By hand…")


@screen("18-alarm", "An alarm. It wakes the device from standby, vibrates and, on the audio model, sounds. Any key snoozes; Stop needs a tap or S.")
def alarm(c):
    c.rect(0, 0, W, H)
    ui.system_line(c, status=False)
    c.icon(I.png(I.STATUS_BELL, 32, 2), 88, 26, Wh)
    c.text(120, 104, "07:00", "num72", Wh, "c")
    c.text(120, 180, "Ridge walk", "head", Wh, "c")
    c.text(120, 204, "Sat 26 Dec · Meet at the pier", "ui", Wh, "c")
    c.frame(8, 236, 108, 44, 2, Wh, 6)
    c.text(62, 254, "Snooze 9 min", "uib", Wh, "c")
    c.rrect(124, 236, 108, 44, 6, Wh)
    c.text(178, 254, "Stop", "uib", B, "c")
    c.text(120, 298, "45 %  ·  −1 °C at the hut, 06:40", "small", Wh, "c")


@screen("19-no-card", "Empty and missing states. One picture, one sentence of cause, one action, and only what works: all maps are on the card, but the position needs none. Its numbers are there once GPS has a fix.")
def nocard(c):
    ui.title(c, "Maps", ui.WITH_GPS)
    im = I.png(I.CARD, 32, 2)
    c.icon(im, 88, 62)
    c.text(120, 142, "No card", "head", align="c")
    y = 168
    for ln in ("All maps are on the card.", "Your position needs none."):
        c.text(120, y, ln, "ui", align="c")
        y += 18
    ui.button(c, 68, 218, 104, "My position", default=True, h=30)
    c.text(120, 262, "51.00412, -0.99127", "term", align="c")
    ui.bar(c, right=("Storage…",))


@screen("19b-no-maps", "A card without a map. Online… asks first, and then shows pictures of openstreetmap.org.")
def nomaps(c):
    ui.title(c, "Maps")
    c.icon(I.png(I.CARD, 32, 2), 88, 62)
    c.text(120, 142, "No maps", "head", align="c")
    for i, ln in enumerate(("Copy a map file to the", "folder Maps on the card.")):
        c.text(120, 168 + 18 * i, ln, "ui", align="c")
    ui.button(c, 68, 218, 104, "My position", default=True, h=30)
    ui.bar(c, "icon:layers", "Online…", right=("Storage…",))


@screen("19c-map-online", "Before a map comes from the network: who then learns what. Enter alone says no.")
def map_online(c):
    nomaps(c)
    ui.dialog(c, "Map from the Internet?", "Where no map is on the card, openstreetmap.org sends one while you look. It sees your internet address and which places you look at.",
              [("Cancel", {"default": True}), ("Use it", {})])
