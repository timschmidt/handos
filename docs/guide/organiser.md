# Calendar, contacts, tasks, notes

These four live in the device itself and need no card. What you type is kept as you type it. Every one of them can have a category, and what you delete stays in the [trash](backup.md#trash) for 30 days.

## Calendar

For appointments, birthdays, and anything that comes back every week.

![A month](../../design/screens/21-calendar-month.png)

To enter an event: `sym` `N` for **New event**, type what it is, then go down with the arrows to the day, the time and the rest. `⏎` opens each choice. For a holiday tick **All day** under **Time**, and type on how many days it is, 45 at most. **Repeat** offers everything from every day to every year, and [rules of your own](#what-comes-back). **Alarm** sets up to four reminders.

![An event](../../design/screens/22-event-edit.png)

An event that repeats asks when you open it which ones you mean: all of them, only this one, or this one and all after it, as “From Thu 24 Dec on”. The same list leaves one out or deletes them all. What you had changed on a single day before stays as it is.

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
| `sym` `P` | [**Private**](#private) |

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
| `sym` `S` | **Share…**, on the page of a contact |
| `sym` `P` | [**Private**](#private) |

To write to somebody, put their Reticulum address of 32 digits into **Mesh**. The button that finds them on the map needs a position, which only the mesh tells.

**Share…** shows the contact as a QR code. A phone that looks at it with its camera offers to keep the contact; nothing is sent, and no app is needed. The code has the name, company, birthday, numbers, addresses and the note. If the note is too long for it, the page says so and leaves it out.

![A contact as a QR code](../../design/screens/24d-share.png)

**Save to card** on the same page writes a file with all of the contact into the folder `Contacts`. Nearly every program for contacts can read such a `.vcf` file. On the card it is not encrypted; before HandOS writes a private contact there, it asks.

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
| `sym` `P` | [**Private**](#private) |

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
| `sym` `P` | [**Private**](#private) |
| `sym` `R` | **Record voice** and **Stop recording**, on the page of a note |
| `sym` `L` | **Play recording**, in its line |
| `sym` `T` | **Delete note…** |

While you search a note, `⏎` goes to the next place. `⌫` in the empty line ends it.

## What comes back

Events and tasks have the same rules. The usual ones stand in the list behind **Repeat**. **Another rule…**, its last line, opens a page for all others:

![A rule of your own](../../design/screens/22e-repeat.png)

- **Every** is a number and what it counts: days, weeks, months or years.
- Weeks have seven buttons, one for each day. If you take away the day on which it was to begin, it begins on the next one that is left.
- Months and years have a line **On**: the date, such as day 24, or the weekday, such as the 4th Thursday or the last one. A month without a 31st is left out.
- **Ends** is never, on a day, or after so many times. Those that you leave out count too.

The sentence below says the whole rule, and when it begins. What you change holds at once.

For a task that comes so many times, each tick takes one away, and the last one is done for good.

A rule from your computer that this page cannot make is kept and followed as it is, and is called **By a rule** here. If HandOS cannot follow it either, the event stands on its first day only.

## Private

Any event, contact, task or note can be made private: `sym` `P`, **Private**, in its list or on its page. It is then encrypted, and nobody reads it without the PIN. A small lock marks it while you can see it.

While private entries are locked

- notes, contacts and tasks stand in their list as **Private**, without a name; `⏎` asks for the PIN.
- events are on no day, as their day is a secret too. **Unlock private ones**, in the calendar's menu, asks for the PIN.
- **Find** does not find them.
- their alarms ring in time, but say only **Private**.

They are locked with the device, and again some time after you used them last. Without a PIN it would hide nothing, so HandOS says that and offers **Set a PIN**. Choose **Private** again afterwards. See [the lock](lock.md).

## Import and export

Other programs and devices know the same files. Put one onto the card, or copy it there with [`handsync put`](backup.md#files-for-the-card), and open it in **Files**.

| The file | What it brings |
|---|---|
| `.ics` | Events and tasks, from nearly every calendar |
| `.vcf` | Contacts, from nearly every phone |
| `.csv` | Tasks, one in each line. The first line names the columns, as in a file that HandOS has exported |
| Any text, such as `.txt` or `.md` | One note: press `sym` `W` for **Open with…** and choose **Notes, as a note** |

![What a file would bring](../../design/screens/62h-import.png)

HandOS reads the whole file first and stores nothing meanwhile. Then it says what is **New**, what is **Newer in the file** and would be changed here, what is **Here already**, and what is **Left out** because it was cancelled or cannot be read. Only **Import** stores it. Nothing of yours is deleted. If you stop in the middle, open the file again: what came stays, and nothing comes twice.

If an entry was changed on both sides and nobody can say which is newer, you get both. The device must stay unlocked until it is done.

**Export…** in the menu of Calendar, Contacts, Tasks and Notes writes all of them into the folder `HandOS/Export` of the card, with the day in the name: a `.ics`, a `.vcf`, for tasks a `.ics` or a `.csv`, and for notes a folder with a text file for each. Whoever has the card can read that. Private notes and other private entries are never in it, and the page says how many there are.

![Export](../../design/screens/62j-export.png)

An export is for other programs. To be safe from a loss, make a [backup](backup.md#backups-on-the-card): that has everything.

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
