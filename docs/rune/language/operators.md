# Operators
Words: operator, plus, minus, times, sign, symbol, precedence, brackets, bits

- `+ - * /` calculate, `%` is the rest of a division
- `+=`, `-=`, `*=`, `/=`, `%=` change a variable
- `== != < > <= >=` compare
- `&& || !` and, or, not
- `a..b` from a to before b, `a..=b` with b
- `x?` unpack or leave: [Option](option), [Result](errors)
- `x.await` wait: [Waiting](async)
- `x as f64` change the kind of number, `x is String` ask for the type
- `& | ^ << >>` work on the bits of whole numbers

What is done first: `!` and `-` in front, then `as`, `* / %`, `+ -`, `<< >>`, `&`, `^`, `|`, comparing, `&&`, `||`, `..`, and `=` last. Use brackets when in doubt.

```rune main
println!(
    "{} {}",
    2 + 3 * 4,
    (2 + 3) * 4,
);
println!("{}", 1 << 4 | 1);
```
```output
14 20
17
```

Text can be joined with `+`. There is no `++`; write `n += 1`.
See: numbers, if
