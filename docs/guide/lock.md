# The lock and the recovery code

The key at the side locks the device at once. By itself it locks after five minutes without a key or a touch. The space bar brings up the page for the PIN.

![Locked](../../design/screens/03-lock.png)

How to know the real one: the line at the top is black from edge to edge, with a hand and "HandOS". No app can draw there. Type your PIN nowhere else.

## What is locked, and what is not

| Encrypted with your PIN or passphrase | Never encrypted |
|---|---|
| the vault | calendar, contacts, tasks |
| events, contacts, tasks and notes that you made [private](organiser.md#private) | all other ones |
| SSH keys | settings and saved maps |
| messages and the keys of the mesh | your own apps and their data |
| passwords of Wi-Fi networks, and the keys of the VPN | every file on the card |

What stands at the right cannot be seen on the screen of a locked device. But whoever takes the card out can read it, and whoever copies the memory of the device with a cable can read all of the right side.

## PIN or passphrase

Open **Settings**, **Security**, **PIN**.

![Lock](../../design/screens/81-pin.png)

- **PIN** stops whoever finds the device. Three wrong tries are free; after the fourth it waits 30 seconds, then longer each time, up to an hour. That makes 24 tries a day.
- A PIN does not stop somebody who copies the memory and tries on a computer. Four digits last less than a minute there, six digits an hour, eight digits some days.
- **Passphrase** is six words that HandOS makes for you. It withstands that too. The price is more typing. One that you make up yourself is worth far less than its length suggests.
- **Nothing** leaves all of it open, what is private and the vault as well.

A new PIN is typed twice, and the six words once, from the screen. If there is no recovery code yet, HandOS then offers one. With **Make one** the new lock counts only when you have typed the last four letters of the code; if you leave before that, the lock is as it was. With **Without** it counts at once.

Nothing helps while the device is unlocked in somebody else's hand.

## The recovery code

28 letters, shown once, to be written on paper. It opens the device at once if you forgot the PIN. It does the same for anybody who has both the paper and the device, so keep them apart.

To use it: type any wrong PIN. Beside **Unlock** there is then a button **Recovery code · sym R**. Tap it, or press `sym` and then `R`. Type the 28 letters, and choose a new PIN.

Without a code there is no way back. What is encrypted stays closed for good, and nobody can open it for you. What is not encrypted is still there.

## Two settings to know

**Security** has:

- **Lock after**: how soon the device locks by itself. **Never** is there too, and is not a good idea.
- **Erase after 10 wrong**: ten wrong PINs delete the vault, everything private, and the pairing with computers. Everything else stays: messages, contacts, calendar, notes and Wi-Fi passwords. Think of children, and of your own fingers, before you switch it on. If it has happened, HandOS tells you after the next right PIN: when, how many entries of the vault, how many private ones, and whether computers have to be paired again. What was in the trash counts too. The message comes again until you press **OK**. The lock screen says nothing of it.

## Recorded today, read in twenty years

Whoever can listen on a line can keep what they hear, though they cannot read it now. Some of today's locks would open for a quantum computer. Nobody has one that is large enough, but there may be one within your lifetime. For most people this does not matter. It does if something must still be secret in twenty years.

| What somebody could have recorded | Closed to a quantum computer too? |
|---|---|
| the sync with your computer, and the pairing | yes |
| the terminal (SSH) | yes, if the server can do it too; the device asks you when it cannot |
| https: maps, and what your apps fetch | yes, if the server can do it too |
| the VPN | yes, if it has a [preshared key](vpn.md#the-preshared-key-and-quantum-computers); otherwise no |
| messages by Reticulum, and what MeshCore sends | no. Others have laid down how these work, and we cannot change it alone |
| Wi-Fi itself, between the device and the router | hardly a question of such computers: whoever learns the password of the network can read much of it today |

What lies encrypted in the device is not concerned, as its keys are of another kind and long enough. A short PIN can be guessed without any such computer; that is what the passphrase is for.

An update for HandOS is no secret, but nobody else may be able to make one. So it carries two signatures, one of them of a kind that such a computer does not forge, and the device wants both.

## If the device was out of your hands

Somebody with a cable and a few minutes may have copied its memory, or put in another firmware that writes down your PIN. HandOS cannot prevent or show that. If you have a reason to fear it: write the firmware anew by USB, set up a new lock, and change the passwords themselves, the ones on the web pages. A new PIN alone does not help against a copy that exists already.
