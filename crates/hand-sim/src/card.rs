//! The card in the slot: an image file, or one in memory with samples.

use hand_fs::host::{FileDisk, HostError, SparseDisk, blank, block_on};
use hand_fs::{BlockDevice, CacheSlot, DateTime, Error, FsKind, MountOptions, OpenMode, Sector, Volume, format};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs::File;
use std::path::Path;
use std::rc::Rc;

/// The size of a card made here.
const NEW: u64 = 1 << 30;
/// Of a card in memory: 64 MB.
const SECTORS: u32 = 64 << 11;

pub enum Card {
    Memory(SparseDisk),
    File(FileDisk),
    /// In memory, and somebody keeps elsewhere what is written.
    Watched(Watched),
}

/// A card in memory of which somebody else has a second handle: a clone is the
/// same card.
#[derive(Clone)]
pub struct Watched {
    disk: Rc<RefCell<SparseDisk>>,
    written: Rc<RefCell<BTreeSet<u32>>>,
}

impl Watched {
    /// An empty card, always the same one, with these sectors over it.
    #[must_use]
    pub fn new(saved: impl IntoIterator<Item = (u32, Sector)>) -> Self {
        let mut disk = blank(FsKind::ExFat, 8, SECTORS);
        saved.into_iter().filter(|(lba, _)| *lba < SECTORS).for_each(|(lba, s)| disk.set_sector(lba, &s));
        Self { disk: Rc::new(RefCell::new(disk)), written: Rc::default() }
    }

    /// Sectors that were written since the last call.
    #[must_use]
    pub fn take_written(&self) -> BTreeSet<u32> {
        self.written.take()
    }

    #[must_use]
    pub fn sector(&self, lba: u32) -> Sector {
        self.disk.borrow().sector(lba)
    }

    fn range(lba: u32, len: usize) -> Result<std::ops::Range<u32>, HostError> {
        let end = u32::try_from(len).ok().and_then(|n| lba.checked_add(n)).filter(|e| *e <= SECTORS);
        end.map(|e| lba..e).ok_or(HostError::OutOfRange)
    }

    fn read(&self, lba: u32, buf: &mut [Sector]) -> Result<(), HostError> {
        let disk = self.disk.borrow();
        Self::range(lba, buf.len())?.zip(buf).for_each(|(i, s)| *s = disk.sector(i));
        Ok(())
    }

    fn write(&self, lba: u32, buf: &[Sector]) -> Result<(), HostError> {
        let all = Self::range(lba, buf.len())?;
        let mut disk = self.disk.borrow_mut();
        all.clone().zip(buf).for_each(|(i, s)| disk.set_sector(i, s));
        self.written.borrow_mut().extend(all);
        Ok(())
    }
}

impl BlockDevice for Card {
    type Error = HostError;
    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), HostError> {
        match self {
            Self::Memory(d) => d.read(lba, buf).await,
            Self::File(d) => d.read(lba, buf).await,
            Self::Watched(d) => d.read(lba, buf),
        }
    }
    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), HostError> {
        match self {
            Self::Memory(d) => d.write(lba, buf).await,
            Self::File(d) => d.write(lba, buf).await,
            Self::Watched(d) => d.write(lba, buf),
        }
    }
    async fn sync(&mut self) -> Result<(), HostError> {
        match self {
            Self::Memory(d) => d.sync().await,
            Self::File(d) => d.sync().await,
            Self::Watched(_) => Ok(()),
        }
    }
    fn sector_count(&self) -> u32 {
        match self {
            Self::Memory(d) => d.sector_count(),
            Self::File(d) => d.sector_count(),
            Self::Watched(_) => SECTORS,
        }
    }
}

const STORY: &str = include_str!("story.md");
const HELLO: &str = "This card is in the memory of the simulator. What is changed on it is forgotten.\n\n\
                     With --card FILE the simulator uses an image of a real card.\n";

impl Card {
    /// A card in memory, 64 MB, exFAT.
    #[must_use]
    pub fn empty() -> Self {
        Self::Memory(blank(FsKind::ExFat, 8, SECTORS))
    }

    /// The same with a book, two tunes and a few other files.
    #[must_use]
    pub fn sample() -> Self {
        let mut card = Self::empty();
        put(&mut card, "/Read me.txt", HELLO.as_bytes()).expect("the card in memory has room");
        for (path, bytes) in samples() {
            put(&mut card, path, &bytes).expect("the card in memory has room");
        }
        card
    }

    /// The image in this file. If there is no such file, a new card of 1 GB
    /// is made, which takes only as much of the disk as it holds.
    ///
    /// # Errors
    /// A sentence about what went wrong.
    pub fn open(path: &Path) -> Result<Self, String> {
        let bad = |e: std::io::Error| format!("{}: {e}", path.display());
        if path.exists() {
            return Ok(Self::File(FileDisk::open(path).map_err(bad)?));
        }
        File::create_new(path).and_then(|f| f.set_len(NEW)).map_err(bad)?;
        let mut disk = FileDisk::open(path).map_err(bad)?;
        disk.elide_zero_writes = true;
        let mut buf = vec![[0; 512]; 64];
        block_on(format::format(&mut disk, None, 0x4841_4e44, &mut buf)).map_err(|e| format!("no new card: {e:?}"))?;
        Ok(Self::File(disk))
    }

    /// Whether there is a file system on it.
    ///
    /// # Errors
    /// Those of the file system.
    pub fn look(&mut self) -> Result<(), Error<HostError>> {
        let options = MountOptions { read_only: true, ..MountOptions::default() };
        block_on(Volume::mount(self, &mut [CacheSlot::EMPTY; 8], options)).map(|_| ())
    }

    /// The file system on it, for good.
    ///
    /// # Errors
    /// Those of the file system: there may be none.
    pub fn mount(self) -> Result<Volume<'static, Self>, Error<HostError>> {
        // As many as the device has.
        let cache = Box::leak(vec![CacheSlot::EMPTY; 8].into_boxed_slice());
        block_on(Volume::mount(self, cache, MountOptions::default()))
    }
}

/// A book, two tunes and two pictures, all made here.
#[must_use]
pub fn samples() -> [(&'static str, Vec<u8>); 5] {
    [
        ("/Books/The Fog Bell.md", STORY.into()),
        ("/Music/Pier/01 Fog Bell.wav", tune("Fog Bell", 1, &[0, 7, 12, 7, 3, 10, 15, 10], 700)),
        ("/Music/Pier/02 Low Tide.wav", tune("Low Tide", 2, &[12, 10, 7, 5, 3, 5, 0, -5], 450)),
        ("/Pictures/Pier.bmp", bitmap(360, 270, pier)),
        ("/Pictures/Shapes/Ball.bmp", bitmap(200, 300, ball)),
    ]
}

/// A picture as a BMP file. `at` gives the grey at a place, 255 for white.
#[must_use]
pub fn bitmap(width: i32, height: i32, at: fn(i32, i32) -> i32) -> Vec<u8> {
    let row = (width * 3 + 3) / 4 * 4;
    let mut b = b"BM".to_vec();
    let head = [54 + row * height, 0, 54, 40, width, height, 1 | 24 << 16, 0, 0, 0, 0, 0, 0];
    b.extend(head.iter().flat_map(|v| v.to_le_bytes()));
    for y in (0..height).rev() {
        let start = b.len();
        b.extend((0..width).flat_map(|x| [at(x, y).clamp(0, 255) as u8; 3]));
        b.resize(start + row as usize, 0);
    }
    b
}

/// A tune of plucked notes, twice, as a WAV file with names in it. The notes are
/// in semitones above a low A, each so many milliseconds long.
fn tune(title: &str, number: u8, notes: &[i32], ms: usize) -> Vec<u8> {
    const RATE: usize = 16_000;
    let long = RATE * ms / 1000;
    let mut sound = Vec::new();
    for n in notes.iter().chain(notes) {
        let hz = 220. * 2f64.powf(f64::from(*n) / 12.);
        sound.extend((0..long).flat_map(|i| {
            let t = i as f64 / RATE as f64;
            let wave = (t * hz * std::f64::consts::TAU).sin() + 0.4 * (t * hz * 2. * std::f64::consts::TAU).sin();
            // Struck at once, and at its end silent.
            let loud = (t * 200.).min(1.) * (-3. * t).exp() * ((long - i) as f64 / 400.).min(1.);
            ((wave * loud * 9000.) as i16).to_le_bytes()
        }));
    }
    let chunk = |id: &[u8], data: &[u8]| {
        let mut c = [id, &(data.len() as u32).to_le_bytes(), data].concat();
        c.resize(c.len().next_multiple_of(2), 0);
        c
    };
    let mut format = vec![1, 0, 1, 0];
    format.extend((RATE as u32).to_le_bytes());
    format.extend((RATE as u32 * 2).to_le_bytes());
    format.extend([2, 0, 16, 0]);
    let names = [("INAM", title), ("IART", "The Simulator"), ("IPRD", "Pier"), ("ITRK", &number.to_string())];
    let mut list = b"INFO".to_vec();
    names.iter().for_each(|(id, text)| list.extend(chunk(id.as_bytes(), text.as_bytes())));
    let all = [b"WAVE".to_vec(), chunk(b"fmt ", &format), chunk(b"LIST", &list), chunk(b"data", &sound)].concat();
    chunk(b"RIFF", &all)
}

/// A pier with a lamp at night.
fn pier(x: i32, y: i32) -> i32 {
    let far = |cx: i32, cy: i32| (x - cx).pow(2) + (y - cy).pow(2);
    let post = (250..256).contains(&x) && (90..190).contains(&y);
    let deck = x > 140 && (180..190).contains(&y);
    let legs = x > 140 && y >= 190 && x % 36 < 6;
    match () {
        () if far(253, 84) < 81 => 255,
        () if post || deck || legs => 0,
        // The lamp lights the sky, and the water below it.
        () if y < 200 => 40 + 1_600_000 / (far(253, 84) + 9000),
        () => 30 + 100 * i32::from((y + x / 40) % 7 < 2) * 60 / (60 + (x - 253).abs()),
    }
}

/// A ball in the light.
fn ball(x: i32, y: i32) -> i32 {
    let far = |cx: i32, cy: i32| (x - cx).pow(2) + (y - cy).pow(2);
    match () {
        () if far(100, 140) < 4900 => 250 - far(75, 110) / 45,
        // Its shadow.
        () if (x - 115).pow(2) + 9 * (y - 222).pow(2) < 4900 => 90,
        () => 150 + y / 4,
    }
}

/// Copies a file to the card, over an older one, and makes its folders.
///
/// # Errors
/// Those of the file system.
pub fn put(card: &mut Card, path: &str, bytes: &[u8]) -> Result<(), Error<HostError>> {
    let mut cache = vec![CacheSlot::EMPTY; 8];
    block_on(async {
        let mut v = Volume::mount(card, &mut cache, MountOptions::default()).await?;
        // The day on which the simulator lives.
        v.set_time(DateTime { year: 2026, month: 12, day: 24, hour: 9, ..DateTime::DEFAULT });
        for (i, _) in path.match_indices('/').skip(1) {
            match v.create_dir(&path[..i]).await {
                Ok(()) | Err(Error::AlreadyExists) => {}
                Err(e) => return Err(e),
            }
        }
        let mut f = v.open(path, OpenMode::Truncate).await?;
        v.write(&mut f, bytes).await?;
        v.close(f).await?;
        v.unmount().await.1
    })
}
