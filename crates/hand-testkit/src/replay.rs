//! Runs stored fuzz inputs through a fuzz target's body on the stable toolchain, and writes seed files.
use crate::crate_dir;
use std::path::PathBuf;

/// Files of `tests/corpus/<target>/` and `tests/regress/<target>/`,
/// sorted (regression inputs first).
pub fn inputs(target: &str) -> Vec<PathBuf> {
    let mut v = Vec::new();
    for d in ["regress", "corpus"] {
        let dir = crate_dir().join("tests").join(d).join(target);
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|rd| rd.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_file()).collect())
            .unwrap_or_default();
        files.sort();
        v.extend(files);
    }
    v
}

/// Run `body` over every committed input of `target`; returns how many ran.
/// A failing input is named on stderr before it runs (the harness shows it
/// with the panic).
pub fn replay(target: &str, body: impl Fn(&[u8])) -> usize {
    let files = inputs(target);
    for f in &files {
        eprintln!("replay {target}: {}", f.display());
        let data = std::fs::read(f).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
        body(&data);
    }
    files.len()
}

/// With `HANDOS_WRITE_SEEDS=1`: write `seeds` as `tests/corpus/<target>/
/// seed-<name>` (files over 64 KiB are refused). Returns whether it wrote.
pub fn write_seeds(target: &str, seeds: &[(String, Vec<u8>)]) -> bool {
    if std::env::var_os("HANDOS_WRITE_SEEDS").is_none() {
        return false;
    }
    let dir = crate_dir().join("tests").join("corpus").join(target);
    std::fs::create_dir_all(&dir).unwrap();
    for (name, data) in seeds {
        assert!(data.len() <= 64 * 1024, "seed {target}/{name}: {} bytes (limit 64 KiB)", data.len());
        std::fs::write(dir.join(format!("seed-{name}")), data).unwrap();
    }
    eprintln!("wrote {} seeds to {}", seeds.len(), dir.display());
    true
}
