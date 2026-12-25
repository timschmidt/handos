//! The services behind the screens: those of `hand-system` on the partitions
//! of the flash, and invented ones for what they do not cover yet.
//!
//! No card, map or position reaches them so far, and the mesh stays silent.
use crate::{apps, dice, flash, memory, parts, rune};
use core::{
    cell::Cell,
    sync::atomic::{AtomicBool, AtomicU8, Ordering},
};
use embassy_futures::block_on;
use embassy_sync::blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs};
use embedded_storage_async::nor_flash::{ErrorType, MultiwriteNorFlash, NorFlash, ReadNorFlash};
use esp_println::println;
use hand_apps::{
    fake::Fake,
    services::{Crash, Damage, Settings as _},
    strings::EN,
};
use hand_meshcore::Timing;
use hand_pim::store::Work;
use hand_system::{
    Joined, dictaphone, folder, gallery,
    joined::Kept,
    keeper::{self, Keeper},
    kept, map,
    organiser::{Full, Organiser},
    reader, remote,
    rune::{Desk, Memory},
    talk,
};
use hand_ui::Str;
use hand_vault::{Block, kdf::Cost};

pub type System = Joined<'static, Place, Fake>;

/// Where a store lies.
#[derive(Clone)]
pub enum Place {
    Flash(flash::Area),
    /// Only until the next start, in place of a store that cannot be read.
    /// What is left of that one is not touched.
    Memory(&'static [AtomicU8]),
}

impl Place {
    fn memory(len: usize) -> Self {
        Self::Memory(memory::erased(len))
    }
}

fn part(all: &[AtomicU8], at: u32, len: usize) -> Result<&[AtomicU8], flash::Error> {
    all.get(at as usize..).and_then(|a| a.get(..len)).ok_or(flash::Error::Range)
}

impl ErrorType for Place {
    type Error = flash::Error;
}

impl ReadNorFlash for Place {
    const READ_SIZE: usize = 1;
    async fn read(&mut self, at: u32, out: &mut [u8]) -> Result<(), flash::Error> {
        match self {
            Self::Flash(f) => f.read(at, out).await,
            Self::Memory(m) => {
                let from = part(m, at, out.len())?;
                out.iter_mut().zip(from).for_each(|(o, b)| *o = b.load(Ordering::Relaxed));
                Ok(())
            }
        }
    }
    fn capacity(&self) -> usize {
        match self {
            Self::Flash(f) => f.capacity(),
            Self::Memory(m) => m.len(),
        }
    }
}

impl NorFlash for Place {
    const WRITE_SIZE: usize = flash::Area::WRITE_SIZE;
    const ERASE_SIZE: usize = flash::Area::ERASE_SIZE;
    async fn erase(&mut self, from: u32, to: u32) -> Result<(), flash::Error> {
        match self {
            Self::Flash(f) => f.erase(from, to).await,
            Self::Memory(m) => {
                let all = part(m, from, to.checked_sub(from).ok_or(flash::Error::Range)? as usize)?;
                all.iter().for_each(|b| b.store(0xff, Ordering::Relaxed));
                Ok(())
            }
        }
    }
    async fn write(&mut self, at: u32, data: &[u8]) -> Result<(), flash::Error> {
        match self {
            Self::Flash(f) => f.write(at, data).await,
            Self::Memory(m) => {
                let to = part(m, at, data.len())?;
                to.iter().zip(data).for_each(|(to, b)| to.store(to.load(Ordering::Relaxed) & b, Ordering::Relaxed));
                Ok(())
            }
        }
    }
}

impl MultiwriteNorFlash for Place {}

/// Says what is wrong with a store.
fn broken(name: &str, why: impl core::fmt::Debug) {
    println!("hand_error store {name}: {why:?}");
}

const SPARE: usize = 128 * 1024;

/// How long a packet takes on air, with the settings that most people use.
/// Nothing is sent yet.
const TIMING: Timing = Timing { empty_us: 60_000, full_us: 1_000_000 };

type Stores = (Organiser<'static, Place>, Keeper<'static, Place>, talk::Mail<'static, Place>);

/// Whether the partition of the records holds nothing that was ever ours. The
/// firmware from the factory leaves its own things there. Each sector of a
/// store that is in use begins with `HPM` and its version (`hand-pim`).
fn is_foreign(records: &mut Place) -> Option<bool> {
    for at in (0..records.capacity() as u32).step_by(flash::SECTOR as usize) {
        let mut head = [0; 3];
        block_on(records.read(at, &mut head)).ok()?;
        if head == *b"HPM" {
            return Some(false);
        }
    }
    Some(true)
}

/// Opens records, lock and messages. Those of a new device become empty
/// stores; if one is damaged nothing is touched.
fn stores([mut records, lock, messages]: [Place; 3]) -> Option<Stores> {
    let full = memory::place(Full::new);
    if is_foreign(&mut records)? {
        println!("hand_store records are new");
        let mut work = Work::NEW;
        Organiser::format(&mut records, &mut work).inspect_err(|e| broken("records", e)).ok()?;
    }
    let mounted = Organiser::mount(records, full, dice::fill, &EN);
    let (mut organiser, report) = mounted.inspect_err(|e| broken("records", e)).ok()?;
    println!("hand_store records {report:?}");
    let safe = memory::place(keeper::Safe::new);
    let keeper = Keeper::mount(lock, safe, dice::fill, Cost::UNLOCK, &mut organiser);
    let keeper = keeper.inspect_err(|e| broken("lock", e)).ok()?;
    let mail = talk::Mail::mount(messages, memory::place(talk::Bag::new), dice::fill);
    let mail = mail.inspect_err(|e| broken("messages", e)).ok()?;
    Some((organiser, keeper, mail))
}

/// Opens all stores, or makes them on a new device. Most of the values pass
/// over the stack: 3 MB, see [`memory::with_huge_stack`].
pub fn start() -> System {
    let words = &EN;
    let mut rest = Fake::new();
    rest.started = 40;
    // Invented radios would be the worst invention.
    (rest.wifi, rest.mesh) = (false, false);

    // Two small stores in one partition. Nothing in there is worth a page: it
    // is all to be chosen again.
    let on_flash = parts::has(parts::STORES);
    let small = |i: usize| {
        let part = flash::area(flash::SETTINGS)?.part((i * kept::SIZE) as u32, kept::SIZE as u32)?;
        Some(Place::Flash(part))
    };
    let kept =
        small(0).zip(small(1)).filter(|_| on_flash).and_then(|(settings, hosts)| Kept::mount(settings, hosts).ok());
    let kept = kept.unwrap_or_else(|| {
        if on_flash {
            broken("settings", ());
        }
        let spare = || Place::memory(kept::SIZE);
        Kept::mount(spare(), spare()).unwrap_or_else(|_| panic!("settings"))
    });
    // The rest stands or falls together. Beside an empty lock, which opens to
    // everybody, nothing old may be seen; and an owner who is told that
    // nothing is kept should not have to guess what is.
    let mark = memory::mark();
    let place = |kind| flash::area(kind).filter(|_| on_flash).map(Place::Flash);
    let all = [flash::RECORDS, flash::LOCK, flash::MESSAGES].map(place);
    let stores = match all {
        [Some(records), Some(lock), Some(messages)] => stores([records, lock, messages]),
        _ => None,
    };
    // Stores that were left out on purpose are not worth a page.
    let damaged = stores.is_none() && on_flash;
    if stores.is_none() {
        // SAFETY: `stores` has given nothing out of its hands, and the rest of
        // HandOS waits for us.
        unsafe { memory::back_to(mark) };
    }
    let stores = stores.or_else(|| self::stores([SPARE, keeper::LOCK, SPARE].map(Place::memory)));
    let (organiser, keeper, mail) = stores.unwrap_or_else(|| panic!("no store"));
    if damaged || rune::fell() {
        let damage = if damaged { Damage::NoStore } else { Damage::Restarted };
        let mut lines = [Str::new(); 6];
        lines[0] = concat!("HandOS ", env!("CARGO_PKG_VERSION")).into();
        lines[1] = if damaged { "A store is damaged" } else { "Rune took the processor down" }.into();
        HAS_NEWS.store(true, Ordering::Relaxed);
        rest.tools.crash = Some(Crash { damage, app: RUNE_APP, lines, ..Crash::default() });
    }
    let mut talk = talk::Talk::new(memory::place(talk::Letters::new), &rest.mesh_name(), TIMING, 7, dice::fill);
    talk.set_silent(true);

    let desk = {
        let memory = memory::place(Memory::new);
        memory::place(|| Desk::new(memory))
    };
    let desk = desk.as_mut().unwrap_or_else(|| panic!("no desk for Rune"));
    apps::RING.init(desk.ring()).unwrap_or_else(|_| panic!("a second system"));

    let mut all = Joined::new(
        organiser,
        map::Map::new(memory::place(map::Shelf::new)),
        remote::Remote::new(memory::place(remote::Paper::new)),
        talk,
        mail,
        keeper,
        kept,
        folder::Folder::new(memory::place(folder::Rows::new), &INSIDE),
        reader::Reader::new(memory::place(reader::Desk::new)),
        gallery::Gallery::new(memory::place(gallery::Roll::new)),
        dictaphone::Dictaphone::new(memory::place(dictaphone::Takes::new), words.recording),
        desk,
        rest,
        words,
    );
    all.load();
    if let Some(e) = all.mail_problem() {
        println!("hand_error store messages: {e:?}");
    }
    all
}

/// The owner has to hear of something: [`Settings::crash`](hand_apps::services::Settings::crash).
pub static HAS_NEWS: AtomicBool = AtomicBool::new(false);

/// Rune in `Strings::apps`.
const RUNE_APP: usize = 19;

/// What the memory inside holds, for Files.
const INSIDE: [(&str, u64); 3] = [("Organiser", 0x3c_0000), ("Messages", 0x10_0000), ("Settings", 0x2_0000)];

/// What comparing a code needs, 2 MB, or nothing if there is no room: then
/// the owner reads that it failed. For the interface alone.
pub fn blocks() -> &'static mut [Block] {
    static TAKEN: Mutex<Cs, Cell<usize>> = Mutex::new(Cell::new(0));
    const N: usize = Cost::UNLOCK.kib as usize;
    let at = TAKEN.lock(|t| {
        if t.get() == 0 {
            t.set(memory::try_psram::<[Block; N]>().map_or(0, |b| b.as_mut_ptr() as usize));
        }
        t.get()
    });
    if at == 0 {
        println!("hand_error no room to compare a code");
        return &mut [];
    }
    // SAFETY: only the one task of the interface asks, and has given the last
    // one back when it asks again. A block is made of numbers.
    unsafe { core::slice::from_raw_parts_mut(at as *mut Block, N) }
}
