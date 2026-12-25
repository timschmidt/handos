# Lists
Words: vec, vector, list, array, index, slice, sort, push, contains, has, includes, search

A list, called `Vec`, holds values in order. The first one has the number 0.

```rune main
let trees = ["Ash", "Birch"];
trees.push("Cedar");
println!(
    "{} {}", trees[0], trees.len(),
);
trees[1] = "Beech";
trees.remove(0);
println!("{trees:?}");
```
```output
Ash 3
["Beech", "Cedar"]
```

A number that is not there stops the program. `get` asks first and gives an [Option](option):

```rune main
let trees = ["Ash"];
println!(
    "{:?} {:?}",
    trees.get(0),
    trees.get(9),
);
println!(
    "{}",
    trees.get(9).unwrap_or("none"),
);
```
```output
Some("Ash") None
none
```

## Is it in the list?
`any` tells whether a value is there:

```rune main
let trees = ["Ash", "Birch"];
let name = "Birch";
if trees.iter()
    .any(|t| t == name) {
    println!("{name} is there");
}
```
```output
Birch is there
```

## Often used
- `list.push(x)` puts to the end, `pop()` takes from there
- `list.insert(0, x)` puts in front, `remove(i)` takes away
- `list.len()`, `is_empty()`, `clear()`; the last one is `list[list.len() - 1]`, if there is one
- `list.sort()` puts in order, `sort_by(...)` in your own order
- `list.iter()` gives an [iterator](iterators) with many more functions

```rune main
let rows = [
    #{ name: "Elm", h: 30 },
    #{ name: "Ash", h: 25 },
];
rows.sort_by(|a, b| a.h.cmp(b.h));
println!("{}", rows[0].name);
```
```output
Ash
```

A list is shared, not copied, when it gets a second name: see [Variables](variables).
See: std::vec::Vec, loops, iterators
