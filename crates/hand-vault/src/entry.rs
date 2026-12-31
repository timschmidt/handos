//! What the vault holds: logins, notes, SSH keys, one-time codes, cards.
//!
//! All kinds have the same form: a title, a second line for lists, and any
//! number of fields. An entry is sealed in two parts. The *head* (kind,
//! title, second line) can be opened alone, so a list never brings a
//! password into memory. The *body* is bound to the head it was sealed with.
//!
//! The sealed bytes are a record for `hand-pim`, of kind [`RECORD_KIND`] and
//! *not* marked private, since they are sealed already. Its first 256 bytes,
//! which one read gives, always hold the whole head. Without a key one can
//! see: that an entry exists, when it changed, whether it is an SSH key, and
//! its size in steps of 64 bytes.

use crate::keys::{Keys, OVERHEAD, Purpose, START};
use crate::secret::{SHALLOW, Secret, scrub};
use crate::{Error, Random, cut};
use hand_pim::text::Query;
use zeroize::Zeroize;

/// The kind of vault records in `hand-pim`'s store.
pub const RECORD_KIND: u8 = 5;

pub const MAX_TITLE: usize = 96;
pub const MAX_SUBTITLE: usize = 88;
/// Fewest bytes of a one-time code's secret that somebody types without its
/// address: 80 bits, 16 letters. Google Authenticator asks for as many
/// (`MIN_KEY_BYTES` in its `EnterKeyActivity`). RFC 4226 wants 128, but
/// secrets of 80 are in use. Almost every short word is Base32 too.
pub const MIN_BARE_SECRET: usize = 10;
/// Longest body, all fields together: a note of 32 KB and some more.
pub const MAX_BODY: usize = 33 * 1024;
/// Longest entry in the clear.
pub const MAX_ENTRY: usize = HEAD + MAX_BODY;
/// Longest sealed entry.
pub const MAX_SEALED: usize = MAX_ENTRY + 2 * OVERHEAD + FRONT;

/// Every head is this long, with zeros at the end, so that it does not show
/// how long a title is.
pub(crate) const HEAD: usize = 192;
const BODY_STEP: usize = 64;
/// Version and tag of the record, length in three bytes, purpose.
const FRONT: usize = 6;
const VERSION: u8 = 1;
/// A tag that `hand-pim` takes for data, so that Find does not look into it.
const DATA_TAG: u8 = 1;
const _: () = assert!(5 + MAX_TITLE + MAX_SUBTITLE <= HEAD && FRONT + HEAD + OVERHEAD <= hand_pim::store::INLINE);
const _: () = assert!(MAX_SEALED <= hand_pim::store::MAX_CONTENT);

/// Unknown kinds are listed and kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kind(pub u8);

impl Kind {
    pub const LOGIN: Kind = Kind(1);
    pub const NOTE: Kind = Kind(2);
    pub const SSH_KEY: Kind = Kind(3);
    pub const CODE: Kind = Kind(4);
    pub const CARD: Kind = Kind(5);

    fn purpose(self) -> Purpose {
        if self == Kind::SSH_KEY { Purpose::Ssh } else { Purpose::Vault }
    }
}

/// What a field is. Zero ends the list; unknown roles are shown and kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Role(pub u8);

impl Role {
    pub const USER: Role = Role(1);
    pub const PASSWORD: Role = Role(2);
    pub const URL: Role = Role(3);
    /// A one-time code: algorithm, digits, form, period or counter, secret; see [`Entry::push_otp`].
    pub const OTP: Role = Role(4);
    pub const NOTES: Role = Role(5);
    /// The 32 secret bytes of an Ed25519 key, `PrivateKey::seed` in `hand-ssh`.
    pub const SSH_PRIVATE: Role = Role(6);
    pub const SSH_PUBLIC: Role = Role(7);
    /// Whatever its label says.
    pub const CUSTOM: Role = Role(8);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Field<'a> {
    pub role: Role,
    /// To be drawn as dots until asked for.
    pub hidden: bool,
    /// Empty where the role says enough. At most 255 bytes.
    pub label: &'a str,
    pub value: &'a [u8],
}

impl<'a> Field<'a> {
    pub fn new(role: Role, value: &'a str) -> Self {
        let hidden = matches!(role, Role::PASSWORD | Role::OTP | Role::SSH_PRIVATE);
        Field { role, hidden, label: "", value: value.as_bytes() }
    }

    pub fn custom(label: &'a str, value: &'a str, hidden: bool) -> Self {
        Field { role: Role::CUSTOM, hidden, label, value: value.as_bytes() }
    }

    /// The value, if it is text.
    pub fn text(&self) -> Option<&'a str> {
        core::str::from_utf8(self.value).ok()
    }
}

/// Reads the fields; ends at the first thing that makes no sense.
#[derive(Clone)]
pub struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }

    fn read(&mut self) -> Option<Field<'a>> {
        let &[role, flags, label] = self.take(3)? else { return None };
        if role == 0 {
            return None;
        }
        let label = core::str::from_utf8(self.take(label.into())?).ok()?;
        let len = self.take(4)?.first_chunk().map(|b| u32::from_le_bytes(*b))?;
        let value = self.take(len.try_into().ok()?)?;
        Some(Field { role: Role(role), hidden: flags & 1 != 0, label, value })
    }
}

impl<'a> Iterator for Fields<'a> {
    type Item = Field<'a>;

    fn next(&mut self) -> Option<Field<'a>> {
        let f = self.read();
        if f.is_none() {
            self.0 = &[];
        }
        f
    }
}

/// What a list shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head<'a> {
    pub kind: Kind,
    pub favourite: bool,
    pub title: &'a str,
    /// Usually the account.
    pub subtitle: &'a str,
}

impl<'a> Head<'a> {
    /// Title and second line are cut to what fits.
    pub fn new(kind: Kind, title: &'a str, subtitle: &'a str) -> Self {
        Head { kind, favourite: false, title: cut(title, MAX_TITLE), subtitle: cut(subtitle, MAX_SUBTITLE) }
    }

    fn encode(&self, out: &mut [u8; HEAD]) {
        out.fill(0);
        let (title, subtitle) = (cut(self.title, MAX_TITLE), cut(self.subtitle, MAX_SUBTITLE));
        out[..4].copy_from_slice(&[VERSION, self.kind.0, self.favourite.into(), title.len() as u8]);
        let at = 4 + title.len();
        out[4..at].copy_from_slice(title.as_bytes());
        out[at] = subtitle.len() as u8;
        out[at + 1..at + 1 + subtitle.len()].copy_from_slice(subtitle.as_bytes());
    }

    fn decode(b: &'a [u8]) -> Result<Self, Error> {
        let read = || {
            let (&[version, kind, flags, len], rest) = b.split_first_chunk()?;
            let (title, rest) = rest.split_at_checked(len.into())?;
            let (&len, rest) = rest.split_first()?;
            let title = core::str::from_utf8(title).ok()?;
            let subtitle = core::str::from_utf8(rest.get(..len.into())?).ok()?;
            (version == VERSION).then_some(Head { kind: Kind(kind), favourite: flags & 1 != 0, title, subtitle })
        };
        read().ok_or(Error::Malformed)
    }
}

/// Room for one opened head; wiped when dropped.
pub type HeadBuffer = Secret<{ HEAD + OVERHEAD }>;

/// An entry in the clear, in the caller's buffer, which is wiped when it is dropped.
pub struct Entry<'b> {
    /// Head, version, fields, and only zeros behind them.
    buf: &'b mut [u8],
    len: usize,
}

impl Drop for Entry<'_> {
    fn drop(&mut self) {
        self.buf.zeroize();
    }
}

impl<'b> Entry<'b> {
    /// `buf` must hold head and fields; [`MAX_ENTRY`] always does.
    pub fn new(buf: &'b mut [u8], head: &Head) -> Result<Self, Error> {
        buf.zeroize();
        *buf.get_mut(HEAD).ok_or(Error::NoSpace)? = VERSION;
        let mut e = Entry { buf, len: HEAD + 1 };
        e.set_head(head)?;
        Ok(e)
    }

    pub fn set_head(&mut self, head: &Head) -> Result<(), Error> {
        head.encode(self.buf.first_chunk_mut().ok_or(Error::NoSpace)?);
        Ok(())
    }

    pub fn head(&self) -> Result<Head<'_>, Error> {
        Head::decode(self.buf.get(..HEAD).ok_or(Error::Malformed)?)
    }

    /// Adds a field. To change one, copy the others to a new entry.
    pub fn push(&mut self, f: &Field) -> Result<(), Error> {
        let label = cut(f.label, 255);
        self.push_parts(f.role, f.hidden, label, &[f.value])
    }

    fn push_parts(&mut self, role: Role, hidden: bool, label: &str, value: &[&[u8]]) -> Result<(), Error> {
        let size: usize = value.iter().map(|v| v.len()).sum();
        let end = self.len + 7 + label.len() + size;
        if role.0 == 0 || end > MAX_ENTRY {
            return Err(Error::NoSpace);
        }
        let mut to = self.buf.get_mut(self.len..end).ok_or(Error::NoSpace)?;
        let front = [role.0, hidden.into(), label.len() as u8];
        let size = (size as u32).to_le_bytes();
        for part in [&front[..], label.as_bytes(), &size].iter().chain(value) {
            let (a, b) = to.split_at_mut_checked(part.len()).ok_or(Error::NoSpace)?;
            a.copy_from_slice(part);
            to = b;
        }
        self.len = end;
        Ok(())
    }

    /// Makes an entry of kind [`Kind::CODE`] from an `otpauth://` address, as
    /// QR codes hold it, or from a secret in Base32 with the usual settings.
    /// [`Error::Length`] is for one that is shorter than [`MIN_BARE_SECRET`].
    pub fn from_otp(buf: &'b mut [u8], text: &str) -> Result<Self, Error> {
        let mut e = Entry::new(buf, &Head::new(Kind::CODE, "", ""))?;
        let done = e.add_otp(text, true);
        scrub::<SHALLOW>();
        done?;
        Ok(e)
    }

    /// Adds a one-time code, written as in [`Entry::from_otp`]. Issuer and
    /// account in it are left out, and a short secret is taken: here it comes
    /// from another program, which knew what it was.
    pub fn push_otp(&mut self, text: &str) -> Result<(), Error> {
        let done = self.add_otp(text, false);
        scrub::<SHALLOW>();
        done
    }

    /// `hand-otp` passes secrets by value and so leaves copies; hence the scrubbing.
    #[inline(never)]
    fn add_otp(&mut self, text: &str, head: bool) -> Result<(), Error> {
        let otp = match hand_otp::uri::parse(text) {
            Ok(otp) => otp,
            Err(_) => {
                let mut secret = Secret::<{ hand_otp::entry::MAX_SECRET }>::new();
                let n = hand_otp::base32::decode(text.trim().as_bytes(), &mut secret.0);
                let secret = secret.0.get(..n.map_err(|_| Error::Malformed)?).ok_or(Error::Malformed)?;
                if head && secret.len() < MIN_BARE_SECRET {
                    return Err(Error::Length);
                }
                let kind = hand_otp::Kind::Totp { period: 30 };
                hand_otp::Entry::new(kind, hand_otp::Algorithm::Sha1, 6, secret, "", "")
                    .map_err(|_| Error::Malformed)?
            }
        };
        let (form, number) = match otp.kind {
            hand_otp::Kind::Totp { period } => (0, period.into()),
            hand_otp::Kind::Hotp { counter } => (1, counter),
        };
        if head {
            let (issuer, account) = (otp.issuer.as_str(), otp.account.as_str());
            let title = if issuer.is_empty() { account } else { issuer };
            self.set_head(&Head::new(Kind::CODE, title, account))?;
        }
        let front = [otp.alg.id(), otp.digits, form];
        self.push_parts(Role::OTP, true, "", &[&front, &number.to_le_bytes(), otp.secret()])
    }

    /// The code to show now, `unix_time` in seconds, and until when: its
    /// period, or the counter it was made from.
    pub fn code(&self, unix_time: u64) -> Option<(hand_otp::Code, hand_otp::Kind)> {
        let code = self.make_code(unix_time);
        scrub::<SHALLOW>();
        code
    }

    #[inline(never)]
    fn make_code(&self, unix_time: u64) -> Option<(hand_otp::Code, hand_otp::Kind)> {
        let b = self.find(Role::OTP)?.value;
        let (&[alg, digits, form], rest) = b.split_first_chunk()?;
        let (number, secret) = rest.split_first_chunk()?;
        let number = u64::from_le_bytes(*number);
        let kind = match form {
            0 => hand_otp::Kind::Totp { period: number.try_into().ok()? },
            1 => hand_otp::Kind::Hotp { counter: number },
            _ => return None,
        };
        let alg = hand_otp::Algorithm::from_id(alg)?;
        let otp = hand_otp::Entry::new(kind, alg, digits, secret, "", "").ok()?;
        Some((otp.code(unix_time), kind))
    }

    /// Moves a code that counts on to its next number. Seal and store the
    /// entry *before* showing the code, or it will be shown twice.
    pub fn count_on(&mut self) -> bool {
        let mut fields = self.fields();
        let Some(f) = fields.find(|f| f.role == Role::OTP) else { return false };
        // The value ends where the fields behind it begin.
        let at = self.len - fields.0.len() - f.value.len();
        match self.buf.get_mut(at + 2..at + 11) {
            Some([1, number @ ..]) => {
                let next = number.iter().rev().fold(0u64, |n, b| n << 8 | u64::from(*b)).wrapping_add(1);
                number.copy_from_slice(&next.to_le_bytes());
                true
            }
            _ => false,
        }
    }

    pub fn fields(&self) -> Fields<'_> {
        Fields(self.buf.get(HEAD + 1..self.len).unwrap_or(&[]))
    }

    pub fn find(&self, role: Role) -> Option<Field<'_>> {
        self.fields().find(|f| f.role == role)
    }

    /// Head and body together as they are sealed: with zeros up to the next step.
    pub(crate) fn plain(&self) -> Result<&[u8], Error> {
        let body = (self.len - HEAD).next_multiple_of(BODY_STEP);
        self.buf.get(..(HEAD + body).min(self.buf.len())).ok_or(Error::Malformed)
    }

    /// Takes a buffer that starts with `len` bytes of head and body.
    pub(crate) fn from_plain(buf: &'b mut [u8], len: usize) -> Result<Self, Error> {
        let mut e = Entry { buf, len: HEAD };
        if let Some(rest) = e.buf.get_mut(len..) {
            rest.zeroize();
        }
        e.head()?;
        let Some((&VERSION, body)) = e.buf.get(HEAD..).and_then(<[u8]>::split_first) else {
            return Err(Error::Malformed);
        };
        // Where the fields end.
        let mut fields = Fields(body);
        let mut left = fields.0;
        while fields.read().is_some() {
            left = fields.0;
        }
        // Nothing but zeros may follow, or something would be lost when it is sealed again.
        if left.iter().any(|b| *b != 0) {
            return Err(Error::Malformed);
        }
        e.len = e.buf.len() - left.len();
        Ok(e)
    }

    /// Sealed for the store. `out` needs up to [`MAX_SEALED`] bytes.
    pub fn seal<'o>(&self, keys: &Keys, out: &'o mut [u8], random: &mut impl Random) -> Result<&'o [u8], Error> {
        let purpose = self.head()?.kind.purpose();
        let sealer = keys.sealer(purpose)?;
        let (head, body) = self.plain()?.split_at_checked(HEAD).ok_or(Error::Malformed)?;
        let inner = 1 + SEALED_HEAD + body.len() + OVERHEAD;
        let out = out.get_mut(..FRONT - 1 + inner).ok_or(Error::NoSpace)?;
        let (front, rest) = out.split_first_chunk_mut::<FRONT>().ok_or(Error::NoSpace)?;
        // Three bytes for the length, whether it needs them or not.
        let len = [inner as u8 | 0x80, (inner >> 7) as u8 | 0x80, (inner >> 14) as u8];
        *front = [VERSION, DATA_TAG, len[0], len[1], len[2], purpose as u8];
        let (b, c) = rest.split_at_mut_checked(SEALED_HEAD).ok_or(Error::NoSpace)?;
        sealer.seal(&[CONTEXT_HEAD], head, b, random)?;
        sealer.seal(&[CONTEXT_BODY, b], body, c, random)?;
        Ok(out)
    }

    /// Opens a whole record into `buf`, which must be as long as the record.
    pub fn open(keys: &Keys, record: &[u8], buf: &'b mut [u8]) -> Result<Self, Error> {
        let (sealer, head, body) = split(keys, record)?;
        let size = HEAD + body.len();
        let to = buf.get_mut(..size).ok_or(Error::NoSpace)?;
        // The body first: its place is behind the head's.
        let (first, second) = to.split_at_mut_checked(HEAD).ok_or(Error::NoSpace)?;
        second.copy_from_slice(body);
        let n = sealer.open(&[CONTEXT_BODY, head], second)?.len();
        second.copy_within(START..START + n, 0);
        let mut b = HeadBuffer::new();
        b.0.copy_from_slice(head);
        match sealer.open(&[CONTEXT_HEAD], &mut b.0) {
            Ok(plain) => first.copy_from_slice(plain),
            Err(e) => {
                second.zeroize();
                return Err(e);
            }
        }
        Self::from_plain(buf, HEAD + n)
    }
}

const SEALED_HEAD: usize = HEAD + OVERHEAD;
const CONTEXT_HEAD: &[u8] = b"entry head";
const CONTEXT_BODY: &[u8] = b"entry body";

type Parts<'k, 'r> = (crate::keys::Sealer<'k>, &'r [u8; SEALED_HEAD], &'r [u8]);

/// Sealer, sealed head, and what there is of the sealed body.
fn split<'k, 'r>(keys: &'k Keys, record: &'r [u8]) -> Result<Parts<'k, 'r>, Error> {
    let (front, rest) = record.split_first_chunk::<FRONT>().ok_or(Error::Malformed)?;
    let purpose = match *front {
        [VERSION, DATA_TAG, _, _, _, 2] => Purpose::Vault,
        [VERSION, DATA_TAG, _, _, _, 3] => Purpose::Ssh,
        _ => return Err(Error::Malformed),
    };
    let (head, body) = rest.split_first_chunk().ok_or(Error::Malformed)?;
    Ok((keys.sealer(purpose)?, head, body))
}

/// Opens only what a list shows. The first 256 bytes of the record are enough.
pub fn open_head<'b>(keys: &Keys, record: &[u8], buf: &'b mut HeadBuffer) -> Result<Head<'b>, Error> {
    let (sealer, head, _) = split(keys, record)?;
    buf.0.copy_from_slice(head);
    Head::decode(sealer.open(&[CONTEXT_HEAD], &mut buf.0)?)
}

const KEY: usize = 24;

/// One line of a [`List`]. 216 bytes.
pub struct Row {
    pub id: u32,
    pub kind: Kind,
    pub favourite: bool,
    title: u8,
    subtitle: u8,
    key: [u8; KEY],
    text: [u8; MAX_TITLE + MAX_SUBTITLE],
}

impl Row {
    pub const EMPTY: Row = Row {
        id: 0,
        kind: Kind(0),
        favourite: false,
        title: 0,
        subtitle: 0,
        key: [0; KEY],
        text: [0; MAX_TITLE + MAX_SUBTITLE],
    };

    pub fn title(&self) -> &str {
        core::str::from_utf8(self.text.get(..self.title.into()).unwrap_or(&[])).unwrap_or("")
    }

    pub fn subtitle(&self) -> &str {
        let from = usize::from(self.title);
        core::str::from_utf8(self.text.get(from..from + usize::from(self.subtitle)).unwrap_or(&[])).unwrap_or("")
    }

    fn wipe(&mut self) {
        self.text.zeroize();
        self.key.zeroize();
        (self.title, self.subtitle) = (0, 0);
    }
}

/// The start of a title as it sorts: like Find, without case and accents.
fn sort_key(title: &str) -> [u8; KEY] {
    let mut key = [0; KEY];
    let mut n = 0;
    for c in title.chars() {
        hand_map::names::fold(c, |c| {
            let mut b = [0; 4];
            for b in c.encode_utf8(&mut b).bytes() {
                if let Some(to) = key.get_mut(n) {
                    *to = b;
                    n += 1;
                }
            }
        });
        if n >= KEY {
            break;
        }
    }
    key
}

/// Titles of all entries while the vault is open, in the caller's memory
/// (PSRAM), so that finding needs no flash. No passwords in it. Wiped when dropped.
pub struct List<'m> {
    rows: &'m mut [Row],
    len: usize,
}

impl Drop for List<'_> {
    fn drop(&mut self) {
        self.rows.iter_mut().for_each(Row::wipe);
    }
}

impl<'m> List<'m> {
    pub fn new(rows: &'m mut [Row]) -> Self {
        List { rows, len: 0 }
    }

    /// Adds a line, or replaces the one with this id. Call [`List::sort`] after the last.
    pub fn put(&mut self, id: u32, head: &Head) -> Result<(), Error> {
        let at = self.rows().iter().position(|r| r.id == id).unwrap_or(self.len);
        let row = self.rows.get_mut(at).ok_or(Error::NoSpace)?;
        self.len = self.len.max(at + 1);
        row.wipe();
        let (title, subtitle) = (cut(head.title, MAX_TITLE), cut(head.subtitle, MAX_SUBTITLE));
        (row.id, row.kind, row.favourite) = (id, head.kind, head.favourite);
        (row.title, row.subtitle, row.key) = (title.len() as u8, subtitle.len() as u8, sort_key(title));
        row.text[..title.len()].copy_from_slice(title.as_bytes());
        row.text[title.len()..title.len() + subtitle.len()].copy_from_slice(subtitle.as_bytes());
        Ok(())
    }

    pub fn remove(&mut self, id: u32) {
        if let Some(at) = self.rows().iter().position(|r| r.id == id) {
            self.rows[at..self.len].rotate_left(1);
            self.len -= 1;
            self.rows[self.len].wipe();
            scrub::<SHALLOW>();
        }
    }

    pub fn sort(&mut self) {
        self.rows[..self.len].sort_unstable_by(|a, b| {
            (a.key, a.title(), a.subtitle(), a.id).cmp(&(b.key, b.title(), b.subtitle(), b.id))
        });
        scrub::<SHALLOW>();
    }

    pub fn rows(&self) -> &[Row] {
        self.rows.get(..self.len).unwrap_or(&[])
    }

    /// Lines with all words of the query in title or second line, in order.
    pub fn find<'l>(&'l self, query: &'l Query) -> impl Iterator<Item = &'l Row> {
        self.rows().iter().filter(move |r| {
            // The two together, as one text.
            let mut b = Secret::<{ MAX_TITLE + MAX_SUBTITLE + 1 }>::new();
            let (t, s) = (r.title(), r.subtitle());
            b.0[..t.len()].copy_from_slice(t.as_bytes());
            b.0[t.len()] = b' ';
            b.0[t.len() + 1..t.len() + 1 + s.len()].copy_from_slice(s.as_bytes());
            core::str::from_utf8(&b.0[..t.len() + 1 + s.len()]).is_ok_and(|text| query.matches(text))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{TestRandom, Xorshift};
    use hand_testkit::adversarial::{damaged, hostile_names, prefixes};

    fn keys() -> Keys {
        let mut k = Keys::new();
        k.fill(&Secret(core::array::from_fn(|i| i as u8)), 0).unwrap();
        k
    }

    type Plain = (Kind, String, String, Vec<(u8, bool, String, Vec<u8>)>);

    fn plain(e: &Entry) -> Plain {
        let h = e.head().unwrap();
        let fields = e.fields().map(|f| (f.role.0, f.hidden, f.label.into(), f.value.to_vec())).collect();
        (h.kind, h.title.into(), h.subtitle.into(), fields)
    }

    #[test]
    fn round_trips() {
        let (k, mut random, mut x) = (keys(), TestRandom::new(), Xorshift(4));
        let names = hostile_names();
        for round in 0..2000 {
            let kind = Kind(x.below(8) as u8);
            let mut pick = |n: usize| cut(&names[x.below(names.len())], n).to_string();
            let (title, subtitle) = (pick(MAX_TITLE), pick(MAX_SUBTITLE));
            let mut buf = vec![0xaa; 20_000];
            let mut e = Entry::new(&mut buf, &Head::new(kind, &title, &subtitle)).unwrap();
            let mut want = vec![];
            for i in 0..round % 7 {
                let (label, value) = (pick(200), pick(5000).into_bytes());
                let f = Field { role: Role(i as u8 * 40 + 1), hidden: i % 2 == 0, label: &label, value: &value };
                if e.push(&f).is_ok() {
                    want.push((f.role.0, f.hidden, label, value));
                }
            }
            let mut out = vec![0; MAX_SEALED];
            let sealed = e.seal(&k, &mut out, &mut random).unwrap();
            let want = (kind, title, subtitle, want);
            assert_eq!(plain(&e), want);

            // The head from what `hand-pim` reads at once.
            let mut b = HeadBuffer::new();
            let first = &sealed[..sealed.len().min(hand_pim::store::INLINE)];
            let h = open_head(&k, first, &mut b).unwrap();
            assert_eq!((h.kind, h.title, h.subtitle), (kind, &*want.1, &*want.2));

            let mut buf = vec![0xbb; sealed.len()];
            let e = Entry::open(&k, sealed, &mut buf).unwrap();
            assert_eq!(plain(&e), want);
            drop(e);
            assert!(buf.iter().all(|b| *b == 0), "not wiped");
        }
    }

    #[test]
    fn largest() {
        let k = keys();
        let mut buf = vec![0; MAX_ENTRY];
        let mut e = Entry::new(&mut buf, &Head::new(Kind::NOTE, &"t".repeat(200), &"é".repeat(200))).unwrap();
        assert_eq!((e.head().unwrap().title.len(), e.head().unwrap().subtitle.len()), (MAX_TITLE, MAX_SUBTITLE));
        let text = "x".repeat(MAX_BODY - 8);
        assert_eq!(e.push(&Field::new(Role::NOTES, &format!("{text}y"))), Err(Error::NoSpace));
        e.push(&Field::new(Role::NOTES, &text)).unwrap();
        let mut out = vec![0; MAX_SEALED];
        let n = e.seal(&k, &mut out, &mut TestRandom::new()).unwrap().len();
        assert_eq!(n, MAX_SEALED);
        let mut buf = vec![0; n];
        assert_eq!(Entry::open(&k, &out, &mut buf).unwrap().find(Role::NOTES).unwrap().text(), Some(&*text));
    }

    fn sample(k: &Keys, title: &str, secret: &str) -> Vec<u8> {
        let mut buf = [0; 500];
        let mut e = Entry::new(&mut buf, &Head::new(Kind::LOGIN, title, "me")).unwrap();
        e.push(&Field::new(Role::PASSWORD, secret)).unwrap();
        let mut out = vec![0; 1000];
        e.seal(k, &mut out, &mut TestRandom::new()).unwrap().to_vec()
    }

    #[test]
    fn damage_and_swapping() {
        let k = keys();
        let (a, b) = (sample(&k, "Bank", "one"), sample(&k, "Shop", "two"));
        let open = |r: &[u8]| Entry::open(&k, r, &mut vec![0; r.len()]).map(|e| plain(&e));
        let want = open(&a).unwrap();
        // The three length bytes are for `hand-pim`; nothing here reads them.
        damaged(&a, |i, d| assert!(open(d).is_err() || (2..5).contains(&i) && open(d).as_ref() == Ok(&want)));
        prefixes(&a, |d| assert!(open(d).is_err()));
        // The body of one entry under the title of another.
        let at = FRONT + SEALED_HEAD;
        assert_eq!(a.len(), b.len());
        let mixed = [&a[..at], &b[at..]].concat();
        assert!(open_head(&k, &mixed, &mut HeadBuffer::new()).is_ok());
        assert_eq!(open(&mixed).err(), Some(Error::Refused));
        // Lengths of passwords do not show.
        assert_eq!(sample(&k, "Bank", "1").len(), sample(&k, "Bank", &"1".repeat(40)).len());
    }

    #[test]
    fn locked() {
        let mut k = keys();
        let record = sample(&k, "Bank", "one");
        k.lock();
        assert_eq!(open_head(&k, &record, &mut HeadBuffer::new()).err(), Some(Error::Locked));
        assert_eq!(Entry::open(&k, &record, &mut [0; 500]).err(), Some(Error::Locked));
        let mut buf = [0; 300];
        let e = Entry::new(&mut buf, &Head::new(Kind::SSH_KEY, "x", "")).unwrap();
        assert_eq!(e.seal(&k, &mut [0; 500], &mut TestRandom::new()).err(), Some(Error::Locked));
    }

    /// Whatever the key's holder might have written, reading it does not panic.
    #[test]
    fn any_plain_bytes() {
        let mut x = Xorshift(77);
        let mut good = 0;
        for _ in 0..200_000 {
            let mut buf = [0u8; HEAD + 60];
            // Short random starts, zeros behind them, as in real ones.
            let (h, b) = (x.below(32), HEAD + x.below(61));
            buf[..h].fill_with(|| x.below(6) as u8);
            buf[HEAD..b].fill_with(|| if x.below(3) == 0 { x.next() as u8 } else { x.below(6) as u8 });
            (buf[0], buf[HEAD]) = (1, 1);
            if let Ok(mut e) = Entry::from_plain(&mut buf, HEAD + 48) {
                good += 1;
                let _ = (e.head().unwrap(), e.fields().count(), e.code(1));
                e.count_on();
                assert!(e.plain().is_ok());
            }
        }
        assert!(good > 100, "{good}");
    }

    #[test]
    fn one_time_codes() {
        for uri in [
            "otpauth://totp/Forge:me@example.org?secret=JBSWY3DPEHPK3PXP",
            "otpauth://totp/Forge:me?secret=JBSWY3DPEHPK3PXP&digits=8&period=60&algorithm=SHA512",
            "otpauth://hotp/Forge:me?secret=JBSWY3DPEHPK3PXP&counter=123456789012",
        ] {
            let otp = hand_otp::uri::parse(uri).unwrap();
            let mut buf = [0; 400];
            let mut e = Entry::from_otp(&mut buf, uri).unwrap();
            let h = e.head().unwrap();
            assert_eq!((h.kind, h.title, h.subtitle), (Kind::CODE, "Forge", otp.account.as_str()));
            assert_eq!(e.code(1_798_000_000), Some((otp.code(1_798_000_000), otp.kind)));
            e.push(&Field::new(Role::NOTES, "behind it")).unwrap();
            match otp.kind {
                hand_otp::Kind::Totp { .. } => assert!(!e.count_on()),
                hand_otp::Kind::Hotp { counter } => {
                    assert!(e.count_on() && e.count_on());
                    assert_eq!(e.code(0).unwrap().1, hand_otp::Kind::Hotp { counter: counter + 2 });
                }
            }
            assert_eq!(e.find(Role::NOTES).unwrap().text(), Some("behind it"));
        }
        // RFC 6238, appendix B, at second 59 with the 20-byte secret; six digits of 94287082.
        let mut buf = [0; 400];
        let e = Entry::from_otp(&mut buf, "GEZD GNBV GY3T QOJQ GEZD GNBV GY3T QOJQ").unwrap();
        assert_eq!(e.code(59).unwrap().0.as_str(), "287082");
        drop(e);
        assert_eq!(Entry::from_otp(&mut buf, "not a secret!").err(), Some(Error::Malformed));
        // Any short word is Base32 as well.
        for short in ["ab", "open", "JBSWY3DPEHPK3PX"] {
            assert_eq!(Entry::from_otp(&mut buf, short).err(), Some(Error::Length), "{short}");
        }
        assert!(Entry::from_otp(&mut buf, "jbsw y3dp ehpk 3pxp").is_ok());
        // An address says itself what it is, and an import is not judged.
        assert!(Entry::from_otp(&mut buf, "otpauth://totp/a?secret=GEZDGNBV").is_ok());
        let mut e = Entry::new(&mut buf, &Head::new(Kind::LOGIN, "a", "")).unwrap();
        assert!(e.push_otp("GEZDGNBV").is_ok() && e.code(0).is_some());
    }

    #[test]
    fn list() {
        let mut rows = [const { Row::EMPTY }; 6];
        let mut l = List::new(&mut rows);
        for (id, title, sub) in
            [(1, "Zoo", "me"), (2, "école", "anna"), (3, "Edge", ""), (4, "bank", "x"), (5, "Bank", "a")]
        {
            l.put(id, &Head::new(Kind::LOGIN, title, sub)).unwrap();
        }
        l.sort();
        let ids = |l: &List| l.rows().iter().map(|r| r.id).collect::<Vec<_>>();
        assert_eq!(ids(&l), [5, 4, 2, 3, 1]);
        let find = |l: &List, q: &str| l.find(&Query::new(q)).map(|r| r.id).collect::<Vec<_>>();
        assert_eq!((find(&l, "bank"), find(&l, "ECOLE an"), find(&l, "zz")), (vec![5, 4], vec![2], vec![]));
        assert_eq!(find(&l, "").len(), 5);
        l.put(4, &Head::new(Kind::LOGIN, "Alps", "y")).unwrap();
        l.remove(2);
        l.remove(99);
        l.sort();
        assert_eq!(ids(&l), [4, 5, 3, 1]);
        assert_eq!((l.rows()[0].title(), l.rows()[0].subtitle()), ("Alps", "y"));
        l.put(7, &Head::new(Kind::LOGIN, "x", "")).unwrap();
        l.put(8, &Head::new(Kind::LOGIN, "y", "")).unwrap();
        assert_eq!(l.put(9, &Head::new(Kind::LOGIN, "z", "")), Err(Error::NoSpace));
        drop(l);
        assert!(rows.iter().all(|r| r.text == [0; 184] && r.key == [0; KEY]));
    }
}
