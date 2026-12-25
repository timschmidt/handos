# Errors: Result
Words: error, result, ok, err, panic, try, exception, question mark, fail

What can go wrong gives a `Result`: `Ok(value)`, or `Err(reason)`.

```rune main
for text in ["12", "x"] {
    match text.parse::<i64>() {
        Ok(n) => println!(
            "{}", n * 2,
        ),
        Err(e) => println!(
            "Not a number: {text}",
        ),
    }
}
```
```output
24
Not a number: x
```

## Pass it on
`?` takes the value out of `Ok`, or leaves the function with the `Err`. Such a function must end with `Ok(...)`.

```rune
fn sum(a, b) {
    let a = a.parse::<i64>()?;
    let b = b.parse::<i64>()?;
    Ok(a + b)
}

pub fn main() {
    println!(
        "{}",
        sum("1", "2").is_ok(),
    );
    println!(
        "{}",
        sum("1", "two").is_err(),
    );
}
```
```output
true
true
```

In a handler, an `Err` that leaves it with `?` is shown to the owner, and the app goes on. So give a sentence as the reason: `return Err("The file has no lines.");`.

## When the program stops
Some mistakes end the handler at once: a place in a list that is not there, dividing by 0, a missing key, or `panic!("...")` written by you. HandOS shows the message and the line.

`assert!(n > 0, "n must be more than 0")` stops if something is not as it must be. Good for finding mistakes early.
See: option, mistakes, std::result::Result
