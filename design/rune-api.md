# HandOS functions for Rune apps: a proposal

Status: first version, 2026-12-25, for the workers on the bindings (R.4), the editor (R.5) and the reference (R.6). The names here are the ones on the screens of the design packet. The bindings may differ where Rune or the device makes it necessary; then this file and the screens follow them.

The complete examples are in `rune/`. They compile and run with Rune at `01004d6` against stand-ins for these functions. A function only looks at the texts and lists it is given and never takes them away: after `ui::row(h.name)` the state still has `h.name`.

## How an app is built

An app is one file with up to three public functions. HandOS calls them; the app never loops or waits by itself.

| Function | Called | Gives back |
|---|---|---|
| `start()` | once, when nothing is saved yet | the state: an object |
| `view(s)` | at the start and after each handler | a page |
| `wake(s)` | at a time set with `clock::wake`, without a screen | nothing |

- **The state `s` is the app's memory.** Handlers change it in place. HandOS saves it after each handler, so there is no Save and nothing to load. It holds plain data only: numbers, text, true and false, lists, objects.
- **A handler is a function** given by its name: `.button("Add", add)`. It gets the state first, then what happened: `fn flip(s, row)`. No closures and no `|` are needed, though closures work.
- **Fields name their place in the state:** `ui::number("Bill", "bill")` shows and changes `s.bill`. A form needs no handlers. The field keeps the kind of number that it finds there.
- **What takes time is `async`** and marked *waits* below. The page stays usable, and the title tab says "Working…".
- **`?` ends a handler early.** Cancelled questions give `None`: nothing happens. Failures give an `Err` with a sentence, which HandOS shows. Code that wants to handle it uses `match`.
- **A file with `main` instead of `view`** is a script: it runs once and prints. `println!` and `dbg!` go to Output, in apps too.

## Three small apps

```rune
// Counter: one number, two buttons.
pub fn start() {
    #{ n: 0 }
}

pub fn view(s) {
    ui::page("Counter", [
        ui::text(s.n).big(),
    ])
    .button("Count", count)
    .button("Reset", reset)
}

fn count(s) {
    s.n += 1;
}

fn reset(s) {
    s.n = 0;
}
```

```rune
// Tip: what each one pays.
pub fn start() {
    #{ bill: 48.0, tip: 10.0, n: 2.0 }
}

pub fn view(s) {
    let tip = s.bill * s.tip / 100.0;
    let each = (s.bill + tip) / s.n;
    let sum = format!("{:.2}", each);
    ui::page("Tip", [
        ui::number("Bill", "bill"),
        ui::slider("Tip, %", "tip", 0, 30),
        ui::number("People", "n"),
        ui::line(),
        ui::text(sum).big(),
        ui::text("for each").small(),
    ])
}
```

```rune
// Habits: tick what you did today.
pub fn start() {
    #{ habits: [] }
}

pub fn view(s) {
    let day = clock::today();
    let rows = [];
    for h in s.habits {
        let row = ui::row(h.name)
            .sub(`${streak(h)} days`)
            .ticked(h.last == day);
        rows.push(row);
    }
    let list = ui::list(rows)
        .tick(flip)
        .menu("Delete", delete)
        .empty("None yet. Press Add.");
    ui::page("Habits", [list])
        .button("Add", add)
}

// Days in a row, up to today.
fn streak(h) {
    if h.last < clock::today() - 1 {
        return 0;
    }
    h.days
}

async fn add(s) {
    let name = ui::input("Habit", "")
        .await?;
    let h = #{ name, days: 0, last: -1 };
    s.habits.push(h);
}

fn flip(s, i) {
    let h = s.habits[i];
    let day = clock::today();
    if h.last == day {
        h.last = day - 1;
        h.days -= 1;
    } else {
        h.days = streak(h) + 1;
        h.last = day;
    }
}

fn delete(s, i) {
    s.habits.remove(i);
}
```

`rune/dice.rn` (canvas), `rune/tea.rn` (timer) and `rune/places.rn` (map) are the other templates.

## Naming rules

One short word where one will do, because each letter is a key press. A noun gives something (`gps::last`), a verb does something (`nav::open`). Every kind of record has the same six functions. Days are whole numbers and times are seconds, so `today() - 1` is yesterday. Positions are objects `#{ lat, lon }`, and other keys in them are left alone.

An argument called `title`, `text`, `label`, `name`, `key`, `question`, `verb` or `url` is always a text, so the editor brings its quotes; `parts`, `values` and `texts` are lists and bring `[ ]`. Where any value will do, the argument is called `what`. Methods change the thing and also give it back, so `.pin(…)` works in a chain and in a loop.

## Functions

*waits*: use with `.await`. *asks*: the owner is asked at the first use.

### ui: what is on the screen

| Function | Meaning |
|---|---|
| `ui::page(title, parts)` | A page: the title tab and a list of parts, from top to bottom |
| `.button(text, fn)` | A button in the command bar, three at most. `fn(s)` |
| `.menu(text, fn)` | A line in the menu. HandOS chooses its letter |
| `.choice(key, values)` | The pop-up at the right of the bar, kept in `s[key]` |
| `.tabs(key, texts)` | Tabs under the title, the number of the open one in `s[key]` |
| `.key(fn)` | Keys that nothing else takes. `fn(s, key)` |
| `.every(ms, fn)` | Calls `fn(s)` again and again while the page is shown; 33 ms at the least |
| `ui::list(rows)` | A list with focus, scrolling and look-up by letters |
| `.open(fn)`, `.tick(fn)` | Enter or a tap; space or a tap on the box. `fn(s, number)` |
| `.menu(text, fn)` | A line in the menu of a held row. `fn(s, number)` |
| `.empty(text)` | What an empty list says |
| `ui::row(what)` | A row, with `.sub(what)`, `.value(what)`, `.icon(name)`, `.ticked(yes)`, `.bold()` |
| `ui::field(label, key)` | A line of text |
| `ui::number(label, key)` | A number; the digit keys need no `alt` |
| `ui::switch(label, key)` | True or false |
| `ui::slider(label, key, from, to)` | A number between two |
| `ui::pick(label, key, values)` | One of a few |
| `ui::text(what)` | A text or any other value, with `.big()`, `.bold()`, `.small()` |
| `ui::line()`, `ui::progress(part, whole)` | A rule, a bar |
| `ui::map(place)` | A map, with `.pin(place, text)`, `.track(places)`, `.zoom(n)` |
| `ui::canvas(fn)` | A drawing, 240 × 264. `fn(s, c)`; with `.tap(fn)` and `.drag(fn)`: `fn(s, x, y)` |
| `c.rect(x, y, w, h)`, `c.frame(x, y, w, h)`, `c.fill(x, y, w, h, fill)` | Black, outline, one of the five fills |
| `c.line(x, y, x2, y2)`, `c.disc(x, y, r)`, `c.ring(x, y, r)`, `c.dot(x, y)` | |
| `c.text(x, y, what)`, `c.icon(x, y, name)` | |
| `c.white()`, `c.black()` | The ink from here on |
| `ui::ask(question, verb)` | *waits.* True when the owner chose the verb and not Cancel |
| `ui::input(label, text)` | *waits.* `Some(text)`, or `None` after Cancel |
| `ui::toast(text)`, `ui::banner(text)` | One line for 2.5 s; a message that also shows while the app is closed |
| `ui::badge(n)` | The number on the app's icon; 0 takes it away |

### nav: other pages and apps

| Function | Meaning |
|---|---|
| `nav::open(fn)`, `nav::open_with(fn, value)` | A page on top: `fn(s)`, `fn(s, value)`. Back is always there |
| `nav::back()` | One page back |
| `nav::app(name)` | Opens another app |

### store, files

| Function | Meaning |
|---|---|
| `store::get(name)`, `store::set(name, value)`, `store::remove(name)`, `store::names()` | Plain data beside the state, for what is large. `get` gives an `Option` |
| `store::read(name)`, `store::write(name, text)` | Text files in the app's own folder |
| `files::open()`, `files::save(name, text)` | *waits, asks.* Any other file, chosen by the owner. `open` gives `#{ name, text }` |
| `files::folder()`, `files::read(name)` | *waits, asks.* A folder, chosen by the owner, as `#{ name, files }`; then the files in it, until the app ends |

### clock

| Function | Meaning |
|---|---|
| `clock::now()`, `clock::today()` | Seconds; the number of the local day |
| `clock::parts(time)` | `#{ year, month, day, hour, minute, second, weekday }`, Monday is 1 |
| `clock::time(year, month, day, hour, minute)`, `clock::day(time)` | Seconds; its day |
| `clock::hm(time)`, `clock::date(day)`, `clock::length(seconds)` | "10:41", "Thu 24 Dec", "4:12", as set in Settings |
| `clock::alarm(time, text)`, `clock::cancel()` | Rings like any alarm, also in standby; takes back all of this app's |
| `clock::wake(time)` | *asks.* Calls `wake(s)` then |

### Records: calendar, contacts, tasks, notes (each *asks*)

| Function | Meaning |
|---|---|
| `all()`, `find(text)`, `get(id)` | Lists of records; one record in an `Option` |
| `add(record)`, `change(record)`, `remove(id)` | `add` gives the new `id`. Removed records go to Trash |
| `calendar::day(day)` | The events of a day by time, repeats included |

Private records are left out unless the owner allows them and the device is unlocked.

| Record | Keys |
|---|---|
| event | `id, title, start, end, place, note` |
| contact | `id, name, phone, email, mesh, note` |
| task | `id, title, done, due, priority, note` |
| note | `id, title, text` |

### Device

| Function | Meaning |
|---|---|
| `gps::here()` | *waits, asks.* A place, or an `Err` when there is no fix |
| `gps::last()` | *asks.* The last known place in an `Option`; does not switch GPS on |
| `map::show(place, text)`, `map::far(a, b)`, `map::bearing(a, b)` | Opens Maps; metres; degrees |
| `motion::now()`, `motion::steps()` | `#{ x, y, z }` in g; steps today |
| `device::battery()`, `device::random(from, to)`, `device::has(part)` | Per cent; a whole number, both ends included; whether a part is fitted |
| `buzz::tick()`, `buzz::play(times)` | One tick; milliseconds on, off, on … |
| `sound::beep(hertz, ms)`, `sound::play(name)` | Nothing happens on a model without sound |
| `mic::record(seconds)` | *waits, asks.* The name of the recording in the app's folder |
| `clip::get()`, `clip::set(text)` | *`get` asks.* Never a copied password |

### Network and messages

| Function | Meaning |
|---|---|
| `http::get(url)`, `http::post(url, body)` | *waits, asks for the host.* `#{ status, text }`; https only |
| `http::json(url)` | *waits, asks.* The answer as lists and objects |
| `messages::write(to, text)` | *waits, asks.* Opens the message ready to send. The owner presses Send. True if it was sent |

There are no functions for the vault, keys, raw radio, the charger or the firmware.

## Permissions

Nobody writes a list of permissions. HandOS reads from the compiled program which functions it uses, so the list cannot be wrong or out of date. The owner sees it when an app arrives from someone else, is asked at the first use, and finds it on the app's page in Settings.

| Asked for | In these words |
|---|---|
| calendar, contacts, tasks, notes | "read your calendar" and "change your calendar", separately |
| private records | "also see private notes" |
| gps | "know where you are" |
| http | "send and receive data with *api.example.org*" |
| mic | "record sound" |
| files | "ask for files of the card" |
| messages | "write messages for you to send" |
| clip | "read what you copied" |
| wake | "run by itself at set times" |

A refusal gives an `Err` with a sentence, and the app goes on.

## Open questions for the bindings

- The state is changed in place by handlers. If saving it after each handler is too slow, save when the app has been idle for a second or leaves the front.
- Whether `view` may run 30 times a second is unknown until R.1. A canvas alone is redrawn after a handler if the page stays the same.
- Rune does not mix whole and decimal numbers (`2 * 1.5` fails). Hence the rule that a field keeps the kind it finds.
