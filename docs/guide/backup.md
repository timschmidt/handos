# Backup, sync and the trash

## What there is today

The device cannot make a backup of itself yet. The sync with a computer has worked on the device with a few entries made for the trial, but not yet with those of somebody who uses it. Until then:

- Do not keep the only copy of anything important on the device.
- Copy the card with a computer now and then. Take it out for that. Maps, music, books, pictures and tracks are ordinary files on it.
- Write the few things that must not be lost on paper too, above all the recovery code.

The rest of this part tells how the sync works.

## The sync

A program for the computer, `handsync`, keeps calendar, contacts, tasks and notes in a folder of ordinary files that other programs can read as well. Both sides may change something in between. If both changed the same entry, both versions are kept. Each sync makes a backup first.

1. On the device: **Settings**, **Computers**, **Pair…**. It shows a code of six digits.
2. On the computer: `handsync pair FOLDER`, and type the code there. If it finds more than one device, name the port before the folder. The code is good for one try.
3. From then on: `handsync`.

![The code](../../design/screens/64c-pair.png)

The device asks each time: first whether the computer may read, then, with the numbers, whether it may change something. **No** is always the choice that needs no thinking.

![The question](../../design/screens/64-sync.png)

| Command | What it does |
|---|---|
| `handsync --dry-run` | Shows only what would be done |
| `handsync backups` | Lists the backups |
| `handsync restore BACKUP` | Puts back what the device lacks |
| `handsync export BACKUP FOLDER` | Writes a backup as ordinary files |
| `handsync put FILE... --to /Music` | Copies files onto the card |
| `handsync get --list /Music` | Shows what is in a folder of the card |
| `handsync get /Music/Song.mp3 --to DIR` | Copies files of the card to the computer |

With a slow disk or many files a sync can take minutes. `handsync` shows how far it is, and the device waits as long as something is being done on the computer; it may lock itself meanwhile, which ends the sync. If a sync breaks off, run `handsync` again: nothing is lost, and what was done by then, the backup too, is not done again.

Private notes come along only if you allow it, and they can then be read on the computer by anybody who uses it. The vault, messages, settings and your own apps are not in the sync.

## Files for the card

`handsync put` copies files from a paired computer onto the card, so that it can stay in the device. The device says how many they are, how large and into which folder, and copies nothing before you allow it.

![The question](../../design/screens/64i-files.png)

- A file shows up only when all of it is there. If the line breaks off, it has to be sent again from its beginning.
- A file whose name is taken is left out, and `handsync` says so. With `--replace` the old one goes to the trash of the card instead, and the question says how many will. Folders, recordings and tracks are never replaced.
- Files that you have allowed go on coming while the device is locked. **Settings**, **Computers** shows how far they are, and **Stop** ends it.

## Files from the card

`handsync get` copies files the other way, one by one or several. `handsync get --list` shows the names in a folder first. The device asks before each of them.

![The question](../../design/screens/64l-recordings.png)

- Each folder has a question of its own, so nobody gets recordings or tracks with a yes that was meant for music.
- Locking the device ends it, also when it locks by itself after 15 minutes. What had come whole stays on the computer.
- A file that is there already on the computer is replaced only with `--replace`.
- With a slow disk `handsync` can still be busy when the device is done. Wait until it says `copied` for each file.
- The device's own folder, `/.handos`, cannot be read or written this way.

If the device does not answer, unlock it and open **Settings**, **Computers**. A question that nobody answers within two minutes counts as a No. After a transfer that broke off, the device can take up to a minute before it answers again; `handsync` waits for that and says so.

4 MB take some 20 seconds, either way.

## Trash

What you delete stays for 30 days: events, contacts, tasks, notes, your apps, and files of the card.

![The trash](../../design/screens/88b-trash.png)

Right after deleting, a line at the bottom offers **Undo**. Later: **Settings**, **Storage**, **Trash**.

| Keys | What they do |
|---|---|
| `sym` `R` | **Restore**: back to where it was |
| `sym` `T` | **Delete for good** |
| `sym` `E` | **Empty trash** |

Files from the card stay on the card, so deleting them frees no room until they leave the trash. Entries of the vault never go to the trash.

A very large file takes a while to go for good. The page says **Deleting…** then, and everything else goes on.

A file that was deleted for good can sometimes still be found on the card with special programs. HandOS does not overwrite it.
