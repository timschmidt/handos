//! The packed table.
//!
//! After the [`Form`], little-endian: where each block ends, as `u32` from the
//! first byte after that list, then the blocks. Each is DEFLATE on its own and
//! gives [`BLOCK`] bytes, the last one the rest. Together they are all texts in
//! the order of the source, each with a zero behind it. A text that is only
//! [`AS_ENGLISH`] is not translated.
use crate::flat::{self, Words, count};
use hand_books::inflate::{Inflate, SCRATCH, Scratch, WINDOW};
use hand_books::zip::crc32;

pub const MAGIC: [u8; 4] = *b"HWrd";
/// What one block unpacks to.
pub const BLOCK: usize = WINDOW;
pub const AS_ENGLISH: &str = "\x01";

/// A language by its two letters, as "de".
pub type Code = [u8; 2];

/// The CRC-32 of the English texts, each with a zero behind it. A program may
/// leave out the texts of a part that it lacks, and then they are empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hashes {
    pub all: u32,
    /// Without those that a program may leave out.
    pub least: u32,
}

/// What stands at the beginning of a table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Form {
    pub code: Code,
    pub count: u16,
    pub english: Hashes,
    /// Bytes of the unpacked texts, with their zeros.
    pub len: u32,
}

/// Bytes of a [`Form`].
pub const HEAD: usize = 24;
const VERSION: u8 = 1;

impl Form {
    #[must_use]
    pub fn bytes(&self) -> [u8; HEAD] {
        let mut b = [0; HEAD];
        b[..4].copy_from_slice(&MAGIC);
        (b[4], b[5]) = (VERSION, 0);
        b[6..8].copy_from_slice(&self.count.to_le_bytes());
        b[8..10].copy_from_slice(&self.code);
        for (to, n) in b[12..].as_chunks_mut::<4>().0.iter_mut().zip([self.english.all, self.english.least, self.len]) {
            *to = n.to_le_bytes();
        }
        b
    }
}

/// A table that begins as one.
#[derive(Clone, Copy, Debug)]
pub struct Table<'a> {
    pub form: Form,
    ends: &'a [[u8; 4]],
    data: &'a [u8],
}

impl<'a> Table<'a> {
    /// `None` if it is none, or of a later form.
    #[must_use]
    pub fn open(bytes: &'a [u8]) -> Option<Self> {
        let (head, rest) = bytes.split_first_chunk::<HEAD>()?;
        let word = |at: usize| head[at..].first_chunk().map_or(0, |w| u32::from_le_bytes(*w));
        let form = Form {
            code: [head[8], head[9]],
            count: u16::from_le_bytes([head[6], head[7]]),
            english: Hashes { all: word(12), least: word(16) },
            len: word(20),
        };
        let blocks = (form.len as usize).div_ceil(BLOCK);
        let (ends, data) = rest.split_at_checked(blocks.checked_mul(4)?)?;
        (head[..4] == MAGIC && head[4] == VERSION).then_some(Self { form, ends: ends.as_chunks().0, data })
    }

    fn block(&self, i: usize) -> Option<&'a [u8]> {
        let end = |i: usize| self.ends.get(i).map(|e| u32::from_le_bytes(*e) as usize);
        self.data.get(i.checked_sub(1).map_or(Some(0), end)?..end(i)?)
    }
}

/// Why there are no words. English is always there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// No table, or one that cannot be unpacked.
    Damaged,
    /// It was made from other English texts.
    Stale,
    /// It needs more memory.
    Room,
}

/// The CRC-32 of these texts, as [`Hashes`] has it.
#[must_use]
pub fn english<'a>(texts: impl IntoIterator<Item = &'a str>) -> u32 {
    texts.into_iter().fold(0, |crc, t| crc32(crc32(crc, t.as_bytes()), &[0]))
}

/// Whether a translation can stand for this text: with as many places that
/// are filled in, the same signs for a terminal, and no line of its own where
/// there is room for one only. Whether it is too wide is for a picture to say.
#[must_use]
pub fn fits(english: &str, other: &str) -> bool {
    let times = |t: &str, c: char| t.chars().filter(|x| *x == c).count();
    let same = |c: char| times(english, c) == times(other, c);
    let control = |t: &str| t.chars().filter(|c| c.is_control() && *c != '\n').count();
    let lines = english.contains('\n') || !other.contains('\n');
    same('{') && same('}') && same('\x1b') && control(english) == control(other) && lines
}

/// The bytes that [`load`] needs for ever.
#[must_use]
pub fn needs<T: Words>(table: &Table<'_>) -> usize {
    // It may have to skip some to begin at a good place.
    align_of::<T>() + size_of::<T>() + table.form.len as usize
}

/// Unpacks a table into `room`, and takes what it lacks from `ours`, the
/// English words. `scratch` has [`SCRATCH`] bytes, for this call only.
pub fn load<T: Words>(
    bytes: &[u8],
    ours: &'static T,
    room: &'static mut [u8],
    scratch: &mut [u8],
) -> Result<&'static T, Refused> {
    let table = Table::open(bytes).ok_or(Refused::Damaged)?;
    let (form, ours) = (table.form, flat::texts(ours));
    let sum = english(ours.iter().copied());
    if usize::from(form.count) != count::<T>() || (sum != form.english.all && sum != form.english.least) {
        return Err(Refused::Stale);
    }
    let (list, rest) = flat::take::<T>(room).ok_or(Refused::Room)?;
    let text = rest.get_mut(..form.len as usize).ok_or(Refused::Room)?;
    let scratch = scratch.get_mut(..SCRATCH).ok_or(Refused::Room)?;
    for (i, to) in text.chunks_mut(BLOCK).enumerate() {
        let packed = table.block(i).ok_or(Refused::Damaged)?;
        let mut s = Scratch::new(scratch).ok_or(Refused::Room)?;
        let run = Inflate::new().run(&mut s, packed, true, BLOCK).map_err(|_| Refused::Damaged)?;
        if run.made != to.len() {
            return Err(Refused::Damaged);
        }
        to.copy_from_slice(&scratch[..run.made]);
    }
    let text: &'static str = core::str::from_utf8(text).map_err(|_| Refused::Damaged)?;
    if text.matches('\0').count() != ours.len() || !text.ends_with('\0') {
        return Err(Refused::Damaged);
    }
    // One walk for all of them: each call takes the next.
    let rest = core::cell::Cell::new(text);
    let next = |i: usize| {
        let (t, more) = rest.get().split_once('\0').unwrap_or_default();
        rest.set(more);
        let en = ours[i];
        if t != AS_ENGLISH && fits(en, t) { t } else { en }
    };
    flat::filled(list, next).ok_or(Refused::Damaged)
}
