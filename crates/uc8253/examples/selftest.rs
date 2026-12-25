//! The reference checksums: `cargo run --example selftest --features selftest`.
use uc8253::{Engine, Frame, Preset, selftest};

fn main() {
    let mut engine = Box::new(Engine::new(Preset::FPS30.ladder));
    selftest::run(&mut engine, &mut Frame::white(), |n, r, k, a, b| println!("hand_sum {n} {r} {k} {a:08x} {b:08x}"));
}
