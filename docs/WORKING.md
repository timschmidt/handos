# Working on HandOS

Rules for everyone who changes this repository, people and agents alike. The plan is in `PLAN.md`, the present state in `STATUS.md`, the design in `../design/README.md`.

- **Own one crate or folder at a time.** Several people work in the same tree. Change files outside yours only when your task says so; otherwise write down what you need.
- **Add a crate in one step,** manifest and `src/lib.rs` together: a half-made crate breaks the workspace for everyone.
- **Library crates** are `no_std`, allocate nothing, contain no `unsafe`, never panic on outside data, and know nothing about hardware. Anything else needs a reason in the crate's first comment. Sizes are fixed and stated.
- **Async code** uses `embedded-hal-async`, `embedded-io-async` and Embassy types.
- **Dependencies:** few, `no_std`, MIT, Apache-2.0, BSD, ISC or similar. No GPL.
- **Reticulum and Meshtastic:** never open, copy or translate their source code. Work from public documentation and observed behaviour, and note the source of each fact.
- **Tests** check behaviour against something independent: published vectors, a reference program, a slow and obvious second version. Parsers of outside data get a random-damage test. Every fixed bug gets a test.
- **Style:** plain short comments that say why. Lines up to 120 characters. Run `cargo fmt -p`, `cargo clippy -p … --all-targets -- -D warnings` and `cargo test -p …` for your crate.
- **The bench unit** belongs to one worker at a time. It is a V1.1 board, audio model, the 915 MHz version, with no external LoRa antenna: **never transmit on LoRa.** The three test packets of 31 December 2026 had the owner's word for that once. Every firmware put on it must start `fw/src/charge.rs` first: the charger's own limits are dangerous for this battery. Before the first LoRa or cellular transmission, eFuse writes, higher charge limits or wear tests, ask the owner.
- **Never reset USB** on the PC: no device reset, no unbinding, no switching of ports, not even for the bench unit alone. One such reset stopped the whole USB controller, and a disk on it went offline while it was being written. If the unit does not answer over USB, stop and ask the owner to unplug it. If a disk hangs on the same USB controller, connect a flasher only while nothing is written to it: `tools/install.py` sees to that. For the bench unit the owner has lifted this one rule (2026-12-26): `--owner-allows-busy-disk`, after `sync -f` on that disk, and still one try only.
- **If the unit lands in the chip's loader** (from documents and esptool's source, not tried). It could, if the whole chip is reset while the side key is held, for instance when its supply sags at that moment. Seen from the PC, without sending anything: `/sys` shows the port 303a:1001 as with a running firmware, and its `devnum` stays the same, but the picture stays as it was, for instance "Switched off". A unit that is asleep is not on USB at all, and one that hangs is restarted by its watchdog, which gives it a new `devnum`. The charger keeps its limits meanwhile. If the side key is up and no disk on the same controller is being written, this starts the firmware, once:
  `fw/target/esptool/bin/python -m esptool --silent --chip esp32s3 --port /dev/ttyACM0 --before no-reset --no-stub --connect-attempts 1 --after watchdog-reset get-security-info`
  It writes nothing to flash, and does nothing if the loader does not answer. The chip restarts by its own watchdog and connects anew; the PC's USB is not reset. The usual `hard-reset`, with which `install.py` ends too, is not enough: it leaves the choice of the key in place, so the loader would come again. If the call fails, ask the owner; the key RST only if the owner says that it can be reached.
- **Privacy:** no names, addresses, serial numbers, home paths or desk photographs in the repository or in requests to outside services.
- **Disk:** use the shared `target` folders. Only a second copy of the source, such as a worktree, needs a target folder of its own: cargo gives both the same file names and would mix old code into everybody's builds. Touch what you copy into it, or cargo takes older files for built already. Delete that folder afterwards. Scratch files go into a subfolder of your own, and you delete them by name, not by pattern. Delete downloads, captures and scratch files when done. Never delete what you did not make.
- **Processor:** others work on this PC too. Start builds and long tests with `nice -n 15` and `-j 4`, one at a time per worker. Times measured on a busy PC do not count.
- **Git:** whoever works in the owner's folder leaves committing and pushing to the coordinator. Everybody else sends a pull request: [CONTRIBUTING](../CONTRIBUTING.md).
- **A fault that reached the owner** gets a line in [regressions](regressions.md), with the test that guards it.
- **Report** what was done, how it was checked, and what is not known or not finished.

## Long tests

```sh
cargo xtask cuts 10000            # the power goes at each step of each store; `cuts list` names them
cargo xtask soak 4320             # random input for three days, shared out among the targets
cargo xtask soak --go-on          # goes on with that after a stop
cargo xtask coverage hand-pim     # what no test on the PC has run; without a name, all crates
```

- **A new store** gets a file in `crates/hand-cuts/src/stores`, a new reader of outside data a target in `crates/hand-soak`. What they find gets a small test of its own beside the code.
- `cuts` cuts the flash within a page and within an erase, a card only between two blocks of 512 bytes: no FAT without a journal survives half a block.
- A soak works with a copy of its program, so others can build meanwhile. Three targets run at the same time; `--jobs` changes that.
- `coverage` takes some GB in `target/coverage`. It does not see the workspaces of Rune and of the firmware.

## 32 bits, and Miri

The device has a `usize` of 32 bits, a PC one of 64. The gate's step `bits32` runs the tests of the crates that reckon with sizes and offsets once more as a program of 32 bits. It needs no library of the PC, only

```sh
rustup target add i686-unknown-linux-musl
rustup target add i686-unknown-linux-musl --toolchain 1.100.0
cargo xtask gate bits32
```

- A new crate that reads files, packets or stores goes into the list in `xtask/src/gate/small.rs`.
- The step also starts every sample app in the 2 MB that Rune asks for, with the device's own way of giving out memory (`crates/hand-rune/tests/room.rs`). `ROOM=2000000` in front of the test's program tries another amount. Only 32 bits tell the truth there.
- Miri finds what `unsafe` does wrong without a crash. Only `uc8253` and `hand-rune` have any that runs on the device. It wants a nightly compiler with `miri` and `rust-src`, and takes some thousand times as long, so name the tests. The first line below takes some minutes; the second took an hour on a busy PC, as Rune first makes its whole language ready:

  ```sh
  cargo +nightly miri test -p uc8253 --lib encode_reversed_reverses_rows
  (cd crates/hand-rune && MIRIFLAGS=-Zmiri-disable-isolation cargo +nightly miri test --test engine a_script_prints)
  ```

## On GitHub

`.github/workflows/gate.yml` runs the gate for each pull request and for main, and publishes nothing. Four machines share the work: the tests of the PC; those in 32 bits; the firmware's source, with licences and made files; and its seven images. `design` is not among them, as another Pillow draws other pixels: run it at home, like everything on the device. `.github/esp-toolchain.sh` fetches the compiler for the ESP32-S3 by name and SHA-256; whoever takes a newer one changes it there too.

## The page Try

HandOS for the browser is `crates/hand-web`, the simulator's device behind a page; the page is `site/try`.

```sh
rustup target add wasm32-unknown-unknown
rustup toolchain install 1.100.0 --profile minimal --target wasm32-unknown-unknown   # for Rune
cargo xtask web          # the programs, into target/site/try/pkg
cargo xtask site         # the pages around them; it prints the command that serves them to this PC alone
cargo xtask web test     # through the page in Chromium, and with `firefox` in Firefox; needs Node 22
```

- Without Rust 1.100 for `wasm32`, the firmware's compiler builds Rune, with `crates/hand-web/rune/wasm32-hand.json`.
- `cargo xtask web test --update` makes the golden pictures anew. Look at each before you commit it.
- What a browser cannot do is hidden in `equip` of `crates/hand-web/src/device.rs`, by the same fields of `Bare` as on the device.

## Words and languages

Every word of a screen is a line in `crates/hand-apps/src/strings.rs`, in English. To add one, add its line there and read it as `s.name`, or as `sys.words().name` in a service. Never name `EN` for what an owner reads: that stays English for everybody.

The other languages are `languages/de.po` and `languages/fr.po`, in the form of gettext, with a glossary beside each. A word that they lack stays English on the screen and stops nothing. `cargo xtask words --check`, which the gate runs in `made-files`, lists such words as warnings. It fails only for a translation that cannot stand for its text, such as one that lacks a `{}`.

To translate:

1. `cargo xtask words` brings both files to the words of the source and lists what is new or has changed. What has changed is marked `fuzzy` and stays English until somebody has looked at it and taken the mark away.
2. Write the `msgstr`. Keep to the glossary, and to its length: there is room for the English and a little more.
3. `cargo test -p hand-apps --test languages` draws all pages in all languages, in normal and large text, and lists each text that is cut off, covered or out of the picture, with the pixels that it has.
   `cargo test -p hand-sim --test languages` opens all pages in German with the real services and finds English that is written into the program.
4. `HAND_PICTURES=DIR cargo test -p hand-apps --test languages pictures` draws them for you to look at.

The tables are made at each build. `tools/rune_image.py` puts them into the Rune image; the firmware unpacks one into 96 KB at the end of Rune's window, only if it is chosen. A table knows the English words that it was made from, and a firmware with others refuses it: so a new firmware is English until its second part is installed. For a new language: a file, its two letters in `hand-languages` and in `LANGUAGES` of `hand-apps` and its name in the setting. The image takes it up by itself.

## Firmware

- **Look at the glass after each installation**, with a camera or by eye. `shot` shows what the interface has drawn, not what the panel shows; the panel once lost bytes, nobody knows for how long, while every number was right.

It needs the Xtensa toolchain 1.100 (`espup`), with its `LIBCLANG_PATH` and `PATH` set as `espup` says, `espflash` to make images and `esptool` to write them. HandOS and the Rune image are built and installed together; other versions refuse each other.

```sh
(cd fw && cargo build --release)
(cd fw-rune && cargo build --release)          # lands in fw/target too
B=fw/target/xtensa-esp32s3-none-elf/release
python3 tools/check_stack.py xtensa-esp32s3-elf-objdump $B/handos
python3 tools/check_psram.py xtensa-esp32s3-elf-objdump $B/handos
python3 tools/check_size.py xtensa-esp32s3-elf-objdump $B/handos
python3 tools/check_radio.py xtensa-esp32s3-elf-objdump $B/handos
python3 tools/check_cell.py $B/handos
python3 tools/check_atomics.py xtensa-esp32s3-elf-objdump $B/handos-rune none
python3 tools/rune_image.py xtensa-esp32s3-elf-objcopy $B/handos-rune rune.bin
python3 tools/install.py $B/handos --rune rune.bin
```

- **The plain build is for the bench:** its console reads and writes everything, and it takes no updates. The owner's own device gets a release, built with the key and a number that grows each time; without both it does not compile. `HANDOS_CHECK_ONLY=1` builds one to measure, as the gate does: it stops after the start, and `install.py` refuses it. The owner makes the key once with `cargo xtask sign new-key FILE`: two secret keys in one file, for the two signatures that every update needs. Whoever loses it cannot sign an update for any device out there, so it is copied to two more places at once, none of them a repository. By hand, for one's own device, a release is

  ```sh
  K=$(cargo xtask sign public-key FILE | tail -1); (cd fw && HANDOS_KEY=$K HANDOS_BUILD=1 cargo build --release --features release)
  ```
- **A release, from the source to the devices.** `cargo xtask release` makes the files and publishes nothing; what the website offers is in `site/release.json`, which the owner commits. The private key stays at home and signs there.
  1. **Prepare.** Count the version up in `Cargo.toml`, `fw/Cargo.toml` and `fw-rune/Cargo.toml`, and in their lock files. In `CHANGELOG.md`, `[Unreleased]` becomes `[0.2.0]` with the date. Its first paragraph is what the owner of a device reads before loading it: at most 400 bytes, plain words. Commit.
  2. **Build,** on that commit, with a number `N` at least 2 above the last one: `cargo xtask release --key FILE --build N`, for an early version with `--early`. It wants a clean tree, a tag that does not exist and the section above, builds in `target/release-build` and looks at the firmware as the gate does. In `target/releases/v0.2.0` are then the update `handos-N.hup` and its poster `handos-N.hpo`, both signed twice, `SHA256SUMS`, `NOTES.md` and `release.json`; in `trial` the same firmware with the number N + 1; in `keep` the two ELF files. Copy `keep` to where it stays, see below. `--draft` does all of it on any commit, with a key that is thrown away.
  3. **Try these very files** on a device: `cargo xtask gate` first, then `handos-N.hup` from the folder `Updates` of a card. That tries the firmware that was there before. So **then let the new one install a whole update itself,** `trial/handos-(N+1).hup`, and take **Go back to** afterwards. In Orpheus three candidates of three were stopped by their watchdog just there. The trial goes to nobody else. What is published cannot be called back.
  4. **Publish:** `git tag v0.2.0 && git push origin v0.2.0`, and in the folder `gh release create v0.2.0 --verify-tag --title "HandOS 0.2.0" --notes-file NOTES.md handos-N.hup handos-N.hpo SHA256SUMS`, with `--prerelease` for an early version.
  5. **Offer it:** copy `release.json` over `site/release.json`, commit, push. In this order, as the workflow downloads exactly the tags that are named there, and stops if a file has another size or SHA-256; the site then stays as it is. Devices ask in `install/release/` for `stable.hpo` or `early.hpo`, and the page Install takes the same files.
  - To see the site before step 4: put the two files into `DIR/v0.2.0`, take the new `site/release.json`, and run `cargo xtask install-page --published DIR`.
  - **A bad release:** revert the commit of step 5, so that nobody else gets it. Whoever has it needs a newer one. Never replace a file of a release that is out.
  - The first release cannot be an early one: the page Install has to offer one to everybody.
  - **Another key:** `--next-key PUBLIC` puts the new public key beside the old one into a release that the old key still signs. The ones after it are signed with the new one. The command refuses a release that no device out there would take.
  - Nobody learns from the poster what nobody signed: version, size, SHA-256 and notes all stand under both signatures. A server can keep back a new one, and no more.
  - A build that looks elsewhere, for a key of somebody else or for a trial: `HANDOS_UPDATES=http://192.168.1.20:8000/`, with the slash, beside `HANDOS_KEY`. A folder with `stable.hpo`, `early.hpo` and the `.hup` is all that has to be there.
- `install.py` connects once, to the running unit. If that fails, do not run it again: ask the owner. It puts the firmware into the second slot, on trial: after three starts that did not get well, the one in the first slot is back. `--old` writes the first slot, `--fresh` erases all data, `--save` copies it first. A unit whose USB hangs is reached with `--at-next-start`, while somebody restarts it from the power menu with the cable plugged in.
- **The page Install** (`site/install`, `crates/hand-install`): `cargo xtask install-page` builds its program, `HANDOS_KEY=$K cargo xtask install-page --release handos.hup` puts a release beside it, and its poster, which has to lie next to the file. Both have to be run again for each release, as the page takes only files of the key that it was built with. A first installation waits until the visitor has chosen the stored copy and the page has read it again. All rules of what may be written are in `src/rules.rs`, and its tests run them against a simulated chip that loses its cable at any change. `cargo xtask install-page --test` tries the page itself in Chromium; that browser has no serial port, so the unit is out of its reach. The gate does not run this one.
- **Keep the ELF file of every image that somebody gets,** `$B/handos` as it is after the build, not stripped, with the number of the build. The firmware knows neither the names of its files and lines nor the words of a panic, as they took 360 KB; after a crash it keeps up to twelve addresses, the last call first, and the name that the linker gave to the image. Only that ELF file makes names of them, one built again later need not fit:
  `python3 tools/bench.py send boot | python3 tools/where.py xtensa-esp32s3-elf-addr2line $B/handos`, or with a report from the card, `< crash-01.txt`. It refuses a file that belongs to another image.
- **A wanted panic,** not in a release: `panic here`, `core1`, `interrupt`, `fault` and `deep` on the console end the firmware in five ways (`fw/src/wanted.rs`), to see that the addresses are right. It is a crash like any other, also for a firmware on trial.
- A firmware built with `--features steps` starts with the charger's guard and the port only while it is on trial. `start services`, `start stores` and so on restart it with those parts, `start all` with everything; the parts are in `fw/src/parts.rs`. `boot` tells how the last start came about.
- On battery every firmware sleeps, and leaves the USB port closed until the charger sees a cable. `--no-default-features --features tls` makes one that never sleeps.
- **Trying to sleep on USB:** a firmware with `--features doze-trial` sleeps only when `python3 tools/doze.py SECONDS` asks for it, from 100 s after its start. The unit then vanishes from the PC and comes back by itself; the tool says after how long at the latest. Meanwhile and afterwards nobody resets anything. `doze.py compare` first: it sends nothing to sleep and shows whether the slow oscillator can be measured, and what would keep the unit awake. `doze.py stuck` has the watchdog end a sleep, which is a restart, and the clock is lost by it. `fw/src/nap.rs` says how each trial ends, and `doze.py tell` what the last one came to.
- **Sync on a unit in use:** `start sync` leaves the stores in the flash alone. The organiser is then empty and in memory, until the next start, so nothing of the owner's can reach the PC. The network's thread starts too, as a session needs its large stack once; the radio stays off. `stats` says how the sessions went. While a computer syncs, the console prints nothing and hears nothing. Close every other program that reads the port: it would take part of the answers away.

- **PSRAM is short.** Of 8 MB, Rune's window has 2.25 MB and the room for comparing a code 2 MB; everything else shares 3.75 MB. The linker adds up what a firmware can ask for (`fw/psram.x`) and makes none if less than 64 KB would be left; built with `HAND_PSRAM=any` it is made all the same, not for a unit, and `check_psram.py … all` then names everybody. Whoever adds something large and needs it only now and then borrows the front of the large room (`memory::lend`), and gives it back at once when a code waits. Lists that are read from the card all come together in one place there (`hand_system::listing`), one after the other; nobody needs a second list of their own.
  - Whoever needs room next finds it here. Each of these costs something that a person could meet, so ask the owner first:
    - Files, Pictures and Recordings keep a list each; one between them gives some 88 KB. Going from one of these apps to another then reads the folder again each time. How long that takes was not measured.
    - Each of the 48 projects of Rune keeps 18 rows for permissions. One pool of 256 rows gives 38 KB, and a limit that many large programs could reach.
    - Each of the 96 conversations keeps a copy of its last message. Only what the list shows of it gives some 18 KB; a screen reader would then read less of it.
    - The stack of the network has 96 KB. `check_stack.py` sees 35 of a way, but not what rustls calls through a table: with the keys against quantum computers https takes 65, added up by hand. First measure that on a unit, then less.
  - The three large buffers of `hand_pim::calendar::Scratch` rest between two calls. The vault opens its entries there (`Organiser::rewrite_sealed`), and a guard wipes them. Nobody else needs buffers of their own for the length of one call.
- **Plain data that HandOS can do without for a while** goes beside Rune in flash, as a piece of its image: the faces of books, the lexicon, the languages. A line in `tools/rune_image.py` and one in `crates/hand-system/src/pieces.rs`; the rules are in [RUNE-ABI](RUNE-ABI.md).
- **The flash slot must keep 200 KB free in a release:** the slots cannot grow after the first one. What is not built as a release has the console too, some 70 KB, and must keep 130. The gate fails below that. `check_size.py … all` tells how much each crate takes. What helps:
  - A large variable begins as zeros and is filled at the start; anything else lies in the image as a whole. `check_size.py` finds those.
  - Every crate of ours stands in `fw/Cargo.toml` and says whether its sums are checked. The checks take some 30 bytes for each sum. They stay where a crate reckons with sizes or data from outside.
  - What waits for the owner, the network or a computer is built with `opt-level = "z"`, loops over pixels with 2 or 3. Not the crates of the chip: their small functions have to go into internal memory with their callers, and the linker refuses them otherwise.
  - Two settings in `fw/.cargo/config.toml` count for all of it. `panic=immediate-abort`: a check that fails is one instruction that the processor refuses, without a text, and the fault leads to `__exception` in `fw/src/main.rs` (166 KB). `-inlinehint-threshold=50`: a function marked `inline` is copied only where it is small (70 KB); what must be fast says `inline(always)`.
  - `z` for everything that has no name was larger, not smaller. Near calls, which would save some 87 KB, the compiler does not have for this processor.
- Every firmware for this board must set the charger's limits first (`fw/src/charge.rs`): the charger's own are too high for the battery.
- **Bluetooth keyboards are in no usual firmware.** The feature `bluetooth` links the controller, the host (`trouble-host`) and what is ours: `crates/hand-hid`, `crates/hand-blue`, `crates/hand-system/src/keyboards.rs` and `fw/src/bluetooth.rs`.
  - It takes 28 KB of internal memory from the main stack even while it is off, so that stack is at its limit, and 330 KB of flash. Such a bench build has to leave 32 KB of its slot free, a release 200 as ever.
  - Such a firmware has no music player, and one with the modem has none either: `PLAYER` in `fw/src/music.rs`. That gives 220 KB of flash and 270 KB of PSRAM. The model with the modem has no converter for sound.
  - Started, the controller takes some 35 KB of the radio's heap, by an older measurement. It does not start below 43 KB, and rests while https needs them: `make_room` and `with_room` in `fw/src/bluetooth.rs`. `bluetooth` on the console says whether it runs and what is free.
  - What a stranger in the neighbourhood sends goes through `hand_blue::guard` before the host sees it. An empty message made `trouble-host` 0.8.0 panic. `crates/hand-blue/tests/plain.rs` shows that, and fails once a newer version has mended it; the guard stays all the same.
  - In the simulator: `cargo run -p hand-sim -- --unit --bluetooth`; F8 makes the PC's keys those of the Bluetooth keyboard. `tools/play_keyboard.py` lets a PC with Linux play one for a unit. It transmits, and changes something on that PC until it ends: read what it says without `--go`, and ask the owner of the PC.
- **The card reader is in no usual firmware,** but behind the feature `card-reader`: `crates/hand-usb`, `fw/src/reader.rs`. While a computer has the card the serial port is away, and with it the only way to a unit on the bench. Nobody has tried it yet.
  - It comes back by itself: in order at the end; at each start, and before each restart and after a panic, as the chip leaves the pins with the drive otherwise; and by the watchdog if a session hangs for 20 s, some 35 s after that in all. A firmware on trial refuses it.
  - Try it in this order, each step only if the port came back after the one before: `reader bare 10` (the port goes and comes, nothing else), `reader empty 20` (a drive without a card), `reader look 60` (the card, read only), `reader 120` (all). The number is the seconds after which it ends, whatever the computer does. Close every program that holds the port first, or it may get another number.
  - Look at the PC with `journalctl -kf`, which changes nothing. Turn off mounting by itself there for the first times. If the port does not come back: wait two minutes, then **End** or a restart from the power menu on the unit, then ask its owner to pull the cable and put it in again. Never reset USB on the PC.
  - In the simulator: `cargo run -p hand-sim`, F5 puts in a computer and takes it away, and for a unit `--unit --card-reader`. It has nothing to do with the USB of the PC.
  - The drive calls itself 303A:4002, which Espressif's library uses for any drive. A release needs a number of its own: Espressif gives them out.
- **The modem of the 4G model is in no usual firmware.** Its driver is `crates/hand-cell`, what serves it is `crates/hand-system/src/cell.rs` and `fw/src/cell.rs`, all behind the feature `cellular`, and `check_cell.py` looks for it in the finished firmware. Switching the modem on is transmitting: ask the owner of the device first. With the feature the device makes no sound before the model is chosen, and what pins 7, 8, 9 and 41 are for stays as it is until the next start. The simulator is built with it, and `crates/hand-sim/tests/phone.rs` goes through the screens with a modem that is none, from `crates/hand-cell/tests/fake`; the window has no modem.
- **LoRa only listens.** The code that sends is behind the feature `transmit` of `hand-radio`, which no firmware has: `fw/src/lora.rs` does not compile with it, a test in xtask forbids it in `fw/Cargo.toml` but for the bench's `lora-trial` (three fixed test packets, no mesh, never in a release), and `check_radio.py` looks at the finished firmware. Under the driver lies a lock (`crates/hand-radio/src/lock.rs`) that lets the commands of a receiver through and nothing else. Whoever adds a command there says why it is harmless. On the console, `lora look` switches the chip on, asks it who it is and switches it off; `lora` tells what was heard, while the owner has the radio on; `lora floor` how loud it is on some frequencies; `lora compare` the same without breaks and in turns with sleep. The pages and the rules of a radio that sends (regions, channels, rooms, ways) are behind `mesh-sends` of `hand-system` and `hand-apps`. Only the simulator has it, and it sends nothing by itself: whoever builds a firmware with it still needs a driver that can send, and the owner's yes.
- `python3 tools/bench.py do state probe` asks the device; `shot FILE` fetches its screen.
- `python3 tools/bench.py put FILE /Music/Song.mp3` writes a file to the card in the unit, whole or not at all, and replaces nothing. The path is ASCII, 100 characters at most.
