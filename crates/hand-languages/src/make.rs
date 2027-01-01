//! From the English words in the source and a file of translations to a table.
//!
//! The files are in the form of gettext (`.po`), which many programs for
//! translators open. Each text has the name of its field as the context, with
//! its place if the field has several: `pages.3`.
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::mem;

/// Where the English words are, from the root of the repository.
pub const ENGLISH: &str = "crates/hand-apps/src/strings.rs";
pub const FOLDER: &str = "languages";
pub const LANGUAGES: [&str; 2] = ["de", "fr"];
/// How many texts a row of settings has: `item` in `strings.rs` fills it up
/// with empty ones.
pub const ITEM: usize = 8;

/// An English text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    /// The field, and its place there if it has several.
    pub name: String,
    pub at: Option<usize>,
    pub text: String,
    /// What the source says above it.
    pub note: String,
    /// A firmware may leave it out.
    pub is_optional: bool,
}

impl Word {
    #[must_use]
    pub fn key(&self) -> String {
        self.at.map_or_else(|| self.name.clone(), |i| format!("{}.{i}", self.name))
    }
}

/// All texts of the list in `strings.rs`, in its order. The list has only
/// names, types, numbers and texts; `usb("…")` marks an optional one, and
/// `item(…)` has [`ITEM`] of them. Other names of structs say nothing here.
pub fn english(source: &str) -> Result<Vec<Word>, String> {
    let (_, list) = source.split_once("\nstrings! {\n").ok_or("no list")?;
    let (list, _) = list.split_once("\n}\n").ok_or("the list has no end")?;
    let (mut words, mut name) = (Vec::<Word>::new(), String::new());
    // What was said since the last text, and what is said about this field.
    let (mut said, mut note) = (String::new(), String::new());
    let mut rest = list;
    let mut is_optional = false;
    // Where the texts of a row of settings begin, inside of one.
    let mut item = None;
    while let Some(c) = rest.chars().next() {
        if let Some(note) = rest.strip_prefix("//") {
            let (line, more) = note.split_once('\n').unwrap_or((note, ""));
            _ = writeln!(said, "{}", line.trim());
            // Before an empty line it is about more than the next field.
            if more.starts_with('\n') {
                said.clear();
            }
            rest = more;
        } else if c == '"' {
            let (text, more) = literal(&rest[1..]).ok_or_else(|| format!("{name}: a text without an end"))?;
            if !said.is_empty() {
                note = mem::take(&mut said);
            }
            words.push(Word { name: name.clone(), at: None, text, note: note.clone(), is_optional });
            (rest, is_optional) = (more, false);
        } else if c.is_alphabetic() || c == '_' {
            let end = rest.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(rest.len());
            let (word, more) = rest.split_at(end);
            let before = &list[..list.len() - rest.len()];
            if more.starts_with(": ") && (before == "    " || before.ends_with("\n    ")) {
                (name, note) = (word.into(), mem::take(&mut said));
                // Its type has no text.
                rest = more.split_once('=').ok_or_else(|| format!("{name}: no value"))?.1;
                continue;
            }
            is_optional |= word == "usb" && more.starts_with('(');
            if word == "item" && more.starts_with('(') {
                item = Some(words.len());
            }
            rest = more;
        } else {
            // Its choices are the last thing in it.
            if c == ']'
                && let Some(from) = item.take()
            {
                let blank =
                    Word { name: name.clone(), at: None, text: String::new(), note: String::new(), is_optional };
                words.resize(from + ITEM, blank);
            }
            if c == '\n' && rest.starts_with("\n\n") {
                said.clear();
            }
            rest = &rest[c.len_utf8()..];
        }
    }
    let mut times = HashMap::<String, usize>::new();
    words.iter().for_each(|w| *times.entry(w.name.clone()).or_default() += 1);
    let mut next = HashMap::<String, usize>::new();
    for w in &mut words {
        let i = next.entry(w.name.clone()).or_default();
        w.at = (times[&w.name] > 1).then_some(*i);
        *i += 1;
    }
    Ok(words)
}

/// What a literal says, from behind its first quote, and what follows it.
fn literal(source: &str) -> Option<(String, &str)> {
    let (mut out, mut rest) = (String::new(), source);
    loop {
        let c = rest.chars().next()?;
        rest = &rest[c.len_utf8()..];
        match c {
            '"' => return Some((out, rest)),
            '\\' => {
                let c = rest.chars().next()?;
                rest = &rest[c.len_utf8()..];
                match c {
                    '\n' => rest = rest.trim_start(),
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'x' => {
                        out.push(char::from(u8::from_str_radix(rest.get(..2)?, 16).ok()?));
                        rest = &rest[2..];
                    }
                    '\\' | '"' | '\'' => out.push(c),
                    _ => return None,
                }
            }
            c => out.push(c),
        }
    }
}

fn quoted(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => _ = write!(out, "\\x{:02x}", c as u32),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// One text in a file of translations.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub english: String,
    /// Empty if there is none.
    pub text: String,
    /// The English has changed since, and nobody has looked at it again.
    pub is_old: bool,
}

impl Entry {
    fn name(&self) -> &str {
        self.key.split('.').next().unwrap_or("")
    }
}

/// A file of translations.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Po {
    /// Its first lines, which belong to the translator.
    pub head: String,
    pub entries: Vec<Entry>,
}

impl Po {
    pub fn read(text: &str) -> Result<Self, String> {
        let mut po = Self::default();
        for (i, part) in text.split("\n\n").enumerate() {
            let mut e = Entry::default();
            let mut at: Option<&mut String> = None;
            let mut ignored = String::new();
            for line in part.lines() {
                let wrong = || format!("not understood: {line}");
                if line.starts_with('#') {
                    e.is_old |= line.starts_with("#,") && line.contains("fuzzy");
                    continue;
                }
                let (word, value) = line.split_at(line.find('"').ok_or_else(wrong)?);
                at = match word.trim() {
                    "msgctxt" => Some(&mut e.key),
                    "msgid" => Some(&mut e.english),
                    "msgstr" => Some(&mut e.text),
                    "" => at,
                    _ => return Err(wrong()),
                };
                let (value, rest) = literal(&value[1..]).ok_or_else(wrong)?;
                if !rest.is_empty() {
                    return Err(wrong());
                }
                at.as_deref_mut().unwrap_or(&mut ignored).push_str(&value);
            }
            if i == 0 && e.key.is_empty() {
                po.head = part.into();
            } else if !e.key.is_empty() {
                po.entries.push(e);
            } else if !part.trim().is_empty() {
                return Err(format!("no context: {part}"));
            }
        }
        Ok(po)
    }

    /// The file, with what the source says about each text.
    #[must_use]
    pub fn write(&self, words: &[Word]) -> String {
        let mut out = format!("{}\n", self.head.trim_end());
        let mut said = "";
        for (w, e) in words.iter().filter(|w| !w.text.is_empty()).zip(&self.entries) {
            out.push('\n');
            // Once for a field with many texts.
            if w.note != said && !w.note.is_empty() {
                w.note.lines().for_each(|l| _ = writeln!(out, "#. {l}"));
            }
            said = &w.note;
            if e.is_old {
                out.push_str("#, fuzzy\n");
            }
            _ = writeln!(out, "msgctxt {}\nmsgid {}\nmsgstr {}", quoted(&e.key), quoted(&e.english), quoted(&e.text));
        }
        out
    }

    /// The entry for a word: under its name, and made from this English text. A
    /// field that got one text more has moved the others.
    fn find(&self, by: &Index<'_>, w: &Word) -> Option<&Entry> {
        by.keys
            .get(w.key().as_str())
            .map(|i| &self.entries[*i])
            .filter(|e| e.english == w.text)
            .or_else(|| by.texts.get(&(w.name.as_str(), w.text.as_str())).map(|i| &self.entries[*i]))
    }

    fn index(&self) -> Index<'_> {
        let mut x = Index { keys: HashMap::new(), texts: HashMap::new() };
        for (i, e) in self.entries.iter().enumerate() {
            x.keys.entry(&e.key).or_insert(i);
            x.texts.entry((e.name(), &e.english)).or_insert(i);
        }
        x
    }

    /// With an entry for each word and no others: an old one where the English
    /// has changed, an empty one where there was none. What is empty in English
    /// is so everywhere.
    #[must_use]
    pub fn updated(&self, words: &[Word]) -> Self {
        let by = self.index();
        let entry = |w: &Word| {
            if let Some(e) = self.find(&by, w) {
                return Entry { key: w.key(), ..e.clone() };
            }
            let old = by.keys.get(w.key().as_str()).map(|i| self.entries[*i].text.clone()).unwrap_or_default();
            Entry { key: w.key(), english: w.text.clone(), is_old: !old.is_empty(), text: old }
        };
        Self { head: self.head.clone(), entries: words.iter().filter(|w| !w.text.is_empty()).map(entry).collect() }
    }
}

struct Index<'a> {
    keys: HashMap<&'a str, usize>,
    texts: HashMap<(&'a str, &'a str), usize>,
}

/// What the screens show for each word, in order: `None` if the language lacks
/// it, or if what it has cannot stand there.
#[must_use]
pub fn texts<'a>(words: &[Word], po: &'a Po) -> Vec<Option<&'a str>> {
    let by = po.index();
    let of = |w: &Word| match po.find(&by, w) {
        _ if w.text.is_empty() => Some(""),
        Some(e) if !e.text.is_empty() && !e.is_old && hand_words::fits(&w.text, &e.text) => Some(e.text.as_str()),
        _ => None,
    };
    words.iter().map(of).collect()
}

/// The table for `hand-words`.
#[must_use]
pub fn table(code: &str, words: &[Word], po: &Po) -> Vec<u8> {
    let mut text = Vec::new();
    for (w, t) in words.iter().zip(texts(words, po)) {
        let t = t.filter(|t| t.is_empty() || *t != w.text).unwrap_or(hand_words::AS_ENGLISH);
        text.extend_from_slice(t.as_bytes());
        text.push(0);
    }
    let least = words.iter().map(|w| if w.is_optional { "" } else { w.text.as_str() });
    let english = hand_words::Hashes {
        all: hand_words::english(words.iter().map(|w| w.text.as_str())),
        least: hand_words::english(least),
    };
    let code = code.as_bytes().first_chunk().copied().expect("two letters");
    let form = hand_words::Form { code, count: words.len() as u16, english, len: text.len() as u32 };
    let (mut ends, mut data) = (Vec::new(), Vec::new());
    for block in text.chunks(hand_words::BLOCK) {
        let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        z.write_all(block).expect("memory");
        data.extend(z.finish().expect("memory"));
        ends.extend_from_slice(&(data.len() as u32).to_le_bytes());
    }
    [&form.bytes()[..], &ends, &data].concat()
}
