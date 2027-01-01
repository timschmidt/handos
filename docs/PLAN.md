# HandOS development plan

HandOS turns the LilyGO T-Deck Pro into a pocket organiser in the spirit of Palm OS: instant, legible, keyboard and touch, days of battery. It adds what the hardware allows today: offline maps, an SSH terminal, mesh messaging, and apps you write on the device itself in the Rune language. It takes its working method and most of its hardware-independent code from Orpheus, and its display from the `uc8253` driver.

The design packet is part of this plan: [`design/`](../design/) (open `index.html`; rules in `README.md`).

Since 2026-12-25 the goal includes a small IDE for Rune, bindings for the HandOS interface and services, a language reference on the device, and Rune apps in the launcher: see "Rune apps and IDE", decisions D-11 to D-13 and milestone MR. What is built and what was seen on the device is in [STATUS](STATUS.md); here it is only named where the plan has changed by it.

## Read these first

- **Rune fits, but not inside the firmware.** Its compiler and runtime build for the ESP32-S3 without an operating system. They take 2.3 MB of flash, and a release of the firmware fills nearly 4.8 of the 5 MB that its slot has. So Rune is a second image of its own (D-12, D-14).
- **OpenStreetMap's own tile servers forbid offline downloads.** Their policy says "Offline use is not permitted" for `tile.openstreetmap.org`, and also forbids bulk download from their vector server. Offline maps are still fully possible with OpenStreetMap *data* from another host. The plan does that (see Maps).
- **Memory is tight everywhere.** Internal memory first: the display code was cut from about 180 KB to 58 KB, Rune lives entirely in PSRAM, and Bluetooth is in no usual firmware, as its controller takes 28 KB from the main stack even while it is off. Then the slot of the firmware, of which a release has to leave 200 KB free, and then PSRAM. [WORKING](WORKING.md#firmware) says how much is left and where more could come from.
- **One radio, one mesh at a time.** The SX1262 listens to one modulation at once, so MeshCore, Reticulum and Meshtastic cannot be heard together. The owner picks the active network. Reticulum can also run over Wi-Fi at the same time as another network uses LoRa.
- **The two T-Deck Pro models differ.** The 4G modem and the audio DAC share the same pins, so a device has cellular or sound output, never both. HandOS detects which.
- **The bench unit is a V1.1 board,** and the only one HandOS was ever started on. Hardware facts that were not measured on it come from the vendor's V1.0 schematic and source code; display figures come from the driver project's measurements.
- **The display driver had a defect, now fixed.** Black that stayed black across a page change faded. `docs/STATUS.md` has the cause and the figures.

## Decisions (settled 2026-12-24; D-11 to D-13 on 2026-12-25)

- **D-1 Map source.** Build the tool that makes map files from an OpenStreetMap extract. Hosting is decided later; until then the device takes files from the card or from an address its owner sets.
- **D-2 Meshtastic.** MeshCore from its MIT sources. Meshtastic later, clean-room from public documentation, off by default at build time.
- **D-3 Reticulum.** High priority: our own implementation of the protocol, written from scratch. The author states that the protocol is public domain and may be implemented independently under any licence. Only his source code and manual are licensed. Rules that follow are under Mesh.
- **D-4 Licence.** MIT OR Apache-2.0.
- **D-5 LoRa region.** Off until chosen in setup. The bench is in the US: 902-928 MHz. The bench unit has no external LoRa antenna, only the built-in one that LilyGO says every unit has; its LoRa radio only receives for now, with a firmware that has no code to send. The module is the 915 MHz version, as ordered (your word, 31 December 2026). It came without an antenna to plug in, as the version with the built-in one does. With your word, three weak test packets went out without an error on 31 December 2026. Before the mesh itself sends I ask you again, also how strongly.
- **D-6 Orpheus.** A starting point only. HandOS is a separate project and vendors, changes or merges Orpheus code as it needs. A crate that needs little or no change may stay a dependency.
- **D-7 Hardware scope.** The bench unit only, for now. Other revisions and models are recorded but not built or tested.
- **D-8 Repository.** Public, `github.com/timschmidt/handos`.
- **D-9 Bench and display driver.** Both belong to this project now. No lock with another project is needed; a lock file still stops two of our own tools from colliding.
- **D-10 SIM and paid services.** Tested with a SIM you supply; no calls or messages without your number and permission.
- **D-11 App language.** Rune replaces the WebAssembly apps once planned for after 1.0. One way to write apps, not two.
- **D-12 Flash space.** Rune gets 3 MB. The world overview map moves to the card, and the record store shrinks from 5 to 3.75 MB. By my estimate that means a limit of 10,000 events instead of 20,000 if notes are to keep about 1.3 MB. *Changed by D-14:* 2.5 MB for Rune and 2.25 for the records.
- **D-13 Apps from other people.** Allowed from a file, card or mesh, never started by themselves, always with the list of what they ask for. HandOS will not call this safe: Rune's own book says its limits are only "meant to move Rune toward running untrusted code", and nothing in the hardware stops a faulty app yet. Correction: an earlier version said the chip has no memory protection. It has a permission controller and a "world controller" that could fence off the Rune image; the first was tried in R.3 and dropped.
- **D-14 A new flash layout before the first release.** With encryption for the web, music, sync, time zones and games the firmware needs about 4.4 MB, and the rest of 1.0 some 0.5 MB more. So each slot grows to 4.75 MB and the record store shrinks to 2.25 MB. The language reference moves into the Rune image, which becomes a general second image; codecs and speech can follow if space runs short. Without the second image the start, lock, notes, calendar, alarms, messages, maps and updates still work. After the first release this layout cannot change any more. *Changed once more on 2026-12-31:* Bluetooth and the protection against quantum computers together left 11 KB, so each slot has 4.94 MB now, and Rune's place 2.6 instead of 3 MB. *And on 2027-01-01,* when all parts for 1.0 had come together: 5 MB for each slot, 2.5 for Rune. Records, messages and settings stayed where they were both times. *From the same day* the letters of books and the lexicon of speech lie in the Rune image too: the firmware can do without them for a while, and its slot had more need of the room.

## What 1.0 contains

- **System:** launcher, menus, quick panel, global Find, notifications, lock, night mode, settings, first-start setup, signed updates, crash reports, backup.
- **Organiser:** Calendar, Contacts, Tasks, Notes, with categories, private records, alarms and desktop sync.
- **Communication:** Messages (Reticulum, MeshCore and SMS in one inbox), Phone on the 4G model.
- **Maps:** offline vector maps, online browsing, search, position, tracks, waypoints, mesh contacts.
- **Terminal:** SSH, USB serial and a local shell.
- **Tools and media:** Files, Vault (passwords, keys, one-time codes), Clock, Calculator, Reader, Pictures, Recorder, Games, Sensors; Music on the audio model.
- **Rune:** editor, language reference, and your own apps in the launcher, all made on the device.
- **All fitted hardware in use,** with a hardware test page that proves it.

After 1.0: Mail, CalDAV and CardDAV, Meshtastic, USB HID and MIDI from Orpheus, route planning.

Not planned: running Palm OS programs, a web browser, camera, Bluetooth audio (the chip has only Bluetooth Low Energy), a magnetic compass (no magnetometer; heading comes from GPS movement).

Order of importance when goals conflict: never lose the owner's data; never transmit unlawfully; respond at once; last for days; then features.

## Hardware

### Main facts

- ESP32-S3, two cores, 512 KB SRAM, 16 MB flash, 8 MB PSRAM on a *quad* SPI bus (slower than octal; the octal pins carry the shared SPI bus).
- E-paper 240 × 320, UC8253, about 129 dpi. The driver sustains 30 frames a second with new content visible after 25.7 ms.
- Display, SD card and LoRa share one SPI bus: SCK 36, MOSI 33, MISO 47; selects 34, 48 and 3. Display DC 35, busy 37.
- All sensors share one I2C bus: SDA 13, SCL 14.
- No real-time clock chip and no 32 kHz crystal, so the clock drifts in sleep and is lost without battery.
- No power button. The schematic has two buttons, BOOT (GPIO0), which we use as the side key, and RST/EN, a hard reset. The maker does not say where RST sits or whether it can be reached with the case closed.
- USB flashing/console and USB device modes share one port: while the device acts as a card reader, the debug link is gone. It comes back by itself, without a restart (8.6).

### Parts and what uses them

- **Touch** CST328 or CST3530 (0x1A, interrupt 12): all of the UI; identified at start-up.
- **Keyboard** TCA8418 (0x34, interrupt 15), backlight 42: typing, wake from sleep.
- **LoRa** SX1262 (enable 46, reset 4, interrupt 5, busy 6): mesh, spectrum view, PC radio-modem mode. The chip answers on the unit. Until band and antenna are confirmed the firmware is built without the code that sends, a lock before the chip's select line passes a receiver's commands only, and the gate looks for both in the finished image.
- **GPS** u-blox MIA-M10Q (enable 39, RX 44, TX 43, pulse 1) with its own backup cell: maps, tracks, time.
- **Wi-Fi and Bluetooth LE** (in the chip): network, sync, phone companion, BLE keyboards.
- **Cellular** A7682E, 4G model (enable 41, power key 40, UART 10/11, ring 7, reset 9, DTR 8): SMS and calls behind the feature `cellular`, tried on no device; data later. See [Cellular](#cellular).
- **Audio** PCM5102A, audio model (I2S 7/8/9): Music, alarms, screen reader.
- **Microphone** PDM (17/18): Recorder and voice notes on both models. The pin that chooses its half of the clock is not connected (V1.1 schematic, page 4), so the firmware listens in both and keeps the one that is not silent. Only I2S0 can turn its bits into samples; the converter has I2S1.
- **Motion** BHI260AP (0x28, interrupt 21): steps, raise to wake, orientation. It needs Bosch's program, 104 KB under the BSD 3-clause licence, which lies in the Rune image.
- **Haptics**: motor on GPIO 2 (V1.0) or DRV2605 (0x5A, V1.1).
- **Light** LTR-553 (0x23): V1.0 only; night mode and keyboard light.
- **Screen light** PWM 45: in the pin list of V1.1, but the bench unit has none, so HandOS offers it only where the board's port says so. The keyboard light on 42 follows it there, as V1.1 has no light sensor.
- **Power** BQ25896 charger (0x6B) and BQ27220 gauge (0x55): battery page, charge limits, storage mode.
- **SD card**: maps, media, backups. Nothing tells the ESP32 that a card came or went: the socket's contact goes to the modem only (V1.1 schematic, page 6). So the firmware asks every 3 s while the device is used. **USB**: sync, serial, card reader.

### Differences between boards

- V1.0 has no reset line to the panel: a stuck panel needs its power removed for about 10 s. V1.1 resets it on GPIO 16.
- Touch reset is GPIO 45 on V1.0 and 38 on V1.1. GPIO 45 is the screen light on V1.1 and 38 is a sensor supply on V1.0. **So the revision must be known before either pin is driven.**
- Detection: probe 0x5A first (present means V1.1), then 0x23 (present means V1.0). If neither answers, leave both pins alone and ask the owner in setup.
- Model detection (4G or audio): the owner says it in the setup or under Settings, Sound; a released firmware drives none of the audio pins before. A check would enable modem power and look for an answer on its UART first; it needs a 4G unit to be tried on. See `allow` in `fw/src/sound.rs`.

### To verify on the bench, in this order

1. Answered: the bench unit is a V1.1 board (found by probing) and the audio model (stated by the owner). It has no modem.
2. V1.1 schematic, read in full.
3. Answered: the unit was ordered as the 915 MHz version, so its SX1262 module ("HPB16B3" on the V1.1 schematic) is for 902-928 MHz. What is left is the built-in antenna: LilyGO (T-Deck-Pro issue 24) and the hardware page of Meshtastic say that there is one; nobody has seen it in this unit, and how well it works beside a USB cable is not known. An external antenna goes on the USB-C socket: the V1.1 schematic joins the LoRa antenna line to its SBU contacts, so it takes the only port, and cables that carry SBU touch the antenna line. Hints, no proof: LilyGO's branch for V1.1 carries the data sheet of an AcSiP S62F (865 to 928 MHz), while an example in it names 433.5 MHz; nothing public was found on "HPB16B3". `lora floor` measures the noise on some frequencies, but a receiver hears mostly itself: only a strong station nearby that is loud in one band and missing in the other says something, and then about module and antenna together. The marking on the module's lid, or the order, says more.
4. How much power narrow LoRa channels may use in the US. As read by us, not by a lawyer: a fixed channel under 500 kHz falls under 47 CFR 15.249, about -1.25 dBm radiated, while 500 kHz falls under 15.247 with up to 1 W. The usual US MeshCore channel is 62.5 kHz wide. The driver keeps to this reading; the owner decides before the first transmission.
5. Whether battery temperature is measured. A first reading (29 °C, equal to the board's) says yes, against the schematic; it must still follow gentle warming. Until then HandOS does not charge.
6. Whether storage mode (battery disconnected in the charger) can be left without USB.
7. Sleep current of the bare board. A vendor photo shows 0.34 mA.
8. Licence and size of the BHI260AP firmware.
9. Sleep-clock drift over 12 hours, warm and cold.

## Architecture

### Toolchain

- Rust, `no_std`, Embassy, as Orpheus and the display driver. The Xtensa compiler is version 1.100. It has a fault: functions whose local variables need more than 16-byte alignment go wrong. `tools/check_stack.py` looks for them in every finished firmware.
- Target set: `esp-hal` 1.3, `esp-rtos` 0.5 (sleep support), `esp-radio` 1.0 (release candidate), `embassy-net` 0.9, `trouble-host` for BLE, `sunset` 0.6 for SSH.
- All versions are locked. Upgrades are their own work packages, checked on the device.

### Crates

- `hand-ui`: drawing, text, widgets, layout. Forked from `orpheus-ui`, which is fixed to a 128 × 128 colour screen. Reads `design/tokens.toml`.
- `hand-apps`: every screen, behind service traits, no hardware access. Same `Screen`, `Nav` and resume-record pattern as Orpheus.
- `hand-pim`: records, store, search, recurrence, import and export.
- `hand-map`: tile format, projection, drawing, name index. Shared by device and PC tool.
- `hand-term`: the terminal: its state, its faces, how it is drawn. `hand-ssh`: SSH and SFTP on a patched `sunset`. `hand-net`: TLS, web, map downloads, time, updates. `hand-meshcore`: MeshCore and the common message model. `hand-radio`: the SX1262 with the legal limits. `hand-rns`: our Reticulum implementation, usable on its own. `hand-wg`: WireGuard.
- `hand-vault`: key derivation and encrypted records.
- `hand-hid`: keyboards that speak HID, from their reports to keys. `hand-blue`: those over Bluetooth LE, a filter in front of `trouble-host`.
- `hand-system`: puts the real services behind the screens' traits.
- `hand-edit`: the editor core for code. `hand-reference`: reader and search of the Rune reference.
- `hand-rune`: the Rune engine, its HandOS bindings and app packages; runs in the simulator too. Its editor screens are in `hand-apps`.
- `hand-board`: pins, revision detection, drivers, bus arbiters.
- `fw`: the firmware: tasks and wiring only. `hand-sim`: the simulator on a PC. `hand-web`: the same in a browser. `xtask`: every developer command. `hand-sync` and `handsync`: the sync, on the device and on the PC.
- `hand-install`: the page Install. `hand-trial`: a new firmware on trial. `hand-cuts`, `hand-soak` and `hand-testkit`: for tests only.
- **Taken from Orpheus, vendored and changed where useful:** file system (FAT and exFAT), settings, books, images, one-time codes, codecs, DSP, player, library index, metadata, recorder, speech, update, USB, games (Bricks and Salvo need a new layout).
- **Left behind:** chip support, demand pager, Bluetooth module, FM radio, tape.
- The existing `t-deck-async-drivers-rs` is a reference for sensor, GPS and keyboard drivers; each is reviewed before reuse.

### Tasks and cores

- **Core 0:** Wi-Fi, BLE, network, mesh, modem, storage, audio, PIM store.
- **Core 1:** input, UI and display, so that no radio can delay a frame.
- Tasks talk through fixed-size channels. The UI never waits on storage or network: it shows cached data and is told when more arrives.
- Each app runs as a state machine inside the UI task; long work runs in services that outlive the screen.

### Shared buses

- SPI has one owner task with three priorities: display uploads, LoRa interrupts, SD transfers. SD work is cut into chunks of at most 2 ms. A display upload takes about 4 ms of each 33 ms, so the bus is mostly free.
- I2C has one owner at 400 kHz; touch and keyboard go first. Chips that stop answering are reset and reported, never waited for.

### Memory

Budgets, checked by the build and measured on the device:

- Display: at most 64 KB instruction RAM and 49 KB data.
- Radios: at most 150 KB internal, with Wi-Fi and BLE both on. That did not fit: in a firmware with Bluetooth its controller rests while https or something else needs the memory, and the usual firmware has none.
- UI, services and stacks: at most 130 KB internal. The rest is reserve, at least 40 KB.
- PSRAM, 8 MB: 2.25 MB are Rune's, 2 MB are the room in which a code is compared and which large work borrows meanwhile, and 3.75 MB are for all else, of which 64 KB have to stay free. `tools/check_psram.py` adds it up for each firmware.
- System code allocates nothing at run time. Radio, TLS, maps and codecs get their own fixed arenas; a full arena stops one app, not the system. Rune allocates as it runs, but only from its own arena.

### Flash (16 MB)

- Two firmware slots of 5 MB (D-14), so an update can fall back.
- One Rune image of up to 2.5 MB less 16 KB, which hold its signatures: compiler, bindings and reference. It exists once. If its update breaks, HandOS runs on and only Rune apps wait until it is written again. An update writes it only after the new firmware has passed its trial, so that a firmware that fails comes back to its own Rune image. Firmware and Rune come in one signed file; a release starts only a signed Rune image, and one whose interface version matches.
- Record store 2.25 MB (D-14), messages 1 MB, settings and crash log 0.19 MB, boot data 0.06 MB. The world overview map moves to the card.
- Fonts and icons are part of the firmware: measured, they need about 0.1 MB, not the 2 MB first planned.
- The organiser works completely without an SD card.

### Data

- Records live in an append-only log in internal flash with checksums and wear levelling. A power cut loses at most the edit of the last second.
- Every record has an id, category, private flag, change counter and deleted marker; that is enough for two-way sync.
- Nightly backup to SD when present: 7 daily and 4 weekly. One file with the stores as they lie in flash, so what is sealed stays sealed; without the lock, whose PIN could be guessed from it. Going back lays it ready in the slot of the other firmware and copies it into place at the next start, so that a cut at any moment is finished there.
- Open formats out: iCalendar, vCard, Markdown, CSV, GPX.
- Limits for 1.0 with the store of D-14: 10,000 events, 2,000 contacts and 1,000 tasks together, and notes of up to 32 KB each with about 0.7 MB for all of them, to be checked by tests with full stores. (First planned were 5,000 notes; at full length those would need 160 MB.)

### Power

- **Active:** screen and touch live. **Doze:** after 3 s idle, image stays, chip in light sleep, any key or touch wakes it. Not while the Bluetooth controller runs: whether that lives through light sleep has not been tried.
- **Standby:** lock screen drawn, panel unpowered, LoRa may listen, alarms armed.
- **Off:** deep sleep, side key wakes. **Storage:** battery disconnected.
- Each driver switches its own part off when nobody needs it, and the page "In use" shows what is on and for whom. Common leases for all parts (`hand_board::power`) are written and tested, but nothing uses them: the drivers did not need them.
- Who only looks after something wakes the processor together with the others, at full 5 or 60 seconds since the start.
- The battery page keeps a week, hour by hour, and estimates from the use of the last day. Below 5 mA the gauge counts nothing, so what sleep takes comes from data sheets until a battery has been let run empty once.
- Battery saver at 15 %: Wi-Fi, BLE, GPS off, 15 fps, mesh receive in windows. At 3 %: save and switch off. Switch off itself works on the unit, with a timer as the way back; until the side key was seen to wake it, the device saves at 3 %, says so and stays on.
- Development builds stay awake while USB is attached, because light sleep drops the debug link.

### Time

- Source order: network time from three servers that must agree, GPS, cellular, mesh (marked approximate). If the owner chooses to set it by hand, nothing else changes it.
- In sleep the chip's own oscillator counts, corrected by the measured drift. What the crystal itself is off by is measured between two times from satellites or servers, kept, and put right (`hand_system::drift`). Alarms wake early and re-check.
- After an empty battery the device says that the time is unknown instead of showing a wrong one. The GPS receiver does not keep the time either; it has to find satellites first.

### Security

- PIN or passphrase; keys derived with Argon2id in PSRAM; growing delays after wrong tries.
- Defaults, open to the owner's change: setup offers PIN and generated passphrase side by side and says what each is worth; it offers a recovery code to write on paper; after a restart, sealed Wi-Fi and mesh keys wait for the first unlock; the longest wait is one hour; wrong tries never erase anything unless the owner switches that on; the lock is not tied to the one device.
- Vault, private records, SSH keys, mesh keys and Wi-Fi passwords are encrypted at rest. Other records are not by default, and setup says so.
- Honest limit: without the chip's secure boot, someone with the device in hand can replace the firmware. Burning those fuses is irreversible, so HandOS documents it and never does it.
- Updates are signed; the device refuses unsigned images from the network. USB flashing always works for the owner.
- Random numbers come from the hardware generator only while its entropy source is on; key creation enforces that.
- TLS verifies certificates, by `rustls` with a small dated list of roots. Without a set clock nothing connects.

## User interface

The design packet is the specification: every screen, with tokens, icons, key map and movement rules. [Its README](../design/README.md) counts them. Implementation rules:

- `hand-ui` draws into the driver's 1-bit frame and hands over whole frames; the driver finds the changes.
- Key or touch to first changed pixel: at most 50 ms. App open: at most 150 ms, or at most 300 ms from SD.
- Dragging runs at 30 fps. After it stops, the driver's own clean-up removes ghosts.
- The four grey levels are used in Pictures only. The driver's newest commit reports that its grey test now passes under night light; its documents still list it as failing, so re-check before use. Not used yet: it would take two grey frames, some 38 KB of PSRAM, and only the real glass can show whether it is any good.
- Fonts are rasterised on the PC from the same sources as the packet: Latin, Greek and Cyrillic in 1.0.
- Text input: sticky modifiers, symbol sheet, key repeat, selection, clipboard, undo, optional word completion.
- Each packet screen becomes a golden image. A changed image needs a reviewed update of the packet.
- The 4 × 8 face for 80 columns in the terminal is our own: `crates/hand-term/fonts/hand-4x8.bdf`.

## Apps

"Done" always also means: golden images, keyboard-only and touch-only use, empty and error states, stays inside its budgets, and one photographed run on the device.

- **Launcher, Find, quick panel, Settings.** Categories, type to jump, badges, app switcher. *Done when* any app opens in at most two actions and Find shows first results within 200 ms on full stores.
- **Calendar.** Day, week, month, agenda; repeats with exceptions; time zones; alarms with snooze. *Done when* recurrence matches a reference library over generated rules and an alarm fires within 2 s from standby.
- **Contacts.** Look-up as you type, categories, favourites, mesh identity, share by mesh, QR code or file. *Done when* 10,000 records filter within 100 ms per letter.
- **Tasks.** Priority, due date, category, repeats, notes. *Done when* ticking works from the list with one key and Undo restores it.
- **Notes.** Plain text, headings and lists in Markdown, find, voice notes, private. *Done when* pulling power while typing loses at most one second.
- **Messages.** One inbox for mesh and SMS, delivery in words, quick replies, position sharing by explicit choice. *Done when* 5,000 messages scroll without delay and unsent ones survive a restart.
- **Phone** (4G). Dial, answer, recent calls, in-call keypad. *Done when* an incoming call wakes the device and can be answered in 2 s. Emergency calling is not promised, and the app says so.
- **Files.** Card and internal store, copy, move, rename, delete to Trash, open with, send. *Done when* pulling the card at any moment damages no other file.
- **Vault.** Logins, notes, SSH keys, one-time codes, password generator, encrypted export. *Done when* codes match the published test vectors and a memory dump after lock holds no secret.
- **Clock.** World, alarms, timer, stopwatch. *Done when* a timer survives sleep and restart.
- **Calculator.** Scientific, tape, units, hex and binary. *Done when* it matches a high-precision reference over generated input.
- **Reader.** EPUB, text, Markdown; bookmarks; remembers place. *Done when* a page turns within 100 ms and a 10 MB book opens within 2 s.
- **Pictures.** JPEG, PNG, BMP, GIF, QOI; zoom by fingers and keys, pan, turn; one for the lock page. *Built,* without the greys: see "Display".
- **Recorder.** FLAC, ADPCM or WAV (no Opus: none of our libraries has an encoder; ADPCM takes 8 KB a second), markers, a line in a note. *Done when* one hour records without a gap while the screen is used.
- **Music** (audio model). Orpheus player, library and codecs. *Done when* FLAC plays without gaps during map dragging and Wi-Fi traffic. If quad PSRAM is too slow, codec state moves to internal memory.
- **Games.** 4096, Solitaire, Blocks, Bricks, Salvo, re-laid for this screen. One is in memory, and each is kept where it was left. *Done when* all five can be played by keys alone and by touch alone, a restart, the lock or an alarm loses no game, and an hour of play makes at most some 150 records in the flash.
- **Sensors and hardware test.** Motion, steps, light, radio levels, GPS detail, battery; a guided test of every part with a saved result, also as a text on the card.

## Maps

- **Data.** OpenStreetMap vector data. Source files are PMTiles, a single-file format read by HTTP range requests, for example cut from the Protomaps planet build with its `pmtiles extract` tool.
- **Host.** Protomaps discourages direct use of its download server, so files are copied to your own host or card.
- **On the device.** Select an area, choose detail, see the size, save. The device fetches only the needed tiles, converts them to a compact form and writes a `.hmap` file. Downloads resume after a break.
- **On the PC.** `cargo xtask maps` builds the same `.hmap` from an extract for large regions, or serves an extract on the local network.
- **Raster sources.** `tile.openstreetmap.org`, for viewing only and off at first: what is on the screen once it lies still, kept for a week at least in one file of 18 MB at most, with a user agent that names the project, and nothing fetched ahead. This is fixed in code. Built; other addresses can come later.
- **Attribution.** "© OpenStreetMap contributors" is always on the map, and in every exported picture.
- **Drawing.** Vector tiles are drawn once to 1-bit pictures of 8 KB each and kept in PSRAM. Dragging only copies ready pictures. Styles: street, trail, and both in white on black with Night; large names come with large text.
- **Functions.** Position and accuracy, follow, heading from movement, distance, scale, search by name and by eight categories near here (fuel is not in the format), coordinates (degrees, UTM, MGRS), waypoints, GPX in and out, track recording with statistics, mesh contacts that share a position.
- **GPS.** Hot start through the backup cell. At each start the receiver gets the time, and the last place as long as HandOS runs; it reckons the orbits that it has heard some three days ahead by itself. Orbits from the network (AssistNow) need an account with u-blox, so they stay out; the gate for such a file, `assist::for_today`, is there and has no caller; power-save modes for tracking; satellite page.
- **Done when:** a 30 km area downloads, survives a break in Wi-Fi and works in aeroplane mode; dragging holds 30 fps over loaded tiles; missing tiles draw in at most 150 ms each; an 8 h track records on one charge; search over a country file answers within 1 s.

## Terminal and SSH

- **Emulation.** `xterm`-compatible subset with a published terminfo entry; UTF-8; alternate screen; scroll regions; colours mapped to bold, inverse and underline. Text sizes for 30, 40, 48 and, sideways, 80 columns.
- **Input.** Strip with Esc, Tab, Ctrl and arrows; `mic` key as Ctrl; symbol sheet for `| ~ \ [ ] { } < >`; snippets.
- **SSH.** `sunset`: Ed25519 keys and passwords, host keys remembered, strong warning on change, keep-alive, two sessions with some 1,100 lines of scrollback each. Three with 5,000 lines were planned; a session costs about 120 KB of PSRAM (60 for the terminal, 64 for the connection), and there is no room for a third.
- **Jump hosts** ("via attic" in the packet): one, not several in a row. Port forwarding was added to our copy of `sunset`.
- **Sleep.** Light sleep would drop connections. A session holds a Wi-Fi lease with modem sleep; the battery page shows its cost. Mosh is considered after 1.0.
- **Also:** SFTP get and put, and a local shell that reads the card, asks the network (`dns`, `tcp`, `http`) and says how the device and its radios are and what has failed: built. It changes nothing, so it has nothing to ask. Telnet for local equipment, also behind a jump host: built. Open: USB serial.
- **Done when:** `vim`, `htop`, `tmux` and `less` work against current OpenSSH; the `vttest` parts we claim pass; a key press echoes on the panel within 100 ms plus network time; the parser survives fuzzing.

### Protection against quantum computers
Asked for by the owner on 2026-12-31, after openssh.org/pq.html. Whoever records encrypted traffic today can read it once a large quantum computer exists ("store now, decrypt later"). So key exchanges come first; signatures only have to be changed before such a computer exists, except where a key is built in for years.

- **PQ.1 SSH key exchange.** *Built, and seen on the unit.* `mlkem768x25519-sha256` (RFC 10042, OpenSSH's default since 10.0) is the first choice. The exchange was made to need less stack, so the thread has 56 KB instead of 48.
- **PQ.2 Say so.** *Built, and seen on the unit.* Where a server offers no such exchange, the terminal asks before a password or key is used, as OpenSSH warns since 10.1; the owner can exempt a host. The host's page names the exchange that was used.
- **PQ.3 Older servers.** *Built, and seen on the unit.* OpenSSH 9.0 to 9.8 has only `sntrup761x25519-sha512`, the second choice. The library, `sntrup761`, is of one author and not audited, so it counts only together with X25519. Finding its key is reckoned to hold the thread for more than a second.
- **PQ.4 TLS.** `X25519MLKEM768` for maps, updates, feeds and apps, as the first choice, with the older ones for servers without it. Beware of the larger first message, which some old servers do not take. Done for all that uses `hand-net` (RFC 10024), seen on the unit; nothing is tried again without it, `crates/hand-net/README.md` says why. Open: telling the owner for apps too.
- **PQ.5 Updates, before the first release.** Built; a file with both signatures cannot be tried on the unit before there are keys. Each update has two signatures, Ed25519 and SLH-DSA-SHA2-128s, both needed; `crates/hand-update/src/signature.rs` says why this one and not ML-DSA. One file holds both secret keys, and a release can bring a new pair. A small file beside it on the website, under the same two signatures, tells of a new version and what is new in it. Open: the owner makes the keys.
- **PQ.6 Sync.** Built, and seen on the unit. The pairing and each session have ML-KEM-768 beside X25519, so that neither a recording nor a key stolen later opens them. What a recording from before would have given away is at the head of `crates/hand-sync/src/lib.rs`.
- **PQ.7 SSH host and user keys.** `ssh-mldsa44-ed25519`, which OpenSSH has on since 10.6. Left out for now, and no gap today: nobody can forge a login in the past.
  - `ml-dsa` 0.1.3 was measured on the PC, ML-DSA-44 with `opt-level = "s"`. Checking takes 90 KB of stack, signing 86, making a key 168. With its feature `alloc`: 42 KB of stack and 30 of heap, 70 and 5, 106 and 66. The thread of SSH has 64 KB, of which a change of keys takes 48 by the machine code; the heap is internal RAM, which is short.
  - There are published ways in less than 10 KB, which make the large matrix again piece by piece. `ml-dsa` does not do that, and lattice code of our own that nobody has checked is not worth it for this.
- **PQ.8 WireGuard.** The protocol has no such exchange. The preshared key of its `.conf` file is supported, from a file and by hand, and the guide explains it, as it is the protection that exists. The page of the VPN says whether there is one.
- **Not in our hands:** Reticulum, MeshCore, Meshtastic, Bluetooth and WPA2 have fixed protocols without it. The guide says so where people write messages. What lies on the device and the card is encrypted with 256-bit keys, which are not concerned.
- *Done when* a current OpenSSH client setting and a current OpenSSH server give no warning against us, the unit connects with the new exchange beside Wi-Fi, a tile map and a message, a server without it brings the warning, and the guide names what is protected and what is not.

## Rune apps and IDE

### What was measured (2026-12-25, on the bench unit unless stated; Rune's main branch at `01004d6`, on its way to 0.15)

- **Code for the ESP32-S3:** 2.30 MB with compiler, runtime and standard modules, optimised for size; 0.08 MB more with the formatter.
- **On the device, once per start:** 0.57 s and 1.65 MB of PSRAM for the language itself; no internal memory.
- **Compiling on the device:** 58 lines in 0.16 s, 208 in 0.6 s, 446 in 1.25 s, with 0.1, 0.4 and 0.75 MB at the peak. While Wi-Fi scans and the screen scrolls it takes up to twice as long.
- **Running, per second:** 170,000 empty loop turns, 48,000 function calls, 19,000 small objects, 7,500 steps of string work. Enough for lists, forms and simple games; heavy work belongs in HandOS functions.
- **Stack:** 23 KB for these scripts, in PSRAM.
- **Not solved:** scrolling falls from 30 to about 18 new pictures a second while Rune works at full load. Rune will pause while something moves on the screen.
- **Atomics in PSRAM** cannot be trusted between the two cores. The Rune image is therefore built without that instruction, and a checker proves it on the finished image.
- **Licence:** MIT or Apache-2.0, like HandOS.

### The engine

- One Rune thread on core 0 with its stack and memory in PSRAM. The interface never waits for it: the app sends a description of its screen, and `hand-ui` draws it at full speed.
- Every event has an instruction budget and every app a memory limit. An app that runs too long shows "not answering" with Wait and Stop. An error shows the line and leads to the editor.
- One Rune app is in front at a time. Others keep their saved state, not their memory.
- A saved compiled form needs Rune's standard-library build today. Until that is changed, an app is compiled when it is first opened and kept in PSRAM while there is room.

### Bindings

- **Interface:** screens, lists, fields, buttons, menus, dialogs, banners, tabs, a canvas, keys, touch, timers, movement at up to 30 fps. The same widgets as the built-in apps, so a Rune app looks and behaves like them, with keyboard and touch.
- **Organiser:** read and write events, contacts, tasks and notes. Private records only while unlocked, only if allowed, and only for apps made on this device.
- **Device:** position, motion, battery, clock and alarms, haptics, sound, microphone, clipboard.
- **Maps and network:** show a place, draw markers and lines; web requests with checked certificates.
- **Messages:** prepare one; the owner presses Send. No app sends by itself, and the radio's legal limits stay below everything.
- **Storage:** its own folder and settings; other files through a picker, text of 32 KB at most.
- **Never:** the Vault, keys, raw radio, charger, firmware.
- **Apps from other people** run with the owner's keys wiped from memory: vault, private records and clipboard are closed first, and the PIN is asked for only after the app has ended. One line of the screen belongs to the system, so that an app cannot imitate the lock screen. Opening such an app's source and accepting it as your own lifts this. Details in `crates/hand-vault/THREATS.md`.
- **Permissions** are named in the app, asked at first use and can be taken back in Settings.
- Functions, their descriptions and the reference come from one source, so they cannot disagree. A test runs every example.

### The IDE

- **Projects:** list, new from a template (list, form, canvas, timer, map), copy, rename, history of saved versions.
- **Editor:** 40 columns, or 80 sideways; bold for keywords and underline for errors, since there is no colour; automatic indent and brackets; undo; find and replace; go to function; format. A strip with `{ } ( ) [ ] | ; : "` because the keyboard has no braces; `$` types `=`, and `mic` with a letter types a sign. With automatic pairs a typical ten-line function takes 162 key presses instead of 333 (counted by a program, for someone who makes no mistakes).
- **Help while typing:** completion of names and HandOS functions, with their arguments. Rune's own language server needs a full operating system, so this is ours.
- **Run:** one key compiles and starts; the errors are a list, and Enter goes to the place. Output and printed values stay readable beside the code. A console tries single lines.
- **Large text:** the editor holds files that are too large to compile and says so before Run.

### The reference

- On the device and usable offline: the language, its standard functions, and all HandOS functions, with search and an example each. "Try" copies an example into a new project.
- The language part is adapted from Rune's own book (about 106 KB of text, same licence, named as the source); the function part is generated. All of it is compressed into the Rune image, which leaves about 0.6 MB for it and the bindings.
- A key in the editor opens the page for the word under the cursor.

### Rune apps as real apps

- "Add to launcher" asks for name, icon and category. The launcher keeps the last version that ran without an error, so a half-finished edit never breaks an app in use. Icons come from the HandOS set or from a small 1-bit editor.
- From then on the app is like any other: launcher, categories, Find, app switcher, badges, notifications, alarms that wake it, its page in Settings, backup, removal. What differs is "Edit" in its menu and a diamond in its title. One from somebody else has a white title with a person, which no app can draw, hide or imitate.
- An app is a folder with source, icon and permissions. It can be shared as one file. By card this is built, both ways; by mesh it is not planned for now.
- **Done when**, on the device and without a PC: a small list app is written from a template, run, corrected after an error, added to the launcher, found by Find, opened after a restart, and removed. An installed app of 200 lines opens within 1 s, or 150 ms when already compiled. An endless loop and a full memory stop only the app. The interface keeps 30 fps meanwhile.

## Mesh

- **Common layer.** Contacts, channels, messages, delivery state, positions and signal are the same for every network, so Messages and Maps do not know which one is active.
- **Reticulum** (`hand-rns`), written from scratch, `no_std`, with its own tests:
  - Packets, destinations, announces, path finding, links, resources and channels; then LXMF messages, which Messages shows like any other.
  - Interfaces: LoRa with RNode-compatible framing, TCP and UDP over Wi-Fi, serial over USB. LoRa and Wi-Fi can be bridged when the owner turns on transport.
  - Cryptography from reviewed crates: X25519, Ed25519, AES-256, SHA-256, HMAC, HKDF. Nothing home-made.
  - One package writes down the protocol facts in our own words, each with its source and a packet capture that shows it. The code is written from those notes, never translated from the reference source. The author's README objects to machine-made copies of his source and documentation, so this record matters.
  - Tested against the reference program as a black box on the PC: announces, links, transfers and LXMF both ways.
  - Over Wi-Fi the device is a TCP client of one server that the owner enters. It does not pass on for others. Addresses are read out or come by announce; there is no search on the local network, as no public document describes its packets well enough.
  - A message is text of up to 4,096 bytes; why no more is said at `LONGEST` in `crates/hand-system/src/post.rs`. A small picture goes along in LXMF's field for one, text and picture together within those bytes: HandOS sends 192 dots at most in black and white, and shows what its decoders read, which is not WebP. **Larger pictures and files** are not taken. They would need: parts that go straight to a file on the card, sealed, as the whole has no place in memory; bzip2 and the check of the signature over that file piece by piece; a question to the owner before the first part is asked for, while the sender waits only seconds for an answer, so that they are asked to send it again; and limits for the card like those for the store.
  - The author reserves the name for implementations that fully interoperate. We say "Reticulum-compatible" only once those tests pass.
- **MeshCore.** Companion role: adverts, direct and channel messages, room servers, path discovery, acknowledgements, trace. It does not repeat for others by default, as the protocol intends for this role.
  - Written, and only in the simulator: region and network, name, new channels and joining by link, code or key, rooms with a login, repeaters with their status, the way to a node and its trace, and messages that wait for the radio. All of it is behind the feature `mesh-sends`, which no firmware has.
  - Not written: letting `fw/src/lora.rs` send, people's own networks beside the presets, and muting for a time.
- **Phone companion** over BLE follows after the core works.
- **Radio driver.** Written against the SX1262 data sheet with `lora-phy` as reference, since that crate is old. Listen before talk, duty-cycle accounting per region, power limit per region, all below the protocol code so no app can bypass them.
- **Interoperation tests.** Captured packets as test vectors, two simulated nodes on the PC, then a second real MeshCore node.
- **Meshtastic, if D-2 allows.** Written only from public documentation, with a written record of sources. Attribution text, no use of the name in branding.
- **Done when:** LXMF messages pass both ways with a stock Reticulum client over Wi-Fi and over LoRa through an RNode; messages pass both ways with a stock MeshCore device, directly and through a repeater; transmit time never exceeds the regional limit in a 24 h simulation; the device receives in standby.

## Connectivity and sync

- **Wi-Fi:** WPA2; WPA3 as soon as the radio's driver has it (esp-radio 1.0.0-rc.0 does not). Until then a network that offers both is joined with WPA2, and the list says so of one that wants WPA3 only. Saved networks; a test, when the owner asks for it, that tells a network with a sign-in page, and what helps without a browser; own access point for setup and file transfer.
- **BLE:** keyboards are built, behind the feature `bluetooth`, and tried on the unit with a PC that played one, not with a real one; phone companion and sync are not begun. **Cellular:** data on request with a monthly counter, SMS. Automatic choice prefers USB, then Wi-Fi, then cellular.
- **WireGuard VPN** (5.8): built, and seen on the unit on 2026-12-31. A tunnel over Wi-Fi, later over mobile data, for all that HandOS itself does on the network: terminal, maps, time, Reticulum, apps.
  - One tunnel at a time, set up in Settings alone: from an ordinary `.conf` file on the card, which the page finds itself, or typed in the two parts and with the words of OpenWrt, whose routers are the likeliest servers. Without a private key the device makes its own. Both are sealed as the passwords of Wi-Fi are. The file is offered for deletion, and written over first.
  - The protocol is our own, `crates/hand-wg`, from the published paper and on the ciphers that were linked already: no socket, no clock, no random numbers of its own. `sanstun` would have needed a copy of ours without `std` and `ring`, and TLS and SSH have brought in all the rest.
  - Two network stacks, not routes in one: an address may mean one computer inside and another one beside it, and what is open inside stays open while the Wi-Fi changes. `hand_system::tunnel::Ways` says which stack leads to an address or to a server for names. Below the stack of the Wi-Fi a gate looks at each frame, so that nobody who forgets to ask gets past the tunnel.
  - "Nothing beside it" is a switch, and always on if the file leads everywhere. What still leaves while the tunnel is down: ARP, DHCP, the question for the server's name, datagrams to that server.
  - The handshake carries the time, and it must never go back. Before the first of a stretch of 38,400 times is used, its end is written into flash; the next stretch begins there, or at the clock if that is later. So a clock that an empty battery has set back does no harm, and nobody waits for the right time.
  - No sign in the status bar: `design/README.md` has room for what is on, not for what is missing. The row of the Wi-Fi in Radios says "no VPN" instead.
  - Open: what keepalives cost on battery; a server on the Internet; mobile data; IPv6; a second tunnel.
  - *Done when* the terminal reaches a computer that only the tunnel leads to, tested against the Linux kernel's own WireGuard, also after the network changes, after sleep and after a restart, and nothing leaves outside of the tunnel while it is down. On the PC: done.
- **`handsync`** on the PC over USB or Wi-Fi: shows changes on both sides, backs up, then syncs. It writes ordinary iCalendar, vCard and Markdown files, so any desktop tool can use them. Pairing by a code shown on the device.
- *Done when* a random mix of edits on both sides, with breaks at any point, ends with equal stores and nothing lost; real conflicts keep both versions.

### Cellular

Written from SIMCom's manuals (A76XX AT Command Manual V1.12, A7682E Hardware Design V1.05), the 3GPP documents and LilyGO's schematic of V1.1. Nobody has tried it on a 4G unit.

- **When it transmits.** A modem that is on looks for a network and registers, and that is transmitting. After a start its radio is on, and the setting that says otherwise is not kept (AT manual, `AT+CFUN`). So "off" means without a supply: until the owner has chosen "4G model" and then switched Cellular on, after a question. The usual firmware has no part of it, and `tools/check_cell.py` looks for that in the finished image.
- **Pins.** The key goes through a transistor: high presses it. Reset goes to the modem directly, which holds it at 1.8 V, so it is only ever pulled low. The supply is never cut while the modem runs, which can damage its flash; a crash or an empty battery can still do that.
- **Voice.** Known, from the schematic: microphone and earpiece are wired to the modem's own converter, and no digital sound goes between it and the ESP32 (the resistors for that are not fitted). So HandOS only dials and answers; it can neither record a call nor play into it. Guesses, for a 4G unit to answer: which of the modem's sound outputs is wired (`AT+CSDVC`), how loud it is, and whether calls work by LTE (VoLTE) or need 2G, which many countries have switched off. That depends on the operator and the modem's firmware too.
- **Power.** The modem draws up to 2 A for moments, straight from the battery. What that does to a battery that is almost empty, and how long one lasts with it on, has to be measured. The device does not sleep while it is on. Later: the modem's sleep by its DTR line, and waking by its ring line.
- **Data, not built.** PPP over the same UART: `AT+CGDCONT` for the access point, `ATD*99#`, then the frames of RFC 1661 and 1662 with IPCP and PAP or CHAP. It fits into `hand-net` as one more device for the network stack beside Wi-Fi, so that all that uses sockets stays as it is. While frames go over the line no command does: either calls and texts wait, or `AT+CMUX` makes several lines of one, which costs a second layer. At 115,200 baud it is 11 KB/s at best; faster needs `AT+IPR`, and a UART that loses nothing while the flash is erased. Guess: 15 to 25 KB of flash, 6 to 8 KB of RAM, 2 KB more with `CMUX`. It also needs a counter of what was used, an access point to type, and a question before anything large.

## Website
Asked for by the owner on 2026-12-31, after the model of timschmidt.github.io/orpheus: static pages built from this repository, the firmware to try in the browser, and an installer in the browser. Nothing is loaded from other sites, nobody is counted, no cookies.

- **W.1 The site.** *Built and online.* `cargo xtask site` builds it from `site/`, the guide, the design packet and the pictures that the tests make, so no picture is older than the code. Pages: Home (what it is, real screens, what works and what does not, as in STATUS), Try it, Install, Guide, Developers, Hardware, Changes. For phones and desktops, light and dark, readable by screen readers and without JavaScript, except for Try and Install. A check for dead links in the gate.
- **W.2 HandOS in the browser.** *Built and online.* The same crates as in the firmware (interface, apps, stores, vault, maps, terminal, games, Rune), built for `wasm32`, with the simulator's stand-ins below them. Not an emulated chip: drivers and radios are not in it, and the page says so. The picture shows the panel as it behaves, with its ghosts and its two shades. Pointer and touch, and the device's keyboard also drawn, for phones. A made-up card with a map, books and music that may be passed on, with their credits. Own files can be dropped in. Everything stays in the browser, with one button that erases it.
  - Rune apps written there can be saved as a file and opened on a device.
  - What a browser cannot do is hidden or explained: SSH, mail and other plain connections, LoRa, GPS other than a made-up track.
  - *Done when* the first screen comes within 3 s on an ordinary laptop, the download without the card's contents is below 6 MB packed, and a test in a browser without a window compares pages with the golden pictures.
- **W.3 Installing from the browser,** over Web Serial (Chrome, Edge and others built on Chromium; for Firefox, Safari and phones the page names the command line and offers the files). The rules are those of `tools/install.py`, not looser:
  - The first installation saves all 16 MB of the device to a file first, reads it twice, and goes on only after that file is saved. That file brings the maker's firmware back, by the same page.
  - An update writes only the other slot and switches to it, so what the owner wrote stays, and a version that does not start falls back.
  - Only releases, with both signatures checked on the page before a byte is written. A file of one's own only behind a warning.
  - The page asks for the model and says which ones were tried. Until others are, that is the V1.1 audio model alone.
  - Built, tried against a simulated chip, and all steps on the unit on 2026-12-31. The copy is read once and compared with checksums of the chip, instead of read twice, as a reading takes seven minutes.
  - It says how to begin the loader by hand (BOOT and reset), what to do after a broken cable, and that the battery should be charged.
  - *Done when* first installation, update, broken cable, going back to the maker's firmware and a refused wrong file have been seen on a unit, and all of it runs against a simulated loader in the tests.
- **W.4 Publishing.** GitHub Actions builds the site on each push to `main` and publishes it, as the owner has switched Pages on. The files of a release lie on the site itself, as a page may not fetch them from GitHub's release list. Which releases it offers is written in `site/release.json`, with the SHA-256 of every file. The page Install offers nothing before the first release, and says that.
- **Order:** W.1 and W.2 at once; W.3 against the simulated loader at once, on the unit when the owner allows overwriting it; the installer goes live with the first release, after PQ.5.

## How it is tested

- **Simulator first.** The same apps run on the PC and in a browser, with keyboard, touch, and scripted GPS, mesh and network.
- **Host tests:** unit, property and golden-image tests; fuzzing of every parser that reads outside data (map, mesh, SSH, EPUB, vCard, images, NMEA/UBX, AT replies).
- **Bench.** `tools/install.py` installs over the running firmware; `tools/bench.py` reads the log, sends keys and touches and fetches the screen; `tools/film.py` and `tools/panel.py` film and measure the glass.
- **The webcam** shows what no number in the device tells: that the right screen is on the glass, contrast and ghosts. Finer timing comes from the driver's timestamps.
- **What the bench cannot do:** press real keys, move the device, open the sky, or measure current. Those become a short list of checks for you, kept in `docs/USER-CHECKS.md`. A USB power meter or current probe would remove the largest gap.
- **One gate,** `cargo xtask gate`: format, lints, tests, golden images, budgets, licences, and the firmware in each of its builds. Nothing merges without it. What of it GitHub can run is in `.github/workflows/gate.yml`.
- **Every fixed bug gets a regression test.** Those that had reached the owner are listed in [regressions](regressions.md), each with its test. Full coverage and long fuzzing runs come at the end, as in Orpheus.

## Milestones

Sizes are relative (S, M, L). Each package ends with a passing gate and a line in `docs/STATUS.md`.

### M0 Foundations
- **0.1 (S)** Repository, workspace, licences, gate, status, decision and unknowns files, worker rules.
- **0.2 (M)** Update the toolchain; build an empty firmware with radio, network and SSH crates to prove they link together.
- **0.3 (S)** Orpheus port: vendor the chosen crates, build and test each for the new target.
- **0.6 (M)** Map tool: OpenStreetMap extract to map file, with a PC viewer that draws it as the device will.
- **0.4 (S)** Bench tool; identify the board; answer the verification list where the bench can.
- **0.5 (S)** Show the packet screens on the panel and photograph them. Correct the packet where paper disagrees with the drawing.
- *Exit:* photographs reviewed, versions fixed, board known.

### M1 Display and memory proof (go or no-go)
- **1.1 (L)** Shrink the display kernels: one 30 fps set, rare paths in flash. Target 64 KB. The driver now lives in this repository; its history stays in the old one.
- **1.2 (M)** SPI owner task: display at 30 fps while reading SD and serving LoRa interrupts.
- **1.3 (M)** Wi-Fi, BLE and SSH connected while scrolling at 30 fps; record memory and missed frames.
- **1.4 (L)** Black that stays black keeps its depth across 100 page changes, within 5 % of a fresh page on the camera, and ghosts are still removed.
- *Exit:* 1.4 passes, and one hour of the 1.3 load runs with no missed frame and 40 KB free.
- *If it fails:* accept 20 fps while Wi-Fi is on, then Wi-Fi or BLE but not both, then slower drawing from flash. In that order.

### M2 Interface and simulator (after 0.3)
- **2.1 (L)** `hand-ui`: drawing, fonts, tokens, widgets, golden images. **2.2 (M)** Text input and fields. **2.3 (M)** Touch: tap, hold, drag, swipe, pinch. **2.4 (M)** Screen stack, menus, dialogs, banners. **2.5 (M)** Desktop and browser simulator.
- *Exit:* the 16 basic system screens match the packet, in the simulator and on the panel.

### M3 System services (after M1)
- **3.1 (M)** Board layer for the bench unit, with revision detection. **3.2 (M)** Keyboard, touch, haptics, lights. **3.3 (L)** Power states, leases, battery, charging. **3.4 (M)** SD and internal files. **3.5 (M)** Settings and record store with power-cut tests. **3.6 (S)** Time and alarms. **3.7 (M)** Crash log, recovery, two-slot signed update.
- *Exit:* 500 random resets lose no confirmed record; standby current measured.

### M4 Organiser, release 0.1 (after M2, M3)
- **4.1 (M)** Launcher, Find, quick panel, Settings, setup, lock. **4.2 (L)** Calendar. **4.3 (M)** Contacts. **4.4 (S)** Tasks. **4.5 (M)** Notes. These four are built, with private entries of every kind, rules of the owner's own for what repeats, and contacts shared by QR code or file. Open in them: voice notes, sharing by mesh, and the run on the device. **4.6 (S)** Clock and Calculator. **4.7 (M)** Files and backup.
- *Exit:* you use it as your organiser for a week and list what annoys you.

### M5 Network, terminal, vault, release 0.2
- **5.1 (M)** Wi-Fi and network time. **5.2 (M)** TLS with verification. **5.3 (M)** Vault. **5.4 (L)** Terminal. **5.5 (L)** SSH and SFTP. **5.6 (S)** USB serial and local shell. **5.7 (S)** Network updates (built, with the way back to the version before; nothing is published yet). **5.8 (L)** WireGuard VPN. **5.9 (L)** Protection against quantum computers, PQ.1 to PQ.8; PQ.1 and PQ.2 first, PQ.5 before any release.
  - **5.6, the device as host for a serial adapter: by the schematic it can, and nobody has tried it.**
    - *Power:* yes, from the battery. The 5 V line of the socket goes straight to the charger BQ25896 (pin 1), and the pin that allows its boost converter is tied to the supply by R13, 10 kΩ. So one bit over I²C, `OTG_CONFIG`, puts 4.55 to 5.55 V on the socket, limited to 0.5 A or more. The charger does so only while nobody else has 5 V there, and 30 ms later (LilyGO, schematic "T-DeckPro V1.1 25-09-15", page 1; Texas Instruments, BQ25896 data sheet, 9.2.5 and the electrical table). HandOS keeps it off (`crates/hand-board/src/charger.rs`).
    - *Plug:* both CC pins have 5.1 kΩ to ground, so the socket always says that it is a device. With an adapter from C to A, the kind sold for phones, a serial adapter gets its 5 V. What has a C plug of its own and waits for a host to show itself may stay dead (same schematic).
    - *Data:* D+ and D- go to pins 20 and 19. The OTG controller of the chip can be a host for full and low speed (Technical Reference Manual 1.8, chapter 32), and `esp-hal` 1.3.0 has a driver for it (`usb::otg::embassy_usb_host`). Missing are the crate `embassy-usb-host`, which is not among ours yet, and the protocols: CDC-ACM from its standard; CP210x, CH340 and FTDI from papers of their makers or by watching, as the usual drivers are GPL.
    - *Price:* the serial port is away meanwhile, as with the card reader, and comes back the same way (`fw/src/reader.rs`). 100 mA at 5 V are some 150 mA from the battery.
    - *First on the bench, with the owner's word:* the boost with a meter and a resistor on the socket and nothing else plugged in, as a second source of 5 V on the same line must never meet it.
- *Exit:* the Terminal acceptance list.

### M6 GPS and maps, release 0.3
- **6.1 (M)** GPS driver, assistance, power modes. **6.2 (M)** Map format and PC tool. **6.3 (L)** Drawing and dragging. **6.4 (M)** Area download and source rules. **6.5 (M)** Search. **6.6 (M)** Tracks, waypoints, GPX.
- *Exit:* the Maps acceptance list, including a walk with the device.

### M7 Mesh, release 0.4 (Reticulum core after M0, radio after M1)
- **7.1 (M)** SX1262 driver, regions, duty cycle. **7.2 (L)** Reticulum core; needs only a PC, so it starts right after M0. **7.3 (M)** Reticulum interfaces. **7.4 (M)** LXMF. **7.5 (L)** MeshCore. **7.6 (M)** Messages, nodes, channels. **7.7 (S)** Positions on the map. **7.8 (M)** Receive in standby. **7.9 (S)** Phone companion.
- *Exit:* the Mesh acceptance list.

### M8 Sync, media, phone, release 0.5
- **8.1 (L)** `handsync`. **8.2 (M)** Reader and Pictures. **8.3 (M)** Recorder and voice notes. **8.4 (M)** Music, on an audio unit. **8.5 (L)** Modem: data, SMS, calls, on a 4G unit. **8.6 (S)** Card reader. **8.7 (M)** Motion, sensors, hardware test. **8.8 (S)** Games.
  - **8.6** is written and off: the feature `card-reader` of the firmware, until somebody has tried it on a unit. The simulator has it. The owner starts it on a page, with the cable in; the computer may read and write, or only read if the card is locked. HandOS lets go of the card as for **Eject**, and looks it over afterwards. It ends when the computer ejects the drive, by **End**, with the cable, with a lock, after a minute without a computer and after two without a sign of it.
  - *A lock ends it.* To refuse the lock instead would leave notes and messages open to whoever passes by, and that is what the lock is for. So that no copy is cut off on a desk, the device does not lock by itself while the computer is at work: it waits until nothing has moved for five minutes, or for the owner's time if that is longer. While the device is locked nothing leads to it.
- *Exit:* each app's own acceptance. The bench unit is the audio model, so 8.4 is tested on it. 8.5 needs a 4G unit; until there is one, cellular stays marked untested.

### MR Rune (after M4; its first package at once), release 0.6
- **R.1 (M)** Done, go: Rune runs in PSRAM; time and memory are above. 30 fps beside it was solved in R.3.
- **R.2 (S)** Done. Design packet: 24 screens for projects, editor, completion, errors, output, console, reference, adding to the launcher, icon editor, permissions, stopped app.
- **R.3 (L)** Done: Rune is a second image with its own place in flash, checked by hash and version at each start, and replaced when it hangs. Scrolling holds 29 pictures a second while Rune compiles. Tried and dropped: the chip's permission controller, as it would need our own exception handling throughout the system. So a crash inside Rune's own machine code can still restart the device. A release starts only an image with both signatures, and an update brings firmware and Rune in one file. Open: seeing that on a device, which needs the owner's keys.
- **R.4 (L)** Bindings with permissions and limits. **R.5 (L)** Editor and Run. **R.6 (M)** Reference, made by `xtask`. **R.7 (M)** Launcher, Find, alarms, sharing, removal. **R.8 (S)** Five sample apps that are also the test: tip calculator, habit list, weather, track statistics, a small game. The firmware brings them: in the app Rune, New, Samples.
- *Exit:* the "done when" above, done by you by hand on the unit.
- R.4 to R.8 are built, and apps are written, run and kept on the unit. The flash layout cannot change after the first release without erasing the device; D-14 has its sizes.

### M9 Refinement
- **9.1 (M)** Power tuning against measurements. **9.2 (M)** Speed tuning. **9.3 (M)** Large text, screen reader, reduced motion: built, for somebody with weak eyes and somebody who listens to try. **9.4 (S)** German and French as a test of translation: built, for somebody who speaks them to read. **9.5 (M)** A second week of daily use, then fixes.

### M10 Release 1.0
- **10.1 (L)** Coverage, long fuzzing, 72 h soak: `cargo xtask coverage`, `cuts` and `soak` are there, and a soak goes on after a stop; the 72 hours themselves are still to come. **10.2 (M)** Security review by someone who did not write the code. **10.3 (M)** User guide, site with the simulator, browser installer: built; the installer waits for a release. **10.4 (S)** Licence and attribution check. **10.5 (S)** Signed release after your approval.

### MW Website (at once; the installer goes live with the first release)
- **W.1 (M)** Site and its generator. **W.2 (L)** HandOS in the browser. **W.3 (L)** Installer. **W.4 (S)** Publishing.

### After 1.0
- Meshtastic (D-2), Mail, CalDAV and CardDAV, USB HID and MIDI, route planning.

M2 and M3 can run side by side, as can M5, M6 and M7 once M4's basics stand.

## Targets for 1.0

These are goals to measure, not results:

- First pixel within 50 ms of a key; wake to usable within 200 ms; cold start within 4 s.
- Standby with mesh listening: at least 5 days. On 1400 mAh that allows 11 mA on average; the radio alone needs roughly 5 mA by its data sheet.
- Standby without mesh: at least 30 days, which allows 1.9 mA.
- Active reading 25 h; SSH over Wi-Fi 8 h; GPS track 10 h.
- No lost record in 10,000 simulated power cuts: reached for each store on the PC on 2026-12-31 (`cargo xtask cuts`). No crash in a 72 h soak: not run yet.

## Main risks

- **Display code does not shrink enough.** Tested first (M1), with three fallbacks. The driver has slack: an older, slower planning path still fitted inside the refresh time.
- **Rune is not released yet in this version.** Version 0.15 is still in development, so we pin one commit. It gives way to the screen, which solved the slow scrolling. An app's error deep inside nested sorts can keep it busy until the 40 s limit.
- **Quad PSRAM is slow** when radios, maps and audio compete. Measured in M1; hot data stays internal.
- **Young crates** (`esp-radio`, `sunset`, BLE host). Versions locked, thin wrappers, fixes sent upstream.
- **Panel wear.** Weeks of 30 fps use are untested. A wear counter is logged, animation is rare, and the bench runs an endurance test only with your approval, because it may mark the panel.
- **A stuck panel on V1.0** needs power removed. HandOS can cut only some supplies itself; the recovery path is tested early.
- **Reticulum has no separate specification.** Its author defines it by the reference program alone, so behaviour has to be observed, and it may change. Captures and black-box tests guard against that.
- **Map hosting costs or terms change.** Sources are configurable and the PC tool needs no server.
- **Radio law.** Region required, limits below the protocol code, receive-only choice.

## Working rules

- Take one package, write its acceptance first, finish it, log it. Update the plan when a fact changes.
- Mark every hardware claim as measured, documented or assumed.
- The bench unit may be flashed, reset and measured freely. Still ask before: the first LoRa or cellular transmission, eFuse writes, higher charge limits, runs that may mark the panel, and tagged releases.
- Stop only processes this project started.
- Leave the drive as it was found: end each session by deleting build output, downloads, captures and logs that are no longer needed. The gate warns when build output passes 30 GB.
- Do not copy GPL or Reticulum reference code, or read it while writing the matching module.
- Webcam pictures stay local and are cropped to the device before they enter the repository.

## Finished means

All 1.0 apps pass their acceptance on the bench unit, all targets are measured and stated as they are, hardware no unit could test is listed as untested, the packet matches the shipped screens, and you have used it for a week without wanting your phone's calendar back.

## Sources

- OSM policies: operations.osmfoundation.org/policies/tiles and /policies/vector. Protomaps: docs.protomaps.com/basemaps/downloads and /pmtiles/cli. Reticulum protocol status: github.com/markqvist/Reticulum/discussions/1062 and its README.
- Hardware: LilyGO T-Deck Pro repository (V1.0 schematic, both firmware branches). Display: the driver project's own measurements.
- Rune: github.com/rune-rs/rune (source, book, `no-std` example); atomics in PSRAM: esp32.com/viewtopic.php?p=153097 (a forum answer, to be confirmed in R.1).
- Mesh: MeshCore, Meshtastic and Reticulum public documentation and licences. Not yet checked: terms of commercial tile providers, MeshCore's current radio presets.
