# The border between HandOS and Rune

Rune apps run in an image of their own, on a thread of their own. This file says what crosses the border, and what each side may rely on. The code is in `crates/hand-rune-abi`, which both sides use; where this file and the code differ, one of them has a defect.

**Version 3.4.** (1.0 counted instructions in RUN instead of milliseconds. 2.0 did not answer functions such as *buzz*, for which Rune now waits, and its *permit* did not name the function. 3.1 adds the names of parts at the end of a page; 3.0 on either side works with it, but then a field loses letters when a part comes or goes. 3.2 brings the reference in the image; HandOS starts a 3.1 image, but has no reference then, and an older HandOS does not look for it. 3.3 brings the program of the motion sensor in the image, under the same rules. 3.4 adds the functions 42, 43 and the permissions 14, 15, and the pieces in the image; see "What is older or newer".) One number, `VERSION`: the upper 16 bits change when an old partner would misunderstand something, the lower 16 bits when something is added. Each side checks the upper half of the other's.

## Rules

1. **Only bytes cross.** No Rust type with a layout that the compiler chooses. The two structs in "Starting" have the layout of C.
2. **No pointers.** Rune gets the link block, its heap block and five functions that take and give numbers. HandOS gets nothing from Rune but the link. So the chip's permission controller could close all other memory to Rune without a change here; it is not used.
3. **The interface never waits for Rune.** Sending to a full ring fails at once. Rune waits for HandOS.
4. **Each side checks everything it reads.** A damaged message is dropped, and damaged counters mean that Rune is started again. Neither may lead outside a buffer.
5. **Numbers are never used twice.** New messages, functions, value tags and icons go to the end.

## Starting

The Rune image begins with a `Header` (32-bit fields, little endian, in this order):

| Field | Meaning |
|---|---|
| magic | `HRim` |
| version | of the image |
| stack | bytes that the thread must have; an app that uses three quarters of them ends with an error |
| heap | bytes that it needs at least |
| entry | function of the C kind that takes a `&Start` and never returns |
| length | of the file without the hash behind it; `tools/rune_image.py` fills it in |
| variables | bytes that the image's own variables take of its window |
| reference | since 3.2: where in the file the pages about Rune and HandOS begin |
| its length | since 3.2 |
| sensor | since 3.3: where the program of the motion sensor begins. It has nothing to do with Rune; the firmware has no room for it |
| its length | since 3.3 |
| pieces | since 3.4: where the list of the pieces begins; `tools/rune_image.py` fills it in |
| their number | since 3.4 |

HandOS reads the reference where it lies in flash, also while no Rune runs. Before it writes a new image it lets go of all that points there, and it opens the new one afterwards.

**The pieces** are data of HandOS that the firmware has no room for and can do without for a while. They follow what was linked, and Rune knows nothing of them. Each has a line of 28 bytes in the list: 16 bytes of name, filled up with zeros, then as `u32` where it begins in the image, its length and its CRC-32. A program looks for the names it knows and reads each only if its sum is right, so an older or a newer one on either side does no harm. `crates/hand-system/src/pieces.rs` has them.

| Name | What | Without it |
|---|---|---|
| `read`, `read-bold`, `read-large`, `read-large-bold` | the faces of books | books have the letters of the interface |
| `lexicon` | words that the rules of speech get wrong | speech goes by the rules |
| `words-de`, `words-fr` | the words of the screens in German and French, packed: `crates/hand-words` | the screens are English, and a line says why |

**Who lets go.** An update asks (`rest` in `fw/src/rune.rs`): the interface ends Rune and forgets the reference and the pieces, and the voice gives back the lexicon, if need be in the middle of a text. Only when both have said so the first sector is erased. If one does not answer within five seconds, nothing is written. The words of a language are copied into memory, so nothing of them points there. They lie in the last 96 KB of Rune's window, and `Start` names a smaller heap then, still as large as the image asks for. Whoever adds something that points into the image takes it back at the same place.

`Start`: version; words in the link block; pointer to the link block; pointer to the heap block, aligned to 16; its bytes; then five functions of the C kind:

| Function | Meaning |
|---|---|
| `now() -> u64` | milliseconds since the start |
| `clock() -> i64` | seconds since 1970 in the owner's time zone |
| `wait(ms: u32)` | sleeps until there is news for Rune, at most `ms`; earlier news counts |
| `wake()` | wakes the task that reads the link |
| `give_way()` | called about every 1024 instructions and every 64 pieces of memory, sooner if these take long, while Rune compiles or a program runs; HandOS may hold it up there, for instance while somebody scrolls. That time does not count for the limits |

HandOS prepares the link, then starts the thread. Rune sends READY.

**Starting again.** When `Session` says `Dead`: end the thread, wipe its memory, prepare a new link, which may lie in the same words, and give it to `Session::buried`. The buffers of the session stay. The new thread may start before or after `buried`, but only after the new link is made. Both rings are empty then, so nothing of the old Rune is read. Nothing else in HandOS is affected.

If there is no Rune at all, `Session::give_up` ends the run at once with a sentence of HandOS's.

**A panic on the device** cannot be caught. The image's panic handler calls `hand_rune::last_words`, which sends PROBLEM with the place in the program and ENDED, and then waits for ever. HandOS starts the image again.

## The link

An array of 32-bit words in PSRAM, only read and written whole, without compare-and-swap, which does not work there. 16 words of head, then the ring to Rune, then the ring from Rune.

| Word | Written by | Meaning |
|---|---|---|
| 0 | HandOS | `HRun` |
| 1 | HandOS | version |
| 2, 3 | HandOS | words in the ring to Rune, and from Rune; powers of two, 64 at least |
| 4 / 5 | HandOS / Rune | words written to and read from the ring to Rune |
| 6 / 7 | Rune / HandOS | words written to and read from the ring from Rune |
| 8 | HandOS | the run that is to stop at once; 0 for none |
| 9 | HandOS | counts how often the owner chose Wait |
| 10 | Rune | counts up while a program runs |
| 11 to 15 | | 0 |

The counters run on and go round at 2^32. The writer stores the message first and then its counter with release order; the reader loads the counter with acquire order. HandOS puts its messages together in the ring itself (`Link::compose`), in the words that Rune has read: they are no message before the counter says so, and what is not sent in the end is wiped.

A message: one word with its kind in the lower half, one word with its length in bytes, then the bytes, filled up to a whole word. The longest is 62 KB, and the rings have 16 384 words each, so the block is 131 136 bytes.

**On the PC** the simulator, built by another compiler, runs `hand-rune --serve` as a program. There the same messages go through stdin and stdout, each as `u16` kind, `u16` 0, `u32` length and the bytes, not filled up. Three more kinds stand for words of the link: 0xFFF0 stop (`u32` run, word 8), 0xFFF1 go on (word 9), 0xFFF2 clock (`i64`, runs on from there).

## Basic forms

Little endian, without gaps. `text` is a `u16` with the bytes and then UTF-8; `bytes` the same without the promise of UTF-8. `bool` is 0 or 1; other values are damage.

**Values** (plain data: arguments, results, saved states) begin with a tag:

| Tag | Then | | Tag | Then |
|---|---|---|---|---|
| 0 `()` | | | 8 list | `u16` count, values |
| 1 false, 2 true | | | 9 tuple | `u16` count, values |
| 3 whole number | `i64` | | 10 object | `u16` count, pairs of text and value |
| 4 decimal | `f64` | | 11 `None` | |
| 5 letter | `u32` | | 12 `Some` | value |
| 6 text | text | | 13 `Ok` | value |
| 7 bytes | bytes | | 14 `Err` | value |

At most 16 deep. The tags are also the format of saved states.

## Messages to Rune

All begin with `u32` run, the number of this start. Messages of another run are dropped.

| Kind | Name | Content after the run |
|---|---|---|
| 1 | RUN | `u8` purpose (0 open, 1 wake, 2 only check, 3 line), `u32` bytes of memory, `u32` ms of work until SLOW, `u32` ms until the end, `u64` seed, `bool` 24 hours, bytes state, text file name, text source, text line |
| 2 | EVENT | `u32` shape, `u32` number, `u8` act and its content |
| 3 | REPLY | `u32` number of the call, a value: always `Ok` or `Err` with a sentence |
| 4 | SHOWN | the last page is on the screen |
| 5 | COVER | `bool`: something lies over the app; its timers stand still |
| 6 | CLOSE | save the state and end |

Acts: 0 button `u8`; 1 menu `u8`; 2 choice `u16`; 3 tab `u8`; 4 key text; 5 back; and with the `u16` number of the part first: 6 typed text; 7 switch `bool`; 8 slider `i32`; 9 pick `u16`; 10 open row `u16`; 11 tick row `u16`; 12 row menu, row `u16`, line `u8`; 13 tap `i16` x, y; 14 drag `i16` x, y.

Source texts have 32 KB at most, saved states 28 KB. From 24.5 KB on the owner is told once in each run, and the output names the largest part. A state that is too large ends the run with a *fault* at the function that ran last.

## Messages from Rune

| Kind | Name | Content |
|---|---|---|
| 64 | READY | `u32` version; no run |
| 65 | PAGE | a page, below |
| 66 | CALL | run, `u32` number (0: no reply wanted), `u16` function, `u8` arguments, values |
| 67 | PRINT | run, `u32` line of the program that printed it, or 0, text |
| 68 | PROBLEM | run, `u8` trouble, `u32` line, column, length, text file, text message, text trace |
| 69 | STATE | run, bytes: keep this for the next start |
| 70 | SLOW | run, `u32` line where the called function begins, or 0: it works for long |
| 71 | COMPILED | run, `u32` permissions, `bool` script, `bool` has `wake`, `u32` ms, `u32` most bytes, `u32` bytes kept |
| 72 | ENDED | run, `bool` well; nothing follows for this run |
| 73 | WAITING | run, `u8` how many handlers wait: "Working…" |

Troubles: 0 compile error, 1 warning, 2 fault, 3 memory full, 4 endless, 5 too deep, 6 stopped, 7 defect in HandOS or Rune, 8 the app is not made as it should be. Lines and columns count from 1 and in letters; 0 is unknown.

**Calls.** The functions and their numbers are the table in `calls.rs`; what they mean is in `docs/rune/api`. A place is sent as two decimals. `all`, `find` and `day` of the records take one argument more, first: the number of the record to begin with, and answer `Ok((next, list))`, where `next` is -1 at the end.

Function 120, *permit*, asks for a permission: its number, a text such as an address, and the number of the function that wants it. The answer is `Ok(bool)`. Rune sends it before a function that needs a permission, so that the question comes at the first use. **HandOS checks again at the call itself**, and does not trust that Rune asked.

**What the owner does on a sheet.** *open*, *save*, *folder* (40 to 42), *record* (70) and *write* (90) need the permission and then a page of HandOS's own, which the program cannot see or cover. *read* (43) gives a file of the folder that was chosen last in this run. There is one of these at a time; a second one is refused. A refusal for another reason than the permission, such as a text that is too long, is shown to the owner, and *open*, *save*, *folder* and *write* give `None` or `false` as after Cancel. Whatever takes the page away (Cancel, the lock, a call, an alarm, Home) is the answer `None` or `false`; a recording ends then, and its name is the answer. The program never gets a path. Texts go through the buffer of the state, which is stored before; what the program saves meanwhile goes straight to flash.

A recording lies in the folder `Recordings` of the card and belongs to the owner. The app's own folder has an entry with its name that points there: the byte 255, which no value begins with, and the seconds as `u32`.

**What is older or newer.** A Rune of 3.3 calls 40, 41 and 90 without asking for the permission first: HandOS refuses them, and the program gets `None` or `false`. A HandOS of 3.3 does not know 42 and 43 and has no service for the others: the program gets the refusal below. Both ways it goes on.

**What HandOS cannot do.** `Services::can` says so for each function: in the firmware of today those that need the owner, while only the `wake` of an app runs. The app then gets the refusal "This HandOS cannot do this yet", and the owner is not asked for a permission. A function that gives a `Result` gives `Err` with it; any other ends the handler, and the sentence is shown; in the console it is an error. Functions that only tell something, such as *buzz*, wait for the answer the first time in each run, and after that use the number 0.

## Pages

`u32` run, shape, place, seen; `u8` flags (1: there is a page below, 2: wants keys); text title; `u8` tabs, and if any `u8` the open one and their texts; `u16` choices, and if any text shown and their texts; `u8` buttons (3 at most) and texts; `u8` menu (6 at most) and texts; `u16` parts (64 at most), each as `u16` length and content; then, since 3.1, a `u32` name for each part.

- **shape** changes when buttons, fields or the order of parts change. It tells Rune for which page an event is; see below.
- **names:** two parts of two pages with the same name are the same part: for a field, switch, slider or pop-up the same key in the state, otherwise the first, second … of its kind. 0 for a part that does nothing. HandOS moves the caret, the focus, what is typed and an open choice with the part; without a name they are forgotten when the shape changes.
- **place** stays the same for the same page function, so that the list keeps its position.
- **seen** is the number of the last event that the page takes into account. What the owner typed since then stays on the screen.

Parts, by their first byte: 0 text (`u8` plain, big, bold, small; text) · 1 line · 2 progress (`u16` of 1000) · 3 field (label, text) · 4 number (label, text, `bool` decimals) · 5 switch (label, `bool`) · 6 slider (label, `i32` from, to, value) · 7 pick (label, `u16` chosen or 65535, `u16` count, texts) · 8 list (`u8` 1 opens, 2 ticks; `u8` count and texts of the row menu; text if empty; `u16` rows) · 9 map (`bool` known, place, `u8` zoom or 0, `u16` pins, `u16` points; pins as place and text; points) · 10 drawing (`u8` 1 taps, 2 drags; steps to the end).

A row: `u8` flags (0 no box, 1 empty, 2 ticked; 4 bold), `u8` icon + 1 or 0, texts: main, second, value. A place: `i32` latitude, `i32` longitude, in 1e-7 degree.

Drawing steps, `i16` coordinates in a field of 240 × 264: 0 rectangle x y w h · 1 frame · 2 fill, and `u8` pattern 0 to 4 · 3 line x y x2 y2 · 4 disc x y r · 5 ring · 6 dot x y · 7 text x y, text · 8 icon x y, `u8` · 9 white · 10 black.

**An event for an older page.** The owner acts on the page that is on the screen, and Rune may have sent the next one already. Rune knows the last four pages and which one was on the screen, and decides what the act means now:

| Act | Is done if |
|---|---|
| typed text | the field is still there, and the state still has the text into which it was typed. If the program has changed that, its text stays |
| switch, slider, value of a part | the part is still there. If its key has a number in it, such as `all.0.done`, also no function may have run since |
| choice in the bar, tab | the same key still offers the same text, perhaps under another number |
| button, line of the menu | the shape is the same. Otherwise only if it is still there and no function has run since: a second press of Delete is not for the next record |
| row: open, tick, menu | the row at this place has the same text, and the line of the menu too |
| key, tap, drag | the page still gives them to the same function |
| all of them | it is still the same page function at the same depth |

Everything else is dropped, and the next page shows how it is.

**Pace.** Rune sends the next page only after SHOWN. So an app that moves runs at the speed of the display, and events do not pile up behind pages.

## The life of a run

1. HandOS sends RUN. Rune compiles: PROBLEM for each error and warning, then COMPILED, or ENDED.
2. `start()` or the saved state, then PAGE.
3. EVENT, REPLY and timers call handlers; then a new PAGE. There is also a new one after COVER with false, when a day begins, and when the clock is set. STATE follows a second after the last change, at the latest after ten.
4. CLOSE: STATE, ENDED. Or word 8 of the link: ENDED, without saving. Rune looks at it as often as it calls `give_way`, also while compiling.
5. An error in the program: PROBLEM, ENDED with false.

If ENDED does not come within three seconds after CLOSE, `Session` stops the run; if that does not help within another three, Rune is dead.

**Limits.** The time that one handler works is measured with `now`: 5 seconds until SLOW and 40 until the end, on every machine. Waiting for HandOS counts almost nothing, `give_way` nothing. On a PC only the time counts in which Rune's thread has the processor; the device does not measure that, so there the time of more urgent threads counts too, but at most one second between two looks. Compiling has the same limits. When a limit is reached, for time, memory or depth, the program is condemned: Rune refuses every further instruction. Some of Rune's own functions go on after an error, such as `sort_by`; without that rule a program that nests them would hardly end.

**The console** starts a run with purpose 3: the app's source and kept state, and an expression as line, where `s` is the state. The result comes as one PRINT, errors in the expression as PROBLEM with the file name `>`. Nothing is kept, and both sides refuse every function that changes or shows something.

## Apps from someone else

HandOS keeps beside each app whether it was made here. The file cannot say so. `Session::start` takes this as `Origin`:

- `Services::begins` is called before anything of the app reaches Rune, and `Services::ended` once after its end, however it ends. There HandOS locks the keys and empties the clipboard.
- For `Foreign` apps `Session` never asks for private records, whatever is allowed in Settings.
- While `Session::origin()` gives `Foreign`, HandOS asks for neither the PIN nor the vault.
- The status and title line is drawn by HandOS and begins every page; a drawing cannot reach it. For `Foreign` apps it always begins with the app's name in the launcher: "Name: Title", or only the title if that begins with the name.

After `ended`, memory that the app used may still hold what it saw. HandOS does not wipe it yet; starting the image again would. Foreign apps come from a file on the card, so this is open: see `crates/hand-vault/THREATS.md`.

## What is not possible from an app

There are no calls for the vault, keys, the PIN, raw radio, the charger or the firmware, and none that sends a message: *write* only prepares one for the owner, who may change it and presses Send on HandOS's own page. A test checks the list of functions for this.
