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
| Key exchange | `mlkem768x25519-sha256` (feature `pq`), `curve25519-sha256`, `curve25519-sha256@libssh.org`, with strict key exchange |
| Host key | `ssh-ed25519` |
| Encryption | `chacha20-poly1305@openssh.com`, `aes256-ctr` |
| Integrity | that of ChaCha20-Poly1305, or `hmac-sha2-256` |
| User key | `ssh-ed25519` |

A server that has only RSA or ECDSA host keys can't be reached: the login ends with `NoCommon("hostkey")`.

## Memory and code

For ESP32-S3, optimised for size:

| | without `pq` | with `pq` |
|---|---|---|
| Code and constants: session | 210 kB | 226 kB |
| … with SFTP | | 254 kB |
| … with jump hosts and key files too | | 280 kB |
| `Client` | 3.6 kB | 3.7 kB |
| Stack during the key exchange | about 13 kB | **about 55 kB** |

The code sizes include the elliptic curve, hashes and ciphers, which other parts of the firmware may share. The stack was added up from the frames in the machine code; it is not a measurement on the device. All sessions of one executor share that stack. Whoever can't give it builds with `default-features = false`.

Each connection also needs the buffers in `Memory`: at least 5 kB, better 8 + 4 + 16 kB. They may be in external memory. A jump host takes a second connection and a `Link`.

Reading or writing a key file with a passphrase takes about 10 kB of stack.

## Security

- **`sunset` is young and has had no independent review that we know of,** and neither have the patches and this crate. The primitives come from the RustCrypto and dalek crates.
- A new host key is only accepted after `trust_new_host`, a changed one only with its fingerprint in `replace_host_key`. A revoked one never. `RememberHost` comes after the server has signed with the key, so an attacker can't plant one.
- `sunset` logs data of the session at level `trace`. The firmware must cap the `log` crate with `release_max_level_debug` or lower.
- A login by questions shows texts of the server. They must look different from the device's own prompts.
- Buffers, session keys, seeds and derived keys are wiped after use. Copies that the compiler makes on the stack are not, and a password typed into the interface is the caller's to wipe.
- The time that someone types is visible to who watches the network, as with other SSH clients before OpenSSH 9.5.

## Tests

`cargo test -p hand-ssh` checks the file formats against files of `ssh-keygen`. The tests against real servers start their own, on 127.0.0.1, if they get a folder for that:

```text
HAND_SSH_TEST_DIR=/tmp/ssh cargo test -p hand-ssh --test servers
```

They need `sshd` and `ssh-keygen`, and Python with `paramiko` for password logins, which `sshd` only offers when run by root. `HAND_SSH_TEST_DROPBEAR` can name a folder with `dropbear` and `dropbearconvert`.

## Not done

RSA and ECDSA keys, certificates, hardware keys, agent forwarding, compression, connections from the server's side, and SFTP versions above 3.
