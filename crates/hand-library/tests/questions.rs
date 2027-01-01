//! Questions to a library when the card is at fault or the journal damaged.

mod common;

use common::*;
use hand_fs::Locator;
use hand_library::journal::{self, Row};
use hand_library::{Config, Error, FileFormat, Item, ItemKind, Library, List, StrRef, find_song, flags};

fn library(n: usize) -> (MemStore, Library) {
    let mut s = MemStore::new();
    let cfg = Config { serial: 7, now: 300_000, ..Config::default() };
    let l = build(&mut s, &mut random_card(&mut Rng(77), n), cfg);
    (s, l)
}

type Look = Box<dyn Fn(&Library, &mut MemStore) -> Result<String, Error<IoErr>>>;

const KINDS: [ItemKind; 6] =
    [ItemKind::Artist, ItemKind::Album, ItemKind::Genre, ItemKind::GenreArtist, ItemKind::GenreAlbum, ItemKind::Track];

/// Every question the player asks a library.
fn looks(l: &Library, s: &mut MemStore) -> Vec<Look> {
    let mut v: Vec<Look> = Vec::new();
    let mut lists = vec![List::Artists, List::Albums, List::Songs, List::Genres, List::Recent];
    let mut all = lists.clone();
    while let Some(list) = lists.pop() {
        // The first row of each kind is enough.
        let mut row = [Item::default()];
        if l.rows(s, list, 0, &mut row).unwrap() == 1 {
            for sub in [list.open(&row[0]), List::tracks_of(&row[0])].into_iter().flatten() {
                if !all.contains(&sub) {
                    all.push(sub);
                    lists.push(sub);
                }
            }
        }
    }
    for list in all {
        v.push(Box::new(move |l, s| Ok(format!("{:?}", l.len(s, list)?))));
        v.push(Box::new(move |l, s| {
            let mut rows = [Item::default(); 8];
            let n = l.rows(s, list, 1, &mut rows)?;
            Ok(format!("{:?}", &rows[..n]))
        }));
        if list.is_tracks() {
            v.push(Box::new(move |l, s| {
                let mut got = Vec::new();
                let n = l.queue(s, list, 0, 20, |t| {
                    got.push(t);
                    true
                })?;
                Ok(format!("{n} {got:?}"))
            }));
        }
        v.push(Box::new(move |l, s| {
            let mut out = [(0, None); 6];
            let n = l.letter_runs(s, list, 0, &mut out)?;
            Ok(format!("{:?}", &out[..n]))
        }));
    }
    for kind in KINDS {
        v.push(Box::new(move |l, s| Ok(format!("{:?}", l.item(s, kind, 0)?))));
    }
    let t = l.track(s, 4).unwrap();
    let (artist, title) = (text(l, s, t.artist), text(l, s, t.title));
    v.push(Box::new(|l, s| Ok(format!("{:?}", l.track(s, 4)?))));
    v.push(Box::new(move |l, s| Ok(l.text(s, t.title, &mut [0; 128])?.to_string())));
    v.push(Box::new(move |l, s| Ok(format!("{:?}", l.find(s, t.r.locator())?))));
    v.push(Box::new(move |l, s| Ok(format!("{:?}", l.find_near(s, t.r.locator(), Some(3))?))));
    v.push(Box::new(move |l, s| Ok(format!("{:?}", find_song(Some(l), s, &artist, &title)?))));
    v.push(Box::new(|l, s| {
        let mut got = Vec::new();
        l.sample(s, 5, 6, |t| {
            got.push(t);
            true
        })?;
        Ok(format!("{got:?}"))
    }));
    v
}

/// A storage error at any access of a question: it is reported, and never
/// taken for an answer. The same for a file that ends too early.
#[test]
fn a_fault_at_every_access() {
    let (mut s, l) = library(60);
    journal::append(&mut s, &Row::add(Locator { dir: 1, index: 2 }, 3, "Someone", "Else", "")).unwrap();
    let looks = looks(&l, &mut s);
    let mut faults = 0;
    for (i, q) in looks.iter().enumerate() {
        (s.ops, s.fail_at) = (0, None);
        let want = q(&l, &mut s).unwrap();
        for k in 1..=s.ops {
            (s.ops, s.fail_at) = (0, Some(k));
            assert_eq!(q(&l, &mut s), Err(Error::Io(IoErr::Fault)), "question {i}, fault at {k}");
            faults += 1;
        }
        s.fail_at = None;
        assert_eq!(q(&l, &mut s).as_ref(), Ok(&want));
        let mut cut = s.clone();
        cut.files.get_mut(l.file().as_str()).unwrap().truncate(1100);
        let got = q(&l, &mut cut);
        assert!(got == Err(Error::Corrupt) || got == Ok(want), "question {i}: {got:?}");
    }
    assert!(looks.len() > 40 && faults > 150, "{} questions, {faults} faults", looks.len());
}

#[test]
fn rows_that_do_not_exist() {
    let (mut s, l) = library(60);
    let n = l.tracks();
    assert_eq!(l.item(&mut s, ItemKind::Track, n), Err(Error::Corrupt));
    assert_eq!(l.track(&mut s, u32::MAX), Err(Error::Corrupt));
    assert_eq!(l.len(&mut s, List::ArtistAlbums(9999)), Err(Error::Corrupt));
    assert_eq!(l.rows(&mut s, List::Songs, n, &mut [Item::default(); 3]), Ok(0));
    // A reference beyond the texts is no text.
    assert_eq!(l.text(&mut s, StrRef(u32::MAX - 1), &mut [0; 128]), Ok(""));
    assert_eq!(l.text(&mut s, StrRef::NONE, &mut [0; 128]), Ok(""));
    assert_eq!(l.find(&mut s, Locator { dir: u32::MAX, index: 0 }), Ok(None));
    // Only signs and spaces are no title.
    assert_eq!(find_song(Some(&l), &mut s, "Someone", " ! "), Ok(None));
}

/// `verify` sees one changed byte anywhere, and a file cut short.
#[test]
fn verify_finds_damage() {
    let (mut s, l) = library(40);
    let name = l.file().as_str().to_string();
    let mut buf = [0; 900];
    assert_eq!(l.verify(&mut s, &mut buf), Ok(true));
    assert_eq!(l.verify(&mut s, &mut []), Ok(false));
    let len = s.files[&name].len();
    for at in (0..64).chain((512..len).step_by(41)) {
        s.files.get_mut(&name).unwrap()[at] ^= 0x10;
        assert_eq!(l.verify(&mut s, &mut buf), Ok(false), "byte {at}");
        s.files.get_mut(&name).unwrap()[at] ^= 0x10;
    }
    assert_eq!(l.verify(&mut s, &mut buf), Ok(true));
    for cut in [len - 1, len / 2, 600, 100, 0] {
        let mut c = s.clone();
        c.files.get_mut(&name).unwrap().truncate(cut);
        assert_eq!(l.verify(&mut c, &mut buf), Ok(false), "{cut} bytes left");
        assert_eq!(Library::open(&mut c), Ok(None), "{cut} bytes left");
    }
}

/// A song recorded and deleted four times since the last
/// scan was not found when it was recorded again: it would be there twice.
#[test]
fn a_song_recorded_a_fifth_time_is_found() {
    let mut s = MemStore::new();
    let find = |s: &mut MemStore| find_song(None, s, "Artist", "Song").unwrap().map(|f| f.loc.index);
    for i in 0..9 {
        let loc = Locator { dir: 5, index: i * 4 };
        journal::append(&mut s, &Row::add(loc, i, "Artist", "Song", "Tape")).unwrap();
        assert_eq!(find(&mut s), Some(i * 4), "recording {i}");
        journal::append(&mut s, &Row::remove(loc, i)).unwrap();
        assert_eq!(find(&mut s), None);
    }
    // More copies than are kept: the complete one goes first.
    for i in 0..6 {
        let flags = if i == 2 { 0 } else { flags::PARTIAL };
        let row = Row { flags, ..Row::add(Locator { dir: 6, index: i }, i, "Artist", "Song", "") };
        journal::append(&mut s, &row).unwrap();
    }
    assert_eq!(find(&mut s), Some(2));
}

/// The journal cut at every byte, and every byte of it damaged: the rows
/// before that place count.
#[test]
fn damaged_journal() {
    let mut s = MemStore::new();
    let long = "ä".repeat(100);
    let mut ends = Vec::new();
    for (i, t) in ["One", &long, "Three"].iter().enumerate() {
        journal::append(&mut s, &Row::add(Locator { dir: 1, index: i as u32 }, 0, "A", t, "B")).unwrap();
        ends.push(s.files["library.add"].len());
    }
    let whole = s.files["library.add"].clone();
    let rows = |s: &mut MemStore| {
        let mut v = Vec::new();
        journal::for_each(s, |r, [a, t, b]| {
            v.push((r.loc.index, a.to_string(), t.to_string(), b.to_string()));
            true
        })
        .unwrap();
        v
    };
    let want = rows(&mut s);
    // Names are cut at 127 bytes, between characters.
    assert_eq!((want.len(), want[1].2.len()), (3, 126));
    for cut in 0..whole.len() {
        s.files.insert("library.add".into(), whole[..cut].to_vec());
        let n = ends.iter().filter(|&&e| e <= cut).count();
        assert_eq!(rows(&mut s), want[..n], "cut at {cut}");
    }
    for at in 0..whole.len() {
        for v in [0, 1, 0x7F, 0xFF] {
            let mut d = whole.clone();
            d[at] = v;
            s.files.insert("library.add".into(), d);
            let n = ends.iter().filter(|&&e| e <= at).count();
            assert!(rows(&mut s).starts_with(&want[..n]), "byte {at} = {v}");
        }
    }
    s.files.insert("library.add".into(), whole);
    let mut k = 0;
    journal::for_each(&mut s, |_, _| {
        k += 1;
        k < 2
    })
    .unwrap();
    assert_eq!(k, 2, "the walk stops when it is told to");
}

/// Formats by extension; their codes are on the card and stay.
#[test]
fn formats() {
    let groups: [(u8, &[&str]); 14] = [
        (0, &["x", ""]),
        (1, &["mp3", "MP3"]),
        (2, &["mp2"]),
        (3, &["flac"]),
        (4, &["wav"]),
        (5, &["aif", "aiff", "aifc"]),
        (6, &["ogg", "oga"]),
        (7, &["opus"]),
        (8, &["m4a", "mp4", "aac", "alac"]),
        (9, &["wv"]),
        (10, &["ape"]),
        (11, &["wma"]),
        (12, &["au", "snd"]),
        (13, &["spx"]),
    ];
    for (code, exts) in groups {
        for ext in exts {
            let f = FileFormat::of(&format!("A.song.{ext}"));
            assert_eq!((f as u8, FileFormat::from_code(code)), (code, f), "{ext}");
            let tags = matches!(code, 1..=7 | 9 | 10);
            assert_eq!(f.tag_format().is_some(), tags, "{ext}");
        }
    }
    assert_eq!(FileFormat::of("mp3"), FileFormat::Other);
    assert_eq!(FileFormat::from_code(200), FileFormat::Other);
}
