//! Files that are always whole: a new version is written beside the old one,
//! flushed, and takes its place in one step.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Left over from a write that was cut off; hidden, so nobody reads it.
const NEW: &str = ".handsync.tmp";
/// No sensible file is larger.
const MOST: u64 = 512 << 20;

fn step() -> io::Result<()> {
    #[cfg(test)]
    cut::step()?;
    Ok(())
}

/// Through a link, files from anywhere would go to the device, and what comes
/// from it would go anywhere.
fn is_a_link() -> io::Error {
    io::Error::other("is a link, and handsync follows none; put the file or folder itself here, or move the link away")
}

/// `None` if there is nothing. A link is an error.
pub fn look(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_symlink() => Err(is_a_link()),
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// The path of `file` in the folder `root`, if no part of it is a link.
pub fn within(root: &Path, file: &str) -> io::Result<PathBuf> {
    look(root)?;
    let mut path = root.to_owned();
    for part in Path::new(file).components() {
        path.push(part);
        if look(&path)?.is_none() {
            break;
        }
    }
    Ok(root.join(file))
}

/// `None` if there is no such file.
pub fn read(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match look(path) {
        Ok(None) => Ok(None),
        Ok(Some(m)) if !m.is_file() => Err(io::Error::other("not a file")),
        Ok(Some(m)) if m.len() > MOST => Err(io::Error::other("too large")),
        Ok(Some(_)) => fs::read(path).map(Some),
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
/// read by the owner, another keeps its permissions, unless something
/// `private` is new in it: then others lose the right to read it, and `true`
/// is returned. Where that cannot be done nothing is written.
pub fn replace(path: &Path, bytes: &[u8], private: bool) -> io::Result<bool> {
    const OTHERS: u32 = 0o077;
    let old = look(path)?.map(|m| m.permissions().mode() & 0o777);
    let dir = path.parent().ok_or_else(|| io::Error::other("no folder"))?;
    let new = dir.join(NEW);
    match fs::remove_file(&new) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => step()?,
    }
    let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new)?;
    let closed = private && old.is_some_and(|m| m & OTHERS != 0);
    if let Some(mode) = old {
        f.set_permissions(fs::Permissions::from_mode(if closed { mode & !OTHERS } else { mode }))?;
    }
    if private && f.metadata()?.permissions().mode() & OTHERS != 0 {
        drop(f);
        fs::remove_file(&new)?;
        let why = "private entries were to be written here, but others could read them: this file system does not keep \
                   permissions. Use a folder elsewhere, or do not allow private entries";
        return Err(io::Error::other(why));
    }
    let half = bytes.len() / 2;
    f.write_all(&bytes[..half])?;
    step()?;
    f.write_all(&bytes[half..])?;
    flushed(&f)?;
    step()?;
    fs::rename(&new, path)?;
    sync_dir(dir)?;
    Ok(closed)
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
