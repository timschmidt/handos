//! The memory of the device by itself: what it gives out never overlaps, keeps
//! its content, and comes back whole.

use hand_rune::heap::Heap;
use std::alloc::Layout;

/// Xorshift: the same numbers each time.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

struct Piece {
    at: *mut u8,
    layout: Layout,
    sign: u8,
}

impl Piece {
    fn check(&self, bytes: usize) {
        // SAFETY: the heap gave it these bytes, and `fill` has written them.
        let all = unsafe { std::slice::from_raw_parts(self.at, bytes) };
        assert!(all.iter().all(|b| *b == self.sign), "somebody wrote into {:?}", self.layout);
    }

    fn fill(&self) {
        // SAFETY: as above.
        unsafe { self.at.write_bytes(self.sign, self.layout.size()) };
    }
}

fn size(d: &mut Dice) -> usize {
    match d.roll(20) {
        0..12 => d.roll(129),
        12..17 => 100 + d.roll(1000),
        17..19 => 4000 + d.roll(9000),
        _ => d.roll(60_000),
    }
}

#[test]
fn pieces_never_meet_and_all_comes_back() {
    for (seed, bytes) in [(1, 1_000_001), (2, 300_000), (3, 70_000), (4, 2_000_000), (5, 9000)] {
        let mut block = vec![0_u64; bytes / 8 + 1];
        let mut heap = Heap::new();
        // SAFETY: the block lives as long as the heap is used.
        unsafe { heap.start(block.as_mut_ptr().cast::<u8>().wrapping_add(seed % 5), bytes - 8) };
        let (begin, end) = (block.as_ptr() as usize, block.as_ptr() as usize + bytes);
        let mut d = Dice(seed as u64 * 0x9E37_79B9);
        let mut all: Vec<Piece> = Vec::new();
        let (all_free, mut refused) = (heap.free(), 0);
        for step in 0..120_000 {
            // It fills up, and empties again.
            let more = if step / 20_000 % 2 == 0 { 6 } else { 3 };
            match d.roll(10) {
                n if n < more || all.is_empty() => {
                    let layout = Layout::from_size_align(size(&mut d).max(1), 1 << d.roll(6)).unwrap();
                    // SAFETY: the rules of an allocator are kept here and below.
                    let at = unsafe { heap.take(layout) };
                    if at.is_null() {
                        refused += 1;
                        continue;
                    }
                    assert!(at as usize >= begin && at as usize + layout.size() <= end);
                    assert_eq!(at as usize % layout.align(), 0);
                    all.push(Piece { at, layout, sign: step as u8 });
                    all.last().unwrap().fill();
                }
                9 => {
                    let i = d.roll(all.len());
                    let p = &mut all[i];
                    let now = size(&mut d).max(1);
                    let at = unsafe { heap.change(p.at, p.layout, now) };
                    if at.is_null() {
                        refused += 1;
                    } else {
                        let before = p.layout.size();
                        p.at = at;
                        p.layout = Layout::from_size_align(now, p.layout.align()).unwrap();
                        p.check(before.min(now));
                        p.fill();
                    }
                    p.check(p.layout.size());
                }
                _ => {
                    let p = all.swap_remove(d.roll(all.len()));
                    p.check(p.layout.size());
                    unsafe { heap.give(p.at, p.layout) };
                }
            }
            assert!(heap.free() <= all_free);
        }
        for p in all {
            p.check(p.layout.size());
            unsafe { heap.give(p.at, p.layout) };
        }
        // `rlsf` keeps 16 to 64 bytes of each part for itself.
        assert!(all_free - heap.free() < 8 * 1024, "{} of {all_free}", heap.free());
        assert!(refused > 0 || bytes > 1_500_000);
    }
}
