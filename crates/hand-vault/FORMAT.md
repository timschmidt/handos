# Forms of stored data

Numbers are little-endian. "Hash" is SHA-256. All of it is in use, and nothing is released, so it may still change; after the first release only with a new version number.

## Sealed data

`01 | nonce (24) | ciphertext | tag (16)`: XChaCha20-Poly1305 with the first half of a 64-byte key.

- Bound to it (associated data): the hash of these parts, each with its length (4 bytes) in front: the text `HandOS sealed 1`, then the parts of the *context*.
- Nonce: the first 24 bytes of HMAC-SHA256, under the second half of the key, over 24 random bytes, the 32 bytes above and the message. A reader does not need to know this. Why it is made so: `src/keys.rs`.

## Keys

- Master key: 32 random bytes.
- A 64-byte key for each purpose: HKDF-SHA256 (only the expanding step) from the master key, with the texts `HandOS 1 private records`, `HandOS 1 vault`, `HandOS 1 SSH`, `HandOS 1 mesh`, `HandOS 1 Wi-Fi`, `HandOS 1 messages`. `hand-pim` gets the first 32 bytes of the first for private records, and of the last for its message log.
- From a PIN or passphrase: Argon2id 1.3, one lane, 16 bytes of salt, 64 bytes out, the device's secret (if any) as Argon2's secret input.
- From a recovery code: HKDF-SHA256 with the salt `HandOS recovery 1` and the text `wrap`, 64 bytes.
- Recovery code on paper: the 16 bytes and the first 12 bits of the hash of `HandOS recovery 1` and those bytes, as 28 letters of Base32.

## The lock: 16 KB of flash

Sectors 0 and 1 begin with the same sheet of 256 bytes. The higher generation counts.

| At | Bytes | |
|---|---|---|
| 0 | 4 | `HVK1` |
| 4 | 4 | generation |
| 8 | 32 | terms: style (0 off, 1 PIN, 2 passphrase), 3 zeros, KiB (4), passes (4), device (4), salt (16) |
| 40 | 73 | the master key, sealed by the code; context `master by code`, terms |
| 113 | 73 | the master key, sealed by the recovery code; context `master by recovery` |
| 186 | 1 | 1 if there is a recovery code |
| 187 | 61 | zeros |
| 248 | 8 | start of the hash of all before |

With the style "off" the key from the code is 64 zeros. "Device" is zero, or the first 4 bytes of the hash of `HandOS device 1` and the secret.

Sectors 2 and 3 are a log of 16-byte entries: sequence number (4), tries without success (4), start of the hash of `HandOS tries 1` and those 8 bytes (8). The highest sequence number counts; unreadable entries behind it count as one try each.

The backup of a lock is `HVBACK1` and the 73 bytes sealed by the recovery code.

The backups of the device (`hand-system`, `backup.rs`) have that in their head, and a stamp: HMAC-SHA256 over the head, with a key that HKDF-SHA256 makes from the key of the messages. [`stamp`] has the words that go into it.

## A vault entry

A record of kind 5 in `hand-pim`'s store: `01 01`, length of the rest (3 bytes, 7 bits each), purpose (2 vault, 3 SSH), the sealed head (233 bytes, context `entry head`), the sealed body (context `entry body`, sealed head).

- **Head,** 192 bytes: version 1, kind (1 login, 2 note, 3 SSH key, 4 one-time code, 5 card), 1 if favourite, length of the title, title (up to 96 bytes), length of the second line, second line (up to 88), zeros.
- **Body:** version 1, fields, zeros up to a multiple of 64 bytes. A field: role, 1 if hidden, length of the label, label, length of the value (4), value.
- **Roles:** 1 user, 2 password, 3 address, 4 one-time code, 5 notes, 6 private SSH key (the 32 secret bytes of Ed25519), 7 public SSH key, 8 other.
- **One-time code:** 1 SHA-1, 2 SHA-256 or 3 SHA-512; digits; 0 by time or 1 by counter; period or next counter (8); secret.

## An export file

| At | Bytes | |
|---|---|---|
| 0 | 8 | `HVEXPORT` |
| 8 | 4 | version 1, key function 1 (Argon2id 1.3), 2 zeros |
| 12 | 12 | KiB, passes, lanes (always 1) |
| 24 | 16 | salt |

Then one piece per entry: length of the sealed data (4), sealed data. The message is head and body as above, one after the other. The context is `export`, the 40 bytes of the header, the number of the piece from 0 (4), the 4 bytes of the length. In the last piece the highest bit of the length is set, and the message is the number of entries (4). Nothing follows it. The key is Argon2id from the passphrase, 64 bytes, without a device's secret.

HandOS gives it the ending `.hve`. `tools/open_export.py` reads such a file on any computer.

## How long Argon2 takes on the device

**Measured on a T-Deck Pro: `Cost::UNLOCK` (2 MiB in PSRAM, two passes) takes 1.02 s,** with wiping the memory (`vault` in `fw/src/measure.rs`, which also checks the example of RFC 9106). `Cost::EXPORT` has three times the passes and should take about 3 s; that is not measured.

**The compiler for this chip has a fault that matters here.** It cannot align local variables to more than 16 bytes and then reads arguments from the wrong place. `argon2` aligns its `Block` to 64, and crashed. `fw/` therefore uses a copy of the crate with `align(16)` (`fw/vendor/argon2/src/block.rs`, `[patch.crates-io]` in `fw/Cargo.toml`). Every other program for the device that uses this crate needs the same patch. After any change of the crate, its version, the compiler or the cost, run the check on the device again: a wrong key would not be noticed until another program or version has to open the same lock.

Why 2 MiB and two passes: about 2 MB of PSRAM are free in the plan, and memory hurts an attacker more than time does, so all of it is used; the passes fill the second that an owner can be asked to wait. Two are also better than one because known shortcuts save an attacker a factor of 2.1 with one pass and 1.33 with more (RFC 9106, section 7). All this is far below what is advised for servers (19 MiB, two passes). The device cannot do that in bearable time, which is one more reason for a passphrase.
