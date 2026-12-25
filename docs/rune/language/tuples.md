# Tuples
Words: tuple, pair, unit

A tuple is a few values together, in round brackets. It is handy to give back two things at once.

```rune
fn divide(a, b) {
    (a / b, a % b)
}

pub fn main() {
    let (times, rest) = divide(
        17, 5,
    );
    println!(
        "{times} rest {rest}",
    );
    let both = divide(9, 2);
    println!(
        "{} {}", both.0, both.1,
    );
}
```
```output
3 rest 2
4 1
```

`()` is the empty tuple, called *unit*. A function without a value gives it back. With a single value write a comma: `(1,)`.

For more than three values an [object](objects) is clearer, because its parts have names.
See: match, functions
