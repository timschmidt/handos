//! Files that are always whole: a new version is written beside the old one,
//! flushed, and takes its place in one step.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

/// Left over from a write that was cut off; hidden, so nobody reads it.
const NEW: &str = ".handsync.tmp";
/// No sensible file is larger.
const MOST: u64 = 512 << 20;

fn step() -> io::Result<()> {
    #[cfg(test)]
    cut::step()?;
    Ok(())
}

/// `None` if there is no such file.
pub fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::metadata(path) {
        Ok(m) if !m.is_file() => Err(io::Error::other("not a file")),
        Ok(m) if m.len() > MOST => Err(io::Error::other("too large")),
        Ok(_) => fs::read(path).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// A folder that only the owner can look into, and those above it.
pub fn make_dir(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    step()?;
    fs::DirBuilder::new().recursive(true).mode(0o700).create(path)
}

fn sync_dir(path: &Path) -> io::Result<()> {
    step()?;
    flushed(&File::open(path)?)
}

fn flushed(f: &File) -> io::Result<()> {
    // The tests write thousands of files, and lose no power.
    if cfg!(test) { Ok(()) } else { f.sync_all() }
}

/// Write a file, or put a new version in its place. A new one can only be
/// read by the owner, another keeps its permissions. A link stays a link.
pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let path = &fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let dir = path.parent().ok_or_else(|| io::Error::other("no folder"))?;
    let new = dir.join(NEW);
    match fs::remove_file(&new) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => step()?,
    }
    let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new)?;
    if let Ok(m) = fs::metadata(path) {
        f.set_permissions(fs::Permissions::from_mode(m.permissions().mode() & 0o777))?;
    }
    let half = bytes.len() / 2;
    f.write_all(&bytes[..half])?;
    step()?;
    f.write_all(&bytes[half..])?;
    flushed(&f)?;
    step()?;
    fs::rename(&new, path)?;
    sync_dir(dir)
}

pub fn remove(path: &Path) -> io::Result<()> {
    step()?;
    fs::remove_file(path)?;
    path.parent().map_or(Ok(()), sync_dir)
}

#[cfg(test)]
pub mod cut {
    //! The power goes at the n-th step, for the tests.
    use std::cell::Cell;

    thread_local!(static LEFT: Cell<Option<u32>> = const { Cell::new(None) });

    pub fn after(steps: Option<u32>) {
        LEFT.set(steps);
    }

    /// Steps taken since `after(Some(u32::MAX))`.
    pub fn used() -> u32 {
        LEFT.get().map_or(0, |n| u32::MAX - n)
    }

    pub(super) fn step() -> std::io::Result<()> {
        match LEFT.get() {
            Some(0) => Err(std::io::Error::other("power cut")),
            left => {
                LEFT.set(left.map(|n| n - 1));
                Ok(())
            }
        }
    }
}
