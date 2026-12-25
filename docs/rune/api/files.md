# files
Files outside the app's folder. The owner chooses each one.
Words: file, open, save, import, export

## async files::open() -> Option<Object>
Lets the owner choose a text file. Gives an object with `name` and `text`, or `None` after Cancel.
Gives: #{ name: "trees.csv", text: "Ash,4" }

```rune
let file = files::open().await;
if let Some(f) = file {
    println!(
        "{}: {} letters",
        f.name,
        f.text.len(),
    );
}
```

## async files::save(name: String, text: String) -> bool
Lets the owner choose where to save a text. `name` is only the first idea. True if it was saved.

```rune
let text = "Ash,4\nBirch,2\n";
let name = "trees.csv";
if files::save(name, text).await {
    ui::toast("Saved");
}
```
