//! The services behind the screens: those of `hand-system` on the partitions
//! of the flash. What they do not cover is missing, and the screens say so.
//!
//! The mesh hears and stays silent: see [`crate::lora`]. The card's part is in
//! [`crate::card`], the network's in [`crate::net`].
use crate::{
    apps, card, dice, flash, last, memory, mic, motion, music, net, parts, port, post, rune, ssh, tunnel, update,
};
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use embassy_futures::block_on;
use embedded_storage_async::nor_flash::{ErrorType, MultiwriteNorFlash, NorFlash, ReadNorFlash};
use hand_apps::{
    services::{Crash, Damage, Radio, Reference, Settings as _},
    strings::EN,
};
use hand_meshcore::Timing;
use hand_pim::store::Work;
use hand_system::{
    Joined,
    backup::{
        self, Backups, Part,
        restore::{self, Resumed},
    },
    bare::Bare,
    dictaphone, folder, gallery,
    games::{self, Saves},
    joined::Kept,
    keeper::{self, Keeper},
    kept, map,
    organiser::{Memories, Organiser},
    reader, remote,
    rune::{Desk, Memory},
    talk,
    updates::Updates,
};
use hand_trial::fall::Way;
use hand_ui::Str;
use hand_vault::kdf::Cost;

pub type System = Joined<'static, Place, Bare>;

/// Where a store lies.
#[derive(Clone)]
pub enum Place {
    Flash(flash::Area),
    /// Only until the next start, in place of a store that cannot be read.
    /// What is left of that one is not touched.
    Memory(&'static [AtomicU8]),
}

impl Place {
    /// For a small one.
    fn memory(len: usize) -> Self {
        Self::Memory(memory::erased(len))
    }

    /// For the stores that stand or fall with the lock. From then on no code
    /// can be compared or set: it would be forgotten at the next start anyway.
    fn large_memory(len: usize) -> Self {
        Self::Memory(memory::erased_room(len))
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

/// For the partition of 2.25 MB: 10,000 events, 2,000 contacts and 1,000 tasks
/// leave room for 740 KB of notes then. Takes 0.5 MB.
type Records = Memories<20_000, 26_700, 576, 165_000>;

/// Opens records, lock and messages. Those of a new device become empty
/// stores; if one is damaged nothing is touched.
fn stores([mut records, lock, messages]: [Place; 3]) -> Option<Stores> {
    let full = memory::place(Records::new);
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

/// Who lies where in the partition of the settings: offset and size. All of
/// them stand here, or two would take the same place.
mod small {
    use hand_system::{games, kept, wall};

    pub const SETTINGS: (u32, u32) = (0, kept::SIZE as u32);
    pub const HOSTS: (u32, u32) = after(SETTINGS, kept::SIZE);
    /// The networks that the owner has joined.
    pub const NETWORKS: (u32, u32) = after(HOSTS, kept::SIZE);
    pub const GAMES: (u32, u32) = after(NETWORKS, games::SIZE);
    /// What pairing with keyboards has left. Without Bluetooth its place stays free.
    pub const KEYBOARDS: (u32, u32) = after(GAMES, kept::SIZE);
    /// The battery's last week.
    pub const PAST: (u32, u32) = after(KEYBOARDS, kept::SIZE);
    /// The picture on the lock page.
    pub const WALL: (u32, u32) = after(PAST, wall::SIZE);
    // As in partitions.csv.
    const _: () = assert!(WALL.0 + WALL.1 <= 0x2_0000);

    const fn after(before: (u32, u32), size: usize) -> (u32, u32) {
        (before.0 + before.1, size as u32)
    }
}

/// Everything that a backup has: all stores but the lock, which would let
/// anybody guess the PIN.
/// `None` under another partition table.
pub fn parts() -> Option<[Part<Place>; PARTS]> {
    use backup::id;
    let small = |(at, size): (u32, u32)| flash::area(flash::SETTINGS)?.part(at, size);
    let all = [
        (id::RECORDS, flash::area(flash::RECORDS)?),
        (id::MESSAGES, flash::area(flash::MESSAGES)?),
        (id::SETTINGS, small(small::SETTINGS)?),
        (id::HOSTS, small(small::HOSTS)?),
        (id::NETWORKS, small(small::NETWORKS)?),
        (id::GAMES, small(small::GAMES)?),
        #[cfg(feature = "bluetooth")]
        (id::KEYBOARDS, small(small::KEYBOARDS)?),
    ];
    Some(all.map(|(id, area)| Part { id, flash: Place::Flash(area) }))
}

const PARTS: usize = if cfg!(feature = "bluetooth") { 7 } else { 6 };

/// Puts a backup in place that waits for it in the slot of the other firmware.
/// Before anybody opens a store. `None` if that did not work: the next start
/// tries again, and until then nothing else may go into the slot.
fn resume() -> Option<Resumed> {
    let mut slot = flash::Spare::new()?;
    let (mut parts, mut lock) = (parts()?, Place::Flash(flash::area(flash::LOCK)?));
    // This stack is large enough.
    let mut room = backup::Memory::new();
    let mut told = 0;
    let tell = |n: u16| {
        if n / 100 != told {
            told = n / 100;
            println!("hand_backup in place {} %", told * 10);
        }
    };
    let done = block_on(restore::resume(&mut slot, &mut parts, &mut lock, &mut room.room(), tell));
    match done {
        Ok(Resumed::Nothing) => {}
        ref d => println!("hand_backup resumed {d:?}"),
    }
    done.ok()
}

/// Opens all stores, or makes them on a new device. Most of the values pass
/// over the stack: 3 MB, see [`memory::with_huge_stack`].
pub fn start() -> System {
    let words = &EN;
    let mut rest = Bare::new(words, env!("CARGO_PKG_VERSION"));
    rest.started = 40;
    // On every other board this firmware stops before there is a picture.
    rest.model = "T-Deck Pro V1.1";
    rest.build = crate::update::BUILD;
    rest.lights = true;
    rest.can_light = true;
    rest.can_shake = true;
    rest.can_locate = true;
    motion::remember(&mut rest);
    // Of the radios LoRa only listens. `sound` says when it works.
    rest.radios[Radio::Gps as usize] = Some(false);
    rest.radios[Radio::Mesh as usize] = Some(false);
    // Until the model is known: what the owner had chosen last is read into it.
    #[cfg(feature = "cellular")]
    {
        rest.radios[Radio::Cellular as usize] = Some(false);
        crate::cell::prepare();
    }
    if parts::has(parts::NET) {
        rest.radios[Radio::Wifi as usize] = Some(false);
        #[cfg(feature = "bluetooth")]
        {
            rest.radios[Radio::Bluetooth as usize] = Some(false);
        }
    }

    let on_flash = parts::has(parts::STORES);
    let resumed = if on_flash { resume() } else { None };
    // Small stores in one partition. Nothing in there is worth a page: it is all
    // to be chosen again.
    let small = |(at, size): (u32, u32)| {
        let part = flash::area(flash::SETTINGS)?.part(at, size)?;
        Some(Place::Flash(part))
    };
    let kept = small(small::SETTINGS)
        .zip(small(small::HOSTS))
        .filter(|_| on_flash)
        .and_then(|(settings, hosts)| Kept::mount(settings, hosts).ok());
    let kept = kept.unwrap_or_else(|| {
        if on_flash {
            broken("settings", ());
        }
        let spare = || Place::memory(kept::SIZE);
        Kept::mount(spare(), spare()).unwrap_or_else(|_| panic!("settings"))
    });
    // Behind the two, in the same partition.
    let games = flash::area(flash::SETTINGS)
        .and_then(|a| a.part(small::GAMES.0, small::GAMES.1))
        .filter(|_| on_flash)
        .and_then(|a| Saves::mount(Place::Flash(a), memory::place(hand_games::Shelf::new)).ok());
    let games = games.unwrap_or_else(|| {
        if on_flash {
            broken("games", ());
        }
        let shelf = memory::place(hand_games::Shelf::new);
        Saves::mount(Place::memory(games::SIZE), shelf).unwrap_or_else(|_| panic!("games"))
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
    let stores = stores.or_else(|| self::stores([SPARE, keeper::LOCK, SPARE].map(Place::large_memory)));
    let (mut organiser, keeper, mail) = stores.unwrap_or_else(|| panic!("no store"));
    if parts::has(parts::SYNC) {
        let (shared, session) = organiser.share(memory::place(|| None));
        port::SESSION.signal(session);
        organiser = shared;
    }
    if damaged || rune::fell() {
        let damage = if damaged { Damage::NoStore } else { Damage::Restarted };
        let mut lines = [Str::new(); 6];
        lines[0] = concat!("HandOS ", env!("CARGO_PKG_VERSION")).into();
        lines[1] = match damaged {
            true if flash::is_foreign() => "Flash has another layout",
            true => "A store is damaged",
            false => "Rune took the processor down",
        }
        .into();
        // For `tools/where.py`: which firmware, and the addresses in it.
        lines[2] = last::words().as_str().into();
        for (line, four) in lines[3..].iter_mut().zip(last::way().chunks(4)) {
            *line = hand_ui::text!("{}", Way(four));
        }
        HAS_NEWS.store(true, Ordering::Relaxed);
        rest.crash = Some(Crash { damage, app: RUNE_APP, lines, ..Crash::default() });
    }
    let mut talk = talk::Talk::new(memory::place(talk::Letters::new), &rest.mesh_name(), TIMING, 7, dice::fill);
    talk.set_silent(true);

    let desk = {
        let memory = memory::place(Memory::new);
        let book = if parts::has(parts::RUNE) { crate::rune::reference() } else { None };
        println!("hand_rune reference={}", book.is_some());
        memory::place(|| Desk::new(memory, book.unwrap_or(Reference::EMPTY)))
    };
    let desk = desk.as_mut().unwrap_or_else(|| panic!("no desk for Rune"));
    apps::RING.init(desk.ring()).unwrap_or_else(|_| panic!("a second system"));

    if parts::has(parts::NET) {
        _ = net::LINE.init(memory::place(net::Line::new));
        _ = net::NETS.init(memory::place(net::Nets::new));
        _ = tunnel::LINE.init(memory::place(tunnel::Line::default));
        ssh::prepare();
        post::prepare();
        #[cfg(feature = "bluetooth")]
        crate::bluetooth::prepare();
        // Made here, as it is too large for the stack of the thread that uses it.
        card::PAINTER.signal(memory::place(map::Painter::new));
    }

    // Whether there is a converter is found out later, and a card is seen elsewhere.
    rest.music = music::PLAYER;
    #[cfg(feature = "card-reader")]
    {
        rest.card_reader = true;
    }
    mic::make();
    let mut all = Joined::new(
        organiser,
        map::Map::new(memory::place(map::Shelf::new)),
        remote::Remote::new(memory::place(remote::Paper::new)),
        talk,
        mail,
        keeper,
        kept,
        games,
        folder::Folder::new(memory::place(folder::Rows::new), &INSIDE),
        reader::Reader::new(memory::place(reader::Desk::new)),
        gallery::Gallery::new(memory::place(gallery::Roll::new)),
        dictaphone::Dictaphone::new(memory::place(dictaphone::Takes::new), words.recording),
        music::make(),
        desk,
        rest,
        words,
    );
    if parts::has(parts::RUNE) {
        apps::give(&mut all, &crate::rune::pieces());
    }
    all.updates = Updates::new(update::TRUST);
    if let Some(files) = ssh::FILES.try_get() {
        all.console.set_files(files);
    }
    if parts::has(parts::NET) {
        let place = small(small::NETWORKS).filter(|_| on_flash).unwrap_or_else(|| Place::memory(kept::SIZE));
        let address = esp_hal::efuse::interface_mac_address(esp_hal::efuse::InterfaceMacAddress::Station);
        if let Some(a) = address.as_bytes().first_chunk() {
            all.set_wifi_address(*a);
        }
        if all.open_networks(place).is_err() {
            broken("networks", ());
        }
        #[cfg(feature = "bluetooth")]
        {
            let place = small(small::KEYBOARDS).filter(|_| on_flash).unwrap_or_else(|| Place::memory(kept::SIZE));
            if all.open_keyboards(place).is_err() {
                broken("keyboards", ());
            }
        }
    }
    let place = small(small::PAST).filter(|_| on_flash).unwrap_or_else(|| Place::memory(kept::SIZE));
    if all.open_drain(place).is_err() {
        broken("battery", ());
    }
    all.load();
    if resumed.is_some() && parts::has(parts::NET) {
        let line = memory::place(backup::Line::default);
        all.backups = Backups::new(Some(&line.list), damaged);
        all.backups.line = Some(line);
    }
    if let Some(Resumed::Tidy(after)) = &resumed {
        all.after_restore(after);
        let noted = flash::Spare::new().map(|mut s| block_on(restore::tidied(&mut s)));
        println!("hand_backup tidied {noted:?}");
    }
    if matches!(resumed, Some(Resumed::Tidy(_) | Resumed::Sweep)) {
        all.backups.sweeps();
    }
    if let Some(place) = small(small::WALL).filter(|_| on_flash) {
        all.open_wall(place);
    }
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
const INSIDE: [(&str, u64); 3] = [("Organiser", 0x24_0000), ("Messages", 0x10_0000), ("Settings", 0x2_0000)];
