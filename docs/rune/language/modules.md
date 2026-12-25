# Names, use and constants
Words: use, mod, const, static, crate, super, module, path, import, global

Functions belong to modules: `clock::now` is `now` in `clock`. The modules of HandOS, like `ui` and `clock`, are always there. Rune's own begin with `std`; the most used, like `Vec` and `Option`, can be used without it.

`use` makes a short name:

```rune
use std::f64::consts::PI;

pub fn main() {
    println!("{:.2}", 2.0 * PI);
}
```
```output
6.28
```

## Constants
`const` names a value that never changes. It stands outside of functions, and is worked out before the program runs, so it cannot call functions like `clock::now()`.

```rune
const MINUTE = 60;
const TEA = 4 * MINUTE;

pub fn main() {
    println!("{TEA}");
}
```
```output
240
```

## Static
`static` is one variable for the whole program. It is lost when the app is closed, so keep what matters in the state.

```rune
static COUNT = 0;

fn next() {
    COUNT += 1;
    COUNT
}

pub fn main() {
    next();
    println!("{}", next());
}
```
```output
2
```

## Your own modules
`mod` puts functions together. `pub` makes them visible outside of it, `super` is the module around, `crate` the whole program.

```rune
mod money {
    pub fn show(cents) {
        format!(
            "{:.2}",
            cents as f64 / 100.0,
        )
    }
}

pub fn main() {
    println!(
        "{}", money::show(1999),
    );
}
```
```output
19.99
```
See: functions, structs
