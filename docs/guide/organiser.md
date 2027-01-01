# Calendar, contacts, tasks, notes

These four live in the device itself and need no card. What you type is kept as you type it. Every one of them can have a category, and what you delete stays in the [trash](backup.md#trash) for 30 days.

## Calendar

For appointments, birthdays, and anything that comes back every week.

![A month](../../design/screens/21-calendar-month.png)

To enter an event: `sym` `N` for **New event**, type what it is, then go down with the arrows to the day, the time and the rest. `⏎` opens each choice. **Repeat** offers everything from every day to every year, **Alarm** up to four reminders.

![An event](../../design/screens/22-event-edit.png)

An event that repeats asks when you open or delete it whether you mean all of them or only this one.

| Keys | What they do |
|---|---|
| `sym` `N` | **New event** |
| `sym` `H` | **Today** |
| `sym` `D` | **Day** |
| `sym` `W` | **Week** |
| `sym` `M` | **Month** |
| `sym` `G` | **Agenda**: what lies ahead, day by day |
| `sym` `T` | **Delete event…** |
| `sym` `L` | **Show category…** |

In a day, the arrows left and right go to the day before and after. In a month the arrows move the day, and `⏎` goes into its events below.

## Contacts

For people: numbers, addresses, birthdays, a note about each.

![A contact](../../design/screens/24-contact.png)

Type the first letters of a name to go to it. The star on a contact marks a favourite. The list shows a small one beside the name; its order stays that of the names.

| Keys | What they do |
|---|---|
| `sym` `N` | **New contact** |
| `sym` `T` | **Delete contact** |
| `sym` `K` | **Category…** |
| `sym` `L` | **Show category…** |
| `sym` `E` | **Edit contact**, on the page of a contact |

To write to somebody, put their Reticulum address of 32 digits into **Mesh**. The button that finds them on the map needs a position, which only the mesh tells.

## Tasks

For what has to be done, with or without a day.

![Tasks](../../design/screens/25-tasks.png)

The space bar ticks the chosen task. One that repeats then moves to its next day; it needs a day for that, and gets today if it has none. While the date is not known, one without a day stays open when you tick it, and says why. **Due** gives it a day, **Priority** a number from 1 to 3, **Remind** a time at which it rings. **Show…** shows or hides what is done.

| Keys | What they do |
|---|---|
| space | Ticks the task, or takes the tick away |
| `sym` `N` | **New task** |
| `sym` `T` | **Delete task** |
| `sym` `K` | **Category…** |
| `sym` `L` | **Show category…** |

## Notes

For everything else. The first line is the title.

![Notes](../../design/screens/26-notes.png)

| Keys | What they do |
|---|---|
| `sym` `N` | **New note** |
| `sym` `D` | **Duplicate** |
| `sym` `F` | **Find in note**, on the page of a note |
| `sym` `C` | **Copy all** |
| `sym` `K` | **Category…** |
| `sym` `L` | **Show category…**, in the list |
| `sym` `P` | **Private** |
| `sym` `R` | **Record voice** and **Stop recording**, on the page of a note |
| `sym` `L` | **Play recording**, in its line |
| `sym` `T` | **Delete note…** |

While you search a note, `⏎` goes to the next place. `⌫` in the empty line ends it.

A private note is locked with the PIN and has a small lock in the list. Without a PIN it would hide nothing, so HandOS says that and offers **Set a PIN**. Choose **Private** again afterwards. See [the lock](lock.md).

**Record voice** records for the note that is open, and you can go on writing. The recording gets a line in the text, such as `[REC-20261224-104100.flac]`. Tap that line, or go there by keys, and **Play** stands at the lower right; while it is recorded, **Stop** does.

![A voice note](../../design/screens/27c-voice-note.png)

The sound itself lies on the card, in the folder `Recordings`, and is not encrypted, also if the note is private; HandOS asks you then. Deleting the line or the note keeps the sound, and if you rename the file, write the new name into the line. If the [recorder](media.md#recorder) is running already, **Add the recording** writes its line into the note.

## Categories

Home, work, a club: up to fifteen, the same for all four apps. **Category…** puts a record into one, **Show category…** shows only one of them. The last line of both lists, **Categories…**, leads to the page where you make and rename them.

![Categories](../../design/screens/29-categories.png)

| Keys | What they do |
|---|---|
| `sym` `N` | **New category** |
| `sym` `E` | **Rename…** |
| `sym` `T` | **Delete**: the records stay, without a category |
