# Contributing

Faults that you have found, corrections of the guide, translations of a word that is wrong, code: all of it is welcome. This page says how. [Working on HandOS](docs/WORKING.md) has the rules for the code in full, and [the plan](docs/PLAN.md) what belongs to 1.0.

## Telling of a fault

Open an issue: what you did, what you expected, what came instead. Say whether it was on a device, in the simulator or on the page Try it, and name the version and the **Build** from **Settings**, **About**. Leave out names, addresses, codes and pictures of your own data. If the fault could harm somebody, see [SECURITY](SECURITY.md) instead.

[What is not there yet](docs/guide/not-yet.md) is known. If you have tried something from that list on a device, tell us how it went, also if it went well.

## Building

You need Linux, git and `rustup`, which fetches the right compiler by itself.

```sh
cargo run -p hand-sim        # HandOS in a window, with invented data
cargo test -p hand-apps      # the tests of one crate
cargo xtask help             # all other commands
```

Nearly everything can be written and tested like that, without a device. The firmware needs the compiler for the ESP32-S3; `fw/rust-toolchain.toml` says how to install it, and [WORKING](docs/WORKING.md#firmware) what to know before you write to a device. In short: the charger's own limits are dangerous for this battery, so no firmware runs without `fw/src/charge.rs`; and nothing may transmit by LoRa.

## Testing

```sh
cargo xtask gate                        # every check
cargo xtask gate format clippy tests    # only these; `gate list` names them
```

The gate takes a while. It says "not checked" for what your PC lacks, and that is no failure: GitHub runs much of it for each pull request, and the rest is run before a change is merged. Some tests compare with programs of the PC and fail without them, with a sentence that names the package: `dosfstools`, `exfatprogs`, `mtools`, `ffmpeg`, ImageMagick, `libjpeg-turbo`, `openssl`, `tmux`, `openssh-server`.

- Every mended fault gets a test that fails without the cure.
- What is stored is tested with the power cut at each step, and what reads data from outside with damaged input.
- A page that looks different needs its picture in `design/` drawn anew. Look at it before you commit it.

## Proposing a change

1. For anything large, open an issue first. It saves you work that the plan goes against.
2. Make a branch of your own copy, and keep to one thing for each pull request.
3. Say in it what changes for the owner of a device, how you checked it, and what you could not try.
4. Change the guide with it if it says something else now.

Rules that have no exceptions:

- No code under the GPL, and nothing that was copied or translated from it.
- **Reticulum and Meshtastic:** do not open their source code while you work on ours. We write from public documents and from what can be observed, and note where each fact comes from.
- No names, addresses, serial numbers, keys or home folders in the repository. The gate looks for them.
- A new dependency needs a reason, works without an operating system if it goes into the firmware, and is under MIT, Apache-2.0, BSD, ISC or the like. `cargo xtask gate terms` checks the licences.

Code that a program has written for you is welcome under the same rules, if you have read it, tried it and can answer for it. Say so in the commit.

## Licence

HandOS is under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), as whoever uses it chooses. What you contribute comes under both, without further conditions, as section 5 of the Apache licence says it. There is nothing to sign, and your work stays yours.

Some parts come from others or differ:

| Where | Licence |
|---|---|
| `crates/uc8253` | MIT only |
| `crates/hand-audio`, `crates/hand-speech` | as HandOS, and BSD for a part: their `Cargo.toml` and `licenses` say which |
| `crates/hand-ssh/sunset`, `crates/hand-ssh/sntrup761`, `fw/vendor` | copies of other projects, each with its own licence file |
| `design/fonts` | Spleen BSD-2-Clause, Literata SIL OFL |
| what began in Orpheus | as HandOS; [VENDORED](docs/VENDORED.md) lists it, with the work of others inside |
| maps made by `cargo xtask maps` | the Open Database Licence of OpenStreetMap |

If you bring in code or data of others, add a line to [VENDORED](docs/VENDORED.md) and keep their licence text beside it. What ends up in a firmware has to be named on the device: `cargo xtask licences` collects the texts.
