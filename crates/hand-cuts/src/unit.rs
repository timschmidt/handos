//! The whole system as the firmware puts it together, over small partitions of one [`Chip`].
//!
//! It is started some hundred thousand times, so its memory is given back after each start.
use crate::Dice;
use crate::Medium as _;
use crate::chip::{Area, Chip};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use hand_apps::services::{DateTime, Moment, Pref, Settings as _};
use hand_apps::strings::EN;
use hand_apps::zones;
use hand_pim::zone::Zone;
use hand_system::organiser::{Full, Organiser};
use hand_system::{Bare, Joined, Work};
use hand_system::{dictaphone, folder, gallery, games, joined, keeper, kept, map, reader, remote, rune, talk};
use hand_vault::kdf::Cost;
use std::cell::RefCell;
use std::sync::atomic::AtomicU32;

/// 2030-11-18.
pub const NOW: i64 = 1_921_200_000;
pub type System<'m> = Joined<'m, Area, Bare>;

const SECTOR: usize = 4096;
/// The partitions, in sectors: records, lock, messages, settings, hosts, networks, keyboards, games.
const SIZES: [usize; 8] = [
    12,
    keeper::LOCK / SECTOR,
    8,
    kept::SIZE / SECTOR,
    kept::SIZE / SECTOR,
    kept::SIZE / SECTOR,
    kept::SIZE / SECTOR,
    games::SIZE / SECTOR,
];

thread_local! {
    static RANDOM: RefCell<Dice> = const { RefCell::new(Dice(1)) };
}

fn random(out: &mut [u8]) {
    RANDOM.with_borrow_mut(|r| out.fill_with(|| (r.next() >> 32) as u8));
}

#[must_use]
pub fn chip() -> Chip {
    Chip::new(SIZES.iter().sum())
}

fn part(chip: &Chip, which: usize) -> Area {
    chip.part(SIZES[..which].iter().sum(), SIZES[which])
}

/// Switches the device on, lets `f` do something, and takes its power. `None` if it did not come so far.
///
/// # Panics
/// If it does not start although the power is there.
pub fn with<T>(chip: &Chip, f: impl FnOnce(&mut System<'_>) -> T) -> Option<T> {
    RANDOM.set(Dice(chip.steps().wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1));
    let memory = Box::into_raw(Box::new(rune::Memory::new()));
    // SAFETY: from a box, and nobody else has it until it is one again below. The same for the other.
    let desk = Box::into_raw(Box::new(rune::Desk::new(unsafe { &mut *memory }, hand_apps::workshop::shipped())));
    let done = start(chip, unsafe { &mut *desk }.as_mut().expect("there is room"), f);
    // SAFETY: what borrowed them went with the system, at the end of `start`.
    unsafe {
        drop(Box::from_raw(desk));
        drop(Box::from_raw(memory));
    }
    done.inspect_err(|e| assert!(chip.is_off(), "does not start: {e}")).ok()
}

fn start<T>(chip: &Chip, rune: &'static mut rune::Desk, f: impl FnOnce(&mut System<'_>) -> T) -> Result<T, String> {
    let why = |what: &'static str| move |e: &dyn std::fmt::Debug| format!("{what}: {e:?}");
    let mut records = part(chip, 0);
    if hand_system::blank(&mut records, &mut [0; 64]).map_err(|e| why("records")(&e))? {
        Organiser::format(&mut records, &mut Box::new(hand_pim::store::Work::NEW)).map_err(|e| why("format")(&e))?;
    }
    let mut full = Box::new(Full::new());
    let (mut organiser, _) = Organiser::mount(records, &mut full, random, &EN).map_err(|e| why("records")(&e))?;
    let mut safe = Box::new(keeper::Safe::new());
    let cost = Cost { kib: 8, passes: 1 };
    let keeper =
        keeper::Keeper::mount(part(chip, 1), &mut safe, random, cost, &mut organiser).map_err(|e| why("lock")(&e))?;
    let mut bag = Box::new(talk::Bag::new());
    let mail = talk::Mail::mount(part(chip, 2), &mut bag, random).map_err(|e| why("messages")(&e))?;
    let kept = joined::Kept::mount(part(chip, 3), part(chip, 4)).map_err(|e| why("settings")(&e))?;
    let timing = hand_meshcore::Timing { empty_us: 60_000, full_us: 1_000_000 };
    let mut letters = Box::new(talk::Letters::new());
    let mut talk = talk::Talk::new(&mut letters, "", timing, 7, random);
    talk.set_silent(true);
    let (mut shelf, mut maps, mut paper) =
        (Box::new(hand_games::Shelf::new()), Box::new(map::Shelf::new()), Box::new(remote::Paper::new()));
    let (mut rows, mut books) = (Box::new(folder::Rows::new()), Box::new(reader::Desk::new()));
    let (mut roll, mut takes) = (Box::new(gallery::Roll::new()), Box::new(dictaphone::Takes::new()));
    let mut stream = vec![0; hand_music::STREAM];
    let frames: Vec<AtomicU32> = (0..hand_music::FRAMES).map(|_| AtomicU32::new(0)).collect();
    let player =
        hand_music::Deck::<CriticalSectionRawMutex>::new(hand_music::Memory { stream: &mut stream, frames: &frames });
    let mut slots = vec![hand_system::listing::Slot::NEW; hand_system::listing::SLOTS];
    let mut sys = Joined::new(
        organiser,
        map::Map::new(&mut maps),
        remote::Remote::new(&mut paper),
        talk,
        mail,
        keeper,
        kept,
        games::Saves::mount(part(chip, 7), &mut shelf).map_err(|e| why("games")(&e))?,
        folder::Folder::new(&mut rows, &[("Organiser", (SIZES[0] * SECTOR) as u64)]),
        reader::Reader::new(&mut books),
        gallery::Gallery::new(&mut roll),
        dictaphone::Dictaphone::new(&mut takes, EN.recording),
        player.music(),
        rune,
        Bare::new(&EN, "9.8.7"),
        &EN,
    );
    sys.next_list.set_slots(&mut slots);
    sys.load();
    if zones::is_open(sys.pref(Pref::Zone)) {
        sys.rest.set_pref(Pref::Zone, zones::NONE);
    }
    sys.open_networks(part(chip, 5)).map_err(|e| why("networks")(&e))?;
    sys.open_keyboards(part(chip, 6)).map_err(|e| why("keyboards")(&e))?;
    time(&mut sys, 1000);
    Ok(f(&mut sys))
}

/// So many ms after the start.
pub fn time(sys: &mut System<'_>, ms: u64) {
    sys.rest.knows_time = true;
    let utc = NOW + (ms / 1000) as i64;
    let (day, minute) = (utc.div_euclid(86_400) as i32, (utc.rem_euclid(86_400) / 60) as u16);
    sys.rest.now = DateTime::at(Moment { day, minute });
    sys.set_time(utc, Zone::Floating, ms);
}

/// Does all that waits, until `ms` after the start: some things are written only once they have rested.
pub fn settle(sys: &mut System<'_>, ms: u64) {
    for ms in [ms - 5000, ms] {
        time(sys, ms);
        let steps = (0..10_000).take_while(|_| sys.work() != Work::Idle).count();
        assert!(steps < 10_000, "never idle");
    }
}
