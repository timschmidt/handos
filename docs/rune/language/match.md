# Match and patterns
Words: match, pattern, case, switch, guard, destructure, underscore

`match` compares a value with patterns from top to bottom and takes the first that fits. It has a value, like [if](if).

```rune
fn name(n) {
    match n {
        0 => "none",
        1 => "one",
        2 | 3 => "a few",
        n if n < 0 =>
            "less than nothing",
        _ => "many",
    }
}

pub fn main() {
    for n in [0, 3, -1, 50] {
        println!("{}", name(n));
    }
}
```
```output
none
a few
less than nothing
many
```

- `|` between patterns: one of them
- a name fits everything and keeps the value
- `if ...` behind a pattern: a condition
- `_` fits everything and forgets it

Without a pattern that fits, `match` gives `()`.

## Look inside
Patterns can take lists, tuples and objects apart. `..` means "and perhaps more".

```rune
fn tell(v) {
    match v {
        [] => "empty",
        [x] => `only ${x}`,
        [first, ..] =>
            `starts with ${first}`,
        #{ name, .. } =>
            `called ${name}`,
        (a, b) =>
            `both ${a} and ${b}`,
        _ => "something else",
    }
}

pub fn main() {
    println!("{}", tell([]));
    println!(
        "{}", tell([1, 2, 3]),
    );
    println!(
        "{}",
        tell(#{
            name: "Ash",
            height: 25,
        }),
    );
    println!("{}", tell((1, 2)));
}
```
```output
empty
starts with 1
called Ash
both 1 and 2
```

Patterns also work with `let`, `for` and `if let`:

```rune main
let [a, b, ..] = [1, 2, 3, 4];
let #{ name, .. } = #{
    name: "Ash", height: 25,
};
println!("{a} {b} {name}");
```
```output
1 2 Ash
```
See: option, enums, types
