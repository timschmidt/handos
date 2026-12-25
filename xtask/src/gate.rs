//! The gate: formatting, lints and tests of the whole workspace.
use anyhow::{Context, ensure};
use std::process::Command;

pub fn run() -> anyhow::Result<()> {
    for args in [
        &["fmt", "--all", "--check"][..],
        &["clippy", "--workspace", "--all-targets", "--all-features", "--locked", "--", "-D", "warnings"],
        &["test", "--workspace", "--all-features", "--locked"],
    ] {
        println!("== cargo {}", args.join(" "));
        let ok = Command::new("cargo").args(args).status().context("cargo")?.success();
        ensure!(ok, "failed: cargo {}", args.join(" "));
    }
    let built = ["target", "fw/target"].iter().map(|d| size(d.as_ref())).sum::<u64>() >> 20;
    if built > 5 * 1024 {
        println!("build output is {built} MB: delete target and fw/target");
    }
    println!("gate: all checks passed");
    Ok(())
}

/// Bytes in a folder; what cannot be read counts as nothing.
fn size(dir: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => size(&e.path()),
            Ok(m) => m.len(),
            Err(_) => 0,
        })
        .sum()
}
