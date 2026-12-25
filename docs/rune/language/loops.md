# Loops
Words: for, in, while, loop, break, continue, repeat, range, label, example

## For each
`for` takes the values of a list one by one.

```rune main
for name in ["Ash", "Birch"] {
    println!("{name}");
}
```
```output
Ash
Birch
```

Ranges count: `0..3` is 0, 1, 2 and `1..=3` is 1, 2, 3. Backwards and in steps:

```rune main
for i in (1..=3).iter().rev() {
    println!("{i}");
}
```
```output
3
2
1
```

`enumerate()` gives the number with each value:

```rune main
let trees = ["Ash", "Birch"];
let all = trees.iter().enumerate();
for (i, name) in all {
    println!("{i} {name}");
}
```
```output
0 Ash
1 Birch
```

## While
```rune main
let n = 1;
while n < 100 {
    n *= 2;
}
println!("{n}");
```
```output
128
```

## Loop, break and continue
`loop` runs until `break`, which can also give a value. `continue` goes on with the next turn.

```rune main
let n = 0;
let found = loop {
    n += 1;
    if n % 2 == 0 {
        continue;
    }
    if n * n > 50 {
        break n;
    }
};
println!("{found}");
```
```output
9
```

A name in front of a loop lets `break` leave the outer one: `'all: for ... { for ... { break 'all; } }`.

N: Do not wait in a loop. An app that shall do something again and again uses [every](ui::Page::every). A handler that runs too long is ended.

Often a list needs no loop: see [Iterators](iterators).
See: iterators, vectors
