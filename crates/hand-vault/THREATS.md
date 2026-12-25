The lock and the vault of HandOS: `no_std`, no allocation, no hardware knowledge.

# What the lock protects against, and what not

**Sealed** (encrypted, and changes are noticed): vault entries, private records, SSH keys, mesh keys, Wi-Fi passwords. **Not sealed:** all other records, settings, maps, files on the card. Setup must say so.

| Who | What they get |
|---|---|
| Finds the locked device, types PINs | Nothing in practice. Three tries are free, then waits of 30 s, 1, 5 and 15 minutes, then an hour each: 24 tries a day. Half of all 4-digit PINs take 200 days. |
| Pulls the battery or sets the clock | No advantage. A try is counted in flash *before* it is checked, and a restart begins the wait anew. The time of day is never used. |
| Copies the flash (minutes, with a USB cable) | Everything not sealed at once. What is sealed is as safe as the PIN or passphrase is long; see below. |
| Has the device, returns it | May have replaced the firmware with one that notes the PIN. Nothing here can prevent or show that, because secure boot stays off. |
| Has the device while it is unlocked | Everything. |
| Has it locked but running, with a probe or a freezer | The mesh and Wi-Fi keys from memory; not the vault, private records or SSH keys. |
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
- **Mesh and Wi-Fi keys stay,** or the device could not reconnect or receive messages in a pocket. Neither leads to any other key.
- **After a restart nobody has typed the PIN yet, so nothing sealed works:** no known Wi-Fi network, no mesh, until the first unlocking. The alternative would be to store those keys in the open.
- **Private records** (`hand-pim`): titles, names and hashes of phone numbers are wiped. Its index keeps, for each private record, its number, its kind, its category and its place in flash, for notes also the time of the last change. All of that is readable in a copied flash too.
- **Private alarms** can go on ringing, without a title: number and time of up to 64 of them within the next 30 days stay in memory. Whoever reads the memory learns *when* the owner has private appointments, not which. After a restart they are silent until the first unlocking; the lock screen should say so. Alarms of ordinary events always ring.
- [`keys::Keys::forget`] wipes everything, for switching off or on request.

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

# Other things worth knowing

- **PIN off:** the master key lies in flash in the open, and sealing protects nothing. Switching a PIN on later erases that copy, but whoever copied the flash before keeps the key.
- **Changing the PIN** wraps the same master key anew and erases the old wrapping, so nothing has to be encrypted again. A copy made *before* still opens with the old PIN, and its key fits later data too. After a theft of such a copy: export, set up anew, import, and change the passwords themselves.
- **Forgotten PIN:** without a recovery code everything sealed is lost, for good. With one (28 letters, 128 random bits) it opens at once; whoever finds the paper and the device can do the same. An export with its own passphrase, kept elsewhere, is the other way.
- **Backups** of sealed records open on another device only together with [`lock::Lock::backup`], which needs a recovery code to exist. A copy of the lock's flash must not go to the card: it could be attacked through the PIN.
- **Going back in time:** whoever can write the flash can put an old copy back, also of the count of wrong tries. An old entry in place of a new one is not noticed.
- **What sealed data shows:** how many entries there are, when they changed, which are SSH keys, their sizes in steps of 64 bytes, and whether the lock takes a PIN or a passphrase.
- **The building blocks** are the RustCrypto crates. `chacha20poly1305` has had a published security audit. The documentation of `argon2`, `blake2`, `sha2`, `hmac` and `hkdf` names none; they are widely used and are checked here against published vectors.
- **Random numbers** must come from the hardware generator while its entropy source runs; [`Random`] can refuse. New keys are refused if it repeats itself or gives one value only.
