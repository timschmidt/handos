# Calculator, clock, files, vault, sensors, terminal

## Calculator

For sums as you would write them: `12 × (3 + 4)`. The tape above keeps the last ones. The choice at the lower right leads to two more pages.

![The calculator](../../design/screens/60-calculator.png)

Digits need no `alt` here, and `⏎` gives the result.

| Keys | What they do |
|---|---|
| `⏎` | The result |
| `⌫` | Deletes the last sign |
| `sym` `D` | **Degrees** |
| `sym` `R` | **Radians** |
| `sym` `P` | **Digits…**: two or four places, or all digits |
| `sym` `M` | **Clear memory** |

**Hex** counts with whole numbers and shows each in four bases at once, for those who program.

**Units** shows one value in every unit of its kind: length, mass, temperature and nine more. The arrows left and right change the kind, up and down the unit that you type in.

![One length in all units](../../design/screens/60c-calculator-units.png)

## Clock

Four pages: **World**, **Alarm**, **Timer** and **Watch**. Swipe sideways to change, or press the arrow left or right. Among the lengths of the timer the arrow first goes to the end of the row, and then to the next page.

![Alarms](../../design/screens/61b-alarms.png)

Alarms and the timer ring while the device is locked. Up to eight alarms can have a name and a choice of days each; the space bar switches the chosen one on or off. They ring on the audio model through the headphones only, because the board has no speaker. The motor buzzes on both.

| Keys | What they do |
|---|---|
| space | Switches an alarm on or off |
| `sym` `N` | **New alarm**, on the page **Alarm** |
| `sym` `T` | **Delete alarm** |
| `sym` `N` | **Add a city**, on the page **World** |
| `sym` `U` | **Move up**, for a city |
| `sym` `D` | **Move down** |
| `sym` `T` | **Delete city** |

For a timer of any length choose **Other…** and type minutes, or hours and minutes like `1:30`.

## Files

For everything on the card: open, copy, move, rename, delete.

![Files](../../design/screens/62-files.png)

To copy a file: go to it, press `sym` `C` for **Copy**, open the folder where it should go, and press `sym` `V` for **Put here**. To move it, start with `sym` `X` for **Move**. If the name is taken, the copy gets a number. Copying goes on while you do something else.

| Keys | What they do |
|---|---|
| `⏎` | Opens the file or the folder |
| `sym` `W` | **Open with…**: another app, or any file as text or as a note |
| `sym` `C` | **Copy** |
| `sym` `X` | **Move** |
| `sym` `V` | **Put here** |
| `sym` `N` | **New folder** |
| `sym` `E` | **Rename…** |
| `sym` `T` | **Delete**: it goes to the trash |

Letters look for a name. If something could not be copied or moved, HandOS says which file and why.

On a full card there is no room to note what was deleted, so the trash cannot take it. HandOS asks then whether it may delete for good, without a way back.

A file that ends in `.ics`, `.vcf` or `.csv` brings appointments, contacts or tasks: see [Import and export](organiser.md#import-and-export).

A file that ends in `.rn` is an app. HandOS shows what it can ask for before you keep it: see [Rune](rune.md#apps-from-other-people).

The choice at the lower right changes between **Card** and **Inside**. What lies inside belongs to HandOS and can only be looked at.

While a map is being downloaded, its unfinished file and the folder `Maps` cannot be moved, renamed or deleted here. **Maps** itself can stop it.

Files were copied, renamed and deleted on the device, but not many yet. Keep the originals of what matters.

## Vault

For passwords, one-time codes and SSH keys. Everything in it is encrypted, if there is a PIN or a passphrase.

![The vault](../../design/screens/63-vault.png)

**Codes** are the six digits that change every 30 seconds. To add one, choose **New** and type the secret that the web page shows, or its whole line that begins with `otpauth:`. Such a secret has at least 16 letters; HandOS says so if yours is shorter. **Logins** hold a name and a password, and the button beside the password makes a new one. **Keys** are for SSH.

`⏎` on a code copies it for one minute.

| Keys | What they do |
|---|---|
| `⏎` | Copies a code, opens a login |
| `sym` `N` | **New** |
| `sym` `O` | **New secret note** |
| `sym` `E` | **Edit** |
| `sym` `T` | **Delete entry** |
| `sym` `X` | **Export…** |

**Export…** writes the whole vault, SSH keys too, into one file on the card. It is sealed under a password of its own, which has nothing to do with your PIN: type one of at least ten letters, or let **Suggest** make one of six words. Write it down. Nobody can find it out again, and whoever has the file can try passwords for as long as they like, so a short one is a bad one.

![Export of the vault](../../design/screens/63d-vault-export.png)

To bring it into this or another device, open the file, which ends in `.hve`, in **Files**, and type that password. HandOS reads all of it, says how many entries are new, and stores them when you choose **Import**. What is there already stays as it is: an entry of the same name with another password in it comes as a second one. On a computer the program `crates/hand-vault/tools/open_export.py` of the project opens such a file; what it shows is then open for anybody there.

A deleted entry does not go to the trash. You can take it back for a moment only. The vault locks itself after a minute without a key; **Settings**, **Security**, **Lock vault** changes that. What the lock is worth stands in [its own chapter](lock.md).

One-time codes need the right time. If a page refuses them, look at the clock.

## Sensors

Shows what the device feels: **Motion**, **Steps**, **Light** and **Radio**. **Hold** stops the picture. A sensor that your board does not have, or that is not read yet, says so.

![Sensors](../../design/screens/65-sensors.png)

## Terminal

For work on another computer by SSH. It needs a Wi-Fi network: join one in Settings first.

![Hosts](../../design/screens/52-ssh-hosts.png)

**Hosts** lists the computers that you reach. **New host** asks for the address, the user, and how to log in:

- with a password, which is asked for each time and never kept;
- with a key from the vault. Make one there, and put its public half on the other computer, into `~/.ssh/authorized_keys`.

Some computers are reached only through another one. Add that one first. Then, on the page of the other, choose it in place of **Via: none**, beside the port. The device logs in to both, and asks for each by its name. The jump host sees neither your password nor what you type. One jump host is possible, not several in a row.

The first time the device shows the key of the host. Compare it: on the other computer, `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` prints it. If the host shows another key one day, the device stops. That happens after a new installation, and also if somebody is in between.

Somebody can record a connection today and read it years later, when there are large quantum computers. Newer SSH servers prevent that, OpenSSH from version 9.0 on, and the terminal uses it by itself. With an older one it stops before a password or key is used:

![Not quantum-safe](../../design/screens/53b-old-exchange.png)

`Enter` cancels. **Connect** goes on this once, and with **Do not warn for this host** ticked also from then on; its page has a switch that brings the warning back. Better is a newer OpenSSH on that computer. That page opens with `sym` `E`, **Edit**, in the list of hosts. It names what the last connection used: `mlkem768x25519-sha256` and `sntrup761x25519-sha512` are safe, `curve25519-sha256` is not. The warning is about recordings only: nobody can read along today.

In the terminal the menu has:

| Key | What it does |
|---|---|
| `sym` `W` | **On its side**: 80 columns instead of 40 |
| `sym` `C` | **Copy** what is marked, or what is to be seen. Hold a word to mark it. |
| `sym` `V` | **Paste** |
| `sym` `K` | **Columns…**: 40, or 30 in large letters, or 48 in small ones |
| `sym` `P` | **Snippets**: lines that you type often |
| `sym` `S` | **To** the other connection. Its name stands behind it. |
| `sym` `H` | **Hosts** |
| `sym` `D` | **Disconnect**. The text goes with it. |

Slide a finger down to read what has gone by.

A snippet is typed into the terminal when you choose it, and nothing runs before you press `Enter`. Up to 12 are kept. They are not encrypted, so no password belongs there.

Two connections can be open at a time, to two hosts or to the same one, and one of them can be for files. In the list of hosts `Enter` leads back to one that is open, and `sym` `L`, **One more shell**, opens a second one there. For a third, disconnect one first. Each keeps some 1,000 lines of what has gone by.

They go on while the device is locked, and nothing of them is to be seen until you unlock. If the Wi-Fi goes, a connection ends and says so, also if your last typing may not have arrived; `Enter` connects again. What runs on the other computer usually ends with it, unless you started it in `tmux` or `screen` there.

### Old equipment by Telnet

Some switches, printers and boxes know no SSH. On the page of such a host, press **Log in by** and choose **Telnet, unprotected**. The usual port is then 23, and user and command go away, as the host asks for what it wants.

Telnet protects nothing: everybody on the way can read and change all of it, your password too, and nobody proves to be the right host. The first line in the terminal reminds you. Use it only in your own network, or behind a jump host: then the way to that one is protected, and only the last piece is not.

There are no files of such a host, and it cannot be a jump host itself.

### The shell of the device

**This device** in the list of hosts is a small shell of HandOS itself. It needs no login. It only reads: nothing in it changes or deletes anything.

| Command | What it does |
|---|---|
| `ls`, `cd`, `pwd`, `cat` | the files on the card. `cat` shows texts only. |
| `status` | version, battery, card, Wi-Fi, time |
| `radio` | what Wi-Fi, Bluetooth, LoRa and GPS are doing |
| `log` | what has failed, if the device restarted after a fault. The same as on the page about it. |
| `dns example.org` | the address of a name |
| `tcp example.org 22` | whether somebody answers there, how fast, and what they say first |
| `http example.org/page` | what a web server says about a page, without encryption (no `https`) |
| `help`, `clear`, `exit` | |

`Ctrl` `C` stops what runs, and the arrows bring back the last four lines. When the device is locked, what runs stops too. There is no `ping`.

### Files of a host

In the list of hosts, `sym` `F`, **Files**, shows the files of that computer in place of a shell. It asks the same questions on the way in.

![Files of a host](../../design/screens/54-host-files.png)

`Enter` or a tap opens a folder, and `backspace` or a tap on the path goes one up. On a file the same does what the button says: **Download** copies it to the card, into the folder `Downloads`. Nothing there is replaced; a second one gets a number.

To send a file, choose **Copy** for it in **Files** on the device, then go back to the host and choose **Put here**. If the host has one of that name, the device asks first.

| Key | What it does |
|---|---|
| `sym` `V` | **Upload a file**, which leads to Files, or **Put here** |
| `sym` `X` | **Stop** |
| `sym` `N`, `E`, `T` | **New folder**, **Rename**, **Delete**. The host has no trash: what you delete there is gone. A folder goes only if it is empty. |

One file at a time is on its way, and a line below the list says how far it is. You can use other apps meanwhile, and lock the device. If the connection breaks or you stop it, no half file is left under the name; what has come waits, and if you choose the same file again, it goes on from there. That holds for the last one that was not finished, and not if the file has changed meanwhile.

What does not work: computers that have no host key of the kind Ed25519, names that end in `.local`, and addresses of IPv6.
