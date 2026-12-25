# clip
What was cut or copied.
Words: clipboard, copy, paste

## clip::get() -> Option<String>
The copied text, or `None`. A password copied from the Vault is never given.
Asks: clip

```rune
if let Some(text) = clip::get() {
    println!("{text}");
}
```

## clip::set(text: String)
Copies a text, so that it can be pasted in any app.

```rune
clip::set("38.89, -77.03");
```
