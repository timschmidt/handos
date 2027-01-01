//! The files of translations: what the tool reads, writes and moves.
use hand_apps::strings::{EN, Strings};
use hand_languages::make::*;

const SOURCE: &str = include_str!("../../hand-apps/src/strings.rs");

fn words() -> Vec<Word> {
    english(SOURCE).unwrap()
}

/// The tool reads the source by itself. If it misses a text, all after it
/// would be in the wrong places.
#[test]
fn the_tool_finds_the_texts_of_the_program() {
    let (ours, found) = (hand_words::texts(&EN), words());
    for (i, (t, w)) in ours.iter().zip(&found).enumerate() {
        assert!(*t == w.text || (w.is_optional && t.is_empty()), "{i}, {}: {t:?}, {:?}", w.key(), w.text);
    }
    assert_eq!(ours.len(), found.len());
}

#[test]
fn every_table_stands_for_these_words() {
    for (code, table) in hand_languages::TABLES {
        let t = hand_words::Table::open(table).unwrap();
        assert_eq!(t.form.code, code.as_bytes());
        let room = vec![0; hand_words::needs::<Strings>(&t)].leak();
        let w = hand_words::load(table, &EN, room, &mut [0; hand_words::SCRATCH]).unwrap();
        assert_eq!(w.home, "HandOS");
        assert_ne!(w.cancel, "Cancel");
        assert_eq!(hand_languages::table(code), Some(table));
    }
    assert_eq!(hand_languages::table("en"), None);
}

fn list(fields: &str) -> Vec<Word> {
    english(&format!("use x;\n\nstrings! {{\n{fields}\n}}\n")).unwrap()
}

const FEW: &str = r#"    /// What the first one is for.
    home: &'static str = "Home",
    // Two lines
    // about these.
    pairs: [(&'static str, &'static str); 2] = [("a \"b\"", "c\nd"), ("long \
        line", "")],

    // Nothing to do with the next one.

    usb: &'static str = usb("Cable"),
    rows: [Item; 2] = [item("One", "why", &["x", "y"]), item("Two", "", &[])],"#;

#[test]
fn a_list_is_read_as_the_compiler_does() {
    let w = list(FEW);
    let t: Vec<_> = w.iter().map(|w| w.text.as_str()).collect();
    assert_eq!(t[..6], ["Home", "a \"b\"", "c\nd", "long line", "", "Cable"]);
    assert_eq!(t[6..14], ["One", "why", "x", "y", "", "", "", ""]);
    assert_eq!(t[14..], ["Two", "", "", "", "", "", "", ""]);
    assert_eq!((w[0].key().as_str(), w[3].key().as_str(), w[14].key().as_str()), ("home", "pairs.2", "rows.8"));
    assert_eq!(
        (w[0].note.as_str(), w[2].note.as_str(), w[5].note.as_str()),
        ("/ What the first one is for.\n", "Two lines\nabout these.\n", "")
    );
    assert_eq!(w.iter().filter(|w| w.is_optional).count(), 1);
}

fn po(words: &[Word], text: impl Fn(&str) -> String) -> Po {
    let mut po = Po { head: "# Ours.\nmsgid \"\"\nmsgstr \"\"".into(), ..Po::default() }.updated(words);
    po.entries.iter_mut().for_each(|e| e.text = text(&e.english));
    po
}

#[test]
fn a_file_says_the_same_when_it_is_read_again() {
    let w = list(FEW);
    let mut po = po(&w, |t| format!("<{t}>\t\x1b[1m \\ \"ä\""));
    po.entries[2].is_old = true;
    let file = po.write(&w);
    assert!(file.contains("#. Two lines\n#. about these.\nmsgctxt \"pairs.0\"\nmsgid \"a \\\"b\\\"\"\n"), "{file}");
    assert_eq!(Po::read(&file).unwrap(), po);
    assert_eq!(Po::read(&file).unwrap().updated(&w).write(&w), file);
    for bad in ["msgid \"x\"\nmsgstr \"y\"", "msgctxt \"x\nmsgid \"x\"", "nonsense", "msgctxt \"a\" b"] {
        assert!(Po::read(&format!("#\n\n{bad}\n")).is_err(), "{bad}");
    }
}

/// Somebody adds, moves and changes English words: what was translated stays
/// with its text, and nothing stale is shown.
#[test]
fn translations_follow_their_texts() {
    let before = list("    a: T = \"One\",\n    b: [T; 3] = [\"Two\", \"Three\", \"Four\"],\n    gone: T = \"Five\",");
    let old = po(&before, str::to_uppercase);
    let now = list("    b: [T; 4] = [\"Two\", \"New\", \"Three\", \"Vier\"],\n    a: T = \"One\",");
    assert_eq!(texts(&now, &old), [Some("TWO"), None, Some("THREE"), None, Some("ONE")]);
    let new = old.updated(&now);
    let shown: Vec<_> = new.entries.iter().map(|e| (e.key.as_str(), e.text.as_str(), e.is_old)).collect();
    // The third was "Four" at its old place, which has moved away or changed.
    assert_eq!(shown[0], ("b.0", "TWO", false));
    assert_eq!(shown[2], ("b.2", "THREE", false));
    assert_eq!(shown[4], ("a", "ONE", false));
    assert!(shown[1].2, "{shown:?}");
    assert_eq!(shown[3], ("b.3", "", false));
    assert_eq!(texts(&now, &new), [Some("TWO"), None, Some("THREE"), None, Some("ONE")]);
}

/// A text with a place too few, or a line too many, is as good as none.
#[test]
fn what_cannot_stand_there_is_left_out() {
    let w = list("    a: T = \"{} left\",\n    b: T = \"Now\",\n    c: T = \"Off\",");
    let bad = po(&w, |t| if t == "Off" { "Aus".into() } else { "x\ny".into() });
    assert_eq!(texts(&w, &bad), [None, None, Some("Aus")]);
}
