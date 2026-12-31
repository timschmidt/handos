//! `cargo xtask reference`: the file of the crate `hand-reference`, from the
//! chapters in `docs/rune/language`, the HandOS functions in `docs/rune/api`,
//! and Rune's own documentation in `docs/rune/std.txt`.
//!
//! Two parts need the real Rune, and so Rust 1.100: `examples` runs all
//! examples, `rune` makes `std.txt` anew.
mod examples;
mod file;
mod markdown;
pub(crate) mod sources;

pub(crate) use file::{Names, pack};
pub(crate) use markdown::{NOT_INSTALLED, highlight};

use anyhow::{Context, bail, ensure};
use std::fs;
use std::path::Path;

pub const CRATE: &str = "crates/hand-reference";
/// The firmware with Rune has room for this much.
const LIMIT: usize = 400 * 1024;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap_or(Path::new("."))
}

pub fn run(args: &[&str]) -> anyhow::Result<()> {
    let root = root();
    let made = || file::build(&sources::read(&root.join("docs/rune"))?);
    let out = root.join(CRATE).join("data/reference.bin");
    match args {
        [] => {
            let made = made()?;
            fs::write(&out, &made.file)?;
            made.report();
        }
        ["--check"] => {
            let same = fs::read(&out).ok() == Some(made()?.file);
            ensure!(same, "the reference is out of date: run `cargo xtask reference`");
        }
        ["examples", name @ ..] if name.len() < 2 => examples::run(root, &made()?.examples, name.first().copied())?,
        ["rune"] => examples::export(root)?,
        _ => bail!("cargo xtask reference [--check | examples [PAGE] | rune]"),
    }
    Ok(())
}

fn read(path: &Path) -> anyhow::Result<String> {
    fs::read_to_string(path).with_context(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_up_to_date_and_reproducible() {
        let source = sources::read(&root().join("docs/rune")).unwrap();
        let (a, b) = (file::build(&source).unwrap(), file::build(&source).unwrap());
        assert!(a.file == b.file, "two runs differ");
        let old = fs::read(root().join(CRATE).join("data/reference.bin")).unwrap();
        assert!(a.file == old, "run `cargo xtask reference`");
    }

    /// The real Rune is not at hand in an ordinary test. It leaves a mark of
    /// the examples that it has run.
    #[test]
    fn all_examples_have_been_run() {
        let made = file::build(&sources::read(&root().join("docs/rune")).unwrap()).unwrap();
        let mark = read(&root().join(CRATE).join(examples::MARK)).unwrap();
        assert_eq!(mark.trim(), examples::mark(&made.examples), "run `cargo xtask reference examples`");
    }
}
