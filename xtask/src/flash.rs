//! `cargo xtask flash`: carries what the bench unit holds over to partitions
//! of other sizes, and compares two copies of a whole flash.
//!
//! The files hold somebody's records. So nothing of them is printed but
//! numbers, and what is written can be read by its owner alone.
use anyhow::{Context, anyhow, bail, ensure};
use embedded_storage_async::nor_flash::{ErrorType, NorFlash, NorFlashErrorKind, ReadNorFlash};
use hand_pim::store::{Arena, MAX_CONTENT, SECTOR, Store};
use std::future::Future;
use std::io::Write;
use std::path::Path;
use std::pin::pin;
use std::task::{Context as Cx, Poll, Waker};

/// The partition `records` before and after the slots grew to 4.75 MB.
const OLD: usize = 0x3c_0000;
const NEW: usize = 0x24_0000;
/// The store keeps two sectors for itself, and tidies up only with a few more.
const FREE: usize = 16;
/// Each of the two stores in the partition `settings`.
const DRAWER: usize = 3 * SECTOR;

const USAGE: &str = "cargo xtask flash records OLD.bin NEW.bin | compare BEFORE.bin AFTER.bin";

pub fn run(args: &[&str]) -> anyhow::Result<()> {
    match args {
        ["records", old, new] => records(Path::new(old), Path::new(new)),
        ["compare", before, after] => {
            let read = |f| std::fs::read(f).with_context(|| format!("cannot read {f}"));
            compare(&read(before)?, &read(after)?)
        }
        _ => bail!(USAGE),
    }
}

/// `old` may go on behind the records, as the copies of tools/install.py do.
fn records(old: &Path, new: &Path) -> anyhow::Result<()> {
    let mut data = std::fs::read(old).with_context(|| format!("cannot read {}", old.display()))?;
    ensure!(data.len() >= OLD, "{} is shorter than the old partition", old.display());
    data.truncate(OLD);
    let less = fewer_sectors(&data, NEW)?;
    same_store("records", &data, &less)?;
    use std::os::unix::fs::OpenOptionsExt;
    let mut to = std::fs::OpenOptions::new();
    let mut to = to.write(true).create(true).truncate(true).mode(0o600).open(new)?;
    to.write_all(&less)?;
    Ok(to.sync_all()?)
}

fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

fn crc(b: &[u8]) -> u32 {
    let mut c = flate2::Crc::new();
    c.update(b);
    c.sum()
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    /// Part of the store's log. It may hold records, or old copies of them.
    Log,
    /// Erased and ready, with the number of its erasures.
    Ready,
    /// Anything else, for the store to erase.
    Dirty,
}

/// As hand-pim's `read_sector_heads` sees it.
fn state(s: &[u8]) -> State {
    if s[..4] != *b"HPM1" || word(s, 8) != crc(&s[..8]) {
        State::Dirty
    } else if word(s, 16) == crc(&s[..16]) && !matches!(word(s, 12), 0 | u32::MAX) {
        State::Log
    } else if s[12..].iter().all(|b| *b == 0xff) {
        State::Ready
    } else {
        State::Dirty
    }
}

/// The same store in a smaller partition. Its sectors carry their own order
/// and do not know where they lie, so those of the log can move as they are.
fn fewer_sectors(old: &[u8], len: usize) -> anyhow::Result<Vec<u8>> {
    let all = |want| old.as_chunks::<SECTOR>().0.iter().filter(move |s| state(*s) == want);
    let used = all(State::Log).count();
    ensure!(used > 0, "there is no store in the old file");
    let room = len / SECTOR;
    // To pack them closer is the device's work: it takes time and wears flash,
    // and this has to happen before.
    ensure!(used + FREE <= room, "{used} sectors are in use, and there will be {room}. Let the device tidy up first");
    let mut new: Vec<u8> = all(State::Log).chain(all(State::Ready)).take(room).flatten().copied().collect();
    new.resize(len, 0xff);
    println!("sectors in use: {used} of {}, then of {room}", old.len() / SECTOR);
    Ok(new)
}

/// A partition in memory.
struct Copy(Vec<u8>);

impl ErrorType for Copy {
    type Error = NorFlashErrorKind;
}

impl ReadNorFlash for Copy {
    const READ_SIZE: usize = 1;
    async fn read(&mut self, at: u32, out: &mut [u8]) -> Result<(), NorFlashErrorKind> {
        let from = self.0.get(at as usize..).and_then(|d| d.get(..out.len()));
        out.copy_from_slice(from.ok_or(NorFlashErrorKind::OutOfBounds)?);
        Ok(())
    }
    fn capacity(&self) -> usize {
        self.0.len()
    }
}

/// Opening a store may finish what a power cut interrupted.
impl NorFlash for Copy {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = SECTOR;
    async fn erase(&mut self, from: u32, to: u32) -> Result<(), NorFlashErrorKind> {
        self.0.get_mut(from as usize..to as usize).ok_or(NorFlashErrorKind::OutOfBounds)?.fill(0xff);
        Ok(())
    }
    async fn write(&mut self, at: u32, data: &[u8]) -> Result<(), NorFlashErrorKind> {
        let to = self.0.get_mut(at as usize..).and_then(|d| d.get_mut(..data.len()));
        to.ok_or(NorFlashErrorKind::OutOfBounds)?.iter_mut().zip(data).for_each(|(a, b)| *a &= b);
        Ok(())
    }
}

impl hand_settings::Nor for Copy {
    type Error = NorFlashErrorKind;
    async fn read(&mut self, at: u32, out: &mut [u8]) -> Result<(), NorFlashErrorKind> {
        ReadNorFlash::read(self, at, out).await
    }
    async fn program(&mut self, at: u32, data: &[u8]) -> Result<(), NorFlashErrorKind> {
        NorFlash::write(self, at, data).await
    }
    async fn erase(&mut self, at: u32) -> Result<(), NorFlashErrorKind> {
        NorFlash::erase(self, at, at + SECTOR as u32).await
    }
}

/// Memory answers at once.
fn now<T>(f: impl Future<Output = T>) -> T {
    match pin!(f).poll(&mut Cx::from_waker(Waker::noop())) {
        Poll::Ready(t) => t,
        Poll::Pending => unreachable!("memory does not wait"),
    }
}

type Memory = Arena<36_000, 48_000, 1_280, 330_000>;

/// Everything a store holds, each record as numbers and a hash: also what is
/// deleted or in the trash. A private record cannot be read without the
/// owner's key; of those the frame's own data and the error count.
fn contents(partition: &[u8]) -> anyhow::Result<Vec<String>> {
    // Made on a stack of its own: it takes a megabyte.
    let data = partition.to_vec();
    let work = std::thread::Builder::new().stack_size(16 << 20).spawn(move || {
        let mut memory = Box::new(Memory::new());
        let (mut store, report) = now(Store::mount(Copy(data), memory.memory(), 1)).map_err(|e| anyhow!("{e:?}"))?;
        let mut list = vec![format!("{report:?} change {} live {}", store.change(), store.usage().live)];
        let mut buf = vec![0; MAX_CONTENT];
        let ids: Vec<_> = (0..).map_while(|n| store.nth(n)).filter(|l| l.record).collect();
        for l in ids {
            let meta = now(store.meta(l.id));
            let body = if l.trashed { now(store.read_trash(l.id, &mut buf)) } else { now(store.read(l.id, &mut buf)) };
            list.push(format!("{} {meta:?} {:?}", l.id, body.map(|(_, c)| (c.len(), crc(c)))));
        }
        list.sort();
        anyhow::Ok(list)
    })?;
    work.join().map_err(|_| anyhow!("the store could not be read"))?
}

fn same_store(name: &str, old: &[u8], new: &[u8]) -> anyhow::Result<()> {
    let (a, b) = (contents(old)?, contents(new)?);
    let different = a.iter().filter(|x| b.binary_search(x).is_err()).count();
    ensure!(a.len() == b.len() && different == 0, "{name}: {} and {} entries, {different} differ", a.len(), b.len());
    // The log itself too, byte for byte: what is private was not read above.
    fn log(d: &[u8]) -> Vec<&[u8; SECTOR]> {
        let mut l: Vec<_> = d.as_chunks::<SECTOR>().0.iter().filter(|s| state(*s) == State::Log).collect();
        l.sort();
        l
    }
    ensure!(log(old) == log(new), "{name}: the sectors in use differ");
    println!("{name}: {} records, the same in both, also what is deleted", a.len() - 1);
    Ok(())
}

/// The keys and values of one of the two small stores.
fn drawer(data: &[u8]) -> anyhow::Result<Vec<(u16, Vec<u8>)>> {
    let mut store: hand_settings::Store<_, 3> =
        now(hand_settings::Store::mount(Copy(data.to_vec()))).map_err(|e| anyhow!("settings: {e:?}"))?;
    let keys: Vec<u16> = store.keys().collect();
    let mut all = Vec::new();
    for k in keys {
        let mut buf = vec![0; hand_settings::MAX_VALUE];
        if let Some(n) = now(store.get(k, &mut buf)).map_err(|e| anyhow!("settings: {e:?}"))? {
            all.push((k, buf[..n].to_vec()));
        }
    }
    all.sort();
    Ok(all)
}

/// The partition of HandOS's own type `kind` in a copy of the whole flash.
fn partition(flash: &[u8], kind: u8) -> anyhow::Result<&[u8]> {
    ensure!(flash.len() == 16 << 20, "this is no copy of 16 MB");
    let entry = flash[0x8000..0x8c00].as_chunks::<32>().0.iter().find(|e| e[..4] == [0xaa, 0x50, 0x40, kind]);
    let entry = entry.with_context(|| format!("no partition of type 0x40, {kind}"))?;
    let (at, len) = (word(entry, 4) as usize, word(entry, 8) as usize);
    flash.get(at..).and_then(|f| f.get(..len)).context("a partition lies outside")
}

/// Whether two whole flashes hold the same for the owner.
fn compare(before: &[u8], after: &[u8]) -> anyhow::Result<()> {
    let both = |kind| anyhow::Ok((partition(before, kind)?, partition(after, kind)?));
    let (a, b) = both(0)?;
    ensure!(a == b, "the lock differs");
    println!("lock: the same bytes");
    for (name, kind) in [("records", 2), ("messages", 3)] {
        let (a, b) = both(kind)?;
        same_store(name, a, b)?;
    }
    let (a, b) = both(4)?;
    for (name, at) in [("settings", 0), ("hosts", DRAWER)] {
        let (a, b) = (drawer(&a[at..at + DRAWER])?, drawer(&b[at..at + DRAWER])?);
        ensure!(a == b, "{name}: {} and {} values, not the same", a.len(), b.len());
        println!("{name}: {} values, the same in both", a.len());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hand_pim::record::Kind;
    use hand_pim::store::{Class, Env, Work};

    struct Fixed;
    impl Env for Fixed {
        fn random(&mut self, out: &mut [u8]) {
            out.fill(7);
        }
        fn now(&mut self) -> u32 {
            1_700_000_000
        }
    }

    /// A partition with so many notes of 1000 bytes, and some deleted ones.
    fn full(notes: usize) -> Vec<u8> {
        let mut flash = Copy(vec![0xff; OLD]);
        now(Store::<Copy>::format(&mut flash, &mut Box::new(Work::NEW))).unwrap();
        let mut memory = Box::new(Arena::<4_000, 5_400, 960, 1_000>::new());
        let mut s = now(Store::mount(flash, memory.memory(), 1)).unwrap().0;
        let mut ids = Vec::new();
        for i in 0..notes {
            let mut b = vec![0; 1200];
            let text = format!("{i} ").repeat(1000 / format!("{i} ").len());
            let c = hand_pim::record::Note { text: &text, uid: "" }.encode(&mut b).unwrap();
            ids.push(now(s.add(Class::new(Kind::NOTE), c, &mut Fixed)).unwrap());
        }
        for id in ids.iter().step_by(9) {
            now(s.delete(*id, &mut Fixed)).unwrap();
        }
        while now(s.tidy()).unwrap() {}
        s.into_flash().0
    }

    #[test]
    fn a_store_moves_to_fewer_sectors() {
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(|| {
                let old = full(500);
                let new = fewer_sectors(&old, NEW).unwrap();
                assert_eq!(new.len(), NEW);
                same_store("test", &old, &new).unwrap();
                assert_eq!(contents(&new).unwrap().len(), 501);
                // What was lost, changed or doubled is noticed.
                for change in [0, 1] {
                    let mut bad = new.clone();
                    let s = &mut bad[SECTOR..2 * SECTOR];
                    if change == 0 {
                        s.fill(0xff)
                    } else {
                        s[2000] ^= 1
                    }
                    same_store("test", &old, &bad).unwrap_err();
                }
                // More than there is room for afterwards.
                fewer_sectors(&old, 100 * SECTOR).unwrap_err();
                fewer_sectors(&vec![0xff; OLD], NEW).unwrap_err();
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
