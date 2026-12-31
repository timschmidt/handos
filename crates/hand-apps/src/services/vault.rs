//! The lock of the device, and what lies in the vault behind it.

use super::DateTime;
use core::fmt;
use hand_ui::{Str, TextBuf};

/// What the PIN opens.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lock {
    Device,
    Vault,
    Notes,
}

/// What wrong PINs have led to.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Tries {
    /// Wrong tries since the last right one.
    pub wrong: u32,
    /// Seconds until the next one is taken; it grows with each.
    pub wait: u32,
}

/// With [`Pref::EraseVault`](super::Pref::EraseVault), so many wrong tries
/// erase what is locked.
pub const ERASE_AFTER: u32 = 10;

/// What too many wrong tries have erased, with what lay in the trash.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Erased {
    /// `None`: the clock was not set then.
    pub at: Option<DateTime>,
    /// Entries of the vault.
    pub secrets: u16,
    /// Private notes, and whatever else was private.
    pub private: u16,
    /// Computers were paired.
    pub paired: bool,
}

/// What opens the device.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum LockStyle {
    /// Nothing is needed, and nothing is safe.
    #[default]
    Off,
    Pin,
    Phrase,
}

/// What became of the last code: a PIN, a passphrase or a recovery code.
/// Comparing one takes about a second, on purpose.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Check {
    #[default]
    None,
    /// The screens hear of the end by
    /// [`Notice::Changed`](crate::Notice::Changed).
    Busy,
    Right,
    /// Also while there is a wait, when no try is taken.
    Wrong,
    /// Not compared, for example because the flash fails.
    Failed,
    /// Not compared for want of memory: no try was taken, nothing was stored.
    NoRoom,
}

/// Room for a passphrase.
pub const LONGEST_CODE: usize = 128;

/// The kinds of things in the vault. The first three are its tabs.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SecretKind {
    /// One-time codes.
    Code,
    #[default]
    Login,
    /// SSH keys.
    Key,
    /// These two are listed with the logins.
    Note,
    Card,
}

impl SecretKind {
    /// Where it is listed.
    #[must_use]
    pub fn tab(self) -> usize {
        match self {
            Self::Code => 0,
            Self::Key => 2,
            _ => 1,
        }
    }
}

/// What a list shows of an entry. The secret itself is never listed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Secret {
    pub id: u32,
    pub kind: SecretKind,
    pub title: Str<48>,
    pub sub: Str<48>,
}

/// A part of an entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Piece {
    Title,
    User,
    Password,
    Address,
    /// For a one-time code: the address in the QR code, or the secret alone.
    /// It can be written, not read.
    Otp,
    Notes,
    /// The line for a server's `authorized_keys`.
    PublicKey,
}

/// A one-time code.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Code {
    pub digits: Str<12>,
    /// Seconds that it stays valid, and that it is valid in all.
    pub left: u8,
    pub period: u8,
}

/// Fewest letters of a one-time code's secret, without an address around it.
/// `hand-vault` says why: `MIN_BARE_SECRET` there is the same in bytes.
pub const OTP_LETTERS: usize = 16;

/// Why an entry was not stored.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotKept {
    NoTitle,
    /// The secret of a one-time code is not one, or shorter than any is.
    BadOtp,
    /// The store is full or fails, or the vault has been locked meanwhile.
    Failed,
}

/// What a new password is made of.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Recipe {
    /// Words, or characters.
    pub words: bool,
    pub length: u8,
    /// Besides small letters.
    pub capitals: bool,
    pub digits: bool,
    pub signs: bool,
}

pub trait Vault {
    fn is_open(&self, l: Lock) -> bool;
    fn close(&mut self, l: Lock);
    fn lock_style(&self) -> LockStyle;
    /// Compares a code; [`Vault::check`] says how it went. If it is right,
    /// `l` is open.
    fn try_code(&mut self, l: Lock, code: &str);
    fn check(&self) -> Check;
    /// The answer was seen.
    fn end_check(&mut self);
    fn tries(&self) -> Tries;
    /// What was erased, until the owner has [seen](Vault::confirm_erased) it.
    /// Nothing while the device is locked, or before a right code came after
    /// the wrong ones: whoever typed those is not to learn of it.
    fn erased(&self) -> Option<Erased>;
    fn confirm_erased(&mut self);
    /// Sets another code if `old` is the present one; if it is empty, the
    /// [held](Vault::hold_code) one counts. With `recovery` a new
    /// [`Vault::recovery`] code comes with it, and neither counts until
    /// [`Vault::confirm_recovery`].
    fn set_code(&mut self, old: &str, style: LockStyle, new: &str, recovery: bool);
    /// Keeps a code that was just right for the next [`Vault::set_code`]: for
    /// a minute at most, and not over the next lock.
    fn hold_code(&mut self, code: &str);
    fn holds_code(&self) -> bool;
    fn has_recovery(&self) -> bool;
    /// A new recovery code. The one before works until the new one is
    /// [confirmed](Vault::confirm_recovery).
    fn make_recovery(&mut self, code: &str);
    /// The new recovery code, until it is confirmed or
    /// [forgotten](Vault::forget_recovery): "ABCD-…", seven groups.
    fn recovery(&self) -> Str<34>;
    fn forget_recovery(&mut self);
    /// The owner has the new code on paper: now it counts, with the PIN that
    /// it was made for. False if that could not be stored.
    fn confirm_recovery(&mut self) -> bool;
    /// Opens with the recovery code and sets another code. Works at once,
    /// however many wrong tries there were.
    fn recover(&mut self, written: &str, style: LockStyle, new: &str);

    /// How many entries a tab of the vault has; none while it is closed.
    fn secrets(&self, tab: usize) -> usize;
    fn secret(&self, tab: usize, i: usize) -> Option<Secret>;
    fn secret_by_id(&self, id: u32) -> Option<Secret>;
    /// The code of an entry that has one, now.
    fn code(&self, id: u32) -> Option<Code>;
    /// Writes a part of an entry. Not wiped by itself: see
    /// [`Cx::copy_secret`](crate::Cx::copy_secret) and [`Str::wipe`].
    fn reveal(&self, id: u32, what: Piece, out: &mut dyn fmt::Write);
    /// Takes the texts of an entry, or of a new one for 0, for editing. `again`
    /// goes on with a form that was left: [`Vault::drop_draft`] then also
    /// undoes what was stored of it.
    fn edit_secret(&mut self, id: u32, kind: SecretKind, again: bool);
    fn secret_draft(&mut self, what: Piece) -> Option<&mut dyn TextBuf>;
    /// Stores what is being edited and returns its id. With `as_it_is` a text
    /// that is no secret of a code is kept too; [`Vault::reveal`] tells it as
    /// [`Piece::Otp`].
    ///
    /// # Errors
    /// Nothing is lost: the texts stay for another try.
    fn keep_draft(&mut self, as_it_is: bool) -> Result<u32, NotKept>;
    /// Everything is as before the form was opened.
    fn drop_draft(&mut self);
    fn trash_secret(&mut self, id: u32);
    fn restore_secret(&mut self, id: u32);
    /// A new password; empty if there are no random numbers.
    fn make_password(&mut self, r: &Recipe) -> Str<108>;
    /// How hard it is to guess, in bits.
    fn strength(&self, r: &Recipe) -> u32;
    /// A new SSH key of that name, stored. Its id.
    fn make_key(&mut self, name: &str) -> Option<u32>;
}
