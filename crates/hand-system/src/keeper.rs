//! The lock and the vault, on `hand-vault`.
//!
//! There is one master key behind one code. Whoever types it at the lock
//! screen, for the vault or for a private note opens all of them; the vault
//! and the notes close together again, after the time in the settings or with
//! the screen. That is what `hand-vault`'s THREATS.md counts with: whoever
//! has the unlocked device has everything.
//!
//! Comparing a code needs 2 MB for a second or two and is no work for a
//! screen: a method only takes it down, [`Keeper::waits`] says so, and
//! [`Joined::check_code`](crate::Joined::check_code) does it once the picture
//! with "One moment…" is out.
//!
//! The sealed entries are records of the organiser's store, which neither
//! needs their key nor knows what they are.

use crate::finish;
use crate::organiser::Organiser;
use core::cell::RefCell;
use core::fmt::{self, Write as _};
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services::{
    Check, Code, ERASE_AFTER, LONGEST_CODE, Lock as What, LockStyle, NotKept, Piece, Recipe, Secret, SecretKind, Tries,
};
use hand_otp::Kind as OtpKind;
use hand_ssh::key::PrivateKey;
use hand_ui::{Str, TextBuf};
use hand_vault::entry::{Entry, Field, Head, HeadBuffer, Kind, List, MAX_ENTRY, MAX_SEALED, Role, Row, open_head};
use hand_vault::export::{self, Export, Import};
use hand_vault::generate;
use hand_vault::kdf::Cost;
use hand_vault::keys::{Keys, Purpose, Sealer, State};
use hand_vault::lock::{Attempt, BACKUP, Draft as Unproven, Lock, NewCode, RecoveryCode, SHEET, Style};
use hand_vault::stamp::Stamp;
use hand_vault::{Block, Error, NoRandom};
use zeroize::Zeroizing;

/// Entries that the list has room for.
pub const ENTRIES: usize = 500;
/// Bytes of flash for the lock.
pub const LOCK: usize = hand_vault::lock::PARTITION as usize;
/// The longest note that can be edited here; longer ones are kept and shown.
const NOTES: usize = 4096;
/// Codes on the screen at once.
const CODES: usize = 8;

/// What the vault works in, 144 KB. For PSRAM. Where entries are open for a
/// moment is the organiser's: [`Organiser::rewrite_sealed`].
pub struct Safe {
    rows: [Row; ENTRIES],
    desk: Desk,
}

struct Desk {
    draft: Draft,
    before: Before,
}

/// The entry as it was when its form was opened, still sealed: a lock or an
/// alarm stores what is typed, and Cancel after that has to undo it.
struct Before {
    /// 0 if there is none.
    id: u32,
    /// 0 if the entry was not there.
    len: usize,
    sealed: [u8; MAX_SEALED],
}

impl Safe {
    #[allow(clippy::new_without_default, reason = "far too large to build on a stack")]
    #[must_use]
    pub const fn new() -> Self {
        let before = Before { id: 0, len: 0, sealed: [0; MAX_SEALED] };
        let desk = Desk { draft: Draft::NEW, before };
        Self { rows: [const { Row::EMPTY }; ENTRIES], desk }
    }
}

/// The texts of the entry that is being edited.
struct Draft {
    id: u32,
    kind: Kind,
    title: Str<96>,
    user: Str<88>,
    password: Str<128>,
    address: Str<256>,
    otp: Str<256>,
    notes: Str<NOTES>,
    /// The notes are longer than that and stay as they are.
    long: bool,
    /// Nothing of this form was stored yet.
    fresh: bool,
}

impl Draft {
    const NEW: Self = Self {
        id: 0,
        kind: Kind::LOGIN,
        title: Str::new(),
        user: Str::new(),
        password: Str::new(),
        address: Str::new(),
        otp: Str::new(),
        notes: Str::new(),
        long: false,
        fresh: true,
    };

    fn wipe(&mut self) {
        self.title.wipe();
        self.user.wipe();
        self.password.wipe();
        self.address.wipe();
        self.otp.wipe();
        self.notes.wipe();
        self.long = false;
    }
}

/// So long the present code need not be typed again to change the lock.
const HOLD_MS: u64 = 60_000;

/// Something typed; wiped when it goes.
struct Typed(Str<LONGEST_CODE>);

impl From<&str> for Typed {
    fn from(s: &str) -> Self {
        Self(s.into())
    }
}

impl Drop for Typed {
    fn drop(&mut self) {
        self.0.wipe();
    }
}

/// What waits for its second of work.
enum Job {
    Unlock {
        what: What,
        code: Typed,
    },
    Change {
        old: Typed,
        style: Style,
        new: Typed,
        recovery: bool,
    },
    Recovery {
        code: Typed,
    },
    Recover {
        written: Typed,
        style: Style,
        new: Typed,
    },
    /// The present code, the recovery code of a backup, and what that one
    /// opens; `of` is its place in the list.
    Adopt {
        code: Typed,
        written: Typed,
        backup: [u8; BACKUP],
        of: usize,
    },
    /// The password of the [`Paper`], which has nothing to do with the lock.
    File(Typed),
}

/// A file with the whole vault, under a password of its own.
enum Paper {
    Out(Export),
    In(Import),
}

/// What became of an entry in such a file.
pub(crate) enum Took {
    /// It is the last piece: no more follow.
    End,
    /// It is here already, just the same.
    Same,
    /// It was not here. So many bytes of flash, if it was not stored yet.
    New(usize),
}

/// How a backup of another lock can be opened here.
pub(crate) struct Adopted {
    pub of: usize,
    pub sheet: [u8; SHEET],
    pub stamp: Stamp,
}

/// The generator, as `hand-vault` wants to see it.
#[derive(Clone, Copy)]
pub(crate) struct Dice(pub(crate) fn(&mut [u8]));

impl hand_vault::Random for Dice {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), NoRandom> {
        (self.0)(out);
        Ok(())
    }
}

/// A code that was worked out, and until when it is shown.
#[derive(Clone, Copy, Default)]
struct Known {
    id: u32,
    until: u64,
    period: u8,
    digits: Str<12>,
}

/// See the [module's](self) description.
pub struct Keeper<'m, F> {
    lock: Lock<F>,
    keys: Keys,
    list: List<'m>,
    desk: &'m mut Desk,
    codes: RefCell<[Known; CODES]>,
    cost: Cost,
    random: Dice,
    job: Option<Job>,
    check: Check,
    recovery: Str<34>,
    /// It waits until the owner has that code on paper.
    unproven: Option<Unproven>,
    adopted: Option<Adopted>,
    paper: Option<Paper>,
    /// The key of it is there.
    paper_open: bool,
    /// The present code, typed before the pages of the lock, and since when.
    held: Option<(Typed, u64)>,
    /// The device was unlocked.
    device: bool,
    /// See [`Keeper::take_unwiped`].
    unwiped: bool,
    /// Milliseconds since the start, and seconds since 1970.
    ms: u64,
    unix: u64,
    /// When the next try is taken, ms.
    until: u64,
}

fn style_of(s: LockStyle) -> Style {
    match s {
        LockStyle::Off => Style::Off,
        LockStyle::Pin => Style::Pin,
        LockStyle::Phrase => Style::Passphrase,
    }
}

fn kind_of(k: SecretKind) -> Kind {
    match k {
        SecretKind::Code => Kind::CODE,
        SecretKind::Login => Kind::LOGIN,
        SecretKind::Key => Kind::SSH_KEY,
        SecretKind::Note => Kind::NOTE,
        SecretKind::Card => Kind::CARD,
    }
}

fn shown_kind(k: Kind) -> SecretKind {
    match k {
        Kind::CODE => SecretKind::Code,
        Kind::SSH_KEY => SecretKind::Key,
        Kind::NOTE => SecretKind::Note,
        Kind::CARD => SecretKind::Card,
        _ => SecretKind::Login,
    }
}

fn role_of(p: Piece) -> Option<Role> {
    match p {
        Piece::User => Some(Role::USER),
        Piece::Password => Some(Role::PASSWORD),
        Piece::Address => Some(Role::URL),
        Piece::Notes => Some(Role::NOTES),
        Piece::PublicKey => Some(Role::SSH_PUBLIC),
        // Its secret has no business on a screen.
        Piece::Title | Piece::Otp => None,
    }
}

/// What was typed for a one-time code and is none. The import makes the same
/// field of it.
const BAD_OTP: &str = "totp";

fn is_bad_otp(f: &Field) -> bool {
    f.role == Role::CUSTOM && f.label == BAD_OTP
}

fn bad_otp<'a>(e: &'a Entry) -> Option<&'a str> {
    e.fields().find(is_bad_otp).and_then(|f| f.text())
}

impl<'m, F: NorFlash> Keeper<'m, F> {
    /// Finds the lock; an erased partition gets one that is not locked, so
    /// that sealed things can be made before there is a PIN. `cost` is
    /// [`Cost::UNLOCK`], or less in tests.
    ///
    /// # Errors
    /// [`Error::Damaged`] if the lock cannot be read any more, and with it
    /// nothing that is sealed: the owner must decide what then. The flash is
    /// not touched.
    pub fn mount(
        flash: F,
        safe: &'m mut Safe,
        random: fn(&mut [u8]),
        cost: Cost,
        organiser: &mut Organiser<'_, F>,
    ) -> Result<Self, Error>
    where
        F: Clone,
    {
        let (mut keys, mut dice) = (Keys::new(), Dice(random));
        let lock = match finish(Lock::mount(flash.clone(), 0)) {
            Err(Error::NotSetUp) => {
                let mut code = NewCode::new(Style::Off, cost, &mut dice)?;
                finish(Lock::create(flash, &mut code, &mut dice, 0, &mut keys))?
            }
            l => l?,
        };
        let mut me = Self {
            lock,
            keys,
            list: List::new(&mut safe.rows),
            desk: &mut safe.desk,
            codes: RefCell::default(),
            cost,
            random: dice,
            job: None,
            check: Check::None,
            recovery: Str::new(),
            unproven: None,
            adopted: None,
            paper: None,
            paper_open: false,
            held: None,
            device: false,
            unwiped: false,
            ms: 0,
            unix: 0,
            until: 0,
        };
        me.wait_on();
        if me.lock.style() == Style::Off {
            let mut free = finish(me.lock.begin(0))?;
            finish(me.lock.unlock(&mut free, 0, &mut me.keys))?;
            me.opened(organiser);
        }
        Ok(me)
    }

    pub fn set_time(&mut self, utc: i64, ms: u64) {
        (self.unix, self.ms) = (u64::try_from(utc).unwrap_or(0), ms);
        if self.held.as_ref().is_some_and(|h| ms.saturating_sub(h.1) >= HOLD_MS) {
            self.held = None;
        }
    }

    /// Whether [`Joined::check_code`](crate::Joined::check_code) has to be
    /// called.
    #[must_use]
    pub fn waits(&self) -> bool {
        self.job.is_some()
    }

    /// The key of the messages: there from the first unlocking on, also while
    /// the device is locked.
    pub(crate) fn messages_key(&self) -> Option<&[u8; 32]> {
        self.keys.messages().ok()
    }

    /// By which the device knows its own backups, as [`Keeper::messages_key`].
    pub(crate) fn stamp(&self) -> Option<Stamp> {
        Stamp::of(&self.keys).ok()
    }

    /// For the head of a backup.
    pub(crate) fn for_backup(&self) -> Option<[u8; BACKUP]> {
        self.lock.backup()
    }

    pub(crate) fn adopt(&mut self, of: usize, backup: [u8; BACKUP], code: &str, written: &str) {
        self.start(Job::Adopt { code: code.into(), written: written.into(), backup, of });
    }

    pub(crate) fn take_adopted(&mut self) -> Option<Adopted> {
        self.adopted.take()
    }

    /// What seals the passwords of Wi-Fi, as [`Keeper::messages_key`], and
    /// random numbers for it.
    pub(crate) fn wifi(&self) -> (Option<Sealer<'_>>, Dice) {
        (self.keys.sealer(Purpose::Wifi).ok(), self.random)
    }

    /// Blocks of memory, a kilobyte each, that it needs.
    #[must_use]
    pub fn blocks(&self) -> usize {
        self.cost.kib.max(self.lock.cost().kib) as usize
    }

    /// The same for one job. The way in with the recovery code does not depend
    /// on what the present code takes.
    fn needs(&self, job: &Job) -> usize {
        let present = if self.lock.style() == Style::Off { 0 } else { self.lock.cost().kib };
        let new = |style: Style| if style == Style::Off { 0 } else { self.cost.kib };
        let kib = match job {
            Job::Unlock { .. } | Job::Recovery { .. } => present,
            Job::Change { style, .. } => present.max(new(*style)),
            Job::Recover { style, .. } => new(*style),
            Job::Adopt { .. } => present.max(new(self.lock.style())),
            Job::File(_) => match &self.paper {
                Some(Paper::In(i)) => i.cost().kib,
                _ => self.cost.kib,
            },
        };
        kib as usize
    }

    /// Does what waits. True if there were too many wrong tries: then what is
    /// locked goes, if the owner wishes that.
    pub(crate) fn work(&mut self, organiser: &mut Organiser<'_, F>, memory: &mut [Block]) -> bool {
        let Some(job) = self.job.take() else { return false };
        if let Job::File(password) = job {
            // It opens nothing of the device, so nobody counts the tries.
            self.paper_open = match &mut self.paper {
                Some(Paper::Out(x)) => x.derive(password.0.as_bytes(), memory),
                Some(Paper::In(i)) => i.derive(password.0.as_bytes(), memory),
                None => Err(Error::Locked),
            }
            .is_ok();
            self.unwiped = true;
            return false;
        }
        if memory.len() < self.needs(&job) {
            // Before anything is counted: tries that nobody could get right
            // would make the owner wait, and in the end erase what is locked.
            self.check = Check::NoRoom;
            return false;
        }
        let done = self.try_to(job, memory);
        self.wait_on();
        self.check = match done {
            Ok(()) => Check::Right,
            Err(Error::Wrong(_) | Error::Wait(_) | Error::Malformed | Error::Length) => Check::Wrong,
            Err(_) => Check::Failed,
        };
        if done.is_ok() {
            self.opened(organiser);
        }
        done.is_err() && self.is_spent()
    }

    /// The entries are not there any more.
    pub(crate) fn forget_before(&mut self) {
        self.desk.before.id = 0;
    }

    fn try_to(&mut self, job: Job, memory: &mut [Block]) -> Result<(), Error> {
        let (lock, dice, now) = (&mut self.lock, &mut self.random, self.ms);
        match job {
            Job::Unlock { what, code } => {
                let mut a = finish(lock.begin(now))?;
                a.derive(code.0.as_bytes(), &[], memory)?;
                finish(lock.unlock(&mut a, now, &mut self.keys))?;
                self.device |= what == What::Device;
            }
            Job::Change { old, style, new, recovery } => {
                let mut a = finish(lock.begin(now))?;
                a.derive(old.0.as_bytes(), &[], memory)?;
                let mut code = NewCode::new(style, self.cost, dice)?;
                code.derive(new.0.as_bytes(), &[], memory)?;
                if recovery {
                    return self.draft(a, Some(code));
                }
                finish(lock.change(&mut a, &mut code, dice, now))?;
                // Whoever sets it holds the open device.
                self.device = true;
            }
            Job::Recovery { code } => {
                let mut a = finish(lock.begin(now))?;
                a.derive(code.0.as_bytes(), &[], memory)?;
                self.draft(a, None)?;
            }
            Job::Recover { written, style, new } => {
                let mut r = RecoveryCode::new();
                r.read(&written.0)?;
                let mut code = NewCode::new(style, self.cost, dice)?;
                code.derive(new.0.as_bytes(), &[], memory)?;
                finish(lock.recover(&r, &mut code, dice, now, &mut self.keys))?;
                self.device = true;
            }
            Job::Adopt { code, written, backup, of } => {
                let mut r = RecoveryCode::new();
                r.read(&written.0)?;
                let mut a = finish(lock.begin(now))?;
                a.derive(code.0.as_bytes(), &[], memory)?;
                let mut new = NewCode::new(lock.style(), self.cost, dice)?;
                new.derive(code.0.as_bytes(), &[], memory)?;
                // Only for a moment: whose backup it is.
                let mut theirs = Keys::new();
                let sheet = finish(lock.adopt(&mut a, (&backup, &r), &mut new, dice, now, &mut theirs))?;
                self.adopted = Some(Adopted { of, sheet, stamp: Stamp::of(&theirs)? });
                theirs.forget();
            }
            // Before this.
            Job::File(_) => {}
        }
        Ok(())
    }

    fn draft(&mut self, mut a: Attempt, mut new: Option<NewCode>) -> Result<(), Error> {
        let mut r = RecoveryCode::new();
        let draft = finish(self.lock.draft(&mut a, new.as_mut(), &mut r, &mut self.random, self.ms))?;
        self.unproven = Some(draft);
        let mut letters = Zeroizing::new([0; 34]);
        self.recovery = r.write(&mut letters).into();
        Ok(())
    }

    /// The same when the store is another one than before, if this lock asks
    /// for no code.
    pub(crate) fn open_again(&mut self, organiser: &mut Organiser<'_, F>) {
        if self.keys.state() == State::Open {
            self.opened(organiser);
        }
    }

    /// Reads the list and opens the private notes, if there is a key now.
    fn opened(&mut self, organiser: &mut Organiser<'_, F>) {
        let Ok(key) = self.keys.records() else { return };
        // Wrong only for a store that another lock has closed.
        _ = organiser.unlock(key);
        let (keys, list) = (&self.keys, &mut self.list);
        organiser.each_sealed(|id, start| {
            let mut buf = HeadBuffer::new();
            if let Ok(head) = open_head(keys, start, &mut buf) {
                _ = list.put(id, &head);
            }
        });
        list.sort();
    }

    fn wait_on(&mut self) {
        self.until = self.ms + self.lock.wait(self.ms);
    }

    fn start(&mut self, job: Job) {
        // While there is a wait no try is taken, and none is counted. The
        // recovery code has none.
        if self.until > self.ms && !matches!(job, Job::Recover { .. }) {
            self.check = Check::Wrong;
        } else {
            (self.job, self.check) = (Some(job), Check::Busy);
        }
    }

    #[must_use]
    pub fn is_open(&self, what: What) -> bool {
        match what {
            What::Device => self.device || self.lock.style() == Style::Off,
            What::Vault | What::Notes => self.keys.state() == State::Open,
        }
    }

    pub(crate) fn close(&mut self, what: What) {
        // A code that was typed before opens nothing after it.
        self.job = None;
        self.held = None;
        self.check = Check::None;
        if self.lock.style() == Style::Off {
            return;
        }
        if what == What::Device {
            self.device = false;
            return;
        }
        self.lock_keys();
    }

    fn lock_keys(&mut self) {
        self.keys.lock();
        self.end_paper();
        self.unwiped = true;
        while let Some(id) = self.list.rows().last().map(|r| r.id) {
            self.list.remove(id);
        }
        self.codes.borrow_mut().iter_mut().for_each(|k| k.digits.wipe());
        self.codes.take();
        self.forget_recovery();
        let desk = &mut *self.desk;
        // The name of a key that is not made yet is no secret, and no entry
        // holds it.
        if desk.draft.id != 0 || desk.draft.kind != Kind::SSH_KEY {
            desk.draft.wipe();
        }
    }

    /// Whether secrets were closed since the last call: copies of them may
    /// still lie on the stack.
    pub(crate) fn take_unwiped(&mut self) -> bool {
        core::mem::take(&mut self.unwiped)
    }

    /// Wipes every key, also that of the messages. Only a restart brings them
    /// back.
    pub(crate) fn forget(&mut self) {
        (self.job, self.held, self.check, self.device) = (None, None, Check::None, false);
        self.lock_keys();
        self.keys.forget();
    }

    /// Whether there were as many wrong tries as may erase what is locked.
    pub(crate) fn is_spent(&self) -> bool {
        self.lock.failures() >= ERASE_AFTER
    }

    #[must_use]
    pub fn lock_style(&self) -> LockStyle {
        match self.lock.style() {
            Style::Off => LockStyle::Off,
            Style::Pin => LockStyle::Pin,
            Style::Passphrase => LockStyle::Phrase,
        }
    }

    pub(crate) fn try_code(&mut self, what: What, code: &str) {
        self.start(Job::Unlock { what, code: code.into() });
    }

    pub(crate) fn check(&self) -> Check {
        self.check
    }

    pub(crate) fn end_check(&mut self) {
        if self.job.is_none() {
            self.check = Check::None;
        }
    }

    #[must_use]
    pub fn tries(&self) -> Tries {
        let wait = self.until.saturating_sub(self.ms).div_ceil(1000);
        Tries { wrong: self.lock.failures(), wait: wait as u32 }
    }

    pub(crate) fn set_code(&mut self, old: &str, style: LockStyle, new: &str, recovery: bool) {
        // The held one is used once, and compared like any other.
        let held = self.held.take().filter(|_| old.is_empty());
        let old = held.map_or_else(|| old.into(), |h| h.0);
        self.start(Job::Change { old, style: style_of(style), new: new.into(), recovery });
    }

    pub(crate) fn hold_code(&mut self, code: &str) {
        self.held = Some((code.into(), self.ms));
    }

    pub(crate) fn holds_code(&self) -> bool {
        self.held.is_some()
    }

    pub(crate) fn has_recovery(&self) -> bool {
        self.lock.has_recovery()
    }

    pub(crate) fn make_recovery(&mut self, code: &str) {
        self.start(Job::Recovery { code: code.into() });
    }

    pub(crate) fn recovery(&self) -> Str<34> {
        self.recovery
    }

    pub(crate) fn confirm_recovery(&mut self) -> bool {
        let Some(draft) = &self.unproven else { return false };
        // Whoever sets it holds the open device.
        let device = self.device || self.is_open(What::Device);
        if finish(self.lock.settle(draft)).is_err() {
            return false;
        }
        self.device = device;
        self.forget_recovery();
        true
    }

    pub(crate) fn forget_recovery(&mut self) {
        self.recovery.wipe();
        self.unproven = None;
    }

    pub(crate) fn recover(&mut self, written: &str, style: LockStyle, new: &str) {
        self.start(Job::Recover { written: written.into(), style: style_of(style), new: new.into() });
    }

    // -- entries --------------------------------------------------------------

    fn rows(&self, tab: usize) -> impl Iterator<Item = &Row> {
        self.list.rows().iter().filter(move |r| shown_kind(r.kind).tab() == tab)
    }

    pub(crate) fn secrets(&self, tab: usize) -> usize {
        self.rows(tab).count()
    }

    pub(crate) fn secret(&self, tab: usize, i: usize) -> Option<Secret> {
        self.rows(tab).nth(i).map(shown)
    }

    pub(crate) fn secret_by_id(&self, id: u32) -> Option<Secret> {
        self.list.rows().iter().find(|r| r.id == id).map(shown)
    }

    /// Opens an entry for `f`. It is wiped afterwards.
    fn read<T>(&self, organiser: &Organiser<'_, F>, id: u32, f: impl FnOnce(&Entry<'_>) -> T) -> Option<T> {
        organiser.open_sealed(id, |record, room| Entry::open(&self.keys, record, room).ok().map(|e| f(&e)))?
    }

    pub(crate) fn code(&self, organiser: &Organiser<'_, F>, id: u32) -> Option<Code> {
        let mut codes = self.codes.borrow_mut();
        // The clock may have been set back since.
        let now = |k: &Known| (k.until.saturating_sub(k.period.into())..k.until).contains(&self.unix);
        let known = codes.iter().find(|k| k.id == id && now(k));
        let k = match known {
            Some(k) => *k,
            None => {
                let (code, kind) = self.read(organiser, id, |e| e.code(self.unix))??;
                // One that counts is made anew only when it is asked for.
                let OtpKind::Totp { period } = kind else { return None };
                let period = u64::from(period.max(1));
                let mut digits: Str<12> = Str::new();
                let (all, half) = (code.as_str(), code.as_str().len().div_ceil(2));
                _ = write!(digits, "{} {}", all.get(..half).unwrap_or(all), all.get(half..).unwrap_or(""));
                let until = (self.unix / period + 1) * period;
                let k = Known { id, until, period: period.min(255) as u8, digits };
                codes.rotate_right(1);
                codes[0] = k;
                k
            }
        };
        Some(Code { digits: k.digits, left: (k.until - self.unix).min(255) as u8, period: k.period })
    }

    pub(crate) fn reveal(&self, organiser: &Organiser<'_, F>, id: u32, what: Piece, out: &mut dyn fmt::Write) {
        let done = self.read(organiser, id, |e| {
            let head = e.head().ok();
            let of_head = match what {
                Piece::Title => head.map(|h| h.title),
                Piece::User => head.map(|h| h.subtitle),
                _ => None,
            };
            let field = match what {
                Piece::Otp => bad_otp(e),
                _ => role_of(what).and_then(|r| e.find(r)).and_then(|f| f.text()),
            };
            field.or(of_head).map_or(Ok(()), |s| out.write_str(s))
        });
        _ = done;
    }

    /// The secret half of an SSH key.
    pub fn key_seed(&self, organiser: &Organiser<'_, F>, id: u32) -> Option<Zeroizing<[u8; 32]>> {
        self.read(organiser, id, |e| e.find(Role::SSH_PRIVATE)?.value.try_into().ok().map(Zeroizing::new))?
    }

    pub(crate) fn edit_secret(&mut self, organiser: &Organiser<'_, F>, id: u32, kind: SecretKind, again: bool) {
        let draft = &mut self.desk.draft;
        if again && id == 0 && draft.id == 0 && draft.kind == kind_of(kind) {
            return;
        }
        draft.wipe();
        draft.fresh = !again || id == 0;
        (draft.id, draft.kind) = (0, kind_of(kind));
        let keys = &self.keys;
        organiser.open_sealed(id, |record, room| {
            let Ok(e) = Entry::open(keys, record, room) else { return };
            let Ok(head) = e.head() else { return };
            (draft.id, draft.kind) = (id, head.kind);
            draft.title = head.title.into();
            let text = |r| e.find(r).and_then(|f| f.text()).unwrap_or("");
            let user = text(Role::USER);
            draft.user = if user.is_empty() { head.subtitle.into() } else { user.into() };
            draft.password = text(Role::PASSWORD).into();
            draft.address = text(Role::URL).into();
            draft.otp = bad_otp(&e).unwrap_or("").into();
            let notes = text(Role::NOTES);
            draft.long = notes.len() > NOTES;
            if !draft.long {
                draft.notes = notes.into();
            }
        });
    }

    pub(crate) fn secret_draft(&mut self, what: Piece) -> Option<&mut dyn TextBuf> {
        let d = &mut self.desk.draft;
        Some(match what {
            Piece::Title => &mut d.title,
            Piece::User => &mut d.user,
            Piece::Password => &mut d.password,
            Piece::Address => &mut d.address,
            Piece::Otp => &mut d.otp,
            Piece::Notes if !d.long => &mut d.notes,
            Piece::Notes | Piece::PublicKey => return None,
        })
    }

    /// Nothing of the form stays: the entry is as it was before, or gone if it
    /// was new.
    pub(crate) fn drop_draft(&mut self, organiser: &mut Organiser<'_, F>) {
        let Desk { draft, before } = &mut *self.desk;
        let id = core::mem::take(&mut draft.id);
        let stored = !core::mem::replace(&mut draft.fresh, true);
        draft.wipe();
        if !stored || id == 0 || before.id != id || self.keys.state() != State::Open {
            return;
        }
        before.id = 0;
        if before.len == 0 {
            organiser.trash_sealed(id);
            self.list.remove(id);
            return;
        }
        let was = &before.sealed[..before.len];
        _ = organiser
            .put_sealed(id, |out| out.get_mut(..was.len()).map(|to| to.copy_from_slice(was)).map(|()| was.len()));
        self.codes.get_mut().iter_mut().for_each(|k| k.digits.wipe());
        *self.codes.get_mut() = Default::default();
        self.show_again(organiser, id);
    }

    /// With `as_it_is` also a text that is no secret of a code, for the owner
    /// to put it right later.
    pub(crate) fn keep_draft(&mut self, organiser: &mut Organiser<'_, F>, as_it_is: bool) -> Result<u32, NotKept> {
        if self.keys.state() != State::Open {
            return Err(NotKept::Failed);
        }
        let Desk { draft: d, before } = &mut *self.desk;
        let (keys, dice, was_at) = (&self.keys, &mut self.random, d.id);
        let id = organiser.rewrite_sealed(was_at, |r| {
            // The address in a QR code brings its own names.
            let mut good = false;
            if !d.otp.is_empty() {
                if let Ok(head) = Entry::from_otp(r.new, &d.otp).as_ref().map_err(|e| *e).and_then(Entry::head) {
                    good = true;
                    if d.title.trim().is_empty() {
                        d.title = head.title.into();
                    }
                    if d.user.is_empty() {
                        d.user = head.subtitle.into();
                    }
                } else if !as_it_is {
                    return Err(NotKept::BadOtp);
                }
            }
            if d.title.trim().is_empty() {
                return Err(NotKept::NoTitle);
            }
            let head = Head::new(d.kind, d.title.trim(), &d.user);
            let mut e = Entry::new(r.new, &head).map_err(|_| NotKept::Failed)?;
            let mut fill = || {
                let mut texts = [
                    (Role::USER, d.user.as_str()),
                    (Role::PASSWORD, &d.password),
                    (Role::URL, &d.address),
                    (Role::NOTES, &d.notes),
                ];
                if d.kind == Kind::SSH_KEY {
                    // Only its name can be changed; the second line is no user.
                    texts[0].1 = "";
                }
                for (role, value) in texts.into_iter().filter(|t| !t.1.is_empty()) {
                    e.push(&Field::new(role, value))?;
                }
                if good {
                    e.push_otp(&d.otp)?;
                } else if !d.otp.is_empty() {
                    e.push(&Field::custom(BAD_OTP, &d.otp, true))?;
                }
                // Whatever else is in it stays, also what this version does not
                // know.
                if was_at != 0 {
                    let old = Entry::open(keys, r.was.ok_or(Error::NoSpace)?, r.old)?;
                    let favourite = old.head()?.favourite;
                    for f in old.fields() {
                        let replaced = match f.role {
                            Role::USER | Role::PASSWORD | Role::URL => true,
                            Role::NOTES => !d.long,
                            Role::OTP => good,
                            // It was in the form.
                            _ => is_bad_otp(&f),
                        };
                        if !replaced {
                            e.push(&f)?;
                        }
                    }
                    e.set_head(&Head { favourite, ..head })?;
                }
                Ok::<_, Error>(())
            };
            fill().map_err(|_| NotKept::Failed)?;
            if d.fresh || before.id != was_at {
                let was = r.was.unwrap_or(&[]);
                before.sealed.get_mut(..was.len()).ok_or(NotKept::Failed)?.copy_from_slice(was);
                before.len = was.len();
            }
            e.seal(keys, r.out, dice).map(<[u8]>::len).map_err(|_| NotKept::Failed)
        })?;
        let id = id.ok_or(NotKept::Failed)?;
        before.id = id;
        d.wipe();
        (d.id, *self.codes.get_mut()) = (0, Default::default());
        self.show_again(organiser, id);
        Ok(id)
    }

    pub(crate) fn trash_secret(&mut self, organiser: &mut Organiser<'_, F>, id: u32) {
        if self.secret_by_id(id).is_some() {
            organiser.trash_sealed(id);
            self.list.remove(id);
        }
    }

    pub(crate) fn restore_secret(&mut self, organiser: &mut Organiser<'_, F>, id: u32) {
        organiser.restore_sealed(id);
        self.show_again(organiser, id);
    }

    /// Reads the row of an entry that changed.
    fn show_again(&mut self, organiser: &Organiser<'_, F>, id: u32) {
        let (keys, list) = (&self.keys, &mut self.list);
        organiser.sealed(id, |record| {
            let mut buf = HeadBuffer::new();
            if let Ok(head) = open_head(keys, record, &mut buf) {
                _ = list.put(id, &head);
            }
        });
        list.sort();
    }

    // -- a file with all of it ------------------------------------------------

    /// The next [`Joined::check_code`](crate::Joined::check_code) makes the key
    /// of a new file, or with `header` that of one that is there.
    ///
    /// # Errors
    /// [`Error::Malformed`] if it is no such file, [`Error::Memory`] if it wants
    /// more than the device has.
    pub(crate) fn begin_paper(&mut self, header: Option<&[u8; export::HEADER]>, password: &str) -> Result<(), Error> {
        self.end_paper();
        self.paper = Some(match header {
            // As much memory as for the lock, and three times the passes:
            // that is `Cost::EXPORT` but for tests.
            None => {
                let cost = Cost { passes: self.cost.passes * 3, ..self.cost };
                Paper::Out(Export::new(cost, &mut self.random)?)
            }
            Some(h) => Paper::In(Self::can_read(h)?),
        });
        self.job = Some(Job::File(password.into()));
        Ok(())
    }

    /// # Errors
    /// As [`Keeper::begin_paper`].
    pub(crate) fn can_read(header: &[u8; export::HEADER]) -> Result<Import, Error> {
        let i = Import::new(header)?;
        if i.cost().kib > Cost::UNLOCK.kib { Err(Error::Memory) } else { Ok(i) }
    }

    /// The key is there.
    pub(crate) fn has_paper(&self) -> bool {
        self.paper.is_some() && self.paper_open
    }

    /// Forgets the key.
    pub(crate) fn end_paper(&mut self) {
        if matches!(self.job, Some(Job::File(_))) {
            self.job = None;
        }
        self.unwiped |= self.paper_open;
        (self.paper, self.paper_open) = (None, false);
    }

    /// Entries of the vault.
    pub(crate) fn entries(&self) -> usize {
        self.list.rows().len()
    }

    /// Piece `i` of the file into `out`: first the header, then the entries,
    /// then the end. Its length; `None` after the end.
    ///
    /// # Errors
    /// If there is no key, or an entry cannot be read: a file that lacks one
    /// would be believed.
    pub(crate) fn write_paper(
        &mut self,
        organiser: &Organiser<'_, F>,
        i: usize,
        out: &mut [u8],
    ) -> Result<Option<usize>, Error> {
        let Some(Paper::Out(x)) = self.paper.as_mut().filter(|_| self.paper_open) else { return Err(Error::Locked) };
        let (rows, keys, dice) = (self.list.rows(), &self.keys, &mut self.random);
        if i == 0 {
            let to = out.get_mut(..export::HEADER).ok_or(Error::NoSpace)?;
            to.copy_from_slice(x.header());
            return Ok(Some(export::HEADER));
        }
        if let Some(row) = rows.get(i - 1) {
            let seal = |record: &[u8], room: &mut [u8]| {
                let e = Entry::open(keys, record, room)?;
                x.entry(&e, out, dice).map(<[u8]>::len)
            };
            return organiser.open_sealed(row.id, seal).ok_or(Error::Malformed)?.map(Some);
        }
        if i == rows.len() + 1 { x.finish(out, dice).map(|p| Some(p.len())) } else { Ok(None) }
    }

    /// From its first entry on again.
    pub(crate) fn rewind_paper(&mut self) {
        if let Some(Paper::In(i)) = &mut self.paper {
            i.again();
        }
    }

    /// Nothing of the file was opened yet.
    pub(crate) fn is_paper_new(&self) -> bool {
        matches!(&self.paper, Some(Paper::In(i)) if i.is_at_start())
    }

    /// How long the piece is that has these bytes in front of it.
    pub(crate) fn piece_of_paper(&self, front: [u8; 4]) -> Result<usize, Error> {
        let Some(Paper::In(i)) = &self.paper else { return Err(Error::Locked) };
        i.piece(front).map(|p| p.size())
    }

    /// Opens the piece that `buf` begins with, and stores it if that is wanted
    /// and it is not here. Entries that are here stay as they are: one of the
    /// same name with something else in it becomes a second one.
    pub(crate) fn read_paper(
        &mut self,
        organiser: &mut Organiser<'_, F>,
        front: [u8; 4],
        buf: &mut [u8],
        store: bool,
    ) -> Result<Took, Error> {
        let Some(Paper::In(i)) = self.paper.as_mut().filter(|_| self.paper_open) else { return Err(Error::Locked) };
        let piece = i.piece(front)?;
        let Some(e) = i.open(piece, buf)? else { return Ok(Took::End) };
        let head = e.head()?;
        let keys = &self.keys;
        let like = |r: &&Row| (r.kind, r.title(), r.subtitle()) == (head.kind, head.title, head.subtitle);
        for id in self.list.rows().iter().filter(like).map(|r| r.id) {
            let same = |record: &[u8], room: &mut [u8]| {
                Entry::open(keys, record, room).is_ok_and(|ours| ours.fields().eq(e.fields()))
            };
            if organiser.open_sealed(id, same) == Some(true) {
                return Ok(Took::Same);
            }
        }
        if !store {
            return Ok(Took::New(piece.size() + MAX_SEALED - MAX_ENTRY));
        }
        if self.list.rows().len() >= ENTRIES {
            return Err(Error::NoSpace);
        }
        let dice = &mut self.random;
        let id = organiser.rewrite_sealed(0, |r| {
            let mut new = Entry::new(r.new, &head)?;
            e.fields().try_for_each(|f| new.push(&f))?;
            new.seal(keys, r.out, dice).map(<[u8]>::len)
        })?;
        self.show_again(organiser, id.ok_or(Error::NoSpace)?);
        Ok(Took::New(0))
    }

    // -- made here ------------------------------------------------------------

    pub(crate) fn make_password(&mut self, r: &Recipe) -> Str<108> {
        if r.words {
            let mut out = hand_vault::secret::Secret::new();
            return generate::passphrase(usize::from(r.length), ' ', &mut out, &mut self.random).unwrap_or("").into();
        }
        let mut out = hand_vault::secret::Secret::new();
        recipe(r).generate(&mut out, &mut self.random).unwrap_or("").into()
    }

    pub(crate) fn make_key(&mut self, organiser: &mut Organiser<'_, F>, name: &str) -> Option<u32> {
        let mut seed = Zeroizing::new([0; 32]);
        (self.random.0)(&mut *seed);
        let key = PrivateKey::from_seed(&seed, name);
        let mut line: Str<256> = Str::new();
        key.write_public(&mut line).ok()?;
        let (keys, dice) = (&self.keys, &mut self.random);
        let id = organiser.rewrite_sealed(0, |r| {
            let mut e = Entry::new(r.new, &Head::new(Kind::SSH_KEY, name, "ED25519"))?;
            e.push(&Field { value: &*seed, ..Field::new(Role::SSH_PRIVATE, "") })?;
            e.push(&Field::new(Role::SSH_PUBLIC, &line))?;
            e.seal(keys, r.out, dice).map(<[u8]>::len)
        });
        let id = id.ok()??;
        self.show_again(organiser, id);
        Some(id)
    }
}

fn shown(r: &Row) -> Secret {
    Secret { id: r.id, kind: shown_kind(r.kind), title: r.title().into(), sub: r.subtitle().into() }
}

fn recipe(r: &Recipe) -> generate::Recipe {
    let Recipe { length, capitals: upper, digits, signs: symbols, .. } = *r;
    generate::Recipe { length, lower: true, upper, digits, symbols, clear: false }
}

/// How hard a password of this kind is to guess, in bits.
pub(crate) fn strength(r: &Recipe) -> u32 {
    if r.words { u32::from(r.length) * 11 } else { recipe(r).bits() }
}
