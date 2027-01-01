//! **What may be written on which device, and in which order.** The page only asks.
//!
//! They are those of `tools/install.py`, with four differences, each on the careful side:
//!
//! * `install.py` always writes the second slot. Here it is the one that does not run, whichever that is. Where the
//!   first one runs, both write the same bytes; a test compares.
//! * A version that is not newer needs a word, as on the device.
//! * The Rune image is not written with an update. There is one place for it, and the version before would come back to
//!   an image that it does not understand. So a note is left, as `hand_update::Device` leaves it, and the image follows
//!   when the new version has passed its trial.
//! * There is a first installation, which `install.py` does not know.
//!
//! What holds after a cut at any byte:
//!
//! * during an update the running firmware, its boot record and the owner's stores were not touched: it starts;
//! * during a first installation, or while a copy is brought back, nothing starts that is half there: the beginnings of
//!   both slots go first, and what makes the device start comes last. The loader in the chip's ROM cannot be erased, so
//!   the page can always go on.
use hand_update::boot::{BootData, Start};
use hand_update::{Stamp, alike};
use sha2::{Digest, Sha256};

use crate::backup;
use crate::chip::Piece;
use crate::look::{Found, Look};
use crate::map::{self, BLOCK, FLASH, LOADER, LOCK, OTADATA, RUNE, SECTOR, SLOTS, STORES, TABLE};
use crate::signed::{RECORDS, Release};
use crate::stop::{Stop, Yes};

/// What fw/src/charge.rs and fw/src/trial.rs say when they work, and what fw/src/update.rs holds when it is only for
/// checks: as `tools/install.py` looks for them. A release says nothing at all (fw/src/say.rs), so there the first two
/// are missing, and the signature has to vouch for it.
pub const GUARD: &[u8] = b"hand_charge limits set";
pub const TRIAL: &[u8] = b"hand_trial slot=";
pub const CHECK_ONLY: &[u8] = b"HandOS for checks only.";

/// What the visitor says that the device is. The chip cannot tell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Model {
    #[default]
    Unknown,
    V11Audio,
    V11Cellular,
    V10Audio,
    V10Cellular,
}

impl Model {
    #[must_use]
    pub fn from_number(n: u32) -> Self {
        [Model::V11Audio, Model::V11Cellular, Model::V10Audio, Model::V10Cellular]
            .get((n as usize).wrapping_sub(1))
            .copied()
            .unwrap_or_default()
    }

    /// The project has one of these.
    #[must_use]
    pub fn was_tried(self) -> bool {
        self == Model::V11Audio
    }
}

/// The writes of a task in their order. `switch` comes after all of `pieces` were compared.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub pieces: Vec<Piece>,
    pub switch: Vec<Piece>,
}

/// A firmware to install, and where it is from.
pub enum Firmware<'a> {
    Release(&'a Release),
    /// A file of the visitor's own.
    Own(&'a [u8]),
}

impl Firmware<'_> {
    fn image(&self) -> &[u8] {
        match self {
            Firmware::Release(r) => r.firmware(),
            Firmware::Own(f) => f,
        }
    }

    fn release(&self) -> Option<&Release> {
        match self {
            Firmware::Release(r) => Some(r),
            Firmware::Own(_) => None,
        }
    }
}

fn word(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// Whether an image for the ESP32-S3 begins here and is whole, whatever stands behind it: its header, its segments, a
/// checksum at the end of a block of 16, and a SHA-256. The boot loader looks at the same. (ESP-IDF, "App Image
/// Format".)
#[must_use]
pub fn image_len(data: &[u8]) -> Option<usize> {
    if data.len() < 24 || data[0] != 0xE9 || data[12..14] != [9, 0] || data[23] != 1 {
        return None;
    }
    let (mut at, mut sum) = (24usize, 0xEF);
    for _ in 0..data[1] {
        let segment = data.get(at + 8..)?.get(..word(data, at + 4)?)?;
        sum = segment.iter().fold(sum, |s, b| s ^ b);
        at += 8 + segment.len();
    }
    let end = (at + 1).next_multiple_of(16);
    let whole = data.get(end..end + 32)?;
    (data[end - 1] == sum && Sha256::digest(&data[..end])[..] == *whole).then_some(end + 32)
}

#[must_use]
pub fn is_whole_image(data: &[u8]) -> bool {
    image_len(data).is_some()
}

/// Whether a firmware may be on any device at all.
pub fn check_firmware(image: &[u8], is_signed: bool) -> Result<Option<Stamp>, Stop> {
    let holds = |what: &[u8]| image.windows(what.len()).any(|w| w == what);
    if image.len() > SLOTS[0].len as usize {
        return Err(Stop::TooLarge);
    }
    match image_len(image) {
        Some(len) if len == image.len() => {}
        _ if image.starts_with(&[0xE9]) => return Err(Stop::Damaged),
        _ => return Err(Stop::Format),
    }
    if holds(CHECK_ONLY) {
        return Err(Stop::ChecksOnly);
    }
    if !is_signed && !holds(GUARD) {
        return Err(Stop::NoGuard);
    }
    if !is_signed && !holds(TRIAL) {
        return Err(Stop::NoTrial);
    }
    Ok(Stamp::find(image))
}

/// The same for a signed one.
pub fn check_release(r: &Release) -> Result<Option<Stamp>, Stop> {
    let stamp = check_firmware(r.firmware(), true)?;
    // The signed start of the file must not say something else than the firmware in it.
    if stamp == Some(Stamp { build: r.build, interface: r.interface }) { Ok(stamp) } else { Err(Stop::Damaged) }
}

/// What both ways to install ask for.
fn check(new: &Firmware, model: Model, yes: Yes) -> Result<Option<Stamp>, Stop> {
    if new.release().is_none() {
        yes.need(Yes::OWN, Stop::Own)?;
    }
    let stamp = match new {
        Firmware::Release(r) => check_release(r)?,
        Firmware::Own(f) => check_firmware(f, false)?,
    };
    if !model.was_tried() {
        yes.need(Yes::MODEL, Stop::Model)?;
    }
    Ok(stamp)
}

/// The slot that an update goes to, or why there is none.
pub fn free_slot(look: &Look) -> Result<usize, Stop> {
    match look.found {
        Found::HandOs { running } => Ok(1 - running),
        Found::Trial { .. } => Err(Stop::Trial),
        Found::Unsure => Err(Stop::Unsure),
        Found::Other(_) | Found::Nothing => Err(Stop::Table),
    }
}

/// Another version beside the one that runs. The owner's stores stay as they are.
pub fn update(look: &Look, new: &Firmware, model: Model, yes: Yes) -> Result<Plan, Stop> {
    let slot = free_slot(look)?;
    let stamp = check(new, model, yes)?;
    let there = look.running().and_then(|i| i.stamp);
    let newer = matches!((stamp, there), (Some(new), Some(old)) if new.build > old.build);
    if !newer {
        yes.need(Yes::OLDER, Stop::Older)?;
    }
    if let Some(r) = new.release()
        && r.rune.is_none()
        && there.is_some_and(|t| !alike(t.interface, r.interface))
    {
        // Nothing in this file would make the owner's Rune apps work again.
        return Err(Stop::Interface);
    }
    let mut pieces = vec![Piece::new("firmware", SLOTS[slot].at, new.image())];
    if let Some(rune) = new.release().and_then(|r| r.rune.as_ref()) {
        pieces.push(Piece::new("note", rune.note.0, &rune.note.1));
    }
    Ok(Plan { pieces, switch: vec![select(look, slot)?] })
}

/// The record that makes `slot` start next, on trial, over the older one of the two.
fn select(look: &Look, slot: usize) -> Result<Piece, Stop> {
    // `hand-update` reckons which record beats the one that counts; it says that the firmware works.
    let Start::Instead(w) = BootData::parse(&look.boot[0], &look.boot[1]).start(slot as u32) else {
        return Err(Stop::Unsure);
    };
    let mut record = w.record;
    // New: never started. The checksum is that of the number alone.
    record[24..28].fill(0);
    Ok(Piece::new("boot record", OTADATA.at + w.sector * SECTOR, &record))
}

/// Whether the second part of `release` belongs onto this device now. That it is not there yet, the task finds out.
pub fn second(look: &Look, release: &Release) -> Result<Plan, Stop> {
    free_slot(look)?;
    let rune = release.rune.as_ref().ok_or(Stop::NoSecond)?;
    let there = look.running().and_then(|i| i.stamp).ok_or(Stop::NoSecond)?;
    if there.build != release.build || !alike(there.interface, rune.interface) {
        return Err(Stop::NoSecond);
    }
    let note = Piece::new("note", rune.note.0, &rune.note.1);
    let pieces = vec![
        note.clone(),
        // From here on there is no image, until its record is back.
        Piece::blank("record of Rune", rune.placed.0, note.at - rune.placed.0),
        Piece::new("Rune", RUNE.at, release.rune_image()),
    ];
    let switch = vec![
        Piece::new("record of Rune", rune.placed.0, &rune.placed.1),
        Piece::blank("note", note.at, note.data.len() as u32),
    ];
    Ok(Plan { pieces, switch })
}

/// The copy that has to be there before everything is replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Copy {
    /// It is whole and of this device.
    pub whole: bool,
    /// What it holds is what was on the device when the installation began: nothing ran since.
    pub fresh: bool,
    /// The file that the visitor stored was read again, and is the same.
    pub stored: bool,
}

/// HandOS on a device with another firmware, or over everything there is.
pub fn first(copy: Option<Copy>, loader: &[u8], new: &Firmware, model: Model, yes: Yes) -> Result<Plan, Stop> {
    check(new, model, yes)?;
    if loader.len() != map::LOADER_LEN || Sha256::digest(loader)[..] != map::LOADER_SHA256 {
        return Err(Stop::Loader);
    }
    let copy = copy.filter(|c| c.whole).ok_or(Stop::NoBackup)?;
    if !copy.fresh {
        return Err(Stop::Changed);
    }
    if !copy.stored {
        return Err(Stop::NotSaved);
    }
    yes.need(Yes::REPLACE, Stop::Replace)?;

    let mut pieces = heads();
    pieces.push(Piece::blank("boot data", OTADATA.at, OTADATA.len));
    // The stores before the table: a device that has the table, but starts nothing, then has nobody's entries.
    pieces.push(Piece::blank("stores", STORES.at, STORES.len));
    pieces.push(Piece::blank("lock", LOCK.at, LOCK.len));
    pieces.push(Piece::blank("records of Rune", RECORDS.0, RECORDS.1));
    let mut boot = loader.to_vec();
    boot.resize(LOADER.len as usize, 0xFF);
    pieces.push(Piece::new("boot loader", LOADER.at, &boot));
    pieces.push(Piece::new("table", TABLE.at, &map::table()));
    match new.release().and_then(|r| Some((r, r.rune.as_ref()?))) {
        Some((r, rune)) => {
            pieces.push(Piece::new("Rune", RUNE.at, r.rune_image()));
            pieces.push(Piece::new("record of Rune", rune.placed.0, &rune.placed.1));
        }
        None => pieces.push(Piece::blank("Rune", RUNE.at, SECTOR)),
    }
    pieces.push(Piece::new("firmware", SLOTS[0].at, new.image()));
    Ok(Plan { pieces, switch: vec![Piece::new("boot record", OTADATA.at, &FIRST_RECORD)] })
}

/// The first slot starts and is known to work: there is no other one to go back to, so a trial would lead nowhere.
/// `tools/install.py` writes the same record for its first slot.
pub const FIRST_RECORD: [u8; 32] = {
    let mut r = [0xFF; 32];
    (r[0], r[1], r[2], r[3]) = (1, 0, 0, 0);
    (r[24], r[25], r[26], r[27]) = (2, 0, 0, 0);
    (r[28], r[29], r[30], r[31]) = (0x9A, 0x98, 0x43, 0x47);
    r
};

/// Without its beginning no firmware starts.
fn heads() -> Vec<Piece> {
    SLOTS.iter().map(|s| Piece::blank("beginning of a slot", s.at, SECTOR)).collect()
}

/// A copy of the whole flash back onto a device.
pub fn bring_back(file: &[u8], from: backup::From, yes: Yes) -> Result<Plan, Stop> {
    match from {
        backup::From::ThisDevice => {}
        backup::From::AnotherDevice => yes.need(Yes::FOREIGN, Stop::Foreign)?,
        backup::From::Unknown => yes.need(Yes::FOREIGN, Stop::Unknown)?,
    }
    yes.need(Yes::REPLACE, Stop::Replace)?;
    let data = file.get(..FLASH as usize).ok_or(Stop::BackupLength)?;
    let block = |at: u32| Piece::new("copy", at, &data[at as usize..][..BLOCK as usize]);
    // What a firmware begins with comes late, and the boot loader with its table and records last of all.
    let late = [SLOTS[1].at, SLOTS[0].at];
    let mut pieces = heads();
    pieces.extend((BLOCK..FLASH).step_by(BLOCK as usize).filter(|at| !late.contains(at)).map(block));
    pieces.extend(late.map(block));
    Ok(Plan { pieces, switch: vec![block(0)] })
}
