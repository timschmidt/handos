# Security

## Reporting a hole

Please do not open a public issue for it. Report it in private on GitHub: [**Security**, **Report a vulnerability**](https://github.com/timschmidt/handos/security/advisories/new). Only you and those who look after HandOS can read that. If GitHub does not offer it, open an issue that says only that you have found something, and wait for an answer there.

Say what somebody could do with it, how you got there, and with which version. A test or a file that shows it helps more than anything else. Leave out what belongs to others.

HandOS is made by few people in their own time. So nobody promises a day, but a hole goes before everything else. Once it is mended, the change and the release name it, and you too if you like. There is no money for reports.

Only the newest version is mended. Until the first release that is the branch `main`.

## What is protected

| | |
|---|---|
| A locked device in the hands of somebody else | The vault, what you made private, messages, SSH keys, passwords of Wi-Fi and the keys of the VPN are encrypted with the PIN or passphrase. After three wrong tries each next one takes longer. |
| Connections | The terminal and https check who is at the other end. Both, the sync with a computer, and a VPN with a preshared key also hold against somebody who records today and has a quantum computer one day, if the other side can do its part. |
| Updates | A released firmware takes only what carries both signatures of the release. |
| The LoRa radio | The firmware has no code that sends. |
| Apps in Rune | They get what you allow, and never the vault. No app can draw the line at the top of the screen. |
| Files, cards, servers, other devices on the air | What they send may be damaged or hostile. Each reader has limits, and is tested with random input. |

## What is not

These are known. They need no report, but ideas are welcome.

- **Calendar, contacts, tasks and notes that are not private, settings, your own apps and every file on the card are not encrypted.** Whoever takes the card, or copies the memory with a cable, reads them.
- **A short PIN does not hold against a copy of the memory.** Four digits last less than a minute on a PC. A generated passphrase holds.
- **Whoever had the device in their hands can have put in another firmware.** The secure boot of the chip stays off, as switching it on cannot be undone.
- **While the device is unlocked, all of it is open** to whoever holds it.
- **Rune is no wall.** A fault in it, or in what HandOS offers to apps, can give an app everything. Run only what you have read, or what comes from somebody you trust.
- **Reticulum and MeshCore** have fixed rules, without protection against quantum computers and with single messages that a stolen key opens afterwards.
- **A firmware that you build yourself** has a console on the USB port that reads and writes everything. It is for the bench.
- **Nobody from outside has examined HandOS.** Do not trust it with something that would harm you if it came out.

In plain words, for the owner of a device: [The lock and the recovery code](docs/guide/lock.md). In full, with what each attacker gets: [THREATS](crates/hand-vault/THREATS.md).
