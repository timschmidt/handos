# What is not there yet

HandOS is in development. This page is about the present version, on the device. The [status](../STATUS.md) for developers has every detail.

## What the device does not show yet

HandOS hides what it cannot do, so you will not find these. The pictures in this guide show some of them.

| Not there | What it means for you |
|---|---|
| Messages to the mesh | The LoRa radio listens and never transmits. What it hears for you is in **Messages**, and its sender gets no answer. You can write by [Reticulum](messages.md), over Wi-Fi. |
| Files and large pictures in messages | A message by Reticulum has up to 4,096 bytes, its [picture](messages.md#reticulum-over-wi-fi) counted. Of a small file that comes along only the text is shown; what is larger is refused. |
| **Radio region** | Neither this setting, nor the name on the mesh, new channels, rooms and the way to a node, as that radio does not transmit. It listens where MeshCore is in the United States, on 910.525 MHz; elsewhere it hears nothing. |
| Calls and text messages | Nothing of them is in this version, also on the 4G model: nobody has tried them on a device. See [Phone](messages.md#phone). |
| **Sleep** | No button for it. On battery the device [sleeps by itself](first-start.md#the-battery). |
| **Storage mode…** | Nothing to prepare the device for months in a drawer. |
| **Card reader** | A computer cannot see the card by USB. Take it out. It is written, and waits until it has been tried on a device. |
| **Look by itself** and **Early versions** | No updates in a build without a key, and there is no release yet: see [A new firmware](trouble.md#a-new-firmware). |
| **External keyboard** | What is printed on a [Bluetooth keyboard](keyboards.md). The usual firmware has no Bluetooth. |
| **Send by mesh…** | Nothing can be sent from Files or Notes. |

## There, but hardly tried

These are in the firmware and work in the simulator. On the device they have not run at all, or only for a moment, or something of them has not:

- messages by Reticulum: short and long ones went both ways on the device, with one other program in the same network
- a picture in such a message: it went from one simulated device to another only, and none has come from another program yet
- the [VPN](vpn.md): tried on the device in one Wi-Fi, with a server in the same one; not yet with a server on the Internet
- the terminal: on the device it reached servers in the same network, by password and by a key, also two at a time. Files of a host went both ways, and the shell of the device listed folders, read a file and asked for a name and a web page. Not tried there: a server on the Internet, jump hosts, and snippets
- the music player: it ran, but nobody has listened to it yet. **Lyrics**, **Speed** and **Add to a playlist** have not run there at all
- a card that is put in or taken out while the device runs: it looks for it every few seconds while you use it, and tells you. On the device that was seen once
- **Format…** on the page **Storage**: on the device it was tried up to its second question. **Eject** was tried there
- **Updates**, from the website and from a file on the card, and the way back to the version before. There is no release with a key yet: on the device the page says so, and offers nothing
- [installing from the browser](install.md): tried with a simulated device only, and there is no release to install
- a contact as a QR code: a program on a PC read such codes of every size. No phone has read one from the paper yet
- the recorder: it is there, but nothing has been recorded on the device yet
- fetching a map by Wi-Fi: a small one, 1.3 MB, came whole from a computer in the same network
- the LoRa radio: it listens for others nearby while **LoRa mesh** is on in **Radios**. On the device it has heard one packet of MeshCore so far
- the sync with a computer: it worked with a few entries, see [Backup](backup.md)
- backups onto the card: on the device one came by itself in the night, one was made by hand, and going back to it worked, with few entries. Cuts of the power on the way, another device and the recovery code were tried in the simulator only
- importing and exporting by files on the card: on the device appointments and two contacts went in and out. Tasks, notes and the vault were tried in the simulator only
- private events, contacts and tasks, rules of your own for what comes back, and the apps under **Samples**: in the simulator only
- pictures: on the device they were brought nearer and turned, and one lay on the lock screen. Nobody has done it with two fingers yet
- sleeping by itself on battery: it was tried for some minutes on a cable. Whether a key, a finger and the side key wake it at once, nobody has tried yet
- how long the battery lasts: **Settings**, **Power** works it out from what was measured, but nobody has compared it with a battery that ran empty
- **Battery saver**: whether it comes in time shows only when a battery runs low
- **History** on the page of the battery: on the device it opens, but was still empty
- the parts **Vibration** and **USB** of the **Hardware test**: tried in the simulator only
- **Speak the screen**: nobody has listened to it yet
- whether the GPS finds its place sooner by what it has reckoned itself, and whether the clock goes better once it has measured how wrong it goes
- recording a track, and your position on a map
- [German and French](first-start.md#the-language), and [letters with accents](keys-and-touch.md#letters-with-accents): in the simulator only, and nobody who grew up with either has read them yet
- [files, recordings and messages for Rune apps](rune.md#files-recordings-and-messages): tried in the simulator only
- **Test network** on the page **Wi-Fi**: it has not met a hotel's network yet
- in maps: what is near by its kind, the grids UTM and MGRS, the map for walks, and a GPX file from Files
- the map from the Internet: it was seen in the simulator, with a server on the same computer

## Not on this device

- A light for the screen. The display is paper: read it by daylight or a lamp. Only the keys can shine.

## Not in the firmware

- Charging the battery. It stays off until the reading of the battery's temperature has been confirmed.
- Ogg Vorbis and Opus. **Music** lists such files and says that it cannot play them; MP3, FLAC and WAV play. Nor is there room for FLAC files in very large blocks; most programs make none.
- Bluetooth, in the usual firmware. One that is built with it knows [keyboards](keyboards.md); on the device that was tried with a computer that played one, not with a real one. Phones, headphones and everything else are in none.
- A web browser, so no sign-in on the web page of a [Wi-Fi network](wifi.md#a-network-that-leads-to-a-web-page).
- A VPN over anything but Wi-Fi, more than one at a time, and any other kind than WireGuard.
- Mobile data, and in the usual firmware everything else that needs a SIM card.

## What nobody promises

The lock was looked at closely, and its limits are written down in [Lock](lock.md). Nobody outside of the project has examined it. Do not trust it with something that would harm you if it came out.
