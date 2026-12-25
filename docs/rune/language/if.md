# If and else
Words: if, else, true, false, condition, bool, and, or, not, compare

```rune main
let t = 24;
if t > 30 {
    println!("Hot");
} else if t > 20 {
    println!("Fine");
} else {
    println!("Cold");
}
```
```output
Fine
```

Between `if` and `{` stands something that is `true` or `false`; no brackets are needed. A number or a list never counts as `true`, and there is no message about it: write `n != 0` and `!list.is_empty()`.

- `==` the same, `!=` not the same, `<`, `>`, `<=`, `>=`
- `a && b` both, `a || b` at least one, `!a` not
- With `&&` and `||` the second part is only looked at if it still matters.

## If has a value
```rune main
let n = 1;
let word = if n == 1 {
    "day"
} else {
    "days"
};
println!("{n} {word}");
```
```output
1 day
```

For more than two or three cases [match](match) is clearer. `if let` takes a value out of an [Option](option).
See: match, option, operators
