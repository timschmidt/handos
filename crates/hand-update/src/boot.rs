//! Which slot starts: the data that Espressif's bootloader reads.
//!
//! The partition `otadata` has two sectors, and at the start of each a record
//! of 32 bytes, little-endian:
//!
//! | offset | size | field |
//! |---|---|---|
//! | 0 | 4 | sequence number `n`; slot `(n - 1) % 2` starts |
//! | 4 | 20 | a label that the bootloader keeps and does not read |
//! | 24 | 4 | [`State`] of the image in that slot |
//! | 28 | 4 | CRC-32 of the sequence number alone |
//!
//! The record with the higher number counts, unless its CRC is wrong or its
//! image failed. (ESP-IDF Programming Guide, "Over The Air Updates";
//! `esp_flash_partitions.h`.)
//!
//! An update goes like this:
//!
//! 1. [`BootData::select`] takes the [`Verified`] image and writes a record
//!    with the state [`State::New`] over the older of the two. Until its last
//!    byte is there, the running firmware's record counts.
//! 2. The new firmware starts and asks [`BootData::start`] first of all. It
//!    hears [`Start::Trial`], tests itself, and writes [`BootData::confirm`],
//!    or [`BootData::reject`] and restarts.
//! 3. If it does neither, because it hangs, crashes or the power fails, the old
//!    firmware is back at the next start.
//!
//! Step 3 is the bootloader's work if it was built with
//! `CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE`. One without it starts the new
//! firmware again and again. `start` notices that and goes back by itself; this
//! helps only if the new firmware comes as far as asking. So a release needs
//! the bootloader with that option. As waking from deep sleep is a start too,
//! confirm before the first deep sleep.
//!
//! Every change is a [`Write`]: erase one sector, write one record. If the
//! power fails in between, that record is gone and the other one counts, which
//! belongs to a firmware that has worked: an update can be lost this way, a
//! device cannot.

use embedded_storage_async::nor_flash::{NorFlash, ReadNorFlash};

use crate::{Error, Kind, SECTOR, Slot, Verified};

/// Bytes of a record.
pub const RECORD_LEN: usize = 32;
/// Where its CRC lies.
const CHECK: usize = 28;
/// Firmware slots, `ota_0` and `ota_1`. There is no factory image.
pub const SLOTS: u32 = 2;
/// The size of the partition `otadata`.
pub const BOOT_DATA_LEN: u32 = 2 * SECTOR as u32;

/// The label of a record whose image has been started once and is watched by
/// the firmware itself, not by the bootloader.
const TRIED: [u8; 20] = *b"handos: started once";
const NO_LABEL: [u8; 20] = [0xFF; 20];

/// What is known about the image of a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum State {
    /// Never started.
    New = 0,
    /// Started, and not confirmed yet.
    Pending = 1,
    /// Works.
    Valid = 2,
    /// Said of itself that it does not work.
    Invalid = 3,
    /// Did not confirm.
    Aborted = 4,
    /// Written by a tool that does not use these states.
    Undefined = u32::MAX,
}

impl State {
    /// `None` for a number that is no state. The bootloader starts such an
    /// image, as it does all but the invalid and the aborted.
    fn from_u32(v: u32) -> Option<State> {
        use State::{Aborted, Invalid, New, Pending, Undefined, Valid};
        [New, Pending, Valid, Invalid, Aborted, Undefined].into_iter().find(|s| *s as u32 == v)
    }
}

/// CRC-32 of the sequence number as the chip's ROM computes it when it starts
/// from `u32::MAX`.
fn crc(seq: u32) -> u32 {
    let mut crc = seq;
    for _ in 0..32 {
        crc = if crc & 1 != 0 { crc >> 1 ^ 0xEDB8_8320 } else { crc >> 1 };
    }
    !crc
}

/// A record whose CRC is right.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Record {
    seq: u32,
    label: [u8; 20],
    state: Option<State>,
}

impl Record {
    fn new(seq: u32, state: State) -> Record {
        Record { seq, label: NO_LABEL, state: Some(state) }
    }

    fn parse(b: &[u8; RECORD_LEN]) -> Option<Record> {
        let word = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        let seq = word(0);
        let mut label = [0; 20];
        label.copy_from_slice(&b[4..24]);
        (seq != u32::MAX && word(28) == crc(seq)).then(|| Record { seq, label, state: State::from_u32(word(24)) })
    }

    /// The bootloader may start it.
    fn may_start(&self) -> bool {
        !matches!(self.state, Some(State::Invalid | State::Aborted))
    }

    /// Nothing is left to find out about its image.
    fn settled(&self) -> bool {
        matches!(self.state, Some(State::Valid | State::Undefined))
    }

    fn slot(&self) -> u32 {
        self.seq.wrapping_sub(1) % SLOTS
    }
}

/// A change of the boot data: erase the sector, write the record at its start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use = "nothing is changed until it is stored"]
pub struct Write {
    /// 0 or 1.
    pub sector: u32,
    pub record: [u8; RECORD_LEN],
}

impl Write {
    fn new(sector: usize, r: Record) -> Write {
        let mut record = [0xFF; RECORD_LEN];
        record[..4].copy_from_slice(&r.seq.to_le_bytes());
        record[4..24].copy_from_slice(&r.label);
        record[24..28].copy_from_slice(&r.state.unwrap_or(State::Undefined).to_le_bytes());
        record[28..].copy_from_slice(&crc(r.seq).to_le_bytes());
        Write { sector: sector as u32, record }
    }

    /// Does it, with the partition `otadata` at `at`, and reads it back. The flash has to write words of four bytes.
    pub async fn store<F: NorFlash>(&self, flash: &mut F, at: u32) -> Result<(), Error> {
        let sector = SECTOR as u32;
        let fits = SECTOR.is_multiple_of(F::ERASE_SIZE)
            && CHECK.is_multiple_of(F::WRITE_SIZE)
            && RECORD_LEN.is_multiple_of(F::READ_SIZE);
        let end = at.checked_add(BOOT_DATA_LEN).ok_or(Error::Setup)?;
        if !fits || !at.is_multiple_of(sector) || end as usize > flash.capacity() || self.sector >= 2 {
            return Err(Error::Setup);
        }
        let from = at + self.sector * sector;
        // The CRC says nothing about the state. If the power goes while the sector is erased or written, a number that
        // is right could stand beside a state that is not: a firmware that failed would count as one that works, or a
        // new one would start without a trial. So the CRC goes first and comes last. Not every flash can write zeros
        // over something, and then it is as it was.
        let check = from + CHECK as u32;
        _ = flash.write(check, &[0; RECORD_LEN - CHECK]).await;
        flash.erase(from, from + sector).await.map_err(|_| Error::Flash)?;
        let (record, crc) = self.record.split_at(CHECK);
        flash.write(from, record).await.map_err(|_| Error::Flash)?;
        flash.write(check, crc).await.map_err(|_| Error::Flash)?;
        let mut back = [0; RECORD_LEN];
        flash.read(from, &mut back).await.map_err(|_| Error::Flash)?;
        if back == self.record { Ok(()) } else { Err(Error::Verify) }
    }
}

impl State {
    fn to_le_bytes(self) -> [u8; 4] {
        (self as u32).to_le_bytes()
    }
}

/// What the firmware has to do about the boot data when it starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// Nothing: it is known to work.
    Settled,
    /// It runs for the first time. Store the write now, if there is one; then
    /// test, and [`BootData::confirm`] or [`BootData::reject`].
    Trial(Option<Write>),
    /// It ran before and did not confirm, and the bootloader did not go back.
    /// Store the write and restart: the other firmware starts.
    GoBack(Write),
    /// The bootloader could not load what the boot data names and took this
    /// slot. Store the write, so that it does not have to try every time.
    Instead(Write),
}

/// The two records. Read them again after each [`Write`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootData {
    records: [Option<Record>; 2],
}

impl BootData {
    /// From the first bytes of the two sectors. Damaged or empty records count
    /// as missing, as they do for the bootloader.
    #[must_use]
    pub fn parse(first: &[u8; RECORD_LEN], second: &[u8; RECORD_LEN]) -> BootData {
        BootData { records: [Record::parse(first), Record::parse(second)] }
    }

    /// Reads them from the partition `otadata` at `at`.
    pub async fn load<F: ReadNorFlash>(flash: &mut F, at: u32) -> Result<BootData, Error> {
        if !RECORD_LEN.is_multiple_of(F::READ_SIZE) {
            return Err(Error::Setup);
        }
        let mut b = [[0; RECORD_LEN]; 2];
        for (from, b) in [Some(at), at.checked_add(SECTOR as u32)].into_iter().zip(&mut b) {
            flash.read(from.ok_or(Error::Setup)?, b).await.map_err(|_| Error::Flash)?;
        }
        Ok(BootData::parse(&b[0], &b[1]))
    }

    /// Which record counts: its sector and itself.
    fn active(&self) -> Option<(usize, Record)> {
        let good = |i: usize| self.records[i].filter(Record::may_start).map(|r| (i, r));
        match (good(0), good(1)) {
            (Some(a), Some(b)) => Some(if b.1.seq > a.1.seq { b } else { a }),
            (a, b) => a.or(b),
        }
    }

    /// The slot that the bootloader starts next. Without a usable record it is
    /// the first.
    #[must_use]
    pub fn next_slot(&self) -> u32 {
        self.active().map_or(0, |(_, r)| r.slot())
    }

    /// The slot of the last update, if it did not work and was not replaced
    /// since: a reason to tell the owner.
    #[must_use]
    pub fn failed_slot(&self) -> Option<u32> {
        let last = self.records.iter().flatten().max_by_key(|r| r.seq)?;
        (!last.may_start()).then(|| last.slot())
    }

    /// A record for `slot` that beats the one that counts, in the other sector.
    fn beat(&self, slot: u32, state: State) -> Result<Write, Error> {
        let (sector, seq) = match self.active() {
            Some((i, r)) => {
                let step = if r.slot() == slot { SLOTS } else { 1 };
                (1 - i, r.seq.checked_add(step).filter(|&s| s != u32::MAX).ok_or(Error::State)?)
            }
            None => (0, slot + 1),
        };
        Ok(Write::new(sector, Record::new(seq, state)))
    }

    /// The writes that make the verified image start next, to be stored in this
    /// order. `slots` are `ota_0` and `ota_1` of the partition table, `running`
    /// is the index of the one in use. [`Error::State`] if that firmware is not
    /// confirmed itself. On the device [`Device::finish`](crate::Device::finish)
    /// calls this; an image that no [`Plan`](crate::Plan) allowed is refused.
    pub fn select(&self, image: &Verified, slots: &[Slot; 2], running: u32) -> Result<[Option<Write>; 2], Error> {
        let at = slots.iter().position(|s| *s == image.slot()).ok_or(Error::Setup)? as u32;
        if at == running || running >= SLOTS || image.kind() != Kind::Firmware || image.needs_note().is_none() {
            return Err(Error::Setup);
        }
        self.next(at, running)
    }

    /// The same for the firmware in the other slot, which has worked before:
    /// see [`Device::go_back`](crate::Device::go_back).
    pub(crate) fn swap(&self, running: u32) -> Result<[Option<Write>; 2], Error> {
        let at = 1u32.checked_sub(running).ok_or(Error::Setup)?;
        if self.has_worked(at) { self.next(at, running) } else { Err(Error::State) }
    }

    /// Whether the firmware in `slot` was confirmed once, and nothing was
    /// selected there since.
    pub(crate) fn has_worked(&self, slot: u32) -> bool {
        self.records.iter().flatten().any(|r| r.slot() == slot && r.settled())
    }

    fn next(&self, at: u32, running: u32) -> Result<[Option<Write>; 2], Error> {
        // Something must be there to go back to: the running firmware.
        let mut known = *self;
        let mut first = None;
        match self.active() {
            Some((_, r)) if r.slot() == running => {
                // It has to know that it works before it is relied on.
                if !r.settled() {
                    return Err(Error::State);
                }
            }
            _ => {
                let w = self.beat(running, State::Valid)?;
                known.records[w.sector as usize] = Record::parse(&w.record);
                first = Some(w);
            }
        }
        Ok([first, Some(known.beat(at, State::New)?)])
    }

    /// What the firmware in slot `running` has to do now that it has started.
    #[must_use]
    pub fn start(&self, running: u32) -> Start {
        let Some((sector, r)) = self.active() else {
            // The bootloader writes a record of its own in this case; if it did
            // not, `select` will.
            return Start::Settled;
        };
        if r.slot() != running % SLOTS {
            return self.beat(running % SLOTS, State::Valid).map_or(Start::Settled, Start::Instead);
        }
        match r.state {
            _ if r.settled() => Start::Settled,
            Some(State::New) => {
                let r = Record { label: TRIED, state: Some(State::Pending), ..r };
                Start::Trial(Some(Write::new(sector, r)))
            }
            Some(State::Pending) if r.label == TRIED => self.reject(running).map_or(Start::Trial(None), Start::GoBack),
            _ => Start::Trial(None),
        }
    }

    /// The firmware in slot `running` works. `None` if that is known already.
    #[must_use]
    pub fn confirm(&self, running: u32) -> Option<Write> {
        let (sector, r) = self.active()?;
        (r.slot() == running && !r.settled()).then(|| Write::new(sector, Record::new(r.seq, State::Valid)))
    }

    /// The firmware in slot `running` does not work: store the write and
    /// restart. Fails with [`Error::State`] if there is nothing to go back to.
    pub fn reject(&self, running: u32) -> Result<Write, Error> {
        let (sector, r) = self.active().ok_or(Error::State)?;
        let other = self.records[1 - sector].filter(|o| o.may_start() && o.slot() != r.slot());
        if r.slot() != running || other.is_none() {
            return Err(Error::State);
        }
        Ok(Write::new(sector, Record::new(r.seq, State::Invalid)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values of Python's `zlib.crc32(struct.pack('<I', seq), 0xFFFFFFFF)`,
    /// which is what Espressif's `otatool.py` writes.
    #[test]
    fn crc_is_the_roms() {
        for (seq, want) in CRCS {
            assert_eq!(crc(seq), want, "{seq:#x}");
        }
    }

    const CRCS: [(u32, u32); 5] =
        [(0, 0xFFFF_FFFF), (1, 0x4743_989A), (2, 0x55F6_3774), (3, 0xED4A_5011), (0x1234_5678, 0x71D6_A731)];
}
