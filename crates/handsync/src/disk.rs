//! Files that are always whole: a new version is written beside the old one,
//! flushed, and takes its place in one step.
//!
//! That it is in its place is certain once its folder is flushed too. For many
//! files that is done once, at the end ([`Folders`]): a flush takes long, and
//! until then each of them is the old one or the new one, never half of one.
//! Whoever writes down that all is done has to flush the folders before.

use std::collections::BTreeSet;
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
        Ok(Some(_)) => {
            #[cfg(test)]
            cut::works()?;
            fs::read(path).map(Some)
        }
        Err(e) => Err(e),
    }
}

/// Folders with something new in them that a power cut could still undo.
#[derive(Default)]
#[must_use = "flush them"]
pub struct Folders(BTreeSet<PathBuf>);

impl Folders {
    fn has_new(&mut self, path: &Path) {
        if let Some(dir) = path.parent() {
            // The parent of a bare name is where we are.
            self.0.insert(if dir.as_os_str().is_empty() { ".".into() } else { dir.into() });
        }
    }

    pub fn count(&self) -> usize {
        self.0.len()
    }

    /// Flushes one of them. `None`: that was all.
    pub fn flush_one(&mut self) -> Option<io::Result<()>> {
        self.0.pop_first().map(|dir| sync_dir(&dir))
    }

    pub fn flush(mut self) -> io::Result<()> {
        while let Some(done) = self.flush_one() {
            done?;
        }
        Ok(())
    }
}

/// A folder that only the owner can look into, and those above it.
pub fn make_dir(path: &Path) -> io::Result<()> {
    let mut folders = Folders::default();
    make_dir_in(path, &mut folders)?;
    folders.flush()
}

/// The same, to be flushed later.
pub fn make_dir_in(path: &Path, folders: &mut Folders) -> io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    step()?;
    let new: Vec<&Path> = path.ancestors().take_while(|p| !p.as_os_str().is_empty() && !p.is_dir()).collect();
    fs::DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    for dir in new.into_iter().rev() {
        #[cfg(test)]
        cut::made(dir);
        folders.has_new(dir);
    }
    Ok(())
}

pub(crate) fn sync_dir(path: &Path) -> io::Result<()> {
    step()?;
    flush(&File::open(path)?, path)
}

/// Returns when it is on the disk.
#[cfg(not(test))]
pub(crate) fn flush(f: &File, _: &Path) -> io::Result<()> {
    #[cfg(debug_assertions)]
    if let Some(time) = pretended() {
        std::thread::sleep(time);
        return Ok(());
    }
    f.sync_all()
}

/// The tests of the whole program must not hang on what else the disk has to
/// do, or want a slow one: with this variable each flush takes so many
/// milliseconds and does nothing. A release does not know it.
#[cfg(all(debug_assertions, not(test)))]
fn pretended() -> Option<std::time::Duration> {
    static TIME: std::sync::OnceLock<Option<std::time::Duration>> = std::sync::OnceLock::new();
    let read = || std::env::var("HANDSYNC_TEST_FLUSH_MS").ok()?.parse().ok().map(std::time::Duration::from_millis);
    *TIME.get_or_init(read)
}

/// The tests write thousands of files, and only play that the power goes.
#[cfg(test)]
pub(crate) fn flush(_: &File, path: &Path) -> io::Result<()> {
    cut::flushed(path)
}

/// Write a file, or put a new version in its place. A new one can only be
/// read by the owner, another keeps its permissions, unless something
/// `private` is new in it: then others lose the right to read it, and `true`
/// is returned. Where that cannot be done nothing is written.
pub fn replace(path: &Path, bytes: &[u8], private: bool) -> io::Result<bool> {
    let mut folders = Folders::default();
    let closed = replace_in(path, bytes, private, &mut folders)?;
    folders.flush()?;
    Ok(closed)
}

/// The same, and its folder is to be flushed later.
pub fn replace_in(path: &Path, bytes: &[u8], private: bool, folders: &mut Folders) -> io::Result<bool> {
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
    fill(&mut f, &new, bytes)?;
    #[cfg(test)]
    cut::replaces(&new, path);
    fs::rename(&new, path)?;
    folders.has_new(path);
    Ok(closed)
}

/// Writes and flushes all that is to be in a new file.
fn fill(f: &mut File, path: &Path, bytes: &[u8]) -> io::Result<()> {
    #[cfg(test)]
    cut::begun(path);
    let half = bytes.len() / 2;
    f.write_all(&bytes[..half])?;
    step()?;
    f.write_all(&bytes[half..])?;
    step()?;
    flush(f, path)?;
    step()
}

/// A new file in a folder that does not count before all of it is there: so
/// it needs no other name first. Only the owner can read it.
pub fn create_in(path: &Path, bytes: &[u8], folders: &mut Folders) -> io::Result<()> {
    step()?;
    let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    #[cfg(test)]
    cut::made(path);
    folders.has_new(path);
    fill(&mut f, path, bytes)
}

/// Gives a folder its name, once all in it is flushed.
pub fn name_dir(from: &Path, to: &Path) -> io::Result<()> {
    step()?;
    fs::rename(from, to)?;
    #[cfg(test)]
    cut::named(from, to);
    let mut folders = Folders::default();
    folders.has_new(to);
    folders.flush()
}

pub fn remove(path: &Path) -> io::Result<()> {
    let mut folders = Folders::default();
    remove_in(path, &mut folders)?;
    folders.flush()
}

pub fn remove_in(path: &Path, folders: &mut Folders) -> io::Result<()> {
    step()?;
    #[cfg(test)]
    cut::goes(path);
    fs::remove_file(path)?;
    folders.has_new(path);
    Ok(())
}

#[cfg(test)]
pub mod cut {
    //! A disk for the tests: the program ends or the power goes at the n-th
    //! step, and flushes take as long as a test wants, by a clock of its own.
    use std::cell::{Cell, RefCell};
    use std::fs;
    use std::io;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    thread_local! {
        static LEFT: Cell<Option<u32>> = const { Cell::new(None) };
        static CLOCK: Cell<Duration> = const { Cell::new(Duration::ZERO) };
        static TAKES: Cell<Duration> = const { Cell::new(Duration::ZERO) };
        static FLUSHES: Cell<u32> = const { Cell::new(0) };
        static GATE: RefCell<Option<Gate>> = const { RefCell::new(None) };
        static LOOSE: RefCell<Option<Loose>> = const { RefCell::new(None) };
    }

    pub fn after(steps: Option<u32>) {
        LEFT.set(steps);
    }

    /// Steps taken since `after(Some(u32::MAX))`.
    pub fn used() -> u32 {
        LEFT.get().map_or(0, |n| u32::MAX - n)
    }

    pub(super) fn step() -> io::Result<()> {
        match LEFT.get() {
            Some(0) => Err(io::Error::other("power cut")),
            left => {
                LEFT.set(left.map(|n| n - 1));
                Ok(())
            }
        }
    }

    /// So long does each flush take from now on, and each file that is read.
    pub fn takes(time: Duration) {
        TAKES.set(time);
    }

    /// Goes on only by the disk's work.
    pub fn clock() -> Duration {
        CLOCK.get()
    }

    pub fn flushes() -> u32 {
        FLUSHES.get()
    }

    /// A disk that does nothing before somebody opens the gate. It is for one
    /// thread and those that take it along.
    #[derive(Clone, Default)]
    pub struct Gate(Arc<(Mutex<bool>, Condvar)>);

    impl Gate {
        pub fn open(&self) {
            *self.0.0.lock().unwrap() = true;
            self.0.1.notify_all();
        }

        /// An error if nobody opens it: whoever should is waiting for us.
        fn pass(&self) -> io::Result<()> {
            let shut = |open: &mut bool| !*open;
            let (_open, late) = self.0.1.wait_timeout_while(self.0.0.lock().unwrap(), PATIENCE, shut).unwrap();
            if late.timed_out() { Err(io::Error::other("the disk was waited for")) } else { Ok(()) }
        }
    }

    const PATIENCE: Duration = Duration::from_secs(20);

    pub fn gate() -> Option<Gate> {
        GATE.with_borrow(Clone::clone)
    }

    pub fn set_gate(gate: Option<Gate>) {
        GATE.set(gate);
    }

    /// The disk has something to do.
    pub fn works() -> io::Result<()> {
        CLOCK.set(CLOCK.get() + TAKES.get());
        gate().map_or(Ok(()), |g| g.pass())
    }

    enum Was {
        Nothing,
        File(Vec<u8>, u32),
        Folder(PathBuf),
    }

    /// What a power cut could still undo.
    #[derive(Default)]
    struct Loose {
        /// Files whose contents are not flushed.
        files: Vec<PathBuf>,
        /// Names that are new, or stand for something else than before.
        names: Vec<(PathBuf, Was)>,
    }

    fn loose(f: impl FnOnce(&mut Loose)) {
        LOOSE.with_borrow_mut(|l| l.as_mut().map(f));
    }

    /// From now on it is noted what was not flushed.
    pub fn watch(on: bool) {
        LOOSE.set(on.then(Loose::default));
    }

    fn was(path: &Path) -> Was {
        fs::read(path).map_or(Was::Nothing, |b| Was::File(b, fs::metadata(path).unwrap().permissions().mode()))
    }

    pub(super) fn begun(path: &Path) {
        loose(|l| l.files.push(path.into()));
    }

    pub(super) fn made(path: &Path) {
        loose(|l| l.names.push((path.into(), Was::Nothing)));
    }

    pub(super) fn goes(path: &Path) {
        loose(|l| l.names.push((path.into(), was(path))));
    }

    pub(super) fn replaces(from: &Path, path: &Path) {
        goes(path);
        loose(|l| l.files.iter_mut().filter(|f| *f == from).for_each(|f| *f = path.into()));
    }

    pub(super) fn named(from: &Path, to: &Path) {
        loose(|l| {
            l.follow(from, to);
            l.names.push((to.into(), Was::Folder(from.into())));
        });
    }

    impl Loose {
        /// A folder has another name now.
        fn follow(&mut self, from: &Path, to: &Path) {
            for p in self.files.iter_mut().chain(self.names.iter_mut().map(|n| &mut n.0)) {
                if let Ok(rest) = p.strip_prefix(from) {
                    *p = to.join(rest);
                }
            }
        }
    }

    pub(super) fn flushed(path: &Path) -> io::Result<()> {
        FLUSHES.set(FLUSHES.get() + 1);
        works()?;
        loose(|l| {
            l.files.retain(|f| f != path);
            l.names.retain(|(p, _)| p.parent() != Some(path));
        });
        Ok(())
    }

    /// The power goes: of what was not flushed `stays` says what is there
    /// all the same.
    pub fn power_cut(mut stays: impl FnMut() -> bool) {
        let Some(mut l) = LOOSE.take() else { return };
        while let Some((path, was)) = l.names.pop() {
            if stays() {
                continue;
            }
            match was {
                Was::Folder(from) => {
                    fs::rename(&path, &from).unwrap();
                    l.follow(&path, &from);
                }
                Was::File(bytes, mode) => {
                    // The folder itself may be lost already.
                    if fs::write(&path, bytes).is_ok() {
                        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
                    }
                }
                Was::Nothing if path.is_dir() => fs::remove_dir_all(path).unwrap(),
                Was::Nothing => _ = fs::remove_file(path),
            }
        }
        for file in l.files.into_iter().filter(|f| f.exists()) {
            fs::write(file, "").unwrap();
        }
    }
}
