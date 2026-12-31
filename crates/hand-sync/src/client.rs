//! The computer's side of a session. One method for each thing to ask; the
//! order is `list`, `get`, `propose`, `put` and `delete`, `finish`. Leaving
//! out the last ones changes nothing on the device.

use crate::cpace::{POINT, RUN};
use crate::device::{AHEAD, ANEW, ASKED, DELETED, FIRST};
use crate::link::{Kind as Frame, Link, Memory, PLAIN};
use crate::message::{
    COMPUTER, Changes, ENTRY, Entry, Ids, Item, Names, Offer, PIECE, Record, Reply, Request, Started, Want,
};
use crate::noise::{self, ANSWER, HELLO, Key, RANDOM};
use crate::partners::{agree, half};
use crate::{Error, Name, Reason, VERSION, VERSION_NAME};
use embedded_io_async::{Read, Write};
use hand_pim::wire::In;

/// Who the computer is. It chooses `computer` once, at random, and keeps it.
#[derive(Clone, Copy, Debug)]
pub struct New {
    pub computer: [u8; COMPUTER],
    pub name: Name,
    /// The number it had with this device before, or 0.
    pub replica: u8,
}

/// What pairing gives. Keep the key secret.
pub struct Paired {
    pub key: Key,
    pub replica: u8,
}

/// The end of the device's list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listed {
    /// Private records that the owner keeps back, or damaged ones: what is
    /// not on the list may still exist.
    pub left_out: bool,
    /// To be given to [`Client::finish`].
    pub change: u32,
}

pub struct Client<'m, S> {
    link: Link<S>,
    memory: &'m mut Memory,
}

/// Become a partner with the code that the device shows.
pub async fn pair<S: Read + Write>(
    stream: S,
    code: &str,
    me: &New,
    random: &[u8; RUN + 64 + RANDOM],
    memory: &mut Memory,
) -> Result<Paired, Error> {
    let mut link = Link::new(stream);
    let (run, rest) = random.split_first_chunk::<RUN>().ok_or(Error::Broken)?;
    let (secret, rest) = rest.split_first_chunk::<64>().ok_or(Error::Broken)?;
    let ours = half(code.as_bytes().get(..code.len().min(64)).unwrap_or(&[]), run, secret);
    let mut body = [VERSION; 1 + RUN + POINT];
    body[1..1 + RUN].copy_from_slice(run);
    body[1 + RUN..].copy_from_slice(&ours.public);
    link.plain(Frame::Pair, &body).await?;
    let (kind, theirs) = link.receive_plain(memory, PLAIN).await?;
    let theirs: [u8; POINT] = theirs.try_into().map_err(|_| Error::Broken)?;
    if kind != Frame::Half {
        return Err(Error::Broken);
    }
    let key = agree(&ours, run, &theirs, true).ok_or(Error::Broken)?;
    let random = rest.try_into().map_err(|_| Error::Broken)?;
    // With another code the device cannot read this, and says so.
    let (_, key, started) = Client::start(link, &key, me, Want::Pair, random, memory).await?;
    Ok(Paired { key, replica: started.replica })
}

impl<'m, S: Read + Write> Client<'m, S> {
    /// Begin a session. Returns when the owner has agreed on the device,
    /// which may take a while. `random` must be new each time.
    pub async fn open(
        stream: S,
        key: &Key,
        me: &New,
        restore: bool,
        random: &[u8; RANDOM],
        memory: &'m mut Memory,
    ) -> Result<(Self, Started), Error> {
        let want = if restore { Want::Restore } else { Want::Sync };
        let (client, _, started) = Self::start(Link::new(stream), key, me, want, random, memory).await?;
        Ok((client, started))
    }

    /// Tell the device to forget this computer.
    pub async fn unpair(
        stream: S,
        key: &Key,
        me: &New,
        random: &[u8; RANDOM],
        memory: &'m mut Memory,
    ) -> Result<(), Error> {
        let (mut c, _) = Self::handshake(Link::new(stream), key, random, memory).await?;
        c.ask(&start(me, Want::Unpair)).await?;
        match c.reply().await? {
            Reply::Finished => Ok(()),
            _ => Err(Error::Broken),
        }
    }

    async fn handshake(
        mut link: Link<S>,
        key: &Key,
        random: &[u8; RANDOM],
        memory: &'m mut Memory,
    ) -> Result<(Self, Key), Error> {
        let mut first = [0; HELLO];
        let begun = noise::begin(key, VERSION_NAME, random, &mut first).ok_or(Error::Broken)?;
        let (start, rest) = first.split_at(FIRST);
        let mut body = [VERSION; 1 + FIRST];
        body[1..].copy_from_slice(start);
        link.plain(Frame::Hello, &body).await?;
        // One of another version says so here.
        let (kind, _) = link.receive_plain(memory, PLAIN).await?;
        if kind != Frame::More {
            return Err(Error::Broken);
        }
        memory.text()[..rest.len()].copy_from_slice(rest);
        link.plain_text(memory, Frame::Rest, rest.len()).await?;
        let (kind, answer) = link.receive_plain(memory, ANSWER).await?;
        let mut answer: [u8; ANSWER] = answer.try_into().map_err(|_| Error::Broken)?;
        // Without our key the device could not answer.
        let keys = begun.finish(&mut answer).filter(|_| kind == Frame::Answer).ok_or(Error::Broken)?;
        link.encrypt(keys.send, keys.receive);
        Ok((Client { link, memory }, keys.lasting))
    }

    async fn start(
        link: Link<S>,
        key: &Key,
        me: &New,
        want: Want,
        random: &[u8; RANDOM],
        memory: &'m mut Memory,
    ) -> Result<(Self, Key, Started), Error> {
        let (mut c, lasting) = Self::handshake(link, key, random, memory).await?;
        c.ask(&start(me, want)).await?;
        match c.reply().await? {
            Reply::Started(s) => Ok((c, lasting, s)),
            _ => Err(Error::Broken),
        }
    }

    /// A session about files, which has nothing to do with the store.
    async fn enter(
        stream: S,
        key: &Key,
        me: &New,
        want: Want,
        random: &[u8; RANDOM],
        memory: &'m mut Memory,
    ) -> Result<Self, Error> {
        let (mut c, _) = Self::handshake(Link::new(stream), key, random, memory).await?;
        c.ask(&start(me, want)).await?;
        match c.reply().await {
            Ok(Reply::Ready) => Ok(c),
            Ok(_) => Err(Error::Broken),
            // The first ones only hang up.
            Err(Error::Cut) => Err(Error::Ended(Reason::Other)),
            Err(e) => Err(e),
        }
    }

    async fn enough(mut self) -> Result<(), Error> {
        self.ask(&Request::Enough).await?;
        match self.reply().await? {
            Reply::Finished => Ok(()),
            _ => Err(Error::Broken),
        }
    }

    async fn ask(&mut self, r: &Request<'_>) -> Result<(), Error> {
        let len = r.write(self.memory.text()).map_err(|_| Error::Broken)?;
        self.link.send(self.memory, len).await
    }

    async fn reply(&mut self) -> Result<Reply<'_>, Error> {
        let len = self.link.receive(self.memory).await?;
        match Reply::read(&self.memory.text()[..len]) {
            Some(Reply::End(why)) => Err(Error::Ended(why)),
            Some(Reply::Full(missing, trash)) => Err(Error::Full { missing, trash }),
            r => r.ok_or(Error::Broken),
        }
    }

    /// All records that the device shows, in no order. An id may come twice
    /// if the owner is working on it; the later one counts. A list may begin
    /// anew for the same reason, a few times: then `each` gets `None`, and
    /// what it got before does not count any more. A device that does not come to
    /// an end even so is none of ours: after [`Client::MOST`] lines without
    /// that it is [`Error::Broken`].
    pub async fn list(&mut self, mut each: impl FnMut(Option<Entry>)) -> Result<Listed, Error> {
        self.ask(&Request::List).await?;
        let (mut left, mut anew) = (Self::MOST, 0);
        loop {
            match self.reply().await? {
                Reply::Entries(e) => {
                    let lines = e.as_chunks::<ENTRY>().0;
                    // An empty message would be one that never counts.
                    left = left.checked_sub(lines.len().max(1)).ok_or(Error::Broken)?;
                    lines.iter().filter_map(Entry::read).for_each(|e| each(Some(e)));
                }
                Reply::Anew => {
                    anew += 1;
                    if anew > ANEW {
                        return Err(Error::Ended(Reason::Busy));
                    }
                    left = Self::MOST;
                    each(None);
                }
                Reply::Listed { left_out, change } => return Ok(Listed { left_out, change }),
                _ => return Err(Error::Broken),
            }
        }
    }

    /// Fetch records. `each` gets the id, and the record if there is one
    /// that may be shown.
    pub async fn get(&mut self, ids: &[u32], mut each: impl FnMut(u32, Option<Record<'_>>)) -> Result<(), Error> {
        for ids in ids.chunks(ASKED) {
            let mut b = [0; 8 * ASKED];
            let n = pairs(&mut b, ids.iter().map(|id| (*id, 0)));
            self.ask(&Request::Get(Ids(&b[..n]))).await?;
            for id in ids {
                match self.reply().await? {
                    Reply::Record(r) if r.id == *id => each(*id, Some(r)),
                    Reply::Gone(gone) if gone == *id => each(*id, None),
                    _ => return Err(Error::Broken),
                }
            }
        }
        Ok(())
    }

    /// The computer has something else to do for a while, and is not gone: the
    /// device begins to wait anew. It has no answer to this, which is a
    /// request for no records at all; devices of every version take it. Only
    /// between two requests, not more than once a second, and only if
    /// something was done since the last time: one that hangs must not keep
    /// the device.
    pub async fn still_here(&mut self) -> Result<(), Error> {
        self.ask(&Request::Get(Ids(&[]))).await
    }

    /// Show the owner what is about to change. Returns the kinds agreed to,
    /// as bits. If there is no room for all of it, nothing has happened.
    pub async fn propose(&mut self, changes: &Changes) -> Result<u8, Error> {
        self.ask(&Request::Propose(*changes)).await?;
        match self.reply().await? {
            Reply::Agreed(kinds) => Ok(kinds),
            _ => Err(Error::Broken),
        }
    }

    /// Send a record; `change` in it is the counter of the version that it
    /// replaces. [`Client::stored`] must follow once for each, but up to
    /// [`Client::AHEAD`] may be sent before it.
    pub async fn put(&mut self, r: &Record<'_>) -> Result<(), Error> {
        self.ask(&Request::Put(*r)).await
    }

    /// So few that their answers fit into any buffer on the way: otherwise
    /// both sides could wait for each other.
    pub const AHEAD: usize = 16;

    /// The new counter of the next record sent, or `None` if it was not
    /// stored because the device has another version by now.
    pub async fn stored(&mut self, id: u32) -> Result<Option<u32>, Error> {
        match self.reply().await? {
            Reply::Stored { id: got, change } if got == id => Ok((change != 0).then_some(change)),
            _ => Err(Error::Broken),
        }
    }

    /// Move records to the device's trash, the others along with the first:
    /// all of them or none. At most [`Client::TOGETHER`]. `each` gets the id
    /// and the new counter, or `None` as for [`Client::stored`].
    pub async fn delete(&mut self, ids: &[(u32, u32)], mut each: impl FnMut(u32, Option<u32>)) -> Result<(), Error> {
        if ids.len() > DELETED {
            return Err(Error::Broken);
        }
        let mut b = [0; 8 * DELETED];
        let n = pairs(&mut b, ids.iter().copied());
        self.ask(&Request::Delete(Ids(&b[..n]))).await?;
        match self.reply().await? {
            Reply::Deleted(done) if done.iter().map(|d| d.0).eq(ids.iter().map(|d| d.0)) => {
                done.iter().for_each(|(id, change)| each(id, (change != 0).then_some(change)));
                Ok(())
            }
            _ => Err(Error::Broken),
        }
    }

    pub const TOGETHER: usize = DELETED;

    /// No device has more records: it counts them with 16 bits.
    pub const MOST: usize = 1 << 16;

    /// The end. With the counter from [`Listed`], the device takes everything
    /// up to it as safe here, and may drop its marks of deleted records; with
    /// 0 nothing is noted.
    pub async fn finish(mut self, seen: u32) -> Result<(), Error> {
        self.ask(&Request::Finish { seen }).await?;
        match self.reply().await? {
            Reply::Finished => Ok(()),
            _ => Err(Error::Broken),
        }
    }
}

/// Where a file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// So much of it is on the device; go on from there.
    At(u64),
    /// All of it, and in its place.
    Kept,
    /// It is not there, but the next one may come.
    Left(Reason),
}

/// The computer's side of a session that puts files onto the card: `offer`,
/// then for each file `file`, and `piece` and `way` until it is there, then
/// `finish`.
pub struct Files<'m, S>(Client<'m, S>);

impl<'m, S: Read + Write> Files<'m, S> {
    /// Pieces that may be sent before [`Files::way`] is called for the first.
    pub const AHEAD: usize = AHEAD;

    /// [`Reason::Other`] if the device is too old for this.
    pub async fn open(
        stream: S,
        key: &Key,
        me: &New,
        random: &[u8; RANDOM],
        memory: &'m mut Memory,
    ) -> Result<Self, Error> {
        Client::enter(stream, key, me, Want::Files, random, memory).await.map(Files)
    }

    /// Returns when the owner has agreed, which may take a while.
    pub async fn offer(&mut self, files: &Offer<'_>) -> Result<(), Error> {
        self.0.ask(&Request::Offer(*files)).await?;
        match self.0.reply().await? {
            Reply::Ready => Ok(()),
            _ => Err(Error::Broken),
        }
    }

    /// The next file, with the SHA-256 of all of it. At least one piece must
    /// follow, also of an empty file, unless it is [`Way::Left`].
    pub async fn file(&mut self, name: &str, size: u64, sum: &[u8; 32]) -> Result<Way, Error> {
        self.0.ask(&Request::File { size, sum: *sum, name }).await?;
        match self.way().await? {
            Way::At(place) if place > size => Err(Error::Broken),
            Way::Kept => Err(Error::Broken),
            way => Ok(way),
        }
    }

    /// At most [`PIECE`] bytes. [`Files::way`] must follow once for each.
    pub async fn piece(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if bytes.len() > PIECE {
            return Err(Error::Broken);
        }
        match self.0.ask(&Request::Piece(bytes)).await {
            // The device may have said why before it hung up.
            Err(Error::Cut) => loop {
                self.way().await?;
            },
            r => r,
        }
    }

    /// The answer to a piece.
    pub async fn way(&mut self) -> Result<Way, Error> {
        match self.0.reply().await? {
            Reply::At(place) => Ok(Way::At(place)),
            Reply::Kept => Ok(Way::Kept),
            Reply::Left(why) => Ok(Way::Left(why)),
            _ => Err(Error::Broken),
        }
    }

    pub async fn finish(self) -> Result<(), Error> {
        self.0.enough().await
    }
}

/// What comes of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next<'a> {
    Piece(&'a [u8]),
    /// That was all, and this is its SHA-256.
    End([u8; 32]),
    /// The rest cannot be had, but another file may.
    Left(Reason),
}

/// The computer's side of a session that takes files from the card: `list`,
/// or `want` and then for each file `file`, and `next` until its end.
pub struct Fetch<'m, S>(Client<'m, S>);

impl<'m, S: Read + Write> Fetch<'m, S> {
    /// [`Reason::Other`] if the device is too old for this.
    pub async fn open(
        stream: S,
        key: &Key,
        me: &New,
        random: &[u8; RANDOM],
        memory: &'m mut Memory,
    ) -> Result<Self, Error> {
        Client::enter(stream, key, me, Want::Fetch, random, memory).await.map(Fetch)
    }

    /// What is in this folder of the card, in no order, once the owner has
    /// agreed. A device that goes on for ever is none of ours: more than
    /// [`Client::MOST`] things are [`Error::Broken`].
    pub async fn list(&mut self, folder: &str, mut each: impl FnMut(Item<'_>)) -> Result<(), Error> {
        self.0.ask(&Request::Look(folder)).await?;
        let mut left = Client::<S>::MOST;
        loop {
            match self.0.reply().await? {
                Reply::Items(b) if !b.is_empty() => {
                    let mut i = In(b);
                    while !i.0.is_empty() {
                        left = left.checked_sub(1).ok_or(Error::Broken)?;
                        each(Item::read(&mut i).ok_or(Error::Broken)?);
                    }
                }
                Reply::Finished => return Ok(()),
                _ => return Err(Error::Broken),
            }
        }
    }

    /// Returns when the owner has agreed to these. Not more of them can be had,
    /// and not more bytes than the owner has read in the question. What was
    /// asked for before cannot be had any more.
    pub async fn want(&mut self, names: &Names<'_>) -> Result<(), Error> {
        self.0.ask(&Request::Fetch(*names)).await?;
        match self.0.reply().await? {
            Reply::Ready => Ok(()),
            _ => Err(Error::Broken),
        }
    }

    /// One of them: its size, or why it cannot be had.
    pub async fn file(&mut self, name: &str) -> Result<Result<u64, Reason>, Error> {
        self.0.ask(&Request::Open(name)).await?;
        match self.0.reply().await? {
            Reply::Size(size) => Ok(Ok(size)),
            Reply::Left(why) => Ok(Err(why)),
            _ => Err(Error::Broken),
        }
    }

    /// Whether the pieces add up to the size, and to the sum, is for the
    /// caller to see.
    pub async fn next(&mut self) -> Result<Next<'_>, Error> {
        match self.0.reply().await? {
            // Else it might never come to an end.
            Reply::Piece(b) if !b.is_empty() => Ok(Next::Piece(b)),
            Reply::Sum(sum) => Ok(Next::End(sum)),
            Reply::Left(why) => Ok(Next::Left(why)),
            _ => Err(Error::Broken),
        }
    }

    pub async fn finish(self) -> Result<(), Error> {
        self.0.enough().await
    }
}

impl<S> Drop for Client<'_, S> {
    fn drop(&mut self) {
        self.memory.wipe();
    }
}

fn start(me: &New, want: Want) -> Request<'static> {
    Request::Start { want, computer: me.computer, replica: me.replica, name: me.name }
}

fn pairs(to: &mut [u8], ids: impl Iterator<Item = (u32, u32)>) -> usize {
    let mut n = 0;
    for ((id, change), to) in ids.zip(to.as_chunks_mut::<8>().0) {
        let (a, b) = to.split_at_mut(4);
        a.copy_from_slice(&id.to_le_bytes());
        b.copy_from_slice(&change.to_le_bytes());
        n += 8;
    }
    n
}

const _: () = assert!(Reason::Other as u8 == 255);
