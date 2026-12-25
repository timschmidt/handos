//! Runs the scheduler without a panel and reports a checksum of everything it
//! would send. The same sequence on the PC and on a target must give the same
//! lines; a difference means that the target's compiler broke the kernels.

use crate::Preset;
use crate::engine::{Engine, Plane};
use crate::frame::{Frame, Image, PAIR_WORDS, PAIRS};

/// Refreshes simulated per scene: enough to drive, undo and deepen.
const REFRESHES: u32 = 60;

fn mix(h: u32, w: u32) -> u32 {
    (h ^ w).wrapping_mul(0x0100_0193).rotate_left(5)
}

fn scene(frame: &mut Frame, n: u32) {
    let mut seed = 0x9e37_79b9u32.wrapping_mul(n + 1);
    let mut next = |limit: i32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed % limit as u32) as i32
    };
    frame.clear(n == 0);
    if n > 0 {
        for _ in 0..60 {
            let (x, y, w, h) = (next(240), next(320), next(70), next(40));
            frame.fill_rect(x, y, w, h, next(3) > 0);
        }
    }
}

/// Call `report(scene, refresh, kind, old, new)` with the checksums of both
/// planes for every refresh.
pub fn run(engine: &mut Engine, frame: &mut Frame, mut report: impl FnMut(u32, u32, u32, u32, u32)) {
    let mut out = [0u32; 4 * PAIR_WORDS];
    // The numbers HandOS runs with, so the compiled-in kernels are tested.
    (engine.boosts, engine.boost_units) = (Preset::FPS30.boosts, Preset::FPS30.boost_units);
    // Whatever the frame held before must not matter.
    frame.clear(false);
    frame.mark_all_changed();
    for n in 0..6 {
        scene(frame, n);
        for refresh in 0..REFRESHES {
            let Some(r) = engine.begin(frame) else { break };
            let mut sums = [0; 2];
            for (sum, plane) in sums.iter_mut().zip([Plane::Old, Plane::New]) {
                let mut p = 0;
                while p < PAIRS {
                    let mut end = p;
                    while end < PAIRS && end < p + 4 && r.rewrite.contains(end) {
                        end += 1;
                    }
                    if end == p {
                        p += 1;
                        continue;
                    }
                    let words = &mut out[..(end - p) * PAIR_WORDS];
                    engine.encode_reversed(frame, plane, p, words);
                    *sum = words.iter().fold(mix(*sum, p as u32), |h, w| mix(h, *w));
                    p = end;
                }
            }
            engine.commit(frame);
            report(n, refresh, r.kind as u32, sums[0], sums[1]);
        }
    }
}
