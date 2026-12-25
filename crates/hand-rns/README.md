# hand-rns

Packets, links, resources, channels and LXMF messages of the Reticulum protocol for small devices, written from scratch. `no_std`, no allocation, no `unsafe`, no I/O: time, random bytes and received packets come in, packets to send go out.

The protocol is in the public domain. This crate was written from [`docs/RNS-NOTES.md`](../../docs/RNS-NOTES.md), which gives the source of every fact: the public manual, or an observation of the reference program from outside. The reference source code was not used. This is an independent work, not made or approved by the author of Reticulum.

## What works with the reference program

Shown by `tests/interop.rs` against rns 1.6.2 and lxmf 1.3.2 on localhost, in both directions unless noted:

- announces with stamps, with and without ratchets; path requests and answers
- single packets with confirmation, up to 383 bytes; to and from ratchet keys; group packets
- links opened by either side: data, confirmation, identification (by the side that opened), closing; signs of life at round trips of 0, 40 and 100 ms, also when the two sides measure different ones
- requests and responses, in one packet and as resources
- resources up to 60 kB, with every tenth packet lost; several segments (2.5 MB received, 70 kB sent in pieces of 20 kB); bzip2 (receiving); refusing and cancelling
- channels, also with losses; byte streams to their end, with compressed pieces (receiving)
- LXMF messages, opportunistic, direct and as a resource, with and without stamps
- LXMF propagation nodes, as a client: leaving messages, listing, collecting and deleting ours
- **as a transport node** (`relay`): alone between two reference programs, one on a line of 20 kbit/s, and in a row with a reference transport node with every twentieth packet lost: path requests passed on and answered, announces, packets, confirmations, links, resources and channels
- as an end device beyond one reference transport node
- UDP, TCP with both framings, and the reference's serial interface on a pseudo terminal
- ten minutes without a break on one link

## What does not

- **Not tested against the reference:** radios, real slow links (the slowest line was 20 kbit/s), signs of life at intervals above 22 s, any other version, days of operation. Links and announces through loops and slow radios were tested between our own nodes only, in a simulated network (`tests/relay.rs`).
- **Not in the crate:** interface access codes, the framing RNodes use on the air (no source we may use describes either), resources with metadata, packets above 500 bytes on fast links, compression when sending, being a propagation node.

So it is compatible in the parts listed above, and does not claim more.

## Forwarding for others

Off unless you use it: a `Node` never forwards, a `Relay` beside it does. Packets wait in the relay until the caller asks for the next one for an interface, so the caller keeps the airtime rules. Ranks: confirmations, then data, then path requests and answers, then announces, which `Share` keeps to 2 % of the airtime. A flood of announces takes no room from data; a full queue loses the newest packet of lowest rank of the interface with the most waiting; packets older than 20 s are thrown away. Details are at the top of `src/relay.rs`.

| | Announces | Links | Waiting packets | RAM |
|---|---|---|---|---|
| `Handheld` | 12 | 16 | 12 | 16.8 kB |
| `Station` | 192 | 128 | 64 | 167 kB |

Paths are in the node, 168 bytes each.

## What strangers can fill

Every table has a limit, its entries an age, and a rule who gives way. `tests/limits.rs` tries each.

| | Limit | Age | Who gives way when it is full |
|---|---|---|---|
| Links of a `Node` | `LINKS` | silent: 16 minutes at most, whatever round trip the other side claims; half open: 65 s | A stranger's link gives way after 5 minutes with nothing but signs of life, to one of our own at once. Our own and those marked `keep` never do. |
| Paths | `PATHS` | a week | the oldest beyond a week, then the oldest of the interface with the most; never those marked `keep` |
| Marks of seen packets | `SEEN` | none | the oldest; packets to everybody have a quarter of the places to themselves |
| Early channel messages | `RX` | that of the link | the new one, which the sender repeats |
| Incoming resource | the caller's buffer, `P` parts | 8 requests without progress in a row; in all 8 and one for every 4 parts | the new one |
| Outgoing resource | the caller's buffer | 8 packets for each part and map | nobody |
| Relay: announces | `KEPT` | an hour to be repeated, 20 s for an answer | the interface with the most: first what has been sent, then what would go last |
| Relay: links | `LINKS` | silent: 16 minutes; not opened: 95 s | the one idle longest, after 5 minutes |
| Relay: ways back | `BACK` | 2 minutes | the oldest of the interface with the most |
| Relay: searches | 8 | 30 s | the same |
| Relay: queue | `QUEUE` | 20 s | see above |

Left to the caller, since the crate does not store them: messages collected from a propagation node, resources in many segments, and when to give up offering a resource. The comments in `post.rs` and `resource.rs` say what to look after.

What this does not stop: a stranger who keeps *using* all places, with a stamp for each link and a word every 5 minutes. Other strangers are then refused, but our own links still find room.

## Size

Tables, measured on a PC (the ESP32-S3, with shorter pointers, needs no more): a known destination 168 bytes, a link 696, a `Node<64, 4, 4, 64>` 14.8 kB. A `Channel<4, 4>` takes 4.0 kB, an incoming resource 5 bytes per part and its buffer, a stream decoder 0.5 kB. Unpacking bzip2 needs 4 bytes for each byte of data, and about 3.5 kB of stack. The search for link keys needs about 10 kB of stack.

Code for the ESP32-S3 at `opt-level = "s"`: 171 kB for an end device with everything in use, 3 kB more for propagation nodes, 10 kB more for the relay, and 39 kB more with the feature `fast` (on by default), which makes signing and key generation quicker.

## Proof of work

Instructions executed on an ESP32-S3, counted by interpreting the compiled code (`opt-level = 3`) on a PC; not measured on the device, where waiting for memory comes on top. One compression of SHA-256 is 4,583 instructions, everything around it 190. At 240 MHz an announce stamp takes 11 minutes if every instruction took one cycle, so more in practice.

| | Per try | Tries on average | Instructions |
|---|---|---|---|
| Announce, once per destination | 4,770 | 33.6 million | 160 billion |
| Path request | 4,770 | 57,000 | 270 million |
| Link | 50,400 | 5,800 | 290 million |
| LXMF message, cost 8 | 4,770 | 256 | 1.2 million |
| Message for a propagation node, cost 22.5 | 9,340 | 5.9 million | 55 billion |

- `stamp::Job` can be written down, handed to another device, split among several and resumed. It holds no secret, and `Job::accepts` checks the result. `cargo run --release -p hand-rns --example stamp -- <job>` does the work on a PC.
- Keep the finished `announce::Stamp`: it is good for as long as the identity exists.
- `Search::step_with` takes any `stamp::Sha256`, for a hash unit in hardware. The state goes in and out, so the unit must be able to start from a given state.
- Link keys are secret and cannot be handed out. Of their search 82 % is work on curve points, so a hash unit helps little there.
- Which of these costs a network can lower is in section 6 of the notes. `Node::least` sets ours for each interface.

## Tests

```sh
cargo test -p hand-rns
python3 -m venv /tmp/rns && /tmp/rns/bin/pip install rns lxmf
HAND_RNS_PYTHON=/tmp/rns/bin/python cargo test --release -p hand-rns --test interop -- --ignored
```

The second kind is ignored without `--ignored` and fails without the variable. It uses little proof of work; `HAND_RNS_COSTS=default` asks for the full default; then add `--test-threads 3` and use an idle PC, since the reference searches its stamps on all cores and a test gives up after 15 minutes. `HAND_RNS_MINUTES` sets the length of the long run, otherwise 10; `--skip long_run` leaves it out.
