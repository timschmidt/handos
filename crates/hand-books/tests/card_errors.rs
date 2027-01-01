//! Books on a card that fails for a moment or for good: never a short text
//! that is kept as the whole book, never a place in a book that is lost.

#[path = "common/epubkit.rs"]
mod kit;

use hand_books::files::{self, BOOKS_DIR, BookState, CACHE_DIR, NORM_HEADER, NormHeader};
use hand_books::inflate::SCRATCH;
use hand_books::layout::{Mark, Metrics, Params};
use hand_books::shelf::{Books, LibPhase, Phase, Req, Scope};
use hand_fs::host::{SparseDisk, blank, block_on};
use hand_fs::{BlockDevice, CacheSlot, FsKind, MountOptions, OpenMode, Sector, Volume};
use kit::sentence;

/// A card that fails on demand.
struct Card {
    disk: SparseDisk,
    /// So many reads inside the sectors `of` fail.
    reads: u32,
    of: core::ops::Range<u32>,
    /// So many writes fail.
    writes: u32,
    /// What failed since the last step.
    failed: u32,
}

#[derive(Debug)]
struct Refused;

impl BlockDevice for Card {
    type Error = Refused;
    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), Refused> {
        if self.reads > 0 && lba < self.of.end && lba + buf.len() as u32 > self.of.start {
            self.reads = self.reads.saturating_sub(u32::from(self.reads != u32::MAX));
            self.failed += 1;
            return Err(Refused);
        }
        self.disk.read(lba, buf).await.map_err(|_| Refused)
    }
    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), Refused> {
        if self.writes > 0 {
            self.writes = self.writes.saturating_sub(u32::from(self.writes != u32::MAX));
            self.failed += 1;
            return Err(Refused);
        }
        self.disk.write(lba, buf).await.map_err(|_| Refused)
    }
    fn sector_count(&self) -> u32 {
        self.disk.sector_count()
    }
}

struct Mono;
impl Metrics for Mono {
    fn advance(&self, _: char, _: u8) -> u16 {
        6
    }
}

const P: Params = Params { width: 216, height: 252, line: 19, gap: 6, indent: 14, inset: 14, justify: false, font: 1 };
/// A failed read is tried so often in all, each time in another step.
const TRIES: u32 = 4;

/// A card, and what reads books on it.
struct Bench {
    vol: Volume<'static, Card>,
    books: Box<Books>,
    scratch: Vec<u8>,
}

impl Bench {
    /// The device starts with this card.
    fn on(disk: SparseDisk) -> Self {
        let cache = vec![CacheSlot::EMPTY; 16].leak();
        let card = Card { disk, reads: 0, of: 0..u32::MAX, writes: 0, failed: 0 };
        let vol = block_on(Volume::mount(card, cache, MountOptions::default())).unwrap();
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
        let mut f = block_on(self.vol.open(path, OpenMode::Truncate)).unwrap();
        block_on(self.vol.write(&mut f, data)).unwrap();
        block_on(self.vol.close(f)).unwrap();
        block_on(self.vol.flush()).unwrap();
    }
    fn get(&mut self, path: &str) -> Option<Vec<u8>> {
        let mut f = block_on(self.vol.open(path, OpenMode::Read)).ok()?;
        let mut b = vec![0; f.size() as usize];
        assert_eq!(block_on(self.vol.read_exact_or_eof(&mut f, &mut b)).unwrap(), b.len());
        Some(b)
    }
    fn disk(&mut self) -> SparseDisk {
        self.vol.device().disk.clone()
    }
    /// The card is well again.
    fn heal(&mut self) {
        let d = self.vol.device();
        (d.reads, d.writes, d.of) = (0, 0, 0..u32::MAX);
    }
    fn step(&mut self) -> bool {
        let worked = block_on(self.books.step_with(&mut self.vol, &Mono, Some(&mut self.scratch)));
        // On the device a dying card takes its time each time, and a step has only so much.
        let failed = core::mem::take(&mut self.vol.device().failed);
        assert!(failed <= 2, "{failed} tries in one step");
        worked
    }
    fn idle(&mut self) -> u32 {
        (0..100_000).find(|_| !self.step()).expect("never idle")
    }
    fn open(&mut self, path: &str) {
        assert!(self.books.shelf.open_path(path));
    }
    /// Goes to a place as a reader does.
    fn go(&mut self, permille: u16) -> Mark {
        self.books.request(Req::Permille(permille));
        self.idle();
        let top = self.books.book.top;
        self.books.request(Req::Seen(top));
        top
    }
    fn close(&mut self) {
        self.books.request(Req::Close);
        self.idle();
    }
    /// The text that is kept, if its head says that it is whole.
    fn text(&mut self, path: &str) -> Option<Vec<u8>> {
        let t = self.get(&kept(path, CACHE_DIR, "txt"))?;
        let h = NormHeader::decode(&t).filter(|h| h.complete)?;
        Some(t.get(NORM_HEADER..NORM_HEADER + h.text_len as usize).expect("as long as its head says").to_vec())
    }
    /// The place and the bookmarks that are kept.
    fn places(&mut self, path: &str) -> (u32, Vec<u32>) {
        let s = BookState::decode(&self.get(&kept(path, BOOKS_DIR, "pos")).unwrap()).unwrap();
        (s.pos.offset, s.bookmarks().iter().map(|b| b.mark.offset).collect())
    }
    /// What the page shows, from its top on.
    fn shown(&self) -> Option<&[u8]> {
        let (at, w, _) = self.books.book.window()?;
        w.get((self.books.book.top.offset - at) as usize..)
    }
}

fn kept(path: &str, dir: &str, ext: &str) -> String {
    files::PathBuf::new().file(dir, files::book_id(path), ext).to_string()
}

/// A book of each format, 40 KB or more.
fn books() -> [(&'static str, Vec<u8>); 4] {
    let all = |f: &dyn Fn(usize, String) -> String| (0..300).map(|i| f(i, sentence(i, 30))).collect::<String>();
    let fb2 = all(&|i, s| format!("<section><title><p>Part {i}</p></title><p>Глава: {s}</p></section>"));
    [
        ("/Books/a.txt", all(&|i, s| format!("{i}: Привет, {s}\r\n\r\n")).into_bytes()),
        ("/Books/b.md", all(&|i, s| format!("# Part {i}\n\n{s}\n\n")).into_bytes()),
        (
            "/Books/c.fb2",
            format!("<?xml version=\"1.0\" encoding=\"utf-8\"?><FictionBook><body>{fb2}</body></FictionBook>")
                .into_bytes(),
        ),
        ("/Books/d.epub", kit::epub3()),
    ]
}

/// The card with the book, the text that it gives, and the steps that takes.
fn healthy(path: &str, data: &[u8]) -> (SparseDisk, Vec<u8>, u32) {
    let mut b = Bench::new(&[(path, data)]);
    let disk = b.disk();
    b.open(path);
    let steps = b.idle();
    assert!(b.books.book.complete);
    (disk, b.text(path).unwrap(), steps)
}

/// Some of the steps: all at the start, and some of the others.
fn some(steps: u32) -> impl Iterator<Item = u32> {
    (0..steps).filter(|k| *k < 16 || k % 7 == 0)
}

/// Regression: a read that failed while a text was converted counted as the
/// end of the book, or a chapter was cut off or left out, and that was kept as
/// the whole book. It is tried again in later steps; if the card does not
/// give it, nothing says that the text is whole.
#[test]
fn regress_a_failed_read_ended_the_book() {
    for (path, data) in books() {
        let (disk, want, steps) = healthy(path, &data);
        let mut gone = 0;
        for at in some(steps) {
            for fails in [1, TRIES - 1, u32::MAX] {
                let what = format!("{path}, {fails} failed reads after step {at} of {steps}");
                let mut b = Bench::on(disk.clone());
                let f = block_on(b.vol.open(path, OpenMode::Read)).unwrap();
                let run = block_on(b.vol.next_extent(&mut b.vol.extents(&f))).unwrap().unwrap();
                assert!(run.sectors as usize * 512 >= data.len(), "in one piece");
                b.open(path);
                for _ in 0..at {
                    b.step();
                }
                let d = b.vol.device();
                (d.of, d.reads) = (run.lba..run.lba + run.sectors, fails);
                b.idle();
                // As much of it as there is can be read.
                if b.books.book.phase == Phase::Ready && b.books.book.text_len > 20_000 {
                    let b1 = &b.books.book;
                    b.go((u64::from(b1.text_len) * 300 / u64::from(b1.length())) as u16);
                    assert!(b.shown().is_some_and(|s| !s.is_empty()), "{what}");
                }
                if fails != u32::MAX {
                    assert!(b.books.book.complete, "{what}");
                } else if b.text(path).is_none() {
                    gone += 1;
                    // Further on there is nothing, and that is said.
                    if b.books.book.phase == Phase::Ready {
                        b.books.request(Req::Permille(1000));
                        b.idle();
                    }
                    assert_eq!(b.books.book.phase, Phase::Failed, "{what}");
                    b.heal();
                    b.open(path);
                    b.idle();
                }
                assert!(b.text(path).as_ref() == Some(&want), "{what}: another text");
            }
        }
        assert!(gone > 10, "{path}: {gone}");
    }
}

/// A write that fails while a book is converted leaves no hole. One write is refused, or all from then on, at any
/// step: whatever is kept as whole is the book, and after a new start it is.
#[test]
fn a_failed_write_keeps_no_wrong_text() {
    for (path, data) in books() {
        let (disk, want, steps) = healthy(path, &data);
        let toc = |b: &mut Bench| b.get(&kept(path, CACHE_DIR, "toc"));
        let mut b = Bench::on(disk.clone());
        b.open(path);
        b.idle();
        let contents = toc(&mut b);
        for at in some(steps) {
            for writes in [1, u32::MAX] {
                let what = format!("{path}, {writes} failed writes after step {at} of {steps}");
                let mut b = Bench::on(disk.clone());
                b.open(path);
                for _ in 0..at {
                    b.step();
                }
                b.vol.device().writes = writes;
                b.idle();
                // What the card has, without what was only in memory.
                let mut b = Bench::on(b.disk());
                assert!(b.text(path).is_none_or(|t| t == want), "{what}: a wrong text is said to be whole");
                b.open(path);
                b.idle();
                assert_eq!(b.books.book.phase, Phase::Ready, "{what}");
                assert!(b.text(path).as_ref() == Some(&want), "{what}: another text");
                assert!(toc(&mut b) == contents, "{what}: other contents");
            }
        }
    }
}

/// Regression: a failed read of the file with the place counted as a book that
/// nobody has read: it opened at its start, and with the next page its place
/// and bookmarks were written over. Nor does a failed write lose them.
#[test]
fn regress_a_failed_read_lost_the_place() {
    let (path, data) = books().into_iter().next().unwrap();
    let mut b = Bench::new(&[(path, &data)]);
    b.open(path);
    b.idle();
    let top = b.go(500);
    b.books.request(Req::AddBookmark(top));
    b.close();
    let disk = b.disk();
    let mut failed = 0;
    for at in 0..12 {
        for (reads, writes) in [(1, 0), (TRIES - 1, 0), (40, 0), (0, 1), (0, 3)] {
            let what = format!("{reads} reads and {writes} writes failed from step {at}");
            let mut b = Bench::on(disk.clone());
            b.open(path);
            for _ in 0..at {
                b.step();
            }
            b.vol.device().reads = reads;
            b.idle();
            let mut marks = vec![top.offset];
            if b.books.book.phase == Phase::Ready {
                assert_eq!(b.books.book.top, top, "{what}");
                // Reading goes on.
                b.vol.device().reads = 0;
                b.books.request(Req::AddBookmark(Mark::START));
                marks.insert(0, 0);
            } else {
                assert!(b.books.book.phase == Phase::Failed && reads > TRIES, "{what}");
                failed += 1;
            }
            b.heal();
            b.vol.device().writes = writes;
            b.books.request(Req::Close);
            b.idle();
            let mut b = Bench::on(b.disk());
            assert_eq!(b.places(path), (top.offset, marks), "{what}");
        }
    }
    assert!(failed >= 4, "{failed}");
}

/// The head of a text as version 1 wrote it.
fn first_head(h: NormHeader) -> [u8; NORM_HEADER] {
    let mut b = h.encode();
    b[4] = 1;
    let sum = b[..28].iter().fold(0u32, |a, &x| a.wrapping_mul(31).wrapping_add(u32::from(x)));
    b[28..].copy_from_slice(&sum.to_le_bytes());
    b
}

/// Texts of earlier versions may be short or wrong, so they are made once more.
/// The place and the bookmarks stay where they were if the book is the same.
/// Only where its text has no such place, or if the book is another one now,
/// they go to the same share of it, where a word begins. The files of the earlier
/// versions do not say how long the text was; its head does.
#[test]
fn an_older_text_is_made_again_and_the_places_stay() {
    for (path, data) in books() {
        let mut b = Bench::new(&[(path, &data)]);
        b.open(path);
        b.idle();
        for permille in [100, 900, 500] {
            let m = b.go(permille);
            if permille != 500 {
                b.books.request(Req::AddBookmark(m));
            }
        }
        let top = b.books.book.top;
        b.close();
        let want = b.text(path).unwrap();
        let len = want.len() as u32;
        let (pos, marks) = b.places(path);
        assert!(pos == top.offset && marks.len() == 2);
        let (txt, state) = (kept(path, CACHE_DIR, "txt"), kept(path, BOOKS_DIR, "pos"));
        let head = NormHeader::decode(&b.get(&txt).unwrap()).unwrap();
        let places = b.get(&state).unwrap();
        // The earlier text was so many thousandths as long; of the same book; the
        // battery is taken out while the new one is made.
        for (k, same, cut) in [
            (1000, true, false),
            (1000, true, true),
            (950, true, false),
            (1700, true, false),
            (1700, true, true),
            (500, false, false),
            (1700, false, false),
        ] {
            let what = format!("{path}: {k} thousandths, the same book: {same}, cut: {cut}");
            // Only a text with other bytes in between has the places elsewhere.
            let moved = k > 1000 || !same;
            let was = |x: u32| if moved { (u64::from(x) * k / 1000) as u32 } else { x };
            let old_len = (u64::from(len) * k / 1000) as u32;
            let src_size = if same { head.src_size } else { head.src_size + 9 };
            let mut old = first_head(NormHeader { text_len: old_len, src_size, ..head }).to_vec();
            old.resize(NORM_HEADER + old_len as usize, b'x');
            let mut st = BookState::decode(&places).unwrap();
            st.pos.offset = was(st.pos.offset);
            for m in &mut st.marks {
                m.mark.offset = was(m.mark.offset);
            }
            let mut b = Bench::on(b.disk());
            b.put(&txt, &old);
            // 400 bytes, without anything about the text.
            b.put(&state, &st.encode()[..400]);
            b.open(path);
            if cut {
                for _ in 0..12 {
                    b.step();
                }
                b = Bench::on(b.disk());
                b.open(path);
            }
            b.idle();
            assert!(b.text(path).as_ref() == Some(&want), "{what}: another text");
            // Back to the word's or the paragraph's start, and what the shares lose.
            let near = |at: u32, x: u32| if moved { at <= x && x - at <= 64 } else { at == x };
            let at = b.books.book.top.offset;
            // Of the same book it may have been shown before the new length was known.
            assert!(near(at, pos) || same && near(at, was(pos)), "{what}: {at} for {pos}");
            let m = b.books.book.top;
            b.books.request(Req::Seen(m));
            for (i, mark) in (0..).zip(&marks) {
                b.books.request(Req::Bookmark(i));
                b.idle();
                let at = b.books.book.top.offset;
                assert!(near(at, *mark), "{what}: {at} for {mark}");
                let s = b.shown().unwrap();
                assert!(s.len() > 100 && want[at as usize..].starts_with(s), "{what}");
                let begins = (0x10..0x20).contains(&s[0]) || want[at as usize - 1] == b' ';
                assert!(begins, "{what}: within a word");
            }
            b.close();
            let (p, m) = b.places(path);
            assert!(p == at && m.iter().zip(&marks).all(|(a, b)| a.abs_diff(*b) <= 2), "{what}: {p} {m:?}");
            // Once is enough.
            let mut b = Bench::on(b.disk());
            b.open(path);
            b.idle();
            assert_eq!((b.books.book.top.offset, b.places(path)), (p, (p, m)), "{what}");
        }
    }
}

/// Regression: a folder that could not be read while the card was searched
/// counted as read to its end, and a book whose record could not be written was
/// left out, for as long as no file changed.
#[test]
fn regress_a_failed_search_left_books_out() {
    let mut names = Vec::new();
    for folder in 0..3 {
        names.extend((0..6).map(|k| format!("/Books/{folder}/Book number {k} of folder {folder}.txt")));
    }
    let mut b = Bench::new(&[("/Books/a.txt", b"Title: One\n\nText.\n")]);
    for folder in 0..3 {
        block_on(b.vol.create_dir(&format!("/Books/{folder}"))).unwrap();
    }
    for n in &names {
        b.put(n, format!("Title: T{}\n\nText.\n", &n[7..]).as_bytes());
    }
    let disk = b.disk();
    // The titles after a start, and the steps to get there.
    let start = |disk: SparseDisk, fail: Option<(u32, u32, u32)>| {
        let mut b = Bench::on(disk);
        b.books.request(Req::Library(Scope::BooksFolder));
        let mut n = 0;
        loop {
            if let Some((_, reads, writes)) = fail.filter(|f| f.0 == n) {
                let d = b.vol.device();
                (d.reads, d.writes) = (reads, writes);
            }
            n += 1;
            assert!(n < 20_000, "never idle: {fail:?} {:?}", b.books.desk.next_kind(&b.books.shelf));
            if !b.step() {
                break;
            }
        }
        b.heal();
        // A card that is dead for good has no library: it is read or made when somebody next looks.
        if fail.is_some_and(|f| f.1.max(f.2) == u32::MAX) && b.books.lib.phase == LibPhase::Unknown {
            return (Vec::new(), n, b.disk());
        }
        assert_eq!(b.books.lib.phase, LibPhase::Ready, "{fail:?}");
        let mut titles = Vec::new();
        for row in 0..b.books.lib.count {
            b.books.request(Req::Rows(row));
            b.idle();
            titles.push(b.books.lib.row(row).unwrap().title.as_str().to_string());
        }
        (titles, n, b.disk())
    };
    let (want, steps, _) = start(disk.clone(), None);
    assert_eq!(want.len(), 19);
    for at in 0..steps {
        for (reads, writes) in [(1, 0), (TRIES - 1, 0), (u32::MAX, 0), (0, 1), (0, u32::MAX)] {
            let what = format!("step {at}, {reads} reads and {writes} writes failed");
            let (now, _, disk) = start(disk.clone(), Some((at, reads, writes)));
            if writes == 0 && reads < TRIES {
                assert!(now == want, "{what}: {now:?}");
            }
            let (got, _, _) = start(disk, None);
            // (Books go by their file's name if the card did not give their head.)
            let named = got.iter().filter(|t| !want.contains(t)).count();
            assert!(
                got.len() == want.len() && (named == 0 || reads == u32::MAX),
                "{what}: {} books, {named} by name",
                got.len()
            );
        }
    }
}

/// Regression: a read that failed while a book was laid out ended its pages
/// there, and one that failed for the page that is shown left that empty. At any
/// step the card fails for a moment, or for good: the page is right, or it is
/// said that there is none, and with the card well again all is there.
#[test]
fn regress_a_failed_read_ended_the_pages() {
    for (path, data) in books() {
        let (disk, want, _) = healthy(path, &data);
        let run = |fail: Option<(u32, u32)>| {
            let what = format!("{path}, {fail:?}");
            let mut b = Bench::on(disk.clone());
            b.open(path);
            let mut n = 0;
            for r in [Req::Permille(700), Req::PrevPage, Req::Chapter(true), Req::Toc(1), Req::LineUp, Req::Permille(9)]
            {
                let mut rest = 0;
                loop {
                    if let Some((_, reads)) = fail.filter(|f| f.0 == n) {
                        b.vol.device().reads = reads;
                    }
                    n += 1;
                    rest += 1;
                    assert!(rest < 20_000, "{what}: never idle");
                    if !b.step() {
                        break;
                    }
                }
                if b.books.book.phase == Phase::Ready {
                    let s = b.shown().unwrap_or_else(|| panic!("{what}: no page and not a word"));
                    let top = b.books.book.top.offset as usize;
                    assert!(!s.is_empty() && want[top..].starts_with(s), "{what}: another text");
                }
                b.books.request(r);
            }
            let (phase, pages) = (b.books.book.phase, b.books.book.pages);
            b.heal();
            b.open(path);
            b.idle();
            let now = &b.books.book;
            assert!(now.phase == Phase::Ready && now.complete, "{what}: {:?} {}", now.phase, now.complete);
            (phase, pages, b.books.book.pages, n)
        };
        let (_, pages, _, steps) = run(None);
        for at in some(steps) {
            for reads in [1, TRIES - 1, u32::MAX] {
                let (phase, now, then, _) = run(Some((at, reads)));
                assert_eq!(then, pages, "{path}, {reads} failed reads from step {at}");
                if reads < TRIES {
                    assert_eq!((phase, now), (Phase::Ready, pages), "{path}, {reads} failed reads from step {at}");
                }
            }
        }
    }
}
