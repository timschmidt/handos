# Reticulum on the wire: working notes

What `crates/hand-rns` is built from. Written from the public manual and from watching the reference program (rns 1.6.2, lxmf 1.3.2) as a black box over UDP, TCP and a pseudo terminal on localhost, December 2026. No source code of Reticulum, LXMF or any other implementation was opened for this.

**Sources**, given in brackets after each fact:

- **M-…** the public manual for 1.6.2, reticulum.network/manual: **M-wire** (Understanding, Wire Format), **M-und** (rest of that chapter), **M-api** (API Reference), **M-stamps** (Protecting Open Networks), **M-if** (Interfaces).
- **LXMF-R** the README of the LXMF project. **LXMF-D** what its program `lxmd` prints with `--help` and `--exampleconfig`.
- **C** a capture: the reference sent it, or accepted it from us and a changed version failed.
- **G** a guess: plausible, not shown. Do not rely on it.

Many things tried in the captures (a field order, which hash is the salt) began as general knowledge of the protocol or as a search over candidates. A fact is marked C only when the reference's behaviour confirmed it.

Notation: `|` joins bytes. `H(x)` is SHA-256, `T(x)` its first 16 bytes. Numbers are big-endian unless noted.

## 1. Names, keys, addresses

- An identity is an X25519 key and an Ed25519 key. Both halves are written encryption key first: private 32 + 32, public 32 + 32 bytes. [M-api, C]
- Identity hash = `T(public 64 bytes)`. [C]
- A name is the application and its aspects joined with dots, for example `handtest.srv`. Name hash = first 10 bytes of `H(name)`. [C]
- Address of a single destination = `T(name hash | identity hash)`. Of a plain destination = `T(name hash)`. [C] The example hash in the manual's naming section does not follow this rule; captures do.
- Ed25519 signatures, X25519 agreement, HKDF, HMAC and SHA-256, AES-256-CBC with PKCS7. [M-und]

With private key `01 02 … 40`: public key `07a37cbc…b2b86d1c7ce7f162…e2b17f2f0`, name `handtest.one.two`, address `66cb9139d8bfcf7032652434e68744b2`. [C]

## 2. Packet

`flags 1 | hops 1 | [transport id 16] | address 16 | context 1 | data`. At most 500 bytes in all. [M-wire, M-api]

| Bits of flags | Meaning |
|---|---|
| 7 | access code present |
| 6 | two addresses: a transport id comes first |
| 5 | context flag; on an announce: a ratchet is included [C] |
| 4 | 0 broadcast, 1 transport |
| 3–2 | 0 single, 1 group, 2 plain, 3 link |
| 1–0 | 0 data, 1 announce, 2 link request, 3 proof |

- `hops` is 0 when sent. Each receiver counts one more on arrival: an announce that arrives with 0 is shown as one hop away, and forwarded with 1. [C] 127 is accepted, 128 is not. [C, M-api]
- **Packet hash** = `H((flags & 0x0f) | address | context | data)`. Hops, transport id and the upper flag bits are left out, so the hash survives forwarding. [C: a proof made for the forwarded copy matched the original]

Contexts seen: `00` data, `01` resource part, `02` resource advertisement, `03` part request, `04` more part hashes, `05` resource proof, `06` sender cancels, `09` request, `0a` response, `0b` path response (announce), `0e` channel, `fa` keep-alive, `fb` identify, `fc` close link, `fe` round-trip time, `ff` link proof. [C] `07` receiver refuses, `08` asks for a packet again (section 11). [C]

## 3. Encryption

- **Token** = `iv 16 | AES-256-CBC | HMAC-SHA256 32`. A 64-byte key: first half for the HMAC, second for AES. The HMAC covers iv and ciphertext. [M-und for the kind, C for the order]
- **To a single destination**: `ephemeral X25519 public 32 | token`. Key = HKDF-SHA256(secret = agreement, salt = identity hash, no info, 64 bytes). [C] If the destination has announced a ratchet key, the agreement uses it instead of the identity's key; the salt stays the same. [C] The packet does not say which key was used, so the receiver tries its ratchets and then its identity key. [C: both accepted]
- **A ratchet lives long**: a sender uses the last one it heard for up to 30 days. The reference makes a new one at most every 30 minutes and keeps 512, about 11 days. [M-api] Messages left at a propagation node are encrypted with it as well. [C] A receiver that keeps 8 must not change them more often than every 4 days, or it loses messages that waited.
- Room for data: 383 bytes to a single destination, 464 plain, 431 on a link. [M-api, C]
- **Group**: token with the shared 64-byte key, no ephemeral key. No confirmation. The address the reference gives a new group contains an identity made at random, so address and key both have to be passed on. [C, both directions]
- **Plain**: as is. [M-und]
- The reference handed the same single packet to its application twice when it arrived twice. Filtering repeats is up to us. [C]

## 4. Proof of delivery

A packet of type proof, addressed to the first 16 bytes of the packet hash (type single, one address), context `00`. Data: the signature over the 32-byte packet hash, 64 bytes; or hash and signature, 96 bytes. Both forms are accepted, the short one is sent. [C]

On a link the proof is addressed to the link id and **must** have the long form. The destination signs with its identity key, the initiator with the Ed25519 key from its link request. [C: short form refused] The reference stopped waiting for a proof on a 1 ms link in under half a second. [C]

## 5. Announce

`public key 64 | name hash 10 | random 5 | time 5 | [ratchet 32] | signature 64 | application data`, and in 1.6 a **stamp trailer** after the application data. Type single. [C]

- Time is seconds since 1970, 40 bits. [C]
- The signature covers `address | public key | name hash | random | time | ratchet | application data | trailer`. [C]
- Trailer, 18 bytes: `c1 | 00 | stamp 14 | link cost 2`. The link cost is little-endian 8.8 fixed point: `00 06` is 6.0, `80 09` is 9.5. [C] The meaning of the second byte is unknown; every value was accepted. [C] Stamp lengths other than 14 were refused here. [C]
- A receiver checks the signature and that the address follows from key and name hash. [M-und, C]

Example, no application data, link cost 6.0:

    01 00 c30265b9b385b480f03eec8bc6a000e9 00
    5e8dfc7d…1ecf004c988351cd96a4  (public key)      8f273edc88f9ef08e3e7 (name hash)
    8b60b7d39c 006b2dce4a          (random, time)    3f641493…55e2d50e (signature)
    c100 77cde520a21c7124ba6ac076eefd 0006

**Which announce wins** [C, one interface]: a later time replaces the path, even with more hops. An earlier or equal time does not, even with fewer hops.

## 6. Stamps

New in 1.6 and enforced by 1.6.2 with default settings: announces, path requests and link requests need proof of work. [M-stamps, C]

- Value of a 32-byte hash read as a number *h*: `256 − log2(h)`, rounded down to a multiple of 1/256. [M-stamps for the scale, C for the formula]
- **Announce**: `H(address | public key | name hash | stamp)`. Does not cover ratchet, time or application data, so one stamp serves for good. [C] Default: made with 25.0, required 23.5. [M-stamps]
- **Path request**: `H(wanted address | tag | stamp)`. [C] Default 15.8, once per request. [M-stamps]
- **Link request**: no extra bytes. The temporary keys themselves must give `H(address | Ed25519 public | X25519 public)` enough value. [C: order found by search against the logged value] Required value is in the destination's announce; default 12.5. [M-stamps]
- Value of an identity: `H(Ed25519 public | X25519 public)`. [C]

| What | Tries on average | How often | Blocks of SHA-256 per try |
|---|---|---|---|
| Announce, 25.0 | 33.6 million | once per destination | 1, after one common block |
| Path request, 15.8 | 57,000 | each question | 1 |
| Link, 12.5 | 5,800 | each link | 2, and a new public key |
| LXMF message, as its receiver asks | 2^cost | each message | 1 with a stamp of 14 to 23 bytes, 2 with the 32 the reference sends |
| Message left at a propagation node, 22.5 | 5.9 million | each message | 2 |

**What can be made cheaper by documented settings:**

| Setting | Default | Who decides |
|---|---|---|
| `[stamps] destination_cost`, also for each interface | 23.5 | every node that hears the announce: neighbours, and each transport node before it carries it on |
| `[stamps] pr_cost`, also for each interface | 15.8 | every node that is asked |
| `[stamps] lr_cost`, or `set_link_cost()` for one destination | 12.5 | the destination alone, by its announce. 0 asks for nothing |
| LXMF `stamp_cost` | none | the receiver, by its announce |
| `lxmd` `propagation_stamp_cost_target` | 22.5 | the node, by its announce. 13 is the least: lower values were announced as 13 [C] |

[M-stamps, M-api, LXMF-D] The manual's own example for a local radio is 11.2 for announces and 5.0 for path requests: 2,350 and 32 tries. So a network whose members agree can do nearly without. One that wants to be reached from the public network cannot: there the defaults of others count. `destination_value`, `pr_value` only say how much work a node puts into its own stamps. Announce stamps may be made on another machine and need no private key. [M-stamps] Link stamps cannot be handed out, since the work is in the secret keys.

## 7. Finding a path

- A path request is a plain packet to the name `rnstransport.path.request`, address `6b9f66014d9853faab220fba47d02761`. [C]
- Data: `wanted address 16 | transport id of the asker 16 | tag 16 | c1 00 | stamp 14`. The id is present even if the asker does not forward for others (then it is a temporary one). [C] The 32-byte form without id and stamp gets no answer from 1.6.2, even with a cost of 0. [C]
- A request with a hop count other than 0 is ignored, and so is a second one with the same tag. [C]
- The owner answers at once with an ordinary announce, context `0b`. A transport node that knows the path answers with the stored announce, two-address form, context `0b`. [C]

## 8. Transport nodes

- An announce is repeated 0.1 to 1.2 s after it arrives (seen 5 times; the manual says "randomised delay"), in two-address form with the node's own id and flag bit 4 set, on all interfaces, also the one it came from. Once more 6 s later, unless somebody is heard passing it on with a higher hop count. [C, M-und]
- An interface in mode `access_point` gets no repeated announces. [M-if, C]
- **Path requests** are not repeated like other packets. A node that knows the path answers within 10 ms with the stored announce, context `0b`. It does not answer the very node its path leads through. [C] A node that does not know it stays silent, unless the asker's interface has mode `gateway` or `access_point` (or `internal`, or `recursive_prs`). Then it asks on its other interfaces with the same tag and stamp, its own id in place of the asker's, and hop count 0. The answer goes to the asker only. [M-if, C for the first two modes]
- An announce with context `0b` that nobody asked for is learned but not repeated. [C]
- To reach a destination more than one hop away, put the id of the neighbour that repeated the announce first, set bits 6 and 4: flags `50` for data, `52` for a link request. [C] One hop away: one address. A transport node ignores one-address packets for others. [C]
- The node does not have to be told which way a link proof or proof goes; it remembers what it forwarded. [M-und]
- Forwarding to the last hop turns the packet back into the one-address form. [C]
- Proofs and link proofs come back the same way without any address of the node. A link proof with a bad signature is not forwarded. [C]
- Link packets carry only the link id, in one-address form, at any distance. [C]
- Bandwidth share for announces 2 %, repeat limit 128 hops, nearest destinations first, those that announce too often last. [M-und, M-if]
- Limits for each destination: `announce_rate_target` (least time between two that are carried on), `_grace` (violations allowed), `_penalty`. For new destinations: more than 10 a second, or 3 on a new interface, are held back and released one every 5 s. [M-if]
- A node with a faster line offers packets larger than 500 bytes in the link request (section 9). A node on the way may lower that number in the request, since it is not part of the link id; the destination then agrees on the lower one. [C]
- **One shared channel**: the node repeats packets on the interface they came from as well. Whoever sent one hears its own words again. The reference took its own channel message for one of the other side, confirmed it, and then dropped the other side's real first message as a repetition. [C, two end devices and one transport node, all in reach of the middle one] A receiver should remember what it has sent.

## 9. Links

**Request** (type link request, to the destination): `X25519 public 32 | Ed25519 public 32 | [signalling 3]`.
Signalling: top 3 bits mode (1 = AES-256-CBC; 0 = AES-128, refused), lower 21 bits the largest packet. `20 01 f4` = 500, `20 40 00` = 16384, as sent over TCP. [C]

**Link id** = `T((flags & 0x0f) | address | context | first 64 data bytes)`: the packet hash without the signalling. [C]

**Link proof** (type proof, address type link, context `ff`): `signature 64 | X25519 public 32 | [signalling 3]`. The destination's identity key signs `link id | X25519 public | the destination's Ed25519 public | signalling`. The signalling in the proof is the size both will use. [C]

**Key** = HKDF-SHA256(agreement, salt = link id, no info, 64 bytes), used as a token key. [C]

**Round-trip time**: the initiator then sends context `fe` with a msgpack float64 in seconds. Only now is the link open for the destination. [C]

**Data**: token, context `00`. Encrypted without an ephemeral key: `iv | ciphertext | hmac`. [C]

**Keep-alive**: context `fa`, one plain byte: `ff` from the initiator, `fe` as answer. [C] Interval = round-trip time × 360/1.75, at least 5 s and at most 360 s. [C: 5, 8.7, 10.4, 20.7 and 22 s at round trips of 0, 43, 50, 100 and 107 ms; M-api for 360; the factor is a fit, G] The answer comes only if the answering side's own interval has passed since its last answer. The two sides measure the round trip at different moments: with 43 ms on our side and about 80 ms on the other, only every second `ff`, sent every 8.6 s, was answered, each 17.3 s. So a side that asks should repeat an unanswered question well before the next interval. Silence for two intervals and a short grace: closed. [M-api, C] Any packet on the link counts as a sign of life, also unencrypted ones; a destination busy with a transfer may leave keep-alives unanswered. [C]

**Our own limit** (not from the protocol): the opening side tells the round trip, and the interval and the time until a silent link is closed follow from it. A false one would hold the link for months. We believe at most 60 s, which is four hops of the slowest LoRa (SF12, 125 kHz, coding 4/8: 6.2 s for the request and 7.0 s for the proof, by the airtime formula in Semtech's data sheets). The hop count in a link request is a claim as well, so the time to open is limited in the same way.

**Close**: context `fc`, the link id encrypted. [C]

**Identify**: context `fb`, `public key 64 | signature 64` over `link id | public key`, encrypted. Initiator only. [C, M-api]

## 10. Requests

- Context `09`: msgpack `[time float64, T(path) as bin, data]`. Data is any msgpack value. [C]
- Request id = `T` of the packet's hash input, that is, the first half of the packet hash. [C]
- Response, context `0a`: msgpack `[request id as bin, data]`. [C]
- Too big for one packet: the same bytes go as a resource, with the request id in field `q`. For a large *request* the id is `T(the msgpack bytes)`. [C]

## 11. Resources

A resource is one token over `4 random bytes | data` (data perhaps bzip2-compressed first), cut into parts of 464 bytes. The parts are sent as they are, context `01`, since the whole is already encrypted. [C]

**Advertisement**, context `02`, encrypted, a msgpack map:

| Key | Content |
|---|---|
| `t` `d` `n` | bytes to transfer, bytes of data, number of parts |
| `h` | `H(data | r)` |
| `r` | 4 random bytes, not those inside the token |
| `o` | `h` of the first segment [C] |
| `i` `l` | segment number from 1, number of segments [C] |
| `q` | request id or nil |
| `f` | flags: 1 encrypted, 2 compressed, 4 one of several segments, 8 is a request, 16 is a response [C]; 32 has metadata [G] |
| `m` | part hashes, 4 bytes each, at most 74 of them |

- Part hash = first 4 bytes of `H(part | r)`. [C]
- **Request parts**, context `03`: `00 | h | part hashes wanted`. When the receiver has run out of part hashes: `ff | last known part hash | h | wanted`. [C]
- **More part hashes**, context `04`: `h | msgpack [block number, bin of up to 74 hashes]`. Block 1 is the second. [C]
- **Proof**, type proof, context `05`, not encrypted: `h | H(data | h)`. [C]
- **Lost proof**: a sender that has no proof sends context `08`, not encrypted, with the 32-byte packet hash of the proof it expects, twice, 10 s apart on a fast link. The answer is the proof packet again. After that the transfer counts as failed. [C]
- The receiver starts with 4 parts per request and adds one per round. An unanswered advertisement is repeated after about a second on a fast link. [C]
- **Segments**: data above 1,048,575 bytes goes as several resources, one after the other, each offered when the one before is proven. `d` is then the size of the whole. Short segments are accepted too (20,000 bytes tried), and the receiving application gets the whole at the end. [C]
- **Refusing**: context `07`, encrypted, the hash `h`. The sender stops at once. The reference sends it when its application says no; with its strategy "accept none" it stays silent and the sender has to give up by itself. [C]
- **Cancelling**: context `06`, encrypted, the hash `h`. The reference answers with a `07`. [C]
- Compression is the sender's choice, and the reference uses it whenever it makes the data smaller. A receiver therefore needs bzip2. [C]

## 12. Channels

- Context `0e`, encrypted: `type 2 | sequence 2 | length 2 | message`. Sequence starts at 0 on each side. 425 bytes per message. [C] Wraps after 65535. [G]
- Each packet is confirmed with an ordinary link proof, also when it arrives out of order; messages are handed over in order. [C]
- Unconfirmed packets are repeated after about 0.4 s and then each second on a 50 ms link. After five tries the link is closed. [C]
- The sender starts with 2 unconfirmed messages and works up to 5 at 1 s round trip, 12 at 0.3 s and 48 below that. A receiver with less room leaves the surplus unconfirmed; it comes again. [C]
- The side that opened a link does not confirm plain data (context `00`) by itself, only when its application does. Channel packets it always confirms. [C]
- Types from `f000` are reserved [M-api]. `ff00` is a byte stream: `2 bytes: bit 15 end, bit 14 bzip2, rest stream number | bytes`. The end comes as an empty piece of its own. Compressed pieces are complete bzip2 files, which may unpack to several times the size of a packet (2,900 bytes seen). [C]

## 13. LXMF

- A message is `destination 16 | source 16 | signature 64 | msgpack [time float64, title bin, content bin, fields map, (stamp bin)]`. Both addresses belong to the name `lxmf.delivery`. [LXMF-R, C; the README lists content before title, captures show title first]
- Message id = `H(destination | source | the four-element list)`. Signature over `destination | source | list | message id`. A stamp turns the list into five elements but is not part of id or signature. [C]
- **Opportunistic**: one encrypted packet to the destination, without the first 16 bytes. **Direct**: over a link, all of it, as a data packet or, above 431 bytes, as a resource. [C] Delivery is the usual proof. [C]
- Announce data of a client: msgpack `[name bin or nil, stamp cost or nil, [0], number or nil]`. Fourth seen as nil and as 5.0 when a cost of 5 was set. [C] Shorter lists of two are accepted. [C] Meaning of the third: [G] supported features.
- **Message stamp**: `H(message id | stamp)` must have the announced value. Sent with 32 bytes, 14 and 16 also accepted. We send 14, as in packets. [C]
- The reference sends without stamp until its message layer has seen the receiver's announce, up to half a second after the announce arrives. [C]
- A message from an unknown source is delivered marked as unverified. [C]
- **A picture** is field 6 of the map: a list of the format's name as text (`png`, `jpg`, `webp`) and the bytes of the file. [the wiki page "LXMF-Fields" of the public documentation, revision 7 of 2024-06-02; not yet seen in a capture]

**A long message**, sent by the reference with the method "direct": [C, all of it]

- It opens a link and offers the resource at once. It says "delivered" when our proof of the resource is there. Some 3.5 s after the first delivery it identifies itself on the link (context `fb`), keeps the link alive every 5 s and uses it again for the next message.
- It takes a message as a resource also when it would fit in one packet, and our identification before the first offer. After we had identified ourselves, its own next message came over the link that *we* had opened. So a program must take messages on links of either direction.
- A refused offer (`07`) ends as "undelivered" after about 1.5 s, without another try.
- An offer that nobody answers is repeated about each second, four times; then come a cancel and the end of the link after some 5 s. It tries again about 15 s later, five times in all, and gives up after some 91 s.
- The same message, with the same id, is shown to its reader once however often it comes.

**Propagation nodes**, seen from a client:

- They belong to the name `lxmf.propagation`. Announce data: msgpack `[false, time, open, largest message in kB, largest exchange between nodes in kB, [cost, flexibility, peering cost], {254: "lxmd", 0: version, 1: name}, [the three costs as floats]]`. [C; the meaning of the numbers from LXMF-D] A client ignored a copy of this without entry 254 and with 13.5 as the first float, and took an exact one; which of the two mattered was not looked into. [C]
- **Leaving a message**: on a link, as a packet or a resource, msgpack `[time float64, [parcel | stamp 32]]`. The parcel is `destination 16 | the rest of the message, encrypted to it like a single packet`. Its id is `H(parcel)`, the stamp must give `H(id | stamp)` the node's cost and must have 32 bytes. [C]
- The ordinary confirmation means that the node has it. With too little work it sends the packet `[245]` and closes the link. Two parcels in one packet also close it. No identification needed. [C]
- **Collecting**, on an identified link: request `/get` with `[nil, nil]` gives the list of ids that wait; `[[wanted ids], [ids to delete], limit in kB]` gives the parcels without their stamps, leaving out what goes beyond the limit; `[nil, [ids to delete]]` only deletes. Without identification the answer is the number 240. [C]
- A message that was deleted is not taken in again, though it is confirmed. [C]

## 14. Framing

- **UDP**: one packet per datagram. [C]
- **TCP, serial**: `7e | packet | 7e`; inside, `7e` becomes `7d 5e` and `7d` becomes `7d 5d`. No checksum. [C for both; the serial interface over a pseudo terminal]
- **KISS over TCP**: `c0 | 00 | packet | c0`; inside, `c0` becomes `db dc` and `db` becomes `db dd`. The upper half of the command byte is ignored, other commands are skipped. [C]
- On connecting, a TCP client sends a plain packet to `rnstransport.tunnel.synthesize` (`91bf0910267b59b0e864e0d4c91602ca`). Ignoring it does no harm. [C]

**As HandOS does it over Wi-Fi** (our own choices, tried against the reference as a TCP server):

- A text of up to 240 bytes goes as one packet to the destination. A longer one, up to 4,096 bytes, goes over a link as a resource without compression, whatever its size; we identify ourselves on the link before the offer, so that its receiver knows whose it is before taking it. One goes at a time.
- A text that comes may have some 4,500 bytes with its title and all around it. What is offered larger is refused with `07`, before any part of it. So is what a stranger offers beyond 32 KB in an hour, all strangers together. While the only place for a long one is taken there is no answer, and its sender tries again.
- The proof of what came is sent once the message is in the store, and again when it comes once more. So "delivered" at the sender means stored.
- A transfer that breaks begins anew, as nothing in the protocol lets it go on in the middle; the id stays the same.
- Without a confirmation the same message, short or long, is sent again after 30 s, 2 and 10 minutes, 1 h and then every 3 h, for a day at most. Address, time and text stay the same, and so does the id. A stamp that the receiver asks for is searched once.
- We ask for the path to the receiver, and for that to a sender whose key we do not have. Whoever asks for ours gets it at most every two seconds. The reference as a TCP server answers such a question for its own address without having announced it, so a first message to an address that was only read out arrives. [C]

## 15. Not known

- **Access codes** (private networks by name and password). The manual says a signing key is derived from name and password and the end of a signature is put behind the first two bytes. How the key is derived is not documented and could not be told from outside; it may involve a fixed value that only the source shows. Not implemented.
- **RNode on the air.** No public description found. LoRa frames hold 255 bytes, so a 500-byte packet needs two. Commonly said to be one header byte in front of up to 254, with a random upper half and lowest bit meaning "one of two" [G]. Sync word and preamble also unknown. Needs a capture with a real RNode before 7.3.
- Resource metadata, propagation nodes among themselves, interface discovery, remote management, tunnels, shared instances.
- What older versions (before 1.6) expect: only 1.6.2 was tested.
