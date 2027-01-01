//! Files and books on a card, through the screens.

use hand_apps::Id;
use hand_apps::services::*;
use hand_audio::flac::FlacDecoder;
use hand_audio::wav::WavDecoder;
use hand_audio::{ContainerInfo, Decoder, PcmBlock, SliceSource, Step};
use hand_fs::FsKind;
use hand_fs::host::{SparseDisk, blank, block_on};
use hand_fs::{CacheSlot, MountOptions, OpenMode, Volume};
use hand_sim::card::{Card, bitmap, put};
use hand_sim::machine::{Disk, Machine, Real, Sim, start};
use hand_sim::script;
use hand_ui::Key;

fn boot(card: Card) -> Sim<Real> {
    boot_on(&Disk::new(), card)
}

fn boot_on(disk: &Disk, card: Card) -> Sim<Real> {
    let mut all = start(disk.clone(), Vec::new()).unwrap();
    all.1.insert(&mut all.0, Some(card)).unwrap();
    let mut s = Sim::new(all);
    s.started();
    s
}

fn play(s: &mut Sim<Real>, script: &str) {
    script::run(s, script, 1).unwrap();
}

fn names(s: &Sim<Real>) -> Vec<String> {
    (0..).map_while(|i| s.stage.sys.file(i)).map(|f| f.name.as_str().into()).collect()
}

/// Reads the page as the screen gets it.
fn page(s: &Sim<Real>) -> String {
    (0..).map_while(|i| s.stage.sys.book_line(i)).map(|l| l.text.as_str().to_string() + "|").collect()
}

fn read(card: Card, path: &str) -> Option<Vec<u8>> {
    let mut cache = vec![CacheSlot::EMPTY; 8];
    block_on(async {
        let mut v = Volume::mount(card, &mut cache, MountOptions::default()).await.unwrap();
        let mut f = v.open(path, OpenMode::Read).await.ok()?;
        let mut bytes = vec![0; f.size() as usize];
        v.read_exact_or_eof(&mut f, &mut bytes).await.unwrap();
        Some(bytes)
    })
}

/// Takes the card out, as it is.
fn eject(s: &mut Sim<Real>) -> Card {
    let card = s.helpers.eject(&mut s.stage.sys).unwrap();
    assert_eq!((s.stage.sys.folder_state(), s.stage.sys.files()), (FolderState::NoCard, 0));
    card
}

fn cards() -> [SparseDisk; 2] {
    [blank(FsKind::ExFat, 8, 64 << 11), blank(FsKind::Fat32, 1, 64 << 11)]
}

#[test]
fn folders_are_walked_and_files_deleted_and_restored() {
    for disk in cards() {
        let mut card = Card::Memory(disk);
        let long = format!("/Ärger/{}.txt", "länger ".repeat(20).trim());
        for path in ["/b10.txt", "/B9.txt", "/Zoo/x.bin", "/Ärger/Ünder/deep.txt", &long, "/.hidden", "/a.png"] {
            put(&mut card, path, path.as_bytes()).unwrap();
        }
        let mut s = boot(card);
        play(&mut s, "open files; wait 300");
        assert_eq!(names(&s), ["Zoo", "Ärger", "a.png", "B9.txt", "b10.txt"]);
        let f = s.stage.sys.file(3).unwrap();
        assert_eq!((f.bytes, f.folder), (7, false));
        // Down two folders and up again: the folder that one comes from is
        // the chosen row, so Enter leads back into it.
        play(&mut s, "key down; key enter; wait 200");
        assert_eq!(s.stage.sys.folder(), "Ärger");
        assert_eq!(names(&s)[0], "Ünder");
        assert!(names(&s)[1].starts_with("länger länger"));
        play(&mut s, "key enter; wait 200");
        assert_eq!((s.stage.sys.folder().as_str(), names(&s)), ("Ärger/Ünder", vec!["deep.txt".into()]));
        play(&mut s, "key back; wait 200; key back; wait 200; key enter; wait 200");
        assert_eq!(s.stage.sys.folder(), "Ärger");
        // The one with the long name goes to the trash and comes back.
        play(&mut s, "key down");
        s.stage.keys(&[Key::Command('T')]);
        s.wait(200);
        assert_eq!(names(&s), ["Ünder"]);
        s.stage.keys(&[Key::Command('Z')]);
        s.wait(200);
        assert_eq!(names(&s).len(), 2);
        // Two are deleted: Undo is for the last one, and the other one is in the
        // trash.
        play(&mut s, "key back; wait 200");
        for left in [4, 3] {
            play(&mut s, "key down; key down; key down; key down; key down");
            s.stage.keys(&[Key::Command('T')]);
            s.wait(200);
            assert_eq!(names(&s).len(), left);
        }
        s.stage.keys(&[Key::Command('Z')]);
        s.wait(200);
        assert_eq!(names(&s), ["Zoo", "Ärger", "a.png", "B9.txt"]);
        s.stage.keys(&[Key::Command('T')]);
        s.wait(200);
        let card = eject(&mut s);
        // Taken out and put in again: both are still in it.
        let mut s = boot(card);
        play(&mut s, "wait 300; open trash; wait 100; tap 30 303; wait 300");
        assert_eq!(s.stage.sys.thrown(), 1);
        play(&mut s, "open files; wait 300");
        assert_eq!(names(&s).len(), 4);
        let mut s = boot(Card::empty());
        play(&mut s, "open files; wait 300");
        assert_eq!((s.stage.sys.folder_state(), s.stage.sys.files()), (FolderState::Ready, 0));
    }
}

#[test]
fn a_large_folder_says_that_it_shows_only_a_part() {
    let mut card = Card::empty();
    {
        let mut cache = vec![CacheSlot::EMPTY; 8];
        block_on(async {
            let mut v = Volume::mount(&mut card, &mut cache, MountOptions::default()).await.unwrap();
            for i in 0..900 {
                let f = v.open(&format!("/n{i}"), OpenMode::CreateNew).await.unwrap();
                v.close(f).await.unwrap();
            }
            v.unmount().await.1.unwrap();
        });
    }
    let mut s = boot(card);
    play(&mut s, "open files; wait 6000");
    assert_eq!((s.stage.sys.files(), s.stage.sys.more_files()), (hand_system::folder::ROWS, true));
    assert_eq!(names(&s)[10], "n10");
    let space = s.stage.sys.card_space();
    assert_eq!(space, None);
    s.wait(200);
    let space = s.stage.sys.card_space().unwrap();
    assert!(space.free < space.all && space.free > 60_000, "{space:?}");
}

/// Who turns a page with a finger hears the new one, and nothing of the old.
#[test]
fn a_page_of_a_book_is_read_when_it_is_turned() {
    let text = (0..900).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" ");
    let mut card = Card::Memory(blank(FsKind::Fat32, 1, 64 << 11));
    put(&mut card, "/Books/numbers.txt", text.as_bytes()).unwrap();
    let mut s = boot_on(&Disk::new(), card);
    play(&mut s, "open books; wait 3000; key enter; wait 5000");
    let mut n = Box::new(hand_apps::Narrator::new());
    let mut hear = |s: &mut Sim<Real>| {
        let now = s.stage.now;
        let mut frame = [0; hand_ui::WORDS];
        let mut panel = hand_ui::Panel(&mut frame);
        s.stage.shell.draw(&mut s.stage.sys, &mut n.listen(&mut panel, now), now);
        n.say(now + 1000, &hand_apps::strings::EN).unwrap_or("").replace('\n', " ")
    };
    let words =
        |said: &str| said.split_whitespace().filter_map(|w| w.strip_prefix('w')?.parse().ok()).collect::<Vec<u32>>();
    let first = words(&hear(&mut s));
    play(&mut s, "tap 200 200; wait 500");
    let second = words(&hear(&mut s));
    assert!(first.len() > 50 && second.len() > 50, "{first:?} {second:?}");
    assert_eq!(first.last().unwrap() + 1, second[0]);
    assert_eq!(hear(&mut s), "");
}

/// A long book in several formats: found, opened, read to the end and back
/// with nothing lost or twice, left and found again where it was, also after
/// a restart.
#[test]
fn a_book_is_read_to_the_end_and_back() {
    let words: Vec<String> = (0..6000).map(|i| format!("w{i}")).collect();
    let mut text = String::from("# Numbers\n\n");
    for (i, part) in words.chunks(50).enumerate() {
        if i % 20 == 0 {
            text += &format!("## Part {}\n\n", i / 20 + 1);
        }
        text += &format!("{}\n\n", part.join(" ").replace(" w1 ", " **w1** "));
    }
    for disk in cards() {
        let mut card = Card::Memory(disk);
        put(&mut card, "/Books/numbers.md", text.as_bytes()).unwrap();
        put(&mut card, "/Books/a/short.txt", b"Only one page.\n").unwrap();
        let store = Disk::new();
        let mut s = boot_on(&store, card);
        play(&mut s, "open books; wait 3000");
        assert_eq!((s.stage.sys.book_list(), s.stage.sys.books()), (Listing::Ready, 2));
        let b = s.stage.sys.book(0).unwrap();
        assert_eq!((b.title.as_str(), b.read), ("Numbers", None));
        play(&mut s, "key enter; wait 20000");
        assert_eq!((s.stage.shell.screen(), s.stage.sys.book_state()), (Id::Page, BookState::Ready));
        let all = s.stage.sys.book_place().pages;
        let mut pages = vec![page(&s)];
        while s.stage.sys.turn(1) {
            s.wait(100);
            pages.push(page(&s));
            assert_eq!(s.stage.sys.book_place().page, pages.len() as u32);
        }
        assert_eq!(pages.len() as u32, all);
        let seen = pages.join("").replace('|', " ");
        let seen: Vec<&str> = seen.split_whitespace().filter(|w| w.starts_with('w')).collect();
        assert_eq!(seen, words);
        for want in pages.iter().rev().skip(1) {
            assert!(s.stage.sys.turn(-1));
            s.wait(100);
            assert_eq!(&page(&s), want);
        }
        assert!(!s.stage.sys.turn(-1));
        // Chapter four, and a bookmark one page on.
        s.stage.keys(&[Key::Command('C')]);
        s.wait(200);
        assert_eq!(s.stage.shell.screen(), Id::Contents);
        assert_eq!(s.stage.sys.chapter(4).unwrap(), ("Part 4".into(), 1));
        play(&mut s, "key down; key down; key down; key down; key enter; wait 500");
        assert!(page(&s).contains("Part 4"), "{}", page(&s));
        play(&mut s, "key right; wait 200");
        let here = page(&s);
        s.stage.keys(&[Key::Command('M')]);
        play(&mut s, "key right; key right; wait 200; open books; wait 500");
        let read = s.stage.sys.book(0).unwrap().read.unwrap();
        assert!((50..60).contains(&read), "{read}");
        s.wait(3000);
        let card = eject(&mut s);
        let mut s = boot_on(&store, card);
        play(&mut s, "open books; wait 1000; key enter; wait 1000");
        assert_ne!(page(&s), here);
        s.stage.keys(&[Key::Command('B')]);
        s.wait(100);
        s.stage.keys(&[Key::Enter]);
        s.wait(300);
        assert_eq!(page(&s), here);
        // No line is wider than the page.
        for l in (0..).map_while(|i| s.stage.sys.book_line(i)) {
            let font = hand_ui::font::LITERATA.of(l.bold, false);
            assert!(l.x >= 12 && i32::from(l.x) + font.width(l.text.trim_end()) <= 229, "{l:?}");
        }
        // Large text: the page begins with the same word, and has fewer.
        let count = |page: &str| page.replace('|', " ").split_whitespace().count();
        s.stage.sys.set_pref(Pref::RowSize, 1);
        s.wait(300);
        let large = page(&s);
        assert_eq!(large.split(' ').next(), here.split(' ').next());
        assert!(count(&large) < count(&here), "{large} {here}");
        for l in (0..).map_while(|i| s.stage.sys.book_line(i)) {
            let font = hand_ui::font::LITERATA.of(l.bold, true);
            assert!(l.x >= 12 && i32::from(l.x) + font.width(l.text.trim_end()) <= 229, "{l:?}");
        }
        // It is still so after a restart, and the bookmark is where it was.
        s.wait(3000);
        let card = eject(&mut s);
        let mut s = boot_on(&store, card);
        play(&mut s, "open books; wait 1000; key enter; wait 1000");
        s.stage.keys(&[Key::Command('B')]);
        s.wait(100);
        s.stage.keys(&[Key::Enter]);
        s.wait(300);
        assert_eq!(page(&s), large);
        s.stage.sys.set_pref(Pref::RowSize, 0);
        s.wait(300);
        assert_eq!(page(&s), here);
    }
}

/// An update writes the flash where the letters of books lie. Whoever
/// reads then goes on in the letters of the interface, at the same place, and
/// afterwards as before.
#[test]
fn a_book_stays_open_while_its_letters_are_gone() {
    use hand_system::pieces::Pieces;
    let mut card = Card::empty();
    let text: String = (0..3000).map(|i| format!("w{i}{}", if i % 50 == 49 { "\n\n" } else { " " })).collect();
    put(&mut card, "/Books/numbers.txt", text.as_bytes()).unwrap();
    let mut s = boot_on(&Disk::new(), card);
    play(&mut s, "open books; wait 3000; key enter; wait 20000; key right; key right; wait 300");
    let here = page(&s);
    let word = |page: &str| page.split([' ', '|']).next().unwrap().to_owned();
    let narrow = |s: &Sim<Real>, faces: &hand_ui::font::Faces| {
        let all: Vec<_> = (0..).map_while(|i| s.stage.sys.book_line(i)).collect();
        assert!(all.len() > 5);
        all.iter().all(|l| i32::from(l.x) + faces.of(l.bold, false).width(l.text.trim_end()) <= 229)
    };
    s.stage.sys.set_pieces(&Pieces::NONE);
    s.wait(3000);
    let plain = page(&s);
    assert_eq!((s.stage.sys.book_state(), word(&plain)), (BookState::Ready, word(&here)));
    assert!(plain != here && narrow(&s, &hand_ui::font::PLAIN), "{plain}");
    // It can be read, to its end.
    while s.stage.sys.turn(1) {
        s.wait(100);
        assert!(narrow(&s, &hand_ui::font::PLAIN));
    }
    assert!(page(&s).contains("w2999"));
    let end = word(&page(&s));
    s.stage.sys.set_pieces(&Pieces::built_in());
    s.wait(3000);
    assert!(word(&page(&s)) == end && narrow(&s, &hand_ui::font::LITERATA));
}

#[test]
fn books_are_found_on_the_whole_card_if_wanted() {
    let mut card = Card::empty();
    put(&mut card, "/Books/One.txt", b"One.\n").unwrap();
    put(&mut card, "/Else/Two.txt", b"Two.\n").unwrap();
    let store = Disk::new();
    let mut s = boot_on(&store, card);
    play(&mut s, "open books; wait 1000");
    assert_eq!(s.stage.sys.books(), 1);
    s.stage.keys(&[Key::Command('W')]);
    s.wait(1000);
    assert_eq!(s.stage.sys.books(), 2);
    s.wait(3000);
    let card = eject(&mut s);
    let mut s = boot_on(&store, card);
    play(&mut s, "open books; wait 1000");
    assert_eq!(s.stage.sys.books(), 2);
    // One is deleted: the list follows.
    play(&mut s, "open files; wait 200; key enter; wait 200");
    s.stage.keys(&[Key::Command('T')]);
    s.wait(1000);
    play(&mut s, "open books; wait 1000");
    assert_eq!(s.stage.sys.books(), 1);
}

/// A book is opened where it lies, also outside the folder for books; the list
/// of books knows how far it was read.
#[test]
fn a_book_opens_from_the_files() {
    let mut card = Card::empty();
    let text = |w: &str| (0..3000).map(|i| format!("{w}{i} ")).collect::<String>();
    put(&mut card, "/Books/One.txt", text("a").as_bytes()).unwrap();
    let long = format!("/Else/{}.txt", "Two ".repeat(30));
    put(&mut card, &long, text("b").as_bytes()).unwrap();
    let mut s = boot(card);
    play(&mut s, "open files; wait 300; key down; key enter; wait 300");
    assert!(names(&s)[0].ends_with("….txt"));
    play(&mut s, "key enter; wait 3000");
    assert_eq!((s.stage.shell.screen(), s.stage.sys.book_state()), (Id::Page, BookState::Ready));
    assert!(page(&s).starts_with("b0 ") && s.stage.sys.book_title().starts_with("Two Two"), "{}", page(&s));
    play(&mut s, "key right; key right; wait 300");
    let here = page(&s);
    // Away and back again.
    play(&mut s, "key home; wait 500; open files; wait 300; key enter; wait 2000");
    assert_eq!(page(&s), here);
    play(&mut s, "key back; wait 300; key back; wait 300; key up; key enter; wait 300; key enter; wait 3000");
    assert!(page(&s).starts_with("a0 "), "{}", page(&s));
    play(&mut s, "open books; wait 1000; open files; wait 300; key enter; wait 1000; key right; key right; wait 300");
    let here = page(&s);
    play(&mut s, "open books; wait 1000");
    assert_eq!(s.stage.sys.books(), 1);
    assert!(s.stage.sys.book(0).unwrap().read.is_some());
    play(&mut s, "key enter; wait 1000");
    assert_eq!(page(&s), here);
}

/// A large file is copied while its owner does something else, and is whole.
#[test]
fn a_copy_goes_on_in_other_apps() {
    let mut card = Card::empty();
    let big: Vec<u8> = (0..6 << 20).map(|i: u32| (i / 7) as u8).collect();
    put(&mut card, "/A/big.bin", &big).unwrap();
    put(&mut card, "/B/small.txt", b"small").unwrap();
    let mut s = boot(card);
    play(&mut s, "open files; wait 300; key enter; wait 300");
    s.stage.keys(&[Key::Command('C')]);
    play(&mut s, "key back; wait 300; key down; key enter; wait 300");
    s.stage.keys(&[Key::Command('V')]);
    s.wait(20);
    assert!(s.stage.sys.carried().is_some_and(|c| c.done.is_some()));
    assert_eq!(names(&s), ["small.txt"], "a half file is not shown");
    play(&mut s, "open calendar; wait 30000; open files; wait 500");
    assert_eq!((s.stage.sys.carried(), names(&s)), (None, vec!["big.bin".into(), "small.txt".into()]));
    let card = eject(&mut s);
    assert!(read(card, "/B/big.bin").unwrap() == big);
}

/// Switched off in the middle of a page and of a recording, both are there
/// at the next start.
#[test]
fn switching_off_loses_nothing() {
    let (store, mut card) = (Disk::new(), Card::empty());
    let text: String = (0..3000).map(|i| format!("w{i} ")).collect();
    put(&mut card, "/Books/n.txt", text.as_bytes()).unwrap();
    let mut s = boot_on(&store, card);
    play(&mut s, "open books; wait 1000; key enter; wait 2000; key right; wait 100; key right; wait 100");
    let here = page(&s);
    s.stage.sys.record();
    s.wait(3000);
    assert_eq!(page(&s), here);
    let card = eject(&mut s);
    s.switch_off().unwrap();
    let mut s = boot_on(&store, card);
    play(&mut s, "open recorder; wait 200");
    assert!((2..5).contains(&s.stage.sys.take(0).unwrap().seconds));
    play(&mut s, "open books; wait 500; key enter; wait 1000");
    assert_eq!(page(&s), here);
}

/// A card full of random damage never stops the device.
#[test]
fn a_damaged_card_harms_nothing() {
    let mut seed = 5u64;
    let mut random = move |n: u32| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) as u32 % n
    };
    for round in 0..30 {
        let Card::Memory(mut disk) = Card::sample() else { unreachable!() };
        for _ in 0..=round % 12 {
            // The head of the card, where all that matters is.
            let lba = random(700);
            let mut sector = disk.sector(lba);
            for _ in 0..=random(20) {
                sector[random(512) as usize] = random(256) as u8;
            }
            disk.set_sector(lba, &sector);
        }
        let mut all = start(Disk::new(), Vec::new()).unwrap();
        if all.1.insert(&mut all.0, Some(Card::Memory(disk))).is_err() {
            continue;
        }
        let mut s = Sim::new(all);
        s.started();
        play(&mut s, "open files; wait 300; key enter; wait 300; key back; wait 300; key down; key enter; wait 200");
        s.stage.sys.trash_file(1);
        play(&mut s, "wait 300; open books; wait 1500; key enter; wait 2000; key right; wait 300");
        play(&mut s, "open pictures; wait 500; key enter; wait 300; key right; wait 300; open launcher; wait 1000");
    }
}

/// Writes zeros over what a file holds.
fn wipe(disk: &mut SparseDisk, path: &str) {
    let mut runs = Vec::new();
    let mut cache = vec![CacheSlot::EMPTY; 8];
    block_on(async {
        let mut v = Volume::mount(&mut *disk, &mut cache, MountOptions::default()).await.unwrap();
        let f = v.open(path, OpenMode::Read).await.unwrap();
        let mut at = v.extents(&f);
        while let Some(e) = v.next_extent(&mut at).await.unwrap() {
            runs.push(e);
        }
    });
    for lba in runs.iter().flat_map(|e| e.lba..e.lba + e.sectors) {
        disk.set_sector(lba, &[0; 512]);
    }
}

/// Whether the small picture is mostly black around a place.
fn dark(s: &Sim<Real>, i: usize, x: i32, y: i32) -> bool {
    let black = |v: i32| {
        let row = s.stage.sys.thumb_row(i, v);
        (x - 5..x + 5).filter(|u| row[*u as usize / 32] >> (31 - u % 32) & 1 != 0).count()
    };
    (y - 5..y + 5).map(black).sum::<usize>() > 50
}

/// The same in the large picture.
fn large_dark(s: &Sim<Real>, i: usize, x: i32, y: i32) -> bool {
    let row = s.stage.sys.picture_row(i, Look::WHOLE, y);
    (x - 8..x + 8).filter(|u| row[*u as usize / 32] >> (31 - u % 32) & 1 != 0).count() > 8
}

fn picture_names(s: &Sim<Real>) -> Vec<String> {
    (0..).map_while(|i| s.stage.sys.picture(i)).map(|p| p.name.as_str().into()).collect()
}

#[test]
fn pictures_are_listed_shown_deleted_and_restored() {
    for disk in cards() {
        // Black at the left; black at the bottom.
        let left = bitmap(300, 200, |x, _| if x < 150 { 0 } else { 255 });
        let bottom = bitmap(100, 400, |_, y| if y >= 200 { 0 } else { 255 });
        let mut card = Card::Memory(disk);
        {
            let mut cache = vec![CacheSlot::EMPTY; 8];
            block_on(async {
                let mut v = Volume::mount(&mut card, &mut cache, MountOptions::default()).await.unwrap();
                for d in ["/DCIM", "/DCIM/100", "/Pictures", "/Pictures/.thumbs", "/Else"] {
                    v.create_dir(d).await.unwrap();
                }
                let files: [(&str, &[u8]); 7] = [
                    ("/DCIM/100/old.bmp", &left),
                    ("/Pictures/new.BMP", &bottom),
                    ("/Pictures/.thumbs/no.bmp", &left),
                    ("/Pictures/no.txt", b"BM"),
                    ("/Pictures/bad.png", b"not a picture"),
                    ("/Else/a.bmp", &bottom),
                    ("/Else/b.bmp", &left),
                ];
                for (i, (path, bytes)) in files.iter().enumerate() {
                    v.set_time(hand_fs::DateTime { year: 2020 + i as u16, ..hand_fs::DateTime::DEFAULT });
                    let mut f = v.open(path, OpenMode::CreateNew).await.unwrap();
                    v.write(&mut f, bytes).await.unwrap();
                    v.close(f).await.unwrap();
                }
                v.unmount().await.1.unwrap();
            });
        }
        let mut s = boot(card);
        play(&mut s, "open pictures; wait 500");
        assert_eq!(picture_names(&s), ["bad.png", "new.BMP", "old.bmp"]);
        assert_eq!(DateTime::at(s.stage.sys.picture(2).unwrap().at).year, 2020);
        s.wait(500);
        assert!(!dark(&s, 1, 37, 20) && dark(&s, 1, 37, 55));
        assert!(dark(&s, 2, 18, 37) && !dark(&s, 2, 55, 37));
        // One that is no picture at all has a cross and says so.
        assert_ne!(s.stage.sys.thumb_row(0, 30)[0] & 1 << 1, 0);
        play(&mut s, "key enter; wait 300");
        assert_eq!(s.stage.sys.picture_shown(0), Some(false));
        // 100 x 400 becomes 59 x 236 in the middle, on white.
        play(&mut s, "key right; wait 300");
        assert_eq!(s.stage.sys.picture_shown(1), Some(true));
        assert!(!large_dark(&s, 1, 120, 60) && large_dark(&s, 1, 120, 180) && !large_dark(&s, 1, 40, 180));
        play(&mut s, "key back; wait 200");
        // Deleted, brought back, and deleted for good.
        play(&mut s, "key right; tap 82 303; wait 300");
        assert_eq!(picture_names(&s), ["bad.png", "old.bmp"]);
        s.stage.keys(&[Key::Command('Z')]);
        s.wait(500);
        assert_eq!(picture_names(&s), ["bad.png", "new.BMP", "old.bmp"]);
        s.stage.keys(&[Key::Command('T')]);
        s.wait(300);
        // Files leads to a picture that is not in one of the usual folders.
        play(&mut s, "open files; wait 300; key down; key enter; wait 300");
        assert_eq!(names(&s), ["a.bmp", "b.bmp"]);
        play(&mut s, "key down; key enter; wait 500");
        assert_eq!(s.stage.shell.screen(), Id::Picture);
        assert_eq!(picture_names(&s), ["b.bmp", "a.bmp"]);
        assert!(large_dark(&s, 0, 60, 118) && !large_dark(&s, 0, 180, 118));
        play(&mut s, "open pictures; wait 500");
        assert_eq!(picture_names(&s), ["bad.png", "old.bmp"]);
        // The small pictures are kept on the card: with the file's contents
        // gone, but its entry as it was, the picture is still there.
        let before: Vec<_> = (0..THUMB).map(|y| s.stage.sys.thumb_row(1, y)).collect();
        let card = eject(&mut s);
        let Card::Memory(mut disk) = card else { unreachable!() };
        wipe(&mut disk, "/DCIM/100/old.bmp");
        let mut s = boot(Card::Memory(disk));
        play(&mut s, "open pictures; wait 800");
        assert_eq!((0..THUMB).map(|y| s.stage.sys.thumb_row(1, y)).collect::<Vec<_>>(), before);
    }
}

/// Reads a recording with the player's decoders: seconds, and how loud each
/// tenth of a second is.
fn listen<'a, D: Decoder<'a>>(file: &[u8], arena: &'a mut Vec<u8>) -> (f64, Vec<f64>) {
    let mut src = SliceSource::new(file);
    let hint = ContainerInfo::default();
    arena.resize(D::inspect(&src, &hint).unwrap().arena, 0);
    let (mut d, info) = D::open(&mut src, arena, &hint).unwrap();
    let mut sound: Vec<f64> = Vec::new();
    loop {
        match d.decode(&mut src).unwrap() {
            Step::Pcm(PcmBlock::I16(s)) => sound.extend(s.iter().map(|x| f64::from(*x))),
            Step::Pcm(PcmBlock::I32(s)) => sound.extend(s.iter().map(|x| f64::from(*x >> 16))),
            Step::NeedData(_) => panic!("the file is cut off"),
            Step::EndOfStream => break,
        }
    }
    let loud = |c: &[f64]| (c.iter().map(|s| s * s).sum::<f64>() / c.len() as f64).sqrt();
    (sound.len() as f64 / f64::from(info.rate), sound.chunks(info.rate as usize / 10).map(loud).collect())
}

#[test]
fn sound_is_recorded_marked_and_listed() {
    for (choice, disk) in [(1, blank(FsKind::Fat32, 1, 64 << 11)), (0, blank(FsKind::ExFat, 8, 64 << 11))] {
        let mut s = boot(Card::Memory(disk));
        s.stage.sys.set_pref(Pref::Recordings, choice);
        play(&mut s, "open recorder; wait 200");
        assert_eq!(s.stage.sys.takes(), 0);
        play(&mut s, "tap 40 303; wait 12000");
        let r = s.stage.sys.recording().unwrap();
        assert!((11..=12).contains(&r.seconds) && !r.paused, "{r:?}");
        // The meter follows the one who talks with pauses.
        assert!(r.levels[LEVELS - 20..].iter().any(|l| *l > 35) && r.levels[LEVELS - 20..].iter().any(|l| *l < 15));
        play(&mut s, "press space; wait 3000; press space; wait 100");
        assert_eq!(s.stage.sys.recording().unwrap().marks, 2);
        assert_eq!(s.stage.sys.mark(1).unwrap().0, s.stage.sys.mark(0).unwrap().0 + 3);
        // A pause of ten seconds is not in the file.
        s.stage.sys.pause_recording(true);
        s.wait(10_000);
        assert!(s.stage.sys.recording().unwrap().paused);
        s.stage.sys.pause_recording(false);
        s.wait(5000);
        let shown = s.stage.sys.recording().unwrap().seconds;
        assert!((20..23).contains(&shown), "{shown}");
        play(&mut s, "tap 40 303; wait 500");
        assert_eq!(s.stage.sys.recording(), None);
        assert_eq!(s.stage.sys.takes(), 1);
        let t = s.stage.sys.take(0).unwrap();
        assert_eq!((t.name.as_str(), t.marks), ("Recording 10:41", 2));
        assert!((shown..=shown + 1).contains(&t.seconds), "{t:?}");
        // One that runs while the card is taken out is closed first.
        play(&mut s, "wait 2000; tap 40 303; wait 4000");
        assert!(s.stage.sys.recording().is_some());
        // The folder that it is written into stays where it is.
        play(&mut s, "open files; wait 300");
        let own = names(&s).iter().position(|n| n == "Recordings").unwrap();
        assert_eq!(s.stage.sys.trash_file(own), None);
        let mut s = boot(eject(&mut s));
        play(&mut s, "open recorder; wait 200");
        assert_eq!(s.stage.sys.takes(), 2);
        // Deleted, back, deleted for good.
        let id = s.stage.sys.trash_take(0).unwrap();
        s.wait(200);
        assert_eq!(s.stage.sys.takes(), 1);
        assert!(s.stage.sys.bring_back(Waste::Recording, id));
        s.wait(200);
        assert_eq!(s.stage.sys.takes(), 2);
        s.stage.sys.trash_take(0);
        play(&mut s, "wait 200; open files; wait 200; key down; key enter; wait 200");
        s.stage.sys.enter_folder(0);
        s.wait(200);
        let files = names(&s);
        assert_eq!(files.len(), 2, "{files:?}");
        let kind = if choice == 1 { "flac" } else { "wav" };
        assert!(files[0].ends_with(kind) != files[1].ends_with(kind), "{files:?}");
        let sound = files.iter().find(|f| f.ends_with(kind)).unwrap();
        let bytes = read(eject(&mut s), &format!("/Recordings/{sound}")).unwrap();
        let mut arena = Vec::new();
        let (seconds, loud) = match choice {
            1 => listen::<FlacDecoder<'_>>(&bytes, &mut arena),
            _ => listen::<WavDecoder<'_>>(&bytes, &mut arena),
        };
        assert!((seconds - f64::from(shown) - 0.5).abs() < 0.7, "{seconds}");
        // 1.3 s of talk, 0.7 s of rest.
        let talk = loud.iter().filter(|l| **l > 1000.).count() as f64 / loud.len() as f64;
        assert!((0.55..0.75).contains(&talk), "{talk}");
    }
}

#[test]
fn a_full_card_ends_the_recording_and_keeps_it() {
    let mut s = boot(Card::Memory(blank(FsKind::Fat32, 1, 40 << 11)));
    s.stage.sys.set_pref(Pref::Recordings, 3);
    let mut card = eject(&mut s);
    put(&mut card, "/big", &vec![1; 37 << 20]).unwrap();
    s.helpers.insert(&mut s.stage.sys, Some(card)).unwrap();
    play(&mut s, "open recorder; wait 200; tap 40 303; wait 60000");
    assert_eq!((s.stage.sys.recording(), s.stage.sys.takes()), (None, 1));
    let t = s.stage.sys.take(0).unwrap();
    assert!((5..30).contains(&t.seconds), "{t:?}");
}

/// Words are found in a book and round to its beginning, and the list has the
/// last book first or goes by title.
#[test]
fn words_are_found_in_a_book_and_books_are_sorted() {
    let mut card = Card::empty();
    let text = |w: &str| (0..4000).map(|i| format!("{w}{i} ")).collect::<String>();
    put(&mut card, "/Books/Apples.txt", text("a").as_bytes()).unwrap();
    put(&mut card, "/Books/Bears.txt", (text("b") + "The Ferry leaves. " + &text("c")).as_bytes()).unwrap();
    let store = Disk::new();
    let mut s = boot_on(&store, card);
    let titles = |s: &Sim<Real>| [0, 1].map(|i| s.stage.sys.book(i).unwrap().title.as_str().to_string());
    play(&mut s, "open books; wait 1000");
    assert_eq!(titles(&s), ["Apples", "Bears"]);
    play(&mut s, "key down; key enter; wait 5000");
    assert_eq!(s.stage.sys.book_title(), "Bears");
    s.stage.keys(&[Key::Command('F')]);
    s.stage.type_text("the ferry");
    let found = |s: &Sim<Real>| {
        let line = (0..).map_while(|i| s.stage.sys.book_line(i)).filter(|l| l.found);
        line.map(|l| l.text.as_str().to_string()).collect::<String>()
    };
    let mut place = 0;
    for _ in 0..2 {
        play(&mut s, "key enter; wait 3000");
        assert_eq!(found(&s), "The Ferry");
        // Once more: there is only this one.
        assert!(place == 0 || place == s.stage.sys.book_place().page);
        place = s.stage.sys.book_place().page;
    }
    assert!(place > 5);
    // The page stays, without the mark.
    s.stage.keys(&[Key::Backspace; 9]);
    s.wait(2000);
    s.stage.keys(&[Key::Backspace]);
    s.wait(300);
    assert_eq!((s.stage.shell.screen(), found(&s).as_str(), s.stage.sys.book_place().page), (Id::Page, "", place));
    // What is nowhere says so, and changes nothing.
    s.stage.keys(&[Key::Command('F')]);
    s.stage.type_text("zebra");
    play(&mut s, "key enter; wait 5000");
    assert_eq!((s.stage.sys.hunt(), s.stage.sys.book_place().page), (Hunt::Nowhere, place));
    play(&mut s, "wait 3000; open books; wait 1000");
    assert_eq!(titles(&s), ["Bears", "Apples"]);
    s.stage.sys.sort_books(true);
    s.wait(1000);
    assert_eq!(titles(&s), ["Apples", "Bears"]);
    // Also after a restart, and Enter opens the one that is shown.
    s.wait(3000);
    let card = eject(&mut s);
    let mut s = boot_on(&store, card);
    play(&mut s, "open books; wait 1000");
    assert_eq!(titles(&s), ["Apples", "Bears"]);
    play(&mut s, "key down; key enter; wait 3000");
    assert_eq!((s.stage.sys.book_title().as_str(), s.stage.sys.book_place().page), ("Bears", place));
}

/// A book of some megabytes is made ready to read for a long time. Nobody waits
/// for it: not the pictures that the owner looks at, nor a track.
#[test]
fn a_long_job_holds_up_nobody() {
    let mut card = Card::empty();
    let text = "It was the best of times, it was the worst of times.\n\n".repeat(80_000);
    put(&mut card, "/Books/Long.txt", text.as_bytes()).unwrap();
    for i in 0..5 {
        put(&mut card, &format!("/Pictures/{i}.bmp"), &bitmap(300, 200, |x, _| x % 256)).unwrap();
    }
    let mut s = boot(card);
    play(&mut s, "open books; wait 500; key enter; wait 300; key back; wait 300");
    s.stage.keys(&[Key::Enter]);
    // It never says that it is a short one, also when it is opened again.
    for _ in 0..300 {
        _ = Machine::work(&mut s.stage.sys, &mut s.helpers);
        let p = s.stage.sys.book_place();
        if s.stage.sys.book_state() == BookState::Ready {
            assert!(p.pages == 0 || p.pages > 1000, "{p:?}");
        }
    }
    s.wait(100);
    // The first page is there although most of the book is not.
    assert_eq!(s.stage.sys.book_state(), BookState::Ready);
    assert!(page(&s).contains("the best of times"));
    play(&mut s, "open pictures; wait 400");
    assert_eq!((s.stage.sys.picture_list(), picture_names(&s).len()), (Listing::Ready, 5));
    let far = s.stage.now + 3000;
    let soon = |s: &mut Sim<Real>, what: &str, done: &dyn Fn(&Real) -> bool| {
        while !done(&s.stage.sys) {
            assert!(s.stage.now < far, "{what}");
            s.wait(100);
        }
    };
    soon(&mut s, "small ones", &|p| (0..5).all(|i| p.thumb_row(i, 35) != [0; 3]));
    soon(&mut s, "a large one", &|p| p.picture_shown(4) == Some(true));
    // It has gone on meanwhile, and what was ready is there at once.
    play(&mut s, "open books; wait 500; key enter; wait 200");
    assert_eq!(s.stage.sys.book_state(), BookState::Ready);
    assert!(page(&s).contains("the best of times"));
}

/// Somebody else writes files, and every list is read again: the row that was
/// chosen has another number then.
#[test]
fn the_chosen_row_is_kept_by_its_name() {
    let mut card = Card::empty();
    let gpx = br#"<gpx><trk><trkseg><trkpt lat="47" lon="8"/></trkseg></trk></gpx>"#;
    for i in 1..=40 {
        put(&mut card, &format!("/n{i:02}.txt"), b"x").unwrap();
        put(&mut card, &format!("/Pictures/n{i:02}.bmp"), &bitmap(8, 8, |_, _| 0)).unwrap();
        put(&mut card, &format!("/Recordings/n{i:02}.wav"), b"").unwrap();
        put(&mut card, &format!("/Tracks/n{i:02}.gpx"), gpx).unwrap();
    }
    let mut s = boot(card);
    for (open, folder, end, new) in [
        ("open files; wait 900", "", "txt", "a"),
        ("open pictures; wait 900", "/Pictures", "bmp", "z"),
        ("open recorder; wait 900", "/Recordings", "wav", "z"),
        ("open mapplaces 1; wait 900", "/Tracks", "gpx", "z"),
    ] {
        play(&mut s, open);
        // Folders come first, and the latest of the others.
        let down = if folder.is_empty() { 14 } else { 11 };
        for _ in 0..down {
            s.stage.keys(&[if folder == "/Pictures" { Key::Right } else { Key::Down }]);
        }
        s.wait(100);
        for k in 0..5 {
            assert!(s.helpers.lay(&format!("{folder}/{new}{k}.{end}"), b""));
        }
        s.stage.sys.files_changed();
        s.stage.sys.look_in_folder();
        s.wait(900);
        let before = s.helpers.names(&format!("{folder}/"));
        s.stage.keys(&[Key::Command('T')]);
        s.wait(500);
        let after = s.helpers.names(&format!("{folder}/"));
        let gone: Vec<_> = before.iter().filter(|n| !after.contains(n)).cloned().collect();
        let own = if folder.is_empty() { "n12" } else { "n29" };
        assert_eq!(gone, [format!("{own}.{end}")], "{open}");
    }
}

/// The page of a crash stores its lines on the card, says so once they are
/// there, and offers nothing without a card.
#[test]
fn the_report_of_a_crash_goes_to_the_card() {
    let mut s = boot(Card::empty());
    let save = "tap 200 303; wait 300";
    s.stage.sys.rest.fail();
    play(&mut s, &format!("open crash; wait 100; {save}"));
    assert_eq!(s.helpers.names("/HandOS"), ["crash-01.txt"]);
    let text = String::from_utf8(s.helpers.contents("/HandOS/crash-01.txt").unwrap()).unwrap();
    assert!(text.starts_with("map/tile.rs:214\n") && text.lines().count() == 6, "{text}");
    assert!(!text.contains("track"), "{text}");
    // The same page again makes no second one.
    play(&mut s, save);
    assert_eq!(s.helpers.names("/HandOS").len(), 1);
    let card = eject(&mut s);
    play(&mut s, save);
    s.helpers.insert(&mut s.stage.sys, Some(card)).unwrap();
    s.wait(300);
    assert_eq!(s.helpers.names("/HandOS").len(), 1);
}

/// By finger and by keys: what the hardware test has found goes to the card.
#[test]
fn the_result_of_the_hardware_test_goes_to_the_card() {
    let [disk, _] = cards();
    let mut s = boot(Card::Memory(disk));
    let mut t = Tested { day: Some(20_000), ..Tested::default() };
    t.found[Test::Keys as usize] = Verdict::Passed;
    s.stage.sys.set_tested(t);
    s.stage.open(Id::HardwareTest, 0);
    s.stage.tap(200, 303);
    play(&mut s, "wait 1000");
    t.found[Test::Keys as usize] = Verdict::Failed;
    s.stage.sys.set_tested(t);
    s.stage.open(Id::HardwareTest, 0);
    // Past the last part lies the bar.
    let mut keys = vec![Key::Down; Test::COUNT + 1];
    keys.extend([Key::Right, Key::Enter]);
    s.stage.keys(&keys);
    play(&mut s, "wait 1000");
    let Card::Memory(card) = eject(&mut s) else { panic!("another card") };
    for (file, says) in [("01", "Keys: Passed\n"), ("02", "Keys: Failed\n")] {
        let text = read(Card::Memory(card.clone()), &format!("/HandOS/hardware-{file}.txt")).expect(file);
        let text = String::from_utf8(text).unwrap();
        assert!(text.starts_with("HandOS ") && text.contains(says), "{text}");
    }
}
