# contacts
Read and change the contacts of the organiser.
Words: people, address, phone, record, organiser
Sample: #{ id: 1, name: "Ada", phone: "555 0100", email: "", mesh: "", note: "" }

A contact is an object with `id`, `name`, `phone`, `email`, `mesh` and `note`. Private records are left out unless the owner allows them and the device is unlocked.

Reading and changing are asked for separately. If the owner refuses, the functions give an `Err`.

## contacts::all() -> Result<Vec>
All contacts.
Asks: contacts-read

```rune
for r in contacts::all()? {
    println!("{}", r.name);
}
Ok(())
```

## contacts::find(text: String) -> Result<Vec>
The contacts in which a text is found, as in Find.
Asks: contacts-read

```rune
let found = contacts::find("Ada")?;
println!("{}", found.len());
Ok(())
```

## contacts::get(id: i64) -> Result<Option<Object>>
One contact by its `id`. `None` if it is gone.
Asks: contacts-read

```rune
let r = contacts::get(1)?;
if let Some(r) = r {
    println!("{}", r.name);
}
Ok(())
```

## contacts::add(record: Object) -> Result<i64>
Adds a contact and gives its new `id`. Keys that you leave out stay empty.
Asks: contacts-change

```rune
let id = contacts::add(#{
    name: "Ada", phone: "555 0100",
})?;
println!("Added as {id}");
Ok(())
```

## contacts::change(record: Object) -> Result<()>
Changes a contact. Read it first, change what you want, and give it back with its `id`.
Asks: contacts-change

```rune
let r = contacts::get(1)?;
if let Some(r) = r {
    // A new number.
    r.phone = "555 0199";
    contacts::change(r)?;
}
Ok(())
```

## contacts::remove(id: i64) -> Result<()>
Moves a contact to Trash, from where the owner can take it back.
Asks: contacts-change

```rune
contacts::remove(1)?;
Ok(())
```
