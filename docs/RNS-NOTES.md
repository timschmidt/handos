# Reticulum on the wire: working notes

What `crates/hand-rns` is built from. Written from the public manual and from watching the reference program (rns 1.6.2, lxmf 1.3.2) as a black box over UDP and TCP on localhost, December 2026. No source code of Reticulum, LXMF or any other implementation was opened for this.

**Sources**, given in brackets after each fact:

- **M-…** the public manual for 1.6.2, reticulum.network/manual: **M-wire** (Understanding, Wire Format), **M-und** (rest of that chapter), **M-api** (API Reference), **M-stamps** (Protecting Open Networks), **M-if** (Interfaces).
- **LXMF-R** the README of the LXMF project.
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

Contexts seen: `00` data, `01` resource part, `02` resource advertisement, `03` part request, `04` more part hashes, `05` resource proof, `06` sender cancels, `09` request, `0a` response, `0b` path response (announce), `0e` channel, `fa` keep-alive, `fb` identify, `fc` close link, `fe` round-trip time, `ff` link proof. [C] `08` asks for a packet again (section 11). [C] `07` receiver refuses. [G: accepted without complaint, no visible effect]

## 3. Encryption

- **Token** = `iv 16 | AES-256-CBC | HMAC-SHA256 32`. A 64-byte key: first half for the HMAC, second for AES. The HMAC covers iv and ciphertext. [M-und for the kind, C for the order]
- **To a single destination**: `ephemeral X25519 public 32 | token`. Key = HKDF-SHA256(secret = agreement, salt = identity hash, no info, 64 bytes). [C] If the destination has announced a ratchet key, the agreement uses it instead of the identity's key; the salt stays the same. [C] The packet does not say which key was used, so the receiver tries its ratchets and then its identity key. [C: both accepted]
- Room for data: 383 bytes to a single destination, 464 plain, 431 on a link. [M-api, C]
- **Group**: token with the shared 64-byte key, no ephemeral key. [C]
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

Work on average: 33 million hashes for an announce stamp (once per destination; the manual expects small devices to have it made elsewhere), 57,000 per path request, 5,800 key pairs per link.

## 7. Finding a path

- A path request is a plain packet to the name `rnstransport.path.request`, address `6b9f66014d9853faab220fba47d02761`. [C]
- Data: `wanted address 16 | transport id of the asker 16 | tag 16 | c1 00 | stamp 14`. The id is present even if the asker does not forward for others (then it is a temporary one). [C] The 32-byte form without id and stamp gets no answer from 1.6.2, even with a cost of 0. [C]
- The owner answers at once with an ordinary announce, context `0b`. A transport node that knows the path answers with the stored announce, two-address form, context `0b`. [C]

## 8. Transport nodes

- An announce is repeated about 5 s after it arrives, in two-address form with the node's own id and flag bit 4 set, and once more 6 s later if nobody else is heard repeating it. [C, M-und]
- To reach a destination more than one hop away, put the id of the neighbour that repeated the announce first, set bits 6 and 4: flags `50` for data, `52` for a link request. [C] One hop away: one address. A transport node ignores one-address packets for others. [C]
- The node does not have to be told which way a link proof or proof goes; it remembers what it forwarded. [M-und]
- Forwarding to the last hop turns the packet back into the one-address form. [C]
- Proofs and link proofs come back the same way without any address of the node. A link proof with a bad signature is not forwarded. [C]
- Link packets carry only the link id, in one-address form, at any distance. [C]
- Bandwidth share for announces 2 %, repeat limit 128 hops, ordering of queued announces: [M-und].

## 9. Links

**Request** (type link request, to the destination): `X25519 public 32 | Ed25519 public 32 | [signalling 3]`.
Signalling: top 3 bits mode (1 = AES-256-CBC; 0 = AES-128, refused), lower 21 bits the largest packet. `20 01 f4` = 500, `20 40 00` = 16384, as sent over TCP. [C]

**Link id** = `T((flags & 0x0f) | address | context | first 64 data bytes)`: the packet hash without the signalling. [C]

**Link proof** (type proof, address type link, context `ff`): `signature 64 | X25519 public 32 | [signalling 3]`. The destination's identity key signs `link id | X25519 public | the destination's Ed25519 public | signalling`. The signalling in the proof is the size both will use. [C]

**Key** = HKDF-SHA256(agreement, salt = link id, no info, 64 bytes), used as a token key. [C]

**Round-trip time**: the initiator then sends context `fe` with a msgpack float64 in seconds. Only now is the link open for the destination. [C]

**Data**: token, context `00`. Encrypted without an ephemeral key: `iv | ciphertext | hmac`. [C]

**Keep-alive**: context `fa`, one plain byte: `ff` from the initiator, `fe` as answer. [C] Interval = round-trip time × 360/1.75, at least 5 s and at most 360 s. [C for 5, 10.4 and 20.7 s at 0, 50 and 100 ms; M-api for 360; the factor is a fit, G] Silence for two intervals and a short grace: closed. [M-api, C] Any packet on the link counts as a sign of life, also unencrypted ones; a destination busy with a transfer may leave keep-alives unanswered. [C]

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
| `o` | same as `h` when there is one segment [C]; for more, presumably the hash of the first [G] |
| `i` `l` | segment number from 1, number of segments |
| `q` | request id or nil |
| `f` | flags: 1 encrypted, 2 compressed, 8 is a request, 16 is a response [C]; 4 in segments, 32 has metadata [G] |
| `m` | part hashes, 4 bytes each, at most 74 of them |

- Part hash = first 4 bytes of `H(part | r)`. [C]
- **Request parts**, context `03`: `00 | h | part hashes wanted`. When the receiver has run out of part hashes: `ff | last known part hash | h | wanted`. [C]
- **More part hashes**, context `04`: `h | msgpack [block number, bin of up to 74 hashes]`. Block 1 is the second. [C]
- **Proof**, type proof, context `05`, not encrypted: `h | H(data | h)`. [C]
- **Lost proof**: a sender that has no proof sends context `08`, not encrypted, with the 32-byte packet hash of the proof it expects, twice, 10 s apart on a fast link. The answer is the proof packet again. After that the transfer counts as failed. [C]
- The receiver starts with 4 parts per request and adds one per round. An unanswered advertisement is repeated after about a second on a fast link. [C]
- Compression is the sender's choice, and the reference uses it whenever it makes the data smaller. A receiver therefore needs bzip2. [C]

## 12. Channels

- Context `0e`, encrypted: `type 2 | sequence 2 | length 2 | message`. Sequence starts at 0 on each side. 425 bytes per message. [C] Wraps after 65535. [G]
- Each packet is confirmed with an ordinary link proof, also when it arrives out of order; messages are handed over in order. [C]
- Unconfirmed packets are repeated after about 0.4 s and then each second on a 50 ms link. After five tries the link is closed. [C]
- The sender starts with 2 unconfirmed messages and works up to 5 at 1 s round trip, 12 at 0.3 s and 48 below that. A receiver with less room leaves the surplus unconfirmed; it comes again. [C]
- The side that opened a link does not confirm plain data (context `00`) by itself, only when its application does. Channel packets it always confirms. [C]
- Types from `f000` are reserved [M-api]. `ff00` is a byte stream: `2 bytes: bit 15 end, bit 14 bzip2, rest stream number | bytes`. [C]

## 13. LXMF

- A message is `destination 16 | source 16 | signature 64 | msgpack [time float64, title bin, content bin, fields map, (stamp bin)]`. Both addresses belong to the name `lxmf.delivery`. [LXMF-R, C; the README lists content before title, captures show title first]
- Message id = `H(destination | source | the four-element list)`. Signature over `destination | source | list | message id`. A stamp turns the list into five elements but is not part of id or signature. [C]
- **Opportunistic**: one encrypted packet to the destination, without the first 16 bytes. **Direct**: over a link, all of it, as a data packet or, above 431 bytes, as a resource. [C] Delivery is the usual proof. [C]
- Announce data of a client: msgpack `[name bin or nil, stamp cost or nil, [0], number or nil]`. Fourth seen as nil and as 5.0 when a cost of 5 was set. [C] Shorter lists of two are accepted. [C] Meaning of the third: [G] supported features.
- **Message stamp**: `H(message id | stamp)` must have the announced value. Sent with 32 bytes, 14 and 16 also accepted. [C]
- The reference sends without stamp until its message layer has seen the receiver's announce, up to half a second after the announce arrives. [C]
- A message from an unknown source is delivered marked as unverified. [C]
- Propagation nodes were not looked at.

## 14. Framing

- **UDP**: one packet per datagram. [C]
- **TCP, serial**: `7e | packet | 7e`; inside, `7e` becomes `7d 5e` and `7d` becomes `7d 5d`. No checksum. [C for TCP; G that serial is the same]
- **KISS over TCP**: `c0 | 00 | packet | c0`; inside, `c0` becomes `db dc` and `db` becomes `db dd`. The upper half of the command byte is ignored, other commands are skipped. [C]
- On connecting, a TCP client sends a plain packet to `rnstransport.tunnel.synthesize` (`91bf0910267b59b0e864e0d4c91602ca`). Ignoring it does no harm. [C]

## 15. Not known

- **Access codes** (private networks by name and password). The manual says a signing key is derived from name and password and the end of a signature is put behind the first two bytes. How the key is derived is not documented and could not be told from outside; it may involve a fixed value that only the source shows. Not implemented.
- **RNode on the air.** No public description found. LoRa frames hold 255 bytes, so a 500-byte packet needs two. Commonly said to be one header byte in front of up to 254, with a random upper half and lowest bit meaning "one of two" [G]. Sync word and preamble also unknown. Needs a capture with a real RNode before 7.3.
- Resources in several segments (above about 1 MB), resource metadata, propagation nodes, interface discovery, remote management, tunnels, shared instances.
- What older versions (before 1.6) expect: only 1.6.2 was tested.
