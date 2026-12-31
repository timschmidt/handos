//! `cargo xtask web`: HandOS for the browser, into `target/site/try/pkg`.
//!
//! | File there | What it is |
//! |---|---|
//! | `hand_web_bg.wasm`, `hand_web.js` | `crates/hand-web` and its door to the page |
//! | `rune.wasm` | Rune, `crates/hand-web/rune`, which needs another compiler |
//! | `card.pack` | the files of `crates/hand-web/card`, packed with gzip |
//!
//! The page itself, `site/try`, is put beside them by `cargo xtask site`. The
//! way of building, with pinned tools and a limit for the size, is that of the
//! sister project Orpheus (`xtask/src/wasm.rs`, MIT OR Apache-2.0).
use anyhow::{Context, bail, ensure};
use flate2::{Compression, GzBuilder};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::gate::root;

/// The crate `wasm-bindgen` in `Cargo.lock` has to have the same version.
const BINDGEN: &str = "0.2.130";
/// The crate `wasm-opt` with Binaryen 116.
const OPT: (&str, &str) = ("0.116.1", "version 116");
const TARGET: &str = "wasm32-unknown-unknown";
/// Packed with gzip, all but the card, in bytes.
const MOST: usize = 6_000_000;
/// What Rust uses by itself for this target, and `wasm-opt` has to be told.
const FEATURES: [&str; 6] = [
    "--enable-bulk-memory",
    "--enable-nontrapping-float-to-int",
    "--enable-sign-ext",
    "--enable-mutable-globals",
    "--enable-reference-types",
    "--enable-multivalue",
];
/// The simulator makes the largest services on the stack before it moves them.
const STACK: usize = 16 << 20;
/// Rune's own, see `crates/hand-web/rune/src/lib.rs`.
const RUNE_STACK: usize = 1 << 20;

fn run(c: &mut Command) -> anyhow::Result<()> {
    let name = c.get_program().to_string_lossy().into_owned();
    ensure!(c.status().with_context(|| format!("{name} does not start"))?.success(), "{name} failed");
    Ok(())
}

/// What a program prints, or nothing if it fails.
fn printed(c: &mut Command) -> Option<String> {
    let o = c.output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().to_owned())
}

/// The program of exactly this version: that of the PC, or one of our own,
/// which is installed once.
fn tool(target: &Path, name: &str, package: &str, version: &str, says: &str) -> anyhow::Result<PathBuf> {
    let own = target.join("web-tools");
    let fits = |p: &Path| printed(Command::new(p).arg("--version")).is_some_and(|v| v.contains(says));
    let places = [PathBuf::from(name), own.join("bin").join(name)];
    if let Some(p) = places.iter().find(|p| fits(p)) {
        return Ok(p.clone());
    }
    println!("installing {package} {version} into {}", own.display());
    run(Command::new("cargo").args(["install", package, "--version", version, "--locked", "--root"]).arg(&own))?;
    ensure!(fits(&places[1]), "{} is not version {says}", places[1].display());
    Ok(places[1].clone())
}

/// Flags for the compiler: no folder of this PC gets into the files, and two
/// PCs make the same ones.
fn flags(stack: usize, sysroot: &str) -> String {
    let home = |name: &str, folder: &str| {
        std::env::var(name).ok().or_else(|| Some(format!("{}/{folder}", std::env::var("HOME").ok()?)))
    };
    let mut all = vec![format!("-Clink-arg=-zstack-size={stack}")];
    // The last one that fits counts.
    let places = [home("CARGO_HOME", ".cargo"), Some(sysroot.to_owned()), Some(root().display().to_string())];
    for (from, to) in places.into_iter().zip(["cargo", "rust", "handos"]) {
        all.extend(from.map(|f| format!("--remap-path-prefix={f}=/{to}")));
    }
    all.join("\u{1f}")
}

/// Rust 1.100 and what it needs for this target.
enum Compiler {
    /// With the target installed.
    Usual,
    /// That of the firmware, which brings the source of `core` along.
    Device,
}

impl Compiler {
    fn name(&self) -> &'static str {
        match self {
            Self::Usual => "1.100.0",
            Self::Device => "esp-1.100",
        }
    }

    fn sysroot(&self) -> Option<PathBuf> {
        let mut c = Command::new("rustup");
        printed(c.args(["run", self.name(), "rustc", "--print", "sysroot"])).map(PathBuf::from)
    }

    fn find() -> anyhow::Result<Self> {
        let has = |c: &Self, what: &str| c.sysroot().is_some_and(|s| s.join("lib/rustlib").join(what).exists());
        if has(&Self::Usual, TARGET) {
            return Ok(Self::Usual);
        }
        if has(&Self::Device, "src/rust/library/core") {
            return Ok(Self::Device);
        }
        bail!(
            "Rune needs Rust 1.100 for the browser:\n  rustup toolchain install 1.100.0 --profile minimal --target \
             {TARGET}\nTo build the page without Rune: cargo xtask web --without-rune"
        )
    }
}

fn build_rune(target: &Path) -> anyhow::Result<PathBuf> {
    let compiler = Compiler::find()?;
    let folder = root().join("crates/hand-web/rune");
    let sysroot = compiler.sysroot().context("no compiler")?.display().to_string();
    let mut c = Command::new("rustup");
    c.args(["run", compiler.name(), "cargo", "build", "--release", "--locked", "--target-dir"]).arg(target);
    // A crate below Rune names a source of random numbers for browsers, and never asks it.
    let flags = format!("{}\u{1f}--cfg=getrandom_backend=\"unsupported\"", flags(RUNE_STACK, &sysroot));
    c.current_dir(&folder).env("CARGO_ENCODED_RUSTFLAGS", flags);
    ["RUSTUP_TOOLCHAIN", "RUSTC", "RUSTDOC", "CARGO"].iter().for_each(|v| _ = c.env_remove(v));
    let name = match compiler {
        Compiler::Usual => {
            c.args(["--target", TARGET]);
            TARGET
        }
        Compiler::Device => {
            c.args(["--target", "wasm32-hand.json", "-Zjson-target-spec", "-Zbuild-std=core,alloc"]);
            "wasm32-hand"
        }
    };
    run(&mut c)?;
    Ok(target.join(name).join("release/hand_web_rune.wasm"))
}

/// All files below `folder`, sorted, by their paths in it.
fn below(folder: &Path) -> anyhow::Result<Vec<String>> {
    let (mut all, mut open) = (Vec::new(), vec![folder.to_owned()]);
    while let Some(f) = open.pop() {
        for e in std::fs::read_dir(&f).with_context(|| f.display().to_string())? {
            let path = e?.path();
            if path.is_dir() {
                open.push(path);
            } else {
                all.push(path.strip_prefix(folder)?.to_str().context("a name that is no text")?.replace('\\', "/"));
            }
        }
    }
    all.sort();
    Ok(all)
}

fn packed(bytes: &[u8]) -> anyhow::Result<Vec<u8>> {
    // Without a time, so that it comes out the same each time.
    let mut w = GzBuilder::new().mtime(0).write(Vec::new(), Compression::best());
    w.write_all(bytes)?;
    Ok(w.finish()?)
}

/// For each file the length of its path and its own (four bytes each, the
/// lower first), then both.
fn pack(folder: &Path) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::new();
    for name in below(folder)? {
        let bytes = std::fs::read(folder.join(&name))?;
        let path = format!("/{name}");
        out.extend(u32::try_from(path.len())?.to_le_bytes());
        out.extend(u32::try_from(bytes.len())?.to_le_bytes());
        out.extend(path.bytes());
        out.extend(bytes);
    }
    packed(&out)
}

pub fn run_command(args: &[&str]) -> anyhow::Result<()> {
    if let ["test", rest @ ..] = args {
        return run(Command::new("node").arg(root().join("crates/hand-web/tests/page.mjs")).args(rest));
    }
    let with_rune = match args {
        [] => true,
        ["--without-rune"] => false,
        _ => bail!("see cargo xtask help"),
    };
    let cargo_target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root().join("target"), PathBuf::from);
    let target = std::path::absolute(cargo_target)?;
    let lock = std::fs::read_to_string(root().join("Cargo.lock"))?;
    ensure!(
        lock.contains(&format!("name = \"wasm-bindgen\"\nversion = \"{BINDGEN}\"")),
        "Cargo.lock has another wasm-bindgen than {BINDGEN}: change both"
    );
    let bindgen = tool(&target, "wasm-bindgen", "wasm-bindgen-cli", BINDGEN, BINDGEN)?;
    let opt = tool(&target, "wasm-opt", "wasm-opt", OPT.0, OPT.1)?;
    let rune = if with_rune { Some(build_rune(&target)?) } else { None };

    let sysroot = printed(Command::new("rustc").args(["--print", "sysroot"])).context("no rustc")?;
    run(Command::new("cargo")
        .args(["build", "--locked", "-p", "hand-web", "--lib", "--target", TARGET, "--profile", "web", "--target-dir"])
        .arg(&target)
        .current_dir(root())
        .env("CARGO_ENCODED_RUSTFLAGS", flags(STACK, &sysroot)))?;

    // Always where the page looks for it, wherever cargo keeps its own files.
    let out = root().join("target/site/try/pkg");
    if out.exists() {
        std::fs::remove_dir_all(&out)?;
    }
    std::fs::create_dir_all(&out)?;
    run(Command::new(bindgen)
        .args(["--target", "web", "--no-typescript", "--out-dir"])
        .arg(&out)
        .arg(target.join(TARGET).join("web/hand_web.wasm")))?;
    let module = out.join("hand_web_bg.wasm");
    let small = |from: &Path, to: &Path| run(Command::new(&opt).arg("-O3").args(FEATURES).arg(from).arg("-o").arg(to));
    small(&module, &module)?;
    if let Some(r) = &rune {
        small(r, &out.join("rune.wasm"))?;
    }

    let mut sum = 0;
    let page = root().join("site/try");
    let own = below(&page)?.into_iter().map(|n| page.join(n));
    for file in below(&out)?.into_iter().map(|n| out.join(n)).chain(own) {
        let bytes = std::fs::read(&file)?;
        let gz = packed(&bytes)?.len();
        sum += gz;
        println!("{:>10} {gz:>10}  {}", bytes.len(), file.strip_prefix(root())?.display());
    }
    let card = pack(&root().join("crates/hand-web/card"))?;
    println!("{:>21}  packed without the card, of {MOST}\n{:>21}  the card", sum, card.len());
    std::fs::write(out.join("card.pack"), card)?;
    ensure!(sum <= MOST, "too large for the page");
    if rune.is_none() {
        println!("Rune is missing: the page says so to its visitors.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;

    #[test]
    fn a_pack_has_all_files_in_order_and_is_the_same_twice() {
        let card = root().join("crates/hand-web/card");
        let p = pack(&card).unwrap();
        assert_eq!(p, pack(&card).unwrap());
        let mut all = Vec::new();
        flate2::read::GzDecoder::new(&p[..]).read_to_end(&mut all).unwrap();
        let (mut at, mut names) = (0, Vec::new());
        while at < all.len() {
            let n = |i: usize| u32::from_le_bytes(all[i..i + 4].try_into().unwrap()) as usize;
            let (path, len) = (n(at), n(at + 4));
            names.push(String::from_utf8(all[at + 9..at + 8 + path].to_vec()).unwrap());
            at += 8 + path + len;
        }
        assert_eq!(names, below(&card).unwrap());
    }

    /// Whoever adds a file has to say where it comes from.
    #[test]
    fn the_credits_name_each_file_of_the_card() {
        let card = root().join("crates/hand-web/card");
        let credits = std::fs::read_to_string(card.join("CREDITS.txt")).unwrap();
        for name in below(&card).unwrap().iter().filter(|n| *n != "CREDITS.txt") {
            assert!(credits.lines().any(|l| l == name), "{name}");
        }
    }
}
