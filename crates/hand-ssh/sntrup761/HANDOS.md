# sntrup761, a copy for HandOS

Streamlined NTRU Prime with 761 coefficients, in pure Rust: the folder `src` of [sntrup761](https://github.com/mikelodder7/sntrup761) 0.4.0, as published on crates.io (commit `59ef363`), MIT OR Apache-2.0. It is only used for the key exchange `sntrup761x25519-sha512`, which OpenSSH 8.5 to 9.8 have and nothing newer needs.

**Nobody has audited it,** as its author says, and it has one author. In that key exchange it stands next to X25519: were it broken, a connection would be as safe as with X25519 alone, which was all there was before. What remains is hostile input: a server's ciphertext must not make it panic. `../tests/sntrup.rs` tries that, with the vectors of draft-josefsson-ntruprime-streamlined-00, and `../tests/servers.rs` runs it against OpenSSH.

Why a copy: the published crate can't be built without `std`, because it takes `thiserror` and `sha2` 0.10 with their default features. Changed here:

- `Cargo.toml` is ours: no default features of others, `sha2` 0.11, and `force-scalar` always on. So there are no vector instructions and no `unsafe`, and tests on a PC run the code of the device.
- `src/lib.rs`: the numbers from a seed come from `chacha20`, which is linked already, not from `rand_chacha`. That is two lines.

For ESP32-S3: 15 kB of code, 20 kB of stack. To make a key takes some 300 million instructions, about 1.5 seconds; to open a ciphertext a tenth of a second. Both are estimates from the machine code, not measured on the device.

If a release builds without `std`, or once hardly anybody runs OpenSSH before 9.9, delete this folder.
