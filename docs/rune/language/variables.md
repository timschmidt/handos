# Variables
Words: let, mut, assign, shared, copy, clone, drop, scope

`let` gives a value a name. Every variable can be changed, there is no `mut`.

```rune main
let n = 3;
n = n + 1;
n += 1;
println!("{n}");
```
```output
5
```

A variable has no fixed type: a number may be followed by a text. It lives until the end of the block in which it was made. A second `let` with the same name hides the first one.

## Shared values
Numbers, `true` and `false`, and characters are copied. Lists, objects, texts and your own types are *shared*: two names, one value. A change through one name is seen through the other.

```rune main
let a = [1, 2];
let b = a;
b.push(3);
println!("{a:?}");
```
```output
[1, 2, 3]
```

That is why a handler can change the state that it gets. If you want a second value, make one with `clone()`:

```rune main
let a = [1, 2];
let b = a.clone();
b.push(3);
println!(
    "{} {}", a.len(), b.len(),
);
```
```output
2 3
```

`clone()` copies the outer list only. Lists inside it stay shared.
See: numbers, text, vectors, objects, modules
