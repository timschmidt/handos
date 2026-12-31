//! A build without `any-rate` runs the 30 FPS preset and refuses the others:
//! `cargo test -p uc8253 --no-default-features --test one_rate`.
#![cfg(not(feature = "any-rate"))]

use uc8253::{Engine, Preset};

#[test]
fn only_the_fastest_preset_runs() {
    assert!(Preset::FPS30.ladder.runs());
    let mut engine = Engine::new(Preset::FPS30.ladder);
    for p in [Preset::FPS20, Preset::FPS15] {
        assert!(!p.ladder.runs());
        assert!(!engine.set_ladder(p.ladder));
        assert_eq!(engine.ladder(), Preset::FPS30.ladder);
    }
    assert!(engine.set_ladder(Preset::FPS30.ladder));
}

#[test]
#[should_panic(expected = "any-rate")]
fn no_engine_begins_with_another() {
    _ = Engine::new(Preset::FPS15.ladder);
}
