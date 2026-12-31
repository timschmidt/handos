//! The device's side: answers one computer until it is done.
//!
//! Everything is decided here, not by the computer: who may speak, whether
//! the store is open, what the owner has agreed to, and how much that was.

use crate::cpace::{POINT, RUN};
use crate::kem::{self, PUBLIC, SEALED};
use crate::link::{FRAME, Kind as Frame, Link, Memory, PLAIN};
use crate::message::{
    Changes, Count, ENTRY, Entry, Ids, KINDS, Names, Offer, PIECE, Record, Reply, Request, Started, Want,
};
use crate::noise::{self, ANSWER, HELLO, Key};
use crate::partners::{Pairing, Partner, Partners, agree, half};
use crate::{Error, Name, Reason, VERSION, VERSION_NAME, is_hidden};
use core::future::Future;
use embassy_futures::select::{Either, select};
use embedded_io_async::{Read, Write};
use embedded_storage_async::nor_flash::NorFlash;
use hand_pim::record::{Contact, Event, Kind, Note, Task as ToDo};
use hand_pim::store::{self, Class, Env, FIRST_ID, LAST_IN_RANGE, Room, Store, is_category};
use hand_pim::sync::{Digest, travels};
use hand_pim::wire::Out;
use hand_pim::zone::ZoneRule;
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

/// Entries of the list that one job reads.
const LINES: usize = 32;
/// Records asked for at once.
pub(crate) const ASKED: usize = 64;
/// Deleted at once.
pub(crate) const DELETED: usize = 64;
/// So much of the handshake's first message comes with the version. The message
/// for pairing has the same length.
pub(crate) const FIRST: usize = RUN + POINT;
/// Pieces of a file that may be sent before the answer to the first is read.
pub(crate) const AHEAD: usize = 8;
/// What one session may ask for. A computer that behaves lists once and asks
/// once, and there are not more records than the store can count.
const LISTS: u32 = 4;
const QUESTIONS: u32 = 8;
const RECORDS: u32 = 1 << 17;
/// So many seconds: the owner's yes is not for ever.
const LONGEST: u32 = 60 * 60;
/// So many times a list begins anew because records have changed their places.
pub(crate) const ANEW: u8 = 8;
/// Longest name of a category.
const CATEGORY_NAME: usize = 100;

/// What the session needs from the rest of the system.
///
/// While the owner is asked, the computer may go away; the future is dropped
/// then, and the question should leave the screen.
#[allow(async_fn_in_trait, reason = "used with one executor")]
pub trait Host {
    /// Call [`Job::run`] with the record store. A job is short: at most 32
    /// records read, or one written. Return without it if the store cannot be
    /// had now, or if the device is locked in a way that the store does not
    /// know; that ends the session.
    ///
    /// A job that was begun has to run to its end, even if the session is
    /// dropped meanwhile; so do not wait between store and network here.
    async fn run(&mut self, job: &mut Job<'_>);

    /// From the hardware generator.
    fn random(&mut self, out: &mut [u8]);

    /// [`encapsulate`](crate::encapsulate), once at the beginning of a session.
    /// It wants 27 KB of stack and, by a guess, a few hundredths of a second: a
    /// device lets another thread do it, and wipes what that leaves. `None` if
    /// nobody can now, or if this is no key.
    async fn encapsulate(
        &mut self,
        public: &[u8; PUBLIC],
        random: &[u8; 32],
        sealed: &mut [u8; SEALED],
    ) -> Option<Key> {
        kem::encapsulate(public, random, sealed)
    }

    /// The owner's time zone.
    fn zone(&mut self) -> ZoneRule;

    /// Seconds since any moment, such as the start; must never go back. A
    /// session ends after an hour.
    fn uptime(&mut self) -> u32;

    /// The page that shows a code, while it is open. After a session that
    /// ended with [`Reason::WrongCode`], advise the owner to close it: see
    /// the head of this crate.
    fn pairing(&mut self) -> Option<&mut Pairing>;

    /// Ask the owner whether this computer may read the records now, and
    /// whether the private ones too. If the owner has opened the page for it,
    /// that is an answer already. The name is the one from the pairing.
    async fn connect(&mut self, who: &Partner, restore: bool) -> Consent;

    /// Show what is about to change and ask. Returns the kinds agreed to, bit
    /// `i` for `changes.kinds[i]`; 0 for none. The names of categories (bit 0)
    /// go along with the others.
    async fn agree(&mut self, who: &Partner, what: &Question<'_>) -> Result<u8, Reason>;

    /// Returns when the other side has kept the session waiting too long; 60
    /// seconds are good.
    async fn patience(&mut self);

    /// So many records were written and deleted in this session so far. Called
    /// after each job that has changed something, before anything is awaited.
    /// If the session then does not end with [`Ok`], or is dropped, tell the
    /// owner that only part of what was agreed to was done.
    fn changed(&mut self, _written: u32, _deleted: u32) {}

    /// Ask the owner whether these files may come onto the card, and how many
    /// others would be replaced. What cannot be anyway, for want of a card or of
    /// room, needs no question. A device without a card has none of what
    /// follows.
    async fn offered(&mut self, _who: &Partner, _files: &Offer<'_>) -> Result<(), Reason> {
        Err(Reason::Other)
    }

    /// A file with this name begins, in the folder that was agreed to. Nothing
    /// of an earlier one that did not come to its end may be in the way.
    async fn begin(&mut self, _name: &str, _size: u64) -> Result<(), Reason> {
        Err(Reason::Other)
    }

    /// The next piece of it, which is on the card or fails before this
    /// returns. Not more come than was said.
    async fn piece(&mut self, _bytes: &[u8]) -> Result<(), Reason> {
        Err(Reason::Other)
    }

    /// All of it came, and it is what the computer has (`good`), or not. Only
    /// now may it show up among the owner's files.
    async fn end(&mut self, _good: bool) -> Result<(), Reason> {
        Err(Reason::Other)
    }

    /// Ask the owner whether this computer may see what is in a folder.
    /// [`Host::items`] follows.
    async fn look(&mut self, _who: &Partner, _folder: &str) -> Result<(), Reason> {
        Err(Reason::Other)
    }

    /// The next [`Item`](crate::Item)s of it, as many as there is room for;
    /// 0 bytes at its end.
    async fn items(&mut self, _to: &mut [u8]) -> Result<usize, Reason> {
        Err(Reason::Other)
    }

    /// Ask the owner whether this computer may read these files, and return how
    /// many bytes the question has named. That some of them are not there is not
    /// said before the owner has agreed.
    async fn wanted(&mut self, _who: &Partner, _files: &Names<'_>) -> Result<u64, Reason> {
        Err(Reason::Other)
    }

    /// A file of the folder that was agreed to, and its size. No other one is
    /// being read any more.
    async fn open(&mut self, _name: &str) -> Result<u64, Reason> {
        Err(Reason::Other)
    }

    /// The next piece of it, not longer than `to`; 0 bytes at its end.
    async fn read(&mut self, _to: &mut [u8]) -> Result<usize, Reason> {
        Err(Reason::Other)
    }
}

/// What the owner is asked before anything is changed. New, changed, made
/// public and deleted must all be on the screen, each by itself: a computer in
/// the wrong hands could empty every record and call it changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Question<'a> {
    pub changes: &'a Changes,
    /// A backup is put back.
    pub restore: bool,
    /// What is replaced goes to the trash. `false`: there is no room for
    /// that, and the old versions are lost; say so if anything is changed.
    pub keeps_old: bool,
}

/// The owner's answer to [`Host::connect`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Consent {
    No,
    /// Nobody has answered.
    NoAnswer,
    /// The computer learns only that something was left out.
    WithoutPrivate,
    WithPrivate,
}

/// How a session ended well.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Done {
    /// There is a new partner.
    Paired(Name),
    Unpaired(Name),
    /// It has read, but changed nothing.
    Looked,
    Synced {
        written: u32,
        /// Names of categories too.
        deleted: u32,
    },
    /// Files came onto the card.
    Took {
        files: u32,
        bytes: u64,
    },
    /// Files, or the names of some, went to the computer.
    Gave {
        files: u32,
        bytes: u64,
    },
}

/// Clears the buffer whatever becomes of the session, also when it is dropped.
struct Clean<'m>(&'m mut Memory);

impl Drop for Clean<'_> {
    fn drop(&mut self) {
        self.0.wipe();
    }
}

/// Serve one computer. Returns when it is done or something has gone wrong;
/// call it again for the next one. It may be dropped at any time, which is
/// the same as pulling the cable.
pub async fn serve<S: Read + Write, H: Host>(stream: S, host: &mut H, memory: &mut Memory) -> Result<Done, Error> {
    let clean = Clean(memory);
    let memory = &mut *clean.0;
    let mut link = Link::new(stream);
    let end = talk(&mut link, host, memory).await;
    if let Err(Error::Ended(why)) = end {
        // If it does not arrive, the computer sees the end anyway.
        let tell = async {
            if link.is_encrypted() {
                let len = Reply::End(why).write(memory.text()).map_err(|_| Error::Broken)?;
                link.send(memory, len).await
            } else {
                link.plain(Frame::No, &[why as u8]).await
            }
        };
        _ = within(host, tell).await;
        // If pieces that nobody reads were still on their way, some networks
        // would throw away what we have just said.
        _ = within(host, link.pass_over()).await;
    }
    end
}

async fn within<T>(host: &mut impl Host, f: impl Future<Output = Result<T, Error>>) -> Result<T, Error> {
    match select(f, host.patience()).await {
        Either::First(r) => r,
        Either::Second(()) => Err(Error::Late),
    }
}

/// Do a job for somebody who is no partner yet, or for the session itself.
async fn job(host: &mut impl Host, memory: &mut Memory, task: Task<'_>) -> Result<Outcome, Error> {
    job_for(host, memory, task, None).await
}

async fn job_for(
    host: &mut impl Host,
    memory: &mut Memory,
    task: Task<'_>,
    rights: Option<&mut Rights>,
) -> Result<Outcome, Error> {
    let count = |r: &Option<&mut Rights>| r.as_ref().map_or((0, 0), |r| (r.written, r.deleted));
    let before = count(&rights);
    let mut job = Job { task, memory, rights, done: None };
    host.run(&mut job).await;
    let (now, done) = (count(&job.rights), job.done);
    if now != before {
        host.changed(now.0, now.1);
    }
    done.unwrap_or(Err(Reason::Busy)).map_err(Error::Ended)
}

impl From<store::Error> for Reason {
    fn from(e: store::Error) -> Self {
        match e {
            store::Error::Locked => Reason::Locked,
            store::Error::Malformed => Reason::NotAllowed,
            store::Error::Full(_) => Reason::Full,
            _ => Reason::Store,
        }
    }
}

async fn talk<S: Read + Write, H: Host>(link: &mut Link<S>, host: &mut H, memory: &mut Memory) -> Result<Done, Error> {
    // Who is it?
    let (mut frame, body) = within(host, link.receive_plain(memory, PLAIN)).await?;
    let mut body = copy(body)?;
    if body[0] != VERSION {
        return Err(Error::Ended(Reason::Version));
    }
    let mut partners = Partners::default();
    job(host, memory, Task::Load(&mut partners)).await?;
    let mut new = None;
    if frame == Frame::Pair {
        new = Some(exchange(link, host, &body).await?);
        let (kind, b) = within(host, link.receive_plain(memory, PLAIN)).await?;
        (frame, body) = (kind, copy(b)?);
    }
    if frame != Frame::Hello || body[0] != VERSION {
        return Err(Error::Broken);
    }
    within(host, link.plain(Frame::More, &[])).await?;
    let (kind, rest) = within(host, link.receive_plain(memory, HELLO - FIRST)).await?;
    if kind != Frame::Rest || rest.len() != HELLO - FIRST {
        return Err(Error::Broken);
    }
    memory.text().copy_within(..HELLO - FIRST, FIRST);
    memory.text()[..FIRST].copy_from_slice(&body[1..]);
    // What came, and beside it a copy to open: each key spoils one.
    let (first, copy) = memory.two().ok_or(Error::Broken)?;
    let mut try_key = |key: &Key| {
        copy.copy_from_slice(first);
        noise::hear(key, VERSION_NAME, copy)
    };
    let (who, heard) = match &new {
        Some(key) => (None, try_key(key).ok_or(Error::Ended(Reason::WrongCode))?),
        None => partners
            .iter()
            .find_map(|p| Some((Some(p.clone()), try_key(p.key())?)))
            .ok_or(Error::Ended(Reason::Unknown))?,
    };
    drop((partners, new));
    let lasting = respond(link, host, memory, heard).await?;

    // Only now is it certain that somebody is there who has the key.
    let len = hear(link, host, memory).await?;
    let start = Request::read(&memory.text()[..len]).ok_or(Error::Broken)?;
    let Request::Start { want, computer, replica, name } = start else { return Err(Error::Broken) };
    let who = match (who, want) {
        (None, Want::Pair) => {
            let mut me = Some(Partner::new(computer, lasting, name));
            job(host, memory, Task::Add(&mut me, replica)).await?;
            let me = me.ok_or(Error::Ended(Reason::TooMany))?;
            let start = Started { private: false, replica: me.replica, zone: host.zone() };
            answer(link, host, memory, &Reply::Started(start)).await?;
            return Ok(Done::Paired(me.name));
        }
        (Some(_), Want::Other) => return Err(Error::Ended(Reason::Other)),
        (Some(who), Want::Sync | Want::Restore | Want::Unpair | Want::Files | Want::Fetch)
            if who.computer == computer =>
        {
            who
        }
        _ => return Err(Error::Broken),
    };
    if want == Want::Unpair {
        job(host, memory, Task::Remove(who.computer)).await?;
        answer(link, host, memory, &Reply::Finished).await?;
        return Ok(Done::Unpaired(who.name));
    }
    if want == Want::Files {
        return files(link, host, memory, who).await;
    }
    if want == Want::Fetch {
        return fetch(link, host, memory, &who).await;
    }
    // What it calls itself now does not count: it could take another's name.
    let restore = want == Want::Restore;
    let consent = match select(host.connect(&who, restore), link.interrupted()).await {
        Either::First(c) => c,
        Either::Second(e) => return Err(e),
    };
    match consent {
        Consent::No => return Err(Error::Ended(Reason::Refused)),
        Consent::NoAnswer => return Err(Error::Ended(Reason::NoAnswer)),
        Consent::WithoutPrivate | Consent::WithPrivate => {}
    }
    let private = consent == Consent::WithPrivate;
    let replica = who.replica;
    let zone = host.zone();
    answer(link, host, memory, &Reply::Started(Started { private, replica, zone })).await?;
    let begun = host.uptime();
    let rights = Rights {
        who,
        checked: None,
        private,
        restore,
        keeps_old: false,
        allowed: [Count::default(); KINDS],
        written: 0,
        deleted: 0,
    };
    Session { link, host, memory, rights, begun, lists: 0, questions: 0, records: 0 }.serve().await
}

/// A file on its way.
struct Coming {
    left: u64,
    done: u64,
    sum: [u8; 32],
    so_far: Sha256,
}

/// The owner reads this and must be able to trust it.
fn can_be_shown(folder: &str) -> Result<(), Error> {
    let bad = folder.chars().any(|c| c.is_control() || is_hidden(c));
    if bad { Err(Error::Ended(Reason::Path)) } else { Ok(()) }
}

/// Takes files for the card. This has nothing to do with the store.
async fn files<S: Read + Write, H: Host>(
    link: &mut Link<S>,
    host: &mut H,
    memory: &mut Memory,
    who: Partner,
) -> Result<Done, Error> {
    answer(link, host, memory, &Reply::Ready).await?;
    let len = hear(link, host, memory).await?;
    let Some(Request::Offer(all)) = Request::read(&memory.text()[..len]) else { return Err(Error::Broken) };
    can_be_shown(all.folder)?;
    if all.replace.is_some_and(|names| names.split('\0').count() != all.count as usize) {
        return Err(Error::Broken);
    }
    let (mut count, mut bytes) = (all.count, all.bytes);
    match select(host.offered(&who, &all), link.interrupted()).await {
        Either::First(r) => r.map_err(Error::Ended)?,
        Either::Second(e) => return Err(e),
    }
    // It may take long, and nobody needs the key for it.
    drop(who);
    link.expect(AHEAD * (PIECE + 64));
    answer(link, host, memory, &Reply::Ready).await?;
    let (mut coming, mut took) = (None::<Coming>, (0, 0));
    loop {
        let len = hear(link, host, memory).await?;
        let reply = match (Request::read(&memory.text()[..len]).ok_or(Error::Broken)?, &mut coming) {
            (Request::File { size, sum, name }, None) => {
                // Not more than the owner has agreed to.
                let left = (count.checked_sub(1), bytes.checked_sub(size));
                let (Some(c), Some(b)) = left else { return Err(Error::Ended(Reason::NotAllowed)) };
                (count, bytes) = (c, b);
                match host.begin(name, size).await {
                    Ok(()) => {
                        coming = Some(Coming { left: size, done: 0, sum, so_far: Sha256::new() });
                        Reply::At(0)
                    }
                    Err(why) if why.is_of_one() => Reply::Left(why),
                    Err(why) => return Err(Error::Ended(why)),
                }
            }
            (Request::Piece(b), Some(f)) => {
                // An empty one is good only for the end of a file.
                let left = f.left.checked_sub(b.len() as u64).ok_or(Error::Broken)?;
                if b.len() > PIECE || b.is_empty() && left > 0 {
                    return Err(Error::Broken);
                }
                f.so_far.update(b);
                if !b.is_empty() {
                    host.piece(b).await.map_err(Error::Ended)?;
                }
                (f.left, f.done) = (left, f.done + b.len() as u64);
                if left > 0 {
                    Reply::At(f.done)
                } else {
                    let good = f.so_far.finalize_reset()[..] == f.sum;
                    let (size, end) = (f.done, host.end(good).await);
                    coming = None;
                    match end {
                        _ if !good => Reply::Left(Reason::Damaged),
                        Ok(()) => {
                            took = (took.0 + 1, took.1 + size);
                            Reply::Kept
                        }
                        Err(why) if why.is_of_one() => Reply::Left(why),
                        Err(why) => return Err(Error::Ended(why)),
                    }
                }
            }
            (Request::Enough, None) => {
                answer(link, host, memory, &Reply::Finished).await?;
                return Ok(Done::Took { files: took.0, bytes: took.1 });
            }
            _ => return Err(Error::Broken),
        };
        answer(link, host, memory, &reply).await?;
    }
}

/// Gives files of the card away, or shows what is there. Whoever is locked out
/// drops this, wherever it is.
async fn fetch<S: Read + Write, H: Host>(
    link: &mut Link<S>,
    host: &mut H,
    memory: &mut Memory,
    who: &Partner,
) -> Result<Done, Error> {
    answer(link, host, memory, &Reply::Ready).await?;
    let (mut questions, mut gave) = (0, (0u32, 0u64));
    // What is left of what the owner has agreed to.
    let mut allowed = (0u32, 0u64);
    loop {
        let len = hear(link, host, memory).await?;
        let (text, named) = memory.text_and_named();
        let request = Request::read(&text[..len]).ok_or(Error::Broken)?;
        if matches!(request, Request::Look(_) | Request::Fetch(_)) {
            // A yes was for the folder before: names that the owner lets a
            // computer see in the next one are not files that it may read.
            allowed = (0, 0);
            questions += 1;
            if questions > QUESTIONS {
                return Err(Error::Ended(Reason::TooLong));
            }
        }
        match request {
            Request::Look(folder) => {
                can_be_shown(folder)?;
                match select(host.look(who, folder), link.interrupted()).await {
                    Either::First(r) => r.map_err(Error::Ended)?,
                    Either::Second(e) => return Err(e),
                }
                loop {
                    // Also if it is not sent in the end.
                    memory.uses_all();
                    let n = host.items(&mut memory.text()[1..=PIECE]).await.map_err(Error::Ended)?;
                    if n == 0 {
                        break;
                    }
                    send_with(link, host, memory, &Reply::Items(&[]), n).await?;
                }
                answer(link, host, memory, &Reply::Finished).await?;
            }
            Request::Fetch(names) => {
                can_be_shown(names.folder)?;
                let bytes = match select(host.wanted(who, &names), link.interrupted()).await {
                    Either::First(r) => r.map_err(Error::Ended)?,
                    Either::Second(e) => return Err(e),
                };
                allowed = (names.iter().count() as u32, bytes);
                // They lie where the next message comes.
                let mut salt = [0; 16];
                host.random(&mut salt);
                named.start(salt, &names);
                answer(link, host, memory, &Reply::Ready).await?;
            }
            Request::Open(name) => {
                allowed.0 = allowed.0.checked_sub(1).ok_or(Error::Ended(Reason::NotAllowed))?;
                if !named.has(name) {
                    return Err(Error::Ended(Reason::NotAllowed));
                }
                let name = name.len();
                match give(link, host, memory, len, name, &mut allowed.1).await? {
                    Ok(size) => gave = (gave.0 + 1, gave.1 + size),
                    Err(why) if why.is_of_one() => answer(link, host, memory, &Reply::Left(why)).await?,
                    Err(why) => return Err(Error::Ended(why)),
                }
            }
            Request::Enough => {
                answer(link, host, memory, &Reply::Finished).await?;
                return Ok(Done::Gave { files: gave.0, bytes: gave.1 });
            }
            _ => return Err(Error::Broken),
        }
    }
}

/// Sends one file, whose name is the end of the request in the buffer.
async fn give<S: Read + Write, H: Host>(
    link: &mut Link<S>,
    host: &mut H,
    memory: &mut Memory,
    len: usize,
    name: usize,
    allowed: &mut u64,
) -> Result<Result<u64, Reason>, Error> {
    let name = hand_pim::wire::text(&memory.text()[len - name..len]);
    let size = match host.open(name).await {
        Ok(size) => size,
        Err(why) => return Ok(Err(why)),
    };
    // It has grown since the owner was asked.
    let Some(left) = allowed.checked_sub(size) else { return Ok(Err(Reason::Changed)) };
    *allowed = left;
    answer(link, host, memory, &Reply::Size(size)).await?;
    let (mut left, mut sum) = (size, Sha256::new());
    while left > 0 {
        memory.uses_all();
        let most = left.min(PIECE as u64) as usize;
        let n = match host.read(&mut memory.text()[1..=most]).await {
            Ok(0) => return Ok(Err(Reason::Changed)),
            Ok(n) => n.min(most),
            Err(why) => return Ok(Err(why)),
        };
        sum.update(&memory.text()[1..=n]);
        left -= n as u64;
        send_with(link, host, memory, &Reply::Piece(&[]), n).await?;
    }
    let sum = sum.finalize().into();
    answer(link, host, memory, &Reply::Sum(sum)).await?;
    Ok(Ok(size))
}

/// Sends `head`, which is one byte long, with the `len` bytes that lie behind
/// its place in the buffer already.
async fn send_with<S: Read + Write>(
    link: &mut Link<S>,
    host: &mut impl Host,
    memory: &mut Memory,
    head: &Reply<'_>,
    len: usize,
) -> Result<(), Error> {
    let head = head.write(memory.text()).map_err(|_| Error::Broken)?;
    send(link, host, memory, head + len).await
}

/// A message of the handshake, out of the buffer that is needed again.
fn copy(body: &[u8]) -> Result<[u8; 1 + FIRST], Error> {
    body.try_into().map_err(|_| Error::Broken)
}

/// The second message of the handshake, for the first one that lies open in the
/// buffer. Returns the key that new partners keep.
async fn respond<S: Read + Write>(
    link: &mut Link<S>,
    host: &mut impl Host,
    memory: &mut Memory,
    heard: noise::Heard,
) -> Result<Key, Error> {
    let mut random = Zeroizing::new([[0; 32]; 2]);
    host.random(random.as_flattened_mut());
    let (answer, first) = memory.two().ok_or(Error::Broken)?;
    let answer = answer.first_chunk_mut::<ANSWER>().ok_or(Error::Broken)?;
    let (public, sealed) = noise::public(first).zip(noise::sealed(answer)).ok_or(Error::Broken)?;
    let shared = host.encapsulate(public, &random[0], sealed).await.ok_or(Error::Ended(Reason::Busy))?;
    let keys = heard.answer(&random[1], &shared, answer).ok_or(Error::Broken)?;
    drop((shared, random));
    within(host, link.plain_text(memory, Frame::Answer, ANSWER)).await?;
    link.encrypt(keys.send, keys.receive);
    Ok(keys.lasting)
}

/// The exchange with the code. Whether the other side knew it shows in the
/// handshake that follows.
async fn exchange<S: Read + Write>(
    link: &mut Link<S>,
    host: &mut impl Host,
    body: &[u8; 1 + FIRST],
) -> Result<Key, Error> {
    let run: [u8; RUN] = core::array::from_fn(|i| body[1 + i]);
    let theirs: [u8; POINT] = core::array::from_fn(|i| body[1 + RUN + i]);
    let (mut secret, mut fresh) = (Zeroizing::new([0; 64]), Zeroizing::new([0; 8]));
    host.random(&mut *secret);
    host.random(&mut *fresh);
    let page = host.pairing().ok_or(Error::Ended(Reason::NotPairing))?;
    let code = page.take(|b| b.copy_from_slice(&fresh[..b.len()])).ok_or(Error::Ended(Reason::NotPairing))?;
    let ours = half(&*code, &run, &secret);
    let key = agree(&ours, &run, &theirs, false).ok_or(Error::Broken)?;
    within(host, link.plain(Frame::Half, &ours.public)).await?;
    Ok(key)
}

// These three are what most of a session does. Nothing in them depends on who
// calls, as each kind of caller would be a copy of its own in the firmware.

/// The next message, decrypted, if it comes in time: its length.
async fn hear<S: Read + Write>(link: &mut Link<S>, host: &mut impl Host, memory: &mut Memory) -> Result<usize, Error> {
    within(host, link.receive(memory)).await
}

/// Sends the `len` bytes that lie in the buffer.
async fn send<S: Read + Write>(
    link: &mut Link<S>,
    host: &mut impl Host,
    memory: &mut Memory,
    len: usize,
) -> Result<(), Error> {
    within(host, link.send(memory, len)).await
}

async fn answer<S: Read + Write>(
    link: &mut Link<S>,
    host: &mut impl Host,
    memory: &mut Memory,
    reply: &Reply<'_>,
) -> Result<(), Error> {
    let len = reply.write(memory.text()).map_err(|_| Error::Broken)?;
    send(link, host, memory, len).await
}

/// What a partner may do in this session, and what it has done.
struct Rights {
    who: Partner,
    /// The state of the store's own records when `who` was last found there.
    checked: Option<u32>,
    private: bool,
    restore: bool,
    keeps_old: bool,
    /// What is left of what the owner has agreed to.
    allowed: [Count; KINDS],
    written: u32,
    deleted: u32,
}

struct Session<'a, S, H> {
    link: &'a mut Link<S>,
    host: &'a mut H,
    memory: &'a mut Memory,
    rights: Rights,
    begun: u32,
    lists: u32,
    questions: u32,
    records: u32,
}

impl<S: Read + Write, H: Host> Session<'_, S, H> {
    async fn serve(mut self) -> Result<Done, Error> {
        loop {
            let len = hear(self.link, self.host, self.memory).await?;
            let request = Request::read(&self.memory.text()[..len]).ok_or(Error::Broken)?;
            let (count, by, most) = match request {
                Request::List => (&mut self.lists, 1, LISTS),
                Request::Propose(_) => (&mut self.questions, 1, QUESTIONS),
                Request::Get(ids) | Request::Delete(ids) => (&mut self.records, ids.iter().count().max(1), RECORDS),
                _ => (&mut self.records, 1, RECORDS),
            };
            *count = count.saturating_add(by as u32);
            if *count > most {
                return Err(Error::Ended(Reason::TooLong));
            }
            match request {
                Request::List => self.list().await?,
                Request::Get(ids) => {
                    let mut asked = [0; 8 * ASKED];
                    let n = ids.0.len();
                    asked.get_mut(..n).ok_or(Error::Broken)?.copy_from_slice(ids.0);
                    for (id, _) in Ids(&asked[..n]).iter() {
                        self.job(Task::Get(id)).await?;
                    }
                }
                Request::Propose(changes) => self.propose(changes).await?,
                Request::Put(_) => self.job(Task::Put(len)).await?,
                Request::Delete(ids) => {
                    let mut asked = [0; 8 * DELETED];
                    let n = ids.0.len();
                    asked.get_mut(..n).ok_or(Error::Broken)?.copy_from_slice(ids.0);
                    self.job(Task::Delete(&asked[..n])).await?;
                }
                Request::Finish { seen } => {
                    self.job(Task::Finish(seen)).await?;
                    let Rights { written, deleted, .. } = self.rights;
                    let nothing = written == 0 && deleted == 0 && seen == 0;
                    return Ok(if nothing { Done::Looked } else { Done::Synced { written, deleted } });
                }
                Request::Start { .. }
                | Request::Offer(_)
                | Request::File { .. }
                | Request::Piece(_)
                | Request::Enough
                | Request::Look(_)
                | Request::Fetch(_)
                | Request::Open(_) => return Err(Error::Broken),
            }
        }
    }

    async fn propose(&mut self, changes: Changes) -> Result<(), Error> {
        // Whatever was agreed to before is over.
        self.rights.allowed = [Count::default(); KINDS];
        let room = job_for(self.host, self.memory, Task::Room(changes.room, changes.old), Some(&mut self.rights));
        let room = room.await?;
        if room.stop {
            return send(self.link, self.host, self.memory, room.len).await;
        }
        let what = Question { changes: &changes, restore: self.rights.restore, keeps_old: self.rights.keeps_old };
        let ask = self.host.agree(&self.rights.who, &what);
        let mut kinds = match select(ask, self.link.interrupted()).await {
            Either::First(k) => k.map_err(Error::Ended)? & 0x1f,
            Either::Second(e) => return Err(e),
        };
        if kinds & !1 == 0 {
            return Err(Error::Ended(Reason::Refused));
        }
        kinds |= 1;
        for (i, (to, k)) in self.rights.allowed.iter_mut().zip(changes.kinds).enumerate() {
            *to = if kinds & 1 << i != 0 { k } else { Count::default() };
        }
        answer(self.link, self.host, self.memory, &Reply::Agreed(kinds)).await
    }

    /// Do a job and send what it has written.
    async fn job(&mut self, task: Task<'_>) -> Result<(), Error> {
        if self.host.uptime().wrapping_sub(self.begun) > LONGEST {
            return Err(Error::Ended(Reason::TooLong));
        }
        let done = job_for(self.host, self.memory, task, Some(&mut self.rights)).await?;
        send(self.link, self.host, self.memory, done.len).await
    }

    async fn list(&mut self) -> Result<(), Error> {
        let mut state = Listing::default();
        while !state.over {
            self.job(Task::List(&mut state)).await?;
        }
        Ok(())
    }
}

/// Where the list has got to.
#[derive(Default)]
struct Listing {
    next: usize,
    left_out: bool,
    /// The counter when it began: what changes meanwhile counts as unseen.
    change: Option<u32>,
    /// [`Store::moves`] when it began, or began anew.
    moves: u32,
    anew: u8,
    over: bool,
}

enum Task<'a> {
    Load(&'a mut Partners),
    /// Leaves nothing there if there are too many.
    Add(&'a mut Option<Partner>, u8),
    Remove([u8; crate::message::COMPUTER]),
    List(&'a mut Listing),
    Get(u32),
    /// For what comes, and for copies of what it replaces.
    Room(Room, Room),
    /// The request lies in the buffer and is so long.
    Put(usize),
    Delete(&'a [u8]),
    /// Seen up to here.
    Finish(u32),
}

/// What a job has done.
#[derive(Clone, Copy, Default)]
struct Outcome {
    /// Length of the answer in the buffer.
    len: usize,
    /// It is a refusal.
    stop: bool,
}

/// Something to do with the store, given to [`Host::run`].
pub struct Job<'a> {
    task: Task<'a>,
    memory: &'a mut Memory,
    /// Those of the partner that it is done for.
    rights: Option<&'a mut Rights>,
    done: Option<Result<Outcome, Reason>>,
}

/// What is there now under an id.
#[derive(Default)]
struct Present {
    change: u32,
    alive: bool,
    private: bool,
    kind: Option<Kind>,
    /// Private, and not to be shown. All else here is as if there were
    /// nothing, and so must be every answer.
    hidden: bool,
}

impl Job<'_> {
    /// Do it. Uses the store for a few milliseconds.
    pub async fn run<F: NorFlash, E: Env>(&mut self, store: &mut Store<'_, F>, env: &mut E) {
        self.done = Some(if store.is_locked() { Err(Reason::Locked) } else { self.go(store, env).await });
    }

    async fn go<F: NorFlash, E: Env>(&mut self, store: &mut Store<'_, F>, env: &mut E) -> Result<Outcome, Reason> {
        let memory = &mut *self.memory;
        let Some(rights) = &mut self.rights else {
            match &mut self.task {
                Task::Load(to) => **to = Partners::load(store).await?,
                Task::Add(new, wished) => {
                    if let Some(n) = new {
                        n.paired = env.now();
                    }
                    // As they are now: the owner may have removed one meanwhile.
                    let mut all = Partners::load(store).await?;
                    **new = new.take().and_then(|n| all.add(n, *wished, store));
                    if new.is_some() {
                        all.save(store, env).await?;
                    }
                }
                Task::Remove(computer) => _ = Partners::remove(store, computer, env).await?,
                _ => return Err(Reason::NotAllowed),
            }
            return Ok(Outcome::default());
        };
        rights.check(store).await?;
        match &mut self.task {
            Task::List(state) => list(store, state, rights.private, memory).await,
            Task::Get(id) => get(store, *id, rights.private, memory).await,
            Task::Room(room, old) => {
                rights.keeps_old = store.fits(room.and(*old)).is_ok();
                match store.fits(*room) {
                    Err(store::Error::Full(missing)) => Ok(Outcome {
                        stop: true,
                        ..reply(memory, &Reply::Full(missing, store.trash_size().room.bytes))?
                    }),
                    r => Ok(r.map(|()| Outcome::default())?),
                }
            }
            Task::Put(len) => put(store, env, *len, rights, memory).await,
            Task::Delete(ids) => delete(store, env, ids, rights, memory).await,
            Task::Finish(seen) => {
                let mut all = Partners::load(store).await?;
                if let Some(p) = all.0.iter_mut().flatten().find(|p| p.computer == rights.who.computer)
                    && *seen != 0
                {
                    p.seen = p.seen.max((*seen).min(store.change()));
                    p.last = env.now();
                    all.save(store, env).await?;
                }
                let everybody = all.iter().map(|p| p.seen).min().unwrap_or(0);
                if everybody > store.purged() {
                    store.purge(everybody).await?;
                }
                reply(memory, &Reply::Finished)
            }
            _ => Err(Reason::NotAllowed),
        }
    }
}

impl Rights {
    /// Whether it is still a partner: the owner may have removed it a moment
    /// ago, on the device.
    async fn check<F: NorFlash>(&mut self, store: &mut Store<'_, F>) -> Result<(), Reason> {
        let now = Some(store.epoch_of(Kind::SYSTEM));
        if self.checked != now {
            let all = Partners::load(store).await?;
            let same = |p: &Partner| p.computer == self.who.computer && p.key() == self.who.key();
            if !all.iter().any(same) {
                return Err(Reason::Unknown);
            }
            self.checked = now;
        }
        Ok(())
    }

    /// Whether a record may be made under this number. The rule asks only for
    /// the number: the answer for one that is hidden is the same.
    fn may_make(&self, id: u32) -> bool {
        let last = id % FIRST_ID >= LAST_IN_RANGE;
        is_category(id) || (id >= FIRST_ID && !last && (self.restore || id >> 24 == u32::from(self.who.replica)))
    }
}

fn reply(memory: &mut Memory, reply: &Reply) -> Result<Outcome, Reason> {
    let len = reply.write(memory.text()).map_err(|_| Reason::Store)?;
    Ok(Outcome { len, stop: false })
}

async fn get<F: NorFlash>(
    store: &mut Store<'_, F>,
    id: u32,
    private: bool,
    memory: &mut Memory,
) -> Result<Outcome, Reason> {
    let there = present(store, id, private).await?;
    // The text goes behind the head of the answer: what comes before it is as
    // long for any record.
    const BEFORE: usize = 1 + 12 + 3;
    if there.alive && there.kind.is_some_and(|k| travels(id, k)) {
        // Also if it is not sent in the end.
        memory.uses_all();
        match store.read(id, &mut memory.text()[BEFORE..]).await {
            Ok((m, content)) => {
                let (len, class) = (content.len(), Class { kind: m.kind, category: m.category, private: m.private });
                let head = Record { id, change: m.change, modified: m.modified, class, content: &[] };
                let out = reply(memory, &Reply::Record(head))?;
                return Ok(Outcome { len: out.len + len, ..out });
            }
            Err(e @ store::Error::Flash(_)) => return Err(e.into()),
            Err(_) => {}
        }
    }
    reply(memory, &Reply::Gone(id))
}

async fn put<F: NorFlash, E: Env>(
    store: &mut Store<'_, F>,
    env: &mut E,
    len: usize,
    rights: &mut Rights,
    memory: &mut Memory,
) -> Result<Outcome, Reason> {
    let Some(Request::Put(r)) = Request::read(&memory.text()[..len]) else { return Err(Reason::NotAllowed) };
    let (id, class) = (r.id, r.class);
    let name = class.kind == Kind::SYSTEM;
    let left = rights.allowed.get(usize::from(class.kind.0)).copied().unwrap_or_default();
    let fine = travels(id, class.kind)
        && !(name && class.private)
        && (left.new > 0 || left.changed > 0)
        && readable(class, r.content);
    if !fine {
        return Err(Reason::NotAllowed);
    }
    let there = present(store, id, rights.private).await?;
    // Another number of the same record, or none: it is not what it was.
    let mut same = there.change == r.change && there.kind.is_none_or(|k| k == class.kind);
    if same && there.kind.is_none() {
        if !rights.may_make(id) {
            return Err(Reason::NotAllowed);
        }
        // With a backup come numbers of all ranges. As long as something is
        // hidden, none of them is taken, so that the answers do not tell which.
        // Looked at each time: the owner may have closed one a moment ago.
        let own = is_category(id) || id >> 24 == u32::from(rights.who.replica);
        let hidden = |e: store::Listed| e.record && closed(&e) && travels(e.id, e.kind);
        let hides = || !rights.private && (0..).map_while(|i| store.nth(i)).any(hidden);
        same = !there.hidden && (own || !hides());
    }
    let new = if same {
        let c = &mut rights.allowed[usize::from(class.kind.0)];
        let one = |n: &mut u32| n.checked_sub(1).map(|left| *n = left).ok_or(Reason::NotAllowed);
        one(if there.alive { &mut c.changed } else { &mut c.new })?;
        // Also one that was deleted: the owner once said that nobody sees it.
        if there.private && !class.private {
            one(&mut c.open)?;
        }
        let keep = rights.keeps_old && !name;
        match store.replace(id, class, r.content, keep, r.modified, env).await {
            Ok(()) => {
                rights.written = rights.written.saturating_add(1);
                store.meta(id).await?.change
            }
            // It was to be kept and cannot be read any more: so it stays.
            Err(store::Error::Damaged) => 0,
            Err(e) => return Err(e.into()),
        }
    } else if there.alive && there.kind == Some(class.kind) && store.digest(id).await? == Digest::of(class, r.content) {
        // Sent before, only the answer was lost.
        there.change
    } else {
        0
    };
    reply(memory, &Reply::Stored { id, change: new })
}

/// Whether nobody may know of it without the owner's consent. What is sealed
/// only as an old version of something public is not meant: else the owner
/// would hear after each sync that something was held back.
fn closed(e: &store::Listed) -> bool {
    e.private && !e.was_open
}

/// Contents that the organiser can read.
fn readable(class: Class, content: &[u8]) -> bool {
    match class.kind {
        Kind::SYSTEM => content.len() <= CATEGORY_NAME && core::str::from_utf8(content).is_ok(),
        Kind::EVENT => Event::decode(content).is_ok(),
        Kind::CONTACT => Contact::decode(content).is_ok(),
        Kind::TASK => ToDo::decode(content).is_ok(),
        Kind::NOTE => Note::decode(content).is_ok(),
        _ => false,
    }
}

async fn present<F: NorFlash>(store: &mut Store<'_, F>, id: u32, private: bool) -> Result<Present, store::Error> {
    match store.meta(id).await {
        Ok(m) if m.private && !m.was_open && !private => Ok(Present { hidden: true, ..Present::default() }),
        Ok(m) => Ok(Present {
            change: m.change,
            alive: !m.deleted && m.trashed.is_none(),
            private: m.private && !m.was_open,
            kind: Some(m.kind),
            hidden: false,
        }),
        Err(store::Error::NotFound) => Ok(Present::default()),
        Err(e) => Err(e),
    }
}

async fn list<F: NorFlash>(
    store: &mut Store<'_, F>,
    state: &mut Listing,
    private: bool,
    memory: &mut Memory,
) -> Result<Outcome, Reason> {
    let moves = store.moves();
    if state.change.is_some() && state.moves != moves {
        // One may have been passed over, and the computer would take it for
        // deleted. Lines that come twice do no harm.
        state.anew += 1;
        if state.anew > ANEW {
            return Err(Reason::Busy);
        }
        (state.next, state.moves) = (0, moves);
        return reply(memory, &Reply::Anew);
    }
    state.moves = moves;
    let change = *state.change.get_or_insert(store.change());
    let mut lines = [0; LINES * ENTRY];
    let mut n = 0;
    while n + ENTRY <= lines.len() {
        let Some(e) = store.nth(state.next) else {
            state.over = true;
            break;
        };
        state.next += 1;
        if !e.record || !travels(e.id, e.kind) {
            continue;
        }
        // Not even that a private one was deleted.
        if closed(&e) && !private {
            state.left_out = true;
            continue;
        }
        let line = match store.meta(e.id).await {
            Ok(m) if e.deleted => Ok((m.change, 0)),
            Ok(m) => store.digest(e.id).await.map(|d| (m.change, d)),
            Err(e) => Err(e),
        };
        let (change, digest) = match line {
            Ok(l) => l,
            Err(e @ store::Error::Flash(_)) => return Err(e.into()),
            // Damaged. The computer must not take it for deleted.
            Err(_) => {
                state.left_out = true;
                continue;
            }
        };
        let mut o = Out::new(&mut lines[n..n + ENTRY]);
        let line = Entry { id: e.id, change, kind: e.kind, deleted: e.deleted, private: closed(&e), digest };
        line.write(&mut o).map_err(|_| Reason::Store)?;
        n += ENTRY;
    }
    let lines = if n > 0 {
        // The end needs a message of its own.
        state.over = false;
        Reply::Entries(&lines[..n])
    } else {
        Reply::Listed { left_out: state.left_out, change }
    };
    reply(memory, &lines)
}

async fn delete<F: NorFlash>(
    store: &mut Store<'_, F>,
    env: &mut impl Env,
    ids: &[u8],
    rights: &mut Rights,
    memory: &mut Memory,
) -> Result<Outcome, Reason> {
    let mut group = [0; DELETED];
    let (mut n, mut main) = (0, true);
    for (i, (id, over)) in Ids(ids).iter().enumerate() {
        let there = present(store, id, rights.private).await?;
        let Some(kind) = there.kind.filter(|k| there.alive && there.change == over && travels(id, *k)) else {
            main &= i > 0;
            continue;
        };
        let left = &mut rights.allowed.get_mut(usize::from(kind.0)).ok_or(Reason::NotAllowed)?.delete;
        *left = left.checked_sub(1).ok_or(Reason::NotAllowed)?;
        if is_category(id) {
            // The trash shows no names.
            store.delete(id, env).await?;
            rights.deleted = rights.deleted.saturating_add(1);
        } else {
            group[n] = id;
            n += 1;
        }
    }
    if main {
        // Together: brought back, they come together too.
        if let Some((first, others)) = group[..n].split_first() {
            store.trash(*first, others, env).await?;
            rights.deleted = rights.deleted.saturating_add(n as u32);
        }
    }
    let mut out = [0; 8 * DELETED];
    for ((id, _), to) in Ids(ids).iter().zip(out.as_chunks_mut::<8>().0) {
        let there = present(store, id, rights.private).await?;
        let (a, b) = to.split_at_mut(4);
        a.copy_from_slice(&id.to_le_bytes());
        b.copy_from_slice(&if there.alive { 0 } else { there.change }.to_le_bytes());
    }
    reply(memory, &Reply::Deleted(Ids(&out[..ids.len() / 8 * 8])))
}

const _: () = assert!(FRAME < 1 << 16);
