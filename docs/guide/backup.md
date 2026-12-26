# Backup, sync and the trash

## What there is today

The device cannot make a backup of itself yet. The sync with a computer is written and runs between a computer and the simulator, but has not run on the device. Until then:

- Do not keep the only copy of anything important on the device.
- Copy the card with a computer now and then. Take it out for that. Maps, music, books, pictures and tracks are ordinary files on it.
- Write the few things that must not be lost on paper too, above all the recovery code.

The rest of this part tells how the sync works in the simulator, so that you know what is coming.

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

Private notes come along only if you allow it, and they can then be read on the computer by anybody who uses it. The vault, messages, settings and your own apps are not in the sync.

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

A file that was deleted for good can sometimes still be found on the card with special programs. HandOS does not overwrite it.
