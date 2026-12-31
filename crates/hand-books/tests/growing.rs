//! Books that are read while their text is still being made: how soon the
//! first page is there, what stays when the work is interrupted, and that the
//! outcome is the same as without an interruption.

#[path = "common/epubkit.rs"]
mod kit;

use hand_books::convert::{Converter, Format};
use hand_books::files::{self, CACHE_DIR, NORM_HEADER, NormHeader, PathBuf, TOC_ENTRY};
use hand_books::inflate::SCRATCH;
use hand_books::layout::{Metrics, Params};
use hand_books::norm::Sink;
use hand_books::shelf::{Books, LibPhase, Phase, Req, Scope};
use hand_fs::host::{SparseDisk, blank, block_on};
use hand_fs::{CacheSlot, FsKind, MountOptions, OpenMode, Volume};
use kit::{Part, sentence, zip};

struct Mono;
impl Metrics for Mono {
    fn advance(&self, _: char, _: u8) -> u16 {
        6
    }
}

const P: Params = Params { width: 216, height: 252, line: 19, gap: 6, indent: 14, inset: 14, justify: false, font: 1 };

/// A card, and what reads books on it.
struct Bench {
    vol: Volume<'static, SparseDisk>,
    books: Box<Books>,
    scratch: Vec<u8>,
}

impl Bench {
    fn on(disk: SparseDisk) -> Self {
        let cache = vec![CacheSlot::EMPTY; 16].leak();
        let vol = block_on(Volume::mount(disk, cache, MountOptions::default())).unwrap();
        let mut b = Bench { vol, books: Box::new(Books::new()), scratch: vec![0; SCRATCH] };
        b.books.request(Req::Params(P));
        b
    }
    fn new(files: &[(&str, &[u8])]) -> Self {
        let mut b = Bench::on(blank(FsKind::ExFat, 64, 128 << 11));
        block_on(b.vol.create_dir("/Books")).unwrap();
        for (path, data) in files {
            b.put(path, data);
        }
        b
    }
    fn put(&mut self, path: &str, data: &[u8]) {
        let mut f = block_on(self.vol.open(path, OpenMode::CreateNew)).unwrap();
        block_on(self.vol.write(&mut f, data)).unwrap();
        block_on(self.vol.close(f)).unwrap();
        block_on(self.vol.flush()).unwrap();
    }
    /// The battery is taken out: only what the card had got by then is there.
    fn cut(&mut self) -> Self {
        Bench::on(self.vol.device().clone())
    }
    fn step(&mut self) -> bool {
        block_on(self.books.step_with(&mut self.vol, &Mono, Some(&mut self.scratch)))
    }
    fn until(&mut self, what: &str, done: impl Fn(&Books) -> bool) -> u32 {
        for n in 0..200_000 {
            if done(&self.books) {
                return n;
            }
            self.step();
        }
        panic!("never {what}");
    }
    fn idle(&mut self) -> u32 {
        (0..200_000).find(|_| !self.step()).expect("never idle")
    }
    fn open(&mut self, path: &str) {
        assert!(self.books.shelf.open_path(path));
    }
    /// The text and the contents as they are kept on the card.
    fn made(&mut self, path: &str) -> (Option<NormHeader>, Vec<u8>, Vec<u8>) {
        let id = files::book_id(path);
        let [txt, toc] = ["txt", "toc"].map(|e| {
            let mut f = block_on(self.vol.open(PathBuf::new().file(CACHE_DIR, id, e), OpenMode::Read)).unwrap();
            let mut b = vec![0; f.size() as usize];
            assert_eq!(block_on(self.vol.read_exact_or_eof(&mut f, &mut b)).unwrap(), b.len());
            b
        });
        (NormHeader::decode(&txt), txt[NORM_HEADER..].to_vec(), toc)
    }
}

fn is_shown(b: &Books) -> bool {
    b.book.phase == Phase::Ready && b.book.window().is_some()
}

/// Chapters of paragraphs, each of one line, so that any of them can be found.
fn plain(size: usize, heading: &str) -> Vec<u8> {
    let mut s = String::new();
    for i in 0.. {
        if i % 40 == 0 {
            s += &format!("{heading} {}\n\n", i / 40 + 1);
        }
        s += &format!("{i}: {}\n\n", sentence(i, 60));
        if s.len() >= size {
            break;
        }
    }
    s.into_bytes()
}

fn fb2(size: usize) -> Vec<u8> {
    let mut s = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?><FictionBook><body>");
    for i in 0.. {
        s += &format!("<section><title><p>Part {i}</p></title>");
        for k in 0..30 {
            s += &format!("<p>{k}: {} <emphasis>so</emphasis></p>", sentence(i * 30 + k, 60));
        }
        s += "</section>";
        if s.len() >= size {
            break;
        }
    }
    (s + "</body></FictionBook>").into_bytes()
}

/// With contents that point into the parts, more of them than are looked at in
/// one go, and some that are never found.
fn epub(parts: usize) -> Vec<u8> {
    let (mut items, mut spine, mut nav) = (String::new(), String::new(), String::new());
    let mut all = Vec::new();
    for i in 0..parts {
        items += &format!("<item id=\"c{i}\" href=\"c{i}.xhtml\" media-type=\"application/xhtml+xml\"/>");
        spine += &format!("<itemref idref=\"c{i}\"/>");
        let mut x = format!("<html xmlns=\"http://www.w3.org/1999/xhtml\"><body><h2>Chapter {i}</h2>");
        nav += &format!("<li><a href=\"c{i}.xhtml\">Chapter {i}</a></li>");
        for k in 0..60 {
            if k % 12 == 5 {
                x += &format!("<h3 id=\"s{k}\">Section {k}</h3>");
                nav += &format!("<li><a href=\"c{i}.xhtml#s{k}\">Section {i}.{k}</a></li>");
            }
            x += &format!("<p>{}</p>", sentence(i * 60 + k, 60));
        }
        nav += &format!("<li><a href=\"c{i}.xhtml#nowhere\">Lost {i}</a></li>");
        all.push(Part::new(&format!("c{i}.xhtml"), (x + "</body></html>").as_bytes(), true));
    }
    let opf = format!(
        "<package xmlns=\"http://www.idpf.org/2007/opf\" version=\"3.0\"><metadata xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>Long</dc:title><dc:language>en</dc:language></metadata><manifest><item id=\"nav\" href=\"nav.xhtml\" properties=\"nav\" media-type=\"application/xhtml+xml\"/>{items}</manifest><spine>{spine}</spine></package>"
    );
    let nav = format!(
        "<html xmlns=\"http://www.w3.org/1999/xhtml\" xmlns:epub=\"http://www.idpf.org/2007/ops\"><body><nav epub:type=\"toc\"><ol>{nav}</ol></nav></body></html>"
    );
    let container = "<container xmlns=\"urn:oasis:names:tc:opendocument:xmlns:container\" version=\"1.0\"><rootfiles><rootfile full-path=\"p.opf\" media-type=\"application/oebps-package+xml\"/></rootfiles></container>";
    let mut files = vec![
        Part::new("mimetype", b"application/epub+zip", false),
        Part::new("META-INF/container.xml", container.as_bytes(), true),
        Part::new("p.opf", opf.as_bytes(), true),
        Part::new("nav.xhtml", nav.as_bytes(), true),
    ];
    files.append(&mut all);
    zip(&files, b"")
}

#[test]
fn a_large_book_is_shown_before_all_of_it_is_ready() {
    let text = plain(3 << 20, "CHAPTER");
    let mut b = Bench::new(&[("/Books/a.txt", &text)]);
    b.open("/Books/a.txt");
    // On the device a step takes some 10 ms.
    let steps = b.until("shown", is_shown);
    let slack = if hand_fs::host::plays_again() { 4 } else { 1 };
    assert!(steps <= 30 * slack, "{steps} steps to the first page");
    let book = &b.books.book;
    assert!(book.text_len < 20_000 && !book.complete);
    // About as long as it will be, so that the share that is read does not jump.
    let about = book.length() as usize;
    assert!((text.len() * 9 / 10..text.len() * 11 / 10).contains(&about), "{about} of {}", text.len());
    // The page after the first, and back.
    b.until("two pages", |b| b.book.pages > 3);
    let m = b.books.book.top;
    b.books.request(Req::Permille(1));
    b.until("page at 3 KB", |b| b.book.top.offset > 0 && is_shown(b));
    b.books.request(Req::PrevPage);
    b.books.request(Req::PrevPage);
    b.until("page before", |b| !b.book.busy());
    assert!(b.books.book.top.offset >= m.offset && b.books.book.text_len < 1 << 20);
    // Few steps for all of it: the text, its layout and what keeps them.
    let steps = steps + b.idle();
    assert!(b.books.book.complete);
    assert!(steps < slack * (4 * text.len() as u32 / 2048 + 200), "{steps} steps for {} bytes", text.len());
    let (head, made, _) = b.made("/Books/a.txt");
    assert!(head.unwrap().complete);
    assert_eq!(b.books.book.length() as usize, made.len());
}

/// Cut off at many moments, then opened again: what was ready is there at
/// once, and the text and the contents come out as if nothing had happened.
#[test]
fn what_is_ready_stays_when_the_battery_is_taken_out() {
    let books: [(&str, Vec<u8>); 5] = [
        ("/Books/a.txt", plain(1_500_000, "CHAPTER")),
        ("/Books/b.md", plain(1_500_000, "#")),
        // Not one paragraph ends.
        ("/Books/c.txt", sentence(1, 230_000).into_bytes()),
        ("/Books/d.fb2", fb2(1_500_000)),
        ("/Books/e.epub", epub(120)),
    ];
    for (path, data) in &books {
        let mut whole = Bench::new(&[(path, data)]);
        whole.open(path);
        whole.until("ready", |b| b.book.complete);
        whole.idle();
        let wanted = whole.made(path);
        let len = wanted.1.len() as u32;
        assert!(wanted.0.unwrap().complete && len > 1_000_000, "{path}: {len}");

        let mut b = Bench::new(&[(path, data)]);
        let mut rounds = 0;
        let mut had = 0;
        loop {
            b = b.cut();
            b.open(path);
            // Some more than is written down at a time.
            let mut first = 0;
            for _ in 0..400_000 {
                if first == 0 && is_shown(&b.books) {
                    first = b.books.book.text_len;
                }
                if b.books.book.complete || (first > 0 && b.books.book.text_len > first + 420_000) {
                    break;
                }
                b.step();
            }
            if rounds > 0 {
                assert!(first >= had, "{path}: {first} bytes at once, {had} the last time");
                assert!(first >= 256 << 10, "{path}: {first}");
            }
            had = first;
            rounds += 1;
            if b.books.book.complete {
                break;
            }
            assert!(rounds < 12, "{path} does not get on");
        }
        assert!(rounds >= 3, "{path}: {rounds}");
        b.idle();
        let made = b.made(path);
        assert_eq!(made.0, wanted.0, "{path}");
        assert!(made.1 == wanted.1, "{path}: another text");
        assert!(made.2 == wanted.2, "{path}: other contents, {} entries", made.2.len() / TOC_ENTRY);
    }
}

/// Whoever leaves the book finds it further on when they come back.
#[test]
fn the_rest_is_made_while_nobody_reads() {
    let text = plain(1_500_000, "CHAPTER");
    for path in ["/Books/a.txt", "/Books/b.epub"] {
        let data = if path.ends_with("txt") { text.clone() } else { epub(80) };
        let mut b = Bench::new(&[(path, &data), ("/Books/z.txt", b"Another one.")]);
        b.books.request(Req::Library(Scope::BooksFolder));
        b.idle();
        b.open(path);
        b.until("half", |b| b.book.permille > 400);
        b.books.request(Req::Close);
        // In between somebody has the card searched.
        b.books.request(Req::Rescan(Scope::BooksFolder));
        b.idle();
        assert_eq!((b.books.book.phase, b.books.lib.phase, b.books.lib.count), (Phase::Closed, LibPhase::Ready, 2));
        assert!(b.made(path).0.unwrap().complete, "{path}");
        b.open(path);
        let steps = b.until("shown", is_shown);
        assert!(steps < 14 && b.books.book.length() == b.books.book.text_len, "{path}: {steps} steps");
        // Another book instead: that one is not mixed up with the first.
        let mut b = Bench::new(&[(path, &data), ("/Books/z.txt", b"Another one.")]);
        b.open(path);
        b.until("half", |b| b.book.permille > 400);
        b.open("/Books/z.txt");
        b.idle();
        assert_eq!(b.made("/Books/z.txt").1, b"\x10Another one.");
        b.open(path);
        let steps = b.until("shown", is_shown);
        assert!(b.books.book.text_len >= 256 << 10, "{path}: {} after {steps} steps", b.books.book.text_len);
    }
}

/// The card is full before the text is ready.
#[test]
fn a_full_card_ends_the_book_and_nothing_else() {
    let text = plain(3 << 20, "CHAPTER");
    let mut b = Bench::on(blank(FsKind::ExFat, 8, 5 << 11));
    block_on(b.vol.create_dir("/Books")).unwrap();
    b.put("/Books/a.txt", &text);
    b.put("/Books/b.txt", b"Short.");
    b.open("/Books/a.txt");
    b.until("given up", |b| b.book.phase == Phase::Failed);
    b.idle();
    b.open("/Books/b.txt");
    b.until("the end", |b| matches!(b.book.phase, Phase::Ready | Phase::Failed));
    b.idle();
}

#[test]
fn a_new_book_is_found_without_being_asked_for() {
    let mut b = Bench::new(&[("/Books/a.txt", b"One."), ("/Books/b.txt", b"Two.")]);
    b.books.request(Req::Library(Scope::BooksFolder));
    b.idle();
    assert_eq!(b.books.lib.count, 2);
    // Nothing is new: the list stays as it is while the card is looked at.
    b.books.request(Req::Check);
    for _ in 0..50 {
        assert_eq!((b.books.lib.phase, b.books.lib.count), (LibPhase::Ready, 2));
        b.step();
    }
    // One comes while somebody reads: when they have finished.
    b.open("/Books/a.txt");
    b.idle();
    b.put("/Books/c.txt", b"Three.");
    b.books.request(Req::Check);
    b.idle();
    assert_eq!((b.books.book.phase, b.books.lib.count), (Phase::Ready, 2));
    b.books.request(Req::Close);
    b.idle();
    assert_eq!(b.books.lib.count, 3);
    // While the card is searched, and in another device.
    b.books.request(Req::Rescan(Scope::BooksFolder));
    b.until("searching", |b| b.lib.phase == LibPhase::Searching && b.lib.found == 3);
    b.put("/Books/d.txt", b"Four.");
    b.books.request(Req::Check);
    b.idle();
    assert_eq!(b.books.lib.count, 4);
    b.put("/Books/e.txt", b"Five.");
    let mut b = b.cut();
    b.books.request(Req::Library(Scope::BooksFolder));
    b.idle();
    assert_eq!(b.books.lib.count, 5);
}

/// On the unit the list showed its third row alone: a screen that has two rows
/// asks for the next one, and the two were forgotten for it.
#[test]
fn rows_that_are_there_stay_while_others_are_read() {
    let mut b = Bench::new(&[("/Books/a.txt", b"One."), ("/Books/b.txt", b"Two."), ("/Books/c.txt", b"Three.")]);
    b.books.request(Req::Library(Scope::BooksFolder));
    b.idle();
    let mut b = b.cut();
    b.books.request(Req::Library(Scope::BooksFolder));
    let mut most = 0;
    for _ in 0..40 {
        b.step();
        let l = &b.books.lib;
        let there: Vec<u16> = (0..3).filter(|i| l.row(*i).is_some()).collect();
        assert!(there.len() >= most && there == (0..there.len() as u16).collect::<Vec<_>>(), "{there:?} after {most}");
        most = there.len();
        // As a screen that draws all three.
        if l.phase == LibPhase::Ready && most < 3 {
            b.books.request(Req::Rows(most as u16));
        }
    }
    assert_eq!(most, 3);
}

/// Down a long list row by row, then up: what is seen stays.
#[test]
fn a_long_list_scrolls_without_gaps() {
    let names: Vec<String> = (0..30).map(|i| format!("/Books/{i:02}.txt")).collect();
    let files: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), n.as_bytes())).collect();
    let mut b = Bench::new(&files);
    b.books.request(Req::Library(Scope::BooksFolder));
    b.idle();
    for top in (0..24).chain((0..24).rev()) {
        // Six rows are seen, and one of them is new.
        for n in 0.. {
            let missing: Vec<u16> = (top..top + 6).filter(|i| b.books.lib.row(*i).is_none()).collect();
            let Some(first) = missing.first() else { break };
            assert!(missing.len() == 1 && n < 3, "from {top}: {missing:?} missing after {n} steps");
            b.books.request(Req::Rows(*first));
            b.step();
        }
        for i in top..top + 6 {
            assert_eq!(b.books.lib.row(i).unwrap().title.as_str(), format!("{i:02}"));
        }
    }
}

/// Wherever a converter is at rest, another one goes on as it would have.
#[test]
fn a_converter_goes_on_where_another_was_at_rest() {
    #[derive(Default)]
    struct Out(Vec<u8>);
    impl Sink for Out {
        fn put(&mut self, b: &[u8]) {
            self.0.extend_from_slice(b);
        }
    }
    let pieces = [
        "---\ntitle: x\n---\n",
        "# One\n\n",
        "Text *of* a\nline.\n\n",
        "\r\n\r\n",
        "\n",
        "```\ncode `x`\n\n  y\n```\n",
        "- a\n- **b\n\n",
        "> q\n\n",
        "---\n",
        "***\n\n",
        "CHAPTER IV\r\n\r\n",
        "   In.\r\n\r\n",
        "<b>\n\n",
        "[a](b\n\n",
        "é\u{0C}\n",
        "* * *\n\n",
        "`a\n\n",
        "!\n\n",
        "\\\n\n",
        "word ",
    ];
    let mut seed = 7u32;
    let mut tried = 0;
    for round in 0..400 {
        let mut book = String::new();
        for _ in 0..12 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            book += pieces[(seed >> 16) as usize % pieces.len()];
        }
        let format = if round % 2 == 0 { Format::Txt } else { Format::Md };
        let data = book.as_bytes();
        let run = |c: &mut Converter, from: usize, out: &mut Out, rests: &mut Vec<(usize, u32, usize)>| {
            let mut toc = Vec::new();
            for (i, byte) in data.iter().enumerate().skip(from) {
                assert_eq!(c.feed(&[*byte], out), 1);
                toc.extend(c.take_toc());
                if c.at_rest() {
                    rests.push((i + 1, c.offset(), toc.len()));
                }
            }
            c.finish(out);
            toc.extend(c.take_toc());
            toc
        };
        let (mut out, mut rests) = (Out::default(), Vec::new());
        let toc = run(&mut Converter::new(format, data, true), 0, &mut out, &mut rests);
        for (at, offset, entries) in rests {
            let mut c = Converter::new(format, data, true);
            c.go_on(offset);
            let mut rest = Out::default();
            let more = run(&mut c, at, &mut rest, &mut Vec::new());
            assert_eq!(rest.0, out.0[offset as usize..], "{format:?} from {at}: {book:?}");
            assert_eq!(more, toc[entries..], "{format:?} from {at}: {book:?}");
            tried += 1;
        }
    }
    assert!(tried > 2000, "{tried}");
}
