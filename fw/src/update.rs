//! Signed updates from a file on the card (`hand-update`), and whether the Rune
//! image in place may start.
//!
//! [`install`] runs on the network's thread, which also keeps the card's file
//! system: checking a signature takes some KB of stack, and there are plenty.
//! That stack is in PSRAM, so [`flash::hands`] on core 0's main stack does the
//! erasing and writing for it.
use crate::{THIS, flash, live, rune};
use core::sync::atomic::{AtomicBool, Ordering};
use hand_fs::{BlockDevice, DirEntry, Volume};
use hand_system::updates::{self, Broken, Failed, Found, Room, Step, Wish};
use hand_ui::Str;
use hand_update::{BOARD_T_DECK_PRO, Device, Done, Error, Layout, Slot};

/// The key that releases are signed with: `HANDOS_KEY=... cargo build`, as
/// `cargo xtask sign public-key` prints it. Without one nothing can be
/// installed from a file.
const KEYS: &[[u8; 32]] = match option_env!("HANDOS_KEY") {
    Some(digits) => &[unhex(digits)],
    None => &[],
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

const fn unhex(digits: &str) -> [u8; 32] {
    const fn value(c: u8) -> u8 {
        match c {
            b'0'..=b'9' => c - b'0',
            b'a'..=b'f' => c - b'a' + 10,
            _ => panic!("HANDOS_KEY: 64 hexadecimal digits"),
        }
    }
    let d = digits.as_bytes();
    assert!(d.len() == 64, "HANDOS_KEY: 64 hexadecimal digits");
    let (mut key, mut i) = ([0; 32], 0);
    while i < 32 {
        key[i] = value(d[2 * i]) << 4 | value(d[2 * i + 1]);
        i += 1;
    }
    key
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

/// Percent. Less may not last for two minutes of erasing.
const BATTERY: u8 = 20;

/// Whether this build could install anything at all. If not, the functions here
/// end at once. No file would pass the check of its signature anyway.
pub const fn has_key() -> bool {
    !KEYS.is_empty()
}

/// The newest file on the card, and what the owner may do with it.
pub async fn look<D: BlockDevice>(card: &mut Volume<'_, D>, entry: &mut DirEntry) -> Result<Found, Failed> {
    if !has_key() {
        return Err(Error::Signature.into());
    }
    updates::look(card, &mut flash::Whole, &device().ok_or(Error::Setup)?, entry).await
}

/// The version that waits for its part for apps.
pub async fn waiting() -> Option<Str<48>> {
    if !has_key() {
        return None;
    }
    updates::waiting(&mut flash::Whole, &device()?).await
}

static AT_WORK: AtomicBool = AtomicBool::new(false);

/// The flash is being erased and written, so nobody sleeps.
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
        return Err((Failed::Battery, waiting().await.is_some()));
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
