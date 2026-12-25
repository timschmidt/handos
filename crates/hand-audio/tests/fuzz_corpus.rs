//! The committed inputs of the fuzz targets, replayed on stable through the
//! same bodies.

#[path = "../fuzz/src/lib.rs"]
mod bodies;

use bodies::targets::{self, TARGETS};
use hand_testkit::{adversarial, replay};

#[test]
fn corpus() {
    let mut n = 0;
    for (name, body) in TARGETS {
        n += replay::replay(name, body);
    }
    assert!(n > 200, "only {n} inputs");
}

/// The codecs' own files also go through the probe and the Ogg readers.
#[test]
fn seeds_through_the_general_targets() {
    for codec in ["wav", "mp3", "flac", "vorbis", "opus"] {
        for (_, seed) in adversarial::seeds(codec) {
            targets::decode_any(&seed);
            targets::probe(&seed[3..]);
            if codec == "vorbis" || codec == "opus" {
                targets::ogg(&seed[2..]);
            }
        }
    }
}
