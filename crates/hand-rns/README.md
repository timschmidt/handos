# hand-rns

Packets, links, resources, channels and LXMF messages of the Reticulum protocol for small devices, written from scratch. `no_std`, no allocation, no `unsafe`, no I/O: time, random bytes and received packets come in, packets to send go out.

The protocol is in the public domain. This crate was written from [`docs/RNS-NOTES.md`](../../docs/RNS-NOTES.md), which gives the source of every fact: the public manual, or an observation of the reference program from outside. The reference source code was not used. This is an independent work, not made or approved by the author of Reticulum.

## What works with the reference program

Shown by `tests/interop.rs` against rns 1.6.2 and lxmf 1.3.2 on localhost, in both directions unless noted:

- announces with stamps, with and without ratchets; path requests and answers
- single packets with confirmation, up to 383 bytes; to and from ratchet keys
- links opened by either side: data, confirmation, identification (by the side that opened), signs of life, closing
- requests and responses, in one packet and as resources
- resources up to 60 kB, with every tenth packet lost; bzip2-compressed ones (receiving)
- channels, also with losses; byte streams, one short piece each way
- LXMF messages, opportunistic, direct and as a resource, with and without stamps
- as an end device beyond one reference transport node; UDP, and TCP with both framings

## What does not

- **Not tested against anything:** serial lines and radios, slow links, any other version of the reference, long operation.
- **Not in the crate:** forwarding for others (transport), interface access codes, group destinations, resources in several segments or with metadata, packets above 500 bytes on fast links, LXMF propagation nodes, compression when sending, the framing RNodes use on the air.

So it is compatible in the parts listed above, and does not claim more.

## Size

Tables on ESP32-S3: a known destination 168 bytes, a link 552, a `Node<64, 4, 4, 64>` 14.2 kB. A `Channel<4, 4>` takes 4.0 kB, an incoming resource 5 bytes per part and its buffer, a stream decoder 0.5 kB. Unpacking bzip2 needs 4 bytes for each byte of data, and about 3.5 kB of stack.

Code: about 165 kB with everything in use, and 39 kB more with the feature `fast` (on by default), which makes signing and key generation quicker.

## Tests

```sh
cargo test -p hand-rns
python3 -m venv /tmp/rns && /tmp/rns/bin/pip install rns lxmf
HAND_RNS_PYTHON=/tmp/rns/bin/python cargo test --release -p hand-rns --test interop
```

Without the variable the second kind is skipped. It uses little proof of work; `HAND_RNS_COSTS=default` asks for the full default, which takes minutes.
