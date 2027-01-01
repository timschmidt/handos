//! The translations of HandOS. `languages/de.po` and the others are what
//! people write; the tables here are made from them at each build, and
//! `hand-words` reads them. The firmware does not use this crate: its tables
//! lie beside Rune in flash, where `cargo xtask` puts them.

#![forbid(unsafe_code)]

#[cfg(feature = "make")]
pub mod make;

/// Each language: its two letters, which name its file, and the table.
pub static TABLES: [(&str, &[u8]); 2] = [
    ("de", include_bytes!(concat!(env!("OUT_DIR"), "/de.words"))),
    ("fr", include_bytes!(concat!(env!("OUT_DIR"), "/fr.words"))),
];

/// The table of a language.
#[must_use]
pub fn table(code: &str) -> Option<&'static [u8]> {
    TABLES.iter().find(|t| t.0 == code).map(|t| t.1)
}
