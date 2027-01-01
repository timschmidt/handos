//! `cargo xtask cuts`: the power goes at every step of everything that is stored. The work is done by `hand-cuts`.
use anyhow::ensure;
use std::process::Command;

pub fn run(args: &[&str]) -> anyhow::Result<()> {
    crate::gate::stand_back();
    let s = Command::new("cargo")
        .args(["run", "--quiet", "--release", "--package", "hand-cuts", "--"])
        .args(args)
        .current_dir(crate::gate::root())
        .status()?;
    ensure!(s.success(), "power cuts have done harm");
    Ok(())
}
