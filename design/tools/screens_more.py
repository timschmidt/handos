"""Screens that complete the packet: what the apps need besides their main
view. Same parts, same story."""
from pathlib import Path

import icons as I
import story
import ui
from px import B, BOT, F, H, ROW, ROWC, TITLE, TOP, W, Wh
from screens_apps import COM, MED, PIM, TOOL, music
from screens_system import calendar_below, launcher, screen
from ui import act

SET = "Settings pages"


# -- System --------------------------------------------------------------------
@screen("11b-setup-name", "First start, step 4. A field instead of a choice; Skip is always there except at the region.")
def setup_name(c):
    c.icon(I.png(I.HAND, 32), 8, 10)
    c.text(48, 14, "Name on the mesh", "head")
    c.text(48, 34, "Step 4 of 6", "small")
    c.rect(0, 50, W, 2)
    c.para(8, 62, "Others see this name beside your messages. It is sent in the open, so a nickname will do.", 224)
    ui.field(c, 8, 116, 224, "Heron", True, 26)
    ui.bar(c, "Back", right=("Skip", ("Next", {"default": True, "w": 64})))


@screen("80-switcher", "App switcher. Hold the title tab. The last six apps and where each was left; Enter goes to the one before this. Home is the last row, for a finger.")
def switcher(c):
    calendar_below(c)
    ui.scrim(c)
    c.rect(0, TOP, W, 7 * 40, Wh)
    rows = [("messages", "Messages", "Sam Bright"), ("notes", "Notes", "Antenna lengths"), ("reader", "Reader", "The Glass Ferry"),
            ("settings", "Settings", "Radios"), ("files", "Files", "Card / Maps"), ("terminal", "Terminal", "pi@attic")]
    for i, (ic, a, b) in enumerate(rows):
        y = TOP + i * 40
        if i == 0:
            c.rect(0, y, W, 40)
        ink = Wh if i == 0 else B
        c.icon(ui.app_icon(ic), 8, y + 4, ink)
        c.text(50, y + 9, a, "uib", ink)
        c.text(50, y + 24, b, "small", ink, w=182)
        if i:
            c.dots(8, y + 39, 224)
    c.icon(ui.app_icon("apps"), 8, TOP + 244)
    c.text(50, TOP + 255, "Home", "uib")
    c.rect(0, TOP + 280, W, 2)


@screen("81-pin", "The PIN, for the lock screen, the vault and what is private. Number keys type without alt. After a wrong one it says so; with \"Erase after 10 wrong\" it also counts what is left.")
def pin(c, wait=False):
    ui.system_line(c, status=False)
    c.icon(act("lock"), 112, 27)
    c.text(120, 48, "Enter PIN", "head", align="c")
    for i in range(6):
        x = 63 + i * 20
        c.d.ellipse((x, 70, x + 13, 83), fill=B if i < 3 and not wait else Wh, outline=B)
    c.text(120, 96, "Wrong PIN" if not wait else "Try again in 4:12", "small", align="c")
    for i, k in enumerate("123456789 0 "):
        x, y = 12 + (i % 3) * 74, 114 + (i // 3) * 43
        if k == " ":
            continue
        c.frame(x, y, 68, 39, 1, r=5)
        c.text(x + 34, y + 11, k, "num24", align="c")
    ui.button(c, 12, 243, 68, "Cancel", h=39)
    ui.button(c, 160, 243, 68, None, "erase", h=39)
    ui.button(c, 12, 290, 216, "Unlock", h=24, default=True, disabled=wait)


@screen("81b-pin-wait", "The PIN after six wrong ones. The first three are free; then it waits 30 seconds, 1, 5 and 15 minutes, and an hour each. A restart begins the wait anew.")
def pin_wait(c):
    pin(c, True)


@screen("82-power-menu", "Power menu, from holding the side key for two seconds. A list, so that a slip does nothing. Switching off asks first, because alarms do not ring then, and is refused while USB is plugged in.")
def power_menu(c):
    launcher(c, None)
    x, y, w = ui.dialog(c, "Power", "", [("Cancel", {"default": True})], extra=108)
    for i, (ic, a, b) in enumerate((("lock", "Lock and sleep", "Alarms and mesh go on"), ("repeat", "Restart", "About 5 seconds"), ("close", "Switch off", "No alarms, no messages"))):
        yy = y - 5 + i * 36
        c.icon(act(ic), x + 14, yy + 10)
        c.text(x + 40, yy + 6, a, "uib")
        c.text(x + 40, yy + 21, b, "small")
        if i < 2:
            c.dots(x + 12, yy + 35, w - 24)


@screen("83-text-menu", "Text menu. Hold a word, drag to take more, lift. The letters work after sym without the menu.")
def text_menu(c):
    import screens_apps as A
    A.note_edit(c, caret=False)
    y = TOP + 10 + 8 * 21
    x = 8 + F["ui"].width("The ")
    c.invert(x, y - 3, F["ui"].width("case"), 15)
    ui.menu(c, [[("Copy", "C"), ("Cut", "X"), ("Paste", "V")], [("Select all", "A"), ("Undo", "Z")]], sel=None)


# -- Settings pages ------------------------------------------------------------
def page(c, name, rows, *bar, right=()):
    """Rows of (text, second line, what): a bool is a switch, a float a
    slider, a string the present value, None opens a page, and so does a
    value that ends in ">"."""
    ui.title(c, name, back=True)
    for i, (a, b, v) in enumerate(rows):
        y = TOP + i * ROW
        if isinstance(v, bool):
            ui.row(c, y, a, b, toggle=v)
        elif isinstance(v, float):
            ui.row(c, y, a, b)
            ui.slider(c, 108, y + 9, 124, v)
        elif v is None or v.endswith(">"):
            ui.row(c, y, a, b, value=v and v[:-1], chev=True)
        else:
            ui.row(c, y, a, b, value=v)
    ui.bar(c, *bar, right=right)


@screen("84-display", "Display. What costs battery says so. A tap on a row with a value opens its choices.", SET)
def set_display(c):
    page(c, "Display", [("Screen light", None, .35), ("Light stays on", None, "15 s"), ("Night", "White on black", False), ("Movement", "30 fps costs most while dragging", "30 fps"),
                        ("Rows", None, "Normal"), ("Clean the screen", "Removes shadows, 0.6 s", None)])


@screen("85-sound", "Sound and haptics. Keys are always silent.", SET)
def set_sound(c):
    page(c, "Sound", [("Volume", None, .6), ("Silent", "Alarms still sound", False), ("Vibrate", "Holds, messages, alarms", True), ("Message sound", None, "Drop"),
                                ("Alarm sound", None, "Bell"), ("Recordings", "FLAC 16 kHz, 70 MB an hour", "Speech"),
                                ("Model", "Only Audio has sound", "Audio")], "Try")


@screen("86-keys", "Keys and touch. For slow or heavy fingers, the two times come first.", SET)
def set_keys(c):
    page(c, "Keys & touch", [("Hold time", "Until a press counts as a hold", "0.5 s"), ("Repeat after", "Arrows and delete", "0.4 s"), ("Enter sends", "And shift-Enter makes a new line", False),
                             ("Keyboard light", None, "With screen"), ("Light on pick-up", "Uses a little battery", False),
                             ("External keyboard", "What is printed on it", "US")])


@screen("87-security", "Security. Everything here asks for the PIN first.", SET)
def set_security(c):
    page(c, "Security", [("PIN", "Six digits", None), ("Lock after", "Without touch or key", "5 min"), ("News on lock screen", "Names only, never text", True), ("Erase after 10 wrong", "Vault, private entries; rest stays", False),
                         ("Lock vault", "Also when the screen locks", "1 min")])


@screen("88-storage", "Storage. What takes the room, on the card and inside.", SET)
def set_storage(c):
    ui.title(c, "Storage", back=True)
    y = TOP + 8
    for name, free, frac in (("Card", "21 GB free of 32 GB", 11 / 32), ("Inside", "3.4 MB free of 5.0 MB", 1.6 / 5)):
        c.text(8, y, name, "uib")
        c.text(232, y + 1, free, "small", align="r")
        ui.progress(c, 8, y + 16, 224, frac, 9)
        y += 36
    c.rect(0, 100, W, 1)
    for i, (a, v) in enumerate((("Music", "7.1 GB"), ("Pictures", "2.4 GB"), ("Recordings", "310 MB"), ("Maps", "69 MB"), ("Everything else", "820 MB"))):
        ui.row(c, 101 + i * ROWC, a, value=v, h=ROWC)
    c.para(8, 230, "The clock, organiser and vault live inside. They work without the card.", 224, "small", 13)
    ui.row(c, BOT - ROWC, "Card reader", value="USB", h=ROWC, chev=True)
    ui.bar(c, "Eject", "Format…", right=("Trash",))


@screen("88b-trash", "Trash. Deleted notes, events, contacts, tasks and programs stay for 30 days, and so do files and folders of the card, pictures, recordings and music, beside them. A locked private note does not say what it is.", SET)
def set_trash(c):
    ui.title(c, "Trash", back=True)
    for i, (a, b, left) in enumerate((("Old shopping list", "Note · deleted Wed", "29 days"), ("Van rental", "Contact · deleted Mon", "27 days"), ("Team photo", "Event · deleted 14 Dec", "20 days"),
                                      ("Private", "Note · deleted 9 Dec", "15 days"), ("Return the drill", "Task · deleted 1 Dec", "7 days"))):
        ui.row(c, TOP + i * ROW, a, b, corner=left, sel=i == 0, bold=True)
    c.text(8, BOT - 16, "After 30 days each goes for good.", "small")
    ui.bar(c, "Restore", "icon:trash", right=("Empty…",))


@screen("88f-deleting", "The trash while a long file goes for good. It is out of the list at once, but its place on the card is freed little by little, and everything else goes on.", SET)
def set_deleting(c):
    ui.title(c, "Trash", back=True)
    ui.empty(c, "files", "Deleting…", "")
    ui.bar(c)


@screen("88c-ejected", "After Eject. Everything is written and closed, and the card is left alone until one is put in or the owner wants it back.", SET)
def set_ejected(c):
    ui.title(c, "Storage", back=True)
    y = TOP + 8
    for name, free, frac in (("Card", "Ejected", 0), ("Inside", "3.4 MB free of 5.0 MB", 1.6 / 5)):
        c.text(8, y, name, "uib")
        c.text(232, y + 1, free, "small", align="r")
        ui.progress(c, 8, y + 16, 224, frac, 9)
        y += 36
    c.rect(0, 100, W, 1)
    c.para(8, 110, "You can take the card out now. When you put a card in, HandOS uses it by itself.", 224, "small", 13)
    ui.row(c, BOT - ROWC, "Card reader", value="USB", h=ROWC, chev=True)
    ui.bar(c, ("Use it again", {"default": True}), right=("Trash",))


@screen("88d-unreadable", "A card without a file system that HandOS knows: a new one, or one that was pulled out while it was formatted. Only here does Format stand alone.", SET)
def set_unreadable(c):
    ui.title(c, "Storage", back=True)
    y = TOP + 8
    for name, free, frac in (("Card", "Cannot be read", 0), ("Inside", "3.4 MB free of 5.0 MB", 1.6 / 5)):
        c.text(8, y, name, "uib")
        c.text(232, y + 1, free, "small", align="r")
        ui.progress(c, 8, y + 16, 224, frac, 9)
        y += 36
    c.rect(0, 100, W, 1)
    c.para(8, 110, "HandOS does not know how to read this card. A computer may. If nothing on it is needed, format it.", 224, "small", 13)
    ui.row(c, BOT - ROWC, "Card reader", value="USB", h=ROWC, chev=True)
    ui.bar(c, "Format…", right=("Trash",))


@screen("88e-format", "The second question about formatting a card. The first names what is lost, this one how much. Neither can be answered by a computer or by a program.", SET)
def set_format(c):
    set_storage(c)
    ui.dialog(c, "Erase everything?", "11 GB are on this card. They cannot be brought back, not from the trash either.", [("Cancel", {"default": True}), ("Erase", {})], "alert")


SEALED = "Vault, private notes, messages and passwords stay sealed in it. Whoever has the card can read the rest."
NO_CODE = "You have no recovery code: if this device is lost, nobody can open what is sealed. Security has one."


def backups(c, busy=False):
    """The head of the page, and what is said below its list."""
    ui.title(c, "Backup", back=True)
    ui.row(c, TOP, "Every night", "On a charger, or with 30 % left", toggle=True)
    y = TOP + 5 * ROW
    c.rect(0, y, W, 1)
    y = c.para(8, y + 7, SEALED, 224, "small", 13)
    c.para(8, y + 4, NO_CODE, 224, "small", 13)
    ui.bar(c, ("Back up now", {"disabled": busy}))


@screen("88f-backup", "Backup. One each night, and by hand at any time. It says what anybody with the card could read, and what nobody can.", SET)
def set_backup(c):
    backups(c)
    rows = [("Thu 24 Dec, 03:04", "At night", None), ("Wed 23 Dec, 21:15", "By hand", None), ("Wed 23 Dec, 03:01", "At night", None),
            ("Sun 20 Dec, 03:16", "At night", "Another lock")]
    for i, (a, b, corner) in enumerate(rows):
        ui.row(c, TOP + (i + 1) * ROW, a, b, corner=corner, sel=i == 0, bold=True, chev=True)


@screen("88g-backup-making", "A backup is being made. The file gets its name only when it is whole, so the ones before are safe until then.", SET)
def backup_making(c):
    backups(c, True)
    y = TOP + ROW + 12
    ui.progress(c, 8, y + 1, 180, .42, 11)
    c.text(232, y, "42 %", "ui", align="r")
    c.para(8, y + 22, "Everything inside is being copied to the card. Leave it in.", 224, "ui", 16)


def vault_file(c, title, head, small=None):
    ui.title(c, title, back=True)
    c.text(8, 32, head, "head")
    if small:
        c.text(8, 54, small, "small")
    c.rect(0, 84, W, 1)


@screen("63d-vault-export", "The whole vault in one file, under a password of its own. It is seen while it is typed, as it has to be written down; Suggest makes one of six words.", TOOL)
def vault_out(c):
    vault_file(c, "Export", "Vault", "12 entries")
    y = c.para(8, 94, "One sealed .hve file in the folder HandOS/Export of the card. Only this password opens it.", 224, "ui", 16)
    c.text(8, y + 8, "Password", "small")
    ui.field(c, 8, y + 22, 224, "lamp orbit fern quiet sail tuba", True, 26)
    c.para(8, y + 56, "Write it down: nobody can find it out again. You need it on another device too.", 224, "ui", 16)
    ui.bar(c, ("Export", {"default": True}), right=("Suggest",))


@screen("63e-vault-import", "Such a file, opened in Files. With its password the whole of it is read before anything is stored, and then the page says what is new.", TOOL)
def vault_in(c):
    vault_file(c, "Import", "Vault 2026-12-24.hve")
    y = c.para(8, 94, "A vault, sealed with a password of its own.", 224, "ui", 16)
    c.text(8, y + 10, "Password", "small")
    ui.field(c, 8, y + 24, 224, "", True, 26)
    ui.bar(c, ("Open", {"default": True, "disabled": True}))


def backup_opened(c, day, about, words=None):
    ui.title(c, "Backup", back=True)
    c.text(8, 32, day, "head")
    c.text(8, 52, about + " · HandOS 0.1.0", "small")
    c.text(8, 68, "212 events, 86 contacts, 14 tasks, 31 notes", "small")
    c.text(8, 81, "What is private is in it, but not counted.", "small")
    c.rect(0, 112, W, 1)
    if words:
        c.para(8, 122, words, 224, "ui", 16)


@screen("88h-backup-opened", "One backup, made on this device. What it says depends on whose lock it was made under.", SET)
def backup_own(c):
    backup_opened(c, "Thu 24 Dec, 03:04", "At night", "It was made under the lock of this device. Everything in it opens as before, with the PIN that you have now.")
    ui.bar(c, ("Restore…", {"default": True}))


@screen("88i-backup-other", "One backup from another device, or from before this one was erased. What is sealed needs the recovery code of that one.", SET)
def backup_other(c):
    words = "It was made under another lock. With the recovery code of that one everything opens here. Without it the vault, private notes, messages and passwords stay out."
    backup_opened(c, "Sun 20 Dec, 03:16", "At night", words)
    ui.bar(c, ("Restore…", {"default": True}), right=("Recovery code…",))


@screen("88j-backup-ask", "The question comes after the whole file was read and found good. What is there now is saved first.", SET)
def backup_ask(c):
    backup_own(c)
    body = "Everything inside becomes as it was on Thu 24 Dec, 03:04. What is there now goes to the card first. Then the device starts again."
    ui.dialog(c, "Go back to this backup?", body, [("Cancel", {"default": True}), ("Restore", {})], "alert")


@screen("88k-backup-restarting", "From here on nothing can go wrong by a missing card or an empty battery: all of it is inside already. This picture stays until the system is there again.", SET)
def backup_restarting(c):
    words = "The device starts again now and puts everything in place. This can take two minutes. If the power goes, it goes on by itself at the next start."
    backup_opened(c, "Thu 24 Dec, 03:04", "At night", words)
    ui.bar(c)


def reader(c, head, note, y=TOP + 10):
    """A line in bold and what belongs to it, on the page Card reader."""
    c.text(8, y, head, "uib")
    return c.para(8, y + 20, note, 224, "ui", 16)


CABLE = ("message", "usb", "wifi")
LEND = ("The computer gets the whole card as a USB drive, to read and to write. HandOS does without it meanwhile.",
        "Nothing else goes through the cable until it is over.")


@screen("88l-reader", "Card reader. The computer gets the card only when the owner says so here, with the cable in.", SET)
def set_reader(c):
    ui.title(c, "Card reader", CABLE, back=True)
    y = TOP + 10
    for t in LEND:
        y = c.para(8, y, t, 224, "ui", 16) + 8
    ui.bar(c, ("Start", {"default": True}))


@screen("88m-reader-waits", "No computer has found the drive yet. This ends by itself, since the serial port is away as long as it lasts.", SET)
def set_reader_waits(c):
    ui.title(c, "Card reader", CABLE, back=True)
    reader(c, "Waiting for the computer", "It finds a drive with the name HandOS card. If no computer comes, this ends after a minute.")
    ui.bar(c, "End")


@screen("88n-reader-used", "The computer has the card. Ejecting the drive there is the good end; End here asks first if something was written.", SET)
def set_reader_used(c):
    ui.title(c, "Card reader", CABLE, back=True)
    y = reader(c, "The computer has the card", "When you are done, eject the drive on the computer. Then it is over here too. Do not just pull the cable.") + 8
    c.rect(0, y, W, 1)
    for i, (a, v) in enumerate((("Read", "7.3 MB"), ("Written", "410 MB"))):
        ui.row(c, y + 1 + i * ROWC, a, value=v, h=ROWC)
    ui.bar(c, "End")


@screen("88o-reader-over", "How it was, above the way to begin anew. HandOS looks at every file when the drive was not ejected.", SET)
def set_reader_over(c):
    ui.title(c, "Card reader", CABLE, back=True)
    c.icon(act("alert"), 212, TOP + 8)
    y = reader(c, "The cable was pulled", "HandOS has the card again. The computer had not finished with it: look whether the last files are whole.") + 8
    c.rect(0, y, W, 1)
    y += 10
    for t in LEND:
        y = c.para(8, y, t, 224, "ui", 16) + 8
    ui.bar(c, ("Start", {"default": True}))


@screen("89-time", "Date and time. The device asks the network first, then GPS; by hand works too.", SET)
def set_time(c):
    page(c, "Date & time", [("Set by", "from GPS, 2 h ago", "Automatic"), ("Date", None, "Thu 24 Dec 2026"), ("Time", None, "10:41"), ("Time zone", "Summer time by itself", "London>"),
                            ("24 hours", None, True), ("Week starts", None, "Monday")])


def zones(c, y, rows, sel=0):
    for i, (city, country, hours) in enumerate(rows):
        if y + i * ROW < BOT:
            ui.row(c, y + i * ROW, city, country, corner=hours, sel=i == sel)


@screen("89b-zone", "The time zone, found by city, country or part of the world. Cities whose own name begins that way come first, then big cities that go by the clocks of another, and then the rest, the usual zones of a large country before the others. Each row says its hours, so that a neighbour with the same ones does as well.", SET)
def zone(c):
    ui.title(c, "Time zone", back=True)
    zones(c, TOP + 38, ZONES)
    ui.scrollbar(c, 0, len(ZONES), len(ZONES) + 3, TOP + 38, BOT - TOP - 38)
    ui.field(c, 8, TOP + 6, 224, "new", True, 26)
    ui.bar(c, ("Use", {"default": True}))


# What a search for "new" finds, but for the last three.
ZONES = [("New Salem", "United States", "UTC−6, summer −5"), ("New York", "United States", "UTC−5, summer −4"), ("New Delhi", "Kolkata · India", "UTC+5:30"),
         ("New Orleans", "Chicago · United States", "UTC−6, summer −5"), ("Auckland", "New Zealand", "UTC+12, summer +13"), ("Port Moresby", "Papua New Guinea", "UTC+10")]


@screen("89c-zone-first", "Asked once, at Home, when the clock is first right and nobody has chosen a zone. With a position the nearest places with different hours stand first, each with its distance. Later leaves UTC, and Settings has the same page.", SET)
def zone_first(c):
    ui.title(c, "Time zone", ui.WITH_GPS, back=True)
    y = c.para(8, TOP + 8, "The clock is set. Which place has the same time as you? Summer time comes by itself.", 224)
    zones(c, y + 38, NEAR)
    # Behind them all the places there are, by their names.
    ui.scrollbar(c, 0, len(NEAR), len(NEAR) + 419, y + 38, BOT - y - 38)
    ui.field(c, 8, y + 6, 224, "", True, 26, ph="City or country")
    ui.bar(c, ("Use", {"default": True}), right=("Later",))


NEAR = [("London", "Britain (UK) · 82 km", "UTC, summer +1"), ("Paris", "France · 336 km", "UTC+1, summer +2"), ("Kaliningrad", "Russia · 1499 km", "UTC+2"),
        ("Algiers", "Algeria · 1613 km", "UTC+1"), ("Mariehamn", "Åland Islands · 1653 km", "UTC+2, summer +3")]


@screen("90-language", "Language and region. The radio region is here as well, because it follows the country.", SET)
def set_language(c):
    page(c, "Language", [("Language", None, "English"), ("Units", None, "km, °C"), ("Decimal sign", None, "1.5"), ("Radio region", "Sets the LoRa rules", "Europe 868")])


@screen("91-access", "Access. Each switch works alone.", SET)
def set_access(c):
    page(c, "Access", [("Large text", "Six rows instead of eight", False), ("Less movement", "No slides, whole pages, 15 fps", False), ("Speak the screen", "The focused item first. In English", False),
                       ("Speech volume", "Also while silent", .5), ("Speech rate", None, .4), ("Hold time", None, "0.5 s")])


@screen("92-updates", "Updates. Signed, from the website or from a file on the card. Nothing looks by itself before the owner wants it. The version before this one stays in the device, and can be had back.", SET)
def set_updates(c, focus=True):
    ui.title(c, "Updates", back=True)
    c.icon(I.png(I.HAND, 32), 8, 32)
    c.text(50, 34, "HandOS 0.1.0", "head")
    c.text(50, 54, "Nobody has looked yet", "small")
    c.rect(0, 76, W, 1)
    ui.row(c, 77, "Look by itself", "Once a day, on Wi-Fi", toggle=False)
    ui.row(c, 77 + ROW, "Early versions", "Newer, less tested", toggle=False)
    ui.row(c, 77 + 2 * ROW, "Go back to 0.0.9", "Keeps your data", chev=True)
    c.para(8, 86 + 3 * ROW, "Look now asks the card and the website of HandOS, which sees your internet address and nothing else of you.", 224, "ui", 16)
    ui.bar(c, ("Look now", {"default": focus}))


def update(c, state, version=None):
    """The head of the page, with what is said about updates."""
    ui.title(c, "Updates", back=True)
    c.icon(I.png(I.HAND, 32), 8, 32)
    c.text(50, 34, "HandOS 0.1.0", "head")
    c.text(50, 54, state, "small")
    c.rect(0, 76, W, 1)
    if version:
        c.text(8, 84, f"HandOS {version}", "head")


TRIED = "It takes some two minutes and a restart. If the new version does not start well, this one comes back."


@screen("92b-update-found", "An update in the folder Updates of the card. It is signed for this device, or it would not be offered. Two parts come one after the other, because the old version has to find its own part for apps if it comes back.", SET)
def update_found(c):
    update(c, "There is an update on the card", "0.2.0")
    c.text(8, 105, "Newer than this one · 4.7 MB", "small")
    c.para(8, 122, TRIED + " The part for your own apps follows from the same file, so leave it on the card.", 224, "ui", 16)
    ui.bar(c, ("Install", {"default": True}), right=("Look now",))


@screen("92c-update-installing", "The file was read once and checked before anything was erased. The version that runs is never written over.", SET)
def update_installing(c):
    update(c, "Installing…", "0.2.0")
    ui.progress(c, 8, 110, 180, .42, 11)
    c.text(232, 109, "42 %", "ui", align="r")
    c.para(8, 132, "Leave the card in and the device on. If the power goes, this version stays.", 224, "ui", 16)
    ui.bar(c)


@screen("92d-update-restart", "In place. The owner says when to restart, because something may be open.", SET)
def update_restart(c):
    update(c, "Restart to use the new version", "0.2.0")
    c.para(8, 108, "It is in place, and starts with the next restart. It is on trial for a minute then: leave the device on. If it does not start well, this version comes back.", 224, "ui", 16)
    ui.bar(c, ("Restart", {"default": True}))


@screen("92e-update-older", "An older version, or one that takes something away, is never put in place without saying so, and is asked about once more.", SET)
def update_older(c):
    update(c, "There is an update on the card", "0.0.9")
    c.text(8, 105, "Older than this one · 4.7 MB", "small")
    y = 122
    for words in ("What was mended since then will be broken again.", "Your own apps will not run with it until their part is there too."):
        c.icon(act("alert"), 8, y)
        y = max(c.para(32, y, words, 200, "ui", 16), y + 18) + 6
    c.para(8, y, TRIED, 224, "ui", 16)
    ui.bar(c, ("Install", {"default": True}), right=("Look now",))


@screen("92f-update-apps-wait", "The first part of an update runs, and the second is missing: the card was taken out, or the power went. Everything but the owner's own apps works.", SET)
def update_apps_wait(c):
    update(c, "The part for apps is missing", "0.1.0")
    y = c.para(8, 108, "HandOS itself is new and works, and nothing of yours is lost. Your own apps may not run until their part is there: put the file of this version on the card and look again.", 224, "ui", 16)
    ui.row(c, y + 8, "Go back to 0.0.9", "Keeps your data", chev=True)
    ui.bar(c, ("Look now", {"default": True}))


@screen("92g-update-no-key", "A build without a key, as everyone makes who builds HandOS. It cannot tell who signed a file, so it offers nothing.", SET)
def update_no_key(c):
    update(c, "Cannot install updates")
    y = c.para(8, 86, "This build knows no key for updates. It could not tell a real one from a forged one, so it installs none.", 224, "ui", 16) + 8
    c.para(8, y, "A new version comes from a computer, by USB.", 224, "ui", 16)
    ui.bar(c)


@screen("92h-update-online", "A new version on the website, with what is new in it. This much is signed too. The file comes only when the owner says so.", SET)
def update_online(c):
    update(c, "There is a newer version", "0.2.0")
    c.text(8, 105, "Newer than this one · 4.7 MB", "small")
    y = 122
    for words in ("Maps come twice as fast.", "An alarm also rings after a restart.", "Notes: a word is found in all of them at once."):
        y = c.para(8, y, words, 224, "ui", 16)
    ui.bar(c, ("Load", {"default": True}), right=("Look now",))


@screen("92i-update-loading", "It comes onto the card, and goes on where it was after a break or a restart of the network. Then it is a file on the card like any other, and the owner is asked.", SET)
def update_loading(c):
    update(c, "Loading onto the card…", "0.2.0")
    ui.progress(c, 8, 110, 180, .42, 11)
    c.text(232, 109, "42 %", "ui", align="r")
    c.para(8, 132, "You can leave this page. If Wi-Fi goes, it goes on later. Nothing is installed before you are asked.", 224, "ui", 16)
    ui.bar(c, ("Cancel", {}))


@screen("92j-update-go-back", "The version from before the last update lies in the other half of the memory. It is on trial like a new one.", SET)
def update_go_back(c):
    set_updates(c, focus=False)
    ui.dialog(c, "Go back to this version?", "HandOS 0.0.9. What was mended since then will be broken again.", [("Cancel", {"default": True}), ("Go back", {})], icon="alert")


def about_head(c):
    c.icon(I.png(I.HAND, 32), 8, 32)
    c.text(50, 34, "HandOS 0.1.0", "head")
    c.text(50, 54, "T-Deck Pro 1.1, audio model", "small")
    c.rect(0, 76, W, 1)


@screen("93-about", "About. What runs here, how much room is left, and where the guide is.", SET)
def set_about(c):
    ui.title(c, "About", back=True)
    about_head(c)
    rows = [("Build", "12"), ("Apps of your own", "Rune " + dict((n, v) for n, v, _ in licence_parts()[1])["rune"]), ("Running for", "3 days 4 h"), ("Inside", "3.4 MB free of 5.0 MB"),
            ("Card", "21 GB free of 32 GB"), ("Parts", "6 of 7 found")]
    for i, (a, v) in enumerate(rows):
        ui.row(c, 77 + i * ROWC, a, value=v, h=ROWC, chev=a == "Parts")
    y = 77 + len(rows) * ROWC + 8
    c.text(8, y, "The guide, to read on a computer or phone:", "small")
    c.text(8, y + 14, "timschmidt.github.io/handos", "smallb")
    ui.bar(c, "Licences", right=("Hardware test",))


@screen("93h-parts", "The board and every part it found, so that a missing one is no riddle.", SET)
def set_parts(c):
    ui.title(c, "Parts", back=True)
    about_head(c)
    parts = [("Display", "UC8253, 240 × 320", 1), ("Keyboard, touch", "TCA8418, CST328", 1), ("LoRa", "SX1262", 1), ("GPS", "MIA-M10Q", 1), ("Sound", "PCM5102A", 1), ("Motion", "BHI260AP", 1),
             ("Cellular", "Not fitted", 0)]
    for i, (a, b, on) in enumerate(parts):
        y = 77 + i * ROWC
        c.icon(act("check" if on else "remove"), 6, y + 4)
        c.text(28, y + 8, a)
        c.text(232, y + 9, b, "small", align="r")
        c.dots(8, y + ROWC - 1, 224)
    ui.bar(c)


def licence_parts():
    """The first ones of the list that the firmware shows."""
    import re
    here = Path(__file__).resolve().parents[2] / "crates/hand-about"
    rows = re.findall(r'name: "([^"]*)", version: "([^"]*)", licence: "([^"]*)"', (here / "src/list.rs").read_text())
    return here, rows


@screen("93b-licences", "Licences. Everything that the firmware is made of, HandOS first.", SET)
def set_licences(c):
    ui.title(c, "Licences", back=True)
    for i, (name, version, licence) in enumerate(licence_parts()[1][:9]):
        ui.row(c, TOP + i * ROW, name, licence, corner=version or None, bold=True, sel=i == 0)
    ui.scrollbar(c, 0, 9, len(licence_parts()[1]), h=9 * ROW)


@screen("93c-licence", "One licence, read like a book.", SET)
def set_licence(c):
    from px import F, wrap
    here, rows = licence_parts()
    name, _, licence = rows[0]
    ui.title(c, name, back=True)
    lines = [ln for p in (here / "texts/handos.txt").read_text().split("\n") for ln in (wrap(p, "ui", 224) or [""])]
    n = (BOT - TOP - 8) // 16
    for i, ln in enumerate(lines[:n]):
        c.text(8, TOP + 8 + i * 16, ln)
    # A page never begins with an empty line.
    pages, at = 0, 0
    while any(lines[at:]):
        while not lines[at]:
            at += 1
        pages, at = pages + 1, at + n
    c.rect(0, BOT, W, 1)
    c.frame(8, BOT + 9, 224, 6)
    c.rect(10, BOT + 11, ui.share(220, 1, pages), 2)
    c.text(8, BOT + 21, f"Page 1 of {pages}", "small")
    c.text(232, BOT + 21, licence, "small", align="r")


TESTS = ["Keys", "Touch", "Display", "Lights", "Sound", "Microphone", "Card", "Wi-Fi", "GPS", "Mesh radio", "Motion", "Battery",
         "Vibration", "USB", "Bluetooth"]


@screen("93d-hardware-test", "Hardware test. What was found about each part, kept over a restart. A part that nobody tried is not said to be good.", SET)
def hardware_test(c):
    ui.title(c, "Hardware test", back=True)
    c.text(8, TOP + 5, "Last tested on Thu 24 Dec", "small")
    found = dict.fromkeys(TESTS[:10], "Passed") | {"Microphone": "Not tried", "GPS": "Failed"}
    for i, name in enumerate(TESTS[:11]):
        ui.row(c, TOP + 20 + i * ROWC, name, value=found.get(name, "Not tried"), sel=i == 0, h=ROWC)
    ui.scrollbar(c, 0, 10, 15, y=TOP + 20, h=BOT - TOP - 20)
    ui.bar(c, "Test all", right=("Save to card",))


def test_step(c, name, words):
    from px import wrap
    ui.title(c, name, back=True)
    lines = wrap(words, "ui", 224)
    for i, ln in enumerate(lines):
        c.text(8, TOP + 8 + i * 16, ln)
    return TOP + 8 + len(lines) * 16 + 8


@screen("93e-hardware-keys", "The keys as they lie on the device. Each turns black when it was pressed.", SET)
def hardware_keys(c):
    test_step(c, "Keys", "Press every key once. It turns black. If touch fails too, hold ⌫ to leave.")
    rows = [[(k, 10) for k in "QWERTYUIOP"], [(k, 10) for k in "ASDFGHJKL⌫"], [("alt", 10)] + [(k, 10) for k in "ZXCVBNM$⏎"],
            [("shift", 15), ("mic", 15), ("", 40), ("sym", 15), ("shift", 15)]]
    for j, row in enumerate(rows):
        x = 10
        for k, n in row:
            w, y, on = n * 22 // 10 - 2, 100 + j * 30, k and k in "HANDOS"
            if on:
                c.rrect(x, y, w, 26, 3)
            else:
                c.frame(x, y, w, 26, 1, r=3)
            c.text(x + w // 2, y + (9 if len(k) > 1 else 8), k, "small" if len(k) > 1 else "uib", Wh if on else B, "c")
            x += n * 22 // 10
    ui.bar(c, "It fails", right=("Skip",))


@screen("93f-hardware-touch", "Touch. The finger wipes over fields; each that felt it turns black.", SET)
def hardware_touch(c):
    test_step(c, "Touch", "Wipe over all fields. They turn black.")
    for n in range(25):
        x, y = n % 5 * 48 + 2, 74 + n // 5 * 42 + 2
        if n < 8:
            c.rect(x, y, 44, 38)
        else:
            c.frame(x, y, 44, 38, 1)
    ui.bar(c, "It fails", right=("Skip",))


@screen("93g-hardware-card", "A part that answers by itself. It has passed when it has shown that it works.", SET)
def hardware_card(c):
    y = test_step(c, "Card", "Writes a small file, reads it again and deletes it. Your files stay as they are.")
    c.text(8, y, "128 kB written and read again", "uib")
    ui.bar(c, ("Done", {"default": True}))
    c.text(232, BOT + 13, "Passed", "uib", align="r")


@screen("93h-hardware-vibration", "The motor. Only the owner can tell whether it shakes, so nothing is asked before it was tried.", SET)
def hardware_vibration(c):
    y = test_step(c, "Vibration", "The motor shakes three times. Hold the device in your hand.")
    c.text(8, y, "Did you feel it?", "uib")
    ui.bar(c, "Play", "Yes", "No", right=("Skip",))


# -- Organiser -----------------------------------------------------------------
@screen("22b-pick-day", "Choosing a day. Arrows walk, letters do nothing, Enter takes it.", PIM)
def pick_day(c):
    import screens_apps as A
    A.event_edit(c)
    x, y, w = ui.dialog(c, "Choose a day", "", [("Today", {}), ("Cancel", {}), ("Use", {"default": True})], extra=156)
    c.icon(act("back"), x + 12, y - 4)
    c.icon(act("forward"), x + w - 28, y - 4)
    c.text(120, y, "December 2026", "uib", align="c")
    for i, d in enumerate("MTWTFSS"):
        c.text(x + 10 + i * 28 + 14, y + 18, d, "smallb", align="c")
    for n in range(42):
        d = n
        cx, cy = x + 10 + n % 7 * 28, y + 30 + n // 7 * 20
        if 1 <= d <= 31:
            on = d == 24
            if on:
                c.rrect(cx + 2, cy, 24, 18, 4)
            c.text(cx + 14, cy + 5, str(d), "uib" if on else "ui", Wh if on else B, "c")


@screen("22c-pick-time", "Choosing a time. Number keys type without alt; 930 is enough for 09:30.", PIM)
def pick_time(c):
    import screens_apps as A
    A.event_edit(c)
    x, y, w = ui.dialog(c, "Time", "", [("Cancel", {}), ("Use", {"default": True})], extra=84)
    for i, (a, v) in enumerate((("From", "11:30"), ("To", "13:00"))):
        c.text(x + 14, y + 6 + i * 32, a, "uib")
        ui.field(c, x + 70, y - 2 + i * 32, 72, v, i == 0, 26)
    ui.checkbox(c, x + 14, y + 64, False)
    c.text(x + 36, y + 66, "All day")
    c.text(x + w - 14, y + 7, "1 h 30 min", "small", align="r")


@screen("22d-next-day", "An end before the start is on the next day, and the sheet says so. So does the event then: 15:00 – 14:00 Fri.", PIM)
def next_day(c):
    import screens_apps as A
    A.event_edit(c)
    x, y, w = ui.dialog(c, "Time", "", [("Cancel", {}), ("Use", {"default": True})], extra=84)
    for i, (a, v) in enumerate((("From", "1500"), ("To", "1400"))):
        c.text(x + 14, y + 6 + i * 32, a, "uib")
        ui.field(c, x + 70, y - 2 + i * 32, 72, v, i == 1, 26)
    ui.checkbox(c, x + 14, y + 64, False)
    c.text(x + 36, y + 66, "All day")
    c.text(x + w - 14, y + 7, "23 h", "small", align="r")
    c.text(x + w - 14, y + 39, "next day", "small", align="r")


@screen("22f-days", "An event of whole days has no times, but a number of days. The line of the event then names the last one.", PIM)
def days(c):
    import screens_apps as A
    A.event_edit(c, "All day, to Fri 25 Dec")
    x, y, w = ui.dialog(c, "Time", "", [("Cancel", {}), ("Use", {"default": True})], extra=84)
    c.text(x + 14, y + 6, "Days", "uib")
    ui.field(c, x + 70, y - 2, 72, "2", True, 26)
    ui.checkbox(c, x + 14, y + 64, True)
    c.text(x + 36, y + 66, "All day")


@screen("22e-repeat", "A rule of one's own: how often, on which days, until when. Each change holds at once, and the sentence says all of it. For months and years the days give way to one line: the date, or the fourth or last of its weekday.", PIM)
def repeat(c):
    ui.title(c, "Repeat", back=True)
    c.text(8, 40, "Every", "smallb")
    ui.field(c, 70, 32, 48, "2", True, 24, sel=True)
    ui.popup(c, 130, 40, "weeks")
    c.dots(8, 58, 224)
    for i, d in enumerate("MTWTFSS"):
        ui.button(c, 8 + 32 * i, 62, 30, d, h=24, on=i in (0, 3))
    c.dots(8, 90, 224)
    c.text(8, 102, "Ends", "smallb")
    ui.popup(c, 70, 102, "25 Feb 2027")
    c.dots(8, 120, 224)
    c.para(8, 138, "Every 2 weeks on Mon, Thu, until 25 Feb 2027", 224, "uib", 16)
    c.text(8, 174, "It begins on Thu 24 Dec.", "small")
    ui.bar(c, "Done")


# Priya's card, as crates/hand-qr makes it: one number for each row.
PRIYA = """
    1fc3a657d1ac7f 105a8f50554641 17486c0809e25d 175714970ba55d 1748e29fe31c5d 1055c4117d2441 1fd5555555557f 00006ff1bba500
    1f7fecbf4f87aa 1ebf1e5ff2a402 084e39e42ce5bc 08951eda805330 06561c3c036bb7 0e17e69af3b42d 14780428640806 1d8890320ebb32
    05d50e96e16d3e 0408a671d3840e 03d189ac046708 113a29da9e9ce1 0b501e1eaba51c 1983e693d38615 00e5fca2cc2826 0eb164baac7398
    19fee71f2383f9 0b151471f00f12 175678353f3550 17135eb1f8dd10 03f70e1f63a5fc 141ac6bcf0a6db 1bd30a8b7d2236 1b05ac42cadf2a
    07550499638190 14b4a6eedb0db2 14d3018197353c 1100af0cd616b3 19532c19e3a492 0610ce2e51a751 07f4c251b52a1e 008543f44c7bba
    14dee498c74112 1e0916aee9b63e 1be5fec1b72898 0c1796001a7d70 027725bf0badf3 00108071e08711 1fd688756c0b5a 1049b131cdd31b
    1757089f0743f8 175026b8f82dd4 175549d714ee35 10596d4b16de0a 1fd24e38692f98
""".split()


@screen("24d-share", "A contact as a QR code. The camera of a phone reads it from the paper, and nothing is sent.", PIM)
def contact_share(c):
    ui.title(c, "Share", back=True)
    side = len(PRIYA)
    dot = 212 // (side + 6)
    x0, y0 = (W - dot * side) // 2, 24 + 3 * dot
    for y, row in enumerate(PRIYA):
        for x in range(side):
            if int(row, 16) >> (side - 1 - x) & 1:
                c.rect(x0 + x * dot, y0 + y * dot, dot, dot)
    y = y0 + dot * (side + 3)
    c.text(120, y, "Priya Devi", "uib", align="c")
    c.para(8, y + 16, "Point the camera of a phone at it. It offers to keep the contact.", 224, "small", 13)
    ui.bar(c, "Done", right=("Save to card",))


@screen("24b-contact-edit", "Editing a contact. Arrows go from field to field; empty ones cost nothing.", PIM)
def contact_edit(c):
    ui.title(c, "Edit contact", back=True)
    rows = [("Given", "Priya"), ("Family", "Devi"), ("Company", "Lindqvist Instruments"), ("Mobile", "+44 555 0163"), ("Email", "priya@example.org"), ("Mesh", "a41f 09c2 77be"), ("Note", "Has the spare 18650s.")]
    for i, (a, v) in enumerate(rows):
        y = TOP + 6 + i * 32
        c.text(8, y + 9, a, "smallb")
        ui.field(c, 70, y, 162, v, i == 0, 26)
    y = TOP + 6 + 7 * 32
    c.text(8, y + 9, "Birthday", "smallb")
    ui.popup(c, 74, y + 9, "3 March")
    ui.bar(c, "Done", "icon:trash", right=(("icon:star", {"on": True}), "pop:Friends"))


@screen("24c-birthday", "Choosing a birthday. It has no year, and None takes it away.", PIM)
def birthday(c):
    contact_edit(c)
    x, y, w = ui.dialog(c, "Choose a day", "", [("None", {}), ("Cancel", {}), ("Use", {"default": True})], extra=156)
    c.icon(act("back"), x + 12, y - 4)
    c.icon(act("forward"), x + w - 28, y - 4)
    c.text(120, y, "March", "uib", align="c")
    for d in range(1, 32):
        cx, cy = x + 10 + (d - 1) % 7 * 28, y + 30 + (d - 1) // 7 * 20
        on = d == 3
        if on:
            c.rrect(cx + 2, cy, 24, 18, 4)
        c.text(cx + 14, cy + 5, str(d), "uib" if on else "ui", Wh if on else B, "c")


@screen("25b-task-edit", "Editing a task. The same page as an event, with what a task has.", PIM)
def task_edit(c):
    ui.title(c, "Task", back=True)
    ui.field(c, 8, TOP + 8, 224, "Reply to Marina", True, 28)
    y = TOP + 42
    for a, v in (("Due", "Thu 24 Dec"), ("Priority", "2"), ("Repeat", "Never"), ("Remind", "Never")):
        c.text(8, y + 8, a, "smallb")
        ui.popup(c, 70, y + 8, v)
        c.dots(8, y + 26, 224)
        y += 28
    c.text(8, y + 8, "Notes", "smallb")
    c.para(70, y + 8, "Say yes to the photos, and ask for the big ones.", 162, lead=15)
    ui.bar(c, "Done", "icon:trash", right=("pop:Home",))


@screen("28-agenda", "Agenda. Days with something in them, one after the other; empty days are skipped.", PIM)
def agenda(c):
    ui.title(c, "Agenda")
    names, y, first = "Mon Tue Wed Thu Fri Sat Sun".split(), TOP, True
    for d in range(story.DAY, 60):
        ev = story.events(d)
        if not ev:
            continue
        if y + 20 + ROWC > BOT:
            break
        day = names[(d - 21) % 7] + (f" {d} Dec" if d < 32 else f" {d - 31} Jan")
        y = ui.section(c, y, "Today, " + day if d == story.DAY else day)
        for _, a, _, what, place, *_ in ev:
            if y + ROWC > BOT:
                break
            if first:
                c.rect(0, y, W, ROWC)
            ink = Wh if first else B
            c.text(8, y + 8, story.hm(a), "smallb", ink)
            c.text(48, y + 7, what, "ui", ink, w=184)
            y, first = y + ROWC, False
    ui.bar(c, "New", "Today", right=("pop:Agenda",))


# -- Communication -------------------------------------------------------------
@screen("32b-channels", "Channels. The lock says that a key protects it; everyone can read the others. New and Join are there only with a radio that sends.", COM)
def channels(c):
    ui.title(c, "Mesh nodes", back=True)
    ui.tabs(c, TOP, ("Heard", "Map", "Channels"), 2)
    for i, (a, b, t, lock) in enumerate((("Public", "Everyone can read this · quiet", "08:20", 0), ("Ridge group", "Private · 4 people", "10:39", 1), ("Harbour watch", "Private · 11 people", "Tue", 1))):
        y = TOP + 26 + i * 34
        ui.row(c, y, a, b, h=34, corner=t)
        if lock:
            c.icon(I.status("lock"), 220, y + 17)
    ui.bar(c, "New", "Join…", right=("pop:MeshCore",))


def mesh_radio(c, *values):
    ui.title(c, "LoRa mesh", back=True)
    for y, name, value in zip((42, 74, 106), ("Region", "Network", "Name"), values):
        c.text(8, y, name, "smallb")
        if name == "Name":
            ui.field(c, 74, 97, 158, value, h=26)
        elif value == "None":
            c.text(74, y, value)
        else:
            ui.popup(c, 74, y, value)
    c.rect(0, 136, W, 1)


@screen("10h-mesh", "The mesh radio, where it can send. The region sets where it sends, how loud and for how long; the networks are those that people use there.")
def mesh(c):
    mesh_radio(c, "Europe 868", "EU, UK", "Heron")
    c.text(8, 150, "869.618 MHz, up to 22 dBm")
    c.text(8, 168, "Sends at most 6 min in an hour")
    c.para(8, 190, "All radios of a network need the same one. Announce tells the others your name.", 224, "small", 13)
    ui.bar(c, "Announce", right=("My code",))


@screen("10i-mesh-no-region", "Before a region is chosen. It listens, and nothing is sent.")
def mesh_no_region(c):
    mesh_radio(c, "Not set", "None", "Heron")
    c.para(8, 148, "Nothing is sent before you choose a region.", 224)
    ui.bar(c, ("Announce", {"disabled": True}), right=("My code",))


@screen("35b-new-channel", "A new channel. Its key is made here, by chance.", COM)
def new_channel(c):
    ui.title(c, "New channel", back=True)
    c.text(8, 32, "Name", "smallb")
    ui.field(c, 8, 46, 224, "Climbers", True, 26)
    c.para(8, 82, "It gets a key of its own. Only who has the key can read it: invite them from its page.", 224, "small", 13)
    ui.bar(c, ("Make", {"default": True}))


@screen("35c-join", "Joining a channel by what somebody has sent or read out: a link, a key, or a name with a # that everybody may use. A link may also be that of a person.", COM)
def join(c):
    ui.title(c, "Join a channel", back=True)
    c.text(8, 32, "Link or key", "smallb")
    ui.field(c, 8, 46, 224, "#hikers", True, 26)
    c.text(8, 82, "Name", "smallb")
    ui.field(c, 8, 96, 224, "", h=26, ph="a link has one")
    c.para(8, 132, "A link from a code, or a key of 32 digits. A name like #hikers is open to all who know it.", 224, "small", 13)
    ui.bar(c, ("Join", {"default": True}))


# The link of the channel, as crates/hand-qr makes it: one number for each row.
RIDGE_GROUP = """
    1fcdd2fc7f 104ef09e41 1755f0e35d 17532c5e5d 175672a15d 1050251241 1fd555557f 001331e100 17cb4d787c 0313f2258a
    1c780cc617 080d94d723 14e74c7e77 059443a108 18e6e58367 1008a7e2a3 03d6fd2bdf 04bbe2fc28 14f034c7af 080ee5f093
    1dc8b80a5e 171757f12c 1ccdfc125b 069d7586c2 0a52ec087d 1d3fb37d80 13d208dfa3 110091d6b3 177a98dff5 001c53e31a
    1fc6759157 105d54c110 17558f4bff 1750a2b5f3 175ebd122b 104886b579 1fd7285e37
""".split()


@screen("35d-invite", "The key of a channel as a QR code. MeshCore's app for telephones reads it, too.", COM)
def invite(c):
    ui.title(c, "Invite", back=True)
    side = len(RIDGE_GROUP)
    dot = 212 // (side + 6)
    x0, y0 = (W - dot * side) // 2, 24 + 3 * dot
    for y, row in enumerate(RIDGE_GROUP):
        for x in range(side):
            if int(row, 16) >> (side - 1 - x) & 1:
                c.rect(x0 + x * dot, y0 + y * dot, dot, dot)
    y = y0 + dot * (side + 3)
    c.text(120, y, "Ridge group", "uib", align="c")
    c.para(8, y + 16, "Whoever scans it can read and write here.", 224, "small", 13)
    ui.bar(c, "Done", right=("Copy link",))


def node(c, name, line):
    ui.title(c, name, back=True)
    c.text(8, 30, line, "small")
    c.rect(0, 46, W, 1)


def way(c, y, line):
    c.text(8, y, "Way", "smallb")
    return c.para(60, y, line, 172, lead=14) + 4


@screen("32e-node", "The way to somebody, and how well each step of it was heard, there and back.", COM)
def node_way(c):
    node(c, "Sam Bright", "Companion · 2 min ago")
    y = way(c, 56, "2 hops: Ridge Repeater, Mill Lane")
    c.dots(8, y, 224)
    y += 10
    c.text(8, y, "Trace", "smallb")
    c.text(60, y, "There and back:", "small")
    for i, (a, v) in enumerate((("Ridge Repeater", "7.50 dB"), ("Pier Room", "−3.50 dB"), ("Ridge Repeater", "−2.75 dB"), ("Back here", "6.50 dB"))):
        c.text(60, y + 14 + i * 13, a, "small")
        c.text(232, y + 14 + i * 13, v, "small", align="r")
    ui.bar(c, "Message", right=("Trace",))


@screen("32f-room", "A room, which keeps what people write and hands it to whoever comes later. It lets in who knows the word, and says nothing to a wrong one.", COM)
def room(c):
    node(c, "Pier Room", "Room server · 14 min ago")
    c.text(8, 56, "Login", "smallb")
    c.text(60, 56, "No answer. Password?")
    ui.field(c, 8, 72, 156, "", True, 26, ph="Password")
    ui.button(c, 172, 72, 60, "Log in")
    c.dots(8, 112, 224)
    way(c, 122, "1 hop: Ridge Repeater")
    ui.bar(c, right=("Trace",))


@screen("32g-repeater", "A repeater that one may ask how it is.", COM)
def repeater(c):
    node(c, "Ridge Repeater", "Repeater · 1 min ago")
    c.text(8, 56, "Login", "smallb")
    c.text(60, 56, "Logged in as admin")
    c.text(60, 74, "4.08 V · on for 12 days", "small")
    c.text(60, 87, "heard 41822 · sent 18907", "small")
    c.dots(8, 104, 224)
    way(c, 114, "direct")
    ui.bar(c, "Status", right=("Trace",))


@screen("33b-recent", "Recent calls (4G model). Missed ones are bold and say so.", COM)
def recent(c):
    ui.title(c, "Phone", ui.ON_4G)
    ui.tabs(c, TOP, ("Keypad", "Recent", "Contacts"), 1)
    for i, (a, b, t, missed) in enumerate((("Priya Devi", "Out · 6 min", "09:12", 0), ("+44 555 0190", "Missed", "Wed", 1), ("Hut warden", "In · 2 min", "Tue", 0), ("Café Lindqvist", "Out · 1 min", "Mon", 0))):
        ui.row(c, TOP + 26 + i * 34, a, b, h=34, corner=t, icon="call", bold=bool(missed))
    ui.bar(c, "icon:call|Call", "SMS")


# -- Tools ---------------------------------------------------------------------
@screen("28b-nothing-planned", "An agenda with nothing in it.", PIM)
def nothing_planned(c):
    ui.title(c, "Agenda")
    ui.empty(c, "calendar", "Nothing planned", "What lies ahead is listed here, day by day.")
    ui.bar(c, "New", "Today", right=("pop:Agenda",))


CATEGORIES = ("Home", "Workshop", "Ideas", "Hut")


@screen("29-categories", "Categories, from the last line of each list of them. Enter takes one, as the list would; the menu renames and deletes. What was in a deleted one stays and has none.", PIM)
def categories(c):
    ui.title(c, "Categories", back=True)
    for i, name in enumerate(CATEGORIES):
        ui.row(c, TOP + i * ROW, name, sel=i == 2)
    ui.bar(c, "New", "icon:menu")


@screen("29b-category-name", "One sheet names all there is to name: categories, files, places.", PIM)
def category_name(c):
    categories(c)
    x, y, w = ui.dialog(c, "Rename", "", [("Cancel", {}), ("Done", {"default": True})], extra=30)
    ui.field(c, x + 12, y - 2, w - 24, "Ideas", True, 26)


@screen("61b-alarms", "Alarms. The switch keeps an alarm for later; events ring by themselves and are not listed.", TOOL)
def alarms(c):
    ui.title(c, "Clock")
    ui.tabs(c, TOP, ("World", "Alarm", "Timer", "Watch"), 1)
    for i, (t, a, b, on) in enumerate((("07:00", "Ridge walk", "Sat 26 Dec", True), ("06:45", "Work", "Mon to Fri", False), ("08:30", "Water the plants", "Sun", False))):
        y = TOP + 26 + i * 44
        c.text(8, y + 12, t, "num24")
        c.text(84, y + 11, a, "uib" if on else "ui", w=112)
        c.text(84, y + 26, b, "small")
        ui.switch(c, 204, y + 15, on)
        c.dots(8, y + 43, 224)
    ui.bar(c, "Add")


@screen("61c-timer", "Timer. A tap on a length starts it; Other takes any up to a day. It rings like an alarm, also in standby.", TOOL)
def timer(c):
    ui.title(c, "Clock")
    ui.tabs(c, TOP, ("World", "Alarm", "Timer", "Watch"), 2)
    c.text(120, 70, "04:12", "num72", align="c")
    ui.progress(c, 8, 146, 224, .16)
    c.text(8, 160, "of 5 min", "small")
    c.text(232, 160, "rings 10:45", "small", align="r")
    for i, s in enumerate(("1 min", "3 min", "5 min", "10 min", "20 min", "60 min")):
        ui.button(c, 8 + i % 3 * 76, 188 + i // 3 * 42, 72, s, h=34)
    ui.bar(c, ("icon:pause|Pause", {}), "Reset", right=("Other…",))


def alarm_page(c, name, rows, days, note):
    """One alarm. The chips are Monday to Sunday; `days` are those it rings on."""
    ui.title(c, "Alarm", back=True)
    ui.field(c, 8, TOP + 8, 224, name, True, 28)
    y = TOP + 42
    for a, v, choice in rows:
        c.text(8, y + 8, a, "smallb")
        if choice:
            ui.popup(c, 70, y + 8, v)
        else:
            c.text(81, y + 8, v)
        c.dots(8, y + 26, 224)
        y += 28
    for i, d in enumerate("MTWTFSS"):
        ui.button(c, 9 + i * 32, y + 4, 30, d, on=i in days)
    c.dots(8, y + 34, 224)
    ui.row(c, y + 35, "On", note, toggle=True)
    ui.bar(c, "Done", "icon:trash")


@screen("61e-alarm-edit", "One alarm. A row opens it, the switch in the list does not. The seven letters are the days it comes back on; with none it rings once, on its day. All is kept at once, and what is deleted comes back with Undo.", TOOL)
def alarm_once(c):
    alarm_page(c, "Ridge walk", (("Time", "07:00", 1), ("Day", "Sat 26 Dec", 1), ("Repeat", "Never", 1)), (), "Rings in 1 day 20 h")


@screen("61f-alarm-days", "An alarm that comes back. Instead of a day to choose it says when it rings next.", TOOL)
def alarm_days(c):
    alarm_page(c, "Work", (("Time", "06:45", 1), ("Next", "Fri 25 Dec", 0), ("Repeat", "Mon to Fri", 1)), range(5), "Rings in 20 h 4 min")


@screen("61g-no-alarms", "No alarm yet. It says when one can be relied on.", TOOL)
def no_alarms(c):
    ui.title(c, "Clock")
    ui.tabs(c, TOP, ("World", "Alarm", "Timer", "Watch"), 1)
    c.icon(I.png(I.APPS["clock"], 32), 104, 62)
    c.text(120, 142, "No alarms", "head", align="c")
    for i, ln in enumerate(("They ring in standby too, but not", "while the device is switched off.")):
        c.text(120, 168 + 18 * i, ln, "ui", align="c")
    ui.bar(c, "Add")


@screen("61h-city-menu", "The menu of the world clock is about the city in focus. A hold on a city, a tap, or Enter opens it as well.", TOOL)
def city_menu(c):
    import screens_apps as A
    A.clock(c, sel=1)
    ui.menu(c, ((("Add a city", "N"),), (("Move up", "U"), ("Move down", "D"), ("Delete city", "T"))), sel=0)


@screen("61i-city", "Adding a city to the world clock: the list of the time zones, with the same search.", TOOL)
def city(c):
    ui.title(c, "Add a city", back=True)
    zones(c, TOP + 38, [("Kolkata", "India", "UTC+5:30")])
    ui.field(c, 8, TOP + 6, 224, "kolk", True, 26)
    ui.bar(c, ("Add", {"default": True}))


@screen("61j-timer-length", "Any length for the timer: minutes, or hours and minutes with a colon.", TOOL)
def timer_length(c):
    timer(c)
    x, y, w = ui.dialog(c, "Timer", "", [("Cancel", {}), ("Start", {"default": True})], extra=46)
    c.text(x + 14, y + 6, "Minutes", "uib")
    ui.field(c, x + 80, y - 2, 72, "45", True, 26)
    c.text(x + 14, y + 34, "1:30 is one hour and a half.", "small")


@screen("61d-watch", "Stopwatch. Tenths stand still until it stops: the panel shows five steps a second.", TOOL)
def watch(c):
    ui.title(c, "Clock")
    ui.tabs(c, TOP, ("World", "Alarm", "Timer", "Watch"), 3)
    c.text(120, 70, "03:27", "num72", align="c")
    c.text(120, 142, "4 tenths", "small", align="c")
    for i, (n, a, b) in enumerate((("3", "1:06.8", "3:27.4"), ("2", "1:11.2", "2:20.6"), ("1", "1:09.4", "1:09.4"))):
        y = 164 + i * ROWC
        c.dots(8, y, 224)
        c.text(8, y + 9, n, "smallb")
        c.text(120, y + 8, a, "ui", align="r")
        c.text(232, y + 9, b, "small", align="r")
    ui.bar(c, ("Go on", {"default": True}), "Reset")


@screen("63b-logins", "Logins. A row opens the entry; Copy takes the password for one minute and then forgets it.", TOOL)
def logins(c):
    ui.title(c, "Vault")
    ui.tabs(c, TOP, ("Codes", "Logins", "Keys"), 1)
    for i, (a, b) in enumerate((("Attic", "root"), ("Bank", "7741 0098"), ("Forge", "me@example.org"), ("Hut booking", "heron"), ("Mail", "me@example.org"), ("Wi-Fi at the café", "Harbour Guest"))):
        ui.row(c, TOP + 26 + i * 34, a, b, h=34, sel=i == 0, bold=True, chev=True)
    ui.bar(c, "Copy", "New", right=("icon:lock|Lock",))


@screen("63c-keys", "Keys for SSH and signing. The private half leaves the device only sealed, in a backup or an export of the vault.", TOOL)
def keys(c):
    ui.title(c, "Vault")
    ui.tabs(c, TOP, ("Codes", "Logins", "Keys"), 2)
    for i, (a, b) in enumerate((("handos", "ED25519 · used by attic, build"), ("old laptop", "RSA 3072 · not used"))):
        ui.row(c, TOP + 26 + i * 34, a, b, h=34, sel=i == 0, bold=True, chev=True)
    ui.bar(c, "Copy", "New", right=("icon:lock|Lock",))


@screen("65-sensors", "Sensors. Numbers above, the last 30 s below. Thick is X, thin is Y, dotted is Z.", TOOL)
def sensors(c):
    ui.title(c, "Sensors")
    ui.tabs(c, TOP, ("Motion", "Steps", "Light", "Radio"), 0)
    for i, (a, v) in enumerate((("X", "0.12"), ("Y", "−0.31"), ("Z", "0.94"))):
        c.text(8 + i * 78, 58, a, "smallb")
        c.text(8 + i * 78, 72, v, "num24")
    c.text(8, 106, "in g · tilted 18° to the left", "small")
    chart(c, story.MOTION, -128, 128)
    c.text(8, 270, "30 s ago", "small")
    c.text(232, 270, "Now", "small", align="r")
    ui.bar(c, "Hold", "Level", right=("Test…",))


def chart(c, lines, low, high, y0=122, h=142):
    """Lines of 224 values from the left: the first thick, the second thin,
    the third dotted."""
    c.frame(8, y0, 224, h)
    c.dots(8, y0 + h // 2, 224)
    for k, v in enumerate(lines):
        last = None
        for i, q in enumerate(v):
            y = y0 + h - 2 - ui.share(h - 3, max(0, min(high, q) - low), high - low)
            if k < 2 or i % 3 == 0:
                a, b = sorted((y if last is None or k == 2 else last, y))
                c.rect(8 + i, a, 1, b - a + (2 if k == 0 else 1))
            last = y


# -- Media ---------------------------------------------------------------------
@screen("70b-library", "The music library. Albums first; a row plays from there.", MED)
def library(c, sel=0):
    ui.title(c, "Library", back=True)
    for i, (a, b, n) in enumerate((("Lowlands", "The Paper Lanterns", "11"), ("Night Ferry", "Ida Holm", "9"), ("Peat and Salt", "The Paper Lanterns", "12"), ("Radio Plays", "Various", "24"), ("Small Hours", "Trio Vesper", "8"))):
        ui.row(c, TOP + i * ROW, a, b, value=n, sel=i == sel, bold=True)
    ui.bar(c, ("icon:play|Play", {}), "Shuffle", right=("pop:Albums",))


@screen("70c-queue", "What plays next. A row plays at once.", MED)
def queue(c):
    ui.title(c, "Queue", back=True)
    for i, a in enumerate(("Harbour Light", "Reeds", "Slow Weather", "The Long Pier", "Salt Road", "Lantern Walk", "Heron", "Low Water", "Bells over Fog", "Ferry Song", "Home by Ten")):
        ui.row(c, TOP + i * ROWC, a, value=str(i + 1), sel=i == 2, h=ROWC)
    ui.bar(c, "Library", right=("icon:repeat",))


VIEWS = ("Albums", "Artists", "Songs", "Playlists")


@screen("70d-library-views", "The library's four views, from the trigger at the bottom right.", MED)
def library_views(c):
    library(c, None)
    ui.menu(c, [[(v, None) for v in VIEWS]], corner=True, mark=0)


@screen("70e-artists", "Artists. A row opens the albums; Play takes everything by them.", MED)
def artists(c):
    ui.title(c, "Library", back=True)
    for i, (a, n) in enumerate((("Ida Holm", 9), ("The Paper Lanterns", 23), ("Trio Vesper", 8), ("Various", 24))):
        ui.row(c, TOP + i * ROW, a, f"{n} songs", sel=i == 0, bold=True, chev=True)
    ui.bar(c, ("icon:play|Play", {}), "Shuffle", right=("pop:Artists",))


@screen("70f-album", "An album. Enter or a tap plays from that song on.", MED)
def album(c):
    ui.title(c, "Lowlands", back=True)
    for i, (a, t) in enumerate(ALBUM):
        ui.row(c, TOP + i * ROWC, a, value=t, sel=i == 0, h=ROWC)
    ui.bar(c, ("icon:play|Play", {}), "Shuffle")


ALBUM = (("Harbour Light", "3:12"), ("Reeds", "2:58"), ("Slow Weather", "4:15"), ("The Long Pier", "5:02"), ("Salt Road", "3:37"), ("Lantern Walk", "4:41"), ("Heron", "2:20"), ("Low Water", "6:08"), ("Bells over Fog", "3:49"), ("Ferry Song", "3:05"), ("Home by Ten", "4:26"))


@screen("70g-songs", "All songs by name. Play goes on through the list.", MED)
def songs(c):
    ui.title(c, "Library", back=True)
    for i, (a, t) in enumerate(sorted(ALBUM, key=lambda s: s[0].removeprefix("The "))[:8]):
        ui.row(c, TOP + i * ROW, a, "The Paper Lanterns", value=t, sel=i == 0, bold=True)
    ui.scrollbar(c, 0, 8, len(ALBUM))
    ui.bar(c, ("icon:play|Play", {}), "Shuffle", right=("pop:Songs",))


@screen("70h-playlists", "Playlists: the M3U files in the folders Playlists and Music of the card, or outside of any folder.", MED)
def playlists(c):
    ui.title(c, "Library", back=True)
    for i, a in enumerate(("Evening", "Long drives", "Rain")):
        ui.row(c, TOP + i * ROWC, a, sel=i == 0, h=ROWC)
    ui.bar(c, ("icon:play|Play", {}), right=("pop:Playlists",))


@screen("70k-to-playlist", "A song goes into a playlist, or into a new one. What came of it is said on the page before.", MED)
def to_playlist(c):
    ui.title(c, "Add song", back=True)
    for i, (a, im) in enumerate((("New playlist", "add"), ("Evening", "file"), ("Long drives", "file"), ("Rain", "file"))):
        ui.row(c, TOP + i * ROWC, a, icon=im, sel=i == 0, h=ROWC)


LYRICS = ("The barges wait on the slack of the tide", "And nobody asks for the hour", "", "Slow weather, come over the hill", "Slow weather, lie down on the mill", "There is bread in the oven and oil in the lamp", "And the boat can stay where it will", "", "My father could tell by the smoke", "Which way the morning would turn", "I only know how the kettle sounds")


@screen("70l-lyrics", "The words of the song. They stand still while they are sung; the mark shows the line, and the page turns at its last one.", MED)
def lyrics(c):
    ui.title(c, "Slow Weather", back=True)
    y = TOP + 8
    for i, a in enumerate(LYRICS):
        part = ui.wrap(a, "ui", 222) or [""]
        if y + len(part) * 18 > BOT:
            break
        if i == 3:
            c.rect(2, y - 3, 4, 16)
        for k, l in enumerate(part):
            c.text(10, y + k * 18, l, "ui")
        y += len(part) * 18
    ui.bar(c, ("icon:pause|Pause", {}))


@screen("70m-no-lyrics", "A song without words that the player can find.", MED)
def no_lyrics(c):
    ui.title(c, "The Long Pier", back=True)
    ui.empty(c, "music", "No lyrics", "Put a file with the name of the\nsong and the ending .lrc beside it.")
    ui.bar(c, ("icon:pause|Pause", {}))


@screen("70n-speed", "How fast the songs go, with the pitch kept. Any other speed than the song's own stands below the line.", MED)
def speed(c):
    music(c)
    c.text(120, 237, "1.5×", "small", align="c")
    ui.menu(c, [[(a, None) for a in ("0.5×", "0.75×", "0.9×", "1×", "1.1×", "1.25×", "1.5×", "2×")]], corner=True, sel=6, mark=6)


def finding(c, head, line, action, part=None):
    """The library while it is not there yet."""
    ui.title(c, "Library", back=True)
    im = ui.app_icon("music")
    c.icon(im, 120 - im.width // 2, 62)
    c.text(120, 142, head, "head", align="c")
    c.text(120, 168, line, "ui", align="c")
    if part is not None:
        ui.progress(c, 40, 190, 160, part, 9)
    w = max(90, ui.F["ui"].width(action) + 34)
    ui.button(c, 120 - w // 2, 212, w, action, default=True, h=30)
    ui.bar(c, ("icon:play|Play", {"disabled": True}), ("Shuffle", {"disabled": True}), right=("pop:Albums",))


@screen("70i-looking", "The first look over the card. Music plays on meanwhile, and the device can be used.", MED)
def looking(c):
    finding(c, "Looking for music", "214 songs found", "Stop")


@screen("70j-sorting", "All songs are read; now the lists are put in order.", MED)
def sorting(c):
    finding(c, "Sorting the library", "64 %", "Stop", .64)


@screen("71b-recordings", "Recordings. Each has its length and its marks; a voice note says where it belongs.", MED)
def recordings(c):
    ui.title(c, "Recorder")
    for i, (a, b, t) in enumerate((("Gate antenna", "1:12 · in the note Antenna lengths", "Wed"), ("Tide table reading", "14:03 · 3 marks", "Sat"), ("Choir, second half", "48:20 · 5 marks", "7 Dec"))):
        ui.row(c, TOP + i * ROW, a, b, corner=t, sel=i == 0, bold=True)
    c.text(8, BOT - 16, "Left on card: 12 days", "small")
    ui.bar(c, ("icon:record|Record", {}), "icon:play", right=("icon:share|Send",))


@screen("72b-books", "Books. The last one read is on top; the bar shows how far.", MED)
def books(c):
    ui.title(c, "Reader")
    for i, (a, b, p) in enumerate((("The Glass Ferry", "I. Marrow", 31), ("Knots for Cold Hands", "P. Oduya", 72), ("A Field Guide to Fog", "S. Lindqvist", 8), ("The Peat Atlas", "Several hands", 0))):
        y = TOP + i * 40
        if i == 0:
            c.rect(0, y, W, 40)
        ink = Wh if i == 0 else B
        c.text(8, y + 10, a, "uib", ink, w=150)
        c.text(8, y + 25, b, "small", ink)
        c.text(232, y + 10, f"{p} %" if p else "New", "small", ink, "r")
        if p and i:
            ui.progress(c, 168, y + 25, 64, p / 100, 6)
        elif p:
            c.frame(168, y + 25, 64, 6, 1, Wh)
            c.rect(170, y + 27, ui.share(60, p, 100), 2, Wh)
        if i:
            c.dots(8, y + 39, 224)
    ui.bar(c, "Read", right=("pop:Last read",))


@screen("73b-pictures", "Pictures. Three across, in black and white; the open picture gets the greys.", MED)
def pictures_list(c):
    ui.title(c, "Pictures")
    for i in range(9):
        x, y = 6 + i % 3 * 77, TOP + 6 + i // 3 * 86
        for v in range(74):
            for u in range(74):
                if story.thumb(i, u, v):
                    c.im.putpixel((x + u, y + v), B)
        if i == 0:
            c.frame(x - 3, y - 3, 80, 80, 2)
        c.text(x + 37, y + 77, ("ridge.jpg", "hut.jpg", "pier.jpg", "gate.jpg", "fog.jpg", "map.png", "boat.jpg", "snow.jpg", "tide.png")[i], "small", align="c")
    ui.scrollbar(c, 0, 3, 5)
    ui.bar(c, "Open", "icon:trash", right=("pop:Card",))
