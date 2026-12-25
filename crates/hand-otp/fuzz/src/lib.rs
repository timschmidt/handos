//! Fuzz-target bodies of `hand-otp`, shared by the cargo-fuzz
//! targets in `fuzz_targets/` (nightly) and the stable replay of the
//! committed corpus (`tests/fuzz_corpus.rs`, every `cargo test`).
//!
//! * [`otp_uri`] — `otpauth://` URIs and base32 text as they come from a file on
//!   the card. Oracles: no panic; a parsed entry satisfies the entry
//!   invariants; it survives a round trip through a canonical URI written
//!   from it; base32 encode/decode round-trips.

#![forbid(unsafe_code)]

use hand_otp::entry::{MAX_ACCOUNT, MAX_ISSUER, MAX_PERIOD, MAX_SECRET};
use hand_otp::{Entry, Kind, base32, uri};

/// Characters a URI component may carry unescaped.
fn unreserved(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_' | b'~' | b'@')
}

fn pct(s: &str, out: &mut String) {
    for &c in s.as_bytes() {
        if unreserved(c) {
            out.push(char::from(c));
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
}

/// A canonical `otpauth://` URI for `e` (every field explicit).
pub fn to_uri(e: &Entry) -> String {
    let mut u = String::from("otpauth://");
    u.push_str(match e.kind {
        Kind::Totp { .. } => "totp/",
        Kind::Hotp { .. } => "hotp/",
    });
    // The parser splits the decoded label at its first ':' and trims the
    // account after it; an account with a ':' therefore needs an (empty)
    // prefix, and came from one, so it has no leading space. The issuer
    // parameter takes precedence over the label's.
    if e.account.as_str().contains(':') {
        u.push(':');
    }
    pct(e.account.as_str(), &mut u);
    let mut b32 = [0u8; 128];
    let n = base32::encode(e.secret(), &mut b32).expect("a 64-byte secret fits 128 characters");
    u.push_str("?secret=");
    u.push_str(core::str::from_utf8(&b32[..n]).expect("base32 is ASCII"));
    u.push_str("&issuer=");
    pct(e.issuer.as_str(), &mut u);
    u.push_str("&algorithm=");
    u.push_str(e.alg.name());
    u.push_str(&format!("&digits={}", e.digits));
    match e.kind {
        Kind::Totp { period } => u.push_str(&format!("&period={period}")),
        Kind::Hotp { counter } => u.push_str(&format!("&counter={counter}")),
    }
    u
}

/// The invariants every entry has, however it was made.
pub fn check_entry(e: &Entry) {
    assert!(!e.secret().is_empty() && e.secret().len() <= MAX_SECRET, "secret length {}", e.secret().len());
    assert!((6..=8).contains(&e.digits), "digits {}", e.digits);
    if let Kind::Totp { period } = e.kind {
        assert!((1..=MAX_PERIOD).contains(&period), "period {period}");
    }
    assert!(e.issuer.as_str().len() <= MAX_ISSUER);
    assert!(e.account.as_str().len() <= MAX_ACCOUNT);
    for t in [0, 59, 1_111_111_109, 1_700_000_000, u64::MAX] {
        let c = e.code(t);
        assert_eq!(c.as_bytes().len(), usize::from(e.digits));
        assert!(c.as_bytes().iter().all(u8::is_ascii_digit));
    }
}

/// `otpauth://` parsing and base32 (see the crate docs).
pub fn otp_uri(data: &[u8]) {
    // base32: whatever bytes, encode then decode is the identity.
    let raw = &data[..data.len().min(MAX_SECRET)];
    let mut text = [0u8; 128];
    let n = base32::encode(raw, &mut text).expect("fits");
    let mut back = [0u8; MAX_SECRET];
    let m = base32::decode(&text[..n], &mut back).expect("own encoding decodes");
    assert_eq!(&back[..m], raw);
    // base32: whatever text decodes, re-encoding gives the same bytes.
    let mut out = [0u8; MAX_SECRET];
    if let Ok(k) = base32::decode(data, &mut out) {
        let n = base32::encode(&out[..k], &mut text).expect("fits");
        let mut again = [0u8; MAX_SECRET];
        let m = base32::decode(&text[..n], &mut again).expect("own encoding decodes");
        assert_eq!(&again[..m], &out[..k]);
    }

    let Ok(s) = core::str::from_utf8(data) else { return };
    let Ok(e) = uri::parse(s) else { return };
    check_entry(&e);
    let canon = to_uri(&e);
    match uri::parse(&canon) {
        Ok(e2) => assert_eq!(e2, e, "canonical URI {canon:?} parses differently"),
        Err(err) => panic!("canonical URI {canon:?} of a parsed entry is rejected: {err:?}"),
    }
}
