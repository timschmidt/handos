#![allow(clippy::needless_range_loop)]
extern crate std;

use super::*;
use crate::frame::{Frame, GrayFrame, HEIGHT, ROW_BYTES, WIDTH};
use std::{boxed::Box, vec, vec::Vec};

const LADDER: Ladder = Ladder { light: 3, dark: 9, black: 24, light_tilt: 0, dark_tilt: 0 };

/// The controller as the engine sees it: two RAM banks that swap after
/// every refresh, a window, and the physical drive each pixel received.
struct Panel {
    old: Vec<u8>,
    new: Vec<u8>,
    /// Net drive per pixel in pulse units.
    net: Vec<i32>,
    /// Largest |net| ever seen.
    peak: i32,
    refreshes: u32,
    bytes_sent: usize,
    /// Upload as `FastDisplay` does: `encode_reversed`, the run's bottom
    /// chunk first.
    reversed: bool,
}

impl Panel {
    fn new() -> Self {
        // RAM holds garbage (black codes) until the engine rewrites it.
        Self {
            old: vec![0; ROW_BYTES * HEIGHT],
            new: vec![0; ROW_BYTES * HEIGHT],
            net: vec![0; WIDTH * HEIGHT],
            peak: 0,
            refreshes: 0,
            bytes_sent: 0,
            reversed: false,
        }
    }

    /// Execute one planned refresh exactly as `FastDisplay` does.
    fn run(&mut self, e: &mut Engine, img: &impl Image, r: &Refresh) -> u32 {
        self.write(e, img, &r.rewrite);
        self.refresh(e, img, r)
    }

    /// Write the codes of `set`, one chunk of up to 4 pairs at a time.
    fn write(&mut self, e: &mut Engine, img: &impl Image, set: &PairSet) {
        let mut p = 0;
        while p < PAIRS {
            if !set.contains(p) {
                p += 1;
                continue;
            }
            let start = p;
            while p < PAIRS && set.contains(p) {
                p += 1;
            }
            for (plane, bank) in [(Plane::Old, 0), (Plane::New, 1)] {
                if self.reversed {
                    let mut q = p;
                    while q > start {
                        let n = (q - start).min(4);
                        q -= n;
                        let mut buf = vec![0u32; n * PAIR_WORDS];
                        e.encode_reversed(img, plane, q, &mut buf);
                        let rows: Vec<u8> =
                            words_as_bytes(&buf).as_chunks::<ROW_BYTES>().0.iter().rev().flatten().copied().collect();
                        let at = q * PAIR_BYTES;
                        let dst = if bank == 0 { &mut self.old } else { &mut self.new };
                        dst[at..at + rows.len()].copy_from_slice(&rows);
                        self.bytes_sent += rows.len();
                    }
                    continue;
                }
                let mut q = start;
                while q < p {
                    let n = (p - q).min(4);
                    let mut buf = vec![0u32; n * PAIR_WORDS];
                    e.encode(img, plane, q, &mut buf);
                    let buf = words_as_bytes(&buf);
                    let at = q * PAIR_BYTES;
                    let dst = if bank == 0 { &mut self.old } else { &mut self.new };
                    dst[at..at + buf.len()].copy_from_slice(buf);
                    self.bytes_sent += buf.len();
                    q += n;
                }
            }
        }
    }

    fn refresh(&mut self, e: &mut Engine, img: &impl Image, r: &Refresh) -> u32 {
        if matches!(r.kind, Kind::Deepen | Kind::Stride) {
            assert_eq!((r.first_row, r.last_row), (0, HEIGHT as u16 - 1));
        }
        let units = i32::from(e.boost_units);
        for y in r.first_row as usize..=r.last_row as usize {
            for x in usize::from(r.first_col) * 8..(usize::from(r.last_col) + 1) * 8 {
                let i = y * ROW_BYTES + x / 8;
                let m = 0x80 >> (x % 8);
                let (o, n) = (self.old[i] & m != 0, self.new[i] & m != 0);
                let net = &mut self.net[y * WIDTH + x];
                // Under the deepen LUT white-coded pixels see 0 V; the undo
                // LUT gives black one pulse and white one boost.
                match (o, n, r.kind) {
                    (true, true, Kind::Drive) => *net -= 1,
                    (false, false, Kind::Drive | Kind::Undo) => *net += 1,
                    (false, false, Kind::Deepen) => *net += units,
                    (true, true, Kind::Undo | Kind::Stride) => *net -= units,
                    (false, false, Kind::Stride) => *net += i32::from(e.stride.unwrap()),
                    (false, false, Kind::Clean) => panic!("clean codes black at ({x},{y})"),
                    (true, true, Kind::Clean) => {
                        let (w, bit) = crate::frame::bit(x, y);
                        let (hi, lo) = img.levels(w);
                        assert!(hi & lo & bit != 0, "clean shakes the non-white pixel ({x},{y})");
                    }
                    _ => {}
                }
                self.peak = self.peak.max(net.abs());
            }
        }
        // Bank alternation.
        core::mem::swap(&mut self.old, &mut self.new);
        self.refreshes += 1;
        e.commit(img)
    }

    /// Every pixel's physical net drive matches the engine's account.
    fn check(&self, e: &Engine) {
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                assert_eq!(
                    self.net[y * WIDTH + x],
                    e.net_drive(x, y) as i32,
                    "pixel ({x},{y}) after {} refreshes",
                    self.refreshes
                );
            }
        }
    }
}

fn engine() -> Box<Engine> {
    let mut e = Box::new(Engine::new(LADDER));
    e.sync(&mut Frame::white());
    e
}

/// Boosts are given back in normal refreshes while the image moves.
fn in_motion(e: &mut Engine, slots: u8) {
    e.undo_in_motion(Box::leak(Box::new([0x5555_5555; WORDS])));
    e.motion_slots = slots;
}

/// Run refreshes until the engine is idle; returns the number of refreshes.
fn settle(e: &mut Engine, panel: &mut Panel, img: &mut impl Image) -> u32 {
    let mut n = 0;
    while let Some(r) = e.begin(img) {
        panel.run(e, img, &r);
        n += 1;
        assert!(n < 1000, "does not settle");
    }
    n
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }
    fn below(&mut self, n: u32) -> i32 {
        (self.next() % n) as i32
    }
}

#[test]
fn idle_costs_nothing() {
    let mut e = engine();
    let p = Panel::new();
    let mut f = Frame::white();
    // First refresh after sync only exists to deepen; a white frame has no
    // black pixels, so nothing at all happens.
    assert_eq!(e.begin(&mut f), None);
    assert_eq!(p.refreshes, 0);
    assert!(!e.busy());
    f.set(3, 3, false); // no change
    assert_eq!(e.begin(&mut f), None);
}

#[test]
fn black_pixel_climbs_one_rung_per_refresh_then_deepens() {
    let mut e = engine();
    e.boosts = 4;
    let mut p = Panel::new();
    let mut f = Frame::white();
    f.set(10, 20, true);
    let r = e.begin(&mut f).unwrap();
    assert_eq!(r.kind, Kind::Drive);
    // The first refresh after a change scans full width...
    assert_eq!((r.first_row, r.last_row, r.first_col, r.last_col), (20, 21, 0, 29));
    assert!(r.rewrite.contains(10));
    assert_eq!(p.run(&mut e, &f, &r), 1);
    // ...then only the driven columns. Mid-climb: no rewrite.
    let r = e.begin(&mut f).unwrap();
    assert_eq!((r.first_col, r.last_col), (0, 3));
    assert!(r.rewrite.is_empty());
    p.run(&mut e, &f, &r);
    let n = settle(&mut e, &mut p, &mut f);
    assert_eq!(n, 22 + 4);
    assert_eq!(e.charge(10, 20), 24 + 4);
    assert_eq!(e.boosts_of(10, 20), 4);
    assert_eq!(p.net[20 * WIDTH + 10], 24 + 4 * 3);
    p.check(&e);
    // Back to white: 4 undo refreshes (3 pulses each), then 24 pulses.
    f.set(10, 20, false);
    let r = e.begin(&mut f).unwrap();
    assert_eq!(r.kind, Kind::Undo);
    p.run(&mut e, &f, &r);
    assert_eq!(settle(&mut e, &mut p, &mut f), 3 + 24);
    p.check(&e);
    assert!(p.net.iter().all(|&n| n == 0));
}

#[test]
fn reversal_mid_climb_is_exact() {
    let mut e = engine();
    e.boosts = 0;
    let mut p = Panel::new();
    let mut f = Frame::white();
    f.fill_rect(0, 0, 50, 3, true);
    for _ in 0..5 {
        let r = e.begin(&mut f).unwrap();
        p.run(&mut e, &f, &r);
    }
    assert_eq!(e.charge(0, 0), 5);
    f.clear(false);
    let r = e.begin(&mut f).unwrap();
    assert!(r.rewrite.contains(0) && r.rewrite.contains(1));
    p.run(&mut e, &f, &r);
    assert_eq!(e.charge(0, 0), 4);
    settle(&mut e, &mut p, &mut f);
    p.check(&e);
    assert!(p.net.iter().all(|&n| n == 0));
}

#[test]
fn gray_levels_take_their_rungs() {
    let mut e = engine();
    e.boosts = 0;
    let mut p = Panel::new();
    let mut g = GrayFrame::white();
    for lv in 0..4u8 {
        g.fill_rect(60 * lv as i32, 100, 60, 40, lv);
    }
    settle(&mut e, &mut p, &mut g);
    assert_eq!([e.charge(0, 100), e.charge(60, 100), e.charge(120, 100), e.charge(180, 100)], [24, 9, 3, 0]);
    p.check(&e);
    // Gray to gray moves the difference only.
    g.fill_rect(0, 100, 240, 40, 2);
    let n = settle(&mut e, &mut p, &mut g);
    assert_eq!(n, 21);
    p.check(&e);
}

#[test]
fn small_change_rewrites_only_its_pair_and_scans_its_columns() {
    let mut e = engine();
    e.boosts = 0;
    let mut p = Panel::new();
    let mut f = Frame::white();
    f.fill_rect(0, 0, 240, 320, true);
    settle(&mut e, &mut p, &mut f);
    // Idle: stale codes of the pairs that arrived are cleaned up once.
    let idle = e.take_idle_rewrite();
    assert_eq!(idle, PairSet::ALL);
    p.write(&mut e, &f, &idle);
    assert_eq!(e.begin(&mut f), None);
    assert!(e.take_idle_rewrite().is_empty());
    let before = p.bytes_sent;
    f.fill_rect(100, 200, 8, 2, false);
    let r = e.begin(&mut f).unwrap();
    assert_eq!(r.rewrite.len(), 1);
    assert_eq!((r.first_row, r.last_row), (200, 201));
    p.run(&mut e, &f, &r);
    assert_eq!(p.bytes_sent - before, 2 * PAIR_BYTES);
    let r = e.begin(&mut f).unwrap();
    assert_eq!((r.first_row, r.last_row, r.first_col, r.last_col), (200, 201, 10, 15));
    assert!(r.rewrite.is_empty());
    p.run(&mut e, &f, &r);
    settle(&mut e, &mut p, &mut f);
    p.check(&e);
}

#[test]
fn only_pixels_that_leave_black_give_boosts_back() {
    let mut e = engine();
    e.boosts = 6;
    let mut p = Panel::new();
    let mut f = Frame::white();
    f.fill_rect(0, 10, 120, 2, true);
    settle(&mut e, &mut p, &mut f);
    assert_eq!(e.boosts_of(5, 10), 6);
    // One pixel of the pair leaves black, another one joins. Only a pair
    // with deep pixels changed, so an Undo goes first (its black pulse
    // serves the newcomer too); Drive and Undo then alternate, and the rest
    // keeps its depth.
    f.set(200, 10, true);
    f.set(0, 10, false);
    let kinds: Vec<Kind> = (0..4)
        .map(|_| {
            let r = e.begin(&mut f).unwrap();
            p.run(&mut e, &f, &r);
            p.check(&e);
            r.kind
        })
        .collect();
    assert_eq!(kinds, [Kind::Undo, Kind::Drive, Kind::Undo, Kind::Drive]);
    loop {
        assert_eq!(e.charge(5, 10), 24 + 6, "a pixel that stays black keeps its boosts");
        match e.begin(&mut f) {
            Some(r) => {
                p.run(&mut e, &f, &r);
                p.check(&e);
            }
            None => break,
        }
    }
    assert!(p.peak <= 24 + 3 * 7);
    assert_eq!(e.charge(200, 10), 24 + 6, "the newcomer is deepened too");
    assert_eq!(e.charge(0, 10), 0);
}

#[test]
fn undo_to_gray_and_back_to_black_mid_undo() {
    let mut e = engine();
    e.boosts = 7;
    let mut p = Panel::new();
    let mut g = GrayFrame::white();
    g.fill_rect(0, 0, 64, 4, 0);
    settle(&mut e, &mut p, &mut g);
    assert_eq!(e.charge(0, 0), 31);
    // Half goes to dark gray: undo, then drive down to the dark rung.
    g.fill_rect(0, 0, 32, 4, 1);
    for _ in 0..3 {
        let r = e.begin(&mut g).unwrap();
        assert_eq!(r.kind, Kind::Undo);
        p.run(&mut e, &g, &r);
    }
    assert_eq!(e.charge(0, 0), 28);
    // Back to black mid-undo: the pixel keeps the boosts it still has and is
    // topped up again by the next deepening.
    g.fill_rect(0, 0, 16, 4, 0);
    settle(&mut e, &mut p, &mut g);
    p.check(&e);
    assert_eq!(e.charge(0, 0), 31);
    assert_eq!(e.charge(20, 0), 9);
    assert_eq!(e.charge(40, 0), 31);
}

#[test]
fn random_content_stays_dc_balanced() {
    random_content(None);
}

#[test]
fn random_content_stays_dc_balanced_in_motion() {
    for slots in [0, 1, 4, 255] {
        random_content(Some(slots));
    }
}

fn random_content(motion: Option<u8>) {
    let mut rng = Rng(0x9e3779b97f4a7c15);
    let mut e = engine();
    e.boosts = 5;
    if let Some(slots) = motion {
        in_motion(&mut e, slots);
    }
    let mut p = Panel::new();
    let mut g = GrayFrame::white();
    for step in 0..400 {
        // Random rectangles, sometimes a pause long enough to settle and
        // deepen, sometimes a reversal one refresh in.
        for _ in 0..rng.below(4) {
            let (x, y) = (rng.below(240) - 20, rng.below(320) - 20);
            let (w, h) = (rng.below(80), rng.below(60));
            g.fill_rect(x, y, w, h, rng.below(4) as u8);
        }
        let n = match rng.below(10) {
            0 => 100,
            1..=3 => 1,
            _ => 1 + rng.below(8),
        };
        for _ in 0..n {
            match e.begin(&mut g) {
                Some(r) => {
                    p.run(&mut e, &g, &r);
                }
                None => {
                    let idle = e.take_idle_rewrite();
                    p.write(&mut e, &g, &idle);
                    break;
                }
            }
        }
        if step % 50 == 0 {
            p.check(&e);
        }
        assert!(p.peak <= 31 + 3 * 15);
    }
    p.check(&e);
    g.clear(3);
    settle(&mut e, &mut p, &mut g);
    p.check(&e);
    assert!(p.net.iter().all(|&n| n == 0), "white panel must have zero net drive");
}

#[test]
fn rotation_and_mono_frames_share_the_model() {
    let mut e = engine();
    e.boosts = 2;
    let mut p = Panel::new();
    let mut f = Frame::white();
    f.set_rotation(crate::frame::Rotation::Deg90);
    f.fill_rect(10, 10, 100, 30, true);
    settle(&mut e, &mut p, &mut f);
    p.check(&e);
    let (nx, ny) = crate::frame::Rotation::Deg90.to_native(10, 10).unwrap();
    assert_eq!(e.charge(nx, ny), 24 + 2);
}

#[test]
fn ram_lost_rewrites_everything() {
    let mut e = engine();
    let mut p = Panel::new();
    let mut f = Frame::white();
    f.set(0, 0, true);
    let r = e.begin(&mut f).unwrap();
    p.run(&mut e, &f, &r);
    e.ram_lost();
    let r = e.begin(&mut f).unwrap();
    assert_eq!(r.rewrite, PairSet::ALL);
}

#[test]
fn sync_gray_image_drives_grays_from_mono() {
    let mut e = Box::new(Engine::new(LADDER));
    let mut g = GrayFrame::white();
    g.fill_rect(0, 0, 10, 10, 1);
    g.fill_rect(0, 20, 10, 10, 0);
    e.sync(&mut g);
    // Level 1 shows black after a factory refresh: charge black.
    assert_eq!(e.charge(0, 0), 24);
    assert!(!e.settled());
    let mut p = Panel::new();
    p.net.iter_mut().enumerate().for_each(|(i, n)| {
        *n = e.net_drive(i % WIDTH, i / WIDTH) as i32;
    });
    settle(&mut e, &mut p, &mut g);
    assert_eq!(e.charge(0, 0), 9);
    p.check(&e);
}

#[test]
fn word_cols_cover_both_rows() {
    // Word 7 straddles the two rows of a pair: x 224..239 and 0..15.
    // Word 7 is x 224..239 of row 0 and x 0..15 of row 1.
    assert_eq!(words_to_cols(1 << 7), (3 << 28) | 3);
    assert_eq!(words_to_cols(1), 0xf);
    assert_eq!(words_to_cols(1 << 14), 0xf << 26);
    for m in 0..1u32 << PAIR_WORDS {
        let each = (0..PAIR_WORDS).filter(|i| m >> i & 1 != 0).fold(0, |c, i| c | WORD_COLS[i]);
        assert_eq!(words_to_cols(m), each, "words {m:#x}");
    }
    assert_eq!(cols_range(0b1100), 2 | 3 << 8);
}

#[test]
fn identical_redraw_keeps_deep_black_and_costs_no_refresh() {
    let mut e = engine();
    e.boosts = 3;
    let mut p = Panel::new();
    let mut f = Frame::white();
    f.fill_rect(0, 0, 100, 100, true);
    settle(&mut e, &mut p, &mut f);
    let idle = e.take_idle_rewrite();
    p.write(&mut e, &f, &idle);
    assert_eq!(e.boosts_of(0, 20), 3);
    // Clear and redraw the same content: pairs are touched, nothing changes.
    f.clear(false);
    f.fill_rect(0, 0, 100, 100, true);
    assert!(!f.changes().is_empty());
    assert_eq!(e.begin(&mut f), None);
    assert_eq!(e.boosts_of(0, 20), 3);
    assert!(e.take_idle_rewrite().is_empty());
}

#[test]
#[ignore]
fn bench_full_screen() {
    let mut e = engine();
    e.boosts = 0;
    let mut f = Frame::white();
    let mut buf = vec![0u32; 4 * PAIR_WORDS];
    let t = std::time::Instant::now();
    let n = 200;
    for i in 0..n {
        f.clear(i % 2 == 0);
        let r = e.begin(&mut f).unwrap();
        for q in (0..PAIRS).step_by(4) {
            e.encode(&f, Plane::Old, q, &mut buf);
            e.encode(&f, Plane::New, q, &mut buf);
        }
        let _ = r;
        e.commit(&f);
    }
    let dt = t.elapsed() / n;
    std::println!("full-screen frame: {:?} ({:?} per word)", dt, dt / WORDS as u32);
}

#[test]
fn via_white_reaches_every_gray_from_below() {
    let mut e = engine();
    e.boosts = 3;
    let mut p = Panel::new();
    let mut g = GrayFrame::white();
    g.fill_rect(0, 0, 240, 40, 0);
    g.fill_rect(0, 40, 240, 40, 2);
    settle(&mut e, &mut p, &mut g);
    // New image: black -> dark, light -> dark, light -> white, black stays.
    g.fill_rect(0, 0, 120, 80, 1);
    g.fill_rect(120, 40, 60, 40, 3);
    let mut scratch = GrayFrame::white();
    e.via_white(&g, &mut scratch);
    assert_eq!(scratch.get(0, 0), 3, "black -> dark goes through white");
    assert_eq!(scratch.get(0, 50), 1, "light -> dark only climbs");
    assert_eq!(scratch.get(130, 50), 3);
    assert_eq!(scratch.get(200, 10), 0, "black stays black (and deep)");
    let mut lowest = [u8::MAX; 2];
    while let Some(r) = e.begin(&mut scratch) {
        p.run(&mut e, &scratch, &r);
        lowest[0] = lowest[0].min(e.charge(0, 0));
        lowest[1] = lowest[1].min(e.charge(0, 50));
    }
    // The dark pixel from black passed through white; the one from light
    // never went below its old rung.
    assert_eq!(lowest, [0, 4]);
    g.mark_all_changed();
    settle(&mut e, &mut p, &mut g);
    p.check(&e);
    assert_eq!(e.charge(0, 0), 9);
    assert_eq!(e.charge(0, 50), 9);
    assert_eq!(e.charge(200, 10), 24 + 3);
}

/// `encode_reversed` gives the rows of `encode` in reverse order.
#[test]
fn encode_reversed_reverses_rows() {
    let mut f = Box::new(Frame::white());
    for y in 0..40 {
        for x in 0..WIDTH {
            f.set(x as i32, y, (x * 7 + y as usize * 13) % 5 < 2);
        }
    }
    for n in 1..=4 {
        let mut a = engine();
        let mut b = engine();
        let _ = a.begin(&mut *f);
        let _ = b.begin(&mut *f.clone());
        for plane in [Plane::Old, Plane::New] {
            let mut x = vec![0u32; n * PAIR_WORDS];
            let mut y = vec![0u32; n * PAIR_WORDS];
            a.encode(&*f, plane, 3, &mut x);
            b.encode_reversed(&*f, plane, 3, &mut y);
            let expect: Vec<u8> =
                words_as_bytes(&x).as_chunks::<ROW_BYTES>().0.iter().rev().flatten().copied().collect();
            assert_eq!(words_as_bytes(&y), &expect[..], "{n} pairs");
        }
    }
}

/// The same for gray images and pairs off the hot path (deep pixels being
/// undone).
#[test]
fn encode_reversed_reverses_rows_gray_and_deep() {
    // Undo: a settled, deepened black band starts to clear.
    let undo = || {
        let mut e = engine();
        let mut p = Panel::new();
        let mut f = Box::new(Frame::white());
        f.fill_rect(0, 0, WIDTH as i32, 12, true);
        settle(&mut e, &mut p, &mut *f);
        f.fill_rect(0, 6, WIDTH as i32, 6, false);
        let r = e.begin(&mut *f).unwrap();
        assert_eq!(r.kind, Kind::Undo);
        (e, f)
    };
    for plane in [Plane::Old, Plane::New] {
        let (mut a, f) = undo();
        let (mut b, _) = undo();
        let mut x = vec![0u32; 4 * PAIR_WORDS];
        let mut y = vec![0u32; 4 * PAIR_WORDS];
        a.encode(&*f, plane, 1, &mut x);
        b.encode_reversed(&*f, plane, 1, &mut y);
        let expect: Vec<u8> = words_as_bytes(&x).as_chunks::<ROW_BYTES>().0.iter().rev().flatten().copied().collect();
        assert_eq!(words_as_bytes(&y), &expect[..], "undo {plane:?}");
    }
    // Gray drive.
    let mut g = Box::new(GrayFrame::white());
    for y in 0..40 {
        for x in 0..WIDTH {
            g.set(x as i32, y, ((x * 7 + y as usize * 13) % 4) as u8);
        }
    }
    for plane in [Plane::Old, Plane::New] {
        let mut a = engine();
        let mut b = engine();
        let _ = a.begin(&mut *g);
        let _ = b.begin(&mut *g.clone());
        let mut x = vec![0u32; 4 * PAIR_WORDS];
        let mut y = vec![0u32; 4 * PAIR_WORDS];
        a.encode(&*g, plane, 2, &mut x);
        b.encode_reversed(&*g, plane, 2, &mut y);
        let expect: Vec<u8> = words_as_bytes(&x).as_chunks::<ROW_BYTES>().0.iter().rev().flatten().copied().collect();
        assert_eq!(words_as_bytes(&y), &expect[..], "gray {plane:?}");
    }
}

/// The deepening budget banks `boosts` refreshes (one page deepens at once),
/// then earns one more per `deepen_refill` slots, without scanning while
/// it waits.
#[test]
fn deepening_budget_limits_the_rate() {
    let mut e = engine();
    e.boosts = 4;
    e.deepen_refill = 10;
    let mut p = Panel::new();
    let mut f = Frame::white();
    f.set(10, 20, true);
    // A fresh engine has a full bank: 24 drive refreshes, then 4 deepens.
    assert_eq!(settle(&mut e, &mut p, &mut f), 24 + 4);
    assert_eq!(e.boosts_of(10, 20), 4);
    // A pixel that blinks every 30 slots would deepen 4 times per cycle
    // without a budget; with it, at most one per 10 slots on average.
    let (mut deepens, mut slots) = (0, 0);
    for cycle in 0..20 {
        f.set(10, 20, cycle % 2 == 1);
        for _ in 0..30 {
            slots += 1;
            if let Some(r) = e.begin(&mut f) {
                deepens += usize::from(r.kind == Kind::Deepen);
                p.run(&mut e, &f, &r);
            }
        }
    }
    p.check(&e);
    assert!(deepens <= 4 + slots / 10, "{deepens} deepens in {slots} slots");
    assert!(deepens >= slots / 10 / 2, "{deepens} deepens in {slots} slots");
    // Waiting for budget is not busy, so an idle display can power off.
    f.set(10, 20, true);
    while e.begin(&mut f).map(|r| p.run(&mut e, &f, &r)).is_some() {}
    assert!(!e.busy() || e.boosts_of(10, 20) == 4);
}

/// A clean refresh shakes settled white only, moves no charge, and the
/// next refresh rewrites every pair.
#[test]
fn clean_shakes_settled_white_without_drive() {
    let mut e = engine();
    let mut p = Panel::new();
    let mut f = Box::new(Frame::white());
    f.fill_rect(20, 30, 50, 40, true);
    settle(&mut e, &mut p, &mut *f);
    f.fill_rect(20, 30, 50, 40, false);
    f.fill_rect(100, 100, 10, 10, true);
    // Mid-transition: only pixels at white are coded.
    let r = e.begin(&mut *f).unwrap();
    p.run(&mut e, &*f, &r);
    let r = e.begin_clean();
    assert_eq!(r.kind, Kind::Clean);
    p.run(&mut e, &*f, &r);
    e.ram_lost();
    p.check(&e);
    let white_coded = |x: usize, y: usize| {
        let i = y * ROW_BYTES + x / 8;
        let m = 0x80 >> (x % 8);
        // After the bank swap the planes are exchanged; both are 1 either way.
        p.old[i] & m != 0 && p.new[i] & m != 0
    };
    assert!(white_coded(5, 5));
    assert!(!white_coded(25, 35), "pixel still leaving black");
    assert!(!white_coded(105, 105), "pixel on its way to black");
    let r = e.begin(&mut *f).unwrap();
    assert_ne!(r.kind, Kind::Clean);
    assert_eq!(r.rewrite.len(), PAIRS);
    p.run(&mut e, &*f, &r);
    settle(&mut e, &mut p, &mut *f);
    p.check(&e);
}

/// After `clean_after` of motion, the settled image gets `clean_shakes`
/// clean refreshes (settled white only), then deepening; a change in the
/// middle interrupts the clean, which starts over once settled again.
#[test]
fn automatic_clean_after_motion() {
    let mut e = engine();
    e.clean_after = 500;
    let mut p = Panel::new();
    let mut f = Box::new(Frame::white());
    let run = |e: &mut Engine, p: &mut Panel, f: &mut Frame| -> Vec<Kind> {
        let mut kinds = Vec::new();
        while let Some(r) = e.begin(f) {
            if r.kind == Kind::Clean {
                p.write(e, &*f, &r.rewrite);
                for y in 0..HEIGHT {
                    for x in 0..WIDTH {
                        let i = y * ROW_BYTES + x / 8;
                        let m = 0x80 >> (x % 8);
                        let coded = p.old[i] & m != 0 && p.new[i] & m != 0;
                        let settled_white = !f.get(x as i32, y as i32) && e.charge(x, y) == 0;
                        assert_eq!(coded, settled_white, "({x},{y})");
                    }
                }
                p.refresh(e, &*f, &r);
            } else {
                p.run(e, &*f, &r);
            }
            kinds.push(r.kind);
            assert!(kinds.len() < 500);
        }
        kinds
    };
    // Motion: a band moving down 4 rows a frame; no clean while it moves.
    for k in 0..40 {
        f.clear(false);
        f.fill_rect(0, 4 * k, WIDTH as i32, 16, true);
        let r = e.begin(&mut *f).unwrap();
        assert_ne!(r.kind, Kind::Clean);
        p.run(&mut e, &*f, &r);
    }
    assert!(e.busy());
    // Settle, then interrupt the clean after three shakes.
    let mut kinds = Vec::new();
    while kinds.iter().filter(|k| **k == Kind::Clean).count() < 3 {
        let r = e.begin(&mut *f).unwrap();
        p.run(&mut e, &*f, &r);
        kinds.push(r.kind);
    }
    assert!(kinds.iter().all(|k| matches!(k, Kind::Drive | Kind::Clean)));
    f.fill_rect(100, 100, 20, 20, true);
    let r = e.begin(&mut *f).unwrap();
    assert_eq!(r.kind, Kind::Drive);
    assert_eq!(r.rewrite.len(), PAIRS, "clean codes replaced everywhere");
    p.run(&mut e, &*f, &r);
    let kinds = run(&mut e, &mut p, &mut f);
    let first = kinds.iter().position(|k| *k == Kind::Clean).unwrap();
    assert!(kinds[..first].iter().all(|k| *k == Kind::Drive));
    assert!(kinds[first..first + 8].iter().all(|k| *k == Kind::Clean));
    assert!(kinds[first + 8..].iter().all(|k| *k == Kind::Deepen));
    assert!(kinds.len() > first + 8, "deepening follows");
    p.check(&e);
    assert!(!e.busy());
    // Without enough new motion there is no second clean.
    e.clean_after = 48_000;
    f.fill_rect(100, 100, 20, 20, false);
    let kinds = run(&mut e, &mut p, &mut f);
    assert!(!kinds.contains(&Kind::Clean));
    p.check(&e);
}

/// 1-bit random content with deepening for every preset's black rung (the
/// kernels specialized on it) and a generic one: the physical net drive
/// always matches the engine, and white ends at zero.
#[test]
fn random_mono_content_every_black_rung() {
    random_mono(None);
}

#[test]
fn random_mono_content_every_black_rung_in_motion() {
    for slots in [1, 4, 255] {
        random_mono(Some(slots));
    }
}

fn random_mono(motion: Option<u8>) {
    for black in [21, 12, 8, 24, 17] {
        let ladder = Ladder { light: 2, dark: 5, black, light_tilt: 0, dark_tilt: 0 };
        let mut e = Box::new(Engine::new(ladder));
        e.sync(&mut Frame::white());
        e.boosts = 10.min(31 - black);
        if let Some(slots) = motion {
            in_motion(&mut e, slots);
            e.boost_units = 1 + black % 5;
        }
        let mut rng = Rng(0x2545f4914f6cdd1d ^ u64::from(black));
        let mut p = Panel::new();
        let mut f = Box::new(Frame::white());
        for _ in 0..150 {
            for _ in 0..rng.below(4) {
                let (x, y) = (rng.below(240) - 20, rng.below(320) - 20);
                let (w, h) = (rng.below(120), rng.below(90));
                f.fill_rect(x, y, w, h, rng.below(2) == 0);
            }
            let n = match rng.below(8) {
                0 => 200,
                1..=3 => 1,
                _ => 1 + rng.below(6),
            };
            for _ in 0..n {
                match e.begin(&mut *f) {
                    Some(r) => {
                        p.run(&mut e, &*f, &r);
                    }
                    None => {
                        let idle = e.take_idle_rewrite();
                        p.write(&mut e, &*f, &idle);
                        break;
                    }
                }
            }
            assert!(p.peak <= 31 + 3 * 15, "black {black}");
        }
        p.check(&e);
        f.clear(false);
        settle(&mut e, &mut p, &mut *f);
        p.check(&e);
        assert!(p.net.iter().all(|&n| n == 0), "black {black}: white panel must have zero net drive");
    }
}

/// Full pages that come and go are followed by an automatic clean every few
/// changes, not each time; a small deepened block is not.
#[test]
fn automatic_clean_after_several_deep_pages() {
    let mut e = engine();
    let mut p = Panel::new();
    let mut f = Box::new(Frame::white());
    let kinds = |e: &mut Engine, p: &mut Panel, f: &mut Frame| -> Vec<Kind> {
        let mut v = Vec::new();
        while let Some(r) = e.begin(f) {
            p.run(e, &*f, &r);
            v.push(r.kind);
            assert!(v.len() < 500);
        }
        v
    };
    // Small block: deepened, turned white, no clean.
    f.fill_rect(100, 100, 20, 20, true);
    assert!(kinds(&mut e, &mut p, &mut f).contains(&Kind::Deepen));
    f.clear(false);
    let k = kinds(&mut e, &mut p, &mut f);
    assert!(k.contains(&Kind::Undo) && !k.contains(&Kind::Clean));
    // Full pages of stripes (every row pair holds black), deepened, then
    // turned white.
    let mut quiet = 0;
    let k = loop {
        for y in (0..HEIGHT as i32).step_by(2) {
            f.fill_rect(0, y, WIDTH as i32, 1, true);
        }
        let mut k = kinds(&mut e, &mut p, &mut f);
        f.clear(false);
        k.extend(kinds(&mut e, &mut p, &mut f));
        if k.contains(&Kind::Clean) {
            break k;
        }
        quiet += 1;
        assert!(quiet < 10);
    };
    assert!((2..=5).contains(&quiet), "{quiet} pages without a clean");
    assert_eq!(k.iter().filter(|k| **k == Kind::Clean).count(), 8);
    p.check(&e);
}

/// Words of a 1-bit image given directly (only `levels` is used).
struct Words(Vec<u32>);
impl Image for Words {
    fn levels(&self, w: usize) -> (u32, u32) {
        (self.0[w], self.0[w])
    }
    fn changes(&self) -> PairSet {
        PairSet::EMPTY
    }
    fn clear_changes(&mut self) {}
    fn mark_all_changed(&mut self) {}
    fn has_gray(&self) -> bool {
        false
    }
    fn planes(&self) -> (&[u32; crate::frame::WORDS], &[u32; crate::frame::WORDS]) {
        let p = self.0.as_slice().try_into().unwrap();
        (p, p)
    }
    fn mono_byte(&self, _: usize) -> u8 {
        0
    }
}

/// The 1-bit undo commit (uniform-target shortcuts and the specialized
/// rungs included) matches the per-pixel definition on random charges.
#[test]
fn undo_commit_matches_per_pixel_definition() {
    let mut rng = Rng(0x853c49e6748fea9b);
    for black in [21u8, 12, 8, 24] {
        let k = Consts::new(planes_of(black), planes_of(31), [0; 20]);
        for _ in 0..300 {
            // Charges 0..=31 per pixel, biased to 0, black, and deep values.
            let mut ch = [[0u8; 32]; PAIR_WORDS];
            let mut img = vec![0u32; crate::frame::WORDS];
            // A third of the pairs turn white as a whole (a kernel of its own).
            let all_white = rng.below(3) == 0;
            for (i, word) in ch.iter_mut().enumerate() {
                let mode = if all_white { 1 } else { rng.below(4) };
                img[i] = match mode {
                    0 => 0,
                    1 => u32::MAX,
                    _ => rng.next() ^ (rng.next() << 16),
                };
                for q in word.iter_mut() {
                    *q = match rng.below(4) {
                        0 => 0,
                        1 => black,
                        2 => black + 1 + rng.below(u32::from(31 - black)) as u8,
                        _ => rng.below(32) as u8,
                    };
                }
            }
            let mut c = [[0u32; 5]; PAIR_WORDS];
            for (i, word) in ch.iter().enumerate() {
                for (b, &q) in word.iter().enumerate() {
                    for j in 0..5 {
                        c[i][j] |= u32::from(q >> j & 1) << b;
                    }
                }
            }
            let img = Words(img);
            // Stepped with the NEW codes written (as when fused with
            // encoding) and without; both must agree.
            let mut c2 = c;
            let mut codes = [0u32; PAIR_WORDS];
            let (changed, scan) = by_black!(false, black, K => step_mode::<MODE_UNDO_DEEP, K, 0, true, false>(&k.kmask, &k.klimit, &img, 0, &mut c, &mut codes));
            let (changed2, scan2) = by_black!(false, black, K => step_mode::<MODE_UNDO_DEEP, K, 0, false, false>(&k.kmask, &k.klimit, &img, 0, &mut c2, &mut [0; PAIR_WORDS]));
            assert_eq!(c, c2);
            assert_eq!(
                (changed, scan.undo, scan.deep, scan.moving, scan.undid),
                (changed2, scan2.undo, scan2.deep, scan2.moving, scan2.undid)
            );
            // Reference, pixel by pixel.
            let (mut r_changed, mut r_undo, mut r_deep, mut r_moving, mut r_undid) = (false, false, false, 0u32, false);
            for (i, word) in ch.iter().enumerate() {
                for (b, &q) in word.iter().enumerate() {
                    let white = img.0[i] >> b & 1 != 0;
                    let (up, undo) = (!white && q < black, white && q > black);
                    assert_eq!(codes[i] >> b & 1 == 0, up, "black pulse, black {black} word {i} bit {b}");
                    let q2 = if up {
                        q + 1
                    } else if undo {
                        q - 1
                    } else {
                        q
                    };
                    let (up2, undo2) = (!white && q2 < black, white && q2 > black);
                    r_changed |= up != up2 || undo != undo2;
                    r_undid |= undo;
                    r_undo |= undo2;
                    r_deep |= q2 > black;
                    if up2 || (white && q2 != 0 && q2 <= black) {
                        r_moving |= 1 << i;
                    }
                    let got: u8 = (0..5).map(|j| ((c[i][j] >> b & 1) as u8) << j).sum();
                    assert_eq!(got, q2, "black {black} word {i} bit {b}: {q} white {white}");
                }
            }
            assert_eq!(
                (changed, scan.undo, scan.deep, scan.moving, scan.undid),
                (r_changed, r_undo, r_deep, r_moving, r_undid),
                "black {black}"
            );
        }
    }
}

#[test]
fn changes_beside_deep_black_need_no_undo() {
    // Deep black that stays black while the rest of its row pairs keeps
    // changing (text typed next to a deepened block): every refresh drives,
    // none is spent on an Undo with nothing to give back.
    let mut e = engine();
    let mut p = Panel::new();
    let mut f = Frame::white();
    f.fill_rect(0, 0, 40, 320, true);
    settle(&mut e, &mut p, &mut f);
    let depth = e.boosts_of(10, 100);
    assert!(depth > 0);
    for step in 0..20 {
        f.fill_rect(60, 0, 180, 320, false);
        f.fill_rect(60 + (step % 4) * 40, 0, 30, 320, true);
        let r = e.begin(&mut f).expect("the change is driven");
        assert_eq!(r.kind, Kind::Drive, "step {step}");
        p.run(&mut e, &f, &r);
        p.check(&e);
    }
    assert_eq!(e.boosts_of(10, 100), depth, "the block keeps its depth");
}

#[test]
fn deep_scan_matches_per_pixel_definition() {
    let mut rng = Rng(0x2545f4914f6cdd1d);
    for black in [21u8, 12, 8, 24] {
        for _ in 0..2000 {
            // Mostly settled pairs with a rare pixel off target, so that
            // both early exits and full scans happen.
            let mut ch = [[0u8; 32]; PAIR_WORDS];
            let mut img = vec![0u32; crate::frame::WORDS];
            for (i, word) in ch.iter_mut().enumerate() {
                img[i] = match rng.below(3) {
                    0 => 0,
                    1 => u32::MAX,
                    _ => rng.next(),
                };
                for (b, q) in word.iter_mut().enumerate() {
                    let white = img[i] >> b & 1 != 0;
                    *q = match (white, rng.below(64)) {
                        (true, 0) => 1 + rng.below(31) as u8,
                        (true, _) => 0,
                        (false, 0) => rng.below(u32::from(black)) as u8,
                        (false, _) => black + rng.below(u32::from(32 - black)) as u8,
                    };
                }
            }
            let mut c = [[0u32; 5]; PAIR_WORDS];
            for (i, word) in ch.iter().enumerate() {
                for (b, &q) in word.iter().enumerate() {
                    for j in 0..5 {
                        c[i][j] |= u32::from(q >> j & 1) << b;
                    }
                }
            }
            let img = Words(img);
            let got = by_black!(false, black, K => deep_touched::<K>(&planes_of(black), &img, 0, &c));
            let (mut touched, mut undo) = (false, false);
            for (i, word) in ch.iter().enumerate() {
                for (b, &q) in word.iter().enumerate() {
                    let white = img.0[i] >> b & 1 != 0;
                    touched |= if white { q != 0 } else { q < black };
                    undo |= white && q > black;
                }
            }
            assert_eq!(got, (touched, undo), "black {black}");
        }
    }
}

/// A random 1-bit pair for kernel tests: targets uniform or mixed per word,
/// charges biased to 0, black − 1, black, and (with `deep`) above black.
fn random_pair(rng: &mut Rng, black: u8, deep: bool) -> ([[u32; 5]; PAIR_WORDS], Words) {
    let mut c = [[0u32; 5]; PAIR_WORDS];
    let mut img = vec![0u32; crate::frame::WORDS];
    for (i, word) in c.iter_mut().enumerate() {
        img[i] = match rng.below(4) {
            0 => 0,
            1 => u32::MAX,
            _ => rng.next(),
        };
        for b in 0..32 {
            let q = match rng.below(if deep { 5 } else { 4 }) {
                0 => 0,
                1 => black - 1,
                2 => black,
                3 => rng.below(u32::from(black) + 1) as u8,
                _ => black + 1 + rng.below(u32::from(31 - black)) as u8,
            };
            for (j, plane) in word.iter_mut().enumerate() {
                *plane |= u32::from(q >> j & 1) << b;
            }
        }
    }
    (c, Words(img))
}

#[test]
fn drive_halves_match_whole_step() {
    let mut rng = Rng(0x9e3779b97f4a7c15);
    for black in [21u8, 12, 8, 24] {
        let kmask = planes_of(black);
        for _ in 0..500 {
            for deep in [false, true] {
                let (c0, img) = random_pair(&mut rng, black, deep);
                // Whole pair, as the commit steps it.
                let mut whole = c0;
                let mut codes = [0u32; PAIR_WORDS];
                let (a1, m1) = by_black!(false, black, K => if deep {
                    step_flat::<false, true, false, K, true>(&kmask, &[0; 20], &img, 0, &mut whole, &mut codes, u32::MAX)
                } else {
                    step_flat::<false, true, false, K, false>(&kmask, &[0; 20], &img, 0, &mut whole, &mut codes, u32::MAX)
                });
                // Halves, as the OLD and NEW passes step it.
                let mut halves = c0;
                let (mut old, mut new) = ([0u32; PAIR_WORDS], [0u32; PAIR_WORDS]);
                let (aw, mw) = by_black!(false, black, K => if deep {
                    drive_white::<false, K, true>(&kmask, &img, 0, &mut halves, &mut old)
                } else {
                    drive_white::<false, 0, false>(&kmask, &img, 0, &mut halves, &mut old)
                });
                let (ab, mb) = by_black!(false, black, K => if deep {
                    drive_black::<false, true, K, true, false>(&kmask, &img, 0, &mut halves, &mut new)
                } else {
                    drive_black::<false, true, K, false, false>(&kmask, &img, 0, &mut halves, &mut new)
                });
                assert_eq!(halves, whole, "black {black} deep {deep}");
                assert_eq!(new, codes, "NEW codes, black {black} deep {deep}");
                assert_eq!((aw | ab, mw | mb), (a1, m1), "black {black} deep {deep}");
                // OLD codes: white drive of the non-deep white pixels.
                for i in 0..PAIR_WORDS {
                    let above = cmp(&c0[i], &kmask).1;
                    let want = img.0[i] & nonzero(&c0[i]) & if deep { !above } else { u32::MAX };
                    assert_eq!(old[i], want, "OLD codes, black {black} deep {deep} word {i}");
                }
            }
        }
    }
}

#[test]
fn undo_halves_match_whole_step() {
    let mut rng = Rng(0xd1b54a32d192ed03);
    for black in [21u8, 12, 8, 24] {
        let k = Consts::new(planes_of(black), planes_of(31), [0; 20]);
        for _ in 0..500 {
            let (c0, img) = random_pair(&mut rng, black, true);
            let mut whole = c0;
            let (changed, scan) = by_black!(false, black, K => step_mode::<MODE_UNDO_DEEP, K, 0, false, false>(&k.kmask, &k.klimit, &img, 0, &mut whole, &mut [0; PAIR_WORDS]));
            let mut halves = c0;
            let (mut old, mut new) = ([0u32; PAIR_WORDS], [0u32; PAIR_WORDS]);
            let w = by_black!(false, black, K => undo_white::<false, K>(&k.kmask, &img, 0, &mut halves, &mut old));
            let (bc, bd, bm) =
                by_black!(false, black, K => undo_black::<false, true, K>(&k.kmask, &img, 0, &mut halves, &mut new));
            assert_eq!(halves, whole, "black {black}");
            assert_eq!(
                (w.changed | bc != 0, w.undo != 0, w.undo | bd != 0, w.moving | bm, w.changed | w.undo != 0),
                (changed, scan.undo, scan.deep, scan.moving, scan.undid),
                "black {black}"
            );
            for i in 0..PAIR_WORDS {
                let (below, above) = cmp(&c0[i], &k.kmask);
                assert_eq!(old[i], img.0[i] & above, "OLD codes, black {black} word {i}");
                assert_eq!(new[i], !(!img.0[i] & below), "NEW codes, black {black} word {i}");
            }
        }
    }
}

/// A gray frame holding only black and white drives exactly like the same
/// 1-bit frame: same refreshes, same codes, same charges. (Gray words of
/// only black and white pixels take the 1-bit paths.)
#[test]
fn gray_frame_of_black_and_white_matches_mono() {
    let (mut em, mut eg) = (engine(), engine());
    for e in [&mut em, &mut eg] {
        e.boosts = 10;
    }
    let mut rng = Rng(0x6a09e667f3bcc909);
    let (mut pm, mut pg) = (Panel::new(), Panel::new());
    let mut f = Box::new(Frame::white());
    let mut g = Box::new(crate::frame::GrayFrame::white());
    for _ in 0..80 {
        for _ in 0..rng.below(4) {
            let (x, y) = (rng.below(240) - 20, rng.below(320) - 20);
            let (w, h) = (rng.below(120), rng.below(90));
            let black = rng.below(2) == 0;
            f.fill_rect(x, y, w, h, black);
            g.fill_rect(x, y, w, h, if black { 0 } else { 3 });
        }
        let n = match rng.below(8) {
            0 => 200,
            1..=3 => 1,
            _ => 1 + rng.below(6),
        };
        for _ in 0..n {
            let (rm, rg) = (em.begin(&mut *f), eg.begin(&mut *g));
            match (rm, rg) {
                (Some(rm), Some(rg)) => {
                    assert_eq!(
                        (rm.kind, rm.first_row, rm.last_row, rm.first_col, rm.last_col),
                        (rg.kind, rg.first_row, rg.last_row, rg.first_col, rg.last_col)
                    );
                    pm.run(&mut em, &*f, &rm);
                    pg.run(&mut eg, &*g, &rg);
                    assert!(pm.old == pg.old && pm.new == pg.new, "codes differ after {} refreshes", pm.refreshes);
                }
                (None, None) => break,
                (rm, rg) => panic!("plans differ: {:?} / {:?}", rm.map(|r| r.kind), rg.map(|r| r.kind)),
            }
        }
        for y in (0..HEIGHT).step_by(3) {
            for x in 0..WIDTH {
                assert_eq!(em.charge(x, y), eg.charge(x, y), "charge at ({x},{y})");
            }
        }
    }
    pg.check(&eg);
}

/// Random four-level content, interrupted and settled, with deepening:
/// the account matches the panel's net drive and every settled pixel
/// holds its level's rung (black at least the black rung).
#[test]
fn random_gray_content_settles_balanced() {
    random_gray(false);
}

/// [`random_gray_content_settles_balanced`] with the upload order of
/// `FastDisplay` (`encode_reversed`, bottom chunk first).
#[test]
fn random_gray_content_settles_balanced_reversed() {
    random_gray(true);
}

/// [`random_gray_content_settles_balanced`] with the 30 FPS preset's
/// tilted ladder: every band settles on its own rungs.
#[test]
fn random_gray_content_settles_on_tilted_rungs() {
    random_gray_with(crate::Preset::FPS30.ladder, true, None);
}

#[test]
fn random_gray_content_settles_balanced_in_motion() {
    for slots in [1, 4, 255] {
        random_gray_with(LADDER, false, Some(slots));
        random_gray_with(crate::Preset::FPS30.ladder, true, Some(slots));
    }
}

fn random_gray(reversed: bool) {
    random_gray_with(LADDER, reversed, None);
}

fn random_gray_with(ladder: Ladder, reversed: bool, motion: Option<u8>) {
    let mut e = Box::new(Engine::new(ladder));
    e.sync(&mut Frame::white());
    e.boosts = 10;
    if let Some(slots) = motion {
        in_motion(&mut e, slots);
    }
    let mut rng = Rng(0xbb67ae8584caa73b);
    let mut p = Panel::new();
    p.reversed = reversed;
    let mut g = Box::new(GrayFrame::white());
    for round in 0..60 {
        for _ in 0..rng.below(4) {
            let (x, y) = (rng.below(240) - 20, rng.below(320) - 20);
            let (w, h) = (rng.below(120), rng.below(90));
            g.fill_rect(x, y, w, h, rng.below(4) as u8);
        }
        let n = match rng.below(8) {
            0 => 200,
            1..=3 => 1,
            _ => 1 + rng.below(6),
        };
        for _ in 0..n {
            match e.begin(&mut *g) {
                Some(r) => {
                    p.run(&mut e, &*g, &r);
                }
                None => break,
            }
        }
        if round % 10 == 9 {
            settle(&mut e, &mut p, &mut *g);
            for y in (0..HEIGHT).step_by(2) {
                for x in 0..WIDTH {
                    let c = e.charge(x, y);
                    let rungs = ladder.band_rungs(y / 2 * BANDS / PAIRS);
                    match g.get(x as i32, y as i32) {
                        0 => assert!(c >= ladder.black, "black at ({x},{y}): {c}"),
                        lv => assert_eq!(c, rungs[usize::from(lv)], "level {lv} at ({x},{y})"),
                    }
                }
            }
        }
    }
    p.check(&e);
}

/// `via_white` keeps white pixels with a gray target white (they climb in
/// the second phase), whitens pixels that must get lighter, and lets black
/// targets and pixels already on a lower gray rung go straight on.
#[test]
fn via_white_holds_gray_targets_at_white() {
    let mut e = engine();
    e.boosts = 0;
    let mut p = Panel::new();
    let mut g = Box::new(GrayFrame::white());
    g.fill_rect(0, 0, 32, 2, 2);
    g.fill_rect(32, 0, 32, 2, 0);
    settle(&mut e, &mut p, &mut *g);
    // Light gray → dark gray, black → dark gray, white → dark gray and black.
    g.fill_rect(0, 0, 64, 2, 1);
    g.fill_rect(64, 0, 32, 2, 1);
    g.fill_rect(96, 0, 32, 2, 0);
    let mut out = Box::new(GrayFrame::white());
    e.via_white(&*g, &mut out);
    assert_eq!([out.get(0, 0), out.get(40, 0), out.get(70, 0), out.get(100, 0)], [1, 3, 3, 0]);
}

/// A page change: some deep black stays, some new black appears, and the
/// automatic clean follows. Only white pixels may be shaken.
#[test]
fn automatic_clean_leaves_deep_black_alone() {
    let (mut e, mut panel, mut img) = (engine(), Panel::new(), Frame::white());
    e.sync(&mut img);
    e.clean_after = 1;
    img.fill_rect(0, 0, 200, 40, true);
    settle(&mut e, &mut panel, &mut img);
    img.fill_rect(20, 20, 200, 200, true);
    img.fill_rect(100, 0, 20, 300, false);
    settle(&mut e, &mut panel, &mut img);
    panel.check(&e);
}

/// Only these rungs have kernels in instruction RAM: a 30 FPS preset that
/// drifts away from them would fall back to the slow path in flash.
#[test]
fn compiled_rungs_are_the_30_fps_preset() {
    let p = crate::Preset::FPS30;
    assert_eq!(p.ladder.black, HOT_BLACK);
    assert_eq!(p.ladder.black + p.boosts, HOT_LIMIT);
}

/// The self test must not depend on what the frame showed before, or its
/// checksums cannot be compared between the PC and the device.
#[cfg(feature = "selftest")]
#[test]
fn selftest_ignores_the_frame_it_is_given() {
    let run = |mut f: Box<Frame>| {
        let mut v = Vec::new();
        crate::selftest::run(&mut engine(), &mut f, |n, r, k, a, b| v.push((n, r, k, a, b)));
        v
    };
    let mut used = Box::new(Frame::white());
    used.fill_rect(30, 40, 100, 90, true);
    used.clear_changes();
    let sums = run(Box::default());
    assert!(sums.len() > 100);
    assert_eq!(sums, run(used));
}

/// What the panel saw of a picture that starts to scroll after a rest: a
/// refresh for every picture, none of them long, and at the end no drive
/// left. Black that stays black is not touched.
#[test]
fn scrolling_after_a_rest_needs_no_long_refresh() {
    for motion in [false, true] {
        let mut e = Box::new(Engine::new(crate::Preset::FPS30.ladder));
        e.sync(&mut Frame::white());
        (e.boosts, e.boost_units) = (8, 4);
        if motion {
            in_motion(&mut e, 4);
        }
        let mut p = Panel::new();
        p.reversed = true;
        let mut f = Box::new(Frame::white());
        let draw = |f: &mut Frame, at: i32| {
            f.clear(false);
            // A bar that stays, and lines that move.
            f.fill_rect(0, 0, 240, 20, true);
            for i in 0..8 {
                f.fill_rect(10, 30 + i * 30 + at, 200, 9, true);
            }
        };
        draw(&mut f, 0);
        settle(&mut e, &mut p, &mut *f);
        assert_eq!((e.boosts_of(5, 5), e.boosts_of(20, 35)), (8, 8));
        let mut long = 0;
        for at in 2..=41 {
            draw(&mut f, at / 2 * 3);
            let r = e.begin(&mut *f).unwrap();
            long += u32::from(r.kind != Kind::Drive);
            p.run(&mut e, &*f, &r);
            assert_eq!(e.boosts_of(5, 5), 8);
            p.check(&e);
        }
        assert_eq!(long > 0, !motion, "{long}");
        settle(&mut e, &mut p, &mut *f);
        assert_eq!((e.boosts_of(5, 5), e.boosts_of(20, 95)), (8, 8));
        f.clear(false);
        settle(&mut e, &mut p, &mut *f);
        assert!(p.net.iter().all(|&n| n == 0));
    }
}

/// A pixel changes its mind at every point of the four refreshes in which it
/// gives a boost back, to black, to grey and back again: its drive is
/// accounted after every refresh, a boost is always given back whole, and
/// neighbours that stay black never move.
#[test]
fn a_giver_may_change_its_mind() {
    for back in 1..=12 {
        for level in [0, 1, 2] {
            for again in 1..=6 {
                let mut e = Box::new(Engine::new(crate::Preset::FPS30.ladder));
                e.sync(&mut Frame::white());
                (e.boosts, e.boost_units) = (8, 4);
                in_motion(&mut e, 8);
                let mut p = Panel::new();
                p.reversed = true;
                let mut g = Box::new(GrayFrame::white());
                g.fill_rect(0, 0, 64, 4, 0);
                settle(&mut e, &mut p, &mut *g);
                let mut go = |g: &mut GrayFrame, n: i32| {
                    for _ in 0..n {
                        if let Some(r) = e.begin(g) {
                            p.run(&mut e, &*g, &r);
                        }
                        for (x, y) in (0..256).map(|i| (i % 64, i / 64)) {
                            assert_eq!(p.net[y * WIDTH + x], e.net_drive(x, y) as i32, "({x},{y})");
                        }
                        assert_eq!(e.boosts_of(40, 0), 8);
                    }
                };
                g.fill_rect(0, 0, 32, 4, 3);
                go(&mut g, back);
                g.fill_rect(0, 0, 32, 4, level);
                go(&mut g, again);
                g.fill_rect(0, 0, 32, 4, 3);
                go(&mut g, 100);
                assert!(p.net[..32].iter().all(|n| *n == 0));
            }
        }
    }
}

/// Strides, short refreshes and boosts in any order, with pictures that
/// change and strides that are switched while pixels are half way: every
/// pixel's drive is accounted, black gets no more than its boosts, and
/// white ends with none.
#[test]
fn random_content_with_strides_stays_dc_balanced() {
    for (seed, up) in [(1, 4), (2, 8), (3, 12), (4, 20), (5, 12)] {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15 ^ seed);
        let mut e = Box::new(Engine::new(crate::Preset::FPS30.ladder));
        e.sync(&mut Frame::white());
        (e.boosts, e.boost_units) = (if seed == 5 { 2 } else { 8 }, 4);
        in_motion(&mut e, 8);
        let most = i32::from(e.ladder().black + e.boosts * 4);
        let mut p = Panel::new();
        p.reversed = seed % 2 == 0;
        let mut f = Box::new(Frame::white());
        let mut strides = 0;
        for step in 0..150 {
            if rng.below(12) == 0 {
                e.stride = if rng.below(3) == 0 { None } else { Some(up) };
            }
            if rng.below(3) > 0 {
                for _ in 0..rng.below(6) {
                    let (x, y) = (rng.below(240), rng.below(320));
                    f.fill_rect(x, y, 1 + rng.below(90), 1 + rng.below(60), rng.below(2) == 0);
                }
            }
            for _ in 0..rng.below(if step % 20 == 0 { 60 } else { 3 }) {
                let Some(r) = e.begin(&mut *f) else { continue };
                strides += u32::from(r.kind == Kind::Stride);
                p.run(&mut e, &*f, &r);
            }
            p.check(&e);
        }
        assert!(strides > 20, "{strides}");
        assert!(p.peak <= most, "{} above {most}", p.peak);
        settle(&mut e, &mut p, &mut *f);
        p.check(&e);
        f.clear(false);
        settle(&mut e, &mut p, &mut *f);
        assert!(p.net.iter().all(|&n| n == 0));
    }
}

/// Black that was boosted, left and came back is driven again at once, on
/// the same grid of charges, and does not wait until it is back at white.
#[test]
fn a_stride_blackens_pixels_that_are_still_deep() {
    let mut e = Box::new(Engine::new(crate::Preset::FPS30.ladder));
    e.sync(&mut Frame::white());
    (e.boosts, e.boost_units, e.stride) = (8, 4, Some(12));
    e.motion_slots = u8::MAX;
    let mut p = Panel::new();
    let mut f = Box::new(Frame::white());
    f.fill_rect(0, 0, 8, 2, true);
    settle(&mut e, &mut p, &mut *f);
    assert_eq!(e.boosts_of(0, 0), 8);
    let mut go = |f: &mut Frame, black: bool, to: u8| {
        f.fill_rect(0, 0, 8, 2, black);
        let r = e.begin(f).unwrap();
        assert_eq!(r.kind, Kind::Stride);
        p.run(&mut e, &*f, &r);
        assert_eq!(e.charge(0, 0), to);
        p.check(&e);
    };
    for to in [27, 26, 25] {
        go(&mut f, false, to);
    }
    go(&mut f, true, 28);
    for to in [27, 26, 25, 24, 23, 22, 21, 20, 16, 12] {
        go(&mut f, false, to);
    }
    go(&mut f, true, 21);
    for to in [20, 16, 12, 8, 4] {
        go(&mut f, false, to);
    }
    go(&mut f, true, 16);
    go(&mut f, false, 12);
}

/// Everything that is not a set of pairs: those are empty in both.
#[test]
fn a_blank_engine_is_a_new_one_after_setting_it_up() {
    let told = |e: &Engine| {
        let a = (e.c, e.moving, e.rungs, e.kmask, e.klimit, e.ladder, e.kind, e.ram_kind, e.boosts, e.boost_units);
        let b = (e.deep_done, e.deepen_refill, e.credit, e.clean_after, e.clean_shakes, e.motion, e.clean_left);
        let c = (e.given, e.giver_words, e.motion_slots, e.still, e.stride);
        std::format!("{a:?} {b:?} {c:?}")
    };
    let mut e = Box::new(Engine::blank());
    let new = Box::new(Engine::new(LADDER));
    assert_ne!(told(&e), told(&new));
    e.set_up(LADDER);
    assert_eq!(told(&e), told(&new));
}

/// A page that stood when the device was switched off, and the next start that
/// goes on from there.
#[test]
fn another_run_goes_on_from_a_page_that_stood() {
    let (mut e, mut panel) = (engine(), Panel::new());
    (e.boosts, e.boost_units) = (4, 1);
    let mut page = Frame::white();
    for y in 40..200 {
        for x in 30..90 {
            page.set(x, y, (x + y) % 3 != 0);
        }
    }
    assert_eq!(e.stands(&page), None, "it is not there yet");
    while let Some(r) = e.begin(&mut page) {
        panel.run(&mut e, &page, &r);
    }
    panel.check(&e);
    let charge = e.stands(&page).expect("all alike in the end");
    assert_eq!(charge, LADDER.black + e.boosts.min(LADDER.max_boosts()));
    assert_eq!(e.stands(&Frame::white()), None, "another page");

    // What lies in the controller's memory is not known any more.
    panel.old.fill(0);
    panel.new.fill(0);
    let mut e = Engine::new(LADDER);
    (e.boosts, e.boost_units) = (4, 1);
    assert!(!e.take_up(&mut page, LADDER.black - 1) && !e.take_up(&mut page, 32));
    assert!(e.take_up(&mut page, charge));
    assert!(e.settled());
    assert!(e.begin(&mut page).is_none(), "nothing to do for the page that is there");
    let mut next = Frame::white();
    for y in 100..300 {
        for x in 60..200 {
            next.set(x, y, x % 5 != 0);
        }
    }
    while let Some(r) = e.begin(&mut next) {
        panel.run(&mut e, &next, &r);
        panel.check(&e);
    }
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let got = panel.net[y * WIDTH + x];
            assert_eq!(got, i32::from(e.charge(x, y)), "{x} {y}");
            assert_eq!(got, if next.get(x as i32, y as i32) { charge.into() } else { 0 }, "{x} {y}");
        }
    }
}
