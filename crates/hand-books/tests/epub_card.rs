//! EPUB conversion when the card lets it down, and
//! contents lists longer than what is watched for at a time: what the
//! reader gets is the whole book, a note where a part is missing, or a
//! refusal; never a book with a hole that nothing tells of (the text is
//! kept on the card and not made again).

#[allow(dead_code)]
#[path = "../fuzz/src/lib.rs"]
mod bodies;
#[path = "common/epubkit.rs"]
mod kit;

use bodies::{MemStore, block_on, check_stream, check_toc};
use hand_books::epub::{Epub, Fail, Step, Store, Table};
use hand_books::files::{TOC_ENTRY, decode_toc};
use hand_books::inflate::SCRATCH;
use hand_books::norm::{Sink, TocEntry};
use kit::{Part, paragraphs, sentence, zip};

/// What goes wrong on the card.
#[derive(Clone, Copy, Debug)]
enum Fault {
    None,
    /// The reads from the n-th on, so many of them.
    Reads(u32, u32),
    /// Every read that touches these bytes of the book.
    Sector(u32, u32),
    /// The n-th write to a table, or so many reads from the n-th on.
    Put(u32),
    Get(u32, u32),
}

struct Bad {
    st: MemStore,
    fault: Fault,
    reads: u32,
    puts: u32,
    gets: u32,
}

impl Store for Bad {
    async fn read(&mut self, at: u32, buf: &mut [u8]) -> usize {
        self.reads += 1;
        let bad = match self.fault {
            Fault::Reads(n, k) => (n..n + k).contains(&self.reads),
            Fault::Sector(a, b) => at < b && at + buf.len() as u32 > a,
            _ => false,
        };
        if bad { 0 } else { self.st.read(at, buf).await }
    }
    async fn get(&mut self, t: Table, at: u32, buf: &mut [u8]) -> bool {
        self.gets += 1;
        !matches!(self.fault, Fault::Get(n, k) if (n..n + k).contains(&self.gets)) && self.st.get(t, at, buf).await
    }
    async fn put(&mut self, t: Table, at: u32, data: &[u8]) -> bool {
        self.puts += 1;
        !matches!(self.fault, Fault::Put(n) if n == self.puts) && self.st.put(t, at, data).await
    }
}

struct Out<'a>(&'a mut Vec<u8>);
impl Sink for Out<'_> {
    fn put(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
    fn room(&self) -> usize {
        1024usize.saturating_sub(self.0.len())
    }
}

struct Book {
    text: Vec<u8>,
    toc: Vec<TocEntry>,
    damaged: u16,
    /// Reads of the book, writes to and reads from the tables.
    n: (u32, u32, u32),
}

fn convert(book: &[u8], fault: Fault) -> Result<Book, Fail> {
    let mut st = Bad { st: MemStore { book: book.to_vec(), ..MemStore::default() }, fault, reads: 0, puts: 0, gets: 0 };
    let mut mem = vec![0xAAu8; SCRATCH];
    let mut e = Epub::new(book.len() as u32);
    let (mut text, mut out) = (Vec::new(), Vec::new());
    for _ in 0..200_000 {
        let r = block_on(e.step(&mut st, Some(&mut mem), &mut Out(&mut out)));
        text.append(&mut out);
        match r {
            Step::Busy => {}
            Step::Done => {
                let t = &st.st.tables[3];
                let toc: Vec<_> = (0..e.toc_n as usize)
                    .map(|i| decode_toc(&t[i * TOC_ENTRY..(i + 1) * TOC_ENTRY]).expect("an entry"))
                    .collect();
                check_stream(&text);
                check_toc(&text, &toc);
                return Ok(Book { text, toc, damaged: e.damaged, n: (st.reads, st.puts, st.gets) });
            }
            Step::Failed(f) => return Err(f),
            r => panic!("{r:?} with the scratch lent"),
        }
    }
    panic!("the job stalls");
}

/// (title, the paragraph it points at)
fn contents(c: &Book) -> Vec<(String, String)> {
    c.toc
        .iter()
        .map(|e| {
            let at = paragraphs(&c.text[e.offset as usize..]);
            (e.title().to_string(), at.first().map(|p| p.1.clone()).unwrap_or_default())
        })
        .collect()
}

/// A book: per chapter the headings (`<h2 id=…>`), each with text; and
/// the contents list (title, target).
fn book(chapters: &[(&str, Vec<String>)], nav: &[(String, String)]) -> (Vec<u8>, Vec<(u8, String)>) {
    let (mut items, mut spine, mut paras) = (String::new(), String::new(), Vec::new());
    let mut parts = vec![
        Part::new("mimetype", b"application/epub+zip", false),
        Part::new("META-INF/container.xml", kit::CONTAINER.as_bytes(), true),
    ];
    for (c, (name, heads)) in chapters.iter().enumerate() {
        items += &format!("<item id=\"{name}\" href=\"{name}.xhtml\" media-type=\"application/xhtml+xml\"/>");
        spine += &format!("<itemref idref=\"{name}\"/>");
        let mut b = format!("<h1>{name}</h1>");
        paras.push((1, name.to_string()));
        for (i, h) in heads.iter().enumerate() {
            let s = sentence(c * 1000 + i, 60);
            b += &format!("<h2 id=\"{h}\">{h}</h2>\n<p>{s}</p>\n");
            paras.push((2, h.clone()));
            paras.push((0, s));
        }
        let x = format!("<html><head><title>{name}</title></head><body>{b}</body></html>");
        parts.push(Part::new(&format!("OEBPS/{name}.xhtml"), x.as_bytes(), true));
    }
    let li: String = nav.iter().map(|(t, h)| format!("<li><a href=\"{h}\">{t}</a></li>")).collect();
    let nav = format!("<html><body><nav epub:type=\"toc\"><ol>{li}</ol></nav></body></html>");
    let opf = format!(
        "<package><metadata><title>T</title></metadata><manifest>\
         <item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>{items}\
         </manifest><spine>{spine}</spine></package>"
    );
    parts.push(Part::new("OEBPS/content.opf", opf.as_bytes(), false));
    parts.push(Part::new("OEBPS/nav.xhtml", nav.as_bytes(), true));
    (zip(&parts, b""), paras)
}

fn names(p: &str, n: usize) -> Vec<String> {
    (0..n).map(|i| format!("{p}{i}")).collect()
}

/// A chapter with more contents entries than are watched for at a time: more of
/// them are read while it is half unpacked.
#[test]
fn a_chapter_with_a_long_contents_list() {
    let heads = names("s", 60);
    let nav: Vec<_> = heads.iter().map(|h| (h.clone(), format!("one.xhtml#{h}"))).collect();
    let (z, paras) = book(&[("one", heads.clone())], &nav);
    let c = convert(&z, Fault::None).unwrap();
    assert_eq!(c.damaged, 0);
    assert!(paragraphs(&c.text) == paras, "the text is the book's");
    for ((title, at), h) in contents(&c).iter().zip(&heads) {
        assert_eq!((title, at), (h, h));
    }
    assert_eq!(c.toc.len(), 60);
}

/// Contents entries whose anchors are not in the chapter point at its
/// start, also when there are more of them than are watched for; those of
/// the next chapter are not disturbed.
#[test]
fn anchors_that_are_not_there() {
    let mut nav: Vec<_> = names("gone", 40).into_iter().map(|h| (h.clone(), format!("one.xhtml#{h}"))).collect();
    nav.push(("whole".into(), "one.xhtml".into()));
    nav.push(("b1".into(), "two.xhtml#b1".into()));
    let (z, paras) = book(&[("one", names("a", 3)), ("two", names("b", 3))], &nav);
    let c = convert(&z, Fault::None).unwrap();
    assert!(paragraphs(&c.text) == paras);
    let t = contents(&c);
    assert_eq!(t.len(), 42);
    assert!(t[..41].iter().all(|(_, at)| at == "one"), "{t:?}");
    assert_eq!(t[41].1, "b1");
}

/// A contents list that begins with the last chapter and names many
/// files that are not in the book: the last chapter's entry is found.
#[test]
fn a_contents_list_out_of_order_with_strangers() {
    let mut nav = vec![("three".to_string(), "three.xhtml".to_string()), ("one".into(), "one.xhtml".into())];
    nav.extend(names("x", 70).into_iter().map(|h| (h.clone(), format!("{h}.xhtml"))));
    let (z, _) = book(&[("one", names("a", 2)), ("two", names("b", 2)), ("three", names("c", 2))], &nav);
    let t = contents(&convert(&z, Fault::None).unwrap());
    assert_eq!((t[0].1.as_str(), t[1].1.as_str()), ("three", "one"));
    assert!(t[2..].iter().all(|(_, at)| at == "one"), "as the entry before them");
}

/// Regression: one failed read of the card while an EPUB was
/// converted, and a chapter was missing without a word (the read was in
/// the zip's directory) or cut off with "[damaged]"; or the whole book was
/// "not a zip". The text is kept, so opening the book again did not help.
#[test]
fn regress_one_failed_read_and_a_chapter_was_gone() {
    let z = kit::epub3();
    let good = convert(&z, Fault::None).unwrap();
    assert_eq!(paragraphs(&good.text), kit::epub3_paras());
    for n in 1..=good.n.0 {
        for k in 1..=2 {
            let c = convert(&z, Fault::Reads(n, k)).unwrap_or_else(|f| panic!("read {n}, {k} times: {f:?}"));
            assert!(c.text == good.text && c.damaged == 0, "read {n}, {k} times");
            assert_eq!(contents(&c), contents(&good), "read {n}, {k} times");
        }
    }
}

/// Regression: a sector that cannot be read at all: in a
/// chapter, that chapter has the note and the others are whole; in the
/// zip's directory, every chapter not found for it has the note (they were
/// left out without a word).
#[test]
fn regress_chapters_behind_a_bad_sector_left_out_in_silence() {
    // Entries before and after the last chapter's: the directory is longer
    // than one read, and its end not in the piece read for the end record.
    let mut parts = kit::epub3_parts();
    let last = parts.len() - 1;
    let filler = |i| Part::new(&format!("OEBPS/Images/picture{i:02}.png"), b"-", false);
    parts.splice(last..last, (0..12).map(filler));
    parts.extend((12..24).map(filler));
    let z = zip(&parts, b"");
    let find = |s: &str| z.windows(s.len()).position(|w| w == s.as_bytes()).unwrap() as u32;
    let note = (0, "[damaged]".to_string());
    // Chapter 2's data.
    let at = find("OEBPS/Text/chapter two.xhtml") + 100;
    let c = convert(&z, Fault::Sector(at, at + 1)).unwrap();
    let p = paragraphs(&c.text);
    let n = kit::ch1().paras.len();
    assert_eq!(p[..n], kit::ch1().paras);
    assert_eq!(p[n], note);
    assert_eq!(p[n + 1..n + 3], kit::ch3().1[..2]);
    assert_eq!(c.damaged, 1);
    // The directory: its last bytes, where the notes' entry stands.
    let end = z.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap() as u32;
    let dir = u32::from_le_bytes(z[end as usize + 16..][..4].try_into().unwrap());
    let good = convert(&z, Fault::None).unwrap();
    for at in (dir..end).step_by(64) {
        match convert(&z, Fault::Sector(at, at + 1)) {
            // Nothing could be found at all.
            Err(f) => assert!(matches!(f, Fail::NoPackage | Fail::NotZip), "{f:?}"),
            Ok(c) => {
                let notes = paragraphs(&c.text).iter().filter(|p| **p == note).count();
                assert_eq!(notes, usize::from(c.damaged));
                assert!(c.text == good.text || notes > 0, "a sector at {at}: chapters missing in silence");
            }
        }
    }
}

/// Regression: a full card, or one that fails: a table's
/// record could not be written or read back, and its chapter was left out
/// (or the book ended there) without a word, for good. The conversion is
/// given up instead: the next opening makes it again.
#[test]
fn regress_a_full_card_left_chapters_out() {
    for z in [kit::epub3(), kit::epub2()] {
        let good = convert(&z, Fault::None).unwrap();
        for n in 1..=good.n.1 {
            assert_eq!(convert(&z, Fault::Put(n)).err(), Some(Fail::Card), "write {n}");
        }
        for n in 1..=good.n.2 {
            assert_eq!(convert(&z, Fault::Get(n, 4)).err(), Some(Fail::Card), "read {n}");
            // Once more may help.
            let c = convert(&z, Fault::Get(n, 3)).unwrap();
            assert!(c.text == good.text && contents(&c) == contents(&good), "read {n}");
        }
    }
}

/// Regression: a package document that breaks off (a bad
/// sector in it, or a damaged file): the chapters it named until there were
/// the whole book, and nothing said that more is missing.
#[test]
fn regress_a_broken_package_document_was_a_short_book() {
    let heads: Vec<(String, Vec<String>)> = (0..40).map(|i| (format!("part{i}"), names("h", 1))).collect();
    let chapters: Vec<(&str, Vec<String>)> = heads.iter().map(|(n, h)| (n.as_str(), h.clone())).collect();
    let (z, paras) = book(&chapters, &[("first".into(), "part0.xhtml".into())]);
    assert!(paragraphs(&convert(&z, Fault::None).unwrap().text) == paras);
    // The last bytes of the package's data (it is followed by the
    // navigation document's local header).
    let nav = z.windows(4).rposition(|w| w == b"PK\x03\x04").unwrap() as u32;
    let c = convert(&z, Fault::Sector(nav - 8, nav - 7)).unwrap();
    let p = paragraphs(&c.text);
    assert!(p.len() < paras.len(), "the spine's end was lost");
    assert_eq!(p.last(), Some(&(0, "[damaged]".to_string())));
    assert_eq!(p[..p.len() - 1], paras[..p.len() - 1]);
    assert_eq!(c.damaged, 1);
}

/// Regression: a chapter whose first bytes came in a very
/// short piece (its local header, filled up by the tool that made the
/// file, ends just before a read does): the encoding was judged from those
/// few bytes, and Windows-1251 text was shown as Latin-1.
#[test]
fn regress_the_encoding_judged_from_a_few_bytes() {
    let text = "Мир и война";
    let mut x = b"<?xml version=\"1.0\" encoding=\"windows-1251\"?><html><body><p>".to_vec();
    x.extend(kit::cp1251(text));
    x.extend(b"</p></body></html>");
    for deflate in [false, true] {
        for pad in (0..600).step_by(7).chain(430..480) {
            let mut parts = kit::epub3_parts();
            parts[7] = Part::new("OEBPS/Text/ch3.xhtml", &x, deflate);
            parts[7].pad = pad;
            let c = convert(&zip(&parts, b""), Fault::None).unwrap();
            assert!(paragraphs(&c.text).iter().any(|p| p.1 == text), "deflated: {deflate}, {pad} bytes more");
        }
    }
}
