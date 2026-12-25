//! Damaged `otpauth://` addresses: every stored seed cut and changed at every byte, through the fuzz body,
//! whose checks are in `fuzz/src/lib.rs`.

use hand_testkit::adversarial::{seeds, sweep};

#[path = "../fuzz/src/lib.rs"]
#[allow(dead_code)]
mod bodies;

#[test]
fn otp_uri_seeds_swept() {
    for (name, s) in seeds("otp_uri") {
        eprintln!("{name}");
        sweep(&s, 0, 64, bodies::otp_uri);
    }
}
