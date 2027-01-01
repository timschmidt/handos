# Frequent mistakes
Words: error, problem, help, debug, missing, wrong, message

What the messages mean:

- *No local variable* or *Missing item*: a name is misspelt, or a `let` is missing. Capital letters count.
- *Missing instance function*: this kind of value has no such method. `dbg!(x)` shows what `x` really is. Often it is still an [Option](option) and must be unpacked first.
- *Expected number type, but found f64* or *Unsupported binary operation MUL on f64 and i64*: whole numbers and decimals do not mix. Write `n as f64`, see [Numbers](numbers).
- *Unsupported binary operation ADD on Option*: the value is still packed in an [Option](option). With `String` in it: join texts with a [template](text), not with `+`.
- *Missing index* or *Missing field*: the place or key is not there. Use `get`, see [Lists](vectors) and [Objects](objects).
- *Missing protocol function DISPLAY_FMT*: `{}` shows numbers and texts only. Write `{:?}` for lists, objects and options.
- *cannot be compared*: `==` stops the program for some values of different kinds, such as an object and `()`. Ask first, see [What kind of value is it?](types).
- *got nothing to show*: a function gave `()`, because there is a `;` behind its last line, or an `if` without `else`.
- *The state has … KB*: see [How large an app can be](limits).
- *Wrong number of arguments*: look at the function's page. If it is a function of yours that HandOS calls: a button and a line of the page's menu give it only the state, a row also its number.
- *Numerical overflow*, *Numerical underflow* or *Division by zero*: often `list.len() - 1` with an empty list; see [Numbers](numbers).

When there is no message:

- *Nothing happens* in an `async` function: `.await` is missing.
- *The function gives nothing back*, that is `()`: there is a `;` behind its last line.
- *Both lists changed*: they are the same list, see [Variables](variables). It is the same with texts.
- *The condition never fits*: only `true` counts, not `1` or a full list.
- *The button does nothing*: `view` works with a value that is not in the state. Keep it in `s`.
- *A change of the start function does nothing*: it runs only while nothing is saved, see [When the state changes](app-state).
- *The app stops after a change*: the saved state is from the old version, see [When the state changes](app-state).

## Find a mistake
Put `dbg!(value);` before the line that fails; it prints the value to Output. Try a small piece in a script with `main`. Make one change at a time.

```rune main
let list = ["Ash"];
let first = list.get(0);
println!("{first:?}");
println!(
    "{}", first.unwrap_or("none"),
);
```
```output
Some("Ash")
Ash
```
See: errors, start
