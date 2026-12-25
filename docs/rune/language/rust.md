# If you know Rust
Words: rust, difference, borrow, ownership, types

Rune looks like Rust, with these differences:

- No types are written. Wrong types are found when the program runs.
- No `mut`, no `&`, no lifetimes. Vectors, objects and structs are counted references, so `let b = a;` shares them.
- Traits cannot be written, only `impl` for your own types. No `pub` before the functions in it.
- `#{ a: 1 }` is an anonymous object with fields.
- `` `${x}` `` is a template.
- `[1, "a"]` is a `Vec` of anything; `vec!` is not needed.
- `x is String` asks for a type.
- `select { }` is part of the language. Generators, streams, `HashMap`, `HashSet` and `VecDeque` are not in HandOS; use objects and lists.
- Whole numbers are `i64` or `u64`, decimals `f64`. An overflow is always an error.
- `match` need not cover all cases; without a fitting one it gives `()`.
- Parameters of types stand only at calls: `collect::<Vec>()`, `parse::<i64>()`.
See: variables, types, objects
