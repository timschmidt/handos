//! Pictures are made in borrowed memory, from a card that others use too.

use hand_apps::services::{Look, Pictures};
use hand_fs::host::{SparseDisk, blank, block_on};
use hand_fs::{CacheSlot, FsKind, MountOptions, OpenMode, Volume};
use hand_system::gallery::{Darkroom, Gallery, Roll};
use hand_system::listing::{NextList, SLOTS, Slot};
use hand_system::put::{Cards, Failed, Held};
use std::cell::Cell;

/// Black, but white in the first `white` rows from the bottom.
fn bmp(side: usize, white: usize) -> Vec<u8> {
    let row = (side * 3).next_multiple_of(4);
    let size = |v: usize| (v as u32).to_le_bytes();
    let mut b = b"BM".to_vec();
    for v in [54 + row * side, 0, 54, 40, side, side, 24 << 16 | 1, 0, row * side, 0, 0, 0, 0] {
        b.extend(size(v));
    }
    b.extend((0..side).flat_map(|y| vec![if y < white { 255 } else { 0 }; row]));
    b
}

/// A card that somebody takes out after so many steps.
struct Leaves<'a, 'v>(Held<'a, 'v, SparseDisk>, u32);

impl Cards for Leaves<'_, '_> {
    type Device = SparseDisk;
    async fn with<T>(
        &mut self,
        f: impl AsyncFnOnce(&mut Volume<'_, SparseDisk>) -> Result<T, Failed>,
    ) -> Result<T, Failed> {
        self.1 = self.1.checked_sub(1).ok_or(Failed::NoCard)?;
        self.0.with(f).await
    }
}

#[test]
fn a_picture_that_is_given_up_can_be_made_again() {
    let mut cache = vec![CacheSlot::EMPTY; 16];
    let mut card =
        block_on(Volume::mount(blank(FsKind::ExFat, 8, 64 << 11), &mut cache, MountOptions::default())).unwrap();
    block_on(card.create_dir("/Pictures")).unwrap();
    let mut f = block_on(card.open("/Pictures/a.bmp", OpenMode::CreateNew)).unwrap();
    block_on(card.write(&mut f, &bmp(240, 120))).unwrap();
    block_on(card.close(f)).unwrap();

    let mut roll = Box::new(Roll::new());
    let mut g = Gallery::new(&mut roll);
    g.set_card(true);
    g.look_for_pictures();
    let (mut slots, mut next) = (vec![Slot::NEW; SLOTS], NextList::new());
    next.set_slots(&mut slots);
    for _ in 0..200 {
        block_on(g.step(&mut card, &mut next));
    }
    assert_eq!((g.pictures(), g.picture_shown(0)), (1, None));
    let job = g.want().unwrap();

    // Somebody else had the memory before.
    let mut room = Box::new(Darkroom::new());
    let pauses = Cell::new(0);
    let never = async || {
        pauses.set(pauses.get() + 1);
        false
    };
    assert!(block_on(room.develop(&mut Held(&mut card), &job, never)));
    let all = pauses.get();
    assert!(all > 10, "{all} pauses are too few for a code that waits");
    for most in [1, all / 2, all - 1] {
        let n = Cell::new(0);
        let dropped = async || n.replace(n.get() + 1) == most;
        assert!(!block_on(room.develop(&mut Held(&mut card), &job, dropped)));
        // It is over at once.
        assert_eq!(n.get(), most + 1);
    }
    for steps in 0..3 {
        assert!(!block_on(room.develop(&mut Leaves(Held(&mut card), steps), &job, never)));
    }
    // Nothing of that is seen, and it is still wanted.
    assert_eq!(g.want(), Some(job));
    assert!(block_on(room.develop(&mut Held(&mut card), &job, never)));
    g.done(&job, Some(&room));
    assert_eq!((g.picture_shown(0), g.want()), (Some(true), None));
    let black = |y| (g.picture_row(0, Look::WHOLE, y)[3], g.picture_row(0, Look::WHOLE, y)[4]);
    assert_eq!((black(60), black(200)), ((u32::MAX, u32::MAX), (0, 0)));

    // One that cannot be shown leaves nothing of the last one.
    g.done(&job, None);
    assert_eq!(g.picture_shown(0), Some(false));
}
