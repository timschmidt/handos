//! Keeps the messages, the contacts and channels, and who we are, in the
//! message store of `hand-pim`.
//!
//! [`Talk`] goes on working in memory and marks what is not stored yet;
//! [`Mail::work`] writes one of these at a time, so that a packet never waits
//! for the flash. A power cut loses what came in the last moment.
//!
//! **Before the first unlocking** after a start nothing here can be read, not
//! even who we are: the mesh is closed until then. Afterwards the key stays
//! while the device is locked, and messages go on arriving.
//!
//! **What is in memory** are the last messages; [`Mail::older`] reads the
//! others when somebody scrolls back to them.

use super::friends::{Friend, Own};
use super::numbers::{CELLULAR, Calls, RECORD, is_text};
use super::{CHATS, Delivery, Kept, LINES, NONE, PEERS, POST, Room, Str, Talk};
use crate::{blank, finish};
use core::cell::RefCell;
use embedded_storage_async::nor_flash::{NorFlash, NorFlashError as _};
use hand_meshcore::model::{Freshness, Kind as Node, Name};
use hand_meshcore::{CONTACT_RECORD, Channel, ChannelId, Contact, ContactId, Identity};
use hand_pim::messages::{Author, Chat, Delivery as Stored, Form, Keep, Line, Message, Messages};
use hand_pim::query::{Filter, List, Order, Sorted, Step};
use hand_pim::record::Kind;
use hand_pim::store::{Arena, Env, Error, Store};
use zeroize::Zeroizing;

/// Bytes of flash for the store.
pub const SIZE: usize = 1 << 20;
/// Messages that are kept in flash; then the oldest go.
const MOST: usize = 5_000;
/// So many of them at most of one conversation: a busy channel must not push
/// out everybody else.
const MOST_OF_ONE: u32 = 2_000;
/// So many of somebody whom the owner has not answered.
const MOST_OF_A_STRANGER: u32 = 100;
/// Whoever has more than this pays for what comes with its own oldest
/// messages once the store is full, so that a flood pushes out only itself.
const SHARE: u32 = MOST as u32 / 8;
/// So many are read into memory at the start.
const FIRST: usize = 128;
/// The longest record of a conversation or a message on this network is less
/// than half of it.
const PAGE: usize = 2048;
/// The number of MeshCore in the store.
const MESHCORE: u8 = 1;
const RETICULUM: u8 = 2;
const SMS: u8 = 3;
/// After a failure the flash gets a pause.
const RETRY_MS: u64 = 10_000;
/// Tidying waits until nothing was written for so long.
const TIDY_MS: u64 = 3_000;

/// The memory of the store, 144 KB. For PSRAM.
pub struct Bag {
    arena: Arena<7_000, 9_400, 256, 0>,
    /// The conversation that was scrolled last.
    ids: [u32; MOST],
    page: [u8; PAGE],
}

impl Bag {
    #[allow(clippy::new_without_default, reason = "too large to build on a stack")]
    #[must_use]
    pub const fn new() -> Self {
        Self { arena: Arena::new(), ids: [0; MOST], page: [0; PAGE] }
    }
}

struct Writer {
    unix: u32,
    random: fn(&mut [u8]),
}

impl Env for Writer {
    fn now(&mut self) -> u32 {
        self.unix
    }
    fn random(&mut self, out: &mut [u8]) {
        (self.random)(out);
    }
}

struct Inner<'m, F> {
    all: Messages<'m, F>,
    writer: Writer,
    ids: &'m mut [u32; MOST],
    /// The conversation in `ids`, the store's state then, and how many.
    listed: Option<(u32, u32, usize)>,
    page: &'m mut [u8; PAGE],
}

/// The message store, and what of it is in memory. See above for when it opens.
pub struct Mail<'m, F> {
    inner: RefCell<Inner<'m, F>>,
    /// Something could not be written.
    problem: bool,
    /// Nothing is tried before this.
    retry: u64,
    /// There is something to tidy, not before this.
    tidy: Option<u64>,
}

impl<'m, F: NorFlash> Mail<'m, F> {
    /// Opens the store; an erased partition becomes an empty one.
    ///
    /// # Errors
    /// Those of the store. The flash is not touched then.
    pub fn mount(mut flash: F, bag: &'m mut Bag, random: fn(&mut [u8])) -> Result<Self, Error> {
        let Bag { arena, ids, page } = bag;
        let memory = arena.memory();
        if blank(&mut flash, page).map_err(|e| Error::Flash(e.kind()))? {
            finish(Store::<F>::format(&mut flash, memory.work))?;
        }
        let keep = Keep {
            messages: MOST as u32,
            in_one_chat: MOST_OF_ONE,
            of_a_stranger: MOST_OF_A_STRANGER,
            share: SHARE,
            ..Keep::default()
        };
        let (all, _) = finish(Messages::mount(flash, memory, keep))?;
        let writer = Writer { unix: 0, random };
        let inner = RefCell::new(Inner { all, writer, ids, listed: None, page });
        Ok(Self { inner, problem: false, retry: 0, tidy: Some(0) })
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.inner.borrow().all.is_open()
    }

    /// Opens it with [`Keys::messages`](hand_vault::keys::Keys::messages) and
    /// gives `talk` everything. On a new device it makes the identity here.
    ///
    /// # Errors
    /// Those of the store, or [`Error::Damaged`] if our own identity cannot be
    /// read. The mesh stays closed then: another identity would be a stranger
    /// to everybody.
    pub fn open(&mut self, key: &[u8; 32], talk: &mut Talk<'_>) -> Result<(), Error> {
        let s = self.inner.get_mut();
        s.writer.unix = talk.now.unix;
        finish(s.all.open(key, &mut s.writer))?;
        let done = s.fill(talk);
        if done.is_err() {
            s.all.close();
        }
        done
    }

    /// Writes one thing that is not stored yet. True if there may be more.
    pub fn work(&mut self, talk: &mut Talk<'_>) -> bool {
        let ms = talk.now.ms;
        if ms < self.retry || !self.is_open() {
            return false;
        }
        let s = self.inner.get_mut();
        s.writer.unix = talk.now.unix;
        match s.write_one(talk, ms) {
            Ok(true) => {
                self.tidy = Some(ms + TIDY_MS);
                true
            }
            Ok(false) => false,
            Err(_) => {
                (self.problem, self.retry) = (true, ms + RETRY_MS);
                false
            }
        }
    }

    /// Clears up the store in small steps, some hundred at times: for when
    /// nothing else is to do. True if there is more.
    pub fn tidy(&mut self, talk: &Talk<'_>) -> bool {
        if !self.is_open() || self.tidy.is_none_or(|t| talk.now.ms < t) {
            return false;
        }
        let s = self.inner.get_mut();
        let more = match finish(s.all.delete_on(&mut s.writer)) {
            Ok(false) => finish(s.all.tidy()),
            more => more,
        };
        if !matches!(more, Ok(true)) {
            self.tidy = None;
        }
        matches!(more, Ok(true))
    }

    /// Writes everything now, before the device sleeps or switches off.
    pub fn save(&mut self, talk: &mut Talk<'_>) {
        if !self.is_open() {
            return;
        }
        talk.let_go();
        let s = self.inner.get_mut();
        s.writer.unix = talk.now.unix;
        loop {
            match s.write_one(talk, NONE - 1) {
                Ok(true) => {}
                Ok(false) => break,
                Err(_) => {
                    self.problem = true;
                    break;
                }
            }
        }
    }

    /// True once if something could not be written.
    pub fn not_kept(&mut self) -> bool {
        core::mem::take(&mut self.problem)
    }

    /// Message `back` before the last stored one of a conversation, by the
    /// store's number for it.
    pub(crate) fn older(&self, chat: u32, back: usize) -> Option<Kept> {
        let s = &mut *self.inner.borrow_mut();
        let id = *s.thread(chat).iter().rev().nth(back)?;
        s.read(id).map(|k| k.1)
    }
}

impl<F: NorFlash> Inner<'_, F> {
    /// The messages of a conversation in the order in which they came.
    fn thread(&mut self, chat: u32) -> &[u32] {
        let store = self.all.store();
        let epoch = store.epoch_of(Kind::MESSAGE);
        let len = match self.listed {
            Some((c, e, len)) if (c, e) == (chat, epoch) => len,
            _ => {
                let filter = Filter { chat: Some(chat), ..Filter::all(Kind::MESSAGE) };
                let mut list = List::new(self.ids, filter, Order::Made);
                while !matches!(list.step(store), Step::Done) {}
                let len = list.ids().len();
                self.listed = Some((chat, epoch, len));
                len
            }
        };
        &self.ids[..len]
    }

    /// A message, and the store's number for its conversation.
    fn read(&mut self, id: u32) -> Option<(u32, Kept)> {
        let m = finish(self.all.message(id, self.page)).ok()?;
        Some((m.chat, kept(id, &m)))
    }

    fn fill(&mut self, talk: &mut Talk<'_>) -> Result<(), Error> {
        let own = finish(self.all.own(MESHCORE, self.page))?;
        let own = own.map(|(_, c)| c.data.first_chunk::<64>().and_then(Identity::from_bytes));
        let new = own.is_none();
        let me = match own {
            Some(me) => me.ok_or(Error::Damaged)?,
            None => {
                let mut seed = Zeroizing::new([0; 32]);
                (self.writer.random)(&mut *seed);
                super::identity(*seed)
            }
        };
        let (secret, address) = (Zeroizing::new(me.to_bytes()), me.public().0);
        talk.begin(me);
        self.fill_own(talk)?;
        self.fill_rooms(talk);
        if new {
            self.write_who(talk, &secret, &address)?;
        }
        self.fill_lines(talk)
    }

    /// Who we are on the other network, if the owner wants to be somebody
    /// there. One that cannot be read is left alone.
    #[inline(never)]
    fn fill_own(&mut self, talk: &mut Talk<'_>) -> Result<(), Error> {
        if let Some((id, c)) = finish(self.all.own(RETICULUM, self.page))? {
            let mut own = Own::read(c.data).unwrap_or(Own::NEW);
            own.stored = id;
            talk.kept.own = own;
        }
        if CELLULAR && let Some((id, c)) = finish(self.all.own(SMS, self.page))? {
            talk.kept.calls = Calls { stored: id, ..Calls::read(c.data) };
        }
        Ok(())
    }

    #[inline(never)]
    fn write_own(&mut self, talk: &mut Talk<'_>) -> Result<(), Error> {
        let own = &mut talk.kept.own;
        let mut data = Zeroizing::new(Own::ROOM);
        let address = own.address.unwrap_or_default();
        let address = &address[..if own.address.is_some() { 16 } else { 0 }];
        let chat = Chat { form: Form::Own, network: RETICULUM, address, data: own.write(&mut data), ..Chat::default() };
        let id = Some(own.stored).filter(|id| *id != 0);
        own.stored = finish(self.all.put_chat(id, &chat, self.page, &mut self.writer))?;
        own.unsaved = false;
        Ok(())
    }

    #[inline(never)]
    fn write_calls(&mut self, talk: &mut Talk<'_>) -> Result<(), Error> {
        let calls = &mut talk.kept.calls;
        let mut room = [0; RECORD];
        let chat = Chat { form: Form::Own, network: SMS, data: calls.write(&mut room), ..Chat::default() };
        let id = Some(calls.stored).filter(|id| *id != 0);
        calls.stored = finish(self.all.put_chat(id, &chat, self.page, &mut self.writer))?;
        calls.unsaved = false;
        Ok(())
    }

    // The parts of `fill`, each with a stack of its own: the interface, which
    // does this at the first unlocking, has 36 KB in all.

    #[inline(never)]
    fn fill_rooms(&mut self, talk: &mut Talk<'_>) {
        let mut lines = [Line::default(); CHATS + 8];
        let n = self.all.overview(&mut lines).len();
        let lines = &mut lines[..n];
        // The places in the tables are given in the order of the numbers, so
        // that a channel has the same one after each start.
        lines.sort_unstable_by_key(|l| l.chat);
        for l in lines.iter() {
            let last = self.read(l.last).map(|k| k.1);
            let Ok(c) = finish(self.all.chat(l.chat, self.page)) else { continue };
            if c.network != MESHCORE && c.network != RETICULUM && !(CELLULAR && c.network == SMS) {
                continue;
            }
            let place = match c.form {
                _ if c.network == SMS => core::str::from_utf8(c.address).ok().and_then(|n| talk.seat_number(n, c.star)),
                _ if c.network == RETICULUM => {
                    let f = Friend::read(c.address, c.name, c.star, c.heard, c.data);
                    f.and_then(|f| talk.seat_friend(f, true))
                }
                Form::Channel => {
                    let long = c.data.first_chunk().map(|k| Channel::with_long_key(c.name, k));
                    let short = || c.data.first_chunk().map(|k| Channel::new(c.name, k));
                    let new = long.or_else(short);
                    let same = |n: &Channel, c: &Channel| n.name == c.name && n.key() == c.key();
                    let there =
                        new.as_ref().and_then(|n| talk.node.channels().find(|(_, c)| same(n, c)).map(|(id, _)| id));
                    let channel = there.or_else(|| new.and_then(|c| talk.node.add_channel(c)));
                    channel.map(|id| PEERS + usize::from(id.0))
                }
                _ => {
                    let peer = c.data.first_chunk::<CONTACT_RECORD>().and_then(Contact::from_bytes);
                    peer.and_then(|p| talk.node.add_contact(p)).map(|id| {
                        talk.node.set_written(id, l.last != 0);
                        id.0.into()
                    })
                }
            };
            if let Some(r) = place.and_then(|p| talk.kept.rooms.get_mut(p)) {
                // The power went while it was emptied: the new one counts.
                if r.stored != 0
                    && let Some(free) = talk.gone.iter_mut().find(|g| **g == 0)
                {
                    *free = r.stored;
                }
                *r = Room {
                    unread: l.unread,
                    draft: c.draft.into(),
                    notify: c.notify,
                    share_position: c.share_position,
                    stored: l.chat,
                    read: c.read,
                    last_stored: l.last,
                    last,
                    // The numbers of messages grow with time.
                    turn: l.last,
                    taken: true,
                    ..Room::NEW
                };
            }
        }
    }

    /// The identity is stored last: after a power cut in between everything
    /// is made again that is not there.
    #[inline(never)]
    fn write_who(&mut self, talk: &mut Talk<'_>, secret: &[u8; 64], address: &[u8; 32]) -> Result<(), Error> {
        // As on every device of this network.
        let public = |c: &Channel| c.key() == Channel::PUBLIC_KEY;
        if !talk.node.channels().any(|c| public(c.1)) {
            let id = talk.node.add_channel(Channel::new("Public", &Channel::PUBLIC_KEY));
            if let Some(id) = id {
                talk.kept.rooms[PEERS + usize::from(id.0)].taken = true;
                self.write_chat(talk, PEERS + usize::from(id.0))?;
            }
        }
        let (form, network) = (Form::Own, MESHCORE);
        let chat = Chat { form, network, address, data: secret, ..Chat::default() };
        finish(self.all.put_chat(None, &chat, self.page, &mut self.writer)).map(drop)
    }

    #[inline(never)]
    fn fill_lines(&mut self, talk: &mut Talk<'_>) -> Result<(), Error> {
        let mut newest = [core::cmp::Reverse(0); FIRST];
        let mut newest = Sorted::new(&mut newest);
        let store = self.all.store();
        for l in (0..).map_while(|n| store.nth(n)).filter(|l| l.record && !l.deleted && l.kind == Kind::MESSAGE) {
            newest.push(core::cmp::Reverse(l.id));
        }
        for id in newest.as_slice().iter().rev() {
            let Some((chat, k)) = self.read(id.0) else { continue };
            if let Some(c) = talk.kept.rooms.iter().position(|r| r.stored == chat) {
                talk.keep(Kept { chat: c as u8, ..k });
            }
        }
        talk.turn = newest.as_slice().first().map_or(0, |id| id.0);
        // More of them may come from a time without this limit.
        talk.thin_out(CHATS);
        talk.thin_out_friends(CHATS);
        // What still waits further back has waited for too long.
        let mut waiting = [0; 32];
        for id in self.all.waiting(&mut waiting) {
            if !newest.as_slice().contains(&core::cmp::Reverse(*id)) {
                finish(self.all.set_delivery(*id, Stored::Failed, self.page, &mut self.writer))?;
            }
        }
        Ok(())
    }

    /// Its messages follow in `tidy`.
    #[inline(never)]
    fn delete(&mut self, chat: u32) -> Result<(), Error> {
        unless_gone(finish(self.all.start_delete(chat, &mut self.writer)))
    }

    /// True if something was written. What needs much stack is in functions of
    /// its own, so that it does not lie below `write_chat`.
    fn write_one(&mut self, talk: &mut Talk<'_>, ms: u64) -> Result<bool, Error> {
        while let Some(ContactId(id)) = talk.node.take_changed() {
            talk.touch(id.into(), super::LATER_MS);
        }
        // In this order: whoever has a new place in the table is a new
        // conversation, and a message belongs to one that is stored.
        if talk.gone.iter().any(|g| *g != 0) {
            while let Some(c) = talk.kept.rooms.iter().position(|r| r.emptied) {
                self.write_chat(talk, c)?;
                talk.kept.rooms[c].emptied = false;
            }
        }
        if let Some(g) = talk.gone.iter_mut().find(|g| **g != 0) {
            self.delete(*g)?;
            *g = 0;
            return Ok(true);
        }
        if talk.kept.own.unsaved {
            self.write_own(talk)?;
            return Ok(true);
        }
        if CELLULAR && talk.kept.calls.unsaved {
            self.write_calls(talk)?;
            return Ok(true);
        }
        let next = talk.next;
        let line = (0..LINES).map(|i| (next + i) % LINES);
        let line = line.into_iter().find(|i| talk.kept.lines[*i].as_ref().is_some_and(|k| k.unsaved));
        if let Some(i) = line {
            let Some(c) = talk.kept.lines[i].as_ref().map(|k| usize::from(k.chat)) else { return Ok(false) };
            if talk.kept.rooms[c].stored == 0 {
                // Again when it is due: up to where it is read is only known
                // once its messages are there.
                let due = talk.kept.rooms[c].due;
                self.write_chat(talk, c)?;
                talk.kept.rooms[c].due = due;
            }
            let chat = talk.kept.rooms[c].stored;
            if chat != 0 {
                let Some(k) = &mut talk.kept.lines[i] else { return Ok(false) };
                k.stored = self.write_line(chat, k)?;
                let id = k.stored;
                let r = &mut talk.kept.rooms[c];
                r.last_stored = r.last_stored.max(id);
            }
            if let Some(k) = &mut talk.kept.lines[i] {
                k.unsaved = false;
            }
            return Ok(true);
        }
        let Some(c) = talk.kept.rooms.iter().position(|r| r.due <= ms) else { return Ok(false) };
        self.write_chat(talk, c)?;
        Ok(true)
    }

    /// Gives the number of the message.
    #[inline(never)]
    fn write_line(&mut self, chat: u32, k: &Kept) -> Result<u32, Error> {
        let delivery = k.delivery.as_ref().map(|d| match d {
            Delivery::Waiting => Stored::Waiting,
            Delivery::Sent => Stored::Sent,
            Delivery::Relayed(who) => Stored::Relayed(who),
            Delivery::Delivered => Stored::Delivered,
            Delivery::Failed => Stored::Failed,
            // Nobody can say it any better after a restart.
            Delivery::Sending | Delivery::Perhaps => Stored::Trying,
        });
        if let (Some(d), true) = (delivery, k.stored != 0) {
            unless_gone(finish(self.all.set_delivery(k.stored, d, self.page, &mut self.writer)))?;
            return Ok(k.stored);
        }
        let author = match &k.author {
            _ if delivery.is_some() => Author::Me,
            a if a.is_empty() => Author::Partner,
            a => Author::Claimed(a),
        };
        let m = Message {
            chat,
            author,
            text: &k.text,
            at: k.at,
            sent_at: k.sent,
            data: mark(k),
            hops: k.hops,
            rssi_dbm: k.dbm,
            delivery,
            ..Message::default()
        };
        finish(self.all.post(&m, self.page, &mut self.writer))
    }

    #[inline(never)]
    fn write_chat(&mut self, talk: &mut Talk<'_>, c: usize) -> Result<(), Error> {
        // Whoever the owner wants or has written to stays when room is needed.
        let star = match talk.number(c) {
            Some(n) => n.lasting,
            None => !super::is_channel(c) && !talk.is_stranger(c),
        };
        let number = talk.number(c).map(|n| n.number);
        let friend = talk.friend(c).copied();
        let r = &mut talk.kept.rooms[c];
        r.due = NONE;
        if r.unread == 0 {
            r.read = r.last_stored;
        }
        let mut chat = Chat {
            network: MESHCORE,
            star,
            read: r.read,
            notify: r.notify,
            share_position: r.share_position,
            draft: &r.draft,
            ..Chat::default()
        };
        let (record, key, name);
        let (data, address);
        match c.checked_sub(PEERS) {
            _ if is_text(c) => {
                let Some(n) = &number else { return Ok(()) };
                name = Name::new("");
                (chat.network, chat.form, chat.address) = (SMS, Form::Person, n.as_bytes());
            }
            _ if c >= POST => {
                let Some(f) = friend else { return Ok(()) };
                data = f.data();
                (address, name) = (f.address, f.name);
                (chat.network, chat.form, chat.heard) = (RETICULUM, Form::Person, f.heard);
                (chat.address, chat.data) = (&address, &data.0[..data.1]);
            }
            None => {
                let Some(p) = talk.node.contact(ContactId(c as u16)) else { return Ok(()) };
                (record, key, name) = (p.to_bytes(), p.key.0, p.name);
                chat.form = match p.kind {
                    Node::Person => Form::Person,
                    Node::Room => Form::Room,
                    _ => Form::Other,
                };
                (chat.address, chat.data, chat.heard) = (&key, &record, p.heard);
            }
            Some(i) => {
                let Some(p) = talk.node.channel(ChannelId(i as u8)) else { return Ok(()) };
                name = p.name;
                (chat.form, chat.data) = (Form::Channel, p.key());
            }
        }
        chat.name = name.as_str();
        // The draft is asked for with each picture, and seldom another one.
        let print = fnv(chat.encode(self.page)?);
        if r.stored != 0 && r.print == print {
            return Ok(());
        }
        let id = Some(r.stored).filter(|id| *id != 0);
        let done = match finish(self.all.put_chat(id, &chat, self.page, &mut self.writer)) {
            Err(Error::NotFound) => finish(self.all.put_chat(None, &chat, self.page, &mut self.writer)),
            r => r,
        };
        match done {
            Ok(id) => (r.stored, r.print) = (id, print),
            Err(e) => {
                r.due = 0;
                return Err(e);
            }
        }
        Ok(())
    }
}

/// What the node thought of the sender's time, as it is stored: later nobody
/// can tell.
const OLD: &[u8] = &[1];
const AHEAD: &[u8] = &[2];
/// Nobody could check who has written it, which matters more than the time.
const UNPROVEN: &[u8] = &[3];

fn mark(k: &Kept) -> &'static [u8] {
    match k.fresh {
        _ if k.unproven => UNPROVEN,
        Freshness::New => &[],
        Freshness::Old => OLD,
        Freshness::Ahead => AHEAD,
    }
}

/// What was dropped to make room meanwhile needs no change.
fn unless_gone(r: Result<(), Error>) -> Result<(), Error> {
    if matches!(r, Err(Error::NotFound)) { Ok(()) } else { r }
}

fn fnv(b: &[u8]) -> u32 {
    b.iter().fold(0x811c_9dc5, |h, b| (h ^ u32::from(*b)).wrapping_mul(0x0100_0193))
}

fn kept(id: u32, m: &Message<'_>) -> Kept {
    let mut hex: Str<32> = Str::new();
    let author = match m.author {
        Author::Me | Author::Partner => "",
        Author::Claimed(name) => name,
        Author::Address(a) => {
            for b in a.iter().take(2) {
                _ = core::fmt::Write::write_fmt(&mut hex, format_args!("{b:02x}"));
            }
            &hex
        }
    };
    Kept {
        chat: 0,
        author: author.into(),
        text: m.text.into(),
        at: m.at,
        sent: m.sent_at,
        fresh: match m.data {
            OLD => Freshness::Old,
            AHEAD => Freshness::Ahead,
            _ => Freshness::New,
        },
        hops: m.hops,
        dbm: m.rssi_dbm,
        unproven: m.data == UNPROVEN,
        delivery: m.delivery.map(|d| match d {
            Stored::Waiting => Delivery::Waiting,
            Stored::Sent => Delivery::Sent,
            Stored::Relayed(by) => Delivery::Relayed(by.into()),
            Stored::Delivered => Delivery::Delivered,
            Stored::Failed => Delivery::Failed,
            Stored::Trying => Delivery::Perhaps,
        }),
        id: None,
        stored: id,
        unsaved: false,
    }
}
