//! Host-side block devices and a tiny executor (feature `std`).
//!
//! * [`RamDisk`]: an image in memory.
//! * [`SparseDisk`]: a large image in memory of which only the written sectors
//!   take room; copies are cheap.
//! * [`FileDisk`]: an image file; optionally skips writing all-zero sectors
//!   onto ranges that already read as zero, which keeps sparse test images
//!   sparse.
//! * [`FaultyDisk`]: wraps a device and simulates a power cut: after a
//!   chosen number of sector writes every write fails (a multi-sector write
//!   that crosses the point is torn), and reads keep working.
//! * [`block_on`]: polls a future to completion with a no-op waker (the host
//!   devices never return `Pending`).

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;
use std::vec::Vec;

use crate::FsKind;
use crate::block::{BlockDevice, SECTOR_SIZE, Sector};

/// Errors of the host devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostError {
    /// Host I/O failed.
    Io(std::io::ErrorKind),
    /// Access beyond the end of the image.
    OutOfRange,
    /// The simulated power is off.
    PowerCut,
}

/// Run a future to completion on the current thread.
pub fn block_on<F: core::future::Future>(f: F) -> F::Output {
    let mut f = core::pin::pin!(f);
    let waker = core::task::Waker::noop();
    let mut cx = core::task::Context::from_waker(waker);
    loop {
        if let core::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

/// Makes the calls that work in steps ([`crate::Volume::reach`] and those beside it) say [`crate::Error::Again`]
/// where there was no need. With `HANDOS_FS_AGAIN` in the environment all tests of whoever uses a volume run like that
/// and must come to the same results: a number for so many calls after each mount, or `random` for every other one.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Again {
    Left(u32),
    Random(u32),
}

impl Again {
    pub(crate) fn from_env() -> Again {
        static CHOICE: std::sync::LazyLock<Again> = std::sync::LazyLock::new(|| {
            let v = std::env::var("HANDOS_FS_AGAIN").unwrap_or_default();
            if v == "random" { Again::Random(1) } else { Again::Left(v.parse().unwrap_or(0)) }
        });
        *CHOICE
    }

    pub(crate) fn next(&mut self) -> bool {
        match self {
            Again::Left(0) => false,
            Again::Left(n) => {
                *n -= 1;
                true
            }
            Again::Random(x) => {
                *x = x.wrapping_mul(0x9E37_79B1).wrapping_add(0x7F4A_7C15);
                *x >> 31 == 0
            }
        }
    }
}

/// For tests that count steps: whether some of them do nothing, because `HANDOS_FS_AGAIN` is set.
#[must_use]
pub fn plays_again() -> bool {
    !matches!(Again::from_env(), Again::Left(0))
}

/// An in-memory image.
#[derive(Clone)]
pub struct RamDisk {
    /// Image bytes (length a multiple of 512).
    pub data: Vec<u8>,
    /// Sector reads/writes issued.
    pub reads: u64,
    /// Sector writes issued.
    pub writes: u64,
}

impl RamDisk {
    /// Zero-filled image of `sectors` sectors.
    #[must_use]
    pub fn new(sectors: u32) -> Self {
        RamDisk { data: std::vec![0; sectors as usize * SECTOR_SIZE], reads: 0, writes: 0 }
    }
    /// Wrap existing bytes (padded to whole sectors).
    #[must_use]
    pub fn from_bytes(mut data: Vec<u8>) -> Self {
        let pad = data.len().next_multiple_of(SECTOR_SIZE);
        data.resize(pad, 0);
        RamDisk { data, reads: 0, writes: 0 }
    }
    /// Load an image file.
    pub fn load(path: &Path) -> std::io::Result<Self> {
        Ok(Self::from_bytes(fs::read(path)?))
    }
    /// Save to an image file; empty parts take no room on the disk.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let blocks = self.data.chunks(4096).enumerate().map(|(i, b)| (i as u64 * 4096, b));
        save_sparse(path, self.data.len() as u64, blocks)
    }
    fn range(&self, lba: u32, n: usize) -> Result<core::ops::Range<usize>, HostError> {
        // In sectors, as the bytes may be more than 32 bits hold.
        let (s, all) = (lba as usize, self.data.len() / SECTOR_SIZE);
        if s > all || n > all - s {
            return Err(HostError::OutOfRange);
        }
        Ok(s * SECTOR_SIZE..(s + n) * SECTOR_SIZE)
    }
}

impl BlockDevice for RamDisk {
    type Error = HostError;
    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), HostError> {
        let r = self.range(lba, buf.len())?;
        buf.as_flattened_mut().copy_from_slice(&self.data[r]);
        self.reads += buf.len() as u64;
        Ok(())
    }
    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), HostError> {
        let r = self.range(lba, buf.len())?;
        self.data[r].copy_from_slice(buf.as_flattened());
        self.writes += buf.len() as u64;
        Ok(())
    }
    fn sector_count(&self) -> u32 {
        (self.data.len() / SECTOR_SIZE) as u32
    }
}

/// Write `blocks` (offset, bytes) into a new file of `len` bytes, leaving out the empty ones.
fn save_sparse<'a>(path: &Path, len: u64, blocks: impl Iterator<Item = (u64, &'a [u8])>) -> std::io::Result<()> {
    let mut f = fs::File::create(path)?;
    f.set_len(len)?;
    for (at, b) in blocks {
        if b.iter().any(|&x| x != 0) {
            f.seek(SeekFrom::Start(at))?;
            f.write_all(b)?;
        }
    }
    Ok(())
}

/// An image in memory that starts empty (all zero) and keeps only the sectors written. A clone shares what was
/// there before it, so that a test can try many ends of one beginning.
#[derive(Clone, Default)]
pub struct SparseDisk {
    base: Arc<HashMap<u32, Sector>>,
    new: HashMap<u32, Sector>,
    sectors: u32,
    /// Sector reads issued.
    pub reads: u64,
    /// Sector writes issued.
    pub writes: u64,
}

impl SparseDisk {
    /// An empty image of `sectors` sectors.
    #[must_use]
    pub fn new(sectors: u32) -> Self {
        SparseDisk { sectors, ..SparseDisk::default() }
    }
    /// Make what is on the disk now the part that clones share.
    #[must_use]
    pub fn freeze(mut self) -> Self {
        let mut all = Arc::unwrap_or_clone(self.base);
        all.extend(self.new.drain());
        SparseDisk { base: Arc::new(all), sectors: self.sectors, ..SparseDisk::default() }
    }
    /// One sector.
    #[must_use]
    pub fn sector(&self, lba: u32) -> Sector {
        self.new.get(&lba).or_else(|| self.base.get(&lba)).copied().unwrap_or([0; SECTOR_SIZE])
    }
    /// Change one sector behind the file system's back.
    pub fn set_sector(&mut self, lba: u32, s: &Sector) {
        self.new.insert(lba, *s);
    }
    /// What begins at sector `start`, as a disk of its own.
    ///
    /// # Panics
    /// If that is behind the end.
    #[must_use]
    pub fn part(&self, start: u32) -> Self {
        let mut part = Self::new(self.sectors.checked_sub(start).expect("a sector of this disk"));
        let all = self.base.iter().chain(&self.new).filter(|(lba, _)| **lba >= start);
        part.new = all.map(|(lba, s)| (lba - start, *s)).collect();
        part
    }
    /// The whole image.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        (0..self.sectors).flat_map(|i| self.sector(i)).collect()
    }
    /// Save to an image file; empty parts take no room on the disk.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let old = self.base.iter().filter(|(lba, _)| !self.new.contains_key(lba));
        let blocks = old.chain(&self.new).map(|(&lba, s)| (u64::from(lba) * SECTOR_SIZE as u64, &s[..]));
        save_sparse(path, u64::from(self.sectors) * SECTOR_SIZE as u64, blocks)
    }
}

impl BlockDevice for SparseDisk {
    type Error = HostError;
    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), HostError> {
        if u64::from(lba) + buf.len() as u64 > u64::from(self.sectors) {
            return Err(HostError::OutOfRange);
        }
        for (s, i) in buf.iter_mut().zip(lba..) {
            *s = self.sector(i);
        }
        self.reads += buf.len() as u64;
        Ok(())
    }
    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), HostError> {
        if u64::from(lba) + buf.len() as u64 > u64::from(self.sectors) {
            return Err(HostError::OutOfRange);
        }
        for (s, i) in buf.iter().zip(lba..) {
            // An empty sector over an empty one stays unwritten.
            if self.new.contains_key(&i) || self.sector(i) != *s {
                self.new.insert(i, *s);
            }
        }
        self.writes += buf.len() as u64;
        Ok(())
    }
    fn sector_count(&self) -> u32 {
        self.sectors
    }
}

/// An empty file system in memory, for tests on a PC without `mkfs`. `cluster` is in sectors. FAT12 and FAT16, which
/// [`crate::format`] does not make because no card has them, are written here in their simplest form.
///
/// # Panics
/// If there is no such file system, for example a FAT16 with too few clusters.
#[must_use]
pub fn blank(kind: FsKind, cluster: u32, sectors: u32) -> SparseDisk {
    let mut d = SparseDisk::new(sectors);
    if matches!(kind, FsKind::Fat32 | FsKind::ExFat) {
        let mut buf = std::vec![[0u8; SECTOR_SIZE]; 64];
        let made = crate::format::format_with_clusters(&mut d, Some(kind), Some(cluster), 0x1234_ABCD, &mut buf);
        block_on(made).expect("a size that this file system can have");
        return d;
    }
    let bits = if kind == FsKind::Fat12 { 12 } else { 16 };
    let roots = 512u32;
    let clusters = |fat: u32| (sectors - 1 - 2 * fat - roots / 16) / cluster;
    let mut fat = 1u32;
    while (clusters(fat) + 2) * bits > fat * 4096 {
        fat += 1;
    }
    let range = if bits == 12 { 1..4085 } else { 4085..65_525 };
    assert!(range.contains(&clusters(fat)), "{} clusters make no FAT{bits}", clusters(fat));
    let mut s = [0u8; SECTOR_SIZE];
    s[..3].copy_from_slice(&[0xEB, 0x3C, 0x90]);
    s[3..11].copy_from_slice(b"TEST    ");
    s[11..13].copy_from_slice(&512u16.to_le_bytes());
    s[13] = cluster as u8;
    s[14] = 1;
    s[16] = 2;
    s[17..19].copy_from_slice(&(roots as u16).to_le_bytes());
    match u16::try_from(sectors) {
        Ok(n) => s[19..21].copy_from_slice(&n.to_le_bytes()),
        Err(_) => s[32..36].copy_from_slice(&sectors.to_le_bytes()),
    }
    s[21] = 0xF8;
    s[22..24].copy_from_slice(&(fat as u16).to_le_bytes());
    s[24] = 32;
    s[26] = 64;
    s[36] = 0x80;
    s[38] = 0x29;
    s[39..43].copy_from_slice(&0x1234_ABCDu32.to_le_bytes());
    s[43..54].copy_from_slice(b"NO NAME    ");
    s[54..62].copy_from_slice(if bits == 12 { b"FAT12   " } else { b"FAT16   " });
    s[510..].copy_from_slice(&[0x55, 0xAA]);
    d.set_sector(0, &s);
    let mut s = [0u8; SECTOR_SIZE];
    s[..4].copy_from_slice(&[0xF8, 0xFF, 0xFF, if bits == 12 { 0 } else { 0xFF }]);
    d.set_sector(1, &s);
    d.set_sector(1 + fat, &s);
    d
}

/// An image file used as a block device.
pub struct FileDisk {
    file: fs::File,
    sectors: u32,
    /// Skip writes of all-zero data over ranges that already read as zero.
    pub elide_zero_writes: bool,
    scratch: Vec<u8>,
}

impl FileDisk {
    /// Open an image file read/write.
    pub fn open(path: &Path) -> std::io::Result<Self> {
        let file = fs::OpenOptions::new().read(true).write(true).open(path)?;
        let len = file.metadata()?.len();
        Ok(FileDisk {
            file,
            sectors: u32::try_from(len / SECTOR_SIZE as u64).unwrap_or(u32::MAX),
            elide_zero_writes: false,
            scratch: Vec::new(),
        })
    }
    fn seek(&mut self, lba: u32, n: usize) -> Result<(), HostError> {
        if u64::from(lba) + n as u64 > u64::from(self.sectors) {
            return Err(HostError::OutOfRange);
        }
        self.file.seek(SeekFrom::Start(u64::from(lba) * SECTOR_SIZE as u64)).map_err(|e| HostError::Io(e.kind()))?;
        Ok(())
    }
}

impl BlockDevice for FileDisk {
    type Error = HostError;
    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), HostError> {
        self.seek(lba, buf.len())?;
        self.file.read_exact(buf.as_flattened_mut()).map_err(|e| HostError::Io(e.kind()))
    }
    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), HostError> {
        let bytes = buf.as_flattened();
        if self.elide_zero_writes && bytes.iter().all(|&b| b == 0) {
            self.seek(lba, buf.len())?;
            self.scratch.resize(bytes.len(), 0);
            let mut tmp = core::mem::take(&mut self.scratch);
            let r = self.file.read_exact(&mut tmp);
            let zero = r.is_ok() && tmp.iter().all(|&b| b == 0);
            self.scratch = tmp;
            if zero {
                return Ok(());
            }
        }
        self.seek(lba, buf.len())?;
        self.file.write_all(bytes).map_err(|e| HostError::Io(e.kind()))
    }
    async fn sync(&mut self) -> Result<(), HostError> {
        self.file.flush().map_err(|e| HostError::Io(e.kind()))
    }
    fn sector_count(&self) -> u32 {
        self.sectors
    }
}

/// Power-cut simulator.
pub struct FaultyDisk<D> {
    /// The wrapped device (holds the state "on the medium").
    pub inner: D,
    /// Sector writes still accepted; `None` = unlimited.
    pub writes_left: Option<u64>,
    /// Sector writes performed so far.
    pub writes_done: u64,
}

impl<D> FaultyDisk<D> {
    /// Cut the power after `writes` sector writes (`None`: never).
    pub fn new(inner: D, writes: Option<u64>) -> Self {
        FaultyDisk { inner, writes_left: writes, writes_done: 0 }
    }
    /// True once writes are being refused.
    pub fn is_cut(&self) -> bool {
        self.writes_left == Some(0)
    }
}

impl<D: BlockDevice<Error = HostError>> BlockDevice for FaultyDisk<D> {
    type Error = HostError;
    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), HostError> {
        self.inner.read(lba, buf).await
    }
    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), HostError> {
        let Some(left) = self.writes_left else {
            self.writes_done += buf.len() as u64;
            return self.inner.write(lba, buf).await;
        };
        let n = (buf.len() as u64).min(left) as usize;
        if n > 0 {
            self.inner.write(lba, &buf[..n]).await?;
        }
        self.writes_done += n as u64;
        self.writes_left = Some(left - n as u64);
        if n < buf.len() {
            return Err(HostError::PowerCut);
        }
        Ok(())
    }
    async fn sync(&mut self) -> Result<(), HostError> {
        if self.is_cut() {
            return Err(HostError::PowerCut);
        }
        self.inner.sync().await
    }
    fn sector_count(&self) -> u32 {
        self.inner.sector_count()
    }
}

/// Walk a whole volume (iteratively, bounded) reading every file; used by
/// the fuzz target and robustness tests. Returns (dirs, files, bytes).
/// Errors are returned, never panics.
pub fn exercise<D: BlockDevice>(
    vol: &mut crate::Volume<'_, D>,
    budget: u32,
) -> Result<(u32, u32, u64), crate::Error<D::Error>> {
    block_on(async {
        let mut stack: Vec<crate::DirCursor> = std::vec![vol.root()];
        let mut e = crate::DirEntry::new();
        let mut buf = std::vec![0u8; 4096];
        let (mut dirs, mut files, mut bytes) = (0u32, 0u32, 0u64);
        let mut steps = 0u32;
        while let Some(mut cur) = stack.pop() {
            dirs += 1;
            while vol.read_dir(&mut cur, &mut e).await? {
                steps += 1;
                if steps > budget {
                    return Ok((dirs, files, bytes));
                }
                let _ = e.name();
                if e.is_dir() {
                    if stack.len() < 16 {
                        stack.push(vol.dir_cursor(&e)?);
                    }
                } else {
                    files += 1;
                    let mut f = vol.open_entry(&e)?;
                    let mut it = vol.extents(&f);
                    let mut n = 0;
                    while vol.next_extent(&mut it).await?.is_some() {
                        n += 1;
                        if n > 64 {
                            break;
                        }
                    }
                    let mut total = 0u64;
                    loop {
                        let k = vol.read(&mut f, &mut buf).await?;
                        if k == 0 || total > 1 << 20 {
                            break;
                        }
                        total += k as u64;
                    }
                    bytes += total;
                }
            }
        }
        let _ = vol.free_clusters().await?;
        Ok((dirs, files, bytes))
    })
}

/// The read-only base of an [`OverlayDisk`]: borrowed, or shared and owned
/// (a simulator that builds its card at run time, e.g. the browser build).
#[derive(Clone, Debug)]
pub enum Base<'a> {
    /// A borrowed image.
    Borrowed(&'a [u8]),
    /// An image owned by everyone holding a clone.
    Shared(std::sync::Arc<[u8]>),
}

impl core::ops::Deref for Base<'_> {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Base::Borrowed(b) => b,
            Base::Shared(b) => b,
        }
    }
}

/// A read-only base image plus an in-memory overlay of written sectors.
/// Cheap to create per fuzz run even for large bases.
pub struct OverlayDisk<'a> {
    base: Base<'a>,
    sectors: u32,
    written: std::collections::HashMap<u32, Sector>,
}

impl<'a> OverlayDisk<'a> {
    /// Overlay over `base` (its length is rounded down to whole sectors).
    #[must_use]
    pub fn new(base: &'a [u8]) -> Self {
        Self::over(Base::Borrowed(base))
    }

    /// Overlay over a borrowed or shared base.
    #[must_use]
    pub fn over(base: Base<'a>) -> Self {
        OverlayDisk {
            sectors: u32::try_from(base.len() / SECTOR_SIZE).unwrap_or(u32::MAX),
            base,
            written: std::collections::HashMap::new(),
        }
    }
    fn sector(&self, lba: u32) -> Sector {
        if let Some(s) = self.written.get(&lba) {
            return *s;
        }
        let mut s = [0u8; SECTOR_SIZE];
        if let Some(src) = self.base.as_chunks::<SECTOR_SIZE>().0.get(lba as usize) {
            s.copy_from_slice(src);
        }
        s
    }
    /// Change one byte of the image.
    pub fn patch(&mut self, offset: usize, value: u8) {
        let Ok(lba) = u32::try_from(offset / SECTOR_SIZE) else {
            return;
        };
        if lba >= self.sectors {
            return;
        }
        let mut s = self.sector(lba);
        s[offset % SECTOR_SIZE] = value;
        self.written.insert(lba, s);
    }
    /// Number of sectors written or patched so far.
    #[must_use]
    pub fn dirty_sectors(&self) -> usize {
        self.written.len()
    }
}

impl BlockDevice for OverlayDisk<'_> {
    type Error = HostError;
    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), HostError> {
        if u64::from(lba) + buf.len() as u64 > u64::from(self.sectors) {
            return Err(HostError::OutOfRange);
        }
        for (k, s) in buf.iter_mut().enumerate() {
            *s = self.sector(lba + k as u32);
        }
        Ok(())
    }
    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), HostError> {
        if u64::from(lba) + buf.len() as u64 > u64::from(self.sectors) {
            return Err(HostError::OutOfRange);
        }
        for (k, s) in buf.iter().enumerate() {
            self.written.insert(lba + k as u32, *s);
        }
        Ok(())
    }
    fn sector_count(&self) -> u32 {
        self.sectors
    }
}

/// The images that [`fuzz_one`] damages: FAT12, FAT16, FAT32 and exFAT, each as small as it can be, with folders in
/// folders, long names and files in pieces. The same bytes every time, for the stored inputs name offsets in them.
#[must_use]
pub fn fuzz_bases() -> Vec<Vec<u8>> {
    let kinds = [(FsKind::Fat12, 256), (FsKind::Fat16, 8192), (FsKind::Fat32, 67_584), (FsKind::ExFat, 6144)];
    kinds.map(|(kind, sectors)| fuzz_base(blank(kind, 1, sectors)).to_bytes()).into()
}

fn fuzz_base(disk: SparseDisk) -> SparseDisk {
    use crate::OpenMode::CreateNew;
    let names = ["Пётр Ильич Чайковский", "Σύμφωνα με τον Αριστοτέλη", "日本語のファイル名", "Mixed Case Long Name"];
    let mut cache = [crate::CacheSlot::EMPTY; 4];
    block_on(async {
        let mut vol = crate::Volume::mount(disk, &mut cache, crate::MountOptions::default()).await?;
        vol.create_dir("/Music").await?;
        vol.create_dir("/Music/Пётр Ильич").await?;
        let mut a = vol.open("/Music/Пётр Ильич/frag a.bin", CreateNew).await?;
        let mut b = vol.open("/frag b.bin", CreateNew).await?;
        for k in 0..6u8 {
            vol.write(&mut a, &[k; 700]).await?;
            vol.write(&mut b, &[!k; 900]).await?;
        }
        vol.close(a).await?;
        vol.close(b).await?;
        for i in 0..12 {
            let f = vol.open(&std::format!("/Music/{} {i:05}.flac", names[i % 4]), CreateNew).await?;
            vol.close(f).await?;
        }
        let f = vol.open("/README.TXT", CreateNew).await?;
        vol.close(f).await?;
        let (disk, r) = vol.unmount().await;
        r.map(|()| disk)
    })
    .expect("an empty volume takes a few files")
}

/// One fuzz iteration: pick a base image with `data[0]`, apply byte patches
/// (`data[1..]` in 4-byte groups: 24-bit offset into the first 16 MiB, value),
/// mount, walk, optionally mutate (bit 7 of `data[0]`), flush, remount and
/// walk again. Errors are expected; panics and hangs are the bugs.
pub fn fuzz_one(bases: &[&[u8]], data: &[u8]) {
    let Some((&sel, rest)) = data.split_first() else {
        return;
    };
    if bases.is_empty() {
        return;
    }
    let base = bases[usize::from(sel) % bases.len()];
    let mut disk = OverlayDisk::new(base);
    let window = base.len().clamp(1, 1 << 24);
    for p in rest.as_chunks::<4>().0 {
        let off = (usize::from(p[0]) | (usize::from(p[1]) << 8) | (usize::from(p[2]) << 16)) % window;
        disk.patch(off, p[3]);
    }
    let writes = sel & 0x80 != 0;
    let mut cache = [crate::CacheSlot::EMPTY, crate::CacheSlot::EMPTY, crate::CacheSlot::EMPTY];
    let opts = crate::MountOptions { read_only: !writes, ..Default::default() };
    let Ok(mut vol) = block_on(crate::Volume::mount(&mut disk, &mut cache, opts)) else {
        return;
    };
    let _ = exercise(&mut vol, 3000);
    if !writes {
        return;
    }
    let _ = block_on(async {
        let _ = vol.create_dir("/fz").await;
        if let Ok(mut f) = vol.open("/fz/Ünïcødé fuzz name.bin", crate::OpenMode::Create).await {
            let _ = vol.write(&mut f, &[0xA5; 3000]).await;
            let _ = vol.set_len(&mut f, 700).await;
            let _ = vol.close(f).await;
        }
        let _ = vol.rename("/fz/Ünïcødé fuzz name.bin", "/moved.bin").await;
        let mut cur = vol.root();
        let mut e = crate::DirEntry::new();
        if vol.read_dir(&mut cur, &mut e).await.unwrap_or(false) {
            let mut p = std::string::String::from("/");
            p.push_str(e.name());
            let _ = vol.remove(&p).await;
        }
        vol.flush().await
    });
    let mut cache = [crate::CacheSlot::EMPTY, crate::CacheSlot::EMPTY, crate::CacheSlot::EMPTY];
    if let Ok(mut vol) = block_on(crate::Volume::mount(&mut disk, &mut cache, crate::MountOptions::default())) {
        let _ = exercise(&mut vol, 3000);
    }
}
