//! What the text formats make of files that are odd, damaged or cut:
//! through the converter, as the shelf reads them.

#[path = "common/epubkit.rs"]
mod kit;

use hand_books::convert::{Converter, Format};
use hand_books::norm::Sink;
use kit::paragraphs;

struct Out(Vec<u8>);
impl Sink for Out {
    fn put(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
    fn room(&self) -> usize {
        1024
    }
}

/// (paragraph kind, text) of a file, fed in pieces of `piece` bytes.
fn read(format: Format, file: &[u8], piece: usize) -> Vec<(u8, String)> {
    let mut c = Converter::new(format, &file[..file.len().min(512)], file.len() <= 512);
    let mut out = Out(Vec::new());
    if format == Format::Epub {
        c.begin_part(file, true);
    }
    for p in file.chunks(piece) {
        let mut at = 0;
        while at < p.len() {
            at += c.feed(&p[at..], &mut out);
            let _ = c.take_toc();
        }
    }
    if format == Format::Epub {
        c.end_part(&mut out);
    }
    c.finish(&mut out);
    paragraphs(&out.0)
}

/// The same in one piece and byte by byte.
fn show(format: Format, file: &[u8]) -> Vec<(u8, String)> {
    let a = read(format, file, 512);
    assert_eq!(a, read(format, file, 1), "the pieces make a difference");
    a
}

fn want(w: &[(u8, &str)]) -> Vec<(u8, String)> {
    w.iter().map(|(k, t)| (*k, t.to_string())).collect()
}

/// Regression: a Markdown file that begins with a rule
/// (`---`) and has no second one was an empty book: all of it was taken for
/// front matter. With a second rule further on, the text before it was
/// missing.
#[test]
fn regress_a_rule_at_the_top_made_an_empty_book() {
    let md = |t: &str| show(Format::Md, t.as_bytes());
    assert_eq!(md("---\n\n# One\n\nText.\n"), want(&[(1, "One"), (0, "Text.")]));
    assert_eq!(md("---\n# One\nText.\n\n---\n\nMore."), md("# One\nText.\n\n---\n\nMore."));
    assert_eq!(
        md("---\nIt was a dark and stormy night in the harbour.\n\nMore."),
        want(&[(0, "It was a dark and stormy night in the harbour."), (0, "More.")])
    );
    // Short lines and long ones; a word alone; a line in another script.
    assert_eq!(md("---\nNight fell.\n"), want(&[(0, "Night fell.")]));
    assert_eq!(md("---\nНочь была тёмной и бурной.\n"), want(&[(0, "Ночь была тёмной и бурной.")]));
    // Front matter still is: keys (long ones too), lists, nested keys,
    // values longer than what is looked at, a blank line in it; `...` ends
    // it as well.
    let front = "---\ntitle: A Book with a Long Title Indeed\nauthors:\n  - name: One\n- two\n\n\
                 a_very_long_key_indeed_it_is: x\ndate: 2026-12-30\n";
    for end in ["---", "..."] {
        assert_eq!(md(&format!("{front}{end}\nText.")), want(&[(0, "Text.")]), "{end}");
    }
}

/// Regression: a form feed at the start of a line, where old
/// texts have it, was taken for a space: the paragraphs of two pages ran
/// together.
#[test]
fn regress_a_page_break_joined_two_pages() {
    let p = want(&[(0, "End of the page."), (0, "The next one, going on.")]);
    assert_eq!(show(Format::Txt, b"End of the page.\n\x0CThe next one,\ngoing on.\n"), p);
    assert_eq!(show(Format::Txt, b"End of the page.\x0CThe next one,\ngoing on.\n"), p);
    assert_eq!(show(Format::Txt, "End of the page.\u{2029}The next one,\ngoing on.".as_bytes()), p);
}

/// Regression: a file that says `encoding="utf-16"` but was
/// saved in UTF-8 (a common slip of converters) was read as UTF-16: a page
/// of Chinese characters and boxes. What can be read as ASCII is no UTF-16.
#[test]
fn regress_a_wrong_utf16_declaration_was_believed() {
    for name in ["utf-16", "UTF-16LE", "utf-16be"] {
        let x = format!("<?xml version=\"1.0\" encoding=\"{name}\"?><html><body><p>Fähre №1</p></body></html>");
        assert_eq!(show(Format::Epub, x.as_bytes()), want(&[(0, "Fähre №1")]), "{name}");
        let x = format!("<html><head><meta charset=\"{name}\"/></head><body><p>Fähre №1</p></body></html>");
        assert_eq!(show(Format::Epub, x.as_bytes()), want(&[(0, "Fähre №1")]), "{name} in a <meta>");
        let x = format!(
            "<?xml version=\"1.0\" encoding=\"{name}\"?><FictionBook><body><p>Fähre №1</p></body></FictionBook>"
        );
        assert_eq!(show(Format::Fb2, x.as_bytes()), want(&[(0, "Fähre №1")]), "{name}, FB2");
    }
}

/// FB2: a subtitle, an annotation read as text, comments as footnotes'
/// kind, and more open elements than are kept track of.
#[test]
fn fb2_odd_structure() {
    let fb = |b: &str| show(Format::Fb2, format!("<FictionBook>{b}</FictionBook>").as_bytes());
    assert_eq!(
        fb("<body><section><title><p>One</p></title><subtitle>* * *</subtitle><annotation><p>About.</p></annotation>\
            <p>Text<empty-line/>more</p></section></body>"),
        want(&[(1, "One"), (4, "* * *"), (5, "About."), (0, "Text"), (10, ""), (0, "more")])
    );
    // Notes: their titles are no chapters.
    assert_eq!(
        fb("<body name=\"comments\"><section><title><p>1</p></title><p>A note.</p></section></body>"),
        want(&[(4, "1"), (0, "A note.")])
    );
    // Forty nested sections, closed or not: nothing is lost.
    let deep = "<section>".repeat(40);
    let up = "</section>".repeat(40);
    for (a, b) in [(deep.as_str(), up.as_str()), (deep.as_str(), ""), ("", up.as_str())] {
        let t = fb(&format!("<body>{a}<p>In</p>{b}<p>After</p></body>"));
        assert_eq!(t.iter().map(|p| p.1.as_str()).collect::<Vec<_>>(), ["In", "After"]);
    }
}

/// XHTML as programs that are not careful write it: attributes without
/// quotes or values, a value without a name, declarations, `<p/>`,
/// scripts, end tags with nothing to end.
#[test]
fn careless_xhtml() {
    let x = |b: &str| show(Format::Epub, format!("<html><body>{b}</body></html>").as_bytes());
    for p in [
        "<p>Text</p>",
        "<p hidden>Text</p>",
        "<p hidden >Text</p>",
        "<p a b=c>Text</p>",
        "<p a/><p>Text</p>",
        "<p a /><p>Text</p>",
        "<p class=>Text</p>",
        "<p class=x>Text</p>",
        "<p \"x\">Text</p>",
        "<p = 'x>y'>Text</p>",
        "<!><p>Text</p>",
        "<!DOCTYPE x><![CDATX[ no ]]><p>Text</p>",
        "<p><![CDATA[Text]]></p>",
        "<p/>Text<p/>",
        "</i></b></ul></li><p>Text</p>",
        "<script>var a = '</b>';<p>no</p></script><p>Text</p>",
        "<p>Text</p><script><ul><li>no</li></ul></script>",
    ] {
        assert_eq!(x(p), want(&[(0, "Text")]), "{p}");
    }
    // `<br/>` and `<hr/>` in a paragraph.
    assert_eq!(x("<p>One<br/>two<hr/>three</p>"), want(&[(0, "One"), (0, "two"), (10, ""), (0, "three")]));
    // An end tag with nothing to end, deeper than is kept track of.
    let t = x(&format!("{}<p>In</p>{}<p>After</p>", "<div>".repeat(50), "</div>".repeat(60)));
    assert_eq!(t, want(&[(0, "In"), (0, "After")]));
}

/// Markdown's other marks: fences of `~`, tabs in code, lines of code
/// longer than what a line is judged by, rules of `*` and `_`.
#[test]
fn markdown_other_marks() {
    let md = |t: &str| show(Format::Md, t.as_bytes());
    let long = "x".repeat(60);
    assert_eq!(
        md(&format!("~~~\n\tif a:\n{long}\ty\n```\n~~~\n***\nText\n\n___\n")),
        want(&[(7, "if a:"), (7, &format!("{long} y")), (7, "```"), (10, ""), (0, "Text"), (10, "")])
    );
}

/// The declared encodings, by the names files give them.
#[test]
fn encoding_names() {
    let cp1251 = kit::cp1251("Мир");
    for (names, bytes, text) in [
        (&["windows-1251", "CP1251", "win-1251"][..], &cp1251[..], "Мир"),
        (&["koi8-r", "KOI8R", "koi8-u"], &[0xED, 0xC9, 0xD2], "Мир"),
        (&["iso-8859-1", "latin1", "windows-1252", "cp1252", "us-ascii"], b"\xE9t\xE9", "été"),
        (&["utf-8", "UTF8", "no-such-thing"], "Мир".as_bytes(), "Мир"),
    ] {
        for n in names {
            for q in ['"', '\''] {
                let mut x = format!("\n<?xml version='1.0' encoding = {q}{n}{q}?><html><body><p>").into_bytes();
                x.extend_from_slice(bytes);
                x.extend_from_slice(b"</p></body></html>");
                assert_eq!(show(Format::Epub, &x), want(&[(0, text)]), "{n}");
            }
        }
    }
    // A name without quotes is none.
    let x = "<?xml version='1.0' encoding=windows-1251?><html><body><p>Мир</p></body></html>";
    assert_eq!(show(Format::Epub, x.as_bytes()), want(&[(0, "Мир")]));
    // Half a character at the end of UTF-16, and halves of pairs.
    let mut u: Vec<u8> = vec![0xFF, 0xFE];
    for c in ['a' as u16, 0xD800, 0xD801, 0xDC00, 'b' as u16, 0xDC00, 'c' as u16, 0xD800] {
        u.extend_from_slice(&c.to_le_bytes());
    }
    assert_eq!(show(Format::Txt, &u), want(&[(0, "a\u{FFFD}\u{10400}b\u{FFFD}c\u{FFFD}")]));
}
