# First steps
Words: println, print, comment, hello, semicolon, beginner, example

A program is a list of *statements*, each with a `;` at its end. They run from top to bottom.

```rune
pub fn main() {
    println!("Hello");
    // A comment, for people only.
    let name = "Ada";
    println!("Hello {name}");
}
```
```output
Hello
Hello Ada
```

- `fn main()` is a [function](functions). What it does stands between `{` and `}`.
- `let` makes a [variable](variables): a name for a value.
- `println!` prints a line to Output. A name in `{ }` is replaced by its value; see [Formats](format).
- `/* This too is a comment, */` even over several lines.

## Look inside
`dbg!` prints any value in the way a program would write it. Use it when something is not as you think.

```rune main
let list = [1, "two", 3.0];
dbg!(list);
println!("{list:?}");
```

## The last line counts
A block in `{ }` has a value: its last line, if there is no `;` behind it. This is how functions give something back.

```rune main
let price = {
    let one = 3;
    one * 4
};
println!("{price}");
```
```output
12
```
See: variables, if, functions, app
