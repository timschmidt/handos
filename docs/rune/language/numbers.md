# Numbers
Words: i64, f64, integer, float, decimal, calculate, math, as, divide, remainder

There are two kinds, and they do not mix by themselves:

- *Whole numbers*, `i64`: `7`, `-3`, `1_000_000`, `0xff`, `0b101`
- *Decimals*, `f64`: `7.0`, `0.5`, `1e6`

Between two whole numbers `/` leaves out the rest, and `%` gives it.

```rune main
println!("{} {}", 7 / 2, 7 % 2);
println!("{}", 7.0 / 2.0);
```
```output
3 1
3.5
```

## From one kind to the other
`as f64` makes a decimal. `as i64` makes a whole number and cuts off what is behind the point. Use `round()` first to go to the nearest one.

```rune main
let people = 3;
let each = 10.0 / people as f64;
println!("{:.2}", each);
println!(
    "{} {}",
    2.7 as i64,
    2.7.round() as i64,
);
```
```output
3.33
2 3
```

`1 + 0.5` stops with an error; write `1.0 + 0.5`.

## From a text
```rune main
match "42".parse::<i64>() {
    Ok(n) => println!("{}", n + 1),
    Err(e) => println!(
        "Not a number",
    ),
}
```
```output
43
```

## Useful functions
```rune main
println!(
    "{} {}", (-5).abs(), 2.pow(10),
);
println!(
    "{} {}", 3.max(8), 3.min(8),
);
println!("{}", 2.0.sqrt() > 1.41);
```
```output
5 1024
8 3
true
```

## Counts are never negative
`len()` and `count()` give a `u64`, a whole number that cannot be less than 0. It works together with the others, and the left one decides the kind of the result. So `list.len() - 1` stops with *Numerical underflow* if the list is empty. Ask `is_empty()` first, or write `list.len() as i64 - 1`.

```rune main
let list = [];
println!("{}", 0 - list.len());
let last = list.len() as i64 - 1;
println!("{last}");
```
```output
0
-1
```

## Limits
A whole number has about 18 digits. If a result is too large, or you divide by 0, the program stops with an error. Decimals are exact to about 15 digits, so do not compare them with `==`; ask whether they are close.

For money count in cents, with whole numbers.
See: operators, format, std::f64, std::i64
