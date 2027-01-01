The lock and the vault of HandOS: `no_std`, no allocation, no hardware knowledge.

# What the lock protects against, and what not

**Sealed** (encrypted, and changes are noticed): vault entries, private records, SSH keys, messages and conversations, mesh keys, the key and the server for Reticulum, Wi-Fi passwords, the keys and the server of the VPN. **Not sealed:** all other records, settings, maps, files on the card. Setup must say so.

| Who | What they get |
|---|---|
| Finds the locked device, types PINs | Nothing in practice. Three tries are free, then waits of 30 s, 1, 5 and 15 minutes, then an hour each: 24 tries a day. Half of all 4-digit PINs take 200 days. |
| Pulls the battery or sets the clock | No advantage. A try is counted in flash *before* it is checked, and a restart begins the wait anew. The time of day is never used. |
| Copies the flash (minutes, with a USB cable) | Everything not sealed at once. What is sealed is as safe as the PIN or passphrase is long; see below. |
| Has the device, returns it | May have replaced the firmware with one that notes the PIN. Nothing here can prevent or show that, because secure boot stays off. |
| Has the device while it is unlocked | Everything. |
| Has it locked but running, with a probe or a freezer | **All messages**, the identities on each network, and the mesh, Wi-Fi and VPN keys; not the vault, private records or SSH keys. |
| Gets the owner to run their app | See "Apps from other people" below. In the worst case everything. |
| Finds an export or a backup | What the passphrase of that file, or the recovery code, allows. |

## What a short PIN is worth against a copied flash

Waits do not help there: the copy is tried on another computer. One core of an ordinary desktop PC (Ryzen 7 5800X3D, measured) needs 4 ms for each try with the settings used here, so all possibilities take:

| | one core | Remark |
|---|---|---|
| 4 digits | 40 seconds | worth nothing |
| 6 digits | 1 hour | worth nothing; minutes with all cores |
| 8 digits | 5 days | hours with a few graphics cards |
| 4 words from the generator | 2,000 years | within reach of somebody with a large budget |
| 6 words from the generator | billions of years | safe |

A passphrase that a person made up is worth far less than its length suggests. **So: a PIN keeps out finders and curious people; only a generated passphrase keeps out somebody who copies the flash.**

**A secret of the device, without burning fuses,** adds little. The chip has a number of its own that can be mixed in ([`lock::NewCode::derive`]). It makes a copied flash useless to somebody who does *not* have the device, for example a flash image sent for a bug report. Whoever holds the device reads that number with the same cable. The price: with a new main board only the recovery code helps. The network address (MAC) must not be used; it is sent over the air. Burning a key into the fuses would force an attacker to make every try on this very device, but without secure boot they can run their own program there, so a short PIN would still fall, only later.

# What stays in memory while locked

- **Vault, private records, SSH keys:** their keys are wiped, and so are open entries and lists, if the caller drops them. The master key and the PIN are gone as soon as unlocking is over.
- **Mesh, Reticulum, Wi-Fi and VPN keys stay,** or the device could not reconnect or receive messages in a pocket. None of them leads to any other key. The key for Reticulum lies in the PSRAM twice, with the conversations and with the connection.
- **The key for messages stays too** ([`keys::Keys::messages`]), so that they can be stored as they arrive. **The lock therefore does not protect messages against somebody who can read the memory of the running device:** all of them, old and new, with names, drafts and the secrets of the owner's identities, with which one can write in the owner's name. On the screen they are hidden, and in a copied flash they are sealed like everything else; that copy shows how many there are, how long each is and when it came.
- **A terminal that is open stays open,** so that a long work goes on in a pocket. The keys of that connection stay in memory, and so does its text, in the PSRAM: what the server has sent, up to the whole scrollback, and with it whatever the owner had it show. Nothing of it is to be seen or typed into until the device is unlocked, but whoever can read the memory reads it, and could go on in the session. The SSH key from the vault is not there: it is wiped as soon as the server has answered to it, and a login that still waits with it ends when the vault is locked. A test on the PC looks for key and password in the memory of the connection; what the compiler for the device leaves where was not looked at. The text is wiped when the owner chooses Disconnect, before a restart, and before the device goes off; when a connection breaks it stays to be read. A crash wipes nothing.
- **After a restart nobody has typed the PIN yet, so nothing sealed works:** no known Wi-Fi network, no VPN (and if one is on, nothing goes beside it), no mesh, no connection to a Reticulum server, and no message is received or stored until the first unlocking. What was sent meanwhile comes only if the sender or the network tries again. The alternative would be to store those keys in the open.
- **Private records** (`hand-pim`): titles, names and hashes of phone numbers are wiped. Its index keeps, for each private record, its number, its kind, its category and its place in flash, for notes also the time of the last change. All of that is readable in a copied flash too.
- **Private alarms** can go on ringing, without a title: number and time of up to 64 of them within the next 30 days stay in memory. Whoever reads the memory learns *when* the owner has private appointments, not which. After a restart they are silent until the first unlocking; the lock screen should say so. Alarms of ordinary events always ring.
- [`keys::Keys::forget`] wipes everything, for switching off or on request. Together with closing the message log (`Messages::close`) this is the lock for a border or a theft, and it costs what a restart costs: no messages until the next unlocking.

# Messages by Reticulum

The server that the owner enters is not trusted, and neither is anybody behind it.

- **It learns** the address of the owner's network, when they are connected, and to which addresses messages go and come, when and how long they are. It cannot read them, or change them unseen. The line to it is not encrypted, so whoever watches that learns the same.
- **No forward secrecy:** single packets are encrypted to the lasting key of the receiver. Who records them and later gets that key reads them. Only what comes over a link has keys of its own.
- **It can hold back** messages, and send old ones again. A repeated one is shown once, as long as it is among the messages that are kept. *Delivered* cannot be forged: the receiver's key has signed it.
- **It can send whatever it likes, as fast as it likes.** Tables have fixed sizes, signatures are checked a few at a time and give way to the terminal, and those who were only heard push out only each other. Strangers who write have at most 16 places, never those of the owner's people, and one notice until somebody has read it. What a flood can still do is use the battery, and push out the messages of other strangers.
- **A name proves nothing.** What somebody announces never replaces a name that the owner gave, and of two with the same name each has the end of the address behind it. The address is the only proof, and it is as good as the way it was passed on.
- **A message whose sender's key is not known** is shown and marked as not checked. Once the key is there, a message with a wrong signature is dropped.

# How sure the wiping is

Rust and the libraries copy data as they like, also onto the stack, and nothing in the language can forbid or list such copies. The ciphers, for example, leave the last block of the plain text there. So after each step the crate overwrites the stack below it, to a fixed depth: 16 KB after Argon2, 8 KB after everything else. That much stack must be free.

**What is checked.** One test measures how deep each step really goes and wants a quarter to spare; another searches the whole memory of the process for keys, codes and contents after each step, with several stack positions and lengths of entries. Both run on a PC. For the device the depth was added up from the compiled code of this crate alone: at most 9.5 KB for Argon2 and 1.9 KB for the rest. The finished firmware is linked with other settings, so this sum is still to be made there.

**What stays uncertain:**

- The depth depends on compiler, settings and library versions. The tests must run again after each change of these, and so must the sum for the device.
- A copy in the part of the stack that belongs to the *caller* is not overwritten, only copies below it. The search would find one on the PC; on the device the compiler may decide otherwise.
- Not covered at all: processor registers, what an interrupt or a change of task has saved of them, the cache in front of the PSRAM, and copies made by drivers, for example of typed keys or of what is on the screen.
- The search finds eight equal bytes in a row, also in the forms that HMAC and SHA-256 use. It does not find shorter pieces, or values from which a key could be worked out.
- No memory dump of the device has been made.

**After locking** the firmware should call [`secret::wipe_stack`] from its main loop, on every stack that handled secrets. That overwrites all of the unused stack, whatever depth the compiled code reached.

# Old copies in flash

Flash is not changed in place: a new version is written elsewhere, and the old one stays until its sector is erased. An old password would then still be there for whoever copies the flash and learns the PIN.

- **Vault entries** (records of kind 5 in `hand-pim`) are therefore overwritten with zeros as soon as they are changed or deleted, just like private records and messages. After a power cut or a failed write the store looks for what is left; do not say "erased" before `Store::remains` says `Gone`. What is in the trash is still there, sealed, until the trash is emptied.
- **The lock** has its own 16 KB, where the old wrapping of the master key goes by erasing the sector.
- **Wi-Fi passwords** are sealed, but lie in a small store beside the settings, which does not overwrite old versions. An old one, also of a network that was forgotten, can stay there for some time; it can only be read with the PIN. The keys of the VPN lie there too, and the same goes for them. Not sealed beside them: whether there is a VPN, whether it is on and alone, and roughly when it was last begun.
- **This holds only on flash like ours:** plain NOR flash, where a second write may turn more ones into zeros. It does not with the chip's flash encryption switched on, nor with flash that corrects errors; the store then notices that the zeros are missing and erases the sector instead. **The overwriting is tested against a model on the PC.** On the real chip only this much was seen: a second write without an erase works.
- Copies of the flash that somebody made earlier are out of reach.

# Apps from other people (Rune)

A Rune app runs in the same memory as the system, and nothing in the hardware is set up to stop it. Only the language and our functions for it stand between. Its authors do not promise that this holds against hostile code, so HandOS must not call it safe.

**Without any fault in the system,** a hostile app has what it was allowed. The dangerous part is the combination: reading contacts, notes, position or microphone *and* the network means they can leave the device. It can also draw a page like that of the PIN, all but the line at the top, read what the owner has copied, and use up the battery.

**With one fault in Rune or in our functions,** it reaches everything in memory and in flash:

- while unlocked, all keys, so the whole vault, private records, SSH keys and messages;
- while locked, messages, mesh and Wi-Fi; and it can wait for the next PIN, from which follows the rest;
- the firmware itself. Without secure boot it can replace it, and then removing the app does not help.

**What the owner should do** before running an app that somebody else wrote:

1. Read its source; it is always there. If that is too much, run it only from people you would lend the unlocked device to.
2. Refuse what it does not need, above all the network together with anything personal.
3. Make a backup, and lock the device first.
4. Type the PIN only where the line at the top is black from edge to edge and has the hand.
5. If it seems to have been hostile: write the firmware anew over USB, set up a new lock, and change the passwords and SSH keys themselves. A new PIN alone is not enough, because the master key stays the same.

**The way in is a file on the card,** which the owner opens in Files (`crates/hand-system/src/rune/courier.rs`). Neither the mesh nor the network brings one. What is typed or pasted into the editor counts as the owner's own, whoever wrote it.

- The file is hostile until the owner has decided. It is read whole into a buffer of fixed size, then checked: size, format, a checksum, names, and characters in the text that cannot be seen. The checksum finds damage, not forgery.
- It is stored to be read, but it cannot run, wake or be taken as one's own before Keep, and Keep does not start it. Whatever else leads away from its page deletes it, and so does a restart.
- **A file proves nothing about its author.** "The same app" rests on the identity that the file itself says. So a forged one can ask to replace an app that came from a file before. The question names the one that goes and says that the new one gets its data; it gets no permissions. It cannot replace an app that the owner wrote, or one whose author was proven.

**What is built,** and tested in `crates/hand-sim/tests/programs.rs`, `strangers.rs` and `app_files.rs`:

- **No owner's keys while such an app runs.** Before it starts, the vault and the private notes are closed and the clipboard is wiped; after it, the clipboard once more. It gets no private records, whatever is allowed. This costs one PIN afterwards.
- **No PIN is compared or set while it runs,** also while it runs without a screen. The PIN page ends it first.
- **It says whose it is.** The line at the top is drawn by HandOS on every page, and a drawing cannot reach it: it begins with the name that the app has in the launcher, in a white tab with a person. HandOS itself has a line that is black from edge to edge wherever it asks: lock, codes, alarms, questions, permissions. `crates/hand-sim/tests/strangers.rs` has apps that try to look like it, and compares the pixels.
- **Names that deceive are refused** (`hand_apps::name_trouble`): those of our apps and pages also with other letters that look the same, accents, signs or a number, words of two alphabets, and characters that cannot be seen. A name that is only similar, such as "Setings", passes, and has the person like all others.
- **It can always be left:** holding `sym` `⌫`, holding the title, and the side key work whatever the app does, also in an endless loop or with questions without end. After the lock it does not come back by itself.
- **Where it came from stays known,** through changes, copies and "Make it mine", which asks first. A newer edition wakes by nothing before its owner has started it.

**What is open,** in order of worth:

1. **The sign helps only an owner who looks.** Whoever types the PIN into a white tab gives it away; the app can store it, and send it if it may use the network.
2. **Rune's memory is not wiped after such an app.** What it saw may lie there until something else needs the room, or until Rune starts anew.
3. **For apps that the owner does not trust at all:** also [`keys::Keys::forget`] and radios off, so that there is no key in memory and nothing leaves the device while the app runs; and a restart after it, which removes whatever is only in memory.
4. **Later:** the chip has a permission controller that can refuse memory and peripherals to a part of the program. Espressif separates programs with it on the ESP32-C3. It was tried here and dropped for now, as it would need our own handling of exceptions throughout the system (R.3 in `docs/PLAN.md`). It would be the only real wall.

Nothing of this but the last stops an app that breaks out and changes the firmware. It limits what such an app finds before the owner types the PIN again.

An app that the owner wrote on the device needs none of this.

# Other things worth knowing

- **PIN off:** the master key lies in flash in the open, and sealing protects nothing. Switching a PIN on later erases that copy, but whoever copied the flash before keeps the key.
- **Changing the PIN** wraps the same master key anew and erases the old wrapping, so nothing has to be encrypted again. A copy made *before* still opens with the old PIN, and its key fits later data too. After a theft of such a copy: export, set up anew, import, and change the passwords themselves.
- **The time decides which certificates are good,** and nobody signs what time servers say. The first time after the battery was empty is taken from them, so whoever runs the Wi-Fi of that moment can choose it, but not before the day of the firmware. Afterwards they can move the clock by a minute at each answer; what is farther off is for the satellites or the owner to decide (`hand_system::clock`).
- **Forgotten PIN:** without a recovery code everything sealed is lost, for good. With one (28 letters, 128 random bits) it opens at once; whoever finds the paper and the device can do the same. An export with its own passphrase, kept elsewhere, is the other way.
- **Backups** of sealed records open on another device only together with [`lock::Lock::backup`], which needs a recovery code to exist. A copy of the lock's flash must not go to the card: it could be attacked through the PIN. The backups of the device keep to that: a file has the sealed stores, that half if there is one, and a tag ([`stamp`]) by which the device knows its own. The tag comes from a key of its own and opens nothing. Whoever changes the open part of a file cannot make the tag, but on a device with another lock nobody can check it: there a backup is as good as the hands it came from. [`lock::Lock::adopt`] takes over the master key of a backup with its recovery code, and then the new device and the old one, if it still exists, share that key.
- **Going back in time:** whoever can write the flash can put an old copy back, also of the count of wrong tries. An old entry in place of a new one is not noticed. A removed sync computer or an old password can come back this way. (Erasing after too many wrong tries removes the paired computers too.) Only a counter outside the flash could tell, and the device has none.
- **What sealed data shows:** how many entries there are, when they changed, which are SSH keys, their sizes in steps of 64 bytes, and whether the lock takes a PIN or a passphrase.
- **The building blocks** are the RustCrypto crates. `chacha20poly1305` has had a published security audit. The documentation of `argon2`, `blake2`, `sha2`, `hmac` and `hkdf` names none; they are widely used and are checked here against published vectors.
- **Random numbers** must come from the hardware generator while its entropy source runs; [`Random`] can refuse. New keys are refused if it repeats itself or gives one value only.
