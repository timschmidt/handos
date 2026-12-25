# Formats
Words: format, println, digits, width, align, pad, round, decimals

`format!` makes a text, `println!` prints it. Each `{ }` takes one value: in order, by number, or by name.

```rune main
let n = 5;
println!("{} and {}", 1, 2);
println!("{1} {0}", "a", "b");
println!("{n}");
println!("{{n}}");
```
```output
1 and 2
b a
5
{n}
```

## Behind a colon
- `{:.2}` two digits behind the point, for decimals
- `{:5}` at least five signs wide
- `{:>5}` to the right, `{:<5}` to the left, `{:^5}` in the middle
- `{:05}` with zeros in front
- `{:?}` as a program would write it; works with lists and objects
- `{:x}` and `{:b}` whole numbers with the digits 0 to f, or 0 and 1

```rune main
println!("{:.2}", 3.14159);
println!("[{:>5}]", 42);
println!("[{:<5}]", 42);
println!("{:02}:{:02}", 9, 5);
println!("{:?}", ["a", "b"]);
println!("{:x}", 255);
```
```output
3.14
[   42]
[42   ]
09:05
["a", "b"]
ff
```

Between backticks there are templates, which take `${ }` without formats: see [Text](text).
See: std::fmt::format, std::io::println
