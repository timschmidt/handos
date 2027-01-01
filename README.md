# HandOS

A pocket organiser for the LilyGO T-Deck Pro (ESP32-S3, e-paper, keyboard, LoRa, GPS), in the spirit of Palm OS: instant, legible, days of battery. Calendar, contacts, tasks and notes, offline OpenStreetMap maps, an SSH terminal, mesh messaging, and small apps written on the device itself in [Rune](https://rune-rs.github.io).

**In development.** HandOS runs on one real device, a V1.1 board of the audio model, and in a simulator on a PC. Much was tried on the device only briefly: [what is not there yet](docs/guide/not-yet.md) says what. There is no release yet, the battery is not charged, and the LoRa radio only listens.

![HandOS screens drawn on the device](design/sheets/device.png)

*Drawings from the design packet, not photographs.*

The website lets you [try HandOS in the browser](https://timschmidt.github.io/handos/try/) and, after the first release, [install it from there](https://timschmidt.github.io/handos/install/).

- [User guide](docs/guide/README.md): first start, keys, every app, the lock, your first own app
- [Development plan](docs/PLAN.md) and [status](docs/STATUS.md)
- [Contributing](CONTRIBUTING.md), and [what is protected and how to report a hole](SECURITY.md)
- [Design packet](design/README.md): every screen, and the rules behind them
- `crates/uc8253`: display driver, 30 frames a second on the T-Deck Pro's panel
- `crates/hand-map`: map format, one-bit drawing and name search, without allocation

## Maps

Download a region from [Geofabrik](https://download.geofabrik.de) into the folder [`maps`](maps/README.md), which git ignores, make a map file of it, and copy that onto the card:

```sh
cargo xtask maps get district-of-columbia
cargo xtask maps send district-of-columbia --card /run/media/you/CARD   # or without --card, by USB
cargo xtask maps find maps/district-of-columbia.hmap "lincoln m"
cargo xtask maps draw maps/district-of-columbia.hmap map.png --at 38.889,-77.040 --zoom 15
```

Map data is © OpenStreetMap contributors, under the [Open Database Licence](https://www.openstreetmap.org/copyright). The files the tool makes fall under it too.

## Developing

`cargo xtask gate` runs every check a change must pass. It names what this PC could not check. `cargo xtask soak 10` feeds random input for ten minutes to everything that reads outside data. `cargo xtask cuts` cuts the power at each step of everything that is stored, and `cargo xtask coverage` names the code that no test has run. The firmware is in `fw/`, a workspace of its own; `fw/rust-toolchain.toml` says how to install its compiler.

## Licence

MIT or Apache-2.0, at your choice. `crates/uc8253` is MIT only. Fonts and some parts of others have their own licences: [CONTRIBUTING](CONTRIBUTING.md#licence) says where they stand.

## Try it on a PC

```
cargo run -p hand-sim                       # every screen, with invented data
cargo run -p hand-sim -- --store my.store   # the real organiser, maps and messages
```

The mouse is the finger; `--help` lists the keys.
