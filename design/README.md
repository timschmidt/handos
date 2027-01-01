# HandOS design packet

The look and behaviour of HandOS on the LilyGO T-Deck Pro: 240 × 320 pixels, 3.1 inch e-paper, touch and a 35-key keyboard.

Open `index.html` for every screen with its note. This file holds the rules behind them.

![Four screens on the device](sheets/device.png)

All names, places, numbers, keys and codes in the screens are invented. `tools/story.py` holds what the screens have in common, so that they agree: it is Thursday 24 December 2026, 10:41, on an audio model with three unread messages, mesh and Wi-Fi on. Where a screen shows another state, its note says so.

## What is here

- `tokens.toml`: sizes, fills and timings. The generator and the firmware's `hand-ui` crate both read it.
- `screens/`: 300 screens at native size, plus `index.json` with their notes. Those that begin with `l` show large text, and those with `r` belong to Rune: the IDE, its reference, and Rune apps in the system. They are the golden images of the firmware's tests: `crates/hand-apps/tests/golden.rs` compares every screen that is built with them, pixel for pixel.
- `sheets/`: overview, components, type and fills, icons, keyboard, navigation, device view.
- `icons/`: 27 app icons (32 px), 42 action icons (16 px), 19 status icons (12 px). App and action icons are SVG and 1-bit PNG.
- `logo/`: the mark as SVG, a simplified small mark, and PNGs from 16 to 512 px.
- `fonts/`: Spleen (BSD-2-Clause) for the terminal, and Literata (SIL OFL) for books.
- `rune-api.md`: the HandOS functions for Rune apps, a proposal. `rune/`: six complete small apps; five are the templates of a new project.
- `tools/`: the generator. `python3 tools/build.py` redraws everything and fails if a screen has the wrong size or a forbidden grey. It needs Python 3.11 or later, Pillow, the DejaVu and Fira Sans fonts, and Inkscape for three of the sheet PNGs. `tools/keycount.py` counts the key presses that a Rune file costs.

## Principles

1. **One glance, one action.** The common thing on each screen needs one tap or one key. Palm OS counted taps; so do we.
2. **Paper first.** The image is still most of the time. Nothing moves unless the owner moved it or it carries news.
3. **Every action has a key and a touch.** Neither is a fallback for the other.
4. **Say what is true.** "Heard by Ridge Repeater", not a tick with a meaning to learn. Estimates name what they assume. A button that would do nothing yet is not there: these pictures show the whole design, a device only what it can do (`Device::built`).
5. **Nothing to save.** Closing keeps the work. Undo and a 30-day Trash replace "are you sure", except where something leaves the device or cannot come back.
6. **Radios are visible.** What transmits, and what it costs, is never more than one gesture away.

## Screen layout

From top to bottom:

- **Title bar, 22 px.** A black tab with the app or record name, a 2 px rule, status at the right. Tap the tab for the menu, hold it for the app switcher. In a detail view, and in any app that was opened from another one, the tab starts with a back arrow, which has its own 34 px target; the name beside it goes back too where there is no menu. The status area is one target and opens the quick panel. The bar also says whose page it is, see "Who is speaking".
- **Content, 264 px.** This number divides evenly into 8 rows of 33, 11 compact rows of 24, or 4 launcher rows of 66, so lists never show a cut row.
- **Command bar, 34 px.** At most three actions at the left, a view or category choice at the right. Always at the bottom, next to the thumbs and the keyboard.

Side margin is 8 px. Rows are separated by dotted lines, sections by a solid line. Rows carry one or two lines of text; the second is always the small face.

The status shows, from the clock outwards: unread messages, what records now (track, sound), USB, the cellular signal, GPS, mesh, Wi-Fi, Bluetooth, silent. An icon means "on" or "waiting for you", never "exists".

Free-standing controls have touch targets of at least 34 px (6.7 mm) both ways. Smaller controls such as checkboxes sit in a row that is itself the target. The named exceptions:

- **Menu items**, 24 px high and as wide as the menu. A finger that is a little off drags to the right one before it lifts.
- **The title bar**, 22 px and 6 px of slop below. Its targets are wide and end at the screen's edge.
- **Compact rows**, 24 px, for lists that are used with keys first.
- **Calculator keys**, 44 × 22 px: the physical keys do that work.
- **The code strip and the list of names**, 27 × 26 and 190 × 17 px, for the same reason. A drag along the list marks a line, lifting takes it.
- **The icon editor**, 7 px a cell. The arrows are exact where a finger is not.

## Type

![Type and fills](sheets/type-and-fills.png)

- **DejaVu Sans 12** for the interface, bold for titles, unread items and the primary line. **DejaVu Sans 10** for second lines.
- **DejaVu Sans Condensed Bold 17** for names and headings inside a page, and **DejaVu Sans Condensed 17** for large text.
- **Fira Sans Medium** at 26, 56 and 84 for figures: time, battery, calculator, codes.
- **Literata** for the reader only: 16 for text and bold 17 for headings, 20 and 21 with large text. It was made for reading books on screens. Its cut for small print is used, with wider letters and spaces. The few letters that it lacks, of some Cyrillic alphabets, come from DejaVu Serif Condensed.
- **Spleen** 5 × 8, 6 × 12 and 8 × 16 for the terminal, coordinates, keys and logs. For 80 columns in the terminal there is a 4 × 8 face of our own, `crates/hand-term/fonts/hand-4x8.bdf`; the drawings here do not have it. Keywords in code are bold: the same glyph struck twice, one pixel apart.

Fonts are rasterised once, on the PC, to 1 bit with whole-pixel widths. There is no antialiasing and no scaling on the device. Text is left-aligned; only figures and single labels inside a control are centred. Text that does not fit ends in "…".

DejaVu, Fira Sans and Literata (both SIL OFL) and Spleen allow embedding; their licence texts ship in the About screen.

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
- **Tabs**: a swipe turns them, and so does an arrow to the side while the names have the focus. In the clock the arrow also turns them from anywhere on the page, once nothing lies further to that side; then the names have the focus.
- **Dialog**: one question, at most three buttons, the safe one focused. A tap outside does nothing.
- **Menu**: drops from the title tab, eight items at most in up to three groups, each with its letter. The list of a pop-up trigger is the same sheet above the command bar, with a tick at the present choice.
- **Text menu**: a hold on a text selects the word; dragging on extends it. Lifting the finger offers Copy, Cut, Paste, Select all and Undo.
- **Banner**: top 44 px, five seconds; one of a Rune app stays until somebody is there, and then five seconds. A tap opens the item, a swipe up dismisses it. Never takes key presses. While a menu, a question or a sheet is open the banner waits. Alarms do not wait: they close whatever is open.
- **Toast**: one line above the command bar, or up to four if the words need them (`r21b-long-toast`), 2.5 seconds, with Undo when there is something to undo.
- **Empty, missing, failed**: one picture, one sentence of cause, one action (see `19-no-card`).
- **Mark of an error in code**: a zigzag under the word, 3 px high. A shape, not a colour.
- **List of names** while typing code: 17 px a line, below the caret or above it where there is no room.
- **Waiting**: under 300 ms show nothing; up to 3 s show "Working…" in the title tab; longer needs a progress bar and Cancel. There are no spinners.

## Keys

![Keys](sheets/keyboard.png)

What a key does depends on what has the focus:

- **Text focused:** letters type. `sym` with C, X, V, Z or A copies, cuts, pastes, undoes and selects all; no app menu uses these letters for something else.
- **List focused:** letters start a look-up (contacts, launcher, notes, files) and the first match takes the focus.
- **Anything else:** letters are shortcuts, and the menu shows them.
- **`mic` twice moves the caret in a text:** then E S D F are arrows, W and R go to the ends of the line, and `⇧` first selects. Any other key ends it and does its own work. The title bar shows the arrows meanwhile.
- `alt` twice keeps it on. Where a text has the focus, every key then types its small sign, so E S D F type 2 4 5 6. Everywhere else E S D F are arrows. The title bar shows which.
- A modifier shows its sign in the title bar at once: that is the answer within 50 ms. `sym` then waits 250 ms for a letter before the menu opens.
- Holding `⌫` repeats while a text has the focus. Anywhere else it goes Home; the press itself goes back one step first. Once a text is empty, more presses do nothing until the key has rested for 0.8 seconds, so that one too many does not leave the page.
- **`sym` `⌫` leaves a text:** it goes back one step from anywhere, as `⌫` does where nothing is typed; also from the editor, the terminal and the search in a note. It does what the arrow in the title bar does, and nothing is lost by it, since closing keeps the work. Held, it goes Home, also where `⌫` alone would delete: no page and no app can take that away.
- In code, `mic` and a letter types a sign. See "Typing code".
- In the terminal, `mic` is Ctrl, `alt` `mic` is Esc, `sym` still opens the menu, and the strip has Esc, Tab, Ctrl and arrows.
- **`sym` `space` speaks:** with the screen reader on it says again what has the focus, and pressed twice, letter by letter. It is the only way to hear a password, a code or a key; by itself the reader says "hidden".
- In number fields, the digit keys type digits without `alt`.
- Enter in a conversation makes a new line and shift-Enter sends. A setting swaps them. The field grows upwards with the text, up to five lines.

**Touch:** tap, hold (0.5 s) for the item's menu, vertical drag to scroll, horizontal swipe for next and previous day, page or tab, swipe down from the title bar for the quick panel. Two-finger pinch on maps and pictures only. Every one of these also has a key or a button.

## Navigation

![Navigation](sheets/navigation.png)

Home, app, record: three levels, rarely four. Back always goes up one, and Home is always one key. An app reopens where it was left. Coming back from the lock screen returns to the same place.

The launcher shows four rows of four. Further apps follow on more rows: arrows walk there, a swipe up shows them. A swipe to the side changes the category.

The app switcher (hold the title tab) lists the last six apps without the present one, so that Hold, Enter goes back and forth between two. Its last row is Home: with it every page can be left by finger alone.

## Rune: the IDE

Screens `r01` to `r14`. The Rune app is a list of projects; a project is one file with a name, an icon and its saved versions.

**The editor** (`r03`) shows 40 columns and 20 rows. A longer line goes on below with a small hook and two more columns of indent; nothing scrolls sideways. Above the strip stands the line and column, and at the right the call that the caret is in, with its present argument in bold. A message takes that place when there is an error. Everything is saved as it is typed.

**Run** is `sym` R or the last key of the strip. It checks the whole file and starts the app. With errors nothing starts: the caret goes to the first one (`r08`), `sym` E goes to the next, and Output lists them all (`r09`). Back, or Edit in the app's menu, returns to the same caret.

**Output** (`r10`) keeps what was printed after the app has closed, each line with the number of the code line that printed it. Errors, Output and Console are three tabs of one page. The console (`r11`) works out single lines; `s` is the state of the app as it last was, and nothing it does is saved.

**Which version runs.** The launcher starts the last version that ran without an error. A half-finished change never breaks the app that is used every day. A good Run makes the new version the one that the launcher starts.

**The reference** (`r12` to `r14`) has three parts: HandOS, the language, the standard functions. Search goes through all of them. `sym` L opens the page for the word at the caret, and back returns. Try makes a new project of the example.

**Tidy** (`sym` T) sets the indents, takes blanks away at the ends of lines and leaves one of several empty lines. It keeps the line breaks and the spaces inside a line. Rune's own formatter cannot do this job alone: it has no setting for the width and joins short chains into lines of more than 80 characters.

**Too long.** A file that cannot be compiled on the device can still be read and edited. The line above the strip then says "612 lines, more than can run", before Run is pressed. The limit is not measured yet.

### Letters after `sym`

| Where | Letters |
|---|---|
| Editor | R Run, O Output, E next error, F find and replace, G go to function, L look up the word, T tidy, W sideways |
| Output, Console | R Run, K console, L clear |
| Projects | R Run, D duplicate, E rename, H versions, P add to launcher, K console, S send, T delete; N new, L reference |
| A Rune app | E edit this app, I its page. The app's own lines get the first letter of their name that is free |
| In every text | C copy, X cut, V paste, Z undo, A select all. No menu uses these for something else |

In Projects a letter alone looks up a name, as in every list. Its menu has the first eight of these, for the project in focus; New and Reference stand in the bar.

## Typing code

The keyboard has no `{ } [ ] | = < >`. In an ordinary text field each of them costs three presses (`sym`, `sym`, letter), and `( ) ; : " . ,` cost two. Ten common lines take 333 presses that way. So the editor writes what Rune's grammar leaves no choice about:

1. **Enter finishes the smallest open thing.** While names are offered it takes the marked one. In a call whose function is known it goes to the next argument. Otherwise it goes past the closing signs and begins a new line. Behind an open `(` it goes past as well; between `[ ]` and `{ }` it opens a line of its own.
2. **A new line gets what the old one lacks:** `{ }` and indent after `fn`, `if`, `for`, `else` and the like; `;` after a statement; `,` inside open brackets. If the next line begins with a dot, the sign moves down with it. After a statement of several lines the next one stands below its first line again. After `fn name` it also writes `(s)`, because every function of an app begins with the state; `start` and `main` get `()`.
3. **Enter on an empty line leaves the block,** as it leaves a list in a word processor. Behind a whole function it also leaves the empty line before the next one. `⌫` on an empty line goes back one step of indent.
4. **Brackets and quotes come in pairs.** The closing one is typed over what is there. `⌫` between an empty pair removes both.
5. **Names:** the list opens after a dot, after `::` and from the first letter of a name, and closes when the word is complete, so that Enter is a new line again. It opens only while typing, never after the caret was moved or in the middle of a word, so Enter in old code only divides the line. After `let` and `for` a new name begins and nothing is offered; after `fn` it offers what is called above and not written yet. A function brings its brackets. An argument that is always a text brings its quotes, one that is a list its `[ ]`.
6. **Space** after `let name` writes `=`, after `for name` it writes `in`. A dot after `ui`, `clock` and the other modules becomes `::`. A comma brings its space. `else` on the line below a `}` joins it. `#` becomes `#{ }`.
7. **`$` writes `=`,** and twice `==`: in Rune `$` means something only in a template between backticks, and there it writes `${ }`. In a text in quotes it stays `$`.
8. **`mic`, then a letter,** types any other sign with two presses (`r07-signs`). Single signs are where `08-symbols` has them; the other keys have signs of two characters, such as `=>`. `sym` twice opens the same sheet. `mic` M is an Enter without any help.

`sym` Z takes back a key together with everything that the editor added to it. Each kind of help can be switched off.

Rune has no raw strings and its block comments do not nest, so the editor has no help for either and marks the text as Rune reads it.

The strip has pairs, because one touch is then enough: `{ }`, `( )`, `[ ]`, `| |`, `" "`, then `;`, `:` and Run. Holding a pair types only its closing sign.

| Presses for | Lines | Ordinary field | Code editor |
|---|---|---|---|
| Ten lines, a typical `view` | 10 | 333 | 162 |
| `rune/counter.rn` | 20 | 349 | 184 |
| `rune/tip.rn` | 18 | 577 | 331 |
| `rune/places.rn` | 20 | 467 | 245 |
| `rune/tea.rn` | 35 | 810 | 420 |
| `rune/dice.rn` | 39 | 814 | 487 |
| `rune/habits.rn` | 52 | 1265 | 667 |

Counted by `tools/keycount.py`, which searches for the shortest way and replays it, so that the rules are known to give exactly this text. It assumes someone who knows them and makes no mistakes: read it as a comparison, not a promise. The tests of `hand-edit` replay the same presses in the real editor and get the same seven texts. A template saves more than all of this, because nobody starts from nothing.

## Rune apps in the system

Screens `r15` to `r24`. In the launcher, Find, the app switcher and Settings an app that the owner wrote is like any other. Its menu ends with "Edit this app" and "About, access…".

- **Adding** (`r15`) takes a name, an icon and a category. The icon comes from the HandOS set, from another app, or from the editor (`r16`). Without one it is the tile with the diamond, `runeapp`.
- **What it may do** is read from the compiled program. It is asked at the first use (`r17`), named in plain words with what could follow from it, and "Not now" has the focus. The answer is a switch on the app's page (`r23`).
- **What the owner does for it each time** is a sheet of HandOS, with HandOS's line above it and the name of the app in its title: a file or a folder (`r27`), a place to save (`r27b`), a recording with its level (`r28`), a message (`r29`). The app sees nothing of the sheet, and Cancel is always there. For its first 0.4 s nothing on it can be pressed, as an app chooses the moment when it appears.
- **It does not answer** (`r18`): after 5 seconds, with the line where the busy function begins. Wait has the focus. Home works at any time without the question.
- **It stopped** (`r19`): the same page as for a built-in app, with the line in place of the bug report. First HandOS's sentence, then Rune's own words, since those can be looked up. If it never got to a page and has data of an earlier version, a line says that Clear data in the menu may help (`r19b`).
- **From someone else** (`r24`): it is stored but has not run. The page lists what it can ask for and says what that adds up to, such as "it could tell tides.example.org where you are". HandOS never calls an app safe or checked. Read it has the focus. While such an app is open, the vault, what is private and the clipboard are closed, and no PIN is asked for. What marks it on the screen is under "Who is speaking". A newer edition of an app that is here replaces it by Update, which asks first and names the one that goes (`r24b`). One from a file on the card names nobody and is gone unless it is kept (`r24c`); a file that is no app says why (`r24d`). Before Keep its text can be read, but neither run nor changed. "Make it mine" in the editor's menu lifts all this, after a question. The app's page still says where it came from and whether it was changed here.

### Who is speaking

An app can draw anything below the title line, so also a page like that of the PIN. The top 22 px are the one place that no app reaches, whatever it does. They say who speaks, by their shape and not by a word, as a word can be a name:

| The line | Who |
|---|---|
| Black from edge to edge, the hand, "HandOS" | HandOS asks: lock, PIN, recovery code, alarm, every question, every permission, and what the owner does for an app (`81`, `r17`, `r27`) |
| A black tab | a page of HandOS |
| A black tab with a diamond | an app that the owner wrote (`r21`) |
| A white tab with a person | an app from someone else (`r17b`) |

- Considered and dropped: a second line under the title costs a row on every page; a frame around the page costs 4 px at each side and is drawn anew with each partial refresh; a word such as "foreign" does not fit beside a long name. Black and white of a whole tab is seen without reading, costs no pixel, and at night, when all is inverted, "filled" against "outlined" stays.
- **A question of an app leaves its tab above it** (`r17b`); a question of HandOS takes the line away from it (`r17`). A banner of an app waits as long as HandOS asks for a permission, as it would cover the line.
- **Its words elsewhere:** a banner and an alarm say "an app" beside its name, and a toast of an app from someone else begins with the name.
- **Its picture** has a person in the corner wherever it stands (`r20b`), since its icon may be any, also that of Settings.
- After the lock an app from someone else is not opened again by itself: right behind the PIN, a page that says "Wrong PIN" would be believed.

## Locks

- The lock screen and every page that asks for a code have the line of HandOS at the top, and nothing else has it. That is how the owner knows them.
- Space leaves the lock screen, then the PIN is asked. Without a PIN, space is enough.
- The PIN also opens the vault, what is private and the security settings, each on its own. All of them close when the screen locks; the vault and what is private also close after a time without use.
- A new PIN is typed twice.
- Three wrong ones are free. After that the device waits: 30 seconds, 1, 5 and 15 minutes, then an hour each. The screen counts down, and Unlock is off meanwhile. A restart begins the wait anew.
- "Erase after 10 wrong" is off by default. Only while it is on does the screen say how many tries are left.
- A copied password leaves the clipboard after one minute.
- The power menu works while the device is locked: switching it off gives nothing away.

## The time zone

GPS, the network and the mesh tell the time but not the zone. So HandOS asks once, at Home, when the clock is first right (`89c`), or on the first start. Settings has the same page (`89b`). The owner picks a place by city, country or part of the world, never a number of hours, and summer time follows from the place. In a large country the zones that most people live in come first, and a big city that has no zone of its own leads to the one whose clocks it has (Boston to New York). With a position the nearest places with different hours come first; borders are not known, so nothing is chosen without the owner. Until then the clock shows UTC, and Settings says so. An alarm keeps its time of day when the zone changes.

## Sync with a computer

The computer begins, with `handsync`; the device decides. It asks each time, first whether the computer may read, then with the numbers whether it may write. No has the focus, two minutes without an answer count as No, and no question comes over the lock. What is pressed or touched in the first second is ignored, since it was meant for the screen before.

- **Who asks:** the name with the day of pairing. Another computer can take a name that looks the same, but not the day.
- **Reading** (`64e`): private entries only with a tick, which is off each time.
- **Writing** (`64`): new, changed and deleted for each kind. Entries that would no longer be private, and old versions that the trash has no room for, stand on lines of their own (`64g`).
- **Restoring a backup** (`64f`) has another heading and another button, and says what can be lost.
- **Pairing** (`64c`): a code of six digits, only while its page is in front. One try uses it up; after a wrong one (`64d`) Close has the focus.
- **Files for the card** (`64i`), with `handsync put`: how many, how large and into which folder. A file is replaced only with `--replace`: then the question says how many (`64k`), and the old ones go to the trash. Once agreed to they come also while the device is locked, because nothing is read for them; Computers shows how far they are, with Stop (`64j`).
- **Files from the card,** with `handsync get`: the device itself finds out how many and how large they are. It asks for each folder by itself, and for recordings and tracks with a warning (`64l`). A lock ends it. Before the yes the computer does not even hear whether there is such a file. The same question comes before a list of names.
- **Computers** (`64b`) in Settings: name, day of pairing, last sync. Removing one works at once.
- **A lock ends the sync,** but not files that are on their way. If some of the changes were made, the owner is told at the next unlocking (`64h`). Until a sync has ended the device locks by itself only after 15 minutes.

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

Hardware differs by board revision, and the interface asks instead of assuming. The first board revision has a light sensor and no screen light; the later one has a screen light and no light sensor. Both have a keyboard light. Without a sensor nobody knows whether it is dark, so the keys shine together with the screen: "With screen". With the screen light at 0 both stay dark. A missing part removes its control; it is never shown greyed out. Its app is absent from the launcher. Settings is the exception: it names the missing part ("Not fitted"), so that people can find out why.

Key presses are silent. The motor shakes for alarms and for Rune apps that ask for it, and nothing else so far. Sound exists only on the audio model, and through the modem on the 4G model.

## Access

- Text size: normal, or large, with "Large text" here or "Rows" on the page Display. Large is DejaVu Sans Condensed 17: its small letters are 10 px high, against 7 px in the normal size and also in Spleen 8 × 16, which was planned here first. Bold becomes the face of the headings, second lines become DejaVu Sans 12, and books get the same faces, without serifs.
  - Lists have 6 rows of 44 px, short menus items of 32 px, a dialog as much as its words need. Screens with a fixed number of rows keep their places, and only the letters grow.
  - Nothing is lost by it: what would not be whole any more stays in the normal size, one line at a time. A test compares all screens for that, and touches every word that has moved.
  - Title bar, command bar, launcher, calendar grid, calculator, maps, games, terminal and code stay. A page of a Rune app follows; what it draws itself does not.
  - The change shows at once, and a list, a note, a conversation and a book stay at their place. `l01` to `l08` show it.
- The screen reader from Orpheus speaks the focused item and the screen's summary on the audio model. It has a volume of its own and speaks while the device is silent. A locked device speaks only what its lock screen shows.
- Nothing is told by blink, position or fill alone; there is always a word or a shape.
- Sticky `shift`, `alt` and `sym` are the normal behaviour, so nothing needs two keys at once. Hold time is adjustable from 0.3 to 1.5 s.
- Less movement: no slides, 15 fps, and whatever is longer than the screen turns by a page when the finger lifts instead of following it. A map moves the whole way then. The caret does not blink. It is one setting with two rows: this switch, and "Off" of Movement on the page Display.
- Movement at 15 fps: everything still follows the finger, with half the pictures and without slides.

## Words

Plain, short, sentence case. Buttons are verbs. No exclamation marks, no "please", no "oops". Say what happened, then what to do: "No card. Saved areas live on the card." Errors never show a code alone. Units have a space (4.2 km), dates put the weekday first. Times are 24-hour unless changed; the other form is short, 1:05p, and large figures leave the letter out. Times are typed by 24 hours in both forms. All text goes through the string table; layouts leave 30 % spare for translation.

## Games

Screens `74-game` to `74k-weapons`. The list says how far each saved game has come and the best result under the present rules. Opening a game goes on with the saved one.

- **Keys lie in the hand:** E S D F are the arrows here without `alt`, for the other hand I J K L; Enter confirms, Space does the large thing (drop, turn the stock), W opens the second one (hold, weapons), P stops. A finger does all of it as well.
- **Nothing goes on unseen.** Blocks and Bricks stop when they are left, locked or covered by a menu, a question or an alarm, and wait for somebody to go on. The other three wait by nature.
- **Movement is made for e-paper.** Large things that jump by less than their own size, about eleven pictures a second. The ball has 12 px and does at most 131 px/s, so its pictures touch each other. Nothing scrolls, and full rows vanish without a flash. A shell is a streak as long as three pictures of its way.
- **A box says what happened** (paused, over, solved), and the default button goes on from there. New asks only if something would be lost.

## Screens described but not drawn

They use the parts above and get drawn when their app is built.

- **Calendar week**: seven columns, busy time as `hatch` blocks, tap a block to open the day.
- **Mail**: the Messages list with sender and subject; reading uses the reader layout with a 12 px face.
- **Mesh network**: a radio list of the installed networks, the frequency and one line on what each can reach. Changing it shows that the other network stops being heard.
- **Shortcuts**: the menu letters of the current app over its scrim, from holding `sym` and pressing `?`.
- **Sources of maps**: each source with address, licence line and whether it allows offline copies. The last is off until the owner turns it on.
- **Level**: a bubble level, opened from `65-sensors`.
- **Find and replace, Go to function, Versions, Choose an icon**: the Rune app's lists. The first is a field above the command bar with Next, Replace and All; the others are ordinary lists with look-up by letters.
