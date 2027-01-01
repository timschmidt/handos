//! Conversations, messages and our own identities on each network, in a
//! [`Store`] of their own.
//!
//! **Why not in the organiser's store.** Its key is wiped on locking, while
//! messages must go on arriving; the two would share neither key nor limits,
//! and a busy channel could fill the calendar. They do share the code: power
//! cuts, wear, sealing and wiping work as there.
//!
//! **While locked.** Everything here is sealed, with a key that should stay in
//! memory while the device is locked, like the key of the mesh. So messages
//! arrive, are kept and can be counted on the lock screen. After a restart
//! nothing can be read or stored before the first unlocking
//! ([`Error::Locked`]). A copy of the flash shows how many messages
//! and conversations of which form there are, how long each is, and when it
//! came or changed.
//!
//! **What this knows of a network** is a number and addresses. Whatever else
//! the network needs again after a restart, such as the way to a contact, the
//! key of a channel or the secret of an identity, it gives as bytes.
//!
//! **Order** is that of arrival, which is that of the ids. Clocks of senders
//! are often wrong.
//!
//! Nobody syncs this store. A message that is dropped leaves no mark, and its
//! bytes are overwritten.

use crate::index::{ALARM, MARK, Slot, UNKNOWN};
use crate::query::{Filter, List, Order};
use crate::record::{Kind, Malformed, TEXTS, TITLES, VERSION, fields};
use crate::seal::KEY;
use crate::store::{Class, Env, Error, FIRST_ID, Memory, Remains, Report, Room, Store};
use crate::wire::{In, NoSpace, Out, text};
use embedded_storage_async::nor_flash::NorFlash;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Form {
    #[default]
    Person,
    Channel,
    Room,
    /// Ourselves: `address` is what others know, `data` holds the secret.
    Own,
    /// Something that sends no messages: a repeater, a sensor.
    Other,
}

const FORMS: [Form; 5] = [Form::Person, Form::Channel, Form::Room, Form::Own, Form::Other];

/// Somebody to talk to, with everything that belongs to the conversation
/// apart from its messages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Chat<'a> {
    pub form: Form,
    /// The caller's number for the network.
    pub network: u8,
    /// A key, a hash, a phone number, the number of a channel.
    pub address: &'a [u8],
    pub name: &'a str,
    pub star: bool,
    /// The last message that has been read.
    pub read: u32,
    /// The caller's number for how to announce messages.
    pub notify: u8,
    pub share_position: bool,
    /// Seconds since 1970, 0 if never.
    pub heard: u32,
    pub draft: &'a str,
    /// What the network needs.
    pub data: &'a [u8],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Author<'a> {
    Me,
    /// The one that the conversation is with.
    #[default]
    Partner,
    /// A name that the message claims, as in channels.
    Claimed(&'a str),
    /// An address or the start of one, as in rooms.
    Address(&'a [u8]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery<'a> {
    /// Still to be sent, also after a restart; see [`Messages::waiting`].
    Waiting,
    Sent,
    /// Somebody passed it on; the name may be empty.
    Relayed(&'a str),
    Delivered,
    Failed,
    /// A modem had it. If it still is so after a restart, nobody can say whether it went out.
    Trying,
    /// Whoever it was for does not take it. Versions that do not know this one
    /// and the next two read [`Delivery::Failed`].
    Refused,
    /// Whoever it was for asks for more than we can do.
    Demanding,
    /// Nobody has confirmed it for so long that it is not sent any more.
    Unanswered,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Message<'a> {
    pub chat: u32,
    pub author: Author<'a>,
    pub title: &'a str,
    pub text: &'a str,
    /// When it came or was written, by our clock; seconds since 1970.
    pub at: u32,
    /// The same by the sender's clock.
    pub sent_at: u32,
    pub rssi_dbm: Option<i16>,
    pub snr_quarter_db: Option<i8>,
    pub hops: Option<u8>,
    /// Of our own messages.
    pub delivery: Option<Delivery<'a>>,
    /// What the network needs to know it again, for example when a proof of
    /// delivery comes after a restart.
    pub data: &'a [u8],
    /// A picture that belongs to it, as a file; or nothing. Versions that do not know it show the text.
    pub picture: &'a [u8],
}

const DATA: u8 = 6;
const PICTURE: u8 = 9;
const AUTHOR: u8 = 0x41;
const RELAY: u8 = 0x42;

impl<'a> Chat<'a> {
    pub fn encode<'b>(&self, buf: &'b mut [u8]) -> Result<&'b [u8], NoSpace> {
        let mut o = Out::new(buf);
        o.byte(VERSION)?;
        o.small(1, |o| {
            o.bytes(&[self.form as u8, self.network, self.notify])?;
            o.byte(u8::from(self.star) | u8::from(self.share_position) << 1)?;
            o.uint(self.read)?;
            o.uint(self.heard)
        })?;
        o.field(2, self.address)?;
        o.field(TITLES, self.name.as_bytes())?;
        o.field(DATA, self.data)?;
        o.field(TEXTS, self.draft.as_bytes())?;
        Ok(o.finish())
    }

    pub fn decode(content: &'a [u8]) -> Result<Self, Malformed> {
        let mut c = Chat::default();
        let mut i = fields(content)?;
        while let Some((tag, b)) = i.field() {
            match tag {
                1 => {
                    let mut v = In(b);
                    let Some(&[form, network, notify, flags]) = v.bytes(4) else { return Err(Malformed) };
                    c.form = *FORMS.get(usize::from(form)).unwrap_or(&Form::Other);
                    (c.network, c.notify, c.star, c.share_position) = (network, notify, flags & 1 != 0, flags & 2 != 0);
                    (c.read, c.heard) = (v.uint().unwrap_or(0), v.uint().unwrap_or(0));
                }
                2 => c.address = b,
                DATA => c.data = b,
                TITLES => c.name = text(b),
                TEXTS => c.draft = text(b),
                _ => {}
            }
        }
        Ok(c)
    }
}

impl<'a> Message<'a> {
    pub fn encode<'b>(&self, buf: &'b mut [u8]) -> Result<&'b [u8], NoSpace> {
        let mut o = Out::new(buf);
        o.byte(VERSION)?;
        o.small(1, |o| {
            o.uint(self.chat)?;
            o.uint(self.at)?;
            o.int(self.sent_at.wrapping_sub(self.at) as i32)
        })?;
        match self.author {
            Author::Partner => {}
            Author::Me => o.bytes(&[2, 1, 1])?,
            Author::Claimed(name) => o.field(AUTHOR, name.as_bytes())?,
            Author::Address(a) => o.field(3, a)?,
        }
        if let Some(h) = self.hops {
            o.bytes(&[4, 1, h])?;
        }
        if let Some(d) = self.rssi_dbm {
            o.small(5, |o| o.int(d.into()))?;
        }
        if let Some(d) = self.snr_quarter_db {
            o.bytes(&[8, 1, d as u8])?;
        }
        if let Some(d) = self.delivery {
            let (state, by) = match d {
                Delivery::Waiting => (0, ""),
                Delivery::Sent => (1, ""),
                Delivery::Relayed(by) => (2, by),
                Delivery::Delivered => (3, ""),
                Delivery::Failed => (4, ""),
                Delivery::Trying => (5, ""),
                Delivery::Refused => (6, ""),
                Delivery::Demanding => (7, ""),
                Delivery::Unanswered => (8, ""),
            };
            o.bytes(&[7, 1, state])?;
            o.field(RELAY, by.as_bytes())?;
        }
        o.field(DATA, self.data)?;
        o.field(PICTURE, self.picture)?;
        o.field(TITLES, self.title.as_bytes())?;
        o.field(TEXTS, self.text.as_bytes())?;
        Ok(o.finish())
    }

    pub fn decode(content: &'a [u8]) -> Result<Self, Malformed> {
        let mut m = Message::default();
        let mut i = fields(content)?;
        let (mut state, mut by) = (None, "");
        while let Some((tag, b)) = i.field() {
            let mut v = In(b);
            match tag {
                1 => {
                    (m.chat, m.at) = v.uint().zip(v.uint()).ok_or(Malformed)?;
                    m.sent_at = m.at.wrapping_add(v.int().unwrap_or(0) as u32);
                }
                2 => m.author = Author::Me,
                3 => m.author = Author::Address(b),
                AUTHOR => m.author = Author::Claimed(text(b)),
                4 => m.hops = v.byte(),
                5 => m.rssi_dbm = v.int().map(|d| d as i16),
                8 => m.snr_quarter_db = v.byte().map(|d| d as i8),
                7 => state = v.byte(),
                RELAY => by = text(b),
                DATA => m.data = b,
                PICTURE => m.picture = b,
                TITLES => m.title = text(b),
                TEXTS => m.text = text(b),
                _ => {}
            }
        }
        m.delivery = state.map(|s| match s {
            0 => Delivery::Waiting,
            1 => Delivery::Sent,
            2 => Delivery::Relayed(by),
            3 => Delivery::Delivered,
            5 => Delivery::Trying,
            6 => Delivery::Refused,
            7 => Delivery::Demanding,
            8 => Delivery::Unanswered,
            _ => Delivery::Failed,
        });
        Ok(m)
    }
}

/// What the index keeps: of a message its conversation, whether it is ours
/// and still to be sent; of a conversation the last message read, and whether
/// it is a favourite.
pub(crate) fn key_of(kind: Kind, content: &[u8]) -> (u32, u8) {
    let flag = |on, flag| if on { flag } else { 0 };
    match kind {
        Kind::MESSAGE => Message::decode(content).map_or((UNKNOWN, 0), |m| {
            let waits = m.delivery == Some(Delivery::Waiting);
            (m.chat, flag(m.author == Author::Me, MARK) | flag(waits, ALARM))
        }),
        Kind::CHAT => Chat::decode(content).map_or((UNKNOWN, 0), |c| (c.read, flag(c.star, MARK))),
        _ => (UNKNOWN, 0),
    }
}

/// Messages that go at most for one new one because their bytes are too many.
/// A store from a time without that limit gets there step by step.
const SOME: usize = 8;

/// Which messages are kept. The oldest go first. Messages that wait to be
/// sent never go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keep {
    pub messages: u32,
    /// Most of one conversation, so that a busy channel does not push out
    /// everything else.
    pub in_one_chat: u32,
    /// The same for a person or a room without a star, whom the owner has not
    /// asked to write. If there are more already, they go bit by bit.
    pub of_a_stranger: u32,
    /// Bytes of flash for one conversation: long messages are few and large.
    pub bytes_in_one_chat: usize,
    /// The same for what one of those people has written, and for what all of
    /// them have. Their oldest messages go first, and nobody else's.
    pub bytes_of_a_stranger: usize,
    pub bytes_of_strangers: usize,
    /// Whoever has more than this, and no star, makes room for a new message
    /// of its own when there is none.
    pub share: u32,
    /// Not those that came before this time, see [`Messages::expire`]; 0 for no limit.
    pub since: u32,
    /// Conversations with a star are left alone as long as there are others.
    pub spare_stars: bool,
}

impl Default for Keep {
    fn default() -> Self {
        let any = u32::MAX;
        Keep {
            messages: 5000,
            in_one_chat: any,
            of_a_stranger: any,
            bytes_in_one_chat: usize::MAX,
            bytes_of_a_stranger: usize::MAX,
            bytes_of_strangers: usize::MAX,
            share: any,
            since: 0,
            spare_stars: true,
        }
    }
}

/// A line of the list of conversations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub chat: u32,
    /// The last message, 0 if there is none.
    pub last: u32,
    pub unread: u32,
    pub star: bool,
    read: u32,
}

pub struct Messages<'m, F> {
    store: Store<'m, F>,
    pub keep: Keep,
    /// Messages dropped since the start, by [`Keep`] or for lack of room.
    pub dropped: u32,
}

fn is_message(s: &Slot) -> bool {
    s.alive() && s.kind() == Kind::MESSAGE
}

impl<'m, F: NorFlash> Messages<'m, F> {
    /// See [`Store::mount`]; [`Store::format`] makes a new one.
    ///
    /// A partition of 1 MB holds 300 conversations and 5,000 messages of 75
    /// letters on average; if they are longer, fewer. It needs an
    /// [`Arena`](crate::store::Arena) of 7,000 slots, 9,400 buckets, 256
    /// sectors and no names: 122 KB.
    pub async fn mount(flash: F, memory: Memory<'m>, keep: Keep) -> Result<(Self, Report), Error> {
        let (store, report) = Store::mount(flash, memory, 1).await?;
        Ok((Messages { store, keep, dropped: 0 }, report))
    }

    /// Give the key. The first one is the one that the store keeps.
    pub async fn open(&mut self, key: &[u8; KEY], env: &mut impl Env) -> Result<(), Error> {
        self.store.unlock(key, env).await
    }

    /// Forget the key and everything read with it.
    pub fn close(&mut self) {
        self.store.lock();
    }

    pub fn is_open(&self) -> bool {
        !self.store.is_locked()
    }

    /// For [`List::step`], [`crate::query::Find`], how full it is, and how
    /// many times something has changed.
    pub fn store(&mut self) -> &mut Store<'m, F> {
        &mut self.store
    }

    /// Housekeeping; see [`Store::tidy`].
    pub async fn tidy(&mut self) -> Result<bool, Error> {
        if self.store.tidy().await? {
            return Ok(true);
        }
        if !self.is_open() || self.leaving().is_some_and(|l| l.1.is_some()) {
            // The mark of a conversation says that its messages have to go.
            return Ok(false);
        }
        // Others are there only if the flash made trouble. No partner needs them.
        let purged = self.store.purged();
        if self.store.index.slots().iter().any(|s| s.is_mark() && s.id >= FIRST_ID && s.key > purged) {
            self.store.purge(self.store.change()).await?;
            return Ok(true);
        }
        Ok(false)
    }

    // Conversations.

    /// Store a conversation, a new one without `id`. `buf` must hold it.
    pub async fn put_chat(
        &mut self,
        id: Option<u32>,
        chat: &Chat<'_>,
        buf: &mut [u8],
        env: &mut impl Env,
    ) -> Result<u32, Error> {
        let class = Class { kind: Kind::CHAT, category: chat.form as u8, private: true };
        let content = chat.encode(buf)?;
        loop {
            let done = match id {
                Some(id) => self.store.put(id, class, content, env).await.map(|()| id),
                None => self.store.add(class, content, env).await,
            };
            match done {
                Err(Error::Full(missing)) => self.make_room(missing, env).await?,
                r => return r,
            }
        }
    }

    pub async fn chat<'b>(&mut self, id: u32, buf: &'b mut [u8]) -> Result<Chat<'b>, Error> {
        let (m, content) = self.store.read(id, buf).await?;
        if m.kind == Kind::CHAT { Ok(Chat::decode(content)?) } else { Err(Error::NotFound) }
    }

    /// The conversation with an address. Reads them one after the other, so
    /// remember the answer. `own` looks among our own identities instead.
    pub async fn find_chat(
        &mut self,
        network: u8,
        address: &[u8],
        own: bool,
        buf: &mut [u8],
    ) -> Result<Option<u32>, Error> {
        for i in 0..self.store.index.slots().len() {
            let Some(s) = self.store.index.get(i).copied() else { break };
            if !s.alive() || s.kind() != Kind::CHAT || (s.category == Form::Own as u8) != own {
                continue;
            }
            let c = self.chat(s.id, buf).await?;
            if c.network == network && c.address == address {
                return Ok(Some(s.id));
            }
        }
        Ok(None)
    }

    /// Our own identity on a network.
    pub async fn own<'b>(&mut self, network: u8, buf: &'b mut [u8]) -> Result<Option<(u32, Chat<'b>)>, Error> {
        let mut found = None;
        for i in 0..self.store.index.slots().len() {
            let Some(s) = self.store.index.get(i).copied() else { break };
            if s.alive()
                && s.kind() == Kind::CHAT
                && s.category == Form::Own as u8
                && self.chat(s.id, buf).await?.network == network
            {
                found = Some(s.id);
                break;
            }
        }
        match found {
            Some(id) => Ok(Some((id, self.chat(id, buf).await?))),
            None => Ok(None),
        }
    }

    /// Remember that everything up to a message has been read.
    pub async fn mark_read(&mut self, chat: u32, up_to: u32, buf: &mut [u8], env: &mut impl Env) -> Result<(), Error> {
        let (a, b) = halves(buf);
        let c = self.chat(chat, a).await?;
        if c.read >= up_to {
            return Ok(());
        }
        self.put_chat(Some(chat), &Chat { read: up_to, ..c }, b, env).await.map(|_| ())
    }

    /// The conversation that a message is in. `None` if there is no such message any more.
    #[must_use]
    pub fn chat_of(&self, id: u32) -> Option<u32> {
        self.store.index.head(id).filter(|s| is_message(s)).map(|s| s.key)
    }

    /// All conversations with their last message and the number of unread
    /// ones, the latest first. Looks only at memory. Our own identities are
    /// left out. Nothing before [`Messages::open`].
    pub fn overview<'b>(&self, out: &'b mut [Line]) -> &'b [Line] {
        let mut n = 0;
        if !self.is_open() {
            return &[];
        }
        for s in self.store.index.slots() {
            if s.alive() && s.kind() == Kind::CHAT && s.category != Form::Own as u8 {
                let Some(to) = out.get_mut(n) else { break };
                *to = Line { chat: s.id, last: 0, unread: 0, star: s.is(MARK), read: s.key };
                n += 1;
            }
        }
        let lines = &mut out[..n];
        lines.sort_unstable_by_key(|l| l.chat);
        for s in self.store.index.slots().iter().filter(|s| is_message(s)) {
            if let Ok(i) = lines.binary_search_by_key(&{ s.key }, |l| l.chat) {
                let l = &mut lines[i];
                l.last = l.last.max(s.id);
                l.unread += u32::from(!s.is(MARK) && s.id > l.read);
            }
        }
        lines.sort_unstable_by_key(|l| core::cmp::Reverse((l.last, l.chat)));
        lines
    }

    /// Delete a conversation and all its messages.
    pub async fn delete_chat(&mut self, id: u32, env: &mut impl Env) -> Result<(), Error> {
        self.start_delete(id, env).await?;
        while self.delete_on(env).await? {}
        Ok(())
    }

    /// The first step of that: the conversation is gone, for good and also
    /// after a power cut. [`Messages::delete_on`] deletes its messages.
    pub async fn start_delete(&mut self, id: u32, env: &mut impl Env) -> Result<(), Error> {
        self.chat_slot(id)?;
        self.store.delete(id, env).await
    }

    /// Delete one more message of a conversation that is gone. Call it until
    /// it returns `false`, also after each start. Does nothing while locked.
    pub async fn delete_on(&mut self, env: &mut impl Env) -> Result<bool, Error> {
        // Which conversation a message belongs to is sealed.
        if !self.is_open() {
            return Ok(false);
        }
        let Some((chat, message)) = self.leaving() else { return Ok(false) };
        // Right after a start there may be old copies, and a message with one
        // could not go without a mark.
        if self.store.remains() != Remains::Gone && self.store.wipe_some().await? {
            return Ok(true);
        }
        match message {
            Some(m) => self.store.forget(m, env).await.map(|()| true),
            // If the mark has to stay, `tidy` removes it later.
            None => self.store.forget_mark(chat).await,
        }
    }

    /// A conversation that is gone but has left its mark, and its next
    /// message. One with messages comes first.
    fn leaving(&self) -> Option<(u32, Option<u32>)> {
        let slots = self.store.index.slots().iter();
        let gone = slots.filter(|s| s.is_mark() && s.kind() == Kind::CHAT && s.id >= FIRST_ID);
        let mut empty = None;
        for g in gone {
            let m = self.oldest(|s| s.key == g.id);
            if m.is_some() {
                return Some((g.id, m));
            }
            empty = Some((g.id, None));
        }
        empty
    }

    fn chat_slot(&self, id: u32) -> Result<(), Error> {
        let slot = self.store.index.head(id).filter(|s| s.alive() && s.kind() == Kind::CHAT);
        slot.map(|_| ()).ok_or(Error::NotFound)
    }

    // Messages.

    /// Store a new message, and drop old ones as [`Messages::keep`] says.
    /// `buf` must hold it. Returns its id.
    pub async fn post(&mut self, m: &Message<'_>, buf: &mut [u8], env: &mut impl Env) -> Result<u32, Error> {
        if !self.is_open() {
            // Before anything is dropped for it.
            return Err(Error::Locked);
        }
        let class = Class { private: true, ..Class::new(Kind::MESSAGE) };
        let content = m.encode(buf)?;
        let id = loop {
            match self.store.add(class, content, env).await {
                Err(Error::Full(missing)) => {
                    let Some(old) = self.last_wanted_for(m.chat, 0) else { return Err(Error::Full(missing)) };
                    self.drop_one(old, env).await?;
                }
                r => break r?,
            }
        };
        let of_chat = |s: &Slot| is_message(s) && s.key == m.chat;
        let stranger = self.is_stranger(m.chat);
        let mut n = self.count(of_chat);
        // Each one takes a while, so of many only some go at once.
        let few = n.saturating_sub(2);
        while n > self.keep.in_one_chat.max(1) || stranger && n > self.keep.of_a_stranger.max(few).max(1) {
            let Some(old) = self.oldest(|s| s.key == m.chat && s.id != id && !s.is(ALARM)) else { break };
            self.drop_one(old, env).await?;
            n -= 1;
        }
        for _ in 0..SOME {
            if self.keep.bytes_in_one_chat == usize::MAX || self.bytes(|c| c == m.chat) <= self.keep.bytes_in_one_chat {
                break;
            }
            let Some(old) = self.oldest(|s| s.key == m.chat && s.id != id && !s.is(ALARM)) else { break };
            self.drop_one(old, env).await?;
        }
        loop {
            if !stranger {
                break;
            }
            let own = self.bytes(|c| c == m.chat) > self.keep.bytes_of_a_stranger;
            if !own && self.bytes(|c| self.is_stranger(c)) <= self.keep.bytes_of_strangers {
                break;
            }
            let may = |s: &Slot| if own { s.key == m.chat } else { self.is_stranger(s.key) };
            let Some(old) = self.oldest(|s| s.id != id && !s.is(ALARM) && may(s)) else { break };
            self.drop_one(old, env).await?;
        }
        while self.count(is_message) > self.keep.messages.max(1) {
            let Some(old) = self.last_wanted_for(m.chat, id) else { break };
            self.drop_one(old, env).await?;
        }
        Ok(id)
    }

    /// `buf` of [`crate::store::MAX_CONTENT`] bytes always does.
    pub async fn message<'b>(&mut self, id: u32, buf: &'b mut [u8]) -> Result<Message<'b>, Error> {
        let (m, content) = self.store.read(id, buf).await?;
        if m.kind == Kind::MESSAGE { Ok(Message::decode(content)?) } else { Err(Error::NotFound) }
    }

    /// Note what became of a message of our own. `buf` must hold it twice.
    pub async fn set_delivery(
        &mut self,
        id: u32,
        delivery: Delivery<'_>,
        buf: &mut [u8],
        env: &mut impl Env,
    ) -> Result<(), Error> {
        self.set(id, delivery, None, buf, env).await
    }

    /// One that has failed waits once more, from `at` on. The time by which its
    /// receiver knows it, [`Message::sent_at`], stays.
    pub async fn send_again(&mut self, id: u32, at: u32, buf: &mut [u8], env: &mut impl Env) -> Result<(), Error> {
        self.set(id, Delivery::Waiting, Some(at), buf, env).await
    }

    async fn set(
        &mut self,
        id: u32,
        delivery: Delivery<'_>,
        at: Option<u32>,
        buf: &mut [u8],
        env: &mut impl Env,
    ) -> Result<(), Error> {
        let (a, b) = halves(buf);
        let m = self.message(id, a).await?;
        let m = Message { delivery: Some(delivery), at: at.unwrap_or(m.at), ..m };
        let class = Class { private: true, ..Class::new(Kind::MESSAGE) };
        let content = m.encode(b)?;
        loop {
            match self.store.put(id, class, content, env).await {
                Err(Error::Full(missing)) => self.make_room(missing, env).await?,
                r => return r,
            }
        }
    }

    /// Delete one message.
    pub async fn delete(&mut self, id: u32, env: &mut impl Env) -> Result<(), Error> {
        self.store.forget(id, env).await
    }

    /// The messages of a conversation in the order of their arrival; step
    /// the list with [`Messages::store`].
    pub fn thread<'b>(chat: u32, ids: &'b mut [u32]) -> List<'b> {
        List::new(ids, Filter { chat: Some(chat), ..Filter::all(Kind::MESSAGE) }, Order::Made)
    }

    /// Messages that are still to be sent, the oldest first, as many as `out` holds.
    pub fn waiting<'b>(&self, out: &'b mut [u32]) -> &'b [u32] {
        let mut sorted = crate::query::Sorted::new(out);
        let waits = |s: &&Slot| is_message(s) && s.is(ALARM);
        self.store.index.slots().iter().filter(waits).for_each(|s| sorted.push(s.id));
        let n = sorted.as_slice().len();
        &out[..n]
    }

    /// Drop one message that is older than [`Keep::since`]. Call it until it
    /// returns `false`, once a day. A message that came while the clock was
    /// not known goes with the next one that has a time.
    pub async fn expire(&mut self, buf: &mut [u8], env: &mut impl Env) -> Result<bool, Error> {
        let mut undated = 0;
        while let Some(id) = self.last_wanted(|s| s.id > undated) {
            match self.message(id, buf).await?.at {
                0 => undated = id,
                at if at < self.keep.since => {
                    let first = self.last_wanted(|_| true).unwrap_or(id);
                    return self.drop_one(first, env).await.map(|()| true);
                }
                _ => break,
            }
        }
        Ok(false)
    }

    /// A person or a room without a star.
    fn is_stranger(&self, chat: u32) -> bool {
        let chat = self.store.index.head(chat).filter(|c| c.alive() && c.kind() == Kind::CHAT);
        chat.is_some_and(|c| !c.is(MARK) && c.category != Form::Channel as u8)
    }

    /// Bytes of flash that the messages of these conversations take.
    fn bytes(&self, of: impl Fn(u32) -> bool) -> usize {
        let index = &self.store.index;
        let whose = |s: &Slot| {
            let head = if s.is_part() { index.head(s.id)? } else { s };
            is_message(head).then_some(head.key)
        };
        index.slots().iter().filter(|s| whose(s).is_some_and(&of)).map(|s| s.at.len()).sum()
    }

    fn count(&self, of: impl Fn(&Slot) -> bool) -> u32 {
        self.store.index.slots().iter().filter(|s| of(s)).count() as u32
    }

    /// The oldest message that `may` go.
    fn oldest(&self, may: impl Fn(&Slot) -> bool) -> Option<u32> {
        let all = self.store.index.slots().iter();
        all.filter(|s| is_message(s) && may(s)).map(|s| s.id).min()
    }

    /// The message to drop next among those that `may` go.
    fn last_wanted(&self, may: impl Fn(&Slot) -> bool) -> Option<u32> {
        let may = |s: &Slot| !s.is(ALARM) && may(s);
        let starred = |s: &Slot| self.store.index.head(s.key).is_some_and(|c| c.alive() && c.is(MARK));
        let plain = self.keep.spare_stars.then(|| self.oldest(|s| may(s) && !starred(s))).flatten();
        plain.or_else(|| self.oldest(may))
    }

    /// The one that makes room for message `new` of a conversation.
    fn last_wanted_for(&self, chat: u32, new: u32) -> Option<u32> {
        let starred = self.keep.spare_stars && self.store.index.head(chat).is_some_and(|c| c.alive() && c.is(MARK));
        let many = !starred && self.count(|s| is_message(s) && s.key == chat) > self.keep.share;
        let own = many.then(|| self.oldest(|s| s.key == chat && s.id != new && !s.is(ALARM))).flatten();
        own.or_else(|| self.last_wanted(|s| s.id != new))
    }

    async fn drop_one(&mut self, id: u32, env: &mut impl Env) -> Result<(), Error> {
        self.store.forget(id, env).await?;
        self.dropped = self.dropped.saturating_add(1);
        Ok(())
    }

    async fn make_room(&mut self, missing: Room, env: &mut impl Env) -> Result<(), Error> {
        let Some(id) = self.last_wanted(|_| true) else { return Err(Error::Full(missing)) };
        self.drop_one(id, env).await
    }
}

fn halves(buf: &mut [u8]) -> (&mut [u8], &mut [u8]) {
    let n = buf.len() / 2;
    buf.split_at_mut(n)
}
