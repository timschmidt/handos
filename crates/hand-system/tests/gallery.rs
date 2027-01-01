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

fn card_with_picture(cache: &mut [CacheSlot]) -> Volume<'_, SparseDisk> {
    let mut card = block_on(Volume::mount(blank(FsKind::ExFat, 8, 64 << 11), cache, MountOptions::default())).unwrap();
    block_on(card.create_dir("/Pictures")).unwrap();
    let mut f = block_on(card.open("/Pictures/a.bmp", OpenMode::CreateNew)).unwrap();
    block_on(card.write(&mut f, &bmp(240, 120))).unwrap();
    block_on(card.close(f)).unwrap();
    card
}

/// The card comes in, and somebody opens the pictures.
fn list(g: &mut Gallery<'_>, card: &mut Volume<'_, SparseDisk>) {
    g.set_card(true);
    g.look_for_pictures();
    let (mut slots, mut next) = (vec![Slot::NEW; SLOTS], NextList::new());
    next.set_slots(&mut slots);
    for _ in 0..200 {
        block_on(g.step(card, &mut next));
    }
}

#[test]
fn a_picture_that_is_given_up_can_be_made_again() {
    let mut cache = vec![CacheSlot::EMPTY; 16];
    let mut card = card_with_picture(&mut cache);
    let mut roll = Box::new(Roll::new());
    let mut g = Gallery::new(&mut roll);
    list(&mut g, &mut card);
    assert_eq!((g.pictures(), g.picture_shown(0)), (1, None));
    let job = g.want().unwrap();

    // Somebody else had the memory before.
    let mut room = Box::new(Darkroom::new());
    let pauses = Cell::new(0);
    let never = async || {
        pauses.set(pauses.get() + 1);
        false
    };
    assert_eq!(block_on(room.develop(&mut Held(&mut card), &job, never)), Some(true));
    let all = pauses.get();
    assert!(all > 10, "{all} pauses are too few for a code that waits");
    for most in [1, all / 2, all - 1] {
        let n = Cell::new(0);
        let dropped = async || n.replace(n.get() + 1) == most;
        assert_eq!(block_on(room.develop(&mut Held(&mut card), &job, dropped)), None);
        // It is over at once.
        assert_eq!(n.get(), most + 1);
    }
    for steps in 0..3 {
        assert_eq!(block_on(room.develop(&mut Leaves(Held(&mut card), steps), &job, never)), None);
    }
    // Nothing of that is seen, and it is still wanted.
    assert_eq!(g.want(), Some(job));
    assert_eq!(block_on(room.develop(&mut Held(&mut card), &job, never)), Some(true));
    g.done(&job, Some(&room));
    assert_eq!((g.picture_shown(0), g.want()), (Some(true), None));
    let black = |y| (g.picture_row(0, Look::WHOLE, y)[3], g.picture_row(0, Look::WHOLE, y)[4]);
    assert_eq!((black(60), black(200)), ((u32::MAX, u32::MAX), (0, 0)));

    // One that cannot be shown leaves nothing of the last one.
    g.done(&job, None);
    assert_eq!(g.picture_shown(0), Some(false));
}

/// Regression: one failed read of the card marked a picture as one that cannot
/// be shown, for as long as it was in memory. Now it is made again. If the card
/// never gives it, that is said, and the next look at the pictures tries anew.
#[test]
fn regress_a_failed_read_made_a_picture_a_bad_one() {
    let mut cache = vec![CacheSlot::EMPTY; 16];
    let mut card = card_with_picture(&mut cache);
    let mut roll = Box::new(Roll::new());
    let mut g = Gallery::new(&mut roll);
    list(&mut g, &mut card);
    let mut room = Box::new(Darkroom::new());
    // What the device does, until nothing is wanted. Returns how often that was.
    let mut make = |g: &mut Gallery<'_>, card: &mut Volume<'_, SparseDisk>, mut fails: u32| {
        for n in 0.. {
            let Some(job) = g.want() else { return n };
            let steps = if fails > 0 { 0 } else { u32::MAX };
            fails = fails.saturating_sub(1);
            match block_on(room.develop(&mut Leaves(Held(card), steps), &job, async || false)) {
                Some(ok) => g.done(&job, ok.then_some(&*room)),
                None => g.missed(&job),
            }
            assert!(n < 10, "without end");
        }
        0
    };
    // Where the picture is white.
    let crossed = |g: &Gallery<'_>| g.thumb_row(0, 50)[1] & 1 << 13 != 0;
    for fails in [1, 2] {
        g.look_again();
        list(&mut g, &mut card);
        assert_eq!(g.picture_shown(0), None);
        assert_eq!(make(&mut g, &mut card, fails), fails + 1);
        assert_eq!(g.picture_shown(0), Some(true));
        g.set_card(true);
        list(&mut g, &mut card);
        _ = g.thumb_row(0, 30);
        assert_eq!(make(&mut g, &mut card, fails), fails + 1);
        assert!(!crossed(&g));
        g.set_card(true);
        list(&mut g, &mut card);
    }
    // For good: both the large one and the small one.
    assert_eq!(g.picture_shown(0), None);
    _ = g.thumb_row(0, 30);
    assert_eq!(make(&mut g, &mut card, u32::MAX), 6);
    assert!(g.picture_shown(0) == Some(false) && crossed(&g));
    assert_eq!(g.want(), None);
    // The card is well again, and somebody opens the pictures.
    g.look_for_pictures();
    assert_eq!(g.picture_shown(0), None);
    _ = g.thumb_row(0, 30);
    assert_eq!(make(&mut g, &mut card, 0), 2);
    assert!(g.picture_shown(0) == Some(true) && !crossed(&g));
}
