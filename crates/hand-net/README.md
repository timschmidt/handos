# hand-net

What HandOS does on the network besides SSH and the mesh. `src/lib.rs` has the overview; this file has the reasons behind TLS, and the numbers.

## Which TLS

Looked up on 2026-12-25. Code size: a client that connects, sends and reads, linked for the ESP32-S3 with `opt-level = "s"` and unused parts left out.

| | rustls 0.23.49 | mbedtls-rs 0.4.0 | embedded-tls 0.19.0 |
|---|---|---|---|
| Versions | 1.3 and 1.2 | 1.3 and 1.2 | 1.3 only |
| Chain, name, constraints | yes (rustls-webpki) | yes | one root; does not check that an issuer may issue |
| Dates | yes; refuses without a clock | only with the feature `hook-wall-clock`, off by default | skipped without a clock |
| Server must prove itself | yes | yes | no: the handshake goes on if the server leaves its certificate out |
| Code | 546 KB with our cryptography, HTTP and 36 roots; HTTP alone is 33 KB | 331 KB, and the hooks for AES, SHA and RSA hardware come on top | 354 KB |
| Memory | heap | heap | none, except for RSA |
| Language | Rust, no `unsafe` | C | Rust |
| Upkeep | last release two weeks ago | the crate is active, but holds Mbed TLS 3.6.5: three security releases behind, one of them for a hole in the TLS 1.3 client | "work in progress" |
| Licence | Apache-2.0, ISC or MIT | MIT or Apache-2.0 | Apache-2.0 |

krabitls 0.7.0 was left out: its author advises against using it for anything that matters.

**Chosen: rustls.** It is the only one that refuses without further settings in every case we ask for, it is the best kept, and the tests on the PC run the same code as the device. The price is about 200 KB more flash and a heap. Its cryptography is in `src/tls/crypto.rs`, from the RustCrypto and dalek crates that HandOS uses anyway; `rustls-rustcrypto` says itself that it is not for production.

Left out on purpose:

- **Withdrawn certificates** are not recognised. That needs a question to the issuer for each server, or lists of many megabytes.
- **Key exchange against quantum computers:** it would need about 55 KB of stack.
- **Remembered sessions:** they let a server recognise the device.

## Roots

`src/tls/roots.rs` holds 36 of the authorities in Mozilla's list, with the date it was made. `src/tls/choose.rs` has the choice. The owner can add roots of their own.

Before a release:

    cargo update -p webpki-root-certs
    cargo run -p hand-net --example roots

A root that Mozilla has dropped stops the second command until it is taken out of the choice, and the test `the_list_is_up_to_date` fails as long as list and crate differ. The device gets a new list only with a firmware update.

**The clock.** Without a set clock, or with one behind the date of the list, nothing connects over https. SNTP needs no TLS and comes first.

## Memory and code

| | |
|---|---|
| `http::Buffers`, one per client | 28 KB |
| `pick::Memory`, only while an area is fetched, for PSRAM | 1.7 MB |
| Heap, once for all connections | 7 KB |
| Heap while connecting | at most 5 KB with ECDSA, 18 KB with a chain of RSA 4096 |
| Stack while connecting | measured 57 KB on the PC; on the device about 30 KB from the sizes of the frames, 50 KB if the longest branch of the RSA arithmetic can be reached |
| Code with maps and picking | 652 KB at `"s"`, 985 KB at 3; 810 KB at 3 with rustls, rustls-webpki and hand-net at `"s"` |

`tests/all/memory.rs` prints the heap and stack of the PC and fails if the heap grows. How long a handshake computes on the device has not been measured.

## Limits

Nobody who uses this crate has to think of them; `http::Limits` has the values, and `tests/all/hostile.rs` tries them against servers that never stop.

| what a server sends | ends after |
|---|---|
| name, connection, handshake, head of the answer | 20 s each, 60 s together with all redirects (5 at most) |
| head | 8 KB, 128 lines, 8 answers of the kind "go on" |
| contents | the range or `Get::up_to`, otherwise 256 KB |
| time for the contents | 30 s, and 1 s more for every 2 KB that came; 20 s without a byte |
| line between pieces | 256 bytes; 32 more headers at the end |
| a part of a file that comes in pieces | exactly the length that its head says |
| a directory of a PMTiles file | the room there is for it |

An answer that breaks a limit is `Error::Answer`, or `Error::Timeout` for time, and its connection is not used again. `Error::Timeout` passes, so a download can go on where it was.
