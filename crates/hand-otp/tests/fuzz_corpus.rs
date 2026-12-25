//! The stored inputs of the fuzz target, through the body the cargo-fuzz target runs.

#[path = "../fuzz/src/lib.rs"]
mod bodies;
use hand_testkit::replay;

#[test]
fn otp_uri_corpus() {
    assert!(replay::replay("otp_uri", bodies::otp_uri) > 10);
}
