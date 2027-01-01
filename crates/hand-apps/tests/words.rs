//! Words that no screen shows any more are taken out again.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

/// What a `Strings` is called where it is read. Whoever gives it another name
/// adds that here.
const CALLED: [&str; 5] = ["s", "w", "words", "strings", "EN"];

fn is_letter(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Collects `name` from each `s.name`, but not from the call `s.name()`.
fn read(text: &str, called: &[&str], used: &mut BTreeSet<String>) {
    for (at, _) in text.match_indices('.') {
        let (before, after) = (text[..at].trim_end(), text[at + 1..].trim_start());
        let of = &before
            [before.rfind(|c| !is_letter(c)).map_or(0, |i| i + before[i..].chars().next().unwrap().len_utf8())..];
        let (name, rest) = after.split_at(after.find(|c| !is_letter(c)).unwrap_or(after.len()));
        if called.contains(&of) && !rest.starts_with('(') {
            used.insert(name.into());
        }
    }
}

fn read_all(dir: &Path, used: &mut BTreeSet<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            read_all(&path, used);
        } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("hand-apps/src/strings.rs") {
            read(&fs::read_to_string(&path).unwrap(), &CALLED, used);
        }
    }
}

/// The compiler does not see it, since the fields are public. This looks at
/// the text only: a name that something else has as well may slip through.
#[test]
fn every_word_is_on_some_screen() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let words = fs::read_to_string(crates.join("hand-apps/src/strings.rs")).unwrap();
    let (_, list) = words.split_once("\nstrings! {\n").unwrap();
    let (list, functions) = list.split_once("\n}\n").unwrap();
    let mut used = BTreeSet::new();
    read(functions, &["self"], &mut used);
    for entry in fs::read_dir(crates).unwrap() {
        let src = entry.unwrap().path().join("src");
        if src.is_dir() {
            read_all(&src, &mut used);
        }
    }
    read_all(&crates.with_file_name("fw").join("src"), &mut used);
    let names = list.lines().filter_map(|l| l.strip_prefix("    ")?.split_once(": ")).map(|l| l.0);
    let names: Vec<_> = names.filter(|n| n.chars().all(is_letter)).collect();
    assert!(names.len() > 1000, "the list of words looks different now: {}", names.len());
    let idle: Vec<_> = names.into_iter().filter(|n| !used.contains(*n)).collect();
    assert!(idle.is_empty(), "no screen shows these words of strings.rs: {idle:?}");
}
