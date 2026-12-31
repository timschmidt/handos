//! What the two sides say to each other once the session is encrypted.
//!
//! The computer asks, the device answers in the same order. The computer may
//! send several `Put` before it reads the answers, so that a long sync does
//! not wait once for each record.

use crate::{Name, Reason};
use hand_pim::record::{Kind, get_rule, put_rule};
use hand_pim::store::{Class, Room};
use hand_pim::wire::{In, NoSpace, Out};
use hand_pim::zone::ZoneRule;

pub const COMPUTER: usize = 16;
pub(crate) const SUM: usize = 32;
/// The longest piece of a file.
pub const PIECE: usize = 4096;
/// Kinds of records in lists and counts: names of categories, events,
/// contacts, tasks, notes.
pub const KINDS: usize = 5;

/// What the computer has come for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Want {
    /// To become a partner; only right after the exchange with the code.
    Pair = 1,
    Sync = 2,
    /// To put a backup back.
    Restore = 3,
    /// To be forgotten.
    Unpair = 4,
    /// To put files onto the card.
    Files = 5,
    /// To take files from the card.
    Fetch = 6,
    /// Something this version does not know.
    Other = 0,
}

/// The files that a computer wants to put onto the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer<'a> {
    pub count: u32,
    /// All together.
    pub bytes: u64,
    /// Where to, from the root of the card.
    pub folder: &'a str,
    /// Their names, if they may take the place of others; as in [`Names`].
    pub replace: Option<&'a str>,
}

/// Some files of one folder of the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Names<'a> {
    pub folder: &'a str,
    /// With a zero byte between two: none can have that in it.
    pub names: &'a str,
}

impl<'a> Names<'a> {
    pub fn iter(&self) -> impl Iterator<Item = &'a str> + use<'a> {
        self.names.split('\0')
    }
}

/// Something in a folder of the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item<'a> {
    pub folder: bool,
    /// 0 for a folder.
    pub size: u64,
    pub name: &'a str,
}

/// Names are not longer on any card.
const LONGEST_NAME: usize = 255 * 3;
/// Bytes that every [`Item`] fits into.
pub const ITEM: usize = 1 + 8 + 2 + LONGEST_NAME;

impl<'a> Item<'a> {
    /// Writes it behind `at` others, and returns where the next one goes.
    /// `None` if there is no room for it.
    pub fn write(&self, to: &mut [u8], at: usize) -> Option<usize> {
        let mut o = Out::new(to.get_mut(at..)?);
        let len = u16::try_from(self.name.len()).ok()?;
        o.byte(self.folder.into()).ok()?;
        o.bytes(&self.size.to_le_bytes()).ok()?;
        o.bytes(&len.to_le_bytes()).ok()?;
        o.bytes(self.name.as_bytes()).ok()?;
        Some(at + o.len())
    }

    /// The first of several, which goes out of `from`.
    pub(crate) fn read(from: &mut In<'a>) -> Option<Self> {
        let (folder, size) = (from.byte()? != 0, long(from)?);
        let len = from.bytes(2)?.try_into().map(u16::from_le_bytes).ok()?;
        let name = core::str::from_utf8(from.bytes(len.into())?).ok()?;
        Some(Item { folder, size, name })
    }
}

/// How many records of one kind a sync is about to change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Count {
    /// New on the device, or back from being deleted there.
    pub new: u32,
    /// In place of something that is on the device.
    pub changed: u32,
    /// How many of both are private on the device, or were when they were
    /// deleted there, and will not be any more.
    pub open: u32,
    /// Deleted on the device; events, contacts, tasks and notes go to its trash.
    pub delete: u32,
    /// New, changed or deleted on the computer.
    pub get: u32,
}

/// What the owner has to agree to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub kinds: [Count; KINDS],
    /// Most room that is needed at once on the way.
    pub room: Room,
    /// And for copies of what is replaced; see
    /// [`room_for_copy`](hand_pim::store::room_for_copy).
    pub old: Room,
}

/// A record on its way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record<'a> {
    pub id: u32,
    /// From the device: its change counter. From the computer: the counter
    /// of the version that this one replaces, 0 for none.
    pub change: u32,
    pub modified: u32,
    pub class: Class,
    pub content: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Request<'a> {
    Start {
        want: Want,
        computer: [u8; COMPUTER],
        replica: u8,
        name: Name,
    },
    List,
    /// Without any: the computer is still there, and wants no answer. That has
    /// to stay so, as computers rely on it.
    Get(Ids<'a>),
    Propose(Changes),
    Put(Record<'a>),
    /// Ids and counters. The first goes to the trash, the others along with it.
    Delete(Ids<'a>),
    /// Everything up to this counter of the device is on the computer.
    Finish {
        seen: u32,
    },
    Offer(Offer<'a>),
    /// The next one of them. Pieces follow, at least one, until all is there.
    File {
        size: u64,
        /// SHA-256 of the whole.
        sum: [u8; SUM],
        name: &'a str,
    },
    Piece(&'a [u8]),
    /// No more files.
    Enough,
    /// What is in this folder?
    Look(&'a str),
    /// The owner is asked for all of these, and [`Request::Open`] follows.
    Fetch(Names<'a>),
    /// One of them; all of it comes.
    Open(&'a str),
}

/// The device's data that a computer needs to know from the start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Started {
    /// The owner lets private records go.
    pub private: bool,
    /// The number in front of the ids of records made on this computer.
    pub replica: u8,
    /// The owner's time zone.
    pub zone: ZoneRule,
}

/// One line of the device's list, without contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: u32,
    pub change: u32,
    pub kind: Kind,
    /// Also if it is in the trash.
    pub deleted: bool,
    /// If it is deleted, it was private. The computer must not bring it back
    /// as a public one without a word.
    pub private: bool,
    pub digest: u64,
}

pub(crate) const ENTRY: usize = 17;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reply<'a> {
    Started(Started),
    Entries(&'a [u8]),
    /// The end of the list.
    Listed {
        left_out: bool,
        change: u32,
    },
    Record(Record<'a>),
    /// Asked for, but not there, or not to be shown.
    Gone(u32),
    /// The kinds that the owner agrees to, as bits.
    Agreed(u8),
    /// So much is missing, and so many bytes are in the trash. That counts
    /// private records too, as the missing room does anyway.
    Full(Room, u32),
    /// The record's new counter; 0 if nothing was done, because the record
    /// is not the one it was.
    Stored {
        id: u32,
        change: u32,
    },
    /// The same for each that was to be deleted.
    Deleted(Ids<'a>),
    Finished,
    End(Reason),
    /// The list begins from the start once more.
    Anew,
    /// To [`Want::Files`]: this device can do that.
    Ready,
    /// So much of the file is there; to be continued from this place.
    At(u64),
    /// The file is in its place.
    Kept,
    /// There is no such file, but the next one may come.
    Left(Reason),
    /// Several [`Item`]s. [`Reply::Finished`] says that these were all.
    Items(&'a [u8]),
    /// So long is the file. Pieces follow, and [`Reply::Sum`] or
    /// [`Reply::Left`] ends them.
    Size(u64),
    Piece(&'a [u8]),
    /// SHA-256 of all that was read.
    Sum([u8; SUM]),
}

/// Pairs of an id and a counter, eight bytes each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ids<'a>(pub &'a [u8]);

impl Ids<'_> {
    pub fn iter(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        self.0.as_chunks::<8>().0.iter().map(|b| {
            let (id, change) = b.split_at(4);
            let n = |b: &[u8]| b.try_into().map_or(0, u32::from_le_bytes);
            (n(id), n(change))
        })
    }
}

fn number(i: &mut In) -> Option<u32> {
    i.bytes(4)?.try_into().ok().map(u32::from_le_bytes)
}

fn long(i: &mut In) -> Option<u64> {
    i.bytes(8)?.try_into().ok().map(u64::from_le_bytes)
}

/// All the rest. A name that is not whole would be another one.
fn words<'a>(i: &In<'a>) -> Option<&'a str> {
    core::str::from_utf8(i.0).ok()
}

fn put_names(o: &mut Out, n: &Names) -> Result<(), NoSpace> {
    o.bytes(n.folder.as_bytes())?;
    o.byte(0)?;
    o.bytes(n.names.as_bytes())
}

fn get_names<'a>(i: &In<'a>) -> Option<Names<'a>> {
    let (folder, names) = words(i)?.split_once('\0')?;
    Some(Names { folder, names })
}

fn put_record(o: &mut Out, r: &Record) -> Result<(), NoSpace> {
    for n in [r.id, r.change, r.modified] {
        o.bytes(&n.to_le_bytes())?;
    }
    o.bytes(&[r.class.kind.0, r.class.category, r.class.private.into()])?;
    o.bytes(r.content)
}

fn get_record<'a>(i: &mut In<'a>) -> Option<Record<'a>> {
    let [id, change, modified] = [number(i)?, number(i)?, number(i)?];
    let class = Class { kind: Kind(i.byte()?), category: i.byte()?, private: i.byte()? != 0 };
    (class.kind.0 < 8).then_some(Record { id, change, modified, class, content: core::mem::take(&mut i.0) })
}

fn put_room(o: &mut Out, r: &Room) -> Result<(), NoSpace> {
    [r.bytes, r.records, r.names].into_iter().try_for_each(|n| o.uint(n))
}

fn get_room(i: &mut In) -> Option<Room> {
    Some(Room { bytes: i.uint()?, records: i.uint()?, names: i.uint()? })
}

impl<'a> Request<'a> {
    /// Returns the length.
    pub fn write(&self, to: &mut [u8]) -> Result<usize, NoSpace> {
        let mut o = Out::new(to);
        match self {
            Request::Start { want, computer, replica, name } => {
                o.bytes(&[1, *want as u8, *replica])?;
                o.bytes(computer)?;
                o.bytes(name.as_str().as_bytes())?;
            }
            Request::List => o.byte(2)?,
            Request::Get(ids) => {
                o.byte(3)?;
                o.bytes(ids.0)?;
            }
            Request::Propose(c) => {
                o.byte(4)?;
                for k in &c.kinds {
                    [k.new, k.changed, k.open, k.delete, k.get].into_iter().try_for_each(|n| o.uint(n))?;
                }
                put_room(&mut o, &c.room)?;
                put_room(&mut o, &c.old)?;
            }
            Request::Put(r) => {
                o.byte(5)?;
                put_record(&mut o, r)?;
            }
            Request::Delete(ids) => {
                o.byte(6)?;
                o.bytes(ids.0)?;
            }
            Request::Finish { seen } => {
                o.byte(7)?;
                o.bytes(&seen.to_le_bytes())?;
            }
            Request::Offer(Offer { count, bytes, folder, replace }) => {
                o.byte(if replace.is_some() { 12 } else { 8 })?;
                o.bytes(&count.to_le_bytes())?;
                o.bytes(&bytes.to_le_bytes())?;
                match replace {
                    Some(names) => put_names(&mut o, &Names { folder, names })?,
                    None => o.bytes(folder.as_bytes())?,
                }
            }
            Request::File { size, sum, name } => {
                o.byte(9)?;
                o.bytes(&size.to_le_bytes())?;
                o.bytes(sum)?;
                o.bytes(name.as_bytes())?;
            }
            Request::Piece(b) => {
                o.byte(10)?;
                o.bytes(b)?;
            }
            Request::Enough => o.byte(11)?,
            Request::Look(folder) => {
                o.byte(13)?;
                o.bytes(folder.as_bytes())?;
            }
            Request::Fetch(names) => {
                o.byte(14)?;
                put_names(&mut o, names)?;
            }
            Request::Open(name) => {
                o.byte(15)?;
                o.bytes(name.as_bytes())?;
            }
        }
        Ok(o.len())
    }

    pub fn read(text: &'a [u8]) -> Option<Self> {
        let mut i = In(text);
        Some(match i.byte()? {
            1 => {
                let want = i.byte()?;
                let all = [Want::Pair, Want::Sync, Want::Restore, Want::Unpair, Want::Files, Want::Fetch];
                let want = all.into_iter().find(|w| *w as u8 == want).unwrap_or(Want::Other);
                let replica = i.byte()?;
                let computer = i.bytes(COMPUTER)?.try_into().ok()?;
                Request::Start { want, computer, replica, name: Name::new(hand_pim::wire::text(i.0)) }
            }
            2 => Request::List,
            3 => Request::Get(Ids(i.0)),
            4 => {
                let mut c = Changes::default();
                for k in &mut c.kinds {
                    let mut n = || i.uint();
                    *k = Count { new: n()?, changed: n()?, open: n()?, delete: n()?, get: n()? };
                }
                (c.room, c.old) = (get_room(&mut i)?, get_room(&mut i)?);
                Request::Propose(c)
            }
            5 => Request::Put(get_record(&mut i)?),
            6 => Request::Delete(Ids(i.0)),
            7 => Request::Finish { seen: number(&mut i)? },
            8 => {
                let (count, bytes) = (number(&mut i)?, long(&mut i)?);
                Request::Offer(Offer { count, bytes, folder: words(&i)?, replace: None })
            }
            9 => Request::File { size: long(&mut i)?, sum: i.bytes(SUM)?.try_into().ok()?, name: words(&i)? },
            10 => Request::Piece(i.0),
            11 => Request::Enough,
            12 => {
                let (count, bytes, names) = (number(&mut i)?, long(&mut i)?, get_names(&i)?);
                Request::Offer(Offer { count, bytes, folder: names.folder, replace: Some(names.names) })
            }
            13 => Request::Look(words(&i)?),
            14 => Request::Fetch(get_names(&i)?),
            15 => Request::Open(words(&i)?),
            _ => return None,
        })
    }
}

impl<'a> Reply<'a> {
    pub fn write(&self, to: &mut [u8]) -> Result<usize, NoSpace> {
        let mut o = Out::new(to);
        match self {
            Reply::Started(s) => {
                o.bytes(&[1, s.private.into(), s.replica])?;
                put_rule(&mut o, &s.zone)?;
            }
            Reply::Entries(e) => {
                o.byte(2)?;
                o.bytes(e)?;
            }
            Reply::Listed { left_out, change } => {
                o.bytes(&[3, (*left_out).into()])?;
                o.bytes(&change.to_le_bytes())?;
            }
            Reply::Record(r) => {
                o.byte(4)?;
                put_record(&mut o, r)?;
            }
            Reply::Gone(id) => {
                o.byte(5)?;
                o.bytes(&id.to_le_bytes())?;
            }
            Reply::Agreed(kinds) => o.bytes(&[6, *kinds])?,
            Reply::Full(room, trash) => {
                o.byte(7)?;
                put_room(&mut o, room)?;
                o.uint(*trash)?;
            }
            Reply::Stored { id, change } => {
                o.byte(8)?;
                o.bytes(&id.to_le_bytes())?;
                o.bytes(&change.to_le_bytes())?;
            }
            Reply::Deleted(ids) => {
                o.byte(9)?;
                o.bytes(ids.0)?;
            }
            Reply::Finished => o.byte(10)?,
            Reply::End(why) => o.bytes(&[11, *why as u8])?,
            Reply::Anew => o.byte(12)?,
            Reply::Ready => o.byte(13)?,
            Reply::At(place) => {
                o.byte(14)?;
                o.bytes(&place.to_le_bytes())?;
            }
            Reply::Kept => o.byte(15)?,
            Reply::Left(why) => o.bytes(&[16, *why as u8])?,
            Reply::Items(b) => {
                o.byte(17)?;
                o.bytes(b)?;
            }
            Reply::Size(size) => {
                o.byte(18)?;
                o.bytes(&size.to_le_bytes())?;
            }
            Reply::Piece(b) => {
                o.byte(19)?;
                o.bytes(b)?;
            }
            Reply::Sum(sum) => {
                o.byte(20)?;
                o.bytes(sum)?;
            }
        }
        Ok(o.len())
    }

    pub fn read(text: &'a [u8]) -> Option<Self> {
        let mut i = In(text);
        Some(match i.byte()? {
            1 => Reply::Started(Started { private: i.byte()? != 0, replica: i.byte()?, zone: get_rule(&mut i)? }),
            2 => Reply::Entries(i.0),
            3 => Reply::Listed { left_out: i.byte()? != 0, change: number(&mut i)? },
            4 => Reply::Record(get_record(&mut i)?),
            5 => Reply::Gone(number(&mut i)?),
            6 => Reply::Agreed(i.byte()?),
            7 => Reply::Full(get_room(&mut i)?, i.uint()?),
            8 => Reply::Stored { id: number(&mut i)?, change: number(&mut i)? },
            9 => Reply::Deleted(Ids(i.0)),
            10 => Reply::Finished,
            11 => Reply::End(Reason::of(i.byte()?)),
            12 => Reply::Anew,
            13 => Reply::Ready,
            14 => Reply::At(long(&mut i)?),
            15 => Reply::Kept,
            16 => Reply::Left(Reason::of(i.byte()?)),
            17 => Reply::Items(i.0),
            18 => Reply::Size(long(&mut i)?),
            19 => Reply::Piece(i.0),
            20 => Reply::Sum(i.bytes(SUM)?.try_into().ok()?),
            _ => return None,
        })
    }
}

impl Entry {
    pub(crate) fn write(&self, o: &mut Out) -> Result<(), NoSpace> {
        o.bytes(&self.id.to_le_bytes())?;
        o.bytes(&self.change.to_le_bytes())?;
        o.byte(self.kind.0 | u8::from(self.deleted) << 7 | u8::from(self.private) << 6)?;
        o.bytes(&self.digest.to_le_bytes())
    }

    pub(crate) fn read(b: &[u8; ENTRY]) -> Option<Self> {
        let mut i = In(b);
        let (id, change, kind) = (number(&mut i)?, number(&mut i)?, i.byte()?);
        let digest = i.bytes(8)?.try_into().map(u64::from_le_bytes).ok()?;
        let (deleted, private) = (kind & 0x80 != 0, kind & 0x40 != 0);
        Some(Entry { id, change, kind: Kind(kind & 0x3f), deleted, private, digest })
    }
}
