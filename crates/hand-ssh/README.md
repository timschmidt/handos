# hand-ssh

SSH and SFTP client for small devices: login by key, password or questions, remembered host keys, shells, single commands, files, and jump hosts. `no_std`, no allocation, no `unsafe`, async over `embedded-io-async`. Protocol and cryptography come from `sunset`, see `sunset/HANDOS.md`.

To try it on a PC:

```text
cargo run -p hand-ssh --example ssh -- -p 22 -i KEYFILE user@host
cargo run -p hand-ssh --example ssh -- -J user@jumphost user@host uptime
```

## Use

```rust
let mut c = Client::new((read_half, write_half), time, &mut random, memory, Config::new(host, 22, user))?;
loop {
    match c.next().await? {
        Event::HostKey => match c.check_host_key(&known)? {
            Verdict::Known => (),
            Verdict::New { .. } => if ask(c.host_key()) { c.trust_new_host()? } else { return },
            Verdict::Changed { was } => return warn(was),
            Verdict::Revoked => return,
        },
        Event::RememberHost => store(c.known_host()),
        Event::Key => c.use_key(&key)?,
        Event::Password => c.use_password(&ask_password())?,
        Event::Questions => c.answer(&answers)?,
        Event::LoggedIn => break,
        _ => (),
    }
}
c.open(Open::Shell(terminal)).await?;
// Then await `c.next()` together with key presses, `try_read` on `Data`, `try_write` what was typed
```

`Client` carries one shell, command, tunnel or SFTP service at a time. Use a connection for each terminal, and another for files.

## Algorithms

| | Offered, best first |
|---|---|
| Key exchange | `mlkem768x25519-sha256` and `sntrup761x25519-sha512`, also as `…@openssh.com` (feature `pq`), `curve25519-sha256`, `curve25519-sha256@libssh.org`, with strict key exchange |
| Host key | `ssh-ed25519` |
| Encryption | `chacha20-poly1305@openssh.com`, `aes256-ctr` |
| Integrity | that of ChaCha20-Poly1305, or `hmac-sha2-256` |
| User key | `ssh-ed25519` |

A server that has only RSA or ECDSA host keys can't be reached: the login ends with `NoCommon("hostkey")`.

## Quantum computers

Who records a connection today may read it once there is a large enough quantum computer, unless its keys were agreed on with one of the two methods of the feature `pq`. OpenSSH has the first since 9.9, the second since 8.5. `Client::exchange` says which one is in use, from `Event::HostKey` on, so an application can warn before it sends a password. Host and user keys are still Ed25519: a quantum computer could forge those, but only from the day on when it exists.

Both methods are hybrids: whoever wants to read along must break X25519 too. A server's part of the wrong length, or one that would give an all-zero X25519 secret, ends the connection with `Error::KeyExchange` before a secret is used, and `Client::close` tells the server so, as RFC 10042 and RFC 9941 want it. A damaged part of the right length gives another secret, and the signature of the host fails.

## Memory and code

For ESP32-S3, optimised for size:

| | without `pq` | with `pq` |
|---|---|---|
| Code and constants: session | 210 kB | 238 kB |
| … with SFTP | | 266 kB |
| … with jump hosts and key files too | | 292 kB |
| `Client` | 3.7 kB | 5.5 kB |
| Stack during the key exchange, below the caller of `Client::next` | about 13 kB | **about 37 kB** |

Of the stack 32 kB are ML-KEM's own; sntrup761 needs 20 kB. The large steps run when nothing else that is large is on the stack: it was 55 kB before. What they leave there is wiped.

The code sizes include the elliptic curve, hashes and ciphers, which other parts of the firmware may share. The stack was added up from the frames in the machine code; it is not a measurement on the device. All sessions of one executor share that stack. Whoever can't give it builds with `default-features = false`.

Each connection also needs the buffers in `Memory`: at least 5 kB, better 8 + 4 + 16 kB. They may be in external memory. A jump host takes a second connection and a `Link`.

Reading or writing a key file with a passphrase takes about 10 kB of stack.

## Security

- **`sunset` is young and has had no independent review that we know of,** and neither have the patches and this crate. The primitives come from the RustCrypto and dalek crates, and `sntrup761` from a crate that has not been audited either, see `sntrup761/HANDOS.md`.
- A new host key is only accepted after `trust_new_host`, a changed one only with its fingerprint in `replace_host_key`. A revoked one never. `RememberHost` comes after the server has signed with the key, so an attacker can't plant one.
- `sunset` logs data of the session at level `trace`. The firmware must cap the `log` crate with `release_max_level_debug` or lower.
- A login by questions shows texts of the server. They must look different from the device's own prompts.
- Buffers, session keys, seeds and derived keys are wiped after use. Copies that the compiler makes on the stack are not, and a password typed into the interface is the caller's to wipe.
- The time that someone types is visible to who watches the network, as with other SSH clients before OpenSSH 9.5.

## Tests

`cargo test -p hand-ssh` checks the file formats against files of `ssh-keygen`, and `sntrup761` against published vectors. The tests against real servers start their own, on 127.0.0.1, if they get a folder for that:

```text
HAND_SSH_TEST_DIR=/tmp/ssh cargo test -p hand-ssh --test servers
```

They need `sshd` and `ssh-keygen`, and Python with `paramiko` for password logins, which `sshd` only offers when run by root. `HAND_SSH_TEST_DROPBEAR` can name a folder with `dropbear` and `dropbearconvert`. That server refuses keys below a folder that others may write to, so its files go to `XDG_RUNTIME_DIR` if there is one.

## Not done

RSA and ECDSA keys, certificates, hardware keys, agent forwarding, compression, connections from the server's side, and SFTP versions above 3.
