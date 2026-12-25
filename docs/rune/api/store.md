# store
What the app keeps besides its state, in a folder of its own.
Words: save, file, keep, storage

Small things belong into the state, which is saved by itself. Use `store` for what is large or seldom needed: a long list, a text, a record of last year. There is room for 32 files, together 128 KB. Names may have letters, digits, `-`, `_` and `.`.

## store::get(name: String) -> Option<any>
Reads a value that [store::set](store::set) wrote. `None` if there is none.
Gives: 120

```rune
store::set("best", 120);
let best = store::get("best")
    .unwrap_or(0);
println!("{best}");
```

## store::set(name: String, value: any)
Keeps a value under a name. It can be a number, a text, true or false, a list or an object of these.

```rune
store::set("colours", [
    "black", "white",
]);
```

## store::remove(name: String)
Forgets a value or a text file. Nothing happens if there is none.

```rune
store::set("old", 1);
store::remove("old");
```

## store::names() -> Vec
The names of all values and text files that the app keeps.

```rune
for name in store::names() {
    println!("{name}");
}
```

## store::read(name: String) -> Option<String>
Reads a text file in the app's folder. `None` if there is none.

```rune
let text = store::read("log.txt")
    .unwrap_or("");
println!("{} letters", text.len());
```

## store::write(name: String, text: String)
Writes a text file in the app's folder. An old one of this name is replaced.

```rune
store::write(
    "log.txt", "First line\n",
);
```
