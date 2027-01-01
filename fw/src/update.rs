//! Signed updates from a file on the card (`hand-update`), the way back, and whether the Rune
//! image in place may start.
//!
//! [`install`] runs on the network's thread, which also keeps the card's file
//! system: checking the signatures takes 24 KB of stack, and there are plenty.
//! That stack is in PSRAM, so [`flash::hands`] on core 0's main stack does the
//! erasing and writing for it.
use crate::{THIS, flash, live, rune};
use core::sync::atomic::{AtomicBool, Ordering};
use hand_fs::{BlockDevice, DirEntry, Volume};
use hand_system::updates::{self, Broken, Failed, Found, Room, Step, Trust, Wish};
use hand_ui::Str;
use hand_update::{BOARD_T_DECK_PRO, Device, Done, Error, KEY_LEN, Layout, Old, PublicKey, Slot};

/// The key that releases are signed with: `HANDOS_KEY=... cargo build`, as
/// `cargo xtask sign public-key` prints it. Several with a comma between them are
/// all trusted: that is how a release brings a new one (`hand_update`, "Another
/// key"). Without one nothing can be installed from a file.
const KEYS: &[PublicKey] = &match option_env!("HANDOS_KEY") {
    Some(digits) => unhex::<HOW_MANY>(digits),
    None => [[0; KEY_LEN]; HOW_MANY],
};
/// Digits of a key, and a comma.
const DIGITS: usize = 2 * KEY_LEN + 1;
const HOW_MANY: usize = match option_env!("HANDOS_KEY") {
    Some(digits) => digits.len().div_ceil(DIGITS),
    None => 0,
};

/// The number of the release: `HANDOS_BUILD=12 cargo build`. 0 is none.
pub const BUILD: u32 = match option_env!("HANDOS_BUILD") {
    // Whatever number it was given, `cargo xtask sign` then refuses it.
    _ if CHECK_ONLY => 0,
    Some(digits) => match u32::from_str_radix(digits, 10) {
        Ok(n) => n,
        Err(_) => panic!("HANDOS_BUILD: a whole number"),
    },
    None => 0,
};

/// A release without its key would never take an update, and one without its
/// number could not refuse an older one. For looking at the size and the code of
/// a release there is `HANDOS_CHECK_ONLY=1`: it is whole, but stops as soon as
/// the charger is guarded, and tools/install.py refuses it by [`MARK`].
pub const CHECK_ONLY: bool = cfg!(feature = "release") && option_env!("HANDOS_CHECK_ONLY").is_some();
const _: () = assert!(
    !cfg!(feature = "release") || CHECK_ONLY || !KEYS.is_empty() && BUILD != 0,
    "a release needs HANDOS_KEY and HANDOS_BUILD, see docs/WORKING.md"
);

#[used]
static MARK: [u8; 24] = if CHECK_ONLY { *b"HandOS for checks only.\0" } else { [0; 24] };

/// Whether to stop here. The compiler must not know, or it would leave out the
/// rest, whose size is to be seen.
pub fn stops() -> bool {
    core::hint::black_box(CHECK_ONLY)
}

const fn unhex<const N: usize>(digits: &str) -> [PublicKey; N] {
    const fn value(c: u8) -> u8 {
        match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            _ => panic!("HANDOS_KEY: 128 hexadecimal digits, as `cargo xtask sign public-key` prints them"),
        }
    }
    let d = digits.as_bytes();
    assert!(N > 0 && d.len() + 1 == N * DIGITS, "HANDOS_KEY: 128 hexadecimal digits, or several keys with commas");
    let (mut keys, mut i) = ([[0; KEY_LEN]; N], 0);
    while i < N {
        let mut k = 0;
        while k < KEY_LEN {
            let at = i * DIGITS + 2 * k;
            keys[i][k] = value(d[at]) << 4 | value(d[at + 1]);
            k += 1;
        }
        assert!(i == 0 || d[i * DIGITS - 1] == b',', "HANDOS_KEY: a comma between two keys");
        i += 1;
    }
    keys
}

/// `None` if the table on the chip has no such places.
pub fn device() -> Option<Device<'static>> {
    let place = |a: flash::Area| Slot { start: a.start(), len: a.len() };
    Some(Device {
        board: BOARD_T_DECK_PRO,
        keys: KEYS,
        stamp: THIS,
        running: flash::running(),
        layout: Layout {
            otadata: flash::area(flash::OTADATA)?.start(),
            slots: [place(flash::slot(0)?), place(flash::slot(1)?)],
            rune: place(flash::area(flash::RUNE)?),
        },
    })
}

/// Where new versions are announced, with a slash at the end: beside the page
/// Install of the website. Whoever builds HandOS with a key of their own says
/// where theirs are: `HANDOS_UPDATES=https://example.org/releases/`. Nothing
/// goes there unless the owner looks for an update, or has it look by itself.
const FROM: &str = match option_env!("HANDOS_UPDATES") {
    Some(url) => url,
    None => "https://timschmidt.github.io/handos/install/release/",
};

/// For [`hand_system::updates::Updates`].
pub const TRUST: Trust = Trust { keys: KEYS, board: BOARD_T_DECK_PRO, stamp: THIS, from: FROM };

/// Percent. Less may not last for two minutes of erasing.
const BATTERY: u8 = 20;

/// Whether this build could install anything at all. If not, the functions here
/// end at once. No file would pass the check of its signature anyway.
pub const fn has_key() -> bool {
    !KEYS.is_empty()
}

/// The newest file on the card, and what the owner may do with it.
pub async fn look<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    entry: &mut DirEntry,
    room: &mut Room,
) -> Result<Found, Failed> {
    if !has_key() {
        return Err(Error::Signature.into());
    }
    updates::look(card, &mut flash::Whole, &device().ok_or(Error::Setup)?, entry, room).await
}

/// The version that waits for its part for apps.
pub async fn waiting(room: &mut Room) -> Option<Str<48>> {
    if !has_key() {
        return None;
    }
    updates::waiting(&mut flash::Whole, &device()?, room).await
}

/// The version from before the last update.
pub async fn old(room: &mut Room) -> Option<Old> {
    if !has_key() {
        return None;
    }
    let start = embassy_time::Instant::now();
    let old = updates::old(&mut flash::Whole, &device()?, room).await;
    println!("hand_update old={} ms={}", old.is_some(), start.elapsed().as_millis());
    old
}

/// It starts next: see [`updates::go_back`].
pub async fn go_back(old: &Old, room: &mut Room) -> Result<Done, Broken> {
    match device().filter(|_| has_key()) {
        Some(d) => updates::go_back(&mut flash::Whole, &d, old, room).await,
        None => Err((Error::Setup.into(), false)),
    }
}

static AT_WORK: AtomicBool = AtomicBool::new(false);

/// The same for a backup, which is never made at the same time.
pub fn is_working(on: bool) {
    AT_WORK.store(on, Ordering::Relaxed);
}

/// The flash or the card is being written, so nobody sleeps.
#[cfg(feature = "doze")]
pub fn is_at_work() -> bool {
    AT_WORK.load(Ordering::Relaxed)
}

/// Installs the part of the file that is next: see [`updates::install`].
pub async fn install<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    wish: Wish<'_>,
    room: &mut Room,
    mut tell: impl FnMut(Step),
) -> Result<Done, Broken> {
    if !has_key() {
        return Err((Error::Signature.into(), false));
    }
    let device = device().ok_or((Error::Setup.into(), false))?;
    if live::percent().is_none_or(|p| p < BATTERY) {
        return Err((Failed::Battery, waiting(room).await.is_some()));
    }
    let mut told = u16::MAX;
    let tell = |step| {
        if let Step::Writes(n) = step
            && n / 100 != told
        {
            told = n / 100;
            println!("hand_update {} %", told * 10);
        }
        tell(step);
    };
    AT_WORK.store(true, Ordering::Relaxed);
    let done = updates::install(card, &mut flash::Whole, &device, wish, room, rune::rest, tell).await;
    AT_WORK.store(false, Ordering::Relaxed);
    done
}
