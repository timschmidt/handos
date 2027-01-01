//! Going back to a backup, so that the power may go at any moment.
//!
//! The stores cannot be replaced while they are in use, and a card can be
//! taken out. So the backup first goes to a third place, the slot of the other
//! firmware, which lies idle between two updates ([`lay`]). Nothing of the
//! owner's is touched by that. When all of it is there and was read again, a
//! plan is written behind it ([`Laid::order`]). From that moment on it is done:
//! the device restarts, and [`resume`] finds the plan before anybody has opened
//! a store. It copies sector by sector what is different, and if it is cut it
//! begins again at the next start. The card is not needed for that.
//!
//! ```text
//! the slot   stores, one behind the other … | plan | marks
//! marks      begun · copied · tidied: a word each, erased until then
//! ```
//!
//! After the copying the services start, [`After`] says what they have to do
//! once, and [`tidied`] that they have done it. What is left in the slot is
//! erased by [`sweep`] at leisure: some of it is not sealed.

use super::{Failed, Head, PARTS, Part, Room, SECTOR, head_of, id, mille, open, read_at};
use crate::put::Cards;
use embedded_storage_async::nor_flash::{NorFlash, ReadNorFlash};
use hand_apps::services::Moment;
use hand_vault::lock::{Lock, SHEET};
use sha2::{Digest, Sha256};

const MAGIC: &[u8; 8] = b"HANDREST";
/// Sectors at the end of the slot.
const TAIL: usize = 2 * SECTOR;
/// Sectors that the plan can tell about.
const MOST: usize = 8 * (SHEET_AT - BLANK);

const TABLE: usize = 40;
const DIGEST: usize = TABLE + 8 * PARTS;
const BLANK: usize = 256;
const SHEET_AT: usize = 1024;
const SUM: usize = SECTOR - 32;

const BEGUN: u32 = 0;
const COPIED: u32 = 4;
const TIDIED: u32 = 8;

/// How the chosen backup fits this device.
#[derive(Clone, Copy, Debug)]
#[allow(clippy::large_enum_variant, reason = "one of them, in PSRAM")]
pub enum Way {
    /// Its lock is that of this device, or nobody can say: all of it is taken,
    /// and the lock stays.
    Whole,
    /// Another lock has sealed it, and nobody can open that. What is sealed is
    /// left out.
    Open,
    /// The same, but this sheet opens it, with the present PIN of this device:
    /// [`Lock::adopt`].
    Sheet([u8; SHEET]),
}

/// What the services do once after the copying.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct After {
    /// When the backup was made.
    pub at: Moment,
    /// The vault and the private records that came along are sealed for
    /// another lock, so they go.
    pub drop_sealed: bool,
    /// Which model this device is. That of the backup may be another one, and
    /// then a wrong pin would be driven.
    pub model: i32,
}

struct Plan {
    after: After,
    parts: [(u32, u32); PARTS],
    /// Of the stores in the slot.
    digest: [u8; 32],
    sheet: Option<[u8; SHEET]>,
    /// A bit for each sector that has nothing in it. Most have not.
    blank: [u8; SHEET_AT - BLANK],
}

impl Plan {
    fn encode(&self, b: &mut [u8; SECTOR]) {
        b.fill(0);
        b[..8].copy_from_slice(MAGIC);
        b[8..12].copy_from_slice(&self.after.at.day.to_le_bytes());
        b[12..14].copy_from_slice(&self.after.at.minute.to_le_bytes());
        b[14] = self.after.drop_sealed.into();
        b[15] = self.sheet.is_some().into();
        b[16..20].copy_from_slice(&self.after.model.to_le_bytes());
        for (to, (id, len)) in b[TABLE..].as_chunks_mut::<8>().0.iter_mut().zip(self.parts) {
            to[..4].copy_from_slice(&id.to_le_bytes());
            to[4..].copy_from_slice(&len.to_le_bytes());
        }
        b[DIGEST..DIGEST + 32].copy_from_slice(&self.digest);
        b[BLANK..SHEET_AT].copy_from_slice(&self.blank);
        if let Some(s) = &self.sheet {
            b[SHEET_AT..SHEET_AT + SHEET].copy_from_slice(s);
        }
        let sum = Sha256::digest(&b[..SUM]);
        b[SUM..].copy_from_slice(&sum);
    }

    fn decode(b: &[u8; SECTOR]) -> Option<Self> {
        if &b[..8] != MAGIC || Sha256::digest(&b[..SUM])[..] != b[SUM..] {
            return None;
        }
        let word = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let at = Moment { day: word(8).cast_signed(), minute: u16::from_le_bytes([b[12], b[13]]) };
        let mut parts = [(0, 0); PARTS];
        for (i, p) in parts.iter_mut().enumerate() {
            *p = (word(TABLE + 8 * i), word(TABLE + 8 * i + 4));
        }
        Some(Self {
            after: After { at, drop_sealed: b[14] != 0, model: word(16).cast_signed() },
            parts,
            digest: *b[DIGEST..].first_chunk()?,
            sheet: if b[15] == 0 { None } else { b[SHEET_AT..].first_chunk().copied() },
            blank: *b[BLANK..].first_chunk()?,
        })
    }

    fn is_blank(&self, sector: usize) -> bool {
        self.blank.get(sector / 8).is_some_and(|b| b & 1 << (sector % 8) != 0)
    }

    /// Sectors of the slot that the stores take.
    fn sectors(&self) -> usize {
        self.parts.iter().map(|p| p.1 as usize / SECTOR).sum()
    }
}

/// Where plan and marks are. `None` if the slot is no place for that.
fn tail<S: ReadNorFlash>(slot: &S) -> Option<u32> {
    let at = slot.capacity().checked_sub(TAIL)?;
    at.is_multiple_of(SECTOR).then_some(at as u32)
}

async fn plan_in<S: NorFlash>(slot: &mut S, b: &mut [u8; SECTOR]) -> Option<(Plan, u32)> {
    let at = tail(slot)?;
    // At nearly every start that is all of it.
    let magic = b.first_chunk_mut::<8>()?;
    slot.read(at, magic).await.ok()?;
    if magic != MAGIC {
        return None;
    }
    slot.read(at, b).await.ok()?;
    let plan = Plan::decode(b)?;
    // Written by us, so this is always so.
    (plan.sectors() * SECTOR <= at as usize && plan.sectors() <= MOST).then_some((plan, at))
}

/// Makes this sector what `want` is, if it is not. Nothing is erased twice.
async fn put<F: NorFlash>(flash: &mut F, at: u32, want: &[u8; SECTOR], b: &mut [u8; SECTOR]) -> Result<(), Failed> {
    let bad = |_| Failed::Flash;
    flash.read(at, b).await.map_err(bad)?;
    if b == want {
        return Ok(());
    }
    if b.iter().any(|b| *b != 0xff) {
        flash.erase(at, at + SECTOR as u32).await.map_err(bad)?;
    }
    if want.iter().any(|b| *b != 0xff) {
        flash.write(at, want).await.map_err(bad)?;
    }
    flash.read(at, b).await.map_err(bad)?;
    if b == want { Ok(()) } else { Err(Failed::Flash) }
}

/// What is sealed as a whole, and of no use under another lock. This device
/// keeps its own.
const SEALED: [u32; 3] = [id::MESSAGES, id::NETWORKS, id::KEYBOARDS];

/// A backup that lies in the slot, and does nothing before [`Laid::order`].
pub struct Laid(Plan);

/// Brings a backup into the slot. `known` are the stores of this device with
/// their sizes, and `head` is what [`super::check`] gave.
///
/// # Errors
/// Then all is as before.
pub async fn lay<S: NorFlash>(
    cards: &mut impl Cards,
    (name, head): (&str, &Head),
    (way, model): (&Way, i32),
    known: &[(u32, u32)],
    slot: &mut S,
    room: &mut Room<'_>,
    mut tell: impl FnMut(u16),
) -> Result<Laid, Failed> {
    const { assert!(S::ERASE_SIZE <= SECTOR && S::WRITE_SIZE <= 4 && S::READ_SIZE <= 4) };
    let bad = |_| Failed::Flash;
    let end = tail(slot).ok_or(Failed::Flash)?;
    let [here, there] = &mut *room.pieces;
    let mut file = open(cards, name).await?;
    // It may have been replaced since.
    if head_of(cards, &mut file, here).await? != *head {
        return Err(Failed::Damaged);
    }
    // First of all, so that a plan from before never meets other stores.
    slot.erase(end, end + TAIL as u32).await.map_err(bad)?;

    let mut plan = Plan {
        after: After { at: head.at, drop_sealed: matches!(way, Way::Open), model },
        parts: [(0, 0); PARTS],
        digest: [0; 32],
        sheet: if let Way::Sheet(s) = way { Some(*s) } else { None },
        blank: [0; SHEET_AT - BLANK],
    };
    let takes =
        |id: u32| known.iter().find(|k| k.0 == id).filter(|_| !matches!(way, Way::Open) || !SEALED.contains(&id));
    let (mut n, mut from, mut done) = (0, SECTOR as u64, 0);
    let (mut all, mut staged) = (Sha256::new(), Sha256::new());
    for &(id, len) in &head.parts {
        let mine = takes(id);
        // A store may have grown in a later version, and then a part of one is
        // worse than none.
        if mine.is_some_and(|m| m.1 != len) {
            return Err(Failed::Newer);
        }
        if mine.is_some() && len > 0 {
            if (done + len as usize) > end as usize || (done + len as usize) / SECTOR > MOST {
                return Err(Failed::Flash);
            }
            plan.parts[n] = (id, len);
            n += 1;
        }
        for _ in 0..len as usize / SECTOR {
            read_at(cards, &mut file, from, here).await?;
            from += SECTOR as u64;
            all.update(&here[..]);
            if mine.is_some() {
                staged.update(&here[..]);
                if here.iter().all(|b| *b == 0xff) {
                    plan.blank[done / SECTOR / 8] |= 1 << (done / SECTOR % 8);
                } else {
                    put(slot, done as u32, here, there).await?;
                }
                done += SECTOR;
            }
            tell(mille(from, file.size()).min(990));
        }
    }
    // What was checked before the question is what was read now.
    if all.finalize()[..] != head.digest || n == 0 {
        return Err(Failed::Damaged);
    }
    plan.digest = staged.finalize().into();
    if digest(slot, &plan, here).await? != plan.digest {
        return Err(Failed::Flash);
    }
    Ok(Laid(plan))
}

impl Laid {
    /// From here on it is done: the device has to restart, and until then
    /// nobody may use the slot.
    ///
    /// # Errors
    /// Those of the flash. Then there is no plan, and all is as before.
    pub async fn order<S: NorFlash>(&self, slot: &mut S, room: &mut Room<'_>) -> Result<(), Failed> {
        let end = tail(slot).ok_or(Failed::Flash)?;
        let [here, there] = &mut *room.pieces;
        self.0.encode(here);
        put(slot, end, here, there).await
    }
}

/// Of what is in the slot.
async fn digest<S: NorFlash>(slot: &mut S, plan: &Plan, b: &mut [u8; SECTOR]) -> Result<[u8; 32], Failed> {
    let mut hash = Sha256::new();
    for i in 0..plan.sectors() {
        staged(slot, plan, i, b).await?;
        hash.update(&b[..]);
    }
    Ok(hash.finalize().into())
}

/// One sector of it.
async fn staged<S: NorFlash>(slot: &mut S, plan: &Plan, i: usize, b: &mut [u8; SECTOR]) -> Result<(), Failed> {
    if plan.is_blank(i) {
        b.fill(0xff);
        return Ok(());
    }
    slot.read((i * SECTOR) as u32, b).await.map_err(|_| Failed::Flash)
}

/// What was found at the start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Resumed {
    /// Nothing to do, as at nearly every start.
    Nothing,
    /// The stores are those of the backup. The services do this, and then
    /// somebody calls [`tidied`].
    Tidy(After),
    /// All is done but for [`sweep`].
    Sweep,
}

async fn mark<S: NorFlash>(slot: &mut S, which: u32) -> Result<(), Failed> {
    let at = tail(slot).ok_or(Failed::Flash)?;
    slot.write(at + SECTOR as u32 + which, &[0; 4]).await.map_err(|_| Failed::Flash)
}

/// Finishes what [`Laid::order`] has begun. Before anybody opens one of the
/// stores or the lock. Without a plan it reads one sector.
///
/// # Errors
/// If the flash does not do it. The plan stays, for the next start.
pub async fn resume<S: NorFlash, F: NorFlash>(
    slot: &mut S,
    parts: &mut [Part<F>],
    lock: &mut F,
    room: &mut Room<'_>,
    mut tell: impl FnMut(u16),
) -> Result<Resumed, Failed> {
    let bad = |_| Failed::Flash;
    let [here, there] = &mut *room.pieces;
    let Some((plan, at)) = plan_in(slot, here).await else { return Ok(Resumed::Nothing) };
    let mut marks = [0; 12];
    slot.read(at + SECTOR as u32, &mut marks).await.map_err(bad)?;
    // A word that was cut is as good as a whole one: what it follows was done.
    let is = |which: u32| marks[which as usize..][..4] != [0xff; 4];
    if is(TIDIED) {
        return Ok(Resumed::Sweep);
    }
    if is(COPIED) {
        return Ok(Resumed::Tidy(plan.after));
    }
    if !is(BEGUN) {
        // As long as nothing was changed there is a way back.
        if digest(slot, &plan, here).await? != plan.digest {
            slot.erase(at, at + TAIL as u32).await.map_err(bad)?;
            return Ok(Resumed::Nothing);
        }
        mark(slot, BEGUN).await?;
    }
    let (mut i, all) = (0, plan.sectors());
    for (id, len) in plan.parts {
        let mut mine = parts.iter_mut().find(|p| p.id == id && p.flash.capacity() == len as usize);
        for from in (0..len).step_by(SECTOR) {
            if let Some(p) = &mut mine {
                staged(slot, &plan, i, here).await?;
                put(&mut p.flash, from, here, there).await?;
            }
            i += 1;
            tell(mille(i as u64, all as u64));
        }
    }
    if let Some(sheet) = &plan.sheet {
        Lock::place(lock, sheet).await.map_err(|_| Failed::Flash)?;
    }
    mark(slot, COPIED).await?;
    Ok(Resumed::Tidy(plan.after))
}

/// The services have done what [`After`] says, and it is in flash.
///
/// # Errors
/// Those of the flash. Then they do it again at the next start.
pub async fn tidied<S: NorFlash>(slot: &mut S) -> Result<(), Failed> {
    mark(slot, TIDIED).await
}

/// Erases what a restore has left in the slot, and the plan last.
///
/// # Errors
/// Those of the flash. The next start asks for it again.
pub async fn sweep<S: NorFlash>(slot: &mut S, room: &mut Room<'_>) -> Result<(), Failed> {
    let Some((plan, at)) = plan_in(slot, &mut room.pieces[0]).await else { return Ok(()) };
    for i in (0..plan.sectors()).filter(|i| !plan.is_blank(*i)) {
        let from = (i * SECTOR) as u32;
        slot.erase(from, from + SECTOR as u32).await.map_err(|_| Failed::Flash)?;
    }
    slot.erase(at, at + TAIL as u32).await.map_err(|_| Failed::Flash)
}
