# Status

Newest first. Each entry says what was done, how it was checked, and what is still open.

## 2026-12-24

- **0.2 and 0.4: first firmware runs on the bench unit.** `fw/` builds with Rust 1.100, `esp-hal` 1.3 and `esp-rtos` 0.5, shows the packet's screens and answers commands over USB (`tools/bench.py`). Radio, network and SSH crates are not linked yet, so 0.2 is not finished.
- **The bench unit is a V1.1 board,** not V1.0 as the plan assumed: it answers at 0x5A and not at 0x23. It therefore has a screen light, a panel reset line and the DRV2605 haptic driver, and no light sensor. Touch, keyboard, motion sensor, gauge, charger, SX1262 (register reads only) and GPS (text received) all answer. Not tested yet: SD, audio or modem, microphone, touch and key input, lights.
- **2.1 to 2.5 Interface toolkit, first screens and simulator work on the PC.** `hand-ui` (widgets, keys, touch, fonts), `hand-apps` (navigation and 21 packet screens with fake services), `hand-sim` (a window, or pictures). 18 of the 21 screens equal the packet pixel for pixel; the other three differ because the packet is wrong and are listed in the golden test. Built for the ESP32-S3: 95 KB code, 95 KB constants. Not run on the device yet, so drawing speed there is unknown.
- **7.1 LoRa driver written, not yet run on the chip.** `crates/hand-radio` passes its tests against a mock SX1262. It is receive-only until a region and an antenna confirmed by a person are given; region limits sit below every caller. The channel-busy level and the detection settings at 62.5 kHz are estimates.
- **7.5 MeshCore companion: protocol works on the PC.** `crates/hand-meshcore` exchanges messages with nodes compiled from MeshCore's own code (commit `0ec90837`): adverts, direct and channel messages, rooms, repeater login. `tests/original/build.sh` repeats that comparison; the normal test run uses recorded vectors and a simulation. Not compared yet: links other than the public channel's, paths with 2 or 3 bytes per repeater, multi-part acknowledgements. Nothing has gone over the air.
- **The LoRa antenna:** LilyGO states that an internal one exists (T-Deck-Pro issue 24); the V1.1 schematic routes the external one through the USB-C socket. Open questions 3 and 4 in the plan must be settled before anything is sent.
- **The bench unit is the audio model and has no external LoRa antenna** (stated by the owner). Music can be tested on it, cellular cannot. LoRa is receive-only until an antenna is confirmed, so mesh work is tested in simulation and against reference programs on the PC.
- **The gauge is not set up for the battery:** it reports a 3000 mAh design capacity, where the vendor states 1400 mAh. Its percentage means nothing until that is written.
- **0.5: defect found in the display driver.** Black that stays black across a page change fades, in the driver's original firmware too. What is known:
  - The automatic clean causes most of it. With it switched off, kept black measured 110 instead of 140 on the camera (lower is darker; paper is about 160).
  - The commands are right: a stricter simulator test shows that a clean drives white pixels only, and the device computes the same 305 checksums as the PC. So the panel itself bleaches black that is held while its neighbours are driven.
  - HandOS switches the automatic clean off for now. A weaker fade remains on every page change.
  - Unexplained: one build with the driver at low optimisation kept the first page black with the clean on.
- **0.6 Map tool: first version works.** `cargo xtask maps` builds, inspects, searches and draws `.hmap` files. Checked on the Geofabrik extracts of Liechtenstein (3.5 MB in, 1.3 MB out, 0.3 s) and the District of Columbia (21 MB in, 7.6 MB out, 2 s), by eye at zooms 10 to 17. Open points are in `MAP-FORMAT.md`.
- **0.1 Repository.** Workspace, gate, licences, plan, design packet. The `uc8253` display driver was copied in from its own project at `8ba4340`: commit `ba65bf0` plus unfinished grey-image speed work.
