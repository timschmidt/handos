# Developers

HandOS is written in Rust, without an operating system below it. Everything above the drivers is plain library code, so all apps run on a PC as well, and nearly all tests need no device.

## Look at it

You need Linux, git and Rust; `rustup` fetches the right version by itself.

```sh
git clone https://github.com/timschmidt/handos
cd handos
cargo run -p hand-sim                       # every screen, with invented data
cargo run -p hand-sim -- --store my.store   # the real organiser, maps and messages
```

The mouse is the finger. `cargo run -p hand-sim -- --help` lists the keys.

## Change it

1. Read [Contributing](../../CONTRIBUTING.md), a page, and then [Working on HandOS](../../docs/WORKING.md): it holds for everybody.
2. Look for the crate. The screens are in `crates/hand-apps`, the drawing in `crates/hand-ui`, the records in `crates/hand-pim`. The [plan](../../docs/PLAN.md#crates) lists them all.
3. Test what you changed: `cargo test -p hand-apps`. The tests compare every screen with its picture in the [design](../../design/README.md).
4. `cargo xtask gate` runs every check that a change must pass, and names what your PC could not check.

`cargo xtask help` lists the other commands: maps, the reference, random input for everything that reads outside data, and this site.

## Build the firmware

That needs the compiler for the ESP32-S3; `fw/rust-toolchain.toml` says how to install it. [Working on HandOS](../../docs/WORKING.md#firmware) has the commands.

Before you write to a device, read there what happens to its battery and its data. Only one kind of board was tried: see [Hardware](hardware.md). The code that sends by LoRa is not in the firmware, and stays out until how strongly it may send is decided.

## Write an app

Small apps are written in Rune, on the device or in the simulator, and need none of the above.

- [Your first app](../../docs/guide/rune.md), step by step
- [The reference](../../docs/rune/README.md): the language, and what HandOS offers to it
- Six [complete small apps](../../design/rune)

## Read more

- [Plan](../../docs/PLAN.md): what 1.0 contains, how it is built, the decisions
- [Status](../../docs/STATUS.md): the log, newest first, with everything that was measured, guessed or not tried
- [Design](../../design/README.md): the rules behind the screens
- [Map format](../../docs/MAP-FORMAT.md)
- [The border to Rune](../../docs/RUNE-ABI.md): how firmware and Rune image speak with each other
- [Reticulum](../../docs/RNS-NOTES.md): what was observed of the protocol
- [Code from Orpheus](../../docs/VENDORED.md) and from others

## This site

`cargo xtask site` builds it into `target/site`, from the same files that you read in the repository. `cargo xtask site --check` looks for dead links and other mistakes too.

Home, Hardware and Changes are written by hand, in `site/pages`. Whoever writes something new into the status looks whether these are still true. The check says so when Changes has fallen behind by a day.
