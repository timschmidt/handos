# Install from the browser

The page **Install** of the website puts HandOS on a T-Deck Pro over its USB cable. It can also save all that is on the device, and bring it back. All of it was tried with one device on one computer. There is no release either, so for now it offers nothing to install. Looking at a device, saving and bringing back are there.

## What you need

- A computer with Chrome, Edge or another browser built on Chromium. Firefox, Safari and phones cannot reach the device by USB. There [the command line](../WORKING.md#firmware) is the way.
- A USB cable that carries data, without a hub.
- A charged battery. The present HandOS does not charge it.
- For the first installation, half an hour with the device beside you. On the device that was tried, saving took seven minutes, a first installation two, an update a little more, and bringing the copy back one and a half.

While the page works, no firmware runs on the device that could look after the battery. Do not leave it alone in this state, and start it again as soon as you are done. For how long it may stay so, nobody has measured.

## The first installation

1. Put the cable in and press **Connect**. The browser shows a list: choose **USB JTAG/serial debug unit**. The screen of the device stands still from now on.
2. The page says what is on the device. Say which model you have. HandOS was tried on V1.1 with sound output only.
3. **Save**. The file holds all 16 MB, with the maker's firmware. Store it, and then choose the stored file on the page: it reads the file again and compares it, and installs nothing before. It can hold passwords: keep it where nobody else reads it.
4. Tick what is asked and press **Replace everything and install**.
5. **Start the device**.

## An update

HandOS has two places for itself. The page writes the new version into the one that is not in use, so what you entered stays, and a new version that fails three times gives way to the one before.

1. A released HandOS keeps its USB port closed. Open **Settings**, **Computers** on the device and leave that page open.
2. **Connect**, then **Update**, then **Start the device**.
3. Let it run for two minutes. Then the new version is no longer on trial.
4. The part that runs your own apps comes last. **Connect** again and press **Install the part for Rune**.

A version that is not newer needs an extra tick: it may not read what a newer one has stored.

## Bringing the maker's firmware back

**Connect**, choose the file you saved, and press **Bring back**. The page checks that the file is whole and from this device. For the copy of another device, or a file from another program, it asks once more. Everything of HandOS is gone afterwards.

## If the device does not answer

Bring it into the loader by hand: put the cable in, hold **BOOT** (the side key), press and release **RST**, release **BOOT**. Then press **It is in the loader already**. Where RST sits, and whether you can reach it with the case closed, the maker does not say and we do not know.

## If it breaks off

Put the cable in again, connect, and repeat the last step. What is written already is found and not written twice.

- During an update the version you have is not touched, and the device starts with it.
- During a first installation, or while a copy is brought back, the device may not start for the moment. The loader is part of the chip and cannot be erased, so you can always go on.
- If you closed the page in the middle of a first installation, choose the stored file under **I have a file of this device from before**.

## A file of your own

The page also takes a firmware that you have built. Nobody has checked it, so it needs an extra tick. It has to be the image that `espflash save-image` makes. One that does not set the limits of the battery's charger is refused.
