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
- **Privacy:** no names, addresses, serial numbers, home paths or desk photographs in the repository or in requests to outside services.
- **Disk:** use the shared `target` folders, never a private one. Scratch files go into a subfolder of your own, and you delete them by name, not by pattern. Delete downloads, captures and scratch files when done. Never delete what you did not make.
- **Git:** only the coordinator commits and pushes.
- **Report** what was done, how it was checked, and what is not known or not finished.
