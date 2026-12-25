# HandOS design packet

The look and behaviour of HandOS on the LilyGO T-Deck Pro: 240 × 320 pixels, 3.1 inch e-paper, touch and a 35-key keyboard.

Open `index.html` for every screen with its note. This file holds the rules behind them.

![Four screens on the device](sheets/device.png)

All names, places, numbers, keys and codes in the screens are invented. `tools/story.py` holds what the screens have in common, so that they agree: it is Thursday 24 December 2026, 10:41, on an audio model with three unread messages, mesh and Wi-Fi on. Where a screen shows another state, its note says so.

## What is here

- `tokens.toml`: sizes, fills and timings. The generator and the firmware's `hand-ui` crate both read it.
- `screens/`: 86 screens at native size, plus `index.json` with their notes. They are the golden images of the firmware's tests: `crates/hand-apps/tests/golden.rs` compares every screen that is built with them, pixel for pixel.
- `sheets/`: overview, components, type and fills, icons, keyboard, navigation, device view.
- `icons/`: 25 app icons (32 px), 35 action icons (16 px), 15 status icons (12 px). App and action icons are SVG and 1-bit PNG.
- `logo/`: the mark as SVG, a simplified small mark, and PNGs from 16 to 512 px.
- `fonts/`: Spleen (BSD-2-Clause) for the terminal.
- `tools/`: the generator. `python3 tools/build.py` redraws everything and fails if a screen has the wrong size or a forbidden grey. It needs Python 3.11 or later, Pillow, the DejaVu and Fira Sans fonts, and Inkscape for three of the sheet PNGs.

## Principles

1. **One glance, one action.** The common thing on each screen needs one tap or one key. Palm OS counted taps; so do we.
2. **Paper first.** The image is still most of the time. Nothing moves unless the owner moved it or it carries news.
3. **Every action has a key and a touch.** Neither is a fallback for the other.
4. **Say what is true.** "Heard by Ridge Repeater", not a tick with a meaning to learn. Estimates name what they assume.
5. **Nothing to save.** Closing keeps the work. Undo and a 30-day Trash replace "are you sure", except where something leaves the device or cannot come back.
6. **Radios are visible.** What transmits, and what it costs, is never more than one gesture away.

## Screen layout

From top to bottom:

- **Title bar, 22 px.** A black tab with the app or record name, a 2 px rule, status at the right. Tap the tab for the menu, hold it for the app switcher. In a detail view the tab starts with a back arrow, which has its own 34 px target. The status area is one target and opens the quick panel.
- **Content, 264 px.** This number divides evenly into 8 rows of 33, 11 compact rows of 24, or 4 launcher rows of 66, so lists never show a cut row.
- **Command bar, 34 px.** At most three actions at the left, a view or category choice at the right. Always at the bottom, next to the thumbs and the keyboard.

Side margin is 8 px. Rows are separated by dotted lines, sections by a solid line. Rows carry one or two lines of text; the second is always the small face.

The status shows, from the clock outwards: unread messages, what records now (track, sound), USB, the cellular signal, GPS, mesh, Wi-Fi, Bluetooth, silent. An icon means "on" or "waiting for you", never "exists".

Free-standing controls have touch targets of at least 34 px (6.7 mm) both ways. Smaller controls such as checkboxes sit in a row that is itself the target. The named exceptions:

- **Menu items**, 24 px high and as wide as the menu. A finger that is a little off drags to the right one before it lifts.
- **The title bar**, 22 px and 6 px of slop below. Its targets are wide and end at the screen's edge.
- **Compact rows**, 24 px, for lists that are used with keys first.
- **Calculator keys**, 44 × 22 px: the physical keys do that work.

## Type

![Type and fills](sheets/type-and-fills.png)

- **DejaVu Sans 12** for the interface, bold for titles, unread items and the primary line. **DejaVu Sans 10** for second lines.
- **DejaVu Sans Condensed Bold 17** for names and headings inside a page.
- **Fira Sans Medium** at 26, 56 and 84 for figures: time, battery, calculator, codes.
- **DejaVu Serif Condensed** for the reader only.
- **Spleen** 5 × 8, 6 × 12 and 8 × 16 for the terminal, coordinates, keys and logs. A 4 × 8 face for 80 columns still has to be drawn.

Fonts are rasterised once, on the PC, to 1 bit with whole-pixel widths. There is no antialiasing and no scaling on the device. Text is left-aligned; only figures and single labels inside a control are centred. Text that does not fit ends in "…".

DejaVu, Fira Sans (SIL OFL) and Spleen allow embedding; their licence texts ship in the About screen.

## Black, white and fills

- Black means focus, pressed or on. **List rows, tiles, tabs and menu items are filled when they have the focus. Buttons get a second outline instead,** because a black button already means pressed or on. One screen has one focused thing.
- The focus is drawn while keys are in use and hidden after a touch. The next key shows it again.
- Five fills: `p12` parks and weekends, `p25` water and chart areas, `p50` scrim and disabled, `hatch` buildings and busy time, `lines` an area being fetched. Text never sits directly on a fill; map labels clear a patch behind them.
- Disabled means `p50` over the ink. A disabled item explains itself when tapped ("No SIM"), it never just does nothing.
- The panel's four grey levels are for pictures only. Their result depends on what was on screen before, so no meaning may rest on them.
- Night mode swaps black and white for the whole frame except pictures.

## Icons

![Icons](sheets/icons.png)

App icons are drawn on a 32 px grid with a 2 px stroke, 2 px clear all round, round corners and at most one solid part. Action icons use the same stroke at 16 px. Status icons are 12 px pixel art with a 1 px stroke. An action icon appears without a word only when it is one of: find, locate, layers, trash, back, forward, plus, minus, transport keys. Everything else gets a word.

## The mark

An open hand whose fingers rise like signal bars, with one white pixel in the palm. Use the small version below 32 px. Keep one finger's width clear around it. It is black on white or white on black, never outlined, filled with a pattern or tilted.

## Components

![Components](sheets/components.png)

- **Button**: 26 px high, 4 px radius. The default button has a second outline and takes Enter. A press inverts it for at least two frames.
- **Pop-up trigger**: a small triangle and the current value. Opens a list over the content.
- **Field**: 1 px frame, 2 px with focus. A caret blinks for five seconds, then stays solid so the panel can sleep.
- **Checkbox** for several of many, **radio** for one of a few, **switch** for something that acts at once.
- **Slider**: arrows move it by a tenth, a tap jumps, a drag follows.
- **Dialog**: one question, at most three buttons, the safe one focused. A tap outside does nothing.
- **Menu**: drops from the title tab, eight items at most in up to three groups, each with its letter. The list of a pop-up trigger is the same sheet above the command bar, with a tick at the present choice.
- **Text menu**: a hold on a text selects the word; dragging on extends it. Lifting the finger offers Copy, Cut, Paste, Select all and Undo.
- **Banner**: top 44 px, five seconds. A tap opens the item, a swipe up dismisses it. Never takes key presses. While a menu, a question or a sheet is open the banner waits. Alarms do not wait: they close whatever is open.
- **Toast**: one line above the command bar, 2.5 seconds, with Undo when there is something to undo.
- **Empty, missing, failed**: one picture, one sentence of cause, one action (see `19-no-card`).
- **Waiting**: under 300 ms show nothing; up to 3 s show "Working…" in the title tab; longer needs a progress bar and Cancel. There are no spinners.

## Keys

![Keys](sheets/keyboard.png)

What a key does depends on what has the focus:

- **Text focused:** letters type. `sym` with C, X, V, Z or A copies, cuts, pastes, undoes and selects all; no app menu uses these letters for something else.
- **List focused:** letters start a look-up (contacts, launcher, notes, files) and the first match takes the focus.
- **Anything else:** letters are shortcuts, and the menu shows them.
- `alt` twice keeps it on. Where a text has the focus, every key then types its small sign, so E S D F type 2 4 5 6. Everywhere else E S D F are arrows. The title bar shows which.
- A modifier shows its sign in the title bar at once: that is the answer within 50 ms. `sym` then waits 250 ms for a letter before the menu opens.
- Holding `⌫` repeats while a text has the focus. Anywhere else it goes Home; the press itself goes back one step first.
- In the terminal, `mic` is Ctrl, `alt` `mic` is Esc, `sym` still opens the menu, and the strip has Esc, Tab, Ctrl and arrows.
- In number fields, the digit keys type digits without `alt`.
- Enter in a conversation makes a new line and shift-Enter sends. A setting swaps them. The field grows upwards with the text, up to five lines.

**Touch:** tap, hold (0.5 s) for the item's menu, vertical drag to scroll, horizontal swipe for next and previous day, page or tab, swipe down from the title bar for the quick panel. Two-finger pinch on maps and pictures only. Every one of these also has a key or a button.

## Navigation

![Navigation](sheets/navigation.png)

Home, app, record: three levels, rarely four. Back always goes up one, and Home is always one key. An app reopens where it was left. Coming back from the lock screen returns to the same place.

The launcher shows four rows of four. Further apps follow on more rows: arrows walk there, a swipe up shows them. A swipe to the side changes the category.

The app switcher (hold the title tab) lists the last six apps without the present one, so that Hold, Enter goes back and forth between two.

## Locks

- Space leaves the lock screen, then the PIN is asked. Without a PIN, space is enough.
- The PIN also opens the vault, private notes and the security settings, each on its own. All of them close when the screen locks; the vault and the notes also close after a time without use.
- A new PIN is typed twice.
- Three wrong ones are free. After that the device waits: 30 seconds, 1, 5 and 15 minutes, then an hour each. The screen counts down, and Unlock is off meanwhile. A restart begins the wait anew.
- "Erase after 10 wrong" is off by default. Only while it is on does the screen say how many tries are left.
- A copied password leaves the clipboard after one minute.
- The power menu works while the device is locked: switching it off gives nothing away.

## Movement on e-paper

The rules below use figures measured on the UC8253 driver. New content is visible in 25.7 ms once a refresh starts, and the panel holds 30 frames a second.

- **Answer first.** A key or touch changes some pixel within 50 ms: the inverted button, the letter, the moved focus.
- **Move only what is under a finger.** Lists, maps, sliders and pages follow the finger at 30 fps. Menus and sheets slide for four frames. Nothing fades, bounces, spins or pulses.
- **Moving black is about 78 % of full black,** and reaches 95 % within 1.5 s of standing still. So anything that must be read goes still; 10 px text is hidden while a map is dragged.
- **Scrolling lists move by whole pixels while dragged and settle on a whole row.** Keys move by a row or a page.
- **Leave the cleaning to the driver.** After long scrolling it removes ghosts by itself in 0.6 s once the screen is idle. Screens never ask for a flash, with three exceptions: start-up, "Clean" in the quick panel, and before a picture is shown in greys.
- **No idle animation.** The clock changes once a minute, a progress line once a second, a recorder's level five times a second. Then the panel sleeps.
- **Standby draws the lock screen, lets it settle, and cuts the panel's supply.**

## Light, sound, touch feedback

Hardware differs by board revision, and the interface asks instead of assuming. The first board revision has a light sensor and no screen light; the later one has a screen light and no light sensor. Both have a keyboard light. A missing part removes its control; it is never shown greyed out. Its app is absent from the launcher. Settings is the exception: it names the missing part ("Not fitted"), so that people can find out why.

Key presses are silent. Haptics: one short tick for a completed hold, two for a message, a pattern for alarms. Sound exists only on the audio model, and through the modem on the 4G model.

## Access

- Text size: normal, or large (interface at 8 × 16 Spleen and bold headings, 6 rows of 44 px).
- The screen reader from Orpheus speaks the focused item and the screen's summary on the audio model.
- Nothing is told by blink, position or fill alone; there is always a word or a shape.
- Sticky `shift`, `alt` and `sym` are the normal behaviour, so nothing needs two keys at once. Hold time is adjustable from 0.3 to 1.5 s.
- Less movement: no slides, 15 fps, and lists turn by a page when the finger lifts instead of following it.

## Words

Plain, short, sentence case. Buttons are verbs. No exclamation marks, no "please", no "oops". Say what happened, then what to do: "No card. Saved areas live on the card." Errors never show a code alone. Units have a space (4.2 km), dates put the weekday first. Times are 24-hour unless changed; the other form is short, 1:05p, and large figures leave the letter out. Times are typed by 24 hours in both forms. All text goes through the string table; layouts leave 30 % spare for translation.

## Screens described but not drawn

They use the parts above and get drawn when their app is built.

- **Calendar week**: seven columns, busy time as `hatch` blocks, tap a block to open the day.
- **Mail**: the Messages list with sender and subject; reading uses the reader layout with a 12 px face.
- **Mesh network**: a radio list of the installed networks, the frequency and one line on what each can reach. Changing it shows that the other network stops being heard.
- **Shortcuts**: the menu letters of the current app over its scrim, from holding `sym` and pressing `?`.
- **Sources of maps**: each source with address, licence line and whether it allows offline copies. The last is off until the owner turns it on.
- **Licences** and **Hardware test**: opened from `93-about`.
- **Level**: a bubble level, opened from `65-sensors`.
