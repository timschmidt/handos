//! The tests once more in 32 bits. The device has a `usize` of 32 bits, a PC one of 64: a length that a damaged file
//! names, or an offset into a card of 125 GB, has room there and not here.
use super::outside::toolchain;
use super::parts::{RUNE, RUNE_NEEDS};
use super::tests::{build_to, run_from};
use super::{End, Gate, Log};
use anyhow::Context;
use std::path::Path;
use std::process::Command;

/// A Linux of 32 bits. This one brings its own C library and what its linker wants, so the PC needs nothing for it.
const TARGET: &str = "i686-unknown-linux-musl";

/// The crates that reckon with sizes and offsets: file systems, stores, maps, updates, readers of files and of what
/// comes over a line. Tests that need C code (`ring`, in hand-net and hand-sim) cannot be built for it here.
const CRATES: &[&str] = &[
    "hand-audio",
    "hand-blue",
    "hand-books",
    "hand-cell",
    "hand-fs",
    "hand-hid",
    "hand-image",
    "hand-index",
    "hand-install",
    "hand-library",
    "hand-map",
    "hand-meshcore",
    "hand-music",
    "hand-pim",
    "hand-player",
    "hand-recorder",
    "hand-rns",
    "hand-rune-abi",
    "hand-settings",
    "hand-ssh",
    "hand-stream",
    "hand-sync",
    "hand-system",
    "hand-tags",
    "hand-term",
    "hand-trial",
    "hand-update",
    "hand-usb",
    "hand-vault",
    "hand-wg",
    "uc8253",
];

/// They cut the power at every step, for many minutes, and the width of a number changes nothing in that.
const WITHOUT: &[&str] = &["hand-fs powercut_every", "hand-system blank"];

pub fn step(gate: &Gate, log: &mut Log) -> anyhow::Result<End> {
    let out = Command::new("rustc").args(["--print", "sysroot"]).current_dir(&gate.root).output().context("rustc")?;
    let root = String::from_utf8(out.stdout)?;
    if !Path::new(root.trim()).join("lib/rustlib").join(TARGET).is_dir() {
        return Ok(End::Not(format!("needs `rustup target add {TARGET}`")));
    }
    let mut of = vec!["--tests", "--target", TARGET];
    CRATES.iter().for_each(|c| of.extend(["-p", c]));
    match build_to(gate, log, "tests32.json", &of)? {
        End::Passed(_) => match run_from(gate, log, "tests32.json", false, WITHOUT)? {
            End::Passed(text) => rune(gate, log, text),
            end => Ok(end),
        },
        end => Ok(end),
    }
}

/// Every sample in the memory that Rune has on the device, which only counts in 32 bits. It has a compiler of its own.
fn rune(gate: &Gate, log: &mut Log, text: String) -> anyhow::Result<End> {
    let Some(root) = toolchain(RUNE_NEEDS) else {
        return Ok(End::Not(format!("no toolchain {RUNE_NEEDS}")));
    };
    if !root.join("lib/rustlib").join(TARGET).is_dir() {
        return Ok(End::Not(format!("needs `rustup target add {TARGET} --toolchain {RUNE_NEEDS}`")));
    }
    let args =
        "test --locked --profile rune --no-default-features --features stage,fmt --test heap --test room --target";
    let good = log.run(gate.program("cargo", RUNE).args(args.split(' ')).arg(TARGET))?;
    Ok(if good { End::Passed(text) } else { End::Failed(format!("{RUNE}: cargo {args} {TARGET}")) })
}
