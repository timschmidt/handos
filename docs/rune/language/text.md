# Text
Words: string, char, character, template, backtick, quote, escape, letters

A text stands in `"`. The type is called `String`.

```rune main
let name = "Ada";
let hello = "Hello " + name;
println!(
    "{hello}, {} letters",
    name.len(),
);
```
```output
Hello Ada, 3 letters
```

`len()` counts bytes: `é` has two. To count letters use `name.chars().count()`.

## Signs with a backslash
`\n` is a new line, `\"` a quote, `\\` a backslash, `\t` a tab, `\u{20ac}` the sign with this number.

## Templates
Between backticks, `${ }` takes any expression. It is the shortest way to put a text together.

```rune main
let n = 3;
let s = `${n} teas, ${n * 2} eggs`;
println!("{s}");
```
```output
3 teas, 6 eggs
```

A template shows numbers and text. For lists and objects use `format!("{:?}", list)`, for digits behind the point `format!("{:.2}", x)`: see [Formats](format).

## Add to a text
A text is shared like a list: see [Variables](variables). So begin with `String::new()`, or with `clone()` if the old text is still needed.

```rune main
let log = String::new();
log += "One. ";
log.push_str("Two.");
println!("{log}");
```
```output
One. Two.
```

## Take apart
```rune main
let line = "milk, bread,eggs";
for part in line.split(",") {
    println!("{}", part.trim());
}
println!(
    "{}", line.contains("bread"),
);
println!(
    "{}", line.replace(",", ";"),
);
```
```output
milk
bread
eggs
true
milk; bread;eggs
```

## Characters
A single character stands in `'`. `chars()` gives them one by one.

```rune main
let n = 0;
for c in "a man".chars() {
    if c == 'a' {
        n += 1;
    }
}
println!("{n}");
```
```output
2
```
See: format, std::string::String, numbers
