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
- **The bench unit** belongs to one worker at a time. It is a V1.1 board, audio model, with no external LoRa antenna: **never transmit on LoRa.** Every firmware put on it must start `fw/src/charge.rs` first: the charger's own limits are dangerous for this battery. Before the first LoRa or cellular transmission, eFuse writes, higher charge limits or wear tests, ask the owner.
- **Never reset USB** on the PC: no device reset, no unbinding, no switching of ports, not even for the bench unit alone. One such reset stopped the whole USB controller, and a disk on it went offline while it was being written. If the unit does not answer over USB, stop and ask the owner to unplug it. Do not work on the unit while a disk hangs on the same USB controller.
- **Privacy:** no names, addresses, serial numbers, home paths or desk photographs in the repository or in requests to outside services.
- **Disk:** use the shared `target` folders, never a private one. Scratch files go into a subfolder of your own, and you delete them by name, not by pattern. Delete downloads, captures and scratch files when done. Never delete what you did not make.
- **Git:** only the coordinator commits and pushes.
- **Report** what was done, how it was checked, and what is not known or not finished.

## Firmware

It needs the Xtensa toolchain 1.100 (`espup`), with its `LIBCLANG_PATH` and `PATH` set as `espup` says, and `espflash`. HandOS and the Rune image are built and installed together; other versions refuse each other.

```sh
(cd fw && cargo build --release)
(cd fw-rune && cargo build --release)          # lands in fw/target too
B=fw/target/xtensa-esp32s3-none-elf/release
python3 tools/check_stack.py xtensa-esp32s3-elf-objdump $B/handos
python3 tools/check_atomics.py xtensa-esp32s3-elf-objdump $B/handos-rune none
python3 tools/rune_image.py xtensa-esp32s3-elf-objcopy $B/handos-rune rune.bin
espflash write-bin --chip esp32s3 0x810000 rune.bin
espflash flash --chip esp32s3 -s 16mb -m dio -f 80mhz --partition-table fw/partitions.csv $B/handos
```

- Every firmware for this board must set the charger's limits first (`fw/src/charge.rs`): the charger's own are too high for the battery.
- `python3 tools/bench.py do state probe` asks the device; `shot FILE` fetches its screen.
