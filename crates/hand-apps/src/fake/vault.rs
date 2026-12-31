//! The lock and the vault, without any secrecy.

use super::Fake;
use crate::services::*;
use core::fmt;
use hand_ui::{Str, TextBuf, text};

const ENTRIES: usize = 20;
const RECOVERY: &str = "K7QM-2XRB-V4TN-H3WD-9PZC-L6FJ-A5GE";
/// The key "handos".
pub const FIRST_KEY: u32 = 11;

const FIRST: [(SecretKind, &str, &str, &str); 12] = [
    (SecretKind::Code, "Forge", "me@example.org", "408 278"),
    (SecretKind::Code, "Mail", "me@example.org", "775 825"),
    (SecretKind::Code, "Bank", "Card reader", "228 460"),
    (SecretKind::Code, "Attic", "root", "330 510"),
    (SecretKind::Login, "Attic", "root", "not-a-real-password-0"),
    (SecretKind::Login, "Bank", "7741 0098", "not-a-real-password-1"),
    (SecretKind::Login, "Forge", "me@example.org", "not-a-real-password-2"),
    (SecretKind::Login, "Hut booking", "heron", "not-a-real-password-3"),
    (SecretKind::Login, "Mail", "me@example.org", "not-a-real-password-4"),
    (SecretKind::Login, "Wi-Fi at the café", "Harbour Guest", "not-a-real-password-5"),
    (SecretKind::Key, "handos", "ED25519 · used by attic, build", "ssh-ed25519 AAAAexample0"),
    (SecretKind::Key, "old laptop", "RSA 3072 · not used", "ssh-ed25519 AAAAexample1"),
];

/// An entry; its parts in the order of [`Piece`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Entry {
    kind: SecretKind,
    parts: [Str<96>; 7],
}

pub struct Safe {
    pub pin: Str<LONGEST_CODE>,
    pub style: LockStyle,
    pub open: [bool; 3],
    pub tries: Tries,
    pub check: Check,
    /// Until something locks.
    held: Str<LONGEST_CODE>,
    /// The next check stays [`Check::Busy`], as on the device.
    pub slow: bool,
    /// Too many wrong tries have erased the vault.
    pub erased: bool,
    /// The owner has not seen yet that they did.
    pub untold: bool,
    recovery: Str<34>,
    has_recovery: bool,
    /// A code that counts together with its recovery code.
    unproven: Option<(LockStyle, Str<LONGEST_CODE>)>,
    entries: [Option<Entry>; ENTRIES],
    draft: Entry,
    /// The entry that the draft is of; 0 for a new one.
    of: u32,
    trashed: Option<(u32, Entry)>,
}

impl Safe {
    pub fn new() -> Self {
        let mut entries = [None; ENTRIES];
        for (to, (kind, title, user, secret)) in entries.iter_mut().zip(FIRST) {
            let mut e = Entry { kind, ..Entry::default() };
            (e.parts[0], e.parts[1]) = (title.into(), user.into());
            e.parts[if kind == SecretKind::Key { Piece::PublicKey } else { Piece::Password } as usize] = secret.into();
            *to = Some(e);
        }
        Self {
            pin: "270924".into(),
            style: LockStyle::Pin,
            open: [true, false, false],
            tries: Tries::default(),
            check: Check::None,
            held: Str::new(),
            slow: false,
            erased: false,
            untold: false,
            recovery: Str::new(),
            has_recovery: false,
            unproven: None,
            entries,
            draft: Entry::default(),
            of: 0,
            trashed: None,
        }
    }

    fn end(&mut self, right: bool) {
        self.check = match (core::mem::take(&mut self.slow), right) {
            (true, _) => Check::Busy,
            (_, true) => Check::Right,
            (_, false) => Check::Wrong,
        };
    }
}

impl Fake {
    fn entry(&self, id: u32) -> Option<&Entry> {
        let there = self.is_open(Lock::Vault) && !self.vault.erased;
        self.vault.entries.get((id as usize).checked_sub(1)?)?.as_ref().filter(|_| there)
    }
}

impl Vault for Fake {
    fn is_open(&self, l: Lock) -> bool {
        self.vault.open[l as usize] || self.vault.style == LockStyle::Off
    }
    fn close(&mut self, l: Lock) {
        self.vault.open[l as usize] = false;
        self.vault.held.wipe();
    }
    fn lock_style(&self) -> LockStyle {
        self.vault.style
    }
    fn try_code(&mut self, l: Lock, code: &str) {
        let erase = self.pref(Pref::EraseVault) != 0;
        let v = &mut self.vault;
        let right = v.tries.wait == 0 && v.pin == code;
        if right {
            (v.tries, v.open[l as usize]) = (Tries::default(), true);
        } else if v.tries.wait == 0 {
            v.tries.wrong += 1;
            // As in hand-vault: the first three are free.
            v.tries.wait = match v.tries.wrong {
                0..=3 => 0,
                4 => 30,
                5 => 60,
                6 => 5 * 60,
                7 => 15 * 60,
                _ => 60 * 60,
            };
            if erase && v.tries.wrong >= ERASE_AFTER && !v.erased {
                (v.erased, v.untold) = (true, true);
            }
        }
        v.end(right);
    }
    fn check(&self) -> Check {
        self.vault.check
    }
    fn end_check(&mut self) {
        self.vault.check = Check::None;
    }
    fn tries(&self) -> Tries {
        self.vault.tries
    }
    fn erased(&self) -> Option<Erased> {
        let told = Erased { at: Some(self.now()), secrets: ENTRIES as u16, private: 0, paired: false };
        (self.vault.untold && self.vault.tries.wrong < ERASE_AFTER && self.is_open(Lock::Device)).then_some(told)
    }
    fn confirm_erased(&mut self) {
        self.vault.untold = false;
    }
    fn set_code(&mut self, old: &str, style: LockStyle, new: &str, recovery: bool) {
        let v = &mut self.vault;
        let held = core::mem::take(&mut v.held);
        let right = v.style == LockStyle::Off || v.pin == if old.is_empty() { held.as_str() } else { old };
        if right && recovery {
            (v.recovery, v.unproven) = (RECOVERY.into(), Some((style, new.into())));
        } else if right {
            (v.style, v.pin) = (style, new.into());
        }
        self.vault.end(right);
    }
    fn hold_code(&mut self, code: &str) {
        self.vault.held = code.into();
    }
    fn holds_code(&self) -> bool {
        !self.vault.held.is_empty()
    }
    fn has_recovery(&self) -> bool {
        self.vault.has_recovery
    }
    fn make_recovery(&mut self, code: &str) {
        let v = &mut self.vault;
        let right = v.pin == code;
        if right {
            (v.recovery, v.unproven) = (RECOVERY.into(), None);
        }
        v.end(right);
    }
    fn recovery(&self) -> Str<34> {
        self.vault.recovery
    }
    fn forget_recovery(&mut self) {
        self.vault.recovery.wipe();
        self.vault.unproven = None;
    }
    fn confirm_recovery(&mut self) -> bool {
        let v = &mut self.vault;
        if v.recovery.is_empty() {
            return false;
        }
        if let Some(code) = v.unproven.take() {
            // Whoever sets the first one holds the open device.
            v.open[Lock::Device as usize] |= v.style == LockStyle::Off;
            (v.style, v.pin) = code;
        }
        v.has_recovery = true;
        v.recovery.wipe();
        true
    }
    fn recover(&mut self, written: &str, style: LockStyle, new: &str) {
        let v = &mut self.vault;
        let letters = |s: &str| -> Str<34> {
            let mut t = Str::new();
            s.chars().filter(char::is_ascii_alphanumeric).for_each(|c| t.push(c.to_ascii_uppercase()));
            t
        };
        let right = v.has_recovery && letters(written) == letters(RECOVERY);
        if right {
            (v.style, v.pin, v.tries, v.open) = (style, new.into(), Tries::default(), [true; 3]);
        }
        v.end(right);
    }

    fn secrets(&self, tab: usize) -> usize {
        (0..).take_while(|i| self.secret(tab, *i).is_some()).count()
    }
    fn secret(&self, tab: usize, i: usize) -> Option<Secret> {
        (1..=ENTRIES as u32).filter_map(|id| self.secret_by_id(id)).filter(|s| s.kind.tab() == tab).nth(i)
    }
    fn secret_by_id(&self, id: u32) -> Option<Secret> {
        let e = self.entry(id)?;
        Some(Secret { id, kind: e.kind, title: e.parts[0].as_str().into(), sub: e.parts[1].as_str().into() })
    }
    fn code(&self, id: u32) -> Option<Code> {
        let e = self.entry(id).filter(|e| e.kind == SecretKind::Code)?;
        let digits = &e.parts[Piece::Password as usize];
        let digits = if digits.is_empty() { "123 456" } else { digits };
        Some(Code { digits: digits.into(), left: 21, period: 30 })
    }
    fn reveal(&self, id: u32, what: Piece, out: &mut dyn fmt::Write) {
        if let Some(e) = self.entry(id).filter(|_| what != Piece::Otp) {
            _ = out.write_str(&e.parts[what as usize]);
        }
    }
    fn edit_secret(&mut self, id: u32, kind: SecretKind, _: bool) {
        self.vault.draft = self.entry(id).copied().unwrap_or(Entry { kind, ..Entry::default() });
        self.vault.of = id;
    }
    fn secret_draft(&mut self, what: Piece) -> Option<&mut dyn TextBuf> {
        Some(&mut self.vault.draft.parts[what as usize])
    }
    fn keep_draft(&mut self, as_it_is: bool) -> Result<u32, NotKept> {
        let v = &mut self.vault;
        if v.draft.parts[0].is_empty() {
            return Err(NotKept::NoTitle);
        }
        // Digits that base 32 has not, or too few letters.
        let otp = &v.draft.parts[Piece::Otp as usize];
        let short = !otp.is_empty() && !otp.contains(':') && otp.len() < OTP_LETTERS;
        if !as_it_is && (short || otp.contains(['0', '1', '8', '9'])) {
            return Err(NotKept::BadOtp);
        }
        let free = v.entries.iter().position(Option::is_none).ok_or(NotKept::Failed);
        let at = (v.of as usize).checked_sub(1).map_or(free, Ok)?;
        *v.entries.get_mut(at).ok_or(NotKept::Failed)? = Some(core::mem::take(&mut v.draft));
        v.of = 0;
        Ok(at as u32 + 1)
    }
    fn drop_draft(&mut self) {
        (self.vault.draft, self.vault.of) = (Entry::default(), 0);
    }
    fn trash_secret(&mut self, id: u32) {
        let slot = self.vault.entries.get_mut((id as usize).wrapping_sub(1));
        self.vault.trashed = slot.and_then(Option::take).map(|e| (id, e));
    }
    fn restore_secret(&mut self, id: u32) {
        if let Some((_, e)) = self.vault.trashed.take_if(|t| t.0 == id) {
            self.vault.entries[id as usize - 1] = Some(e);
        }
    }
    fn make_password(&mut self, r: &Recipe) -> Str<108> {
        const WORDS: [&str; 6] = ["harbour", "lantern", "copper", "meadow", "violin", "thunder"];
        let mut s = Str::new();
        for i in 0..usize::from(r.length) {
            if r.words {
                s.push_str(if i > 0 { " " } else { "" });
                s.push_str(WORDS[i % 6]);
            } else {
                s.push(char::from(b"kT4vWm9rQx2bNp7Hc3Zd"[i % 20]));
            }
        }
        s
    }
    fn strength(&self, r: &Recipe) -> u32 {
        // Eleven bits for a word of 2048, nearly six for one of 62 letters.
        u32::from(r.length) * if r.words { 11 } else { 5 }
    }
    fn make_key(&mut self, name: &str) -> Option<u32> {
        self.edit_secret(0, SecretKind::Key, false);
        self.vault.draft.parts[0] = name.into();
        self.vault.draft.parts[1] = "ED25519".into();
        self.vault.draft.parts[Piece::PublicKey as usize] = text!("ssh-ed25519 AAAAexample {name}");
        self.keep_draft(false).ok()
    }
}
