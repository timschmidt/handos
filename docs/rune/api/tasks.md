# tasks
Read and change the tasks of the organiser.
Words: to-do, todo, record, organiser
Sample: #{ id: 1, title: "Buy milk", done: false, due: 20811, priority: 0, note: "" }

A task is an object with `id`, `title`, `done`, `due`, `priority` and `note`. `due` is a day, see [clock](clock). Private records are left out unless the owner allows them and the device is unlocked.

Reading and changing are asked for separately. If the owner refuses, the functions give an `Err`.

## tasks::all() -> Result<Vec>
All tasks.
Asks: tasks-read

```rune
for r in tasks::all()? {
    println!("{}", r.title);
}
Ok(())
```

## tasks::find(text: String) -> Result<Vec>
The tasks in which a text is found, as in Find.
Asks: tasks-read

```rune
let found = tasks::find(
    "Buy milk",
)?;
println!("{}", found.len());
Ok(())
```

## tasks::get(id: i64) -> Result<Option<Object>>
One task by its `id`. `None` if it is gone.
Asks: tasks-read

```rune
let r = tasks::get(1)?;
if let Some(r) = r {
    println!("{}", r.title);
}
Ok(())
```

## tasks::add(record: Object) -> Result<i64>
Adds a task and gives its new `id`. Keys that you leave out stay empty.
Asks: tasks-change

```rune
let id = tasks::add(#{
    title: "Buy milk",
    due: clock::today() + 1,
})?;
println!("Added as {id}");
Ok(())
```

## tasks::change(record: Object) -> Result<()>
Changes a task. Read it first, change what you want, and give it back with its `id`.
Asks: tasks-change

```rune
let r = tasks::get(1)?;
if let Some(r) = r {
    // Done.
    r.done = true;
    tasks::change(r)?;
}
Ok(())
```

## tasks::remove(id: i64) -> Result<()>
Moves a task to Trash, from where the owner can take it back.
Asks: tasks-change

```rune
tasks::remove(1)?;
Ok(())
```
