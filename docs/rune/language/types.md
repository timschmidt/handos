# What kind of value is it?
Words: is, type, not, check, convert, bool, dynamic

Values know their type, variables do not. `is` asks for it, `is not` for the opposite.

```rune
fn kind(v) {
    match v {
        v if v is i64 =>
            "whole number",
        v if v is f64 => "decimal",
        v if v is String => "text",
        v if v is bool =>
            "true or false",
        v if v is Vec => "list",
        v if v is Object =>
            "object",
        _ => "something else",
    }
}

pub fn main() {
    let all = [
        1, 1.5, "a", true,
        [], #{}, 'c',
    ];
    for v in all {
        println!("{}", kind(v));
    }
}
```
```output
whole number
decimal
text
true or false
list
object
something else
```

## Compare different kinds
Numbers, texts, objects and options are only compared with their own kind: `#{} == ()` stops the program, and so does `"a" == 1`. If it is not certain what a value is, ask first. For [options](option) use `is_none()`.

```rune main
let v = #{ name: "Ash" };
if v is Object && v == #{} {
    println!("empty");
} else if v is Object {
    println!("an object");
}
```
```output
an object
```

## Change the type
- `n as f64`, `x as i64`: between numbers, see [Numbers](numbers)
- `"12".parse::<i64>()`, `"1.5".parse::<f64>()`: from a text, as a [Result](errors)
- `format!("{}", n)` or `` `${n}` ``: to a text
See: numbers, text, match
