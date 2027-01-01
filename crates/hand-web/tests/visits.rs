//! Somebody who comes again and again: at other times, after a page that was
//! closed in the middle of anything, and after whatever was tapped. HandOS has
//! to start each time.

use hand_apps::Id;
use hand_apps::services::{Device as _, Feature};
use hand_sim::script;
use hand_ui::{Point, Switch};
use hand_web::device::{Device, Saved, Wish};
use std::collections::BTreeMap;
use std::time::Instant;

type Kept = BTreeMap<(usize, u32), Vec<u8>>;

struct Dice(u64);

impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % n
    }
}

/// What the page does: a picture every 16 ms, and once a second what has
/// changed goes into the store, all of it or nothing.
struct Visit {
    d: Device,
    ms: u64,
    saved: u64,
    used: bool,
}

impl Visit {
    fn new(kept: &Kept, unix: i64, seed: u64) -> Self {
        let mut saved = Saved::default();
        for ((part, piece), bytes) in kept {
            assert!(saved.put(*part, *piece, bytes));
        }
        let t = Instant::now();
        let d = Device::start(saved, 0, unix, "America/New_York").unwrap_or_else(|e| panic!("{seed}: {e}"));
        let mut v = Self { d, ms: 0, saved: 0, used: false };
        for _ in 0..90 {
            v.ms += 16;
            v.d.run(v.ms);
        }
        let took = t.elapsed().as_secs_f32();
        assert!(took < 20., "{seed}: {took} s to start");
        let at = v.d.screen();
        assert!(["Launcher", "Lock", "Alarm"].contains(&&*at), "{seed}: it starts with {at}");
        // Whatever rings, one can get past it. It did lead back to the page of
        // the start, and only erasing everything helped.
        for _ in 0..8 {
            if v.d.screen() != "Alarm" {
                break;
            }
            v.go(1200, &mut Kept::new());
            v.d.key(v.ms, Switch::Enter, true);
            v.go(32, &mut Kept::new());
            v.d.key(v.ms, Switch::Enter, false);
            v.go(300, &mut Kept::new());
        }
        let at = v.d.screen();
        assert!(["Launcher", "Lock"].contains(&&*at), "{seed}: after what rang comes {at}");
        v
    }

    fn go(&mut self, ms: u64, kept: &mut Kept) -> Option<Wish> {
        for _ in 0..ms.div_ceil(16) {
            self.ms += 16;
            self.d.run(self.ms);
            if let Some(w) = self.d.take_wish()
                && w != Wish::Rune
            {
                return Some(w);
            }
            if self.ms - self.saved > 1000 {
                if std::mem::take(&mut self.used) {
                    self.d.hurry();
                }
                self.keep(kept);
            }
        }
        None
    }

    fn keep(&mut self, kept: &mut Kept) {
        self.saved = self.ms;
        kept.extend(self.d.take_changes().into_iter().map(|(a, b, c)| ((a, b), c)));
    }

    fn act(&mut self, dice: &mut Dice, kept: &mut Kept) -> Option<Wish> {
        self.used = true;
        let p = Point::new(dice.below(240) as i32, dice.below(320) as i32);
        if dice.below(6) == 0 {
            // Anywhere, as if somebody had found the way there.
            let id = Id::ALL[dice.below(Id::ALL.len() as u64) as usize];
            let sys = &self.d.sim().stage.sys;
            if sys.built(Feature::App(id)) && !matches!(id, Id::Boot | Id::Crash | Id::Alarm) {
                let name = format!("{id:?}").to_ascii_lowercase();
                _ = script::run(self.d.sim(), &format!("open {name} {}", dice.below(14)), 1);
                return self.go(300, kept);
            }
        }
        match dice.below(10) {
            0..=4 => {
                self.d.fingers(self.ms, vec![p]);
                let w = self.go(40 + dice.below(2) * 700, kept);
                self.d.fingers(self.ms, Vec::new());
                w
            }
            5 => {
                for i in 0..6 {
                    self.d.fingers(self.ms, vec![Point::new(p.x, (p.y - 20 * i).max(0))]);
                    self.go(16, kept);
                }
                self.d.fingers(self.ms, Vec::new());
                None
            }
            n => {
                let k = match n {
                    6 => Switch::Enter,
                    7 => Switch::Letter(b'a' + dice.below(26) as u8),
                    8 => Switch::Space,
                    _ => Switch::Backspace,
                };
                self.d.key(self.ms, k, true);
                self.go(32, kept);
                self.d.key(self.ms, k, false);
                None
            }
        }
        .or_else(|| self.go(dice.below(900), kept))
    }
}

fn visits(seeds: std::ops::Range<u64>) {
    for seed in seeds {
        let (mut dice, mut kept) = (Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1), Kept::new());
        let mut unix = 1_798_760_000;
        for _ in 0..5 {
            let mut v = Visit::new(&kept, unix, seed);
            for _ in 0..dice.below(60) {
                if v.act(&mut dice, &mut kept).is_some() {
                    break;
                }
            }
            // The page is closed: mostly it gets to say a last word.
            if dice.below(4) != 0 {
                v.d.hurry();
                v.keep(&mut kept);
            }
            unix += [5, 600, 30_000, 90_000, 3_000_000][dice.below(5) as usize];
        }
    }
}

#[test]
#[ignore = "takes minutes: FROM=1 TO=400"]
fn many_visits() {
    let n = |name: &str| std::env::var(name).unwrap().parse().unwrap();
    visits(n("FROM")..n("TO"));
}

#[test]
fn whoever_comes_again_finds_it_running_1() {
    visits(1..8);
}

#[test]
fn whoever_comes_again_finds_it_running_2() {
    visits(8..15);
}

#[test]
fn whoever_comes_again_finds_it_running_3() {
    visits(15..22);
}

#[test]
fn whoever_comes_again_finds_it_running_4() {
    visits(22..29);
}
