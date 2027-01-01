# Changes

HandOS has no release yet, so there are no versions here, only days. Each line says where the new thing was seen: on the one real device that there is, or in the simulator on a PC.

This is the short form. The [log for developers](../../docs/STATUS.md) has every change with its numbers, and what is still open.

## 2027-01-01

- **HandOS speaks German and French** if you want: [Settings, Language & region, Language](../../docs/guide/first-start.md#the-language). And the keyboard types ä, é and ß. In the simulator; not yet tried on the device.
- **Home is there 2.5 seconds after switching on,** without any flashing; until now it took 5.4. After an update, a crash or an empty battery the display is still cleaned first. Seen on the device.
- **On the page [Try it](../try/try.html) ghosting is a choice:** a switch under the device shows every picture clean, and the browser remembers it.
- **Maps of whole regions with two commands:** `cargo xtask maps get michigan` downloads and builds one, `cargo xtask maps send michigan` copies it onto the card. Michigan has 191 MB.
- **Backups onto the card, and back again.** One each night, or at once, which took 20 seconds. On the device one came by itself, and going back to one worked: a note written afterwards was gone, all else was there.
- **Telnet in the terminal,** for old equipment in your own network or behind a jump host. In the simulator.
- **Files of another computer by SFTP,** both ways, in the terminal. On the device, with a server in the same network, and with two connections at once.
- **The shell of the device itself** lists folders, shows files and asks the network. On the device.
- **Pictures can be brought closer, turned,** and put on the lock page. On the device.
- **After a crash the device restarts by itself** and keeps the place of the fault. Tried on the device with five that were made on purpose.
- **An event can last several whole days,** and calendars and contacts go in and out as files. The files were tried on the device.
- **Find says how far away a place is,** from you or from the middle of the map.
- **Music shows the words of a song,** puts songs into playlists, and plays them slower or faster with the same pitch. In the simulator; nobody has listened to it on the device.
- **Some twenty faults of the music player are mended,** in what it reads from a card and in the decoders. Its library reads all tags once more the next time it looks for music.

## 2026-12-31

- **A VPN with WireGuard,** on the device, against the WireGuard of Linux on a computer in the same Wi-Fi. While it is down, nothing goes beside it if you want that.
- **HandOS runs in the browser,** on the page [Try it](../try/try.html).
- **Installing from the browser was tried with a real device:** saving what is on it, installing, updating, and bringing the copy back. It is offered with the first release.
- **Messages by Reticulum work on the device,** over Wi-Fi and both ways. One can hold 4,096 bytes, about two pages of a book.
- **The device was in a Wi-Fi network for the first time.** It fetched the time and a map, and opened a terminal on another computer.
- **LoRa heard its first packet** of MeshCore. The radio only listens.
- **Large text** for lists, notes, messages, books and menus, on the device.
- **Light sleep works,** tried for some minutes on a cable. On battery the device now sleeps by itself; how much that saves is not measured.
- **Torn pictures and pale lines** on the e-paper are mended: the data goes to the panel at half the speed, and menus open in another way.
- **Apps as files:** an app in Rune can be saved to the card and opened from there. HandOS first says what it may ask for. Seen on the device.
- **Pages of other people's apps are marked** in the title bar, where no app can draw.
- **SSH keys can be made in the vault.** The form for it did nothing before.
- **Eject and Format** for the card. Formatting was only tried in the simulator.
- **Updates from a file on the card,** in the simulator. They need a release, and there is none.
- **Bluetooth keyboards,** in a special build. Tried on the device with a computer that played a keyboard.
- **Calls and text messages** for the 4G model, in a special build. No device has run it.

## 2026-12-30

- **The LoRa radio listens,** and has no code that could send.
- **The terminal** is on the device.
- **Pictures and long books open on the device:** a book of 10 MB shows its first page in less than 3 seconds.
- **The first sync with a computer,** over USB: a few notes went both ways.
- **Files over USB,** to the card and back, from a computer that you have paired.
- **Switch off** in the power menu.

## 2026-12-26

- **Maps, music, books and files from a real card** on the device. Nobody has listened to the music yet.
- **GPS** heard its first satellites.
- **The guide:** fifteen chapters with pictures.
- **What cannot work yet is hidden** instead of doing nothing.
- **Battery saver,** which comes on by itself at 15 %.
- **Five games:** 4096, Solitaire, Blocks, Bricks and Salvo, in the simulator.
- **A test of the hardware,** part by part, in Settings.
- **A week view** in the calendar, units in the calculator, alarms with names, places on the map.

## 2026-12-25

- **HandOS runs on the device,** at 30 pictures a second, and keeps what you write over a restart.
- **Your own apps:** the editor for Rune, its reference, and apps in Home, on the device.
- **Alarms ring,** by the motor.
- **Time zones** for some 400 places, with summer time.
- **A trash** that keeps things for 30 days.
- **Sync with a computer,** on the PC. The device asks before anything is read or changed.
- **Ways past the lock were found and closed.**
- **The charger gets safe limits first.** Its own are too high for this battery.

## 2026-12-24

- **The first firmware starts on the device** and shows the screens of the design.
- **On the PC:** calendar, contacts, tasks and notes, maps from OpenStreetMap, the vault, the terminal, and messages by Reticulum and MeshCore.
