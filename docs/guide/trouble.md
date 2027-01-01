# When something goes wrong

## The screen shows shadows of old pages

That is e-paper. Open the quick panel, hold `sym` for it, and press **Clean**.

## The device does not answer

Wait half a minute: if HandOS hangs, it restarts by itself. What you typed before is kept.

If that does not help, hold the key at the side for two seconds and choose **Restart**. If even that does nothing, ask before you try anything that writes to the device: what is on it may still be saved.

## An app was closed

![An app has stopped](../../design/screens/14-crash.png)

**Reopen** starts it again. The page lists some numbers for a report; it holds no messages, contacts or positions. For one of your own apps, the page says in which line it was. **Save to card** writes the same lines into the folder `HandOS` of the card, as `crash-01.txt` and so on, for you to send to somebody or not: the version of HandOS, what kind of error it was, and the place in the program, and nothing of yours. HandOS itself sends it nowhere.

The place is written as numbers. Only the file `handos` from which that very build was made turns them into names: the report says which build and which image it was. If you have built HandOS yourself, keep `fw/target/xtensa-esp32s3-none-elf/release/handos` for as long as you use that build.

If it happens every time, its data may be the cause: open the menu of the app, **Clear data…**.

## The clock shows no time, or a wrong one

- **--:--** means that nothing has told the time yet. Go to a window or outside, and wait some minutes for GPS.
- **Which time is right?** The clock and the network contradict each other. Look at another clock: **Network's** takes the network's time, **Cancel** keeps yours. It asks once.
- Wrong by whole hours: look at **Settings**, **Date & time**, **Time zone**.
- To set it by hand: on the same page, **Set by**, then **Hand**.

## The Wi-Fi is there, but nothing is fetched

If **Radios** says **no VPN** behind the name of the network, the [VPN](vpn.md#if-it-does-not-connect) is down and lets nothing go beside it. Its page says why. Switch it off there if you want to go without.

## The card is not found

- **No card**: press a key and wait a few seconds. While you use the device it looks for a card every three seconds. If nothing comes, take the card out and put it in again.
- **Ejected**, on the page **Storage**: you have let go of it. Take it out and put it in again, or press **Use it again**.
- **The card cannot be read**: take it out and put it in again. If it stays like that, copy its files with a computer. If nothing on it is needed, **Settings**, **Storage**, **Format…** makes it empty and usable.
- **The card is stuck. Take it out and put it in again.** It stays busy until it loses its power.
- Nothing can be written: some adapters for cards have a small switch that locks them.

## No sound

- Only the audio model has sound, and only through headphones: the board has no speaker.
- **Settings**, **Sound & haptics**, **Model** must be **Audio**.
- **Silent** may be on. Hold `$` to change it.

## The battery is empty too soon

**Settings**, **Power**, **Use by app** shows which app took how much while no cable was in. GPS and Wi-Fi take the most, and the device cannot sleep while one of them is on: switch off what you do not need in the quick panel. **In use** on the same page tells what is on just now and for whom; **On by its switch alone** means that nothing needs it. **History** there shows in which hours they were on.

## I forgot the PIN

Type any PIN. After a wrong one there is a button **Recovery code · sym R**. Without a recovery code what is encrypted is lost. See [The lock and the recovery code](lock.md#the-recovery-code).

## I deleted something

**Undo** at the bottom of the screen, right away. Later it is in the [trash](backup.md#trash).

## Everything reacts to the wrong keys

The title bar shows if arrows or signs are switched on. `alt` once ends it.

## The store

**Not saved: the store is full**: delete some old notes or events, and empty the trash.

**Store error** means that HandOS cannot read its own memory. What you enter then is lost at the next restart. Do not enter anything new, and ask for help before you install or erase something: what is there may still be saved.

## A new firmware

There is no release yet. A new version is built from the source and written by USB; [the notes for developers](../WORKING.md) say how. Once there is one, [the website can install it](install.md). A new firmware is on trial: if it does not start well three times, the older one is back.

**Settings**, **Updates** can take a new version from the website or from the card, but only a build that knows the key of who made it. A build that you made yourself knows none. It says **Cannot install updates**, and offers nothing.

With a build that has a key:

1. **Look now**, with a card in the device. It asks the website of HandOS over Wi-Fi, and looks into the folder `Updates` of the card. The website sees your internet address and nothing else of you. Without Wi-Fi, put the file of the update, whose name ends in `.hup`, into that folder yourself.
2. If there is a new version, the page shows its size and what is new. **Load** brings it onto the card. You can do something else meanwhile. If Wi-Fi goes, it goes on later, where it was.
3. **Install**. Leave the card in and the device on. It takes some two minutes. If the power goes, the version you have stays.
4. **Restart**. The new version is on trial for a minute then, and the one before comes back if it does not start well.
5. Your own apps may need a second part from the same file. HandOS reminds you: go to **Updates** again, **Look now** and **Install**. Until it is there, books have the letters of the menus, and the voice says some words wrongly. If this part breaks off, all but your own apps works. Install it again.

**Look by itself** is off until you switch it on. Then HandOS asks once a day while it is in Wi-Fi, and tells you if there is something new. It loads and installs nothing by itself. **Early versions** also shows those that fewer people have tried.

**Go back to** is there while the version from before the last update still lies in the device. It comes back with a restart, and what you entered stays. What was mended since then is broken again, and your own apps may have to wait for their part.

Never send a USB reset to the device from a tool that offers it. Use **Restart** in the power menu.

## Is a part broken?

**Settings**, **About**, **Hardware test** goes through the parts one by one. A part has passed when it has shown that it works, or you have seen it. **Not tried** says nothing about the part, and **Not available** means that this version cannot test it. What was found is kept. **Save to card** writes it into the folder `HandOS` as `hardware-01.txt` and so on: the version, the model, the day, each part and its result, and which chips answered. It holds no serial numbers and nothing of yours.

## Telling us

Say what you did, what you expected and what came instead. The version and the **Build** stand in **Settings**, **About**. Leave out names, addresses and codes.
