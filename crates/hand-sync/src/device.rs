//! The device's side: answers one computer until it is done.
//!
//! Everything is decided here, not by the computer: who may speak, whether
//! the store is open, what the owner has agreed to, and how much that was.

use crate::cpace::{POINT, RUN};
use crate::link::{FRAME, Kind as Frame, Link, Memory};
use crate::message::{Changes, Count, ENTRY, Entry, Ids, KINDS, Record, Reply, Request, Started, Want};
use crate::noise::{self, HELLO, Key};
use crate::partners::{Pairing, Partner, Partners, agree, half};
use crate::{Error, Name, Reason, VERSION, VERSION_NAME};
use core::future::Future;
use embassy_futures::select::{Either, select};
use embedded_io_async::{Read, Write};
use embedded_storage_async::nor_flash::NorFlash;
use hand_pim::record::{Contact, Event, Kind, Note, Task as ToDo};
use hand_pim::store::{self, Class, Env, Room, Store, is_category};
use hand_pim::sync::{Digest, travels};
use hand_pim::wire::Out;
use hand_pim::zone::ZoneRule;
use zeroize::Zeroizing;

/// Entries of the list that one job reads.
const LINES: usize = 32;
/// Records asked for at once.
pub(crate) const ASKED: usize = 64;
/// Deleted at once.
pub(crate) const DELETED: usize = 64;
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

    /// The owner's time zone.
    fn zone(&mut self) -> ZoneRule;

    /// The page that shows a code, while it is open.
    fn pairing(&mut self) -> Option<&mut Pairing>;

    /// Ask the owner whether this computer may read the records now, and
    /// whether the private ones too. If the owner has opened the page for it,
    /// that is an answer already. The name comes from the computer.
    async fn connect(&mut self, who: &Partner, restore: bool) -> Consent;

    /// Show what is about to change and ask. Returns the kinds agreed to, bit
    /// `i` for `changes.kinds[i]`; 0 for none. The names of categories (bit 0)
    /// go along with the others.
    async fn agree(&mut self, who: &Partner, changes: &Changes, restore: bool) -> u8;

    /// Returns when the other side has kept the session waiting too long; 60
    /// seconds are good.
    async fn patience(&mut self);
}

/// The owner's answer to [`Host::connect`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Consent {
    No,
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
        deleted: u32,
        /// Records that have left the trash for good to make room.
        dropped: u32,
    },
}

/// Serve one computer. Returns when it is done or something has gone wrong;
/// call it again for the next one. It may be dropped at any time, which is
/// the same as pulling the cable.
pub async fn serve<S: Read + Write, H: Host>(stream: S, host: &mut H, memory: &mut Memory) -> Result<Done, Error> {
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
    }
    memory.wipe();
    end
}

async fn within<T>(host: &mut impl Host, f: impl Future<Output = Result<T, Error>>) -> Result<T, Error> {
    match select(f, host.patience()).await {
        Either::First(r) => r,
        Either::Second(()) => Err(Error::Late),
    }
}

async fn job(host: &mut impl Host, memory: &mut Memory, task: Task<'_>, private: bool) -> Result<Outcome, Error> {
    let mut job = Job { task, memory, private, done: None };
    host.run(&mut job).await;
    match job.done {
        None => Err(Error::Ended(Reason::Busy)),
        Some(Ok(o)) => Ok(o),
        Some(Err(store::Error::Locked)) => Err(Error::Ended(Reason::Locked)),
        Some(Err(store::Error::Malformed)) => Err(Error::Ended(Reason::NotAllowed)),
        Some(Err(store::Error::Full(_))) => Err(Error::Ended(Reason::Full)),
        Some(Err(_)) => Err(Error::Ended(Reason::Store)),
    }
}

fn random<const N: usize>(host: &mut impl Host) -> Zeroizing<[u8; N]> {
    let mut b = Zeroizing::new([0; N]);
    host.random(&mut *b);
    b
}

async fn talk<S: Read + Write, H: Host>(link: &mut Link<S>, host: &mut H, memory: &mut Memory) -> Result<Done, Error> {
    // Who is it?
    let (mut frame, body) = within(host, link.receive_plain(memory)).await?;
    let mut body = copy(body)?;
    if body[0] != VERSION {
        return Err(Error::Ended(Reason::Version));
    }
    let mut partners = Partners::default();
    job(host, memory, Task::Load(&mut partners), false).await?;
    let mut new = None;
    if frame == Frame::Pair {
        new = Some(exchange(link, host, &body).await?);
        let (kind, b) = within(host, link.receive_plain(memory)).await?;
        (frame, body) = (kind, copy(b)?);
    }
    if frame != Frame::Hello || body[0] != VERSION {
        return Err(Error::Broken);
    }
    let first: [u8; HELLO] = core::array::from_fn(|i| body[1 + i]);
    let secret = random(host);
    let try_key = |key: &Key| noise::answer(key, VERSION_NAME, &first, &secret);
    let (who, (back, send, receive)) = match &new {
        Some(key) => (None, try_key(key).ok_or(Error::Ended(Reason::WrongCode))?),
        None => partners
            .iter()
            .find_map(|p| Some((Some(p.clone()), try_key(p.key())?)))
            .ok_or(Error::Ended(Reason::Unknown))?,
    };
    within(host, link.plain(Frame::Answer, &back)).await?;
    link.encrypt(send, receive);

    // Only now is it certain that somebody is there who has the key.
    let len = within(host, link.receive(memory)).await?;
    let start = Request::read(&memory.text()[..len]).ok_or(Error::Broken)?;
    let Request::Start { want, computer, replica, name } = start else { return Err(Error::Broken) };
    let mut who = match (new, who, want) {
        (Some(key), _, Want::Pair) => {
            let new = Partner::new(computer, key, name);
            job(host, memory, Task::Add(&mut partners, new, replica), false).await?;
            let me = partners.iter().find(|p| p.computer == computer).cloned();
            let me = me.ok_or(Error::Ended(Reason::TooMany))?;
            answer(link, host, memory, |z| Reply::Started(Started { private: false, replica: me.replica, zone: z }))
                .await?;
            return Ok(Done::Paired(name));
        }
        (None, Some(who), Want::Sync | Want::Restore | Want::Unpair) if who.computer == computer => who,
        _ => return Err(Error::Broken),
    };
    if want == Want::Unpair {
        job(host, memory, Task::Remove(who.computer), false).await?;
        answer(link, host, memory, |_| Reply::Finished { dropped: 0 }).await?;
        return Ok(Done::Unpaired(who.name));
    }
    who.name = name;
    let restore = want == Want::Restore;
    let consent = match select(host.connect(&who, restore), link.interrupted()).await {
        Either::First(c) => c,
        Either::Second(e) => return Err(e),
    };
    if consent == Consent::No {
        return Err(Error::Ended(Reason::Refused));
    }
    let private = consent == Consent::WithPrivate;
    let replica = who.replica;
    answer(link, host, memory, |zone| Reply::Started(Started { private, replica, zone })).await?;
    Session { link, host, memory, who, private, restore, allowed: [Count::default(); KINDS], written: 0, deleted: 0 }
        .serve()
        .await
}

/// A message of the handshake, out of the buffer that is needed again.
fn copy(body: &[u8]) -> Result<[u8; 1 + HELLO], Error> {
    // Both kinds have this length.
    const { assert!(RUN + POINT == HELLO) };
    body.try_into().map_err(|_| Error::Broken)
}

/// The exchange with the code. Whether the other side knew it shows in the
/// handshake that follows.
async fn exchange<S: Read + Write>(
    link: &mut Link<S>,
    host: &mut impl Host,
    body: &[u8; 1 + HELLO],
) -> Result<Key, Error> {
    let run: [u8; RUN] = core::array::from_fn(|i| body[1 + i]);
    let theirs: [u8; POINT] = core::array::from_fn(|i| body[1 + RUN + i]);
    let (secret, fresh) = (random(host), random::<8>(host));
    let page = host.pairing().ok_or(Error::Ended(Reason::NotPairing))?;
    let code = page.take(|b| b.copy_from_slice(&fresh[..b.len()])).ok_or(Error::Ended(Reason::NotPairing))?;
    let ours = half(&*code, &run, &secret);
    let key = agree(&ours, &run, &theirs, false).ok_or(Error::Broken)?;
    within(host, link.plain(Frame::Half, &ours.public)).await?;
    Ok(key)
}

async fn answer<'a, S: Read + Write>(
    link: &mut Link<S>,
    host: &mut impl Host,
    memory: &mut Memory,
    reply: impl FnOnce(ZoneRule) -> Reply<'a>,
) -> Result<(), Error> {
    let len = reply(host.zone()).write(memory.text()).map_err(|_| Error::Broken)?;
    within(host, link.send(memory, len)).await
}

struct Session<'a, S, H> {
    link: &'a mut Link<S>,
    host: &'a mut H,
    memory: &'a mut Memory,
    who: Partner,
    private: bool,
    restore: bool,
    /// What is left of what the owner has agreed to.
    allowed: [Count; KINDS],
    written: u32,
    deleted: u32,
}

impl<S: Read + Write, H: Host> Session<'_, S, H> {
    async fn serve(mut self) -> Result<Done, Error> {
        loop {
            let len = within(self.host, self.link.receive(self.memory)).await?;
            let request = Request::read(&self.memory.text()[..len]).ok_or(Error::Broken)?;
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
                Request::Propose(changes) => {
                    if self.job(Task::Room(changes.room)).await?.stop {
                        continue;
                    }
                    let ask = self.host.agree(&self.who, &changes, self.restore);
                    let mut kinds = match select(ask, self.link.interrupted()).await {
                        Either::First(k) => k & 0x1f,
                        Either::Second(e) => return Err(e),
                    };
                    if kinds & !1 == 0 {
                        return Err(Error::Ended(Reason::Refused));
                    }
                    kinds |= 1;
                    for (i, (to, k)) in self.allowed.iter_mut().zip(changes.kinds).enumerate() {
                        *to = if kinds & 1 << i != 0 { k } else { Count::default() };
                    }
                    answer(self.link, self.host, self.memory, |_| Reply::Agreed(kinds)).await?;
                }
                Request::Put(_) => {
                    let allowed = self.allowed;
                    let kind = self.job(Task::Put(len, &allowed)).await?.count;
                    if let Some(c) = self.allowed.get_mut(kind as usize) {
                        c.put = c.put.saturating_sub(1);
                        self.written += 1;
                    }
                }
                Request::Delete(ids) => {
                    let mut asked = [0; 8 * DELETED];
                    let n = ids.0.len();
                    asked.get_mut(..n).ok_or(Error::Broken)?.copy_from_slice(ids.0);
                    let mut allowed = self.allowed;
                    self.deleted += self.job(Task::Delete(&asked[..n], &mut allowed)).await?.count;
                    self.allowed = allowed;
                }
                Request::Finish { seen } => {
                    let end = Task::Finish { who: &self.who, seen };
                    let dropped = job(self.host, self.memory, end, self.private).await?.count;
                    answer(self.link, self.host, self.memory, |_| Reply::Finished { dropped }).await?;
                    let (written, deleted) = (self.written, self.deleted);
                    let nothing = written + deleted + seen == 0;
                    return Ok(if nothing { Done::Looked } else { Done::Synced { written, deleted, dropped } });
                }
                Request::Start { .. } => return Err(Error::Broken),
            }
        }
    }

    /// Do a job and send what it has written.
    async fn job(&mut self, task: Task<'_>) -> Result<Outcome, Error> {
        let done = job(self.host, self.memory, task, self.private).await?;
        if done.len > 0 {
            within(self.host, self.link.send(self.memory, done.len)).await?;
        }
        Ok(done)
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
    over: bool,
}

enum Task<'a> {
    Load(&'a mut Partners),
    Add(&'a mut Partners, Partner, u8),
    Remove([u8; crate::message::COMPUTER]),
    List(&'a mut Listing),
    Get(u32),
    Room(Room),
    /// The request lies in the buffer and is so long.
    Put(usize, &'a [Count; KINDS]),
    Delete(&'a [u8], &'a mut [Count; KINDS]),
    Finish {
        who: &'a Partner,
        seen: u32,
    },
}

/// What a job has done.
#[derive(Clone, Copy, Default)]
struct Outcome {
    /// Length of the answer in the buffer.
    len: usize,
    count: u32,
    stop: bool,
}

/// Something to do with the store, given to [`Host::run`].
pub struct Job<'a> {
    task: Task<'a>,
    memory: &'a mut Memory,
    private: bool,
    done: Option<Result<Outcome, store::Error>>,
}

/// Gives a record the time of its last change, unless that is in the future.
struct Dated<'e, E>(&'e mut E, u32);

impl<E: Env> Env for Dated<'_, E> {
    fn now(&mut self) -> u32 {
        let now = self.0.now();
        if self.1 != 0 && (self.1 < now || now == 0) { self.1 } else { now }
    }

    fn random(&mut self, out: &mut [u8]) {
        self.0.random(out);
    }
}

fn place(kind: Kind) -> usize {
    usize::from(kind.0)
}

/// What is there now under an id.
struct Present {
    change: u32,
    alive: bool,
    kind: Option<Kind>,
}

impl Job<'_> {
    /// Do it. Uses the store for a few milliseconds.
    pub async fn run<F: NorFlash, E: Env>(&mut self, store: &mut Store<'_, F>, env: &mut E) {
        self.done = Some(if store.is_locked() { Err(store::Error::Locked) } else { self.go(store, env).await });
    }

    fn reply(&mut self, reply: Reply) -> Result<Outcome, store::Error> {
        let len = reply.write(self.memory.text()).map_err(|_| store::Error::TooLong)?;
        Ok(Outcome { len, ..Outcome::default() })
    }

    async fn go<F: NorFlash, E: Env>(
        &mut self,
        store: &mut Store<'_, F>,
        env: &mut E,
    ) -> Result<Outcome, store::Error> {
        let private = self.private;
        match &mut self.task {
            Task::Load(to) => {
                **to = Partners::load(store).await?;
                Ok(Outcome::default())
            }
            Task::Add(all, new, wished) => {
                if all.add(new.clone(), *wished, store).is_some() {
                    all.save(store, env).await?;
                }
                Ok(Outcome::default())
            }
            Task::Remove(computer) => {
                Partners::remove(store, computer, env).await?;
                Ok(Outcome::default())
            }
            Task::List(state) => list(store, state, private, self.memory).await,
            Task::Get(id) => {
                let id = *id;
                let there = present(store, id, private).await?;
                // The text goes behind the head of the answer: what comes
                // before it is as long for any record.
                const BEFORE: usize = 1 + 12 + 3;
                if there.alive && there.kind.is_some_and(|k| travels(id, k)) {
                    match store.read(id, &mut self.memory.text()[BEFORE..]).await {
                        Ok((m, content)) => {
                            let (len, class) =
                                (content.len(), Class { kind: m.kind, category: m.category, private: m.private });
                            let head = Record { id, change: m.change, modified: m.modified, class, content: &[] };
                            let out = self.reply(Reply::Record(head))?;
                            return Ok(Outcome { len: out.len + len, ..out });
                        }
                        Err(e @ store::Error::Flash(_)) => return Err(e),
                        Err(_) => {}
                    }
                }
                self.reply(Reply::Gone(id))
            }
            Task::Room(room) => match store.fits(*room) {
                Err(store::Error::Full(missing)) => Ok(Outcome { stop: true, ..self.reply(Reply::Full(missing))? }),
                r => r.map(|()| Outcome::default()),
            },
            Task::Put(len, allowed) => {
                let (len, allowed) = (*len, **allowed);
                self.put(store, env, len, &allowed).await
            }
            Task::Delete(ids, allowed) => delete(store, env, ids, allowed, private, self.memory).await,
            Task::Finish { who, seen } => {
                let mut all = Partners::load(store).await?;
                // The owner may have removed it a moment ago.
                if let Some(p) = all.0.iter_mut().flatten().find(|p| p.computer == who.computer)
                    && *seen != 0
                {
                    p.name = who.name;
                    p.seen = p.seen.max((*seen).min(store.change()));
                    p.last = env.now();
                    all.save(store, env).await?;
                }
                let everybody = all.iter().map(|p| p.seen).min().unwrap_or(0);
                if everybody > store.purged() {
                    store.purge(everybody).await?;
                }
                Ok(Outcome { count: store.dropped(), ..Outcome::default() })
            }
        }
    }

    async fn put<F: NorFlash, E: Env>(
        &mut self,
        store: &mut Store<'_, F>,
        env: &mut E,
        len: usize,
        allowed: &[Count; KINDS],
    ) -> Result<Outcome, store::Error> {
        let Some(Request::Put(r)) = Request::read(&self.memory.text()[..len]) else {
            return Err(store::Error::Malformed);
        };
        let name = r.class.kind == Kind::SYSTEM;
        let fine = travels(r.id, r.class.kind)
            && !(name && r.class.private)
            && allowed[place(r.class.kind)].put > 0
            && readable(r.class, r.content);
        if !fine {
            return Err(store::Error::Malformed);
        }
        let (id, over, class) = (r.id, r.change, r.class);
        let there = present(store, id, self.private).await?;
        let new = if there.change == over && there.kind.is_none_or(|k| k == class.kind) {
            store.put(id, class, r.content, &mut Dated(env, r.modified)).await?;
            store.meta(id).await?.change
        } else if there.alive
            && there.kind == Some(class.kind)
            && store.digest(id).await? == Digest::of(class, r.content)
        {
            // Sent before, only the answer was lost.
            there.change
        } else {
            0
        };
        let out = self.reply(Reply::Stored { id, change: new })?;
        Ok(Outcome { count: place(class.kind) as u32, ..out })
    }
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

/// Private records that must not be shown are not there, but their place is
/// taken: with a counter that nobody can name.
async fn present<F: NorFlash>(store: &mut Store<'_, F>, id: u32, private: bool) -> Result<Present, store::Error> {
    match store.meta(id).await {
        Ok(m) if m.private && !private => Ok(Present { change: u32::MAX, alive: false, kind: None }),
        Ok(m) => Ok(Present { change: m.change, alive: !m.deleted && m.trashed.is_none(), kind: Some(m.kind) }),
        Err(store::Error::NotFound) => Ok(Present { change: 0, alive: false, kind: None }),
        Err(e) => Err(e),
    }
}

async fn list<F: NorFlash>(
    store: &mut Store<'_, F>,
    state: &mut Listing,
    private: bool,
    memory: &mut Memory,
) -> Result<Outcome, store::Error> {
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
        if e.private && !private {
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
            Err(e @ store::Error::Flash(_)) => return Err(e),
            // Damaged. The computer must not take it for deleted.
            Err(_) => {
                state.left_out = true;
                continue;
            }
        };
        let mut o = Out::new(&mut lines[n..n + ENTRY]);
        let line = Entry { id: e.id, change, kind: e.kind, deleted: e.deleted, digest };
        line.write(&mut o).map_err(|_| store::Error::TooLong)?;
        n += ENTRY;
    }
    let reply = if n > 0 {
        // The end needs a message of its own.
        state.over = false;
        Reply::Entries(&lines[..n])
    } else {
        Reply::Listed { left_out: state.left_out, change }
    };
    let len = reply.write(memory.text()).map_err(|_| store::Error::TooLong)?;
    Ok(Outcome { len, ..Outcome::default() })
}

async fn delete<F: NorFlash>(
    store: &mut Store<'_, F>,
    env: &mut impl Env,
    ids: &[u8],
    allowed: &mut [Count; KINDS],
    private: bool,
    memory: &mut Memory,
) -> Result<Outcome, store::Error> {
    let mut group = [0; DELETED];
    let (mut n, mut main) = (0, true);
    for (i, (id, over)) in Ids(ids).iter().enumerate() {
        let there = present(store, id, private).await?;
        let Some(kind) = there.kind.filter(|k| there.alive && there.change == over && travels(id, *k)) else {
            main &= i > 0;
            continue;
        };
        let left = &mut allowed[place(kind)].delete;
        *left = left.checked_sub(1).ok_or(store::Error::Malformed)?;
        if is_category(id) {
            // The trash shows no names.
            store.delete(id, env).await?;
        } else {
            group[n] = id;
            n += 1;
        }
    }
    let mut count = 0;
    if main {
        // Together: brought back, they come together too.
        if let Some((first, others)) = group[..n].split_first() {
            store.trash(*first, others, env).await?;
            count = n as u32;
        }
    }
    let mut out = [0; 8 * DELETED];
    for ((id, _), to) in Ids(ids).iter().zip(out.as_chunks_mut::<8>().0) {
        let there = present(store, id, private).await?;
        let gone = !there.alive && there.change != u32::MAX;
        let (a, b) = to.split_at_mut(4);
        a.copy_from_slice(&id.to_le_bytes());
        b.copy_from_slice(&if gone { there.change } else { 0 }.to_le_bytes());
    }
    let len = Reply::Deleted(Ids(&out[..ids.len() / 8 * 8])).write(memory.text()).map_err(|_| store::Error::TooLong)?;
    Ok(Outcome { len, count, stop: false })
}

const _: () = assert!(FRAME < 1 << 16);
