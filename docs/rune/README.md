# Texts of the reference on the device

`cargo xtask reference` makes `crates/hand-reference/data/reference.bin` from these files. `cargo xtask reference examples` compiles and runs all examples with the real Rune; it needs Rust 1.100. An ordinary test fails if a text was changed and one of the two was not run.

| Files | Written by | Holds |
|---|---|---|
| `language/*.md` | us, after Rune's book | chapters about the language, for people who write a small app on the device |
| `api/*.md` | us | the HandOS functions: the one source of names, arguments, descriptions, permissions and examples |
| `std.txt` | `cargo xtask reference rune` | the documentation inside Rune's modules at the commit named in `crates/hand-reference/tests/original/Cargo.toml` |
| `std.md` | us | our own words for the standard functions used most; they replace the text in `std.txt` |

## Format

A file in `api` starts with `# module` and one sentence. Each function follows as `## declaration`:

    ## async gps::here() -> Result<Place>
    Finds the place now. More sentences.
    Asks: gps

The first sentence is the line of help in the editor.

- **Declarations:** `ui::Page::button(text: String, call: fn(s)) -> Page` is called on a value, because `Page` has a capital letter. `## type ui::Page` describes a type and is no function.
- **Types:** `String`, `i64`, `f64`, `number` (one of these two), `bool`, `Vec`, `Object`, `Place`, `any`, `Option<…>`, `Result<…>`, `fn(s, …)`, and the types of the module.
- **Lines with a name:** `Words:` other words that lead to the page, `Asks:` the permission, `See:` more pages, `Gives:` a sample of an object that comes back (`Sample:` for all records of a module).
- **Links:** `[text](ui::list)`, or `(loops)` for a chapter by its file name. One that leads nowhere stops the build.
- **Examples:** a block `rune` holds a whole program with `main` or `view`, or only statements; "Try" then puts `main` around them. `rune draw` holds the lines of a drawing function. `rune part` is only compiled. `rune fails` must stop with an error. A block `output` after it is compared with what was printed.
- **Width:** code has 35 columns at most, as many as the reader shows.

## Source and licence

Chapters after *The Rune Programming Language* and `std.txt`: copyright John-John Tedro, and for parts of the standard functions the Rust Project Developers; both MIT or Apache-2.0. HandOS uses them under MIT, see `crates/hand-reference/licenses/rune-MIT.txt`.
