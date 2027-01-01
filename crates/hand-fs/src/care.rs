//! Card care (Settings › Storage): a read-only check of the
//! whole tree and removing a directory tree (the caches under the write
//! prefix).

use crate::block::BlockDevice;
use crate::dir::{DirCursor, DirEntry, EntryInfo};
use crate::volume::{FsKind, Volume, rd16};
use crate::{Error, Result};

/// What [`Volume::check`] found.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct CheckReport {
    /// Folders read (the root not counted).
    pub dirs: u32,
    /// Files whose cluster chain was followed.
    pub files: u32,
    /// Folders that could not be read to their end and files whose chain
    /// is broken (a free, out-of-range or looping link before the file's
    /// size is reached).
    pub problems: u32,
    /// Folders deeper than the check's cursor stack (counted, not read).
    pub too_deep: u32,
    /// The check was stopped before its end (`stop` said so).
    pub stopped: bool,
}

/// How far [`Volume::remove_tree_step`] has come.
#[derive(Clone, Copy, Debug)]
pub struct Removal {
    /// So much of the buffer is the path of the folder that is emptied now.
    len: usize,
    /// Its first cluster, and the next place in it, if that is known.
    folder: u32,
    at: Option<DirCursor>,
    /// As long as nobody else has cut a chain, `at` is good.
    cuts: u16,
    files: u32,
    /// Nothing was found in it, and yet it was not empty.
    is_empty: bool,
    /// What is left are clusters to be freed.
    is_done: bool,
}

impl Removal {
    /// Nothing is done yet.
    pub const START: Self = Self { len: 0, folder: 0, at: None, cuts: 0, files: 0, is_empty: false, is_done: false };
}

/// Folders in each other that `remove_tree` looks through. In a card that is deeper it removes nothing.
const DEEPEST: usize = 24;

/// The first `n` bytes of `b` as a path.
fn as_str<E>(b: &[u8], n: usize) -> Result<&str, E> {
    core::str::from_utf8(b.get(..n).unwrap_or_default()).map_err(|_| Error::InvalidName)
}

impl<D: BlockDevice> Volume<'_, D> {
    /// Read every folder and follow every file's clusters, writing nothing.
    /// `stack` holds a cursor per folder level (its length is the depth
    /// read); `e` is the entry buffer. `stop` is asked before each entry
    /// and ends the check early when it says so. Device errors end it
    /// (`Err`); damage is counted in [`CheckReport::problems`].
    pub async fn check(
        &mut self,
        stack: &mut [DirCursor],
        e: &mut DirEntry,
        stop: &mut impl FnMut(&CheckReport) -> bool,
    ) -> Result<CheckReport, D::Error> {
        let mut r = CheckReport::default();
        let Some(first) = stack.first_mut() else { return Err(Error::BufferTooSmall) };
        *first = self.root();
        let mut depth = 1usize;
        while depth > 0 {
            if stop(&r) {
                r.stopped = true;
                break;
            }
            let Some(cur) = stack.get_mut(depth - 1) else { break };
            match self.read_dir(cur, e).await {
                Ok(true) if e.is_dir() => {
                    r.dirs += 1;
                    // Every folder has a cluster of its own. More of them means that some are found again and again.
                    if r.dirs > self.cluster_count() {
                        r.problems += 1;
                        break;
                    }
                    let inside = self.dir_cursor(e);
                    if let Ok(c) = &inside
                        && stack.iter().take(depth).any(|s| s.dir_cluster() == c.dir_cluster())
                    {
                        // It leads back to a folder that it is in.
                        r.problems += 1;
                        continue;
                    }
                    match (stack.get_mut(depth), inside) {
                        (Some(next), Ok(c)) => {
                            *next = c;
                            depth += 1;
                        }
                        (None, _) => r.too_deep += 1,
                        (_, Err(_)) => r.problems += 1,
                    }
                }
                Ok(true) => {
                    r.files += 1;
                    match self.chain_ok(e).await {
                        Ok(true) => {}
                        Ok(false) => r.problems += 1,
                        Err(x) => return Err(x),
                    }
                }
                Ok(false) => depth -= 1,
                Err(Error::Io(x)) => return Err(Error::Io(x)),
                Err(_) => {
                    r.problems += 1;
                    depth -= 1;
                }
            }
        }
        Ok(r)
    }

    /// The file's clusters reach its size through valid links.
    async fn chain_ok(&mut self, e: &DirEntry) -> Result<bool, D::Error> {
        let Ok(f) = self.open_entry(e) else { return Ok(false) };
        let mut it = self.extents(&f);
        let mut bytes = 0u64;
        loop {
            match self.next_extent(&mut it).await {
                Ok(Some(x)) => bytes += u64::from(x.sectors) * 512,
                Ok(None) => return Ok(bytes >= f.size()),
                Err(Error::Io(x)) => return Err(Error::Io(x)),
                Err(_) => return Ok(false),
            }
        }
    }

    /// Remove `path` and everything below it (inside the write prefix, as
    /// every removal). `buf` holds the path being worked on (its length
    /// bounds the depth); `e` is the entry buffer. A missing `path` is
    /// nothing to do. Returns the files removed.
    ///
    /// On a damaged card a folder's entry can lead to another folder, and
    /// the owner's files would be removed under a path that is not theirs.
    /// So each folder on the way, and each below, must be the only one that
    /// begins at its cluster, and on FAT its `..` must name the folder that
    /// it is in. If that is not so, or cannot be told because a folder of
    /// the card cannot be read, this is [`Error::Corrupt`] and nothing in
    /// that folder is touched.
    ///
    /// This reads all folders of the card, once for `path` after mounting
    /// (not at all if the folders in it were made since then), and once for
    /// each folder below.
    pub async fn remove_tree(&mut self, path: &str, buf: &mut [u8], e: &mut DirEntry) -> Result<u32, D::Error> {
        let mut r = Removal::START;
        loop {
            match self.remove_tree_step(&mut r, path, buf, e).await {
                Err(Error::Again) => {}
                done => return done,
            }
        }
    }

    /// One step of [`Volume::remove_tree`]: one file or folder, or some clusters of a long one. [`Error::Again`] if
    /// there is more to do; then the same `r`, `path` and `buf` go on with it, also if others used the volume in
    /// between. Begin with [`Removal::START`]. After any other error, and with another `path`, it begins anew.
    ///
    /// Only the look at all folders of the card, before anything in a folder is touched, is not parted.
    pub async fn remove_tree_step(
        &mut self,
        r: &mut Removal,
        path: &str,
        buf: &mut [u8],
        e: &mut DirEntry,
    ) -> Result<u32, D::Error> {
        #[cfg(feature = "std")]
        self.play_again()?;
        // What the last step has removed is free before the next thing goes.
        let done = match self.tidy_step().await {
            Ok(()) => self.remove_next(r, path, buf, e).await,
            Err(x) => Err(x),
        };
        if !matches!(done, Err(Error::Again)) {
            *r = Removal::START;
        }
        done
    }

    async fn remove_next(
        &mut self,
        r: &mut Removal,
        path: &str,
        buf: &mut [u8],
        e: &mut DirEntry,
    ) -> Result<u32, D::Error> {
        let top = path.trim_end_matches('/').len();
        if r.len < top || buf.get(..top) != path.as_bytes().get(..top) {
            *r = Removal::START;
        }
        if r.is_done {
            return Ok(r.files);
        }
        if r.len == 0 {
            return self.begin_removal(r, path, top, buf, e).await;
        }
        let here = as_str(buf, r.len)?;
        let mut at = match r.at.filter(|_| self.knows(r.cuts)) {
            Some(at) => at,
            None => {
                // Somebody has freed clusters since. It must still be the folder that was looked at.
                let at = self.open_dir(here).await?;
                if at.dir_cluster() != r.folder {
                    return Err(Error::Corrupt);
                }
                at
            }
        };
        let is_there = self.read_dir_step(&mut at, e).await;
        r.at = Some(at);
        r.cuts = self.cuts;
        if is_there? {
            r.is_empty = false;
            let info = e.info;
            if !info.is_dir() {
                self.check_prefix(here)?;
                self.begin_write().await?;
                self.remove_entry(&info).await?;
                r.files += 1;
            } else {
                let name = e.name().as_bytes();
                let end = r.len + 1 + name.len();
                let Some(slot) = buf.get_mut(r.len..end) else { return Err(Error::NameTooLong) };
                slot[0] = b'/';
                slot[1..].copy_from_slice(name);
                self.must_be_single(&info, r.folder, e).await?;
                (r.len, r.folder, r.at) = (end, info.first_cluster, None);
            }
            r.cuts = self.cuts;
            return Err(Error::Again);
        }
        // Empty: remove it and go back up.
        match self.remove(here).await {
            Ok(()) => {}
            // Somebody has put something in meanwhile.
            Err(Error::DirectoryNotEmpty) if !r.is_empty => {
                (r.is_empty, r.at) = (true, None);
                return Err(Error::Again);
            }
            Err(x) => return Err(x),
        }
        if r.len == top {
            r.is_done = true;
        } else {
            r.len = buf[..r.len].iter().rposition(|&c| c == b'/').unwrap_or(0);
            let at = self.open_dir(as_str(buf, r.len)?).await?;
            (r.folder, r.at, r.cuts) = (at.dir_cluster(), Some(at), self.cuts);
        }
        r.is_empty = false;
        Err(Error::Again)
    }

    /// Looks whether the folders on the way are what they seem. A file goes at once.
    async fn begin_removal(
        &mut self,
        r: &mut Removal,
        path: &str,
        top: usize,
        buf: &mut [u8],
        e: &mut DirEntry,
    ) -> Result<u32, D::Error> {
        self.check_prefix(path)?;
        if top == 0 {
            return Err(Error::InvalidName);
        }
        let Some(b) = buf.get_mut(..top) else { return Err(Error::NameTooLong) };
        b.copy_from_slice(&path.as_bytes()[..top]);
        let mut parent = self.root().dir_cluster();
        for end in (1..=top).filter(|n| *n == top || path.as_bytes()[*n] == b'/') {
            if matches!(path[..end].rsplit('/').next(), None | Some("" | ".")) {
                continue;
            }
            match self.stat(&path[..end], e).await {
                Ok(()) if e.is_dir() => {}
                Ok(()) | Err(Error::NotFound) => break,
                Err(x) => return Err(x),
            }
            let info = e.info;
            self.must_be_single(&info, parent, e).await?;
            self.know_single(info.first_cluster);
            parent = info.first_cluster;
        }
        match self.open_dir(&path[..top]).await {
            Ok(at) => *r = Removal { len: top, folder: at.dir_cluster(), at: Some(at), cuts: self.cuts, ..*r },
            Err(Error::NotFound) => return Ok(0),
            // A file.
            Err(Error::NotADirectory) => {
                self.remove(&path[..top]).await?;
                *r = Removal { len: top, files: 1, is_done: true, ..*r };
            }
            Err(x) => return Err(x),
        }
        Err(Error::Again)
    }

    /// Remember a folder that has one entry only.
    pub(crate) fn know_single(&mut self, first: u32) {
        if !self.single.contains(&first) {
            self.single.rotate_right(1);
            self.single[0] = first;
        }
    }

    /// `Corrupt` unless the folder `info`, found in the one that begins at `parent`, is there and nowhere else.
    async fn must_be_single(&mut self, info: &EntryInfo, parent: u32, e: &mut DirEntry) -> Result<(), D::Error> {
        let first = info.first_cluster;
        let root = self.root().dir_cluster();
        if !self.g.valid_cluster(first) || first == root {
            return Err(Error::Corrupt);
        }
        if self.single.contains(&first) {
            return Ok(());
        }
        if self.kind() != FsKind::ExFat {
            for (off, name, want) in [(0, b".          ", first), (32, b"..         ", parent)] {
                let d = self.raw_at(first, off).await?;
                let there = u32::from(rd16(&d, 20)) << 16 | u32::from(rd16(&d, 26));
                // The root is 0 there, whatever its cluster is.
                if d[..11] != name[..] || there != want && !(there == 0 && want == root) {
                    return Err(Error::Corrupt);
                }
            }
        }
        self.look_for_others(first, e).await
    }

    /// `Corrupt` unless exactly one entry of the card begins at `first`.
    async fn look_for_others(&mut self, first: u32, e: &mut DirEntry) -> Result<(), D::Error> {
        let mut stack = [self.root(); DEEPEST];
        let (mut depth, mut folders, mut found) = (1usize, 0, 0);
        while let Some(at) = depth.checked_sub(1) {
            if !self.read_dir(&mut stack[at], e).await? {
                depth = at;
                continue;
            }
            found += u32::from(e.info.first_cluster == first);
            if found > 1 {
                return Err(Error::Corrupt);
            }
            if e.is_dir() {
                folders += 1;
                let inside = self.dir_cursor(e)?;
                let circle = stack[..depth].iter().any(|s| s.dir_cluster() == inside.dir_cluster());
                // Each folder has a cluster of its own: with more than that, some are found again and again.
                if circle || folders > self.cluster_count() {
                    return Err(Error::Corrupt);
                }
                *stack.get_mut(depth).ok_or(Error::Corrupt)? = inside;
                depth += 1;
            }
        }
        if found == 1 { Ok(()) } else { Err(Error::Corrupt) }
    }
}
