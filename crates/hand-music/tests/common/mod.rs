//! A deck with everything around it that the device has: a card that takes its
//! time, and a converter that wants sound whether there is any or not. The
//! time is a number that the card and the converter count up, so the tests
//! are as fast as the PC and always the same.

#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::task::{Context, Poll, Wake, Waker};

use embassy_sync::blocking_mutex::raw::NoopRawMutex as Raw;
use hand_fs::host::{HostError, SparseDisk, blank, block_on};
use hand_fs::{BlockDevice, CacheSlot, FsKind, MountOptions, OpenMode, Sector, Volume};
use hand_music::{ARENA, Bench, Deck, FRAMES, Memory, Music, Out, Reader, STREAM, Shelf, Speaker};

/// What the card does with its time, and what goes wrong with it.
#[derive(Default)]
pub struct Card {
    /// Microseconds since the start.
    pub now: Cell<u64>,
    pub per_access: Cell<u64>,
    pub per_sector: Cell<u64>,
    /// At this time it falls silent for so long, once.
    pub stall: Cell<Option<(u64, u64)>>,
    /// Between these times every read fails.
    pub broken: Cell<(u64, u64)>,
    /// Sector writes until the power is cut.
    pub writes_left: Cell<Option<u64>>,
    pub reads: Cell<u64>,
    pub writes: Cell<u64>,
    /// The longest that one access took.
    pub longest: Cell<u64>,
}

impl Card {
    /// The speed that the device's card has today, 1 MB/s with a millisecond
    /// for each access.
    pub fn slow() -> Rc<Self> {
        let c = Self::default();
        c.per_access.set(1000);
        c.per_sector.set(500);
        Rc::new(c)
    }

    fn pass(&self, sectors: usize) {
        let mut us = self.per_access.get() + self.per_sector.get() * sectors as u64;
        if let Some((_, long)) = self.stall.get().filter(|s| s.0 <= self.now.get()) {
            self.stall.set(None);
            us += long;
        }
        self.now.set(self.now.get() + us);
    }
}

pub struct SlowDisk {
    pub disk: Rc<RefCell<SparseDisk>>,
    pub card: Rc<Card>,
}

impl BlockDevice for SlowDisk {
    type Error = HostError;
    async fn read(&mut self, lba: u32, buf: &mut [Sector]) -> Result<(), HostError> {
        self.card.pass(buf.len());
        self.card.reads.set(self.card.reads.get() + buf.len() as u64);
        let (from, to) = self.card.broken.get();
        if (from..to).contains(&self.card.now.get()) {
            return Err(HostError::OutOfRange);
        }
        block_on(self.disk.borrow_mut().read(lba, buf))
    }
    async fn write(&mut self, lba: u32, buf: &[Sector]) -> Result<(), HostError> {
        self.card.pass(buf.len());
        self.card.writes.set(self.card.writes.get() + buf.len() as u64);
        let mut n = buf.len();
        if let Some(left) = self.card.writes_left.get() {
            n = n.min(left as usize);
            self.card.writes_left.set(Some(left - n as u64));
        }
        block_on(self.disk.borrow_mut().write(lba, &buf[..n]))?;
        if n < buf.len() { Err(HostError::PowerCut) } else { Ok(()) }
    }
    fn sector_count(&self) -> u32 {
        self.disk.borrow().sector_count()
    }
}

/// A card with these files; folders are made as needed.
pub fn card_with(files: &[(&str, &[u8])]) -> SparseDisk {
    let mut disk = blank(FsKind::Fat32, 8, 600_000);
    add_files(&mut disk, files);
    disk.freeze()
}

pub fn add_files(disk: &mut SparseDisk, files: &[(&str, &[u8])]) {
    let mut cache = vec![CacheSlot::EMPTY; 8];
    let opts = MountOptions { read_only: false, write_prefix: None, partition: None };
    let mut vol = block_on(Volume::mount(disk, &mut cache, opts)).expect("mount");
    block_on(async {
        for (path, data) in files {
            for (i, _) in path.match_indices('/').skip(1) {
                let _ = vol.create_dir(&path[..i]).await;
            }
            let mut f = vol.open(path, OpenMode::Create).await.unwrap_or_else(|_| panic!("create {path}"));
            for part in data.chunks(1 << 16) {
                vol.write(&mut f, part).await.expect("write");
            }
            vol.close(f).await.expect("close");
        }
    });
}

struct Flag(AtomicBool);

impl Wake for Flag {
    fn wake(self: Arc<Self>) {
        self.0.store(true, SeqCst);
    }
}

/// Everything, put together and running.
pub struct Rig<'d> {
    pub deck: &'d Deck<'d, Raw>,
    pub music: Music<'d, Raw>,
    pub reader: Reader<'d, Raw>,
    pub speaker: Speaker<'d, Raw>,
    pub volume: Volume<'d, SlowDisk>,
    pub card: Rc<Card>,
    engine: Pin<Box<dyn Future<Output = ()> + 'd>>,
    woken: Arc<Flag>,
    /// What came out of the converter: its rate, and the frames.
    pub heard: Vec<(u32, Vec<[i16; 2]>)>,
    pub rate: u32,
    /// The sound has been taken out up to here.
    spoken: u64,
    /// Blocks that the decoder may do in the time of one buffer of sound.
    pub speed: u32,
    pub steps: u64,
    /// The longest time that one step kept the card.
    pub longest: u64,
    /// Somebody else has the card for so long after each step.
    pub others: u64,
}

/// Frames that the converter takes at a time.
const BUFFER: usize = 256;

/// Runs `f` with a deck on this card.
pub fn with_rig<R>(disk: &Rc<RefCell<SparseDisk>>, card: &Rc<Card>, f: impl FnOnce(&mut Rig<'_>) -> R) -> R {
    with_opts(disk, card, false, f)
}

/// The same with so many bytes for the decoder.
pub fn with_arena<R>(
    disk: &Rc<RefCell<SparseDisk>>,
    card: &Rc<Card>,
    arena: usize,
    f: impl FnOnce(&mut Rig<'_>) -> R,
) -> R {
    with_all(disk, card, false, arena, f)
}

pub fn with_opts<R>(
    disk: &Rc<RefCell<SparseDisk>>,
    card: &Rc<Card>,
    read_only: bool,
    f: impl FnOnce(&mut Rig<'_>) -> R,
) -> R {
    with_all(disk, card, read_only, ARENA, f)
}

fn with_all<R>(
    disk: &Rc<RefCell<SparseDisk>>,
    card: &Rc<Card>,
    read_only: bool,
    arena: usize,
    f: impl FnOnce(&mut Rig<'_>) -> R,
) -> R {
    let mut cache = vec![CacheSlot::EMPTY; 8];
    let slow = SlowDisk { disk: disk.clone(), card: card.clone() };
    let opts = MountOptions { read_only, write_prefix: Some("/.handos"), partition: None };
    let volume = block_on(Volume::mount(slow, &mut cache, opts)).expect("mount");
    let mut stream = vec![0; STREAM];
    let frames: Vec<AtomicU32> = (0..FRAMES).map(|_| AtomicU32::new(0)).collect();
    let mut arena = vec![0; arena];
    let (mut bench, mut shelf) = (Box::new(Bench::new()), Box::new(Shelf::new()));
    let deck = Deck::<Raw>::new(Memory { stream: &mut stream, frames: &frames });
    let mut engine = deck.engine(&mut arena, &mut bench);
    let mut rig = Rig {
        deck: &deck,
        music: deck.music(),
        reader: deck.reader(&mut shelf),
        speaker: deck.speaker(),
        volume,
        card: card.clone(),
        engine: Box::pin(async move {
            engine.run().await;
        }),
        woken: Arc::new(Flag(AtomicBool::new(true))),
        heard: Vec::new(),
        rate: 44_100,
        spoken: card.now.get(),
        speed: 8,
        steps: 0,
        longest: 0,
        others: 0,
    };
    rig.music.set_volume(100);
    rig.reader.set_card(true);
    f(&mut rig)
}

impl Rig<'_> {
    pub fn now(&self) -> u64 {
        self.card.now.get()
    }

    /// The decoder and the converter up to the present time.
    fn catch_up(&mut self) {
        while self.spoken <= self.now() {
            for _ in 0..self.speed {
                // Only when somebody woke it, as an executor would.
                if !self.woken.0.swap(false, SeqCst) {
                    break;
                }
                let waker = Waker::from(self.woken.clone());
                let r = self.engine.as_mut().poll(&mut Context::from_waker(&waker));
                assert_eq!(r, Poll::Pending);
            }
            let mut out = [0; 2 * BUFFER];
            if let Out::Rate(r) = self.speaker.fill(&mut out, self.rate) {
                self.rate = r;
                self.speaker.fill(&mut out, r);
            }
            if self.heard.last().is_none_or(|h| h.0 != self.rate) {
                self.heard.push((self.rate, Vec::new()));
            }
            let to = &mut self.heard.last_mut().unwrap().1;
            to.extend(out.as_chunks().0.iter().map(|f: &[i32; 2]| f.map(|x| (x >> 16) as i16)));
            self.spoken += BUFFER as u64 * 1_000_000 / u64::from(self.rate);
        }
    }

    pub fn step(&mut self) -> bool {
        let before = self.now();
        let did = block_on(self.reader.step(&mut self.volume, (before / 1000) as u32));
        self.steps += 1;
        self.longest = self.longest.max(self.now() - before);
        let mut idle = u64::from(!did.more) * 100;
        self.card.now.set(self.now() + if did.urgent { 0 } else { self.others });
        self.catch_up();
        // Until somebody wants a step, or a tenth of a second is over.
        while idle > 0 {
            let ready = {
                let wanted = std::pin::pin!(self.reader.wanted());
                wanted.poll(&mut Context::from_waker(Waker::noop())).is_ready()
            };
            if ready {
                break;
            }
            idle -= 1;
            self.card.now.set(self.now() + 1000);
            self.catch_up();
        }
        did.more
    }

    pub fn run_ms(&mut self, ms: u64) {
        let end = self.now() + ms * 1000;
        while self.now() < end {
            // A disk without any delays still takes some time.
            self.card.now.set(self.now() + 20);
            self.step();
        }
    }

    /// Runs until `f` holds; not for more than `ms`.
    #[track_caller]
    pub fn until(&mut self, ms: u64, mut f: impl FnMut(&mut Self) -> bool) {
        let end = self.now() + ms * 1000;
        while !f(self) {
            assert!(self.now() < end, "it did not happen within {ms} ms");
            self.card.now.set(self.now() + 20);
            self.step();
        }
    }

    pub fn track(&self) -> hand_apps::services::Track {
        hand_apps::services::Player::track(&self.music).unwrap_or_default()
    }

    /// Everything that was heard, without the silence before and behind.
    pub fn sound(&self) -> Vec<[i16; 2]> {
        let all: Vec<_> = self.heard.iter().flat_map(|h| h.1.iter().copied()).collect();
        trim(&all).to_vec()
    }
}

pub fn trim(all: &[[i16; 2]]) -> &[[i16; 2]] {
    let from = all.iter().position(|f| *f != [0; 2]).unwrap_or(all.len());
    let to = all.iter().rposition(|f| *f != [0; 2]).map_or(from, |e| e + 1);
    &all[from..to]
}

// ------------------------------------------------------------------ sounds

#[derive(Clone)]
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// Noise that is never quite silent: each place in it is like no other.
pub fn noise(seed: u64, frames: usize) -> Vec<[i16; 2]> {
    let mut r = Rng(seed << 32);
    let sample = |x: u64| (x as i16 / 4) | 1;
    (0..frames).map(|_| r.next()).map(|x| [sample(x), sample(x >> 16)]).collect()
}

/// A chord that slowly changes, for codecs that lose something.
pub fn chord(seed: u64, rate: u32, frames: usize) -> Vec<[i16; 2]> {
    let base = 110. * 2f64.powf(seed as f64 / 12.);
    let wave = |t: f64, k: f64| (t * base * k * std::f64::consts::TAU).sin();
    (0..frames)
        .map(|i| i as f64 / f64::from(rate))
        .map(|t| {
            let swell = 5000. + 2000. * (t * 3.).sin();
            let l = wave(t, 1.) + 0.6 * wave(t, 2.5) + 0.3 * wave(t, 8.);
            let r = wave(t, 1.5) + 0.6 * wave(t, 2.) + 0.3 * wave(t, 9.);
            [(l * swell) as i16, (r * swell) as i16]
        })
        .collect()
}

pub fn wav(rate: u32, sound: &[[i16; 2]]) -> Vec<u8> {
    let bytes = sound.len() as u32 * 4;
    let mut v = b"RIFF".to_vec();
    v.extend((36 + bytes).to_le_bytes());
    v.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    v.extend(rate.to_le_bytes());
    v.extend((rate * 4).to_le_bytes());
    v.extend(b"\x04\0\x10\0data");
    v.extend(bytes.to_le_bytes());
    v.extend(sound.iter().flatten().flat_map(|s| s.to_le_bytes()));
    v
}

pub fn shared(disk: SparseDisk) -> Rc<RefCell<SparseDisk>> {
    Rc::new(RefCell::new(disk))
}
