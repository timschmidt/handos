# Backup, sync and the trash

## What there is today

The device makes backups onto its card and can go back to one. Both have worked on the device with a few entries; what happens when the power goes at any step is tried in the simulator only. The sync with a computer has worked on the device with a few entries made for the trial, but not with those of somebody who uses it. Until then:

- Do not keep the only copy of anything important on the device.
- Copy the card with a computer now and then. Take it out for that, or the backups on it are lost together with the device. Maps, music, books, pictures and tracks are ordinary files on it, and no part of a backup.
- Write the few things that must not be lost on paper too, above all the recovery code.

## Backups on the card

**Settings**, **Backup**. With **Every night** HandOS makes one each night from 3:00 on, if the device has lain still for five minutes, is on a charger or has 30 % left, and neither plays nor records. **Back up now** makes one at once. It takes about half a minute, and the card has to stay in.

![Backups](../../design/screens/88f-backup.png)

- A backup is one file in the folder `HandOS/Backups` of the card. It has everything that lies in the device itself: calendar, contacts, tasks, notes, vault, messages, settings, networks, hosts, games and your own apps.
- HandOS keeps those of the last 7 days and one for each of the 4 weeks before, the last 4 that were made by hand, and the last 2 that it made before a restore. Those of other devices it never deletes.
- A new one counts only when it is whole. Until then, and if the card is full or is pulled out, the older ones stay as they were.
- After each start, unlock the device once with your PIN. Before that it cannot make a backup.

Who can read it? Vault, private notes, messages and the passwords of networks are sealed in the file just as in the device, and nothing opens them without your PIN in this device, or your recovery code in another one. Everything else, such as calendar, contacts and open notes, can be read by whoever has the card and the right program. So look after the card as after a paper diary.

### Going back

Choose a backup, then **Restore…**. First the whole file is read and checked. Then HandOS asks, saves what is there now to the card as one more backup, and starts again. Everything inside is then as it was on that day: what was made since is only in that other backup.

![The question](../../design/screens/88j-backup-ask.png)

The power may go at any moment. Before the restart nothing of yours was changed. After it HandOS goes on by itself at the next start until everything is in place, and does not need the card for that.

Afterwards computers have to be paired again. The place for the other version of HandOS is used for this, so until the next update there is no older version in the device to fall back to.

### On another device

Your PIN belongs to one device: a backup does not open on another one with it, nor on this one after all of it was erased. What opens it there is the recovery code that you had when the backup was made.

- With it, choose the backup, then **Recovery code…**, and type it, then the PIN of the device in your hand. Everything opens, under that PIN. From then on the recovery code is that of the backup.
- Without it, **Restore…** brings calendar, contacts, tasks, open notes, settings, hosts, games and apps. The vault, private notes, messages and passwords stay out, and nobody can ever open them, HandOS neither.

The vault alone can also go to another device without a recovery code, by an [export](tools.md#vault) under a password of its own, as long as you can still open it here.

So if you have no recovery code yet, make one in **Settings**, **Security**, and make a backup after that.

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

Private notes come along only if you allow it, and they can then be read on the computer by anybody who uses it. The vault, messages, settings and your own apps are not in the sync, but in the [backups on the card](#backups-on-the-card).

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
