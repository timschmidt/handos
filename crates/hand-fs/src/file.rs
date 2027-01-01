//! Files: open, read, write, seek, truncate/extend, flush, extents.

use crate::block::BlockDevice;
use crate::cache::Kind;
use crate::chain::{Place, STRETCH};
use crate::dir::{ATTR_ARCHIVE, ATTR_DIR, ATTR_RO, DirEntry, EntryInfo, EntryLoc, Locator, NewEntry, name_of_hash};
use crate::volume::{Chain, FsKind, Link, Volume, ZERO, rd16, rd32};
use crate::{Error, Result};

const CONTIG: u8 = 1;
const WRITE: u8 = 2;
const DIRTY: u8 = 4;
const MODIFIED: u8 = 8;
/// The entry does not know yet that it has clusters.
const FRESH: u8 = 16;

/// FAT file size limit.
const FAT_MAX: u64 = 0xFFFF_FFFF;

/// How to open a file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpenMode {
    /// Existing file, read only.
    Read,
    /// Existing file, read and write.
    ReadWrite,
    /// Open, creating it empty if missing.
    Create,
    /// Create; fail with `AlreadyExists` if it exists.
    CreateNew,
    /// Open or create, then truncate to zero length.
    Truncate,
}

/// Seek origin for [`File::seek`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SeekFrom {
    /// From the start.
    Start(u64),
    /// From the current position.
    Current(i64),
    /// From the end.
    End(i64),
}

/// An open file: a plain value (64 bytes) that does not borrow the volume.
///
/// Holds the position, the size, the location of its directory entry and a
/// one-run extent cache (`run_*`: the contiguous cluster run last used), so
/// sequential reads of a file walk the FAT once per fragment.
#[derive(Clone, Debug)]
pub struct File {
    first: u32,
    clusters: u32,
    size: u64,
    valid: u64,
    pos: u64,
    run_idx: u32,
    run_cluster: u32,
    run_len: u32,
    /// See [`Place`]; for the last cluster of the run.
    seen: u32,
    /// Where its entry is, see [`File::loc`], and what its name adds up to.
    at: (u32, u32),
    /// Of its folder. A `bool`, so that `Option<File>` takes no more.
    is_run: bool,
    tag: u16,
    flags: u8,
    attr: u8,
    /// When its chain was known to be its own, see [`Volume::cut`].
    cuts: u16,
}

/// For [`File::tag`]: of the short name on FAT, of the hash of the name on exFAT.
fn tag(name: &[u8]) -> u16 {
    name.iter().fold(0, |t: u16, b| t.rotate_left(5) ^ u16::from(*b))
}

impl File {
    fn from_info(info: &EntryInfo, cbits: u32, exfat: bool, write: bool) -> File {
        let loc = if exfat { info.start } else { info.main };
        let mut clusters = info.size.div_ceil(1u64 << cbits).min(u64::from(u32::MAX)) as u32;
        if info.first_cluster != 0 && clusters == 0 {
            clusters = 1;
        }
        File {
            first: info.first_cluster,
            clusters: if info.first_cluster == 0 { 0 } else { clusters },
            size: info.size,
            valid: if exfat { info.valid.min(info.size) } else { info.size },
            pos: 0,
            run_idx: 0,
            run_cluster: 0,
            run_len: 0,
            seen: 0,
            at: (loc.cluster, loc.off),
            is_run: loc.contig,
            tag: tag(&info.sfn),
            flags: if exfat && (info.contig || info.first_cluster == 0) { CONTIG } else { 0 }
                | if write { WRITE } else { 0 },
            attr: info.attr,
            cuts: info.cuts,
        }
    }

    fn loc(&self) -> EntryLoc {
        EntryLoc { cluster: self.at.0, off: self.at.1, contig: self.is_run }
    }

    /// Size in bytes.
    #[must_use]
    pub fn size(&self) -> u64 {
        self.size
    }
    /// Current position.
    #[must_use]
    pub fn position(&self) -> u64 {
        self.pos
    }
    /// Set the position (may lie beyond the end; a write there zero-fills).
    pub fn set_position(&mut self, pos: u64) {
        self.pos = pos;
    }
    /// Seek; returns the new position, or `None` if it would be negative.
    pub fn seek(&mut self, from: SeekFrom) -> Option<u64> {
        let p = match from {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
            SeekFrom::End(d) => self.size.checked_add_signed(d),
        }?;
        self.pos = p;
        Some(p)
    }
    /// True if the file is open for writing.
    #[must_use]
    pub fn is_writable(&self) -> bool {
        self.flags & WRITE != 0
    }
    /// True if the directory entry needs updating (see [`Volume::flush_file`]).
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.flags & DIRTY != 0
    }
    /// First cluster (0 for an empty file).
    #[must_use]
    pub fn first_cluster(&self) -> u32 {
        self.first
    }
    /// FAT attribute bits as found when the file was opened.
    #[must_use]
    pub fn attributes(&self) -> u8 {
        self.attr
    }
    /// exFAT: bytes that are valid data (beyond it the file reads as zeros).
    /// FAT: the size.
    #[must_use]
    pub fn valid_length(&self) -> u64 {
        self.valid
    }
}

/// One contiguous run of a file on the device.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Extent {
    /// Absolute LBA on the block device (partition offset included).
    pub lba: u32,
    /// Sectors in the run (the last run is cut to the file size).
    pub sectors: u32,
    /// File offset of the run's first byte.
    pub offset: u64,
}

/// Iterator state for [`Volume::next_extent`].
#[derive(Clone, Copy, Debug)]
pub struct ExtentIter {
    first: u32,
    clusters: u32,
    size: u64,
    contig: bool,
    /// Where the next run begins.
    next: Place,
}

impl<D: BlockDevice> Volume<'_, D> {
    /// Open a file by path.
    pub async fn open(&mut self, path: &str, mode: OpenMode) -> Result<File, D::Error> {
        let write = mode != OpenMode::Read;
        if write {
            self.check_prefix(path)?;
            if self.read_only {
                return Err(Error::ReadOnly);
            }
        }
        let w = self.walk(path).await?;
        if w.name.is_empty() {
            return Err(Error::IsADirectory);
        }
        let cbits = self.g.cbits();
        let exfat = self.g.is_exfat();
        match (w.info, mode) {
            (Some(_), OpenMode::CreateNew) => Err(Error::AlreadyExists),
            (Some(info), _) => {
                if info.is_dir() {
                    return Err(Error::IsADirectory);
                }
                if write && info.attr & ATTR_RO != 0 {
                    return Err(Error::ReadOnly);
                }
                let mut f = File::from_info(&info, cbits, exfat, write);
                if mode == OpenMode::Truncate && f.size != 0 {
                    self.set_len(&mut f, 0).await?;
                }
                Ok(f)
            }
            (None, OpenMode::Read | OpenMode::ReadWrite) => Err(Error::NotFound),
            (None, _) => {
                self.begin_write().await?;
                let mut parent = w.parent;
                let now = self.now;
                let ne = NewEntry {
                    attr: ATTR_ARCHIVE,
                    first: 0,
                    size: 0,
                    valid: 0,
                    contig: false,
                    created: now,
                    modified: now,
                };
                let info = self.create_entry(&mut parent, w.name, ne).await?;
                Ok(File::from_info(&info, cbits, exfat, true))
            }
        }
    }

    /// Open a file by path, read-only, and say where its entry is: a
    /// [`Locator`] that [`Volume::open_at`] reopens it from later without
    /// the path walk.
    pub async fn open_located(&mut self, path: &str) -> Result<(File, Locator), D::Error> {
        let w = self.walk(path).await?;
        if w.name.is_empty() {
            return Err(Error::IsADirectory);
        }
        let info = w.info.ok_or(Error::NotFound)?;
        if info.is_dir() {
            return Err(Error::IsADirectory);
        }
        let loc = Locator { dir: w.parent.first, index: info.index | if w.parent.contig { 1 << 31 } else { 0 } };
        Ok((File::from_info(&info, self.g.cbits(), self.g.is_exfat(), false), loc))
    }

    /// Open, read-only, the file whose entry `loc` points at, if it is
    /// still there and still named `name` (compared as a path walk does);
    /// `NotFound` otherwise (removed, renamed, its slot taken by another
    /// file, another volume). The entry is read again, so a file rewritten
    /// in place opens with its new clusters and size. Costs the seek to the
    /// entry (one step per directory cluster) and its sectors, where a path
    /// walk searches every directory on the way (a large root folder is
    /// tens to hundreds of sector reads).
    pub async fn open_at(&mut self, loc: Locator, name: &str) -> Result<File, D::Error> {
        let info = self.find_at(loc, name).await?;
        if info.is_dir() {
            return Err(Error::IsADirectory);
        }
        Ok(File::from_info(&info, self.g.cbits(), self.g.is_exfat(), false))
    }

    /// Open a file found by `read_dir`/`stat`, read-only.
    pub fn open_entry(&self, e: &DirEntry) -> Result<File, D::Error> {
        if e.is_dir() {
            return Err(Error::IsADirectory);
        }
        Ok(File::from_info(&e.info, self.g.cbits(), self.g.is_exfat(), false))
    }

    /// Cluster holding file cluster index `idx`; updates the run cache. `most` is for [`Volume::follow`].
    async fn cluster_at(&mut self, f: &mut File, idx: u32, most: u32) -> Result<Option<u32>, D::Error> {
        if f.first == 0 || idx >= f.clusters {
            return Ok(None);
        }
        // The size can say anything, but no file is longer than the volume.
        if !self.g.valid_cluster(f.first) || idx >= self.g.cluster_count {
            return Err(Error::Corrupt);
        }
        if f.flags & CONTIG != 0 {
            let c = f.first.checked_add(idx).ok_or(Error::Corrupt)?;
            return if self.g.valid_cluster(c) { Ok(Some(c)) } else { Err(Error::Corrupt) };
        }
        let mut p = Place::start(f.first);
        if f.run_len > 0 && idx >= f.run_idx {
            if idx - f.run_idx < f.run_len {
                return Ok(Some(f.run_cluster + (idx - f.run_idx)));
            }
            let run = f.run_len - 1;
            p = Place { idx: f.run_idx + run, cluster: f.run_cluster + run, run, seen: f.seen, ..p };
        }
        let there = self.follow(&mut p, idx, self.knows(f.cuts), most).await;
        if matches!(there, Err(Error::Again | Error::Io(_))) {
            // Who asks again with this file goes on from there.
            (f.run_idx, f.run_cluster, f.run_len) = (p.idx - p.run, p.cluster - p.run, p.run + 1);
            f.seen = p.seen;
        }
        if !there? {
            return Err(Error::Corrupt);
        }
        // The rest of a long run comes when it is wanted: it would mean reading a large part of the FAT.
        let end = self.run_from(p, f.clusters).await?;
        (f.run_idx, f.run_cluster, f.run_len) = (end.idx - end.run, end.cluster - end.run, end.run + 1);
        f.seen = end.seen;
        Ok(Some(p.cluster))
    }

    /// Clusters from `idx`, which is cluster `c`, to the end of its contiguous run (after `cluster_at`).
    fn run_left(&self, f: &File, idx: u32, c: u32) -> u32 {
        if f.flags & CONTIG != 0 {
            // Only the size says how long the run is: it must not lead out of the volume.
            (f.clusters - idx).min(self.g.cluster_count + 2 - c)
        } else if f.run_len > 0 && idx >= f.run_idx && idx - f.run_idx < f.run_len {
            f.run_idx + f.run_len - idx
        } else {
            1
        }
    }

    /// Grow the chain until it has more than `upto` clusters; past `least` only while it stays in one piece. (A write
    /// needs `least` next. With clusters taken elsewhere ahead of it, the chain was walked from the file's start for
    /// each of them: on a card in pieces two sectors read for each one written.)
    async fn extend(&mut self, f: &mut File, least: u32, upto: u32) -> Result<(), D::Error> {
        let exfat = self.g.is_exfat();
        while f.clusters <= upto {
            let idx = f.clusters;
            let last = if idx == 0 || f.first == 0 {
                None
            } else {
                Some(self.cluster_at(f, idx - 1, u32::MAX).await?.ok_or(Error::Corrupt)?)
            };
            if let Some(l) = last
                && idx > least
                && !self.is_free(l + 1).await?
            {
                break;
            }
            let contig = f.flags & CONTIG != 0;
            let chain = !(exfat && (contig || last.is_none()));
            let near = last.map_or(self.next_free, |l| l + 1);
            let new = self.alloc_cluster(near, chain).await?;
            match last {
                None => {
                    f.first = new;
                    f.flags |= FRESH;
                    if exfat {
                        f.flags |= CONTIG;
                    }
                }
                Some(l) => {
                    if exfat && contig {
                        if new != l + 1 {
                            for k in 0..idx - 1 {
                                self.fat_set(f.first + k, f.first + k + 1).await?;
                            }
                            self.fat_set(l, new).await?;
                            self.fat_set(new, self.g.eoc()).await?;
                            f.flags &= !CONTIG;
                            f.run_idx = 0;
                            f.run_cluster = f.first;
                            f.run_len = idx;
                            f.seen = 0;
                        }
                    } else {
                        self.link(l, new).await?;
                    }
                }
            }
            if f.run_len > 0 && f.run_idx + f.run_len == idx && f.run_cluster + f.run_len == new {
                f.run_len += 1;
            } else {
                f.run_idx = idx;
                f.run_cluster = new;
                f.run_len = 1;
            }
            if idx == 0 {
                f.seen = 0;
            } else if idx.is_power_of_two() {
                f.seen = new;
            }
            f.clusters += 1;
            f.flags |= DIRTY;
        }
        Ok(())
    }

    /// Read at the current position; returns bytes read (0 at the end).
    pub async fn read(&mut self, f: &mut File, buf: &mut [u8]) -> Result<usize, D::Error> {
        if f.pos >= f.size {
            return Ok(0);
        }
        let n = (buf.len() as u64).min(f.size - f.pos) as usize;
        let cbits = self.g.cbits();
        let cmask = (1u64 << cbits) - 1;
        let spc = u64::from(self.g.spc());
        let mut done = 0usize;
        while done < n {
            let pos = f.pos;
            if pos >= f.valid {
                buf[done..n].fill(0);
                f.pos += (n - done) as u64;
                break;
            }
            let lim = ((n - done) as u64).min(f.valid - pos);
            let idx = u32::try_from(pos >> cbits).map_err(|_| Error::Corrupt)?;
            let c = self.cluster_at(f, idx, u32::MAX).await?.ok_or(Error::Corrupt)?;
            let in_cl = pos & cmask;
            let sec = (in_cl >> 9) as u32;
            let byte = (in_cl & 511) as usize;
            let lba = self.g.cluster_lba(c) + sec;
            let adv = if byte == 0 && lim >= 512 {
                let avail = u64::from(self.run_left(f, idx, c)) * spc - u64::from(sec);
                let k = (lim / 512).min(avail).min(u64::from(u32::MAX >> 9)) as u32;
                let len = k as usize * 512;
                self.cache.flush_range(&mut self.dev, lba, k).await?;
                let (chunks, _) = buf[done..done + len].as_chunks_mut::<512>();
                self.dev.read(lba, chunks).await.map_err(Error::Io)?;
                len
            } else {
                let m = (512 - byte).min(lim as usize);
                let i = self.cache.load(&mut self.dev, lba, Kind::Data, false).await?;
                buf[done..done + m].copy_from_slice(&self.cache.data(i)[byte..byte + m]);
                m
            };
            f.pos += adv as u64;
            done += adv;
        }
        Ok(n)
    }

    /// Goes to the position, so that a read or write there need not go along the file's clusters first: for a large
    /// file that can take seconds. [`Error::Again`] until it is there, after some 50 ms each time; the way is not lost
    /// when the file is opened anew. A position at or behind the end is reached with the last cluster.
    pub async fn reach(&mut self, f: &mut File) -> Result<(), D::Error> {
        #[cfg(feature = "std")]
        self.play_again()?;
        let at = u32::try_from(f.pos >> self.g.cbits()).unwrap_or(u32::MAX);
        if let Some(last) = f.clusters.checked_sub(1) {
            self.cluster_at(f, at.min(last), STRETCH).await?;
        }
        Ok(())
    }

    /// [`Volume::reach`], and then [`Volume::read_exact_or_eof`].
    pub async fn read_step(&mut self, f: &mut File, buf: &mut [u8]) -> Result<usize, D::Error> {
        if f.pos < f.valid {
            self.reach(f).await?;
        }
        self.read_exact_or_eof(f, buf).await
    }

    /// Read until `buf` is full or the end of the file.
    pub async fn read_exact_or_eof(&mut self, f: &mut File, buf: &mut [u8]) -> Result<usize, D::Error> {
        let mut got = 0;
        while got < buf.len() {
            let n = self.read(f, &mut buf[got..]).await?;
            if n == 0 {
                break;
            }
            got += n;
        }
        Ok(got)
    }

    /// Write `data` (or zeros if `None`) of `len` bytes at the position.
    async fn write_data(&mut self, f: &mut File, data: Option<&[u8]>, len: u64) -> Result<(), D::Error> {
        let cbits = self.g.cbits();
        let cmask = (1u64 << cbits) - 1;
        let spc = u64::from(self.g.spc());
        let mut done = 0u64;
        while done < len {
            let pos = f.pos;
            let idx = u32::try_from(pos >> cbits).map_err(|_| Error::FileTooLarge)?;
            if idx >= f.clusters || f.first == 0 {
                let last_needed = u32::try_from((pos + (len - done) - 1) >> cbits).map_err(|_| Error::FileTooLarge)?;
                let upto = last_needed.min(idx.saturating_add(255));
                self.extend(f, idx, upto).await?;
            }
            let c = self.cluster_at(f, idx, u32::MAX).await?.ok_or(Error::Corrupt)?;
            let in_cl = pos & cmask;
            let sec = (in_cl >> 9) as u32;
            let byte = (in_cl & 511) as usize;
            let lba = self.g.cluster_lba(c) + sec;
            let rem = len - done;
            let adv: u64 = if byte == 0 && rem >= 512 {
                let avail = u64::from(self.run_left(f, idx, c)) * spc - u64::from(sec);
                let k = (rem / 512).min(avail).min(u64::from(u32::MAX >> 9)) as u32;
                match data {
                    Some(d) => {
                        let s = done as usize;
                        let (chunks, _) = d[s..s + k as usize * 512].as_chunks::<512>();
                        self.dev.write(lba, chunks).await.map_err(Error::Io)?;
                    }
                    None => {
                        for j in 0..k {
                            self.dev.write(lba + j, core::slice::from_ref(&ZERO)).await.map_err(Error::Io)?;
                        }
                    }
                }
                self.cache.invalidate_range(lba, k);
                u64::from(k) * 512
            } else {
                let m = (512 - byte).min(rem.min(512) as usize);
                let fresh = pos - byte as u64 >= f.valid;
                let i = self.cache.load(&mut self.dev, lba, Kind::Data, fresh).await?;
                let s = self.cache.data_mut(i);
                match data {
                    Some(d) => {
                        let o = done as usize;
                        s[byte..byte + m].copy_from_slice(&d[o..o + m]);
                    }
                    None => s[byte..byte + m].fill(0),
                }
                m as u64
            };
            f.pos += adv;
            done += adv;
            if f.pos > f.size {
                f.size = f.pos;
            }
            if f.pos > f.valid {
                f.valid = f.pos;
            }
            f.flags |= DIRTY | MODIFIED;
        }
        Ok(())
    }

    /// Write at the current position (zero-filling any gap after the end).
    /// Returns `buf.len()`.
    pub async fn write(&mut self, f: &mut File, buf: &[u8]) -> Result<usize, D::Error> {
        if f.flags & WRITE == 0 {
            return Err(Error::ReadOnly);
        }
        if buf.is_empty() {
            return Ok(0);
        }
        let end = f.pos.checked_add(buf.len() as u64).ok_or(Error::FileTooLarge)?;
        if !self.g.is_exfat() && end > FAT_MAX {
            return Err(Error::FileTooLarge);
        }
        self.unless_known(f).await?;
        self.begin_write().await?;
        if f.pos > f.valid {
            let target = f.pos;
            f.pos = f.valid;
            self.write_data(f, None, target - f.valid).await?;
        }
        self.write_data(f, Some(buf), buf.len() as u64).await?;
        Ok(buf.len())
    }

    /// Replace the whole content of `f` with `data` inside the clusters it
    /// has, when they are as many as `data` needs (at least one): nothing
    /// is freed or allocated, no data sector is read (the old content is
    /// not kept), the size (exFAT: and the valid-data length) becomes
    /// `data.len()`. The entry changes in `f` only: [`Volume::write_entry`]
    /// or [`Volume::close`] after it. `Ok(false)`, with nothing changed,
    /// when the clusters do not fit `data` (truncate and write instead).
    ///
    /// Where truncating and writing frees the old clusters and allocates
    /// new ones (on a large, full card a search of the allocation table:
    /// a games save was 452 bitmap reads on a 238 GB card),
    /// this costs the data sectors and the entry. A power cut leaves the
    /// old entry (size and time) with some or all of the new data sectors
    /// (data reach the card before the entry): no cluster is ever in
    /// question, the volume needs no repair; the file reads as the new
    /// content cut or padded to the old size.
    pub async fn rewrite(&mut self, f: &mut File, data: &[u8]) -> Result<bool, D::Error> {
        if f.flags & WRITE == 0 {
            return Err(Error::ReadOnly);
        }
        let need = (data.len() as u64).div_ceil(u64::from(self.g.cluster_bytes()));
        if data.is_empty() || f.first == 0 || u64::from(f.clusters) != need {
            return Ok(false);
        }
        self.unless_known(f).await?;
        self.begin_write().await?;
        f.pos = 0;
        // Nothing of the old content is valid any more: every sector the
        // write touches is fresh (filled, not read).
        f.valid = 0;
        let r = self.write_data(f, Some(data), data.len() as u64).await;
        f.size = f.pos;
        f.valid = f.pos;
        f.flags |= DIRTY | MODIFIED;
        r.map(|()| true)
    }

    /// Truncate or extend. exFAT extends by allocation only (the new range
    /// reads as zeros through the valid-data length); FAT zero-fills.
    pub async fn set_len(&mut self, f: &mut File, len: u64) -> Result<(), D::Error> {
        if f.flags & WRITE == 0 {
            return Err(Error::ReadOnly);
        }
        let exfat = self.g.is_exfat();
        if !exfat && len > FAT_MAX {
            return Err(Error::FileTooLarge);
        }
        self.must_be_there(f).await?;
        self.begin_write().await?;
        let cbits = self.g.cbits();
        if len > f.size {
            if exfat {
                let need = u32::try_from(len.div_ceil(1 << cbits)).map_err(|_| Error::FileTooLarge)?;
                if need > 0 {
                    self.extend(f, need - 1, need - 1).await?;
                }
                f.size = len;
                f.flags |= DIRTY | MODIFIED;
            } else {
                let save = f.pos;
                f.pos = f.size;
                let gap = len - f.size;
                let r = self.write_data(f, None, gap).await;
                f.pos = save;
                r?;
            }
            return Ok(());
        }
        if len == f.size {
            return Ok(());
        }
        let keep = u32::try_from(len.div_ceil(1 << cbits)).unwrap_or(u32::MAX);
        let old = f.clusters;
        let contig = f.flags & CONTIG != 0;
        f.size = len;
        f.valid = f.valid.min(len);
        f.flags |= DIRTY | MODIFIED;
        if keep >= old || f.first == 0 {
            return Ok(());
        }
        let (last, tail) = if keep == 0 {
            (0, f.first)
        } else {
            let last = self.cluster_at(f, keep - 1, u32::MAX).await?.ok_or(Error::Corrupt)?;
            let tail = if contig {
                last + 1
            } else {
                match self.fat_get(last).await? {
                    Link::Next(n) => n,
                    _ => return Err(Error::Corrupt),
                }
            };
            (last, tail)
        };
        let knows = self.knows(f.cuts);
        if keep == 0 {
            f.first = 0;
        }
        f.clusters = keep;
        f.run_len = 0;
        // Entry first (on disk), then release: a cut leaks, never cross-links.
        self.change_entry(f).await?;
        self.cache.flush(&mut self.dev).await?;
        if contig {
            self.free_chain(tail, Chain::Row(old - keep), None).await?;
        } else {
            let most = if exfat { old - keep } else { u32::MAX };
            self.free_chain(tail, Chain::Links(most), (keep > 0).then_some(last)).await?;
        }
        if knows {
            f.cuts = self.cuts;
        }
        Ok(())
    }

    /// exFAT: declare the whole allocated size valid without writing it
    /// (valid-data length := size). For raw-LBA scratch files filled through
    /// [`Volume::extents`]: whatever the clusters hold becomes file content,
    /// so only use it on files whose every sector the caller writes. FAT:
    /// no effect (FAT has no valid-data length).
    pub async fn mark_valid(&mut self, f: &mut File) -> Result<(), D::Error> {
        if f.flags & WRITE == 0 {
            return Err(Error::ReadOnly);
        }
        if self.g.is_exfat() && f.valid != f.size {
            self.begin_write().await?;
            f.valid = f.size;
            f.flags |= DIRTY | MODIFIED;
        }
        Ok(())
    }

    /// Write the file's directory entry (size, first cluster, flags, time).
    async fn update_entry(&mut self, f: &mut File) -> Result<(), D::Error> {
        if f.flags & DIRTY == 0 {
            return Ok(());
        }
        self.must_be_there(f).await?;
        self.change_entry(f).await
    }

    /// [`Volume::must_be_there`], if anything was removed or cut since the file was opened.
    async fn unless_known(&mut self, f: &File) -> Result<(), D::Error> {
        if self.knows(f.cuts) { Ok(()) } else { self.must_be_there(f).await }
    }

    /// [`Error::NotFound`] unless the file's entry is where it was when it was opened. If somebody has removed or renamed
    /// it meanwhile, its clusters and the place of its entry can be another file's.
    async fn must_be_there(&mut self, f: &File) -> Result<(), D::Error> {
        let loc = f.loc();
        let e = self.raw_at(loc.cluster, loc.off).await?;
        let (is_file, first, tag) = if self.g.is_exfat() {
            let next = self.loc_next(loc).await?;
            let s = self.raw_at(next.cluster, next.off).await?;
            (e[0] == 0x85 && e[4] & ATTR_DIR == 0 && s[0] == 0xC0, rd32(&s, 20), tag(&name_of_hash(rd16(&s, 4))))
        } else {
            let all = if self.g.kind == FsKind::Fat32 { 0x0FFF_FFFF } else { 0xFFFF };
            let first = (u32::from(rd16(&e, 20)) << 16 | u32::from(rd16(&e, 26))) & all;
            // Neither a folder nor a part of a long name.
            (!matches!(e[0], 0 | 0xE5) && e[11] & (ATTR_DIR | 0x08) == 0, first, tag(&e[..11]))
        };
        let want = if f.flags & FRESH != 0 { 0 } else { f.first };
        // The next file may have the same place and the same first cluster, but hardly the same name as well.
        if is_file && first == want && tag == f.tag { Ok(()) } else { Err(Error::NotFound) }
    }

    async fn change_entry(&mut self, f: &mut File) -> Result<(), D::Error> {
        let (d, t) = self.now.to_fat();
        let modified = f.flags & MODIFIED != 0;
        let first = f.first;
        let size = f.size;
        if self.g.is_exfat() {
            let valid = f.valid;
            let contig = f.flags & CONTIG != 0;
            let ts = (u32::from(d) << 16) | u32::from(t);
            let tenms = self.now.tenms();
            let mut pair = self.exfat_pair(f.loc()).await?;
            let [e, s] = &mut pair;
            s[1] = (s[1] & !3) | u8::from(first != 0) | if contig && first != 0 { 2 } else { 0 };
            s[8..16].copy_from_slice(&valid.to_le_bytes());
            s[20..24].copy_from_slice(&first.to_le_bytes());
            s[24..32].copy_from_slice(&size.to_le_bytes());
            if modified {
                e[4] |= ATTR_ARCHIVE;
                e[12..16].copy_from_slice(&ts.to_le_bytes());
                e[16..20].copy_from_slice(&ts.to_le_bytes());
                e[21] = tenms;
            }
            self.exfat_put(f.loc(), &mut pair).await?;
        } else {
            let size32 = size.min(FAT_MAX) as u32;
            self.modify_entry(f.loc(), |e| {
                e[20..22].copy_from_slice(&((first >> 16) as u16).to_le_bytes());
                e[26..28].copy_from_slice(&(first as u16).to_le_bytes());
                e[28..32].copy_from_slice(&size32.to_le_bytes());
                if modified {
                    e[11] |= ATTR_ARCHIVE;
                    e[18..20].copy_from_slice(&d.to_le_bytes());
                    e[22..24].copy_from_slice(&t.to_le_bytes());
                    e[24..26].copy_from_slice(&d.to_le_bytes());
                }
            })
            .await?;
        }
        f.flags &= !(DIRTY | MODIFIED | FRESH);
        Ok(())
    }

    /// `fsync`: write the file's entry, then flush the whole volume.
    pub async fn flush_file(&mut self, f: &mut File) -> Result<(), D::Error> {
        if f.flags & WRITE != 0 {
            self.update_entry(f).await?;
            self.flush().await?;
        }
        Ok(())
    }

    /// The file's directory entry written into the sector cache (size,
    /// first cluster, time), without flushing the volume: with
    /// [`Volume::flush_step`] after it, [`Volume::close`] in steps.
    pub async fn write_entry(&mut self, f: &mut File) -> Result<(), D::Error> {
        if f.flags & WRITE != 0 {
            self.update_entry(f).await?;
        }
        Ok(())
    }

    /// Flush and drop a file handle.
    pub async fn close(&mut self, mut f: File) -> Result<(), D::Error> {
        self.flush_file(&mut f).await
    }

    // ---------------------------------------------------------- extents

    /// Start mapping a file to device runs.
    pub fn extents(&self, f: &File) -> ExtentIter {
        ExtentIter {
            first: f.first,
            clusters: f.clusters,
            size: f.size,
            contig: f.flags & CONTIG != 0,
            next: Place::start(f.first),
        }
    }

    /// Next contiguous run, or `None` after the last.
    pub async fn next_extent(&mut self, it: &mut ExtentIter) -> Result<Option<Extent>, D::Error> {
        if it.first == 0 || it.next.idx >= it.clusters {
            return Ok(None);
        }
        let spc_shift = self.g.spc_shift;
        let total_sectors = it.size.div_ceil(512);
        let i = it.next.idx;
        let start_sector = u64::from(i) << spc_shift;
        if start_sector >= total_sectors {
            it.next.idx = it.clusters;
            return Ok(None);
        }
        let c = it.next.cluster;
        // A file longer than the volume is damaged.
        if !self.g.valid_cluster(c) || it.clusters > self.g.cluster_count {
            return Err(Error::Corrupt);
        }
        if it.contig {
            if it.clusters - i > self.g.cluster_count + 2 - c {
                return Err(Error::Corrupt);
            }
            it.next.idx = it.clusters;
        } else {
            loop {
                if it.next.idx + 1 >= it.clusters {
                    it.next.idx = it.clusters;
                    break;
                }
                match self.fat_get(it.next.cluster).await? {
                    Link::Next(n) if it.next.step(n) => {}
                    _ => return Err(Error::Corrupt),
                }
                if it.next.run == 0 {
                    break;
                }
            }
        }
        let len = it.next.idx - i;
        let sectors = (u64::from(len) << spc_shift).min(total_sectors - start_sector);
        Ok(Some(Extent {
            lba: self.g.cluster_lba(c),
            sectors: u32::try_from(sectors).map_err(|_| Error::FileTooLarge)?,
            offset: u64::from(i) << self.g.cbits(),
        }))
    }

    /// True if the file occupies one contiguous run (or none).
    pub async fn is_contiguous(&mut self, f: &File) -> Result<bool, D::Error> {
        if f.flags & CONTIG != 0 {
            return Ok(true);
        }
        let mut it = self.extents(f);
        let mut n = 0;
        while self.next_extent(&mut it).await?.is_some() {
            n += 1;
            if n > 1 {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// Compile-time checks that also run for the device target.
const _: () = assert!(core::mem::size_of::<File>() <= 64);
const _: () = assert!(core::mem::size_of::<crate::DirCursor>() <= 48);

#[cfg(test)]
mod tests {
    use super::*;

    use crate::{BlockDevice, CacheSlot, DirCursor, DirEntry, MountOptions, Sector, Volume};
    use core::mem::{size_of, size_of_val};

    struct NullDev;
    impl BlockDevice for NullDev {
        type Error = ();
        async fn read(&mut self, _: u32, _: &mut [Sector]) -> core::result::Result<(), ()> {
            Ok(())
        }
        async fn write(&mut self, _: u32, _: &[Sector]) -> core::result::Result<(), ()> {
            Ok(())
        }
        fn sector_count(&self) -> u32 {
            0
        }
    }

    /// RAM figures quoted in the README (host build; pointers are 8 bytes
    /// here and 4 on the device, so the device figures are at most these).
    #[test]
    fn ram_figures() {
        assert!(size_of::<File>() <= 64, "File {}", size_of::<File>());
        assert_eq!(size_of::<Option<File>>(), size_of::<File>());
        assert!(size_of::<DirCursor>() <= 48, "DirCursor {}", size_of::<DirCursor>());
        let vol = size_of::<Volume<'_, NullDev>>();
        assert!(vol <= 304, "Volume {vol}");
        let mut slots = [CacheSlot::EMPTY, CacheSlot::EMPTY];
        let m = Volume::mount(NullDev, &mut slots, MountOptions::default());
        let mount_fut = size_of_val(&m);
        drop(m);
        std::println!(
            "File {} B, DirCursor {} B, DirEntry {} B, CacheSlot {} B, Volume (w/o device) {} B",
            size_of::<File>(),
            size_of::<DirCursor>(),
            size_of::<DirEntry>(),
            size_of::<CacheSlot>(),
            vol
        );
        std::println!("future sizes: mount {mount_fut} B");
    }
}
