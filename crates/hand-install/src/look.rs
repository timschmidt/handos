//! What is on a device, from as few bytes as possible: the loader gives 64 at a time.
use hand_update::Stamp;
use hand_update::boot::{BootData, RECORD_LEN, Start};

use crate::chip::Chip;
use crate::map::{self, Area, OTADATA, SECTOR, SLOTS, TABLE};
use crate::stop::Stop;

/// What an image says about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Image {
    pub name: String,
    pub version: String,
    pub date: String,
    /// Of HandOS alone.
    pub stamp: Option<Stamp>,
}

impl Image {
    #[must_use]
    pub fn is_handos(&self) -> bool {
        self.name == HANDOS
    }
}

/// The name of the package in fw/Cargo.toml.
pub const HANDOS: &str = "handos-fw";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    /// HandOS runs from this slot, and is known to work.
    HandOs { running: usize },
    /// HandOS in this slot is still being tried.
    Trial { running: usize },
    /// Divided as HandOS does it, but it cannot be told what runs, or nothing does.
    Unsure,
    /// Another firmware: that of the maker, for instance.
    Other(Image),
    /// Nothing that could start.
    Nothing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Look {
    pub found: Found,
    /// In the two slots, if the memory is divided as ours.
    pub slots: [Option<Image>; 2],
    /// The two records that say which slot starts.
    pub boot: [[u8; RECORD_LEN]; 2],
}

impl Look {
    /// Something on it may start, and so may have changed what is in the flash.
    #[must_use]
    pub fn may_run(&self) -> bool {
        !matches!(self.found, Found::Unsure | Found::Nothing)
    }

    #[must_use]
    pub fn running(&self) -> Option<&Image> {
        match self.found {
            Found::HandOs { running } | Found::Trial { running } => self.slots[running].as_ref(),
            _ => None,
        }
    }
}

/// Which slot runs, by the two records alone: `None` if they do not say it. `true` if it is on trial.
#[must_use]
pub fn running(boot: &[[u8; RECORD_LEN]; 2]) -> Option<(usize, bool)> {
    let data = BootData::parse(&boot[0], &boot[1]);
    let slot = data.next_slot();
    // Without a good record it says 0, which is a guess. Then nobody who asks from the other slot is told to go back.
    let known = matches!(data.start(1 - slot), Start::Instead(_));
    known.then(|| (slot as usize, data.confirm(slot).is_some()))
}

/// Text from the flash, for a page: short, and letters only.
fn text(b: &[u8]) -> String {
    let end = b.iter().position(|b| *b == 0).unwrap_or(b.len());
    b[..end].iter().map(|b| char::from(*b)).filter(|c| c.is_ascii_graphic() || *c == ' ').collect()
}

/// Bytes at the start of an image up to the end of its description (ESP-IDF, "Application Description").
const HEAD: usize = 320;
const DESCRIPTION: u32 = 0xABCD_5432;

/// From the first bytes of an image, or `None` if none begins here.
#[must_use]
pub fn describe(b: &[u8]) -> Option<Image> {
    if b.len() < HEAD || b[0] != 0xE9 || b[12..14] != [9, 0] {
        return None;
    }
    let d = &b[32..];
    if d[..4] != DESCRIPTION.to_le_bytes() {
        return Some(Image::default());
    }
    Some(Image { version: text(&d[16..48]), name: text(&d[48..80]), date: text(&d[96..112]), stamp: None })
}

impl Chip {
    /// The number of the build stands among the constants of the firmware. The linker puts them in an order of its own,
    /// so it is searched for: first where it was in all builds so far, and not in all 5 MB.
    async fn stamp(&mut self, slot: Area) -> Result<Option<Stamp>, Stop> {
        const FIRST: u32 = 0x1_0000;
        const STEP: u32 = SECTOR;
        for from in (FIRST..FIRST + 0x1_0000).chain(0..FIRST).step_by(STEP as usize) {
            // It may lie across the edge.
            let b = self.read(slot.at + from, STEP + 64).await?;
            if let Some(s) = Stamp::find(&b) {
                return Ok(Some(s));
            }
        }
        Ok(None)
    }

    async fn image(&mut self, at: Area) -> Result<Option<Image>, Stop> {
        let Some(mut image) = describe(&self.read(at.at, HEAD as u32).await?) else { return Ok(None) };
        if image.is_handos() {
            image.stamp = self.stamp(at).await?;
        }
        Ok(Some(image))
    }

    pub async fn look(&mut self) -> Result<Look, Stop> {
        let table = self.read(TABLE.at, map::TABLE_LEN as u32).await?;
        let mut look = Look { found: Found::Nothing, slots: [None, None], boot: [[0; RECORD_LEN]; 2] };
        if table != map::table() {
            for a in map::apps(&table) {
                if let Some(image) = self.image(a).await? {
                    look.found = Found::Other(image);
                    break;
                }
            }
            return Ok(look);
        }
        for (i, slot) in SLOTS.into_iter().enumerate() {
            look.slots[i] = self.image(slot).await?;
            let b = self.read(OTADATA.at + i as u32 * SECTOR, 64).await?;
            look.boot[i].copy_from_slice(&b[..RECORD_LEN]);
        }
        look.found = match running(&look.boot) {
            // The boot loader takes the other one if this one is broken; then the records are no guide.
            Some((slot, trial)) if look.slots[slot].as_ref().is_some_and(Image::is_handos) => {
                if trial {
                    Found::Trial { running: slot }
                } else {
                    Found::HandOs { running: slot }
                }
            }
            _ => Found::Unsure,
        };
        Ok(look)
    }
}
