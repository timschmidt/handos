# Closures
Words: closure, lambda, anonymous, move, callback

A closure is a small function without a name, written where it is needed. Its arguments stand between two `|`. It can use the variables around it.

```rune main
let price = 3;
let cost = |n| n * price;
println!("{}", cost(4));
```
```output
12
```

They are mostly given to other functions:

```rune main
let names = [
    "birch", "ash", "elm",
];
let short = names.iter()
    .filter(|n| n.len() == 3)
    .collect::<Vec>();
println!("{short:?}");
```
```output
["ash", "elm"]
```

With several statements use a block: `|a, b| { ... }`. Without arguments it is `|| 5`.

A named function works in all these places too, and handlers are easier to read with a name.
See: functions, iterators
