//! Signed updates from a file on the card (`hand-update`), and whether the Rune
//! image in place may start.
//!
//! [`install`] runs on the network's thread, which also keeps the card's file
//! system: checking a signature takes some KB of stack, and there are plenty.
//! That stack is in PSRAM, so [`flash::hands`] on core 0's main stack does the
//! erasing and writing for it.
use crate::{THIS, flash, live, rune};
use hand_fs::{BlockDevice, OpenMode, Volume};
use hand_update::{
    Ask, BOARD_T_DECK_PRO, Check, Device, Done, Error, HEADER_LEN, Installer, Kind, Layout, SECTOR, Slot,
};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failed {
    /// No such file, or the card failed.
    Card,
    /// The battery is low, or nobody knows how full it is.
    Battery,
    /// Rune is at work.
    Rune,
    Update(Error),
}

impl From<Error> for Failed {
    fn from(e: Error) -> Self {
        Self::Update(e)
    }
}

/// Percent. Less may not last for two minutes of erasing.
const BATTERY: u8 = 20;
/// So much of a file is read at a time.
const PIECE: usize = SECTOR;

/// What an installation needs in memory. In PSRAM.
pub struct Room {
    piece: [u8; PIECE],
    sector: [u8; SECTOR],
}

impl Room {
    pub const NEW: Self = Self { piece: [0; PIECE], sector: [0; SECTOR] };
}

/// Installs the part of the file that is next. Nothing is erased before the
/// signature was checked and the whole file read once. About two minutes for a
/// firmware; until the end a power cut leaves the device as it was.
pub async fn install<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    path: &str,
    ask: Ask,
    room: &mut Room,
) -> Result<Done, Failed> {
    let device = device().ok_or(Error::Setup)?;
    if live::percent().is_none_or(|p| p < BATTERY) {
        return Err(Failed::Battery);
    }
    let mut file = card.open(path, OpenMode::Read).await.map_err(|_| Failed::Card)?;
    let mut head = [0; HEADER_LEN];
    let n = card.read_exact_or_eof(&mut file, &mut head).await.map_err(|_| Failed::Card)?;
    let plan = device.plan(&mut flash::Whole, &head[..n], Some(file.size()), ask).await?;
    println!("hand_update {:?} build={} {:?}", plan.header().version(), plan.header().build, plan.next());

    let mut check = Check::new(*plan.header());
    loop {
        let n = card.read_exact_or_eof(&mut file, &mut room.piece).await.map_err(|_| Failed::Card)?;
        if n == 0 {
            break;
        }
        check.add(&room.piece[..n])?;
    }
    check.end()?;

    // From here to the end no Rune can start.
    let _rest = if plan.next() == Kind::Rune { Some(rune::rest().await.ok_or(Failed::Rune)?) } else { None };
    let mut installer = device.installer(&mut flash::Whole, &plan, &mut room.sector).await?;
    let mut told = 0;
    while installer.received() < plan.header().image_len {
        let at = installer.received();
        file.set_position(HEADER_LEN as u64 + u64::from(at));
        let n = card.read_exact_or_eof(&mut file, &mut room.piece).await.map_err(|_| Failed::Card)?;
        if n == 0 {
            return Err(Error::Short.into());
        }
        installer.write(&mut flash::Whole, at, &room.piece[..n]).await?;
        tell(&installer, &mut told);
    }
    let part = loop {
        if let Some(part) = installer.verify(&mut flash::Whole).await? {
            break part;
        }
        tell(&installer, &mut told);
    };
    Ok(device.finish(&mut flash::Whole, &part).await?)
}

fn tell(i: &Installer<'_>, told: &mut u16) {
    if i.permille() / 100 > *told {
        *told = i.permille() / 100;
        println!("hand_update {} %", *told * 10);
    }
}
