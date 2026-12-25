//! Compares the highlighting with that of the real Rune, by hand:
//!
//! ```sh
//! cd tests/original && cargo +esp-1.100 build --release --target-dir <folder>
//! RUNE_ORIGINAL=<folder>/release/hand-edit-original RUNE_SCRIPTS=<checkout of rune> \
//!     cargo test -p hand-edit --test original -- --include-ignored
//! ```

mod common;

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use common::*;
use hand_edit::lex::{Class, Lexer};

struct Mine {
    /// The class of each byte as `rune::highlight` has it.
    bytes: Vec<&'static str>,
    /// What is no space or comment, put together where a line cut it.
    spans: Vec<(usize, usize)>,
    /// Rune refuses it.
    bad: bool,
    /// Text, comments or templates inside of a template, which Rune's
    /// highlighting only counts braces in.
    nested: bool,
    /// Deeper than we go.
    deep: bool,
    /// Ends in `'a`.
    open: bool,
}

fn name(c: Class) -> &'static str {
    match c {
        Class::Space => "whitespace",
        Class::Comment => "comment",
        Class::Doc => "doc-comment",
        Class::Keyword => "keyword",
        Class::Ident => "ident",
        Class::Number => "number",
        Class::Str => "string",
        Class::Char => "char",
        Class::Byte => "byte",
        Class::Template => "template",
        Class::Attribute => "attribute",
        Class::Macro => "macro",
        Class::Punctuation => "punctuation",
        Class::Operator => "operator",
        Class::Error => "error",
    }
}

fn mine(source: &str) -> Mine {
    let mut store = Store::sized(source.len() + 10, source.len() + 10, 0, 0);
    let mut e = store.with(source);
    while !e.work(1 << 20) {}
    let mut m = Mine { bytes: Vec::new(), spans: Vec::new(), bad: false, nested: false, deep: false, open: false };
    // Templates around, and the class of what the last line left open.
    let (mut depth, mut open) = (0usize, None);
    for l in 0..e.text().lines() {
        let mut lex = Lexer::line(e.text(), l);
        if l > 0 {
            let class = if lex.state().is_code() { "whitespace" } else { open.unwrap_or("template") };
            m.bytes.push(if depth > 0 { "template" } else { class });
            if !lex.state().is_code() && class != "comment" {
                // The line feed belongs to it.
                let at = e.text().start(l);
                match m.spans.last_mut().filter(|s| s.1 == at - 1 && open.is_some()) {
                    Some(s) => s.1 = at,
                    None => m.spans.push((at - 1, at)),
                }
            }
        }
        let mut goes_on = !lex.state().is_code();
        while let Some(t) = lex.next() {
            let class = name(t.class);
            m.bad |= t.class == Class::Error;
            m.open |= t.class == Class::Error && t.end == source.len() && source[t.start..].contains('\'');
            let opens = t.class == Class::Template && t.end == t.start + 1 && t.first == b'`' && !goes_on && {
                let before = m.spans.last().is_none_or(|_| true);
                before && lex.state().is_template() && e.text().byte(t.start) == b'`'
            };
            if opens {
                depth += 1;
                m.nested |= depth > 1;
                m.deep |= depth > 4;
            }
            let closes = t.class == Class::Template && !opens && !lex.state().is_template() && t.nest == 0;
            if depth > 0 && matches!(t.class, Class::Str | Class::Char | Class::Byte | Class::Comment | Class::Doc) {
                m.nested = true;
            }
            m.bytes.extend(std::iter::repeat_n(if depth > 0 { "template" } else { class }, t.end - t.start));
            if closes {
                depth -= 1;
            }
            // The text and its closing quote are two for Rune.
            let end = if closes { t.end - 1 } else { t.end };
            if !matches!(t.class, Class::Space | Class::Comment) {
                match m.spans.last_mut().filter(|s| goes_on && t.nest == 0 && s.1 == t.start) {
                    Some(s) => s.1 = end,
                    None if end > t.start => m.spans.push((t.start, end)),
                    None => {}
                }
                if closes {
                    m.spans.push((end, t.end));
                }
            }
            goes_on = false;
            open = (!lex.state().is_code() && !opens).then_some(class);
        }
        if e.text().start(l) == e.text().end(l) && !lex.state().is_code() {
            open = open.or(Some("template"));
        }
        m.bad |= l + 1 == e.text().lines() && !lex.state().is_code();
    }
    m.bad |= depth > 0;
    m
}

/// `class start end;` and so on.
fn parse(line: &str) -> Vec<(&str, usize, usize)> {
    let token = |t: &str| {
        let t: Vec<&str> = t.split(' ').collect();
        (t[0].to_string(), t[1].parse().unwrap(), t[2].parse().unwrap())
    };
    line.split(';')
        .filter(|t| !t.is_empty())
        .map(|t| {
            let (_, a, b) = token(t);
            (t.split(' ').next().unwrap(), a, b)
        })
        .collect()
}

fn scripts(dir: &Path, out: &mut Vec<String>) {
    for f in std::fs::read_dir(dir).unwrap() {
        let p = f.unwrap().path();
        if p.is_dir() {
            scripts(&p, out);
        } else if p.extension().is_some_and(|e| e == "rn") {
            out.push(std::fs::read_to_string(p).unwrap());
        }
    }
}

#[test]
#[ignore = "needs the original"]
fn highlighting_agrees_with_rune() {
    let mut sources = Vec::new();
    scripts(Path::new(&std::env::var("RUNE_SCRIPTS").unwrap()), &mut sources);
    let files = sources.len();
    let mut r = Rng(21);
    for i in 0..300_000 {
        let n = 1 + r.below(if i % 10 == 0 { 40 } else { 7 });
        sources.push(source(&mut r, n));
    }
    let mut child = Command::new(std::env::var("RUNE_ORIGINAL").unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let all: Vec<u8> = sources.iter().flat_map(|s| format!("{}\n{s}", s.len()).into_bytes()).collect();
    let writer = std::thread::spawn(move || input.write_all(&all).unwrap());
    let out = child.wait_with_output().unwrap();
    writer.join().unwrap();
    let out = String::from_utf8(out.stdout).unwrap();
    let mut lines = out.lines();
    let (mut spans, mut bytes, mut bad, mut wrong) = (0, 0, 0, 0);
    for (i, s) in sources.iter().enumerate() {
        let highlight = parse(lines.next().unwrap().strip_prefix("highlight ").unwrap());
        let compile = lines.next().unwrap().strip_prefix("compile ").unwrap();
        let m = mine(s);
        // A character without its quote at the very end is none for us. And
        // what begins with `/**/` is sometimes a doc comment for Rune.
        // The class of an attribute hides the templates in it from `mine`.
        let hidden = s.contains('`') && (s.contains("#[") || s.contains("#!["));
        // Nor do we follow a character over the end of a line.
        let over = highlight.iter().any(|t| matches!(t.0, "char" | "byte") && s[t.1..t.2].contains('\n'));
        if m.deep || m.open || over || hidden || s.contains("/**/") {
            continue;
        }
        let mut fail = |what: &str, detail: String| {
            wrong += 1;
            if wrong < 30 {
                println!("{what} {i}: {:?}\n  {detail}", &s[..s.floor_char_boundary(300)]);
            }
        };
        assert_eq!(m.bytes.len(), s.len());
        if !m.nested {
            for &(class, a, b) in
                highlight.iter().take_while(|t| t.0 != "error" && !(compile == "error" && t.2 == s.len()))
            {
                bytes += b - a;
                if let Some(at) = (a..b).find(|&at| m.bytes[at] != class) {
                    fail("highlight", format!("{class} {a}..{b}, not {}", m.bytes[at]));
                    break;
                }
            }
        }
        if compile == "error" || m.bad {
            bad += 1;
            if (compile == "error") != m.bad {
                fail("refused", format!("{compile}, {}", m.bad));
            }
            continue;
        }
        let mut last = (0, 0);
        let mut theirs = Vec::new();
        for (class, a, b) in parse(compile) {
            // The text of a doc comment is a part of the comment.
            let part = class == "Str" && a >= last.0 && b <= last.1 && (a, b) != last;
            if a < b && (a, b) != last && !part && class != "Shebang" {
                theirs.push((a, b));
                last = (a, b);
            }
        }
        // Of the marks around an expression Rune tells only some.
        let mark = |&(a, b): &(usize, usize)| matches!(&s[a..b], "${" | "}");
        let ours: Vec<_> = m.spans.iter().copied().filter(|t| !mark(t)).collect();
        theirs.retain(|t| !mark(t));
        spans += ours.len();
        if ours != theirs {
            let at = ours.iter().zip(&theirs).position(|(a, b)| a != b).unwrap_or(ours.len().min(theirs.len()));
            fail("tokens", format!("{:?}, Rune has {:?}", ours.get(at), theirs.get(at)));
        }
    }
    println!("{files} files, {} sources, {spans} tokens, {bytes} bytes, {bad} refused by both", sources.len());
    assert_eq!(wrong, 0);
}
