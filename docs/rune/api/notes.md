# notes
Read and change the notes of the organiser.
Words: memo, text, record, organiser
Sample: #{ id: 1, title: "Ideas", text: "A box for tea." }

A note is an object with `id`, `title` and `text`. Private records are left out unless the owner allows them and the device is unlocked.

Reading and changing are asked for separately. If the owner refuses, the functions give an `Err`.

## notes::all() -> Result<Vec>
All notes.
Asks: notes-read

```rune
for r in notes::all()? {
    println!("{}", r.title);
}
Ok(())
```

## notes::find(text: String) -> Result<Vec>
The notes in which a text is found, as in Find.
Asks: notes-read

```rune
let found = notes::find("Ideas")?;
println!("{}", found.len());
Ok(())
```

## notes::get(id: i64) -> Result<Option<Object>>
One note by its `id`. `None` if it is gone.
Asks: notes-read

```rune
let r = notes::get(1)?;
if let Some(r) = r {
    println!("{}", r.title);
}
Ok(())
```

## notes::add(record: Object) -> Result<i64>
Adds a note and gives its new `id`. Keys that you leave out stay empty.
Asks: notes-change

```rune
let id = notes::add(#{
    title: "Ideas",
    text: "A box for tea.",
})?;
println!("Added as {id}");
Ok(())
```

## notes::change(record: Object) -> Result<()>
Changes a note. Read it first, change what you want, and give it back with its `id`.
Asks: notes-change

```rune
let r = notes::get(1)?;
if let Some(r) = r {
    // One line more.
    r.text += "\nOne for salt.";
    notes::change(r)?;
}
Ok(())
```

## notes::remove(id: i64) -> Result<()>
Moves a note to Trash, from where the owner can take it back.
Asks: notes-change

```rune
notes::remove(1)?;
Ok(())
```
