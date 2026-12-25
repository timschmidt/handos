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
    println!("gate: all checks passed");
    Ok(())
}
