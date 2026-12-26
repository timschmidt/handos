//! Sound inputs, from the tests of the crates.
use std::path::{Path, PathBuf};

fn crates() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// Files of a folder in `crates`, in the order of their names.
pub fn folder(dir: &str) -> Vec<Vec<u8>> {
    let dir = crates().join(dir);
    let all = std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    let mut all: Vec<_> = all.map(|e| e.expect("a file").path()).filter(|p| p.is_file()).collect();
    all.sort();
    all.iter().map(|p| std::fs::read(p).expect("a file")).collect()
}

/// The stored inputs of a fuzz target.
pub fn corpus(of: &str, target: &str) -> Vec<Vec<u8>> {
    folder(&format!("{of}/tests/corpus/{target}"))
}

pub fn files(names: &[&str]) -> Vec<Vec<u8>> {
    names.iter().map(|n| std::fs::read(crates().join(n)).unwrap_or_else(|e| panic!("{n}: {e}"))).collect()
}

pub fn unhex(s: &str) -> Vec<u8> {
    s.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .filter_map(|p| u8::from_str_radix(str::from_utf8(p).ok()?, 16).ok())
        .collect()
}
