//! `cargo xtask samples`: packs the texts of the apps in `apps` for the crate
//! `hand-samples`, which the firmware brings them in.

use anyhow::{Context, bail, ensure};
use flate2::{Compression, write::DeflateEncoder};
use std::fs;
use std::io::Write as _;
use std::path::Path;

/// The firmware has no more room for them than this.
const MOST: usize = 24 * 1024;

pub fn run(args: &[&str]) -> anyhow::Result<()> {
    let check = match args {
        [] => false,
        ["--check"] => true,
        _ => bail!("cargo xtask samples [--check]"),
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap_or(Path::new("."));
    let to = root.join("crates/hand-samples/data");
    let (mut all, mut raw) = (0, 0);
    for app in fs::read_dir(root.join("apps"))? {
        let app = app?;
        if !app.file_type()?.is_dir() {
            continue;
        }
        let text = fs::read(app.path().join("main.rn")).with_context(|| format!("{}", app.path().display()))?;
        let mut packed = DeflateEncoder::new(Vec::new(), Compression::best());
        packed.write_all(&text)?;
        let packed = packed.finish()?;
        (all, raw) = (all + packed.len(), raw + text.len());
        let file = to.join(app.file_name()).with_extension("bin");
        if check {
            let same = fs::read(&file).ok().as_ref() == Some(&packed);
            ensure!(same, "{} is out of date: run `cargo xtask samples`", file.display());
        } else {
            fs::write(&file, &packed)?;
        }
    }
    ensure!(all <= MOST, "{all} bytes are more than {MOST}");
    println!("samples: {raw} bytes, packed {all}");
    Ok(())
}
