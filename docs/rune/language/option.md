# Option: Some or None
Words: option, some, none, null, nil, optional, if let, question mark

What may be missing is an `Option`: either `Some(value)` or `None`. A program cannot forget to look, because the value is packed inside.

```rune main
let trees = ["Ash", "Birch"];
if let Some(tree) = trees.get(1) {
    println!("{tree}");
}
println!(
    "{}", trees.get(5).is_none(),
);
```
```output
Birch
true
```

## Ways to unpack
- `if let Some(x) = o { ... }` does something only if there is a value
- `match o { Some(x) => ..., None => ... }` for both cases
- `o.unwrap_or(0)` takes another value for `None`
- `o?` takes the value, or leaves the function with `None`
- `o.unwrap()` stops the program at `None`; only for what cannot happen

## The question mark
```rune
fn initials(names) {
    let first = names.get(0)?;
    let last = names.get(1)?;
    Some(`${first} & ${last}`)
}

pub fn main() {
    println!(
        "{:?}",
        initials(["Ada", "Bob"]),
    );
    println!(
        "{:?}", initials(["Ada"]),
    );
}
```
```output
Some("Ada & Bob")
None
```

In a handler `?` is all you need for a cancelled question: `let name = ui::input("Name", "").await?;`. The handler ends and nothing has happened.
See: errors, match, std::option::Option
