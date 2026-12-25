# calendar
Read and change the events of the organiser.
Words: appointment, date, record, organiser
Sample: #{ id: 1, title: "Dentist", start: 1798081200, end: 1798084800, place: "", note: "" }

An event is an object with `id`, `title`, `start`, `end`, `place` and `note`. `start` and `end` are times, see [clock](clock). Private records are left out unless the owner allows them and the device is unlocked.

Reading and changing are asked for separately. If the owner refuses, the functions give an `Err`.

## calendar::all() -> Result<Vec>
All events.
Asks: calendar-read

```rune
for r in calendar::all()? {
    println!("{}", r.title);
}
Ok(())
```

## calendar::find(text: String) -> Result<Vec>
The events in which a text is found, as in Find.
Asks: calendar-read

```rune
let found = calendar::find(
    "Dentist",
)?;
println!("{}", found.len());
Ok(())
```

## calendar::get(id: i64) -> Result<Option<Object>>
One event by its `id`. `None` if it is gone.
Asks: calendar-read

```rune
let r = calendar::get(1)?;
if let Some(r) = r {
    println!("{}", r.title);
}
Ok(())
```

## calendar::add(record: Object) -> Result<i64>
Adds an event and gives its new `id`. Keys that you leave out stay empty.
Asks: calendar-change

```rune
let id = calendar::add(#{
    title: "Dentist",
    start: clock::now() + 3600,
    end: clock::now() + 7200,
})?;
println!("Added as {id}");
Ok(())
```

## calendar::change(record: Object) -> Result<()>
Changes an event. Read it first, change what you want, and give it back with its `id`.
Asks: calendar-change

```rune
let r = calendar::get(1)?;
if let Some(r) = r {
    // Fifteen minutes later.
    r.start += 900;
    calendar::change(r)?;
}
Ok(())
```

## calendar::remove(id: i64) -> Result<()>
Moves an event to Trash, from where the owner can take it back.
Asks: calendar-change

```rune
calendar::remove(1)?;
Ok(())
```

## calendar::day(day: i64) -> Result<Vec>
The events of a day in the order of their time, with those that repeat.
Asks: calendar-read

```rune
let today = clock::today();
for r in calendar::day(today)? {
    println!(
        "{} {}",
        clock::hm(r.start),
        r.title,
    );
}
Ok(())
```
