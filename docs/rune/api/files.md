# files
Text files on the card. The owner chooses each one, or a folder, and the app gets only that.
Words: file, folder, open, save, import, export, csv, card

A file can have 32 KB. Files that are larger, or are no text, cannot be chosen. If a page cannot be shown, such as without a card or with a text that is too long, HandOS says why, and it is as after Cancel.

## async files::open() -> Option<Object>
Lets the owner choose a text file. Gives an object with `name` and `text`, or `None` after Cancel.
Asks: files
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
Lets the owner choose where to save a text. `name` is only the first idea. A file that is there already stays, and the new one gets a number. True if it was saved.
Asks: files

```rune
let text = "Ash,4\nBirch,2\n";
let name = "trees.csv";
if files::save(name, text).await {
    ui::toast("Saved");
}
```

## async files::folder() -> Option<Object>
Lets the owner choose a folder. Gives an object with its `name` and the names of its `files`, 200 at most, or `None` after Cancel. Until the app is closed, [files::read](files::read) can read them.
Asks: files
Gives: #{ name: "Trees", files: ["ash.txt"] }

```rune
let folder = files::folder().await;
if let Some(f) = folder {
    let n = f.files.len();
    ui::toast(`${n} files`);
}
```

## async files::read(name: String) -> Result<String>
Reads a text file of the folder that was chosen last. One after the other: wait for the first before you read the next.
Asks: files

```rune
let f = files::folder().await?;
for name in f.files {
    let text = files::read(name)
        .await?;
    println!("{}", text.len());
}
Ok(())
```
