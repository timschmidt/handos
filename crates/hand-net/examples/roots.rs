//! Makes `src/tls/roots.rs`: `cargo run -p hand-net --example roots`.
//!
//! Before a release: `cargo update -p webpki-root-certs`, then this. A root
//! that Mozilla no longer trusts is not in that crate any more, and this
//! program stops and names it: take it out of `OURS` then. The test
//! `the_list_is_up_to_date` fails as long as the two differ.
use std::fmt::Write;

include!("../src/tls/choose.rs");

fn main() {
    let date = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("clock").as_secs();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/tls/roots.rs");
    // The date stays if nothing else has changed.
    let old = std::fs::read_to_string(path).unwrap_or_default();
    let body = list();
    if old.ends_with(&body) {
        println!("unchanged");
        return;
    }
    let mut out =
        String::from("//! The certificate authorities that are trusted. Made by `examples/roots.rs`; do not edit.\n");
    out += "//!\n//! A choice from Mozilla's list: those behind most public servers. The owner\n";
    out += "//! can add others, see [`Tls::new`](super::Tls::new).\n\n";
    out += "use rustls::pki_types::{Der, TrustAnchor};\n\n";
    out += "/// When this list was made, seconds since 1970.\n";
    writeln!(out, "pub const DATE: u64 = {};\n", date - date % 86_400).expect("a string takes everything");
    std::fs::write(path, out + &body).expect("src/tls/roots.rs");
    println!("{} roots", OURS.len());
}
