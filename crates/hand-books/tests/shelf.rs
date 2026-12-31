//! The Books model over a real FAT32 / exFAT image (formatted with the
//! Linux tools, held in a RAM disk; skipped if they are missing): the
//! library search, opening (conversion, contents, layout in steps),
//! reading every page through the reader's own path, jumps, bookmarks
//! and position kept across a reopen, a re-layout keeping the position,
//! card work bounded per step, writes only under `/.handos`, and a clean
//! file system after. the same for EPUB books, with the scratch
//! lent or not.

#[path = "common/epubkit.rs"]
mod kit;

use hand_books::files::{self, CACHE_DIR, LibRecord, NORM_HEADER, PROGRESS_NEW};
use hand_books::layout::{self, Line, Mark, Metrics, Params, Skip};
use hand_books::norm::{BOLD, Item, item_at};
use hand_books::shelf::{Books, Found, LibPhase, Phase, Req, Scope, Shelf};
use hand_fs::host::{SparseDisk, blank, block_on};
use hand_fs::{BlockDevice, CacheSlot, FsKind, MountOptions, OpenMode, Sector, Volume};

/// A RAM disk that counts the sectors read and written.
struct Counting {
    disk: SparseDisk,
    reads: u64,
    writes: u64,
}

impl BlockDevice for Counting {
    type Error = <SparseDisk as BlockDevice>::Error;
    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), Self::Error> {
        self.reads += buf.len() as u64;
        self.disk.read(lba, buf).await
    }
    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), Self::Error> {
        self.writes += buf.len() as u64;
        self.disk.write(lba, buf).await
    }
    fn sector_count(&self) -> u32 {
        self.disk.sector_count()
    }
}

type Vol<'c> = Volume<'c, Counting>;

/// An empty card in memory: exFAT, or FAT32 with clusters of one sector.
fn image(exfat: bool) -> SparseDisk {
    let (kind, cluster) = if exfat { (FsKind::ExFat, 8) } else { (FsKind::Fat32, 1) };
    blank(kind, cluster, 40 << 11)
}

/// With the feature `tools` a program that shares no code with ours looks for faults.
fn fsck(disk: &SparseDisk, exfat: bool) {
    if cfg!(feature = "tools") {
        hand_testkit::tools::fsck(exfat, |path| disk.save(path).unwrap());
    }
}

/// Every character 6 px (bold 7), CJK 12, space 4: the reader's fonts
/// stand-in.
struct Mono;
impl Metrics for Mono {
    fn advance(&self, c: char, style: u8) -> u16 {
        let base = if layout::breaks_around(c) {
            12
        } else if c == ' ' {
            4
        } else {
            6
        };
        base + u16::from(style & BOLD != 0)
    }
}

const P: Params = Params { width: 110, height: 100, line: 16, gap: 3, indent: 8, inset: 8, justify: false, font: 0 };

fn cp1251(s: &str) -> Vec<u8> {
    // Russian letters only (and ASCII): enough for the sample.
    s.chars()
        .map(|c| match c {
            'А'..='я' => (u32::from(c) - 0x410 + 0xC0) as u8,
            'Ё' => 0xA8,
            'ё' => 0xB8,
            '—' => 0x97,
            '«' => 0xAB,
            '»' => 0xBB,
            c if c.is_ascii() => c as u8,
            _ => b'?',
        })
        .collect()
}

const TALE: &str = "The Project Gutenberg eBook\r\n\r\nTitle: A Tale of Two Cities\r\nAuthor: Charles Dickens\r\n\r\nBook the First--Recalled to Life\r\n\r\nCHAPTER I.\r\n\r\nThe Period\r\n\r\n";
const PARA: &str = "It was the best of times, it was the worst of times, it was the age of wisdom,\r\nit was the age of foolishness, it was the epoch of belief, it was the epoch\r\nof incredulity, it was the season of Light, it was the season of Darkness.\r\n\r\n";

fn tale() -> Vec<u8> {
    let mut s = String::from(TALE);
    for ch in 1..=6 {
        for _ in 0..12 {
            s.push_str(PARA);
        }
        s.push_str(&format!("CHAPTER {}.\r\n\r\n", ["II", "III", "IV", "V", "VI", "VII"][ch - 1]));
    }
    // Latin-1: one accented word, so it is not UTF-8.
    s.push_str("The end, caf\u{e9}.\r\n");
    s.chars().map(|c| c as u32 as u8).collect()
}

fn war() -> Vec<u8> {
    let mut body = String::new();
    for ch in 1..=5 {
        body.push_str(&format!("<section><title><p>Глава {ch}</p></title>"));
        for _ in 0..8 {
            body.push_str("<p>— Ну, что, князь, Генуя и Лукка стали не больше, как поместья, <emphasis>поместья</emphasis> фамилии Буонапарте.</p>");
        }
        body.push_str("</section>");
    }
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"windows-1251\"?>\n<FictionBook><description><title-info><author><first-name>Лев</first-name><last-name>Толстой</last-name></author><book-title>Война и мир</book-title></title-info></description><body><title><p>Война и мир</p></title>{body}</body></FictionBook>"
    );
    cp1251(&xml)
}

fn notes() -> Vec<u8> {
    let mut s = String::from("---\ntitle: Field notes\nauthor: Orpheus\n---\n# Field notes\n\n");
    for i in 1..=4 {
        s.push_str(&format!(
            "## Day {i}\n\nWe walked *far* today and saw **many** birds; the path was `steep`.\n\n- one\n- two\n\n"
        ));
    }
    s.into_bytes()
}

fn utf16() -> Vec<u8> {
    let mut b = vec![0xFF, 0xFE];
    b.extend(
        "夜に駆ける\r\n\r\n沈むように溶けてゆくように、二人だけの空が広がる夜に。\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes),
    );
    b
}

fn put(vol: &mut Vol<'_>, path: &str, data: &[u8]) {
    let mut f = block_on(vol.open(path, OpenMode::CreateNew)).unwrap();
    block_on(vol.write(&mut f, data)).unwrap();
    block_on(vol.close(f)).unwrap();
}

fn fill(vol: &mut Vol<'_>) {
    for d in ["/Books", "/Books/Russian", "/Books/.hidden", "/Music"] {
        block_on(vol.create_dir(d)).unwrap();
    }
    put(vol, "/Books/tale.txt", &tale());
    put(vol, "/Books/Russian/war.fb2", &war());
    put(vol, "/Books/notes.md", &notes());
    put(vol, "/Books/yoru.txt", &utf16());
    put(vol, "/Books/cover.jpg", b"\xFF\xD8");
    put(vol, "/Books/.hidden/secret.txt", b"no");
    put(vol, "/README.TXT", b"Title: Read me\nA card.\n");
    put(vol, "/Music/info.md", b"# Album notes\n");
    block_on(vol.flush()).unwrap();
}

/// Steps until `done`; the most sectors any one step read and wrote.
fn run(shelf: &mut Books, vol: &mut Vol<'_>, mut done: impl FnMut(&Shelf) -> bool) -> (u64, u64, u32) {
    let (mut r, mut w, mut n) = (0, 0, 0);
    for _ in 0..200_000 {
        if done(&shelf.shelf) {
            return (r, w, n);
        }
        let (r0, w0) = (vol.device().reads, vol.device().writes);
        block_on(shelf.step(vol, &Mono));
        r = r.max(vol.device().reads - r0);
        w = w.max(vol.device().writes - w0);
        n += 1;
    }
    panic!("never done");
}

fn idle(shelf: &mut Books, vol: &mut Vol<'_>) {
    for _ in 0..200_000 {
        if !block_on(shelf.step(vol, &Mono)) {
            return;
        }
    }
    panic!("never idle");
}

fn titles(shelf: &mut Books, vol: &mut Vol<'_>) -> Vec<(String, String)> {
    shelf.request(Req::Rows(0));
    idle(shelf, vol);
    (0..shelf.lib.count)
        .map(|i| {
            let r = shelf.lib.row(i).unwrap();
            (r.title.as_str().to_string(), r.author.as_str().to_string())
        })
        .collect()
}

fn row_of(shelf: &Shelf, title: &str) -> u16 {
    (0..shelf.lib.count).find(|&i| shelf.lib.row(i).unwrap().title.as_str() == title).unwrap()
}

/// The text of the lines of the view (as the reader draws it).
fn view_lines(shelf: &Shelf) -> (Vec<String>, layout::PageInfo) {
    let b = &shelf.book;
    let (base, w, at_end) = b.window().expect("window");
    let mut lines = Vec::new();
    let info = layout::page(w, base, at_end, b.top, b.skip, P, &Mono, &mut |l: &Line, _| {
        let mut s = String::new();
        let mut i = (l.mark.offset - base) as usize;
        while i < (l.end - base) as usize {
            let (it, n) = item_at(w, i).unwrap();
            if let Item::Char(c) = it {
                s.push(c);
            }
            i += n;
        }
        lines.push(s);
    });
    (lines, info)
}

fn read_file(vol: &mut Vol<'_>, path: &str) -> Vec<u8> {
    let mut f = block_on(vol.open(path, OpenMode::Read)).unwrap();
    let mut b = vec![0u8; f.size() as usize];
    let n = block_on(vol.read_exact_or_eof(&mut f, &mut b)).unwrap();
    b.truncate(n);
    b
}

fn words(text: &[u8]) -> String {
    let mut s = String::new();
    let mut i = 0;
    while let Some((it, n)) = item_at(text, i) {
        if let Item::Char(c) = it
            && c != ' '
        {
            s.push(c);
        }
        i += n;
    }
    s
}

fn book(exfat: bool) {
    let disk = image(exfat);
    let mut cache = vec![CacheSlot::EMPTY; 8];
    let dev = Counting { disk, reads: 0, writes: 0 };
    let mut vol: Vol<'_> = block_on(Volume::mount(dev, &mut cache, MountOptions::default())).unwrap();
    fill(&mut vol);
    let before: Vec<Vec<u8>> =
        ["/Books/tale.txt", "/Books/Russian/war.fb2", "/README.TXT"].iter().map(|p| read_file(&mut vol, p)).collect();
    // Writes only under /.handos.
    vol.set_write_prefix(Some("/.handos"));

    // The library: /Books only, sorted by title, titles from the files.
    let mut shelf = Books::new();
    shelf.request(Req::Library(Scope::BooksFolder));
    let (r, w, _) = run(&mut shelf, &mut vol, |s| s.lib.phase == LibPhase::Ready);
    // Making a folder zeroes its cluster (4 KiB here: 8 sectors and the
    // entry), once; every other step writes at most a few sectors.
    assert!(r <= 16 && w <= 12, "library search step: {r} read, {w} written");
    let t = titles(&mut shelf, &mut vol);
    assert_eq!(
        t,
        [
            ("A Tale of Two Cities".into(), "Charles Dickens".into()),
            ("Field notes".into(), "Orpheus".into()),
            ("yoru".into(), String::new()),
            ("Война и мир".into(), "Лев Толстой".into()),
        ]
    );
    assert!((0..4).all(|i| shelf.lib.row(i).unwrap().progress == PROGRESS_NEW));

    // Open the FB2: converted (Windows-1251), contents, laid out.
    shelf.request(Req::Params(P));
    let war_row = row_of(&shelf, "Война и мир");
    shelf.request(Req::Open(war_row));
    let (r, w, n) = run(&mut shelf, &mut vol, |s| s.book.phase == Phase::Ready && s.book.complete);
    assert!(r <= 16 && w <= 16, "open step: {r} read, {w} written ({n} steps)");
    let b = &shelf.book;
    assert_eq!(b.toc_count, 6, "the book's title and five chapters");
    assert!(b.pages > 10, "{} pages", b.pages);
    let text = read_file(&mut vol, &{
        let mut p = files::PathBuf::new();
        p.file(CACHE_DIR, b.id, "txt").to_string()
    });
    let text = &text[NORM_HEADER..];
    assert_eq!(text.len() as u32, b.text_len);
    assert!(words(text).contains("Глава3"));

    // Every page through the reader's path (window, page, next): all the
    // words once, in order.
    let mut all = String::new();
    let mut pages = 0;
    loop {
        idle(&mut shelf, &mut vol);
        let (lines, info) = view_lines(&shelf);
        assert!(!info.short, "the window holds the page");
        assert_eq!(shelf.book.page_no, Some(pages), "page number");
        for l in &lines {
            all.extend(l.chars().filter(|c| *c != ' '));
        }
        pages += 1;
        match info.next {
            Some(m) => shelf.request(Req::Show(m)),
            None => break,
        }
    }
    assert_eq!(pages, shelf.book.pages);
    assert_eq!(all, words(text), "no word lost or duplicated");

    // Back a page, a line up, to 50 %, the next and previous chapter.
    shelf.request(Req::Permille(500));
    idle(&mut shelf, &mut vol);
    let half = shelf.book.top;
    let k = shelf.book.page_no.unwrap();
    assert!(k > 2 && k < pages - 2);
    assert!(half.offset <= text.len() as u32 / 2);
    shelf.request(Req::PrevPage);
    idle(&mut shelf, &mut vol);
    assert_eq!(shelf.book.page_no, Some(k - 1));
    let (_, prev) = view_lines(&shelf);
    assert_eq!(prev.next, Some(half), "the page before ends where it was");
    shelf.request(Req::Show(half));
    shelf.request(Req::LineUp);
    idle(&mut shelf, &mut vol);
    let (up, upi) = view_lines(&shelf);
    assert!(upi.first.unwrap().offset < half.offset && upi.skip > 0, "{up:?}");
    shelf.request(Req::Chapter(true));
    idle(&mut shelf, &mut vol);
    let ch = shelf.book.top;
    assert!(ch.offset > half.offset && ch.kind.level().is_some());
    shelf.request(Req::Chapter(false));
    idle(&mut shelf, &mut vol);
    assert!(shelf.book.top.offset < ch.offset && shelf.book.top.kind.level().is_some());
    // Contents rows.
    shelf.request(Req::TocRows(0));
    idle(&mut shelf, &mut vol);
    assert_eq!(shelf.book.toc_row(2).unwrap().title(), "Глава 2");
    shelf.request(Req::Toc(3));
    idle(&mut shelf, &mut vol);
    let (l3, _) = view_lines(&shelf);
    assert_eq!(l3[0], "Глава 3");

    // A bookmark here, then reading on; close; the position and the
    // bookmark come back with the book, the library shows progress.
    let first = view_lines(&shelf).1.first.unwrap();
    shelf.request(Req::AddBookmark(first));
    shelf.request(Req::Permille(800));
    idle(&mut shelf, &mut vol);
    let at = view_lines(&shelf).1.first.unwrap();
    shelf.request(Req::Seen(at));
    shelf.request(Req::Close);
    idle(&mut shelf, &mut vol);
    assert_eq!(shelf.book.phase, Phase::Closed);
    let progress = shelf.lib.row(war_row).unwrap().progress;
    assert!((700..=800).contains(&progress), "{progress}");

    let mut again = Books::new();
    again.request(Req::Library(Scope::BooksFolder));
    idle(&mut again, &mut vol);
    again.request(Req::Params(P));
    titles(&mut again, &mut vol);
    assert_eq!(again.lib.row(war_row).unwrap().progress, progress, "progress in the library file");
    again.request(Req::Open(war_row));
    let steps_before = again.steps;
    run(&mut again, &mut vol, |s| s.book.phase == Phase::Ready && s.book.window().is_some());
    // (The open itself is five steps of one file operation each.)
    assert!(again.steps - steps_before < 14, "cached: no conversion ({} steps)", again.steps - steps_before);
    assert_eq!(again.book.top, at, "position restored");
    let bm = again.book.state.bookmarks();
    assert_eq!(bm.len(), 1);
    assert_eq!(bm[0].mark, first);
    assert!(bm[0].snippet.as_str().starts_with("Глава 3"), "{}", bm[0].snippet.as_str());
    idle(&mut again, &mut vol);
    assert!(again.book.complete, "the index from the cache");

    // Another layout keeps the position: the new index's page holds it.
    let narrow = Params { width: 80, line: 18, ..P };
    again.request(Req::Params(narrow));
    run(&mut again, &mut vol, |s| s.book.complete);
    idle(&mut again, &mut vol);
    assert_eq!(again.book.top, at);
    assert!(again.book.page_no.is_some());
    again.request(Req::Close);
    idle(&mut again, &mut vol);

    // The other books open and lay out too (Latin-1 text with a Gutenberg
    // header, Markdown, UTF-16 with CJK).
    for title in ["A Tale of Two Cities", "Field notes", "yoru"] {
        let row = row_of(&again, title);
        again.request(Req::Open(row));
        run(&mut again, &mut vol, |s| s.book.phase == Phase::Ready && s.book.complete);
        let (lines, _) = view_lines(&again);
        assert!(!lines.is_empty(), "{title}");
        match title {
            "A Tale of Two Cities" => {
                assert_eq!(again.book.toc_count, 8, "book + 7 chapters");
                assert!(lines.iter().any(|l| l.contains("Gutenberg")));
            }
            "Field notes" => assert_eq!(again.book.toc_count, 5),
            _ => assert_eq!(lines[0], "夜に駆ける"),
        }
        again.request(Req::Close);
        idle(&mut again, &mut vol);
    }

    // The whole card: the read-me and the album notes too; hidden folders
    // and other files never.
    again.request(Req::Rescan(Scope::WholeCard));
    run(&mut again, &mut vol, |s| s.lib.phase == LibPhase::Ready);
    let all = titles(&mut again, &mut vol);
    assert_eq!(all.len(), 6, "{all:?}");
    assert!(all.iter().any(|(t, _)| t == "Read me") && all.iter().any(|(t, _)| t == "Album notes"));

    // Nothing outside /.handos changed; the file system is clean.
    vol.set_write_prefix(None);
    let after: Vec<Vec<u8>> =
        ["/Books/tale.txt", "/Books/Russian/war.fb2", "/README.TXT"].iter().map(|p| read_file(&mut vol, p)).collect();
    assert_eq!(before, after);
    let mut lib = vec![0u8; files::LIB_RECORD];
    let mut f = block_on(vol.open(files::LIBRARY_PATH, OpenMode::Read)).unwrap();
    f.set_position(files::lib_record_at(0));
    block_on(vol.read_exact_or_eof(&mut f, &mut lib)).unwrap();
    assert!(!LibRecord::decode(&lib).path().is_empty());
    block_on(vol.flush()).unwrap();
    let (dev, _) = block_on(vol.unmount());
    fsck(&dev.disk, exfat);
}

#[test]
fn books_on_fat32() {
    book(false);
}

#[test]
fn books_on_exfat() {
    book(true);
}

/// A book changed on the card after its first open is converted again
/// (the cache keeps the size and time it was made from).
#[test]
fn changed_book_is_converted_again() {
    let disk = image(false);
    let mut cache = vec![CacheSlot::EMPTY; 8];
    let dev = Counting { disk, reads: 0, writes: 0 };
    let mut vol: Vol<'_> = block_on(Volume::mount(dev, &mut cache, MountOptions::default())).unwrap();
    block_on(vol.create_dir("/Books")).unwrap();
    put(&mut vol, "/Books/a.txt", b"First version.\n");
    let mut shelf = Books::new();
    shelf.request(Req::Library(Scope::BooksFolder));
    shelf.request(Req::Params(P));
    idle(&mut shelf, &mut vol);
    shelf.request(Req::Open(0));
    run(&mut shelf, &mut vol, |s| s.book.phase == Phase::Ready && s.book.window().is_some());
    assert_eq!(view_lines(&shelf).0, ["First version."]);
    shelf.request(Req::Close);
    idle(&mut shelf, &mut vol);
    let mut f = block_on(vol.open("/Books/a.txt", OpenMode::Truncate)).unwrap();
    block_on(vol.write(&mut f, b"Second, longer version.\n")).unwrap();
    block_on(vol.close(f)).unwrap();
    shelf.request(Req::Open(0));
    run(&mut shelf, &mut vol, |s| s.book.phase == Phase::Ready && s.book.window().is_some());
    assert_eq!(view_lines(&shelf).0, ["Second, longer", "version."]);
    let _ = Mark::START;
    let _ = Skip::None;
}

/// Steps with the scratch lent (or not) until `done` (one step at least:
/// a request takes effect in a step); the most sectors any one step read
/// and wrote, and the steps.
fn run_lent(
    shelf: &mut Books,
    vol: &mut Vol<'_>,
    mut scratch: Option<&mut [u8]>,
    mut done: impl FnMut(&Shelf) -> bool,
) -> (u64, u64, u32) {
    let (mut r, mut w, mut n) = (0, 0, 0);
    for _ in 0..400_000 {
        if n > 0 && done(&shelf.shelf) {
            return (r, w, n);
        }
        let (r0, w0) = (vol.device().reads, vol.device().writes);
        block_on(shelf.step_with(vol, &Mono, scratch.as_deref_mut()));
        r = r.max(vol.device().reads - r0);
        w = w.max(vol.device().writes - w0);
        n += 1;
    }
    panic!("never done");
}

fn idle_lent(shelf: &mut Books, vol: &mut Vol<'_>, mut scratch: Option<&mut [u8]>) {
    for _ in 0..400_000 {
        if !block_on(shelf.step_with(vol, &Mono, scratch.as_deref_mut())) {
            return;
        }
    }
    panic!("never idle");
}

fn epub_books(exfat: bool) {
    let disk = image(exfat);
    let mut cache = vec![CacheSlot::EMPTY; 8];
    let dev = Counting { disk, reads: 0, writes: 0 };
    let mut vol: Vol<'_> = block_on(Volume::mount(dev, &mut cache, MountOptions::default())).unwrap();
    block_on(vol.create_dir("/Books")).unwrap();
    let (e3, e2) = (kit::epub3(), kit::epub2());
    put(&mut vol, "/Books/lighthouse.epub", &e3);
    put(&mut vol, "/Books/winter.epub", &e2);
    put(&mut vol, "/Books/broken.epub", b"Not an archive at all.");
    block_on(vol.flush()).unwrap();
    vol.set_write_prefix(Some("/.handos"));
    let mut scratch = vec![0u8; hand_books::inflate::SCRATCH];

    // The search without the scratch: EPUB titles are the file names.
    let mut shelf = Books::new();
    {
        // The step futures (card task frames on the device; host sizes).
        let a = core::mem::size_of_val(&shelf.step(&mut vol, &Mono));
        let b = core::mem::size_of_val(&shelf.step_with(&mut vol, &Mono, None));
        eprintln!("Books::step future {a} B, step_with {b} B");
        // Small, because
        // the steps' buffers, the open's directory entry and the
        // library's record and reader are in the desk; the rest is mostly the
        // file system's own futures (a path walk's open: 1,608 B here).
        assert!(b <= 2_816, "step_with future {b} B");
    }
    shelf.request(Req::Library(Scope::BooksFolder));
    run_lent(&mut shelf, &mut vol, None, |s| s.lib.phase == LibPhase::Ready);
    shelf.request(Req::Rows(0));
    idle_lent(&mut shelf, &mut vol, None);
    let names: Vec<String> = (0..3).map(|i| shelf.lib.row(i).unwrap().title.as_str().to_string()).collect();
    assert_eq!(names, ["broken", "lighthouse", "winter"]);

    // With it: from the package documents.
    shelf.request(Req::Rescan(Scope::BooksFolder));
    let (r, w, _) =
        run_lent(&mut shelf, &mut vol, Some(&mut scratch), |s| s.lib.phase == LibPhase::Ready && s.lib.count == 3);
    assert!(r <= 16 && w <= 12, "library search step: {r} read, {w} written");
    let t = titles(&mut shelf, &mut vol);
    assert_eq!(
        t,
        [
            ("broken".into(), String::new()),
            ("The Lighthouse Keeper".into(), "Orpheus Tests".into()),
            ("Winter Harbour".into(), "Orpheus Tests".into()),
        ]
    );

    // Opening waits for the scratch, then converts in bounded steps.
    shelf.request(Req::Params(P));
    let row = row_of(&shelf, "The Lighthouse Keeper");
    shelf.request(Req::Open(row));
    idle_lent(&mut shelf, &mut vol, None);
    assert_eq!(shelf.book.phase, Phase::Converting);
    assert!(shelf.book.waiting && shelf.needs_scratch());
    let (r, w, n) =
        run_lent(&mut shelf, &mut vol, Some(&mut scratch), |s| s.book.phase == Phase::Ready && s.book.complete);
    // A piece of the text is 8 sectors, and at its first write clusters are
    // found and noted too.
    assert!(r <= 16 && w <= 16, "EPUB open step: {r} read, {w} written ({n} steps)");
    assert!(!shelf.needs_scratch());
    let b = &shelf.book;
    assert_eq!(b.toc_count, 7);
    assert_eq!(&b.lang[..2], b"en");
    let text = read_file(&mut vol, &{
        let mut p = files::PathBuf::new();
        p.file(CACHE_DIR, b.id, "txt").to_string()
    });
    let text = &text[NORM_HEADER..];
    assert_eq!(kit::paragraphs(text), kit::epub3_paras(), "no text lost");

    // Every page through the reader: every word once, in order.
    let mut all = String::new();
    let mut pages = 0;
    loop {
        idle_lent(&mut shelf, &mut vol, None);
        let (lines, info) = view_lines(&shelf);
        assert_eq!(shelf.book.page_no, Some(pages));
        for l in &lines {
            all.extend(l.chars().filter(|c| *c != ' '));
        }
        pages += 1;
        match info.next {
            Some(m) => shelf.request(Req::Show(m)),
            None => break,
        }
    }
    assert_eq!(pages, shelf.book.pages);
    assert_eq!(all, words(text));

    // The contents: rows, jumps to each entry, the next chapter.
    shelf.request(Req::TocRows(0));
    idle_lent(&mut shelf, &mut vol, None);
    assert_eq!(shelf.book.toc_row(1).unwrap().title(), "The Lamp");
    for (i, first) in [(1, "The Lamp"), (2, "Before the mark, “quoted”"), (5, "Глава 3")] {
        shelf.request(Req::Toc(i));
        idle_lent(&mut shelf, &mut vol, None);
        let (l, _) = view_lines(&shelf);
        assert!(l[0].starts_with(first) || first.starts_with(&l[0]), "entry {i}: {:?}", l[0]);
    }
    shelf.request(Req::Toc(0));
    idle_lent(&mut shelf, &mut vol, None);
    shelf.request(Req::Chapter(true));
    idle_lent(&mut shelf, &mut vol, None);
    assert_eq!(view_lines(&shelf).0[0], "The Lamp");
    shelf.request(Req::Close);
    idle_lent(&mut shelf, &mut vol, None);

    // Opened again: from the cache, no scratch wanted.
    shelf.request(Req::Open(row));
    let before = shelf.steps;
    run_lent(&mut shelf, &mut vol, None, |s| s.book.phase == Phase::Ready && s.book.window().is_some());
    assert!(shelf.steps - before < 10, "cached");
    shelf.request(Req::Close);
    idle_lent(&mut shelf, &mut vol, None);

    // The EPUB 2 book; the broken one fails.
    let row = row_of(&shelf, "Winter Harbour");
    shelf.request(Req::Open(row));
    run_lent(&mut shelf, &mut vol, Some(&mut scratch), |s| s.book.phase == Phase::Ready && s.book.complete);
    assert_eq!(shelf.book.toc_count, 3);
    assert_eq!(view_lines(&shelf).0[0], "I. The Ice");
    shelf.request(Req::Close);
    idle_lent(&mut shelf, &mut vol, None);
    let row = row_of(&shelf, "broken");
    shelf.request(Req::Open(row));
    run_lent(&mut shelf, &mut vol, Some(&mut scratch), |s| s.book.phase == Phase::Failed);
    // (Its files' entries are written in the steps after.)
    idle_lent(&mut shelf, &mut vol, None);

    // A book first listed by its file name gets its title on opening.
    let mut other = Books::new();
    other.request(Req::Rescan(Scope::BooksFolder));
    run_lent(&mut other, &mut vol, None, |s| s.lib.phase == LibPhase::Ready && s.lib.count == 3);
    other.request(Req::Params(P));
    titles(&mut other, &mut vol);
    // Its cache gone (converted again on opening).
    let row = row_of(&other, "lighthouse");
    let id = files::book_id("/Books/lighthouse.epub");
    block_on(vol.remove(files::PathBuf::new().file(CACHE_DIR, id, "txt"))).unwrap();
    other.request(Req::Open(row));
    run_lent(&mut other, &mut vol, Some(&mut scratch), |s| s.book.phase == Phase::Ready);
    idle_lent(&mut other, &mut vol, Some(&mut scratch));
    assert_eq!(other.lib.row(row).unwrap().title.as_str(), "The Lighthouse Keeper");
    assert_eq!(other.book.title.as_str(), "The Lighthouse Keeper");

    // The books are as they were; the file system is clean.
    vol.set_write_prefix(None);
    assert_eq!(read_file(&mut vol, "/Books/lighthouse.epub"), e3);
    assert_eq!(read_file(&mut vol, "/Books/winter.epub"), e2);
    block_on(vol.flush()).unwrap();
    let (dev, _) = block_on(vol.unmount());
    fsck(&dev.disk, exfat);
}

#[test]
fn epub_on_fat32() {
    epub_books(false);
}

#[test]
fn epub_on_exfat() {
    epub_books(true);
}

/// a conversion or a layout given up (another book
/// opened during it, the layout changed while it ran) dropped its files
/// without writing their directory entries: the clusters it had written
/// were lost for good (fsck.fat: "Reclaimed N unused clusters"), on every
/// such change. The EPUB job's scratch tables were never written back at
/// all.
#[test]
fn regress_abandoned_job_loses_no_clusters() {
    let disk = image(false);
    let mut cache = vec![CacheSlot::EMPTY; 8];
    let dev = Counting { disk, reads: 0, writes: 0 };
    let mut vol: Vol<'_> = block_on(Volume::mount(dev, &mut cache, MountOptions::default())).unwrap();
    block_on(vol.create_dir("/Books")).unwrap();
    put(&mut vol, "/Books/a.txt", &tale().repeat(8));
    put(&mut vol, "/Books/b.txt", &tale());
    put(&mut vol, "/Books/c.epub", &kit::epub3());
    let mut scratch = vec![0u8; hand_books::inflate::SCRATCH];
    let mut shelf = Books::new();
    shelf.request(Req::Library(Scope::BooksFolder));
    shelf.request(Req::Params(P));
    idle(&mut shelf, &mut vol);
    // A conversion given up half way.
    shelf.request(Req::Open(0));
    run(&mut shelf, &mut vol, |s| s.book.phase == Phase::Ready && s.book.pages > 3);
    assert!(shelf.book.length() > shelf.book.text_len, "it is not over");
    // An EPUB's conversion given up half way.
    shelf.request(Req::Open(2));
    run_lent(&mut shelf, &mut vol, Some(&mut scratch), |s| s.book.phase == Phase::Converting && s.book.permille > 0);
    // A layout given up half way, by another layout.
    shelf.request(Req::Open(1));
    run(&mut shelf, &mut vol, |s| s.book.phase == Phase::Ready && s.book.pages > 3);
    assert!(!shelf.book.complete);
    shelf.request(Req::Params(Params { width: 90, ..P }));
    run(&mut shelf, &mut vol, |s| s.book.complete);
    shelf.request(Req::Close);
    idle(&mut shelf, &mut vol);
    block_on(vol.flush()).unwrap();
    let (dev, _) = block_on(vol.unmount());
    fsck(&dev.disk, false);
}

/// The card is ejected after any number of steps, while the library is searched, a book is made ready or read: what was
/// begun ends in order, nothing begins any more, and with a new desk the reader is where it was.
#[test]
fn leaving_loses_nothing_at_any_step() {
    for exfat in [false, true] {
        let mut first = image(exfat);
        {
            let mut cache = vec![CacheSlot::EMPTY; 8];
            let dev = Counting { disk: first, reads: 0, writes: 0 };
            let mut vol: Vol<'_> = block_on(Volume::mount(dev, &mut cache, MountOptions::default())).unwrap();
            block_on(vol.create_dir("/Books")).unwrap();
            put(&mut vol, "/Books/a.txt", &tale().repeat(4));
            put(&mut vol, "/Books/c.epub", &kit::epub3());
            first = block_on(vol.unmount()).0.disk.freeze();
        }
        let mut scratch = vec![0u8; hand_books::inflate::SCRATCH];
        let mut over = false;
        for n in (0..).step_by(7) {
            let mut cache = vec![CacheSlot::EMPTY; 8];
            let dev = Counting { disk: first.clone(), reads: 0, writes: 0 };
            let mut vol: Vol<'_> = block_on(Volume::mount(dev, &mut cache, MountOptions::default())).unwrap();
            let mut shelf = Books::new();
            shelf.request(Req::Library(Scope::BooksFolder));
            shelf.request(Req::Params(P));
            let (mut asked, mut works) = (0, true);
            for _ in 0..n {
                if asked < 2 && shelf.lib.phase == LibPhase::Ready && shelf.lib.count == 2 && !works {
                    shelf.request(Req::Open(asked));
                    asked += 1;
                }
                works = block_on(shelf.step_with(&mut vol, &Mono, Some(&mut scratch)));
            }
            over = asked == 2 && !works;
            let Books { shelf: model, desk } = &mut shelf;
            desk.leave(model);
            let mut steps = 0;
            while block_on(shelf.step_with(&mut vol, &Mono, Some(&mut scratch))) {
                steps += 1;
                assert!(steps < 60, "it does not end after {n} steps");
            }
            // Nothing begins any more, whatever is asked for.
            shelf.request(Req::Open(0));
            shelf.request(Req::Rescan(Scope::WholeCard));
            for _ in 0..20 {
                assert!(!block_on(shelf.step_with(&mut vol, &Mono, Some(&mut scratch))), "after {n} steps");
            }
            let (dev, done) = block_on(vol.unmount());
            done.unwrap();
            fsck(&dev.disk, exfat);
            if over {
                break;
            }
        }
        assert!(over);
    }
}

/// One step of the split as the firmware runs it: the model (`Shelf`) and
/// the card side (`Desk`) apart. Before the step, `Desk::next_kind`
/// predicts; nothing predicted means nothing done. The sectors written.
fn split_step(sh: &mut Shelf, desk: &mut hand_books::shelf::Desk, vol: &mut Vol<'_>) -> (bool, u64) {
    let kind = desk.next_kind(sh);
    let w0 = vol.device().writes;
    let changed = block_on(desk.step_with(sh, vol, &Mono, None));
    if kind.is_none() {
        assert!(!changed, "a step did work no kind predicted");
    }
    (changed, vol.device().writes - w0)
}

/// The model and the card side apart, as on
/// the device. While music plays (`mkdir` off) a missing folder is not
/// made: the work waits (`wants_mkdir`, the step reports nothing done,
/// nothing written, no folder made); once the folders are there the
/// library search, a book's conversion, its layout and every page go on
/// with no step writing more than 12 sectors (measured here: 11
/// on FAT32 and 8 on exFAT, the search's last step and a conversion's
/// write: cluster allocations and the sector cache's write-backs on these
/// 512-byte-cluster images; a folder made zeroes a cluster: 256 sectors on
/// a real card). The card hand-over (`suspend`) writes the reading
/// position, leaves the volume clean and reopens the book there.
fn split(exfat: bool) {
    use hand_books::shelf::Desk;
    let disk = image(exfat);
    let mut cache = vec![CacheSlot::EMPTY; 8];
    let dev = Counting { disk, reads: 0, writes: 0 };
    let mut vol: Vol<'_> = block_on(Volume::mount(dev, &mut cache, MountOptions::default())).unwrap();
    block_on(vol.create_dir("/Books")).unwrap();
    put(&mut vol, "/Books/tale.txt", &tale());
    block_on(vol.flush()).unwrap();
    vol.set_write_prefix(Some("/.handos"));
    let (mut sh, mut desk) = (Shelf::new(), Desk::new());

    // Music plays: no folder made, the work waits for the idle card task.
    desk.mkdir = false;
    sh.request(Req::Library(Scope::BooksFolder));
    sh.request(Req::Params(P));
    let w0 = vol.device().writes;
    for _ in 0..4 {
        if !split_step(&mut sh, &mut desk, &mut vol).0 {
            break;
        }
    }
    assert!(desk.wants_mkdir(), "a folder is missing");
    assert_eq!(vol.device().writes, w0, "nothing written while the folder waits");
    assert!(!split_step(&mut sh, &mut desk, &mut vol).0, "the step does nothing");
    // The music stops: the folders are made (all four, one per step,
    // before the search writes its file).
    desk.mkdir = true;
    for _ in 0..16 {
        split_step(&mut sh, &mut desk, &mut vol);
        if sh.lib.phase == LibPhase::Searching && block_on(vol.open_dir(files::CACHE_DIR)).is_ok() {
            break;
        }
    }
    assert!(!desk.wants_mkdir());
    // The music plays again: everything else, in small writes.
    desk.mkdir = false;
    let most = std::cell::Cell::new(0);
    let go = |sh: &mut Shelf, desk: &mut Desk, vol: &mut Vol<'_>, done: &dyn Fn(&Shelf) -> bool| {
        for _ in 0..200_000 {
            if done(sh) {
                return;
            }
            let (_, w) = split_step(sh, desk, vol);
            most.set(most.get().max(w));
        }
        panic!("never done");
    };
    go(&mut sh, &mut desk, &mut vol, &|s| s.lib.phase == LibPhase::Ready && s.lib.count == 1);
    sh.request(Req::Open(0));
    go(&mut sh, &mut desk, &mut vol, &|s| s.book.phase == Phase::Ready && s.book.complete);
    let pages = sh.book.pages;
    assert!(pages > 3, "{pages} pages");
    // Every page, as the reader turns them.
    for _ in 0..3 {
        go(&mut sh, &mut desk, &mut vol, &|s| s.book.window().is_some());
        let (_, info) = view_lines(&sh);
        let next = info.next.expect("a next page");
        sh.request(Req::Show(next));
        sh.request(Req::Seen(next));
    }
    go(&mut sh, &mut desk, &mut vol, &|s| s.book.window().is_some() && s.book.page_no.is_some());
    let at = sh.book.top;
    assert_eq!(sh.book.page_no, Some(3));
    assert!(most.get() <= 12, "a step wrote {} sectors while music played", most.get());
    for d in files::DIRS {
        assert!(block_on(vol.open_dir(d)).is_ok(), "{d} made before the music played again");
    }
    // The card goes to USB and comes back: the position written, the
    // volume clean, the book open again where it was.
    block_on(desk.suspend(&mut sh, &mut vol, 64));
    assert_eq!(vol.dirty_sectors(), 0);
    assert_eq!(sh.book.phase, Phase::Opening);
    go(&mut sh, &mut desk, &mut vol, &|s| s.book.phase == Phase::Ready && s.book.window().is_some());
    assert_eq!(sh.book.top, at, "reopened at the saved position");
    sh.request(Req::Close);
    for _ in 0..1000 {
        if !split_step(&mut sh, &mut desk, &mut vol).0 {
            break;
        }
    }
    block_on(vol.flush()).unwrap();
    let (dev, _) = block_on(vol.unmount());
    fsck(&dev.disk, exfat);
}

#[test]
fn split_on_fat32() {
    split(false);
}

#[test]
fn split_on_exfat() {
    split(true);
}

/// Regression: an open was one step of five path walks, 50 to 250 ms on a
/// real card, long enough to starve music. Now every step does one file
/// operation: here (a book four folders deep, the cache and state folders
/// holding many files, 8 sector slots and a walk cache) none reads more
/// than the 16 sectors the module promises.
#[test]
fn regress_book_open_was_one_long_step() {
    use hand_books::shelf::Desk;
    let disk = image(false);
    let mut cache = vec![CacheSlot::EMPTY; 8];
    let dev = Counting { disk, reads: 0, writes: 0 };
    let mut vol: Vol<'_> = block_on(Volume::mount(dev, &mut cache, MountOptions::default())).unwrap();
    let mut walks = hand_fs::WalkCache::EMPTY;
    vol.set_walk_cache(&mut walks);
    for d in ["/Music", "/Books", "/Books/one", "/Books/one/two", "/Books/one/two/three"] {
        block_on(vol.create_dir(d)).unwrap();
    }
    for i in 0..40 {
        put(&mut vol, &format!("/Music/a long name for track number {i:03}.mp3"), b"x");
    }
    put(&mut vol, "/Books/one/two/three/The Test Card.txt", &tale());
    put(&mut vol, "/Books/one/two/three/Another book.txt", &notes());
    put(&mut vol, "/Books/one/two/three/Zebra, never opened.txt", &war());
    let (mut sh, mut desk) = (Shelf::new(), Desk::new());
    sh.request(Req::Library(Scope::BooksFolder));
    sh.request(Req::Params(P));
    while block_on(desk.step_with(&mut sh, &mut vol, &Mono, None)) {}
    // Both opened once (cached, laid out), and many other files beside
    // their caches.
    for row in 0..2 {
        sh.request(Req::Open(row));
        while block_on(desk.step_with(&mut sh, &mut vol, &Mono, None)) {}
        assert_eq!(sh.book.phase, Phase::Ready);
        sh.request(Req::Close);
        while block_on(desk.step_with(&mut sh, &mut vol, &Mono, None)) {}
    }
    for i in 0..60 {
        put(&mut vol, &format!("/.handos/cache/books/other cached file {i:03}.txt"), b"x");
        put(&mut vol, &format!("/.handos/books/other state file {i:03}.pos"), b"x");
    }
    block_on(vol.flush()).unwrap();
    // Each opened again, as while music plays (no folder made): the most
    // sectors a step read.
    desk.mkdir = false;
    let mut most = 0;
    for row in [1, 0, 1] {
        sh.request(Req::Open(row));
        for _ in 0..1000 {
            if sh.book.phase == Phase::Ready && sh.book.window().is_some() && sh.book.page_no.is_some() {
                break;
            }
            let r0 = vol.device().reads;
            block_on(desk.step_with(&mut sh, &mut vol, &Mono, None));
            most = most.max(vol.device().reads - r0);
        }
        assert_eq!(sh.book.phase, Phase::Ready);
        sh.request(Req::Close);
        while block_on(desk.step_with(&mut sh, &mut vol, &Mono, None)) {}
    }
    assert!(most <= 16, "a step of an open read {most} sectors");
    // A book never opened: its conversion starts, the text's and the
    // contents' cache files made in steps of their own.
    let mut most_io = 0;
    sh.request(Req::Open(2));
    let mut was_converting = false;
    for _ in 0..12 {
        let (r0, w0) = (vol.device().reads, vol.device().writes);
        block_on(desk.step_with(&mut sh, &mut vol, &Mono, None));
        most_io = most_io.max(vol.device().reads - r0 + vol.device().writes - w0);
        was_converting |= sh.book.phase == Phase::Converting;
    }
    assert!(was_converting);
    // Each a search of the cache folder (here 120 files beside the books':
    // 24–33 sectors each); in one step they were 59.
    assert!(most_io <= 40, "a step of a conversion's start did {most_io} sector reads and writes");
}

/// Regression: on the device a book sometimes
/// never opened ("The book could not be read.", `books status`
/// `book=closed` or `opening` with its step count frozen until the
/// library was entered again), typically after another book was read and
/// the library shown again. The library screen asks for its rows when it
/// shows; with every row already loaded that step did nothing and said so
/// ("nothing to do"), and the firmware ends its card work at such a step
/// (it waits for the next request): the open asked for in the same
/// breath was never run. A step now goes on to the next work when the
/// rows are loaded already; here, as the firmware runs it, until the
/// first step that does nothing.
#[test]
fn regress_open_after_loaded_rows_never_ran() {
    use hand_books::shelf::Desk;
    let disk = image(false);
    let mut cache = vec![CacheSlot::EMPTY; 8];
    let dev = Counting { disk, reads: 0, writes: 0 };
    let mut vol: Vol<'_> = block_on(Volume::mount(dev, &mut cache, MountOptions::default())).unwrap();
    block_on(vol.create_dir("/Books")).unwrap();
    put(&mut vol, "/Books/a.txt", &tale());
    put(&mut vol, "/Books/b.md", &notes());
    let (mut sh, mut desk) = (Shelf::new(), Desk::new());
    // As the firmware's card task: steps until one does nothing.
    let work = |sh: &mut Shelf, desk: &mut Desk, vol: &mut Vol<'_>| {
        let mut n = 0;
        while block_on(desk.step_with(sh, vol, &Mono, None)) {
            n += 1;
            assert!(n < 100_000);
        }
    };
    sh.request(Req::Library(Scope::BooksFolder));
    sh.request(Req::Params(P));
    sh.request(Req::Rows(0));
    work(&mut sh, &mut desk, &mut vol);
    assert_eq!(sh.lib.count, 2);
    for round in 0..2 {
        // Back in the library (its rows asked for again), then a book.
        sh.request(Req::Rows(0));
        sh.request(Req::Open(round));
        work(&mut sh, &mut desk, &mut vol);
        assert_eq!(sh.book.phase, Phase::Ready, "round {round}");
        assert!(sh.book.window().is_some() && sh.book.page_no.is_some(), "round {round}");
        sh.request(Req::Close);
        work(&mut sh, &mut desk, &mut vol);
    }
}

/// Regression: a list on the device that was drawn between two steps never
/// had all its rows at once, as each request for the missing one threw away
/// those that were there.
#[test]
fn regress_a_list_that_is_drawn_while_it_loads() {
    use hand_books::shelf::Desk;
    let disk = image(true);
    let mut cache = vec![CacheSlot::EMPTY; 8];
    let mut vol: Vol<'_> =
        block_on(Volume::mount(Counting { disk, reads: 0, writes: 0 }, &mut cache, MountOptions::default())).unwrap();
    block_on(vol.create_dir("/Books")).unwrap();
    for i in 0..20 {
        put(&mut vol, &format!("/Books/{i:02}.txt"), b"Text\n");
    }
    let (mut sh, mut desk) = (Shelf::new(), Desk::new());
    sh.request(Req::Library(Scope::BooksFolder));
    let mut n = 0;
    while block_on(desk.step_with(&mut sh, &mut vol, &Mono, None)) {
        n += 1;
        assert!(n < 100_000);
    }
    assert_eq!(sh.lib.count, 20);
    // Down in steps of one and of a page, back up, and to the end.
    for top in [0u16, 1, 2, 9, 5, 4, 13, 0] {
        for step in 0.. {
            let Some(missing) = (top..(top + 7).min(20)).find(|i| sh.lib.row(*i).is_none()) else { break };
            sh.request(Req::Rows(missing));
            block_on(desk.step_with(&mut sh, &mut vol, &Mono, None));
            assert!(step < 12, "the rows from {top} on never come");
        }
        for i in top..top + 7 {
            assert_eq!(sh.lib.row(i).unwrap().title.as_str(), format!("{i:02}"));
        }
    }
}

/// A book opened by its path, as from a list of files: also one outside the
/// library. Position and bookmarks are the ones that it has in the library,
/// whose list then says how much is read.
#[test]
fn a_book_is_opened_by_its_path() {
    for exfat in [false, true] {
        let mut cache = vec![CacheSlot::EMPTY; 8];
        let dev = Counting { disk: image(exfat), reads: 0, writes: 0 };
        let mut vol: Vol<'_> = block_on(Volume::mount(dev, &mut cache, MountOptions::default())).unwrap();
        fill(&mut vol);
        let mut shelf = Books::new();
        shelf.request(Req::Params(P));
        for bad in ["/Books/cover.jpg", "/Books", "", &format!("/{}.txt", "x".repeat(255))] {
            assert!(!shelf.shelf.open_path(bad), "{bad}");
        }
        // Without a library, and one that no library has.
        assert!(shelf.shelf.open_path("/README.TXT"));
        let (reads, ..) = run(&mut shelf, &mut vol, |s| s.book.phase == Phase::Ready && s.book.complete);
        assert!(reads <= 24, "{reads}");
        assert_eq!(shelf.book.title.as_str(), "README");
        assert!(view_lines(&shelf.shelf).0.join(" ").contains("A card."));
        shelf.request(Req::Library(Scope::BooksFolder));
        shelf.request(Req::Close);
        idle(&mut shelf, &mut vol);
        assert_eq!(shelf.lib.count, 4);
        // One of the library, with its letters in another case.
        assert!(shelf.shelf.open_path("/books/TALE.txt"));
        run(&mut shelf, &mut vol, |s| s.book.phase == Phase::Ready && s.book.complete);
        shelf.request(Req::Permille(500));
        idle(&mut shelf, &mut vol);
        let top = shelf.book.top;
        assert!(top.offset > 0);
        shelf.request(Req::Seen(top));
        shelf.request(Req::Close);
        idle(&mut shelf, &mut vol);
        titles(&mut shelf, &mut vol);
        let read = (0..4).filter(|i| shelf.lib.row(*i).unwrap().progress != PROGRESS_NEW).collect::<Vec<_>>();
        assert_eq!(read.len(), 1);
        shelf.request(Req::Open(read[0]));
        run(&mut shelf, &mut vol, |s| s.book.phase == Phase::Ready);
        assert_eq!(shelf.book.top, top);
        // One whose name says nothing, also when the card was away meanwhile.
        put(&mut vol, "/settings.ini", b"light = 35");
        assert!(!shelf.shelf.open_path("/settings.ini") && shelf.shelf.open_as_text("/settings.ini"));
        for _ in 0..2 {
            run(&mut shelf, &mut vol, |s| s.book.phase == Phase::Ready && s.book.complete);
            assert!(view_lines(&shelf.shelf).0.join(" ").contains("light = 35"));
            shelf.card_back();
        }
        // One that is gone fails, and says so.
        assert!(shelf.shelf.open_path("/Books/gone.txt"));
        run(&mut shelf, &mut vol, |s| s.book.phase == Phase::Failed);
        idle(&mut shelf, &mut vol);
        let (dev, done) = block_on(vol.unmount());
        done.unwrap();
        fsck(&dev.disk, exfat);
    }
}

/// Words are found across styles, paragraphs and pieces of the text, from the
/// page on and round to the beginning.
#[test]
fn words_are_found_in_a_book() {
    let mut cache = vec![CacheSlot::EMPTY; 8];
    let dev = Counting { disk: image(false), reads: 0, writes: 0 };
    let mut vol: Vol<'_> = block_on(Volume::mount(dev, &mut cache, MountOptions::default())).unwrap();
    block_on(vol.create_dir("/Books")).unwrap();
    // Some 40 KB, so that places lie anywhere in the pieces.
    let mut book = String::new();
    for i in 0..600 {
        book += &format!("Paragraph {i} is about **Nothing** at all, Émile said.\n\n");
    }
    put(&mut vol, "/Books/long.md", book.as_bytes());
    let mut shelf = Books::new();
    shelf.request(Req::Params(P));
    shelf.request(Req::Library(Scope::BooksFolder));
    idle(&mut shelf, &mut vol);
    assert!(shelf.open_record(0) && !shelf.open_record(1));
    idle(&mut shelf, &mut vol);
    let mut found = |shelf: &mut Books, what: &str| {
        shelf.find(what);
        run(shelf, &mut vol, |s| s.find.state != Found::Looking && !s.book.busy());
        let Found::At(from, to) = shelf.find.state else { return None };
        let (base, w, _) = shelf.book.window().unwrap();
        let (lines, _) = view_lines(shelf);
        Some((words(&w[(from - base) as usize..(to - base) as usize]), lines.join(" ")))
    };
    for i in [0, 7, 77, 301, 599] {
        let what = format!("paragraph {i} is ABOUT nothing");
        let (hit, page) = found(&mut shelf, &what).unwrap();
        assert_eq!(hit.to_lowercase(), what.to_lowercase().replace(' ', ""));
        assert!(page.contains(&format!("{i}")), "{page}");
    }
    // Over the end of a paragraph, and round to the beginning.
    let (hit, _) = found(&mut shelf, "émile said. paragraph 12 ").unwrap();
    assert_eq!(hit, "Émilesaid.Paragraph12");
    // The same again is the next one, and after the last comes the first.
    let mut at = Vec::new();
    for _ in 0..3 {
        _ = found(&mut shelf, "graph 59").unwrap();
        let Found::At(from, _) = shelf.find.state else { panic!() };
        at.push(from);
    }
    assert!(at[0] < at[1] && at[1] < at[2], "59, 590 and 591: {at:?}");
    assert_eq!((found(&mut shelf, "Something"), shelf.find.state), (None, Found::Nowhere));
    assert_eq!((found(&mut shelf, "  "), shelf.find.state), (None, Found::Idle));
}

/// The last one read is on top, also after the card was searched again.
#[test]
fn the_last_book_read_comes_first() {
    let mut cache = vec![CacheSlot::EMPTY; 8];
    let dev = Counting { disk: image(false), reads: 0, writes: 0 };
    let mut vol: Vol<'_> = block_on(Volume::mount(dev, &mut cache, MountOptions::default())).unwrap();
    block_on(vol.create_dir("/Books")).unwrap();
    for name in ["a", "b", "c", "d"] {
        put(&mut vol, &format!("/Books/{name}.txt"), format!("{name} once more. ").repeat(400).as_bytes());
    }
    let mut shelf = Books::new();
    shelf.request(Req::Params(P));
    shelf.request(Req::Recent(true));
    let list = |s: &mut Books, vol: &mut Vol<'_>| {
        s.request(Req::Library(Scope::BooksFolder));
        idle(s, vol);
        titles(s, vol).into_iter().map(|t| t.0).collect::<Vec<_>>().concat()
    };
    assert_eq!(list(&mut shelf, &mut vol), "abcd");
    let read = |s: &mut Books, vol: &mut Vol<'_>, title: &str, permille| {
        let row = row_of(s, title);
        s.request(Req::Open(row));
        idle(s, vol);
        s.request(Req::Permille(permille));
        idle(s, vol);
        let at = view_lines(s).1.first.unwrap();
        s.request(Req::Seen(at));
        s.request(Req::Close);
        idle(s, vol);
    };
    read(&mut shelf, &mut vol, "c", 500);
    // What is shown stays until the list is asked for again.
    assert_eq!(titles(&mut shelf, &mut vol)[0].0, "a");
    assert_eq!(list(&mut shelf, &mut vol), "cabd");
    read(&mut shelf, &mut vol, "b", 300);
    read(&mut shelf, &mut vol, "b", 600);
    assert_eq!(list(&mut shelf, &mut vol), "bcad");
    shelf.request(Req::Recent(false));
    idle(&mut shelf, &mut vol);
    assert_eq!(list(&mut shelf, &mut vol), "abcd");

    let mut again = Books::new();
    again.request(Req::Params(P));
    again.request(Req::Recent(true));
    assert_eq!(list(&mut again, &mut vol), "bcad");
    again.request(Req::Rescan(Scope::BooksFolder));
    assert_eq!(list(&mut again, &mut vol), "bcad");
    let progress: Vec<u16> = (0..4).map(|i| again.lib.row(i).unwrap().progress).collect();
    assert!((550..=600).contains(&progress[0]) && (450..=500).contains(&progress[1]), "{progress:?}");
    assert_eq!(progress[2..], [PROGRESS_NEW; 2]);
}
