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
- **Remembered sessions:** they let a server recognise the device.

## Against quantum computers

Whoever records a connection today may read it once there is a large quantum computer. So the keys are agreed with `X25519MLKEM768` ([RFC 10024](https://www.rfc-editor.org/rfc/rfc10024)) wherever the server has it: X25519 and ML-KEM-768 together, and one of them is enough to keep the secret. ML-KEM is the crate `ml-kem`, the same as for SSH.

- **Servers without it** take X25519 from the same first message, in the same time as before; [RFC 9954](https://www.rfc-editor.org/rfc/rfc9954), 3.2, allows the key to stand there twice. One that wants P-256 has to ask for it, also as before. `Client::resists_quantum` tells which it was, and the page of the map server shows it.
- **Nobody on the way can take it out** of the first message: both sides compare what was said, and the connection fails.
- **No second try without it.** The first message has 1,458 bytes and the server's name, two segments of TCP. A few old servers and boxes on the way break off then, because they expect one. From here that looks like somebody who cuts the connection in order to get one with less protection, records that, and reads it later. So it stays an error, and the owner sees "No answer".
- **What it does not cover:** the server still proves who it is with ECDSA, RSA or Ed25519. Whoever breaks those later cannot go back in time with it. Names are looked up without encryption, and the name of the server stands in the first message for all to read.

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
| Heap while connecting | at most 10 KB with ECDSA, 18 KB with a chain of RSA 4096, as before ML-KEM |
| Stack while connecting | on the device 65 KB from the sizes of the frames: 30 down to the first message, for an area out of a large file, and 35 for the key of ML-KEM there. Not measured on a unit yet |
| Time for ML-KEM | 6.4 million instructions on the PC for a connection: two keys, as the first is not kept, and one use. On the device a tenth of a second is a guess |
| Code with maps and picking | 652 KB at `"s"`, 985 KB at 3; 810 KB at 3 with rustls, rustls-webpki and hand-net at `"s"` |

What waits for a connection must not lie on the stack above it: `Apart` in `src/lib.rs` keeps the rest out of the way, and an answer is written where it stays. Without that it would be 90 KB of the 96 that the network's thread has. `tools/check_stack.py` does not see the two parts together, since rustls calls ML-KEM through a table.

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
