//! Programs of the PC that some tests compare with, such as `fsck.exfat`.
//!
//! A crate whose tests need them has a feature `tools`. Without it those tests are ignored and say why, so that
//! `cargo test` works on a PC with nothing but Rust. With it (the gate builds with all features) they run, and a
//! missing program is a failure that names it, never a silent success.

use std::process::Command;

/// Which package has a program, for the message.
const PACKAGES: &[(&str, &str)] = &[
    ("mkfs.fat", "dosfstools"),
    ("fsck.fat", "dosfstools"),
    ("fatlabel", "dosfstools"),
    ("mkfs.exfat", "exfatprogs"),
    ("fsck.exfat", "exfatprogs"),
    ("dump.exfat", "exfatprogs"),
    ("mcopy", "mtools"),
    ("mmd", "mtools"),
    ("mdel", "mtools"),
    ("mtype", "mtools"),
    ("magick", "ImageMagick"),
    ("openssl", "openssl"),
    ("cjpeg", "libjpeg-turbo"),
    ("ffmpeg", "ffmpeg"),
    ("unshare", "util-linux"),
    ("python3", "python3"),
];

/// Is `program` in the search path? The folders for administration programs count too: a plain user of some
/// distributions lacks them in the path.
#[must_use]
pub fn find(program: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(["/usr/sbin", "/sbin"].map(Into::into))
        .map(|d| d.join(program))
        .find(|p| p.is_file())
}

/// A command for `program`.
///
/// # Panics
/// With a sentence that names the program and its package, if it is not installed.
#[must_use]
pub fn tool(program: &str) -> Command {
    let Some(path) = find(program) else {
        let package = PACKAGES.iter().find(|p| p.0 == program).map_or(program, |p| p.1);
        panic!(
            "this test needs the program `{program}` (package {package}): install it, or test without the feature `tools`"
        );
    };
    Command::new(path)
}

/// Let `fsck.fat` or `fsck.exfat` look at an image that `save` writes to the path it gets.
///
/// # Panics
/// If the program is missing or finds a fault.
pub fn fsck(exfat: bool, save: impl FnOnce(&std::path::Path)) {
    let dir = crate::Scratch::new("fsck");
    let img = dir.join("card.img");
    save(&img);
    let program = if exfat { "fsck.exfat" } else { "fsck.fat" };
    let o = tool(program).arg("-n").arg(&img).output().expect("start fsck");
    let text = [o.stdout, o.stderr].concat();
    assert!(o.status.success(), "{program}: {}", String::from_utf8_lossy(&text));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "needs the program `no-such-program`")]
    fn a_missing_program_is_named() {
        let _ = tool("no-such-program");
    }
}
