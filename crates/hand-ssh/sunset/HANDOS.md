# sunset, with changes for HandOS

This is the SSH library [sunset](https://github.com/mkj/sunset) (0BSD licence, see `LICENSE`): the `src` folder of its main branch at `5f433a7`, 48 commits after release 0.6.0, with the patches in `../patches` applied. `Cargo.toml` is ours and names only the features in use. `.rustfmt.toml` is upstream's, so that formatting changes nothing here.

The patches are written to be sent upstream, one topic each, with tests, in the form that `git am` takes:

| Patch | Why we need it |
|---|---|
| 1 | Fixes a wrong comparison that panics in debug builds and gives the server an endless window in release builds. |
| 2 | The window grew by 14 to 18 bytes with every packet, so a slow reader was sent more than it had room for. |
| 3 | Tunnels for jump hosts, and to learn that the server refused a channel, terminal or command. |
| 4 | Logins by questions, the only kind that many servers offer. |
| 5 | Terminal modes, such as the code of the backspace key. |
| 6 | Larger windows with credit given by the application, keep-alive, and events that wait for a person. |
| 7 | Random numbers from the caller, and refusal of an all-zero X25519 result as RFC 8731 demands. |
| 8 | Fixes the loss of a packet that arrives right after an event. |
| 9 | A key exchange that fails must be answered with a disconnect message, which could not be sent then. |
| 10 | The key exchange of OpenSSH before 9.9, and less stack for both that withstand quantum computers: 32 kB instead of 55. |
| 11 | To warn about servers that have neither. |

They have not been sent. If a release contains them, delete this folder and depend on that release.

To move to a newer upstream version: `git am` the patches onto it, run its tests, copy `src` here, run the tests of `hand-ssh`.
