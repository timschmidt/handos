//! How much work it is until the first page of a long book shows.

use hand_apps::services::{BookState, Books as _};
use hand_fs::host::{SparseDisk, blank, block_on};
use hand_fs::{CacheSlot, FsKind, MountOptions, OpenMode, Volume};
use hand_system::reader::{Desk, Reader};

const SIZE: usize = 10_000_000;

fn mount(disk: SparseDisk) -> Volume<'static, SparseDisk> {
    let cache = vec![CacheSlot::EMPTY; 16].leak();
    block_on(Volume::mount(disk, cache, MountOptions::default())).unwrap()
}

/// Sectors read and written until the page is there, and the steps to it.
fn open(r: &mut Reader<'_>, card: &mut Volume<'_, SparseDisk>) -> (u64, u64, u32) {
    let before = (card.device().reads, card.device().writes);
    r.open_file("/Books", 0, "long.txt", false);
    let mut steps = 0;
    while r.book_state() != BookState::Ready || r.book_line(0).is_none() {
        block_on(r.step(card));
        steps += 1;
        assert!(steps < 1000 && r.book_state() != BookState::Failed);
    }
    (card.device().reads - before.0, card.device().writes - before.1, steps)
}

/// On the unit a sector takes some 0.6 ms to read and 1 ms to write, so each of
/// these is far below a second. The rest of it is made behind the page.
#[test]
fn ten_megabytes_open_with_little_work() {
    let mut text = String::new();
    for i in 0.. {
        text += &format!("{i}: a line about the harbour, the lamp and the tide.\n\n");
        if text.len() >= SIZE {
            break;
        }
    }
    let mut card = mount(blank(FsKind::ExFat, 64, 64 << 11));
    block_on(card.create_dir("/Books")).unwrap();
    let mut f = block_on(card.open("/Books/long.txt", OpenMode::CreateNew)).unwrap();
    block_on(card.write(&mut f, text.as_bytes())).unwrap();
    block_on(card.close(f)).unwrap();
    block_on(card.flush()).unwrap();

    let mut desk = Box::new(Desk::new());
    let mut r = Reader::new(&mut desk);
    r.set_card(true);
    let first = open(&mut r, &mut card);
    // Most of what is written are the new folders for what is made of books.
    assert!(first.0 < 100 && first.1 < 400 && first.2 < 60, "{first:?}");
    r.close_book();
    let again = open(&mut r, &mut card);
    assert!(again.0 < 60 && again.1 < 60 && again.2 < 60, "{again:?}");
    // All of it is made, and the device starts again.
    while block_on(r.step(&mut card)) != hand_system::Work::Idle {}
    r.close_book();
    while block_on(r.step(&mut card)) != hand_system::Work::Idle {}
    let disk = card.device().clone();
    let (mut card, mut desk) = (mount(disk), Box::new(Desk::new()));
    let mut r = Reader::new(&mut desk);
    r.set_card(true);
    let later = open(&mut r, &mut card);
    assert!(later.0 < 60 && later.1 == 0 && later.2 < 40, "{later:?}");
    println!("first {first:?}, again {again:?}, after a restart {later:?}");
}
