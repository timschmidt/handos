# Iterators
Words: iterator, iter, map, filter, fold, sum, collect, chain

An iterator gives values one by one. `list.iter()` makes one, and so do ranges and `text.chars()`. Its functions replace many loops.

```rune main
let n = [3, 8, 5];
println!(
    "{}", n.iter().sum::<i64>(),
);
println!(
    "{:?}",
    n.iter()
        .map(|x| x * 2)
        .collect::<Vec>(),
);
println!(
    "{}", n.iter().any(|x| x > 7),
);
```
```output
16
[6, 16, 10]
true
```

Nothing happens until something asks for the values. `collect::<Vec>()` makes a list again, `collect::<String>()` a text of characters.

## Often used
- `map(f)` changes each value, `filter(f)` keeps some
- `enumerate()` numbers them, `rev()` turns the order
- `take(n)` the first ones, `skip(n)` all but the first ones
- `sum::<i64>()`, `count()`, `any(f)`, `all(f)`, `find(f)`
- `fold(start, f)` puts all together in your own way
- `chain(other)` one after the other

```rune main
let words = ["a", "long", "road"];
let letters = words.iter()
    .fold(0, |n, w| n + w.len());
println!("{letters}");
let long = words.iter()
    .filter(|w| w.len() > 1)
    .count();
println!("{long}");
```
```output
9
2
```

An iterator is used up when it has given all values. Make a new one for a second round.
See: std::iter::Iterator, loops, closures
