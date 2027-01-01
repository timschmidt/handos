//! The lock: master key, PIN or passphrase, recovery code, wrong tries.
//!
//! ```text
//! let mut attempt = lock.begin(now).await?;       // counted in flash first
//! attempt.derive(pin, device, memory)?;           // about a second of work, in any task
//! lock.unlock(&mut attempt, now, &mut keys).await?;
//! ```
//!
//! **In flash,** four sectors: two with the same *sheet* (the master key,
//! wrapped), two for the count of tries. A change writes the new sheet over the
//! first copy, checks it, then over the second. So there is always a whole
//! one, a bad sector is survived, and after a change nothing is left of what
//! the old PIN could open. A cut in between is finished by [`Lock::mount`].
//!
//! Futures must run to their end; after a dropped one, or [`Error::Flash`],
//! mount again.

use crate::kdf::{self, Cost};
use crate::keys::{Keys, OVERHEAD, Sealer};
use crate::secret::{SHALLOW, Secret, fresh, scrub};
use crate::tries::{Tries, Wait};
use crate::{Error, Random};
use argon2::Block;
use embedded_storage_async::nor_flash::{NorFlash, NorFlashError, NorFlashErrorKind};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use zeroize::Zeroize;

pub use crate::tries::delay;

pub(crate) const SECTOR: u32 = 4096;
/// Size of the partition.
pub const PARTITION: u32 = 4 * SECTOR;
const TRIES: u32 = 2 * SECTOR;

const MAGIC: &[u8; 4] = b"HVK1";
/// Bytes of a sheet, see [`Lock::adopt`].
pub const SHEET: usize = 256;
const WRAPPED: usize = 32 + OVERHEAD;
/// What the wrapping of the master key is bound to: style, cost, device, salt.
const TERMS: usize = 32;

/// Shortest and longest PIN or passphrase, in bytes of UTF-8.
pub const MIN_CODE: usize = 4;
pub const MAX_CODE: usize = 128;

pub(crate) fn flash_error(e: impl NorFlashError) -> Error {
    Error::Flash(e.kind())
}

/// What the lock screen asks for. Anyone who reads the flash can see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Style {
    /// Nothing. The master key lies open in flash.
    Off = 0,
    /// Digits.
    Pin = 1,
    Passphrase = 2,
}

/// Four bytes that tell one device from another, zero for "any".
fn device_tag(device: &[u8]) -> [u8; 4] {
    if device.is_empty() {
        return [0; 4];
    }
    let h = Sha256::new().chain_update(b"HandOS device 1").chain_update(device).finalize();
    [h[0], h[1], h[2], h[3]]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Terms {
    style: Style,
    cost: Cost,
    device: [u8; 4],
    salt: [u8; 16],
}

impl Terms {
    fn encode(&self) -> [u8; TERMS] {
        let mut b = [0; TERMS];
        b[0] = self.style as u8;
        b[4..8].copy_from_slice(&self.cost.kib.to_le_bytes());
        b[8..12].copy_from_slice(&self.cost.passes.to_le_bytes());
        b[12..16].copy_from_slice(&self.device);
        b[16..].copy_from_slice(&self.salt);
        b
    }

    fn decode(b: &[u8; TERMS]) -> Option<Self> {
        let word = |i: usize| [b[i], b[i + 1], b[i + 2], b[i + 3]];
        let cost = Cost { kib: u32::from_le_bytes(word(4)), passes: u32::from_le_bytes(word(8)) };
        let style = match b[0] {
            0 => Style::Off,
            1 => Style::Pin,
            2 => Style::Passphrase,
            _ => return None,
        };
        let salt = *b.last_chunk()?;
        (style == Style::Off || cost.is_sane()).then_some(Terms { style, cost, device: word(12), salt })
    }
}

/// The master key, wrapped once or twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sheet {
    generation: u32,
    terms: Terms,
    by_code: [u8; WRAPPED],
    by_recovery: Option<[u8; WRAPPED]>,
}

const BY_CODE: usize = 8 + TERMS;
const BY_RECOVERY: usize = BY_CODE + WRAPPED;
const FLAG: usize = BY_RECOVERY + WRAPPED;
const CHECK: usize = SHEET - 8;

impl Sheet {
    fn encode(&self) -> [u8; SHEET] {
        let mut b = [0; SHEET];
        b[..4].copy_from_slice(MAGIC);
        b[4..8].copy_from_slice(&self.generation.to_le_bytes());
        b[8..BY_CODE].copy_from_slice(&self.terms.encode());
        b[BY_CODE..BY_RECOVERY].copy_from_slice(&self.by_code);
        if let Some(w) = &self.by_recovery {
            b[BY_RECOVERY..FLAG].copy_from_slice(w);
            b[FLAG] = 1;
        }
        let hash = Sha256::digest(&b[..CHECK]);
        b[CHECK..].copy_from_slice(&hash[..8]);
        b
    }

    fn decode(b: &[u8; SHEET]) -> Option<Self> {
        if &b[..4] != MAGIC || Sha256::digest(&b[..CHECK])[..8] != b[CHECK..] {
            return None;
        }
        Some(Sheet {
            generation: u32::from_le_bytes(*b[4..].first_chunk()?),
            terms: Terms::decode(b[8..].first_chunk()?)?,
            by_code: *b[BY_CODE..].first_chunk()?,
            by_recovery: match b[FLAG] {
                0 => None,
                _ => Some(*b[BY_RECOVERY..].first_chunk()?),
            },
        })
    }
}

/// One try, already counted. Made by [`Lock::begin`], and good for one use.
pub struct Attempt {
    terms: Terms,
    pair: Secret<64>,
    spent: bool,
}

impl Attempt {
    /// The slow part. `memory` needs [`Lock::cost`]`.kib` blocks and is wiped
    /// afterwards. `device` is what [`NewCode::derive`] was given.
    pub fn derive(&mut self, code: &[u8], device: &[u8], memory: &mut [Block]) -> Result<(), Error> {
        if self.spent {
            return Err(Error::Locked);
        }
        if self.terms.style == Style::Off {
            return Ok(());
        }
        if self.terms.device != [0; 4] && self.terms.device != device_tag(device) {
            return Err(Error::OtherDevice);
        }
        if !(MIN_CODE..=MAX_CODE).contains(&code.len()) {
            // Cannot be right; the empty key will be refused.
            return Ok(());
        }
        let device = if self.terms.device == [0; 4] { &[] } else { device };
        kdf::derive(code, &self.terms.salt, device, self.terms.cost, memory, &mut self.pair)
    }
}

/// What [`Lock::settle`] makes valid. Like the partition it holds the master
/// key only wrapped.
#[derive(Clone, Copy)]
pub struct Draft {
    by_code: Option<(Terms, [u8; WRAPPED])>,
    by_recovery: [u8; WRAPPED],
}

/// A PIN or passphrase to be set, good for one use.
pub struct NewCode {
    terms: Terms,
    pair: Secret<64>,
    ready: bool,
}

impl NewCode {
    pub fn new(style: Style, cost: Cost, random: &mut impl Random) -> Result<Self, Error> {
        let mut salt = [0; 16];
        random.fill(&mut salt)?;
        // Without a code the "key" is zeros: honest, not hidden.
        let ready = style == Style::Off;
        Ok(NewCode { terms: Terms { style, cost, device: [0; 4], salt }, pair: Secret::new(), ready })
    }

    /// The slow part, as in [`Attempt::derive`]. If `device` is not empty the
    /// code works on this device only; it should be bytes that identify the
    /// chip and are never sent anywhere.
    pub fn derive(&mut self, code: &[u8], device: &[u8], memory: &mut [Block]) -> Result<(), Error> {
        if self.terms.style == Style::Off {
            return Ok(());
        }
        if !(MIN_CODE..=MAX_CODE).contains(&code.len()) {
            return Err(Error::Length);
        }
        self.terms.device = device_tag(device);
        kdf::derive(code, &self.terms.salt, device, self.terms.cost, memory, &mut self.pair)?;
        self.ready = true;
        Ok(())
    }
}

/// Letters of a written recovery code, without the hyphens.
const LETTERS: usize = 28;

/// 128 random bits that open the lock without the PIN, for the owner to
/// write on paper. No try is counted and no slow function is needed: nobody
/// can guess it.
#[derive(Default)]
pub struct RecoveryCode(Secret<16>);

impl RecoveryCode {
    /// Empty; [`RecoveryCode::read`] or [`Lock::add_recovery`] fills it.
    pub const fn new() -> Self {
        RecoveryCode(Secret::new())
    }

    /// 28 letters: the code and 12 bits of checksum against slips.
    #[inline(never)]
    fn letters(&self, out: &mut [u8; LETTERS]) {
        let mut b = Secret::<18>::new();
        b.0[..16].copy_from_slice(&self.0.0);
        let check = Sha256::new().chain_update(b"HandOS recovery 1").chain_update(self.0.0).finalize();
        b.0[16..].copy_from_slice(&[check[0], check[1] & 0xf0]);
        let mut all = Secret::<29>::new();
        hand_otp::base32::encode(&b.0, &mut all.0);
        out.copy_from_slice(&all.0[..LETTERS]);
    }

    /// `ABCD-EFGH-…`: seven groups. The caller wipes `out`.
    pub fn write<'b>(&self, out: &'b mut [u8; 34]) -> &'b str {
        let mut letters = Secret::<LETTERS>::new();
        self.letters(&mut letters.0);
        out.fill(b'-');
        for (to, from) in out.chunks_mut(5).zip(letters.0.chunks(4)) {
            to[..4].copy_from_slice(from);
        }
        scrub::<SHALLOW>();
        core::str::from_utf8(out).unwrap_or("")
    }

    /// Reads it as typed: case, spaces and hyphens do not matter.
    /// [`Error::Malformed`] is a slip of the finger, not a wrong code.
    pub fn read(&mut self, typed: &str) -> Result<(), Error> {
        let done = self.parse(typed);
        scrub::<SHALLOW>();
        done
    }

    #[inline(never)]
    fn parse(&mut self, typed: &str) -> Result<(), Error> {
        let mut letters = Secret::<LETTERS>::new();
        let mut n = 0;
        for c in typed.bytes().filter(|c| !matches!(c, b' ' | b'-')) {
            *letters.0.get_mut(n).ok_or(Error::Malformed)? = c.to_ascii_uppercase();
            n += 1;
        }
        let mut b = Secret::<18>::new();
        hand_otp::base32::decode(&letters.0[..n], &mut b.0).map_err(|_| Error::Malformed)?;
        self.0.0.copy_from_slice(&b.0[..16]);
        let mut again = Secret::<LETTERS>::new();
        self.letters(&mut again.0);
        if again.0 == letters.0 {
            return Ok(());
        }
        self.0.wipe();
        Err(Error::Malformed)
    }

    #[inline(never)]
    fn pair(&self, out: &mut Secret<64>) -> Result<(), Error> {
        let h = Hkdf::<Sha256>::new(Some(b"HandOS recovery 1"), &self.0.0);
        h.expand(b"wrap", &mut out.0).map_err(|_| Error::Malformed)
    }
}

const CONTEXT_CODE: &[u8] = b"master by code";
const CONTEXT_RECOVERY: &[u8] = b"master by recovery";

fn wrap(
    pair: &Secret<64>,
    context: &[&[u8]],
    master: &Secret<32>,
    random: &mut impl Random,
) -> Result<[u8; WRAPPED], Error> {
    let mut out = [0; WRAPPED];
    Sealer::from_pair(pair).seal(context, &master.0, &mut out, random)?;
    Ok(out)
}

#[inline(never)]
fn unwrap(pair: &Secret<64>, context: &[&[u8]], wrapped: &[u8], master: &mut Secret<32>) -> Result<(), Error> {
    let mut b = Secret::<WRAPPED>::new();
    b.0.copy_from_slice(wrapped);
    let open = Sealer::from_pair(pair).open(context, &mut b.0)?;
    master.0.copy_from_slice(open);
    Ok(())
}

/// The recovery half of a lock, for backups; see [`Lock::backup`].
pub const BACKUP: usize = 80;
const BACKUP_MAGIC: &[u8; 7] = b"HVBACK1";

pub struct Lock<F> {
    flash: F,
    sheet: Sheet,
    /// Which copies are known to be good.
    good: [bool; 2],
    tries: Tries,
    wait: Wait,
}

impl<F: NorFlash> Lock<F> {
    /// First set-up: makes the master key. Erases what was there, and with it
    /// the only way to data sealed before. `now` is always milliseconds since
    /// the start, never the time of day.
    pub async fn create(
        flash: F,
        code: &mut NewCode,
        random: &mut impl Random,
        now: u64,
        keys: &mut Keys,
    ) -> Result<Self, Error> {
        let mut master = Secret::<32>::new();
        fresh(&mut master, random)?;
        Self::create_with(flash, code, &master, None, random, now, keys).await
    }

    async fn create_with(
        mut flash: F,
        code: &mut NewCode,
        master: &Secret<32>,
        by_recovery: Option<[u8; WRAPPED]>,
        random: &mut impl Random,
        now: u64,
        keys: &mut Keys,
    ) -> Result<Self, Error> {
        const { assert!(F::WRITE_SIZE <= 4 && F::READ_SIZE <= 4 && F::ERASE_SIZE <= SECTOR as usize) };
        if flash.capacity() < PARTITION as usize {
            return Err(Error::NoSpace);
        }
        let sheet = Self::new_sheet(0, code, master, by_recovery, random)?;
        // From the end: while the second copy is empty and the first unreadable, there is no lock.
        flash.erase(SECTOR, PARTITION).await.map_err(flash_error)?;
        flash.erase(0, SECTOR).await.map_err(flash_error)?;
        let tries = Tries::create(&mut flash, TRIES, 0).await?;
        let mut lock = Lock { flash, sheet, good: [false; 2], tries, wait: Wait::new(now, 0) };
        lock.write_both(sheet).await?;
        keys.fill(master, now)?;
        Ok(lock)
    }

    fn new_sheet(
        before: u32,
        code: &mut NewCode,
        master: &Secret<32>,
        by_recovery: Option<[u8; WRAPPED]>,
        random: &mut impl Random,
    ) -> Result<Sheet, Error> {
        if !code.ready {
            return Err(Error::Length);
        }
        let by_code = wrap(&code.pair, &[CONTEXT_CODE, &code.terms.encode()], master, random)?;
        code.pair.wipe();
        code.ready = false;
        Ok(Sheet { generation: before + 1, terms: code.terms, by_code, by_recovery })
    }

    /// Finds the lock and finishes a change that was cut.
    pub async fn mount(mut flash: F, now: u64) -> Result<Self, Error> {
        if flash.capacity() < PARTITION as usize {
            return Err(Error::NoSpace);
        }
        let mut found = [None; 2];
        for (i, found) in found.iter_mut().enumerate() {
            let mut b = [0; SHEET];
            flash.read(i as u32 * SECTOR, &mut b).await.map_err(flash_error)?;
            *found = Sheet::decode(&b);
        }
        let generation = |s: &Option<Sheet>| s.as_ref().map_or(0, |s| s.generation);
        let newest = if generation(&found[1]) > generation(&found[0]) { found[1] } else { found[0] };
        let Some(sheet) = newest else {
            let mut b = [0; SHEET];
            flash.read(SECTOR, &mut b).await.map_err(flash_error)?;
            // Set-up fills the first copy first, and every later change has a whole one.
            return Err(if b == [0xff; SHEET] { Error::NotSetUp } else { Error::Damaged });
        };
        let tries = Tries::mount(&mut flash, TRIES).await?;
        let wait = Wait::new(now, tries.failures);
        let good = found.map(|f| f == newest);
        let mut lock = Lock { flash, sheet, good, tries, wait };
        for i in 0..2 {
            if !lock.good[i] {
                // If the sector is dead the lock still works from the other one.
                let _ = lock.write_copy(i, &sheet).await;
            }
        }
        Ok(lock)
    }

    async fn write_copy(&mut self, i: usize, sheet: &Sheet) -> Result<(), Error> {
        let at = i as u32 * SECTOR;
        self.good[i] = false;
        self.flash.erase(at, at + SECTOR).await.map_err(flash_error)?;
        let b = sheet.encode();
        self.flash.write(at, &b).await.map_err(flash_error)?;
        let mut back = [0; SHEET];
        self.flash.read(at, &mut back).await.map_err(flash_error)?;
        if back != b {
            return Err(Error::Flash(NorFlashErrorKind::Other));
        }
        self.good[i] = true;
        Ok(())
    }

    async fn write_both(&mut self, sheet: Sheet) -> Result<(), Error> {
        // Never first over the only good copy.
        let first = usize::from(self.good[0] && !self.good[1]);
        self.write_copy(first, &sheet).await?;
        self.sheet = sheet;
        self.write_copy(1 - first, &sheet).await
    }

    pub fn style(&self) -> Style {
        self.sheet.terms.style
    }

    /// If this differs from [`Cost::UNLOCK`], a [`Lock::change`] to the same
    /// code brings the lock up to date.
    pub fn cost(&self) -> Cost {
        self.sheet.terms.cost
    }

    pub fn has_recovery(&self) -> bool {
        self.sheet.by_recovery.is_some()
    }

    /// Tries since the last right one.
    pub fn failures(&self) -> u32 {
        self.tries.failures
    }

    /// Milliseconds until [`Lock::begin`] works again. A restart begins the
    /// wait anew.
    pub fn wait(&mut self, now: u64) -> u64 {
        self.wait.left(now)
    }

    /// Counts a try in flash. If that fails there is no try.
    pub async fn begin(&mut self, now: u64) -> Result<Attempt, Error> {
        if self.sheet.terms.style != Style::Off {
            match self.wait(now) {
                0 => {}
                left => return Err(Error::Wait(left)),
            }
            let n = self.tries.failures.saturating_add(1);
            self.tries.put(&mut self.flash, n).await?;
            self.wait.restart(now, n);
        }
        Ok(Attempt { terms: self.sheet.terms, pair: Secret::new(), spent: false })
    }

    async fn check(&mut self, attempt: &mut Attempt, now: u64, master: &mut Secret<32>) -> Result<(), Error> {
        let context = [CONTEXT_CODE, &self.sheet.terms.encode()];
        if attempt.spent {
            return Err(Error::Locked);
        }
        let right = unwrap(&attempt.pair, &context, &self.sheet.by_code, master);
        attempt.pair.wipe();
        attempt.spent = true;
        scrub::<SHALLOW>();
        if right.is_err() {
            self.wait.restart(now, self.tries.failures);
            return Err(Error::Wrong(self.wait(now)));
        }
        if self.tries.failures > 0 {
            // If this cannot be written the owner gets in all the same.
            if self.tries.put(&mut self.flash, 0).await.is_ok() {
                self.wait.restart(now, 0);
            }
        }
        Ok(())
    }

    pub async fn unlock(&mut self, attempt: &mut Attempt, now: u64, keys: &mut Keys) -> Result<(), Error> {
        let mut master = Secret::new();
        self.check(attempt, now, &mut master).await?;
        keys.fill(&master, now)
    }

    /// Another PIN, passphrase, cost, or none at all. Nothing that is sealed
    /// has to be sealed again. The recovery code stays as it is.
    pub async fn change(
        &mut self,
        attempt: &mut Attempt,
        new: &mut NewCode,
        random: &mut impl Random,
        now: u64,
    ) -> Result<(), Error> {
        if !new.ready {
            return Err(Error::Length);
        }
        let mut master = Secret::new();
        self.check(attempt, now, &mut master).await?;
        let sheet = Self::new_sheet(self.sheet.generation, new, &master, self.sheet.by_recovery, random)?;
        self.write_both(sheet).await
    }

    /// Makes a recovery code; one made before stops working.
    pub async fn add_recovery(
        &mut self,
        attempt: &mut Attempt,
        code: &mut RecoveryCode,
        random: &mut impl Random,
        now: u64,
    ) -> Result<(), Error> {
        let draft = self.draft(attempt, None, code, random, now).await?;
        self.settle(&draft).await
    }

    /// Makes a recovery code, and the wrapping for another PIN if there is
    /// one. Nothing of it counts until [`Lock::settle`]: first the owner must
    /// have the code on paper.
    pub async fn draft(
        &mut self,
        attempt: &mut Attempt,
        new: Option<&mut NewCode>,
        code: &mut RecoveryCode,
        random: &mut impl Random,
        now: u64,
    ) -> Result<Draft, Error> {
        if new.as_ref().is_some_and(|n| !n.ready) {
            return Err(Error::Length);
        }
        let mut master = Secret::new();
        self.check(attempt, now, &mut master).await?;
        let by_code = match new {
            Some(new) => {
                let sheet = Self::new_sheet(0, new, &master, None, random)?;
                Some((sheet.terms, sheet.by_code))
            }
            None => None,
        };
        fresh(&mut code.0, random)?;
        let mut pair = Secret::new();
        code.pair(&mut pair)?;
        Ok(Draft { by_code, by_recovery: wrap(&pair, &[CONTEXT_RECOVERY], &master, random)? })
    }

    /// From now on the draft counts, and what it replaces does not. After an
    /// error it can be tried again.
    pub async fn settle(&mut self, draft: &Draft) -> Result<(), Error> {
        let (terms, by_code) = draft.by_code.unwrap_or((self.sheet.terms, self.sheet.by_code));
        let generation = self.sheet.generation + 1;
        self.write_both(Sheet { generation, terms, by_code, by_recovery: Some(draft.by_recovery) }).await
    }

    pub async fn remove_recovery(&mut self, attempt: &mut Attempt, now: u64) -> Result<(), Error> {
        let mut master = Secret::new();
        self.check(attempt, now, &mut master).await?;
        let generation = self.sheet.generation + 1;
        self.write_both(Sheet { generation, by_recovery: None, ..self.sheet }).await
    }

    fn open_recovery(wrapped: &[u8], code: &RecoveryCode, master: &mut Secret<32>) -> Result<(), Error> {
        let mut pair = Secret::new();
        code.pair(&mut pair)?;
        let right = unwrap(&pair, &[CONTEXT_RECOVERY], wrapped, master);
        scrub::<SHALLOW>();
        right.map_err(|_| Error::Wrong(0))
    }

    /// The PIN is forgotten: open with the recovery code and set a new one.
    /// Works at once, however many wrong tries there were.
    pub async fn recover(
        &mut self,
        code: &RecoveryCode,
        new: &mut NewCode,
        random: &mut impl Random,
        now: u64,
        keys: &mut Keys,
    ) -> Result<(), Error> {
        let by_recovery = self.sheet.by_recovery.ok_or(Error::NotSetUp)?;
        let mut master = Secret::new();
        Self::open_recovery(&by_recovery, code, &mut master)?;
        let sheet = Self::new_sheet(self.sheet.generation, new, &master, Some(by_recovery), random)?;
        self.write_both(sheet).await?;
        self.tries.put(&mut self.flash, 0).await?;
        self.wait.restart(now, 0);
        keys.fill(&master, now)
    }

    /// The master key under the recovery code alone, to go into backups of
    /// sealed data. Safe on a memory card, because the code cannot be guessed;
    /// a PIN could. `None` without a recovery code: then a backup of sealed
    /// data is of no use on another device.
    pub fn backup(&self) -> Option<[u8; BACKUP]> {
        let mut b = [0; BACKUP];
        b[..7].copy_from_slice(BACKUP_MAGIC);
        b[7..].copy_from_slice(&self.sheet.by_recovery?);
        Some(b)
    }

    /// Set up a device from [`Lock::backup`], so that it reads the sealed data of the old one.
    pub async fn restore(
        flash: F,
        backup: &[u8; BACKUP],
        code: &RecoveryCode,
        new: &mut NewCode,
        random: &mut impl Random,
        now: u64,
        keys: &mut Keys,
    ) -> Result<Self, Error> {
        let wrapped = Self::wrapped(backup)?;
        let mut master = Secret::new();
        Self::open_recovery(wrapped, code, &mut master)?;
        Self::create_with(flash, new, &master, Some(*wrapped), random, now, keys).await
    }

    fn wrapped(backup: &[u8; BACKUP]) -> Result<&[u8; WRAPPED], Error> {
        let (magic, wrapped) = backup.split_first_chunk::<7>().ok_or(Error::Malformed)?;
        let wrapped = wrapped.first_chunk().ok_or(Error::Malformed)?;
        if magic == BACKUP_MAGIC { Ok(wrapped) } else { Err(Error::Malformed) }
    }

    /// The sheet with which this device would open the sealed data of another
    /// lock, by its [`Lock::backup`] and recovery code. `attempt` proves the
    /// present code of this one, and `new` is what opens it afterwards.
    ///
    /// Nothing is written: the sheet is for [`Lock::place`], once the data is in
    /// place. Like the partition it holds the master key only wrapped. `keys`
    /// gets the keys of the other lock; forget them when they have shown
    /// whether the data is theirs.
    pub async fn adopt(
        &mut self,
        attempt: &mut Attempt,
        (backup, code): (&[u8; BACKUP], &RecoveryCode),
        new: &mut NewCode,
        random: &mut impl Random,
        now: u64,
        keys: &mut Keys,
    ) -> Result<[u8; SHEET], Error> {
        let wrapped = Self::wrapped(backup)?;
        let mut master = Secret::new();
        self.check(attempt, now, &mut master).await?;
        Self::open_recovery(wrapped, code, &mut master)?;
        keys.fill(&master, now)?;
        Ok(Self::new_sheet(self.sheet.generation, new, &master, Some(*wrapped), random)?.encode())
    }

    /// Makes this the sheet of the partition, whatever is there. If it is cut,
    /// do it again before anybody calls [`Lock::mount`]; done twice, it leaves
    /// the same. What the old lock has sealed is unreadable from then on.
    pub async fn place(flash: &mut F, sheet: &[u8; SHEET]) -> Result<(), Error> {
        if flash.capacity() < PARTITION as usize {
            return Err(Error::NoSpace);
        }
        if Sheet::decode(sheet).is_none() {
            return Err(Error::Malformed);
        }
        for at in [0, SECTOR] {
            let mut back = [0; SHEET];
            flash.read(at, &mut back).await.map_err(flash_error)?;
            if back != *sheet {
                flash.erase(at, at + SECTOR).await.map_err(flash_error)?;
                flash.write(at, sheet).await.map_err(flash_error)?;
                flash.read(at, &mut back).await.map_err(flash_error)?;
            }
            if back != *sheet {
                return Err(Error::Flash(NorFlashErrorKind::Other));
            }
        }
        Tries::create(flash, TRIES, 0).await.map(|_| ())
    }

    /// Erase the master key. Everything sealed is unreadable from then on,
    /// except where a backup, an export or a copy of this flash exists.
    pub async fn destroy(mut self) -> Result<F, Error> {
        // The first copy first: cut in between, the lock is still whole and the owner sees that.
        self.flash.erase(0, 2 * SECTOR).await.map_err(flash_error)?;
        self.sheet.by_code.zeroize();
        Ok(self.flash)
    }

    /// Give the flash back.
    pub fn release(self) -> F {
        self.flash
    }
}

#[cfg(test)]
#[path = "lock_tests.rs"]
mod tests;
