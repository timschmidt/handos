//! The committed inputs of the fuzz targets, replayed on stable.

#[path = "../fuzz/src/lib.rs"]
mod bodies;

use hand_testkit::replay::replay;

#[test]
fn corpus() {
    assert!(replay("meta", bodies::meta) > 20);
    assert!(replay("lyrics", bodies::lyrics) > 20);
}
