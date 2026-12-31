//! The only place that knows how a signed update file is made: `hand-update` reads it.
use std::ops::Range;

use hand_update::{BOARD_T_DECK_PRO, Check, Error, HEADER_LEN, Header, KEY_LEN, Kind, PublicKey, RUNE_KEPT, placed};

use crate::map::RUNE;
use crate::stop::Stop;

/// Digits of a key in `HANDOS_KEY`, and a comma: as in fw/src/update.rs.
const DIGITS: usize = 2 * KEY_LEN + 1;
const HOW_MANY: usize = match option_env!("HANDOS_KEY") {
    Some(digits) => digits.len().div_ceil(DIGITS),
    None => 0,
};
/// Whose files are installed without a word: `HANDOS_KEY=… cargo xtask install-page`. Without one there is no release.
pub const KEYS: &[PublicKey] = &match option_env!("HANDOS_KEY") {
    Some(digits) => unhex::<HOW_MANY>(digits),
    None => [[0; KEY_LEN]; HOW_MANY],
};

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
        assert!(i == 0 || d[i * DIGITS - 1] == b',', "HANDOS_KEY: a comma between two keys");
        let mut k = 0;
        while k < KEY_LEN {
            let at = i * DIGITS + 2 * k;
            keys[i][k] = value(d[at]) << 4 | value(d[at + 1]);
            k += 1;
        }
        i += 1;
    }
    keys
}

/// What the page needs of a file that is whole and signed.
pub struct Release {
    file: Vec<u8>,
    pub version: String,
    pub build: u32,
    pub interface: u32,
    firmware: Range<usize>,
    pub rune: Option<Rune>,
}

/// The second part of a file.
pub struct Rune {
    image: Range<usize>,
    pub interface: u32,
    /// What says that a Rune image is still to come, and where that lies in the flash.
    pub note: (u32, Vec<u8>),
    /// What says which image is in place, and where that lies.
    pub placed: (u32, Vec<u8>),
}

/// Where the two records of the Rune image lie, all together.
pub const RECORDS: (u32, u32) = (RUNE.at + RUNE.len - RUNE_KEPT, RUNE_KEPT);

impl Release {
    #[must_use]
    pub fn firmware(&self) -> &[u8] {
        &self.file[self.firmware.clone()]
    }

    #[must_use]
    pub fn rune_image(&self) -> &[u8] {
        self.rune.as_ref().map_or(&[], |r| &self.file[r.image.clone()])
    }

    /// **The one way in.** Whole, signed twice by one of `keys`, and for this device.
    pub fn open(file: Vec<u8>, keys: &[PublicKey]) -> Result<Release, Stop> {
        let stop = |e| match e {
            Error::Format => Stop::Format,
            Error::Signature => Stop::Signature,
            Error::Board => Stop::Board,
            Error::Size => Stop::TooLarge,
            Error::Interface => Stop::Interface,
            _ => Stop::Damaged,
        };
        let h = Header::open(&file, keys, BOARD_T_DECK_PRO).map_err(stop)?;
        let mut check = Check::new(h);
        check.add(&file[HEADER_LEN..]).and_then(|()| check.end()).map_err(stop)?;
        let part = |kind| {
            let p = h.part(kind)?;
            let from = HEADER_LEN + h.start(kind) as usize;
            Some((from..from + p.len as usize, p.interface))
        };
        // A Rune image alone is no version to install.
        let (firmware, interface) = part(Kind::Firmware).ok_or(Stop::Format)?;
        let rune = match part(Kind::Rune) {
            Some((image, _)) if image.len() > (RUNE.len - RUNE_KEPT) as usize => return Err(Stop::TooLarge),
            Some((image, interface)) => {
                let record = placed(&file, &h, &file[image.clone()]).ok_or(Stop::Damaged)?;
                let note = (RECORDS.0 + RUNE_KEPT / 2, file[..HEADER_LEN].to_vec());
                Some(Rune { image, interface, note, placed: (RECORDS.0, record.to_vec()) })
            }
            None => None,
        };
        let (version, build) = (h.version().to_owned(), h.build);
        Ok(Release { file, version, build, interface, firmware, rune })
    }
}
