//! The people of the Reticulum network, and who we are there. Their
//! conversations are places in the same tables as those of the mesh, after the
//! channels.
//!
//! Anybody can be as many people as they like, so the same holds as on the
//! mesh: an announce takes only the place of somebody who has just announced,
//! strangers who write push out each other, and nobody pushes out the owner's
//! own people.

use super::{Delivery, Dice, Kept, Notice, POST, SOON_MS, STRANGERS, Str, TEXTS, TOO_OLD, Talk, beginning, text};
use crate::post::{Account, Became, Errand, FRIENDS, Heard, Known, LONGEST, Letter, Line, Told, TooLarge, Way};
use core::fmt::Write as _;
use embassy_sync::blocking_mutex::raw::RawMutex;
use hand_apps::services::{Post, PostSaid, PostState, PostWay};
use hand_apps::strings::{Strings, size};
use hand_meshcore::model::{Freshness, Name};
use hand_rns::Address;
use hand_rns::identity::{Identity, Public};
use hand_rns::lxmf::delivery_address;
use hand_rns::stamp::STAMP;
use zeroize::Zeroize;

#[derive(Clone, Copy)]
pub(crate) struct Friend {
    pub address: Address,
    /// `None` until their announce came.
    pub public: Option<Public>,
    pub name: Name,
    /// The owner has given the name: nothing they announce changes it.
    pub given: bool,
    /// Seconds since 1970, 0 for never.
    pub heard: u32,
    pub hops: Option<u8>,
    /// The owner has written to them, or keeps them.
    pub lasting: bool,
}

/// Who we are on this network, and where our server is.
pub(crate) struct Own {
    pub server: Str<64>,
    pub port: u16,
    pub on: bool,
    pub by_itself: bool,
    pub strangers: bool,
    pub secret: Option<[u8; 64]>,
    pub stamp: Option<[u8; STAMP]>,
    /// Reckoned from `secret`.
    pub address: Option<Address>,
    /// The store's number, 0 if it has none, and whether it has this one.
    pub stored: u32,
    pub unsaved: bool,
    /// The owner wants everybody to hear of us.
    announce: bool,
    way: Way,
    told: Told,
}

/// Between two pictures for those who were only heard.
const HEARD_MS: u64 = 5000;
const VERSION: u8 = 1;
/// The longest record of [`Own`].
const OWN: usize = 5 + 64 + 64 + STAMP;

impl Own {
    pub const NEW: Self = Self {
        server: Str::new(),
        port: 4242,
        on: false,
        by_itself: false,
        strangers: true,
        secret: None,
        stamp: None,
        address: None,
        stored: 0,
        unsaved: false,
        announce: false,
        way: Way::Off,
        told: Told::Nothing,
    };

    pub fn wipe(&mut self) {
        if let Some(s) = &mut self.secret {
            s.zeroize();
        }
        *self = Self::NEW;
    }

    fn become_one(&mut self, secret: [u8; 64]) {
        self.address = Some(delivery_address(Identity::from_bytes(&secret).public()));
        (self.secret, self.stamp) = (Some(secret), None);
    }

    /// Version, flags, port, the length of the server's name, the name, and
    /// what of the two keys and the stamp there is.
    pub fn write<'b>(&self, out: &'b mut [u8; OWN]) -> &'b [u8] {
        let flag = |on: bool, bit: u8| u8::from(on) << bit;
        let stamp = self.stamp.filter(|_| self.secret.is_some());
        let flags = flag(self.on, 0)
            | flag(self.by_itself, 1)
            | flag(self.strangers, 2)
            | flag(self.secret.is_some(), 3)
            | flag(stamp.is_some(), 4);
        let port = self.port.to_le_bytes();
        let head = [VERSION, flags, port[0], port[1], self.server.len() as u8];
        let parts: [&[u8]; 4] = [
            &head,
            self.server.as_bytes(),
            self.secret.as_ref().map_or(&[], |s| s.as_slice()),
            stamp.as_ref().map_or(&[], |s| s.as_slice()),
        ];
        let mut n = 0;
        for p in parts {
            out[n..n + p.len()].copy_from_slice(p);
            n += p.len();
        }
        &out[..n]
    }

    pub const ROOM: [u8; OWN] = [0; OWN];

    pub fn read(b: &[u8]) -> Option<Self> {
        let (&[version, flags, p0, p1, len], rest) = b.split_first_chunk()?;
        let (server, mut rest) = rest.split_at_checked(len.into())?;
        if version != VERSION || len > 64 {
            return None;
        }
        let is = |bit: u8| flags >> bit & 1 != 0;
        let mut own = Self {
            server: core::str::from_utf8(server).ok()?.into(),
            port: u16::from_le_bytes([p0, p1]),
            on: is(0),
            by_itself: is(1),
            strangers: is(2),
            ..Self::NEW
        };
        if is(3) {
            let (secret, more) = rest.split_first_chunk()?;
            own.become_one(*secret);
            rest = more;
        }
        if is(4) {
            own.stamp = Some(*rest.first_chunk()?);
        }
        Some(own)
    }
}

/// An address as 32 hexadecimal digits, perhaps with spaces or in the signs
/// that others put around it.
#[must_use]
pub fn parse_address(s: &str) -> Option<Address> {
    let mut digits = s.chars().filter(|c| !matches!(c, ' ' | '<' | '>' | ':')).map(|c| c.to_digit(16));
    let mut a = [0; 16];
    for b in &mut a {
        *b = (digits.next()?? * 16 + digits.next()??) as u8;
    }
    digits.next().is_none().then_some(a)
}

fn hex<const N: usize>(b: &[u8]) -> Str<N> {
    let mut s = Str::new();
    b.iter().for_each(|b| _ = write!(s, "{b:02x}"));
    s
}

fn is_friend(chat: u8) -> bool {
    (POST..TEXTS).contains(&chat.into())
}

impl Friend {
    /// The contact in the store has the rest.
    pub fn read(address: &[u8], name: &str, lasting: bool, heard: u32, data: &[u8]) -> Option<Self> {
        let address = *address.as_array()?;
        let (flags, public) = data.split_first()?;
        // A key that does not belong to the address would be somebody else's.
        let public = public.as_array().map(|p| Public(*p)).filter(|p| delivery_address(p) == address);
        Some(Self { address, public, name: Name::new(name), given: flags & 1 != 0, heard, hops: None, lasting })
    }

    pub fn data(&self) -> ([u8; 65], usize) {
        let mut out = [0; 65];
        out[0] = self.given.into();
        let Some(p) = &self.public else { return (out, 1) };
        out[1..].copy_from_slice(&p.0);
        (out, 65)
    }

    /// Whoever has not said a name has an address.
    pub fn shown(&self) -> Str<32> {
        match self.name.as_str() {
            "" => text!("{}…{}", hex::<8>(&self.address[..4]), hex::<8>(&self.address[12..])),
            name => name.into(),
        }
    }
}

impl Talk<'_> {
    pub(crate) fn friend(&self, chat: usize) -> Option<&Friend> {
        self.kept.friends.get(chat.checked_sub(POST)?)?.as_ref()
    }

    pub(crate) fn friend_mut(&mut self, chat: usize) -> Option<&mut Friend> {
        self.kept.friends.get_mut(chat.checked_sub(POST)?)?.as_mut()
    }

    /// The connection should know what has changed about this one.
    pub(crate) fn tell_line(&mut self, chat: usize) {
        if let Some(i) = chat.checked_sub(POST).filter(|i| *i < FRIENDS) {
            self.unknown |= 1 << i;
        }
    }

    pub(crate) fn remove_friend(&mut self, chat: usize) {
        if let Some(f) = chat.checked_sub(POST).and_then(|i| self.kept.friends.get_mut(i)) {
            *f = None;
            self.tell_line(chat);
        }
    }

    pub(crate) fn whose_address(&self, a: &Address) -> Option<usize> {
        self.kept.friends.iter().position(|f| f.is_some_and(|f| f.address == *a)).map(|i| POST + i)
    }

    /// The conversation with this address, if it has a place.
    pub(crate) fn with_address(&self, a: &Address) -> Option<u32> {
        Some(self.id_of(self.whose_address(a)?))
    }

    /// What was only heard is not stored: a crowd of announces must not wear
    /// out the flash.
    fn has_written(&self, chat: usize) -> bool {
        self.kept.rooms.get(chat).is_some_and(|r| r.last.is_some()) || !self.written(chat).is_empty()
    }

    /// Gives them a place, if there is one for them. Whoever `writes`, or is
    /// one of the owner's people, also gets that of a stranger who wrote.
    pub(crate) fn seat_friend(&mut self, f: Friend, writes: bool) -> Option<usize> {
        let mut best: Option<((bool, bool, u32), usize)> = None;
        for chat in POST..TEXTS {
            let Some(there) = self.friend(chat) else {
                best = Some(((false, false, 0), chat));
                break;
            };
            let wrote = self.has_written(chat);
            if there.lasting || wrote && !writes {
                continue;
            }
            let r = &self.kept.rooms[chat];
            let rank = (wrote, r.unread > 0, if wrote { r.turn } else { there.heard });
            if best.is_none_or(|b| rank < b.0) {
                best = Some((rank, chat));
            }
        }
        let chat = best?.1;
        self.forget(chat);
        self.kept.rooms[chat].taken = true;
        *self.kept.friends.get_mut(chat - POST)? = Some(f);
        self.tell_line(chat);
        Some(chat)
    }

    /// As [`thin_out`](Self::thin_out) does for the mesh.
    pub(crate) fn thin_out_friends(&mut self, new: usize) {
        loop {
            let (mut own, mut strangers, mut first) = (0, 0, None);
            for chat in (POST..TEXTS).filter(|c| self.friend(*c).is_some()) {
                if !self.is_stranger(chat) {
                    own += 1;
                } else if self.has_written(chat) {
                    strangers += 1;
                    let r = &self.kept.rooms[chat];
                    let rank = (r.unread > 0, r.turn, chat);
                    if chat != new && first.is_none_or(|f| rank < f) {
                        first = Some(rank);
                    }
                }
            }
            match first {
                Some((_, _, chat)) if strangers > ((FRIENDS - own) / 2).clamp(1, STRANGERS) => {
                    self.forget(chat);
                    self.remove_friend(chat);
                }
                _ => return,
            }
        }
    }

    fn account(&self) -> Option<Account> {
        let own = &self.kept.own;
        self.open.then_some(Account {
            server: own.server,
            port: own.port,
            secret: own.secret?,
            name: self.node.config().name.as_str().into(),
            stamp: own.stamp,
            on: own.on,
            by_itself: own.by_itself,
            strangers: own.strangers,
        })
    }

    /// Passes on between the screens and the connection what is new. Call it
    /// after [`set_time`](Self::set_time) whenever either has something, and
    /// then [`Mail::exchange`](super::Mail::exchange) for the messages. The
    /// screens should hear of the notice.
    pub fn exchange<M: RawMutex>(&mut self, line: &Line<M>, online: bool) -> Option<Notice> {
        line.set_world(online, self.now.unix, self.now.ms);
        let mut account = self.account();
        line.set_account(account.as_ref());
        if let Some(a) = &mut account {
            a.secret.zeroize();
        }
        for i in (0..FRIENDS).filter(|i| self.unknown >> i & 1 != 0) {
            let f = self.kept.friends[i].as_ref();
            line.set_known(i, f.map(|f| Known { address: f.address, mine: f.lasting, public: f.public }));
        }
        self.unknown = 0;
        if core::mem::take(&mut self.kept.own.announce) {
            line.announce();
        }
        let mut news = None;
        let state = line.state();
        if state != (self.kept.own.way, self.kept.own.told) {
            (self.kept.own.way, self.kept.own.told) = state;
            news = Some(Notice::Changed);
        }
        if let Some(stamp) = line.made() {
            (self.kept.own.stamp, self.kept.own.unsaved) = (Some(stamp), true);
        }
        while let Some((number, became)) = line.became() {
            let to = match became {
                Became::Waiting => Delivery::Waiting,
                Became::Going(n) => Delivery::Going(n),
                Became::Sent => Delivery::Sent,
                Became::Delivered => Delivery::Delivered,
                Became::Failed => Delivery::Unanswered,
                Became::Refused => Delivery::Refused,
                Became::Demanding => Delivery::Demanding,
            };
            if let Some(i) = self.oldest(|k| k.stored == number && is_friend(k.chat)) {
                // How far it is is not worth a place in flash, and with it a
                // message is stored as one that waits.
                let going = |d: Option<Delivery>| matches!(d, Some(Delivery::Going(_)));
                match self.kept.lines[i].as_mut() {
                    Some(k) if going(Some(to)) || going(k.delivery) && to == Delivery::Waiting => k.delivery = Some(to),
                    _ => self.change(i, |k| k.delivery = Some(to)),
                }
                news = Some(Notice::Changed);
            }
        }
        while let Some(h) = line.heard() {
            self.friend_heard(&h);
            // A server may tell of somebody every moment. Whoever looks at the
            // list needs no new picture for each.
            if self.now.ms >= self.heard_ms {
                self.heard_ms = self.now.ms + HEARD_MS;
                news = news.or(Some(Notice::Changed));
            }
        }
        self.give_on(line);
        news
    }

    fn friend_heard(&mut self, h: &Heard) {
        let (name, now) = (Name::new(&h.name), self.now.unix);
        let Some(chat) = self.whose_address(&h.address) else {
            let (address, public, hops) = (h.address, Some(h.public), Some(h.hops));
            let f = Friend { address, public, name, given: false, heard: now, hops, lasting: false };
            self.seat_friend(f, false);
            return;
        };
        let Some(f) = self.friend_mut(chat) else { return };
        let new_key = f.public.is_none();
        let new_name = !f.given && !name.as_str().is_empty() && f.name != name;
        (f.public, f.heard, f.hops) = (Some(h.public), now, Some(h.hops));
        if new_name {
            f.name = name;
        }
        if new_key {
            self.tell_line(chat);
        }
        // When they were heard goes along with the next that is stored.
        if (new_key || new_name) && self.kept.rooms[chat].stored != 0 {
            self.touch(chat, super::LATER_MS);
        }
    }

    /// Finds the conversation for a message that came. `None` if there is no
    /// place for its sender. An error: it was here before, or its sender was
    /// deleted, and nobody is to hear of it.
    pub(super) fn seat_letter(&mut self, l: &Letter, text: &str) -> Result<Option<usize>, ()> {
        let chat = match self.whose_address(&l.from) {
            Some(c) => c,
            None => {
                let (address, public, hops) = (l.from, l.public, Some(l.hops));
                let name = Name::new("");
                let f = Friend { address, public, name, given: false, heard: self.now.unix, hops, lasting: false };
                return Ok(self.seat_friend(f, true));
            }
        };
        if self.is_hidden(chat) {
            // Whoever was deleted stays away, as on the mesh.
            let gone = self.node_leaves(chat);
            self.let_go();
            if gone {
                return Err(());
            }
        }
        // It comes again if our confirmation was lost and we have started anew
        // since. What was stored before messages had a mark is known by its time.
        let mark = u64::from_le_bytes(l.id);
        let (start, long) = beginning(text);
        let old = |k: &Kept| k.mark == 0 && k.sent == l.time && k.text == start && k.long == long;
        let same = |k: &Kept| k.delivery.is_none() && !k.aside && (k.mark == mark || old(k));
        if self.lines(chat).any(same) { Err(()) } else { Ok(Some(chat)) }
    }

    /// Whether the same message may be further back in the store than what is in
    /// memory: only if it was sent a while ago.
    pub(super) fn may_be_older(&self, chat: usize, l: &Letter) -> Option<usize> {
        let old = self.now.unix.saturating_sub(l.time) > super::FAR;
        old.then(|| self.lines(chat).filter(|k| k.stored != 0).count())
    }

    /// How this message is kept. Its text goes into the store.
    pub(super) fn line_of_letter(&self, chat: usize, l: &Letter, text: &str) -> Kept {
        let at = self.now.unix;
        let fresh = match () {
            () if at != 0 && l.time > at.saturating_add(super::AHEAD) => Freshness::Ahead,
            () if at.saturating_sub(l.time) > super::FAR => Freshness::Old,
            () => Freshness::New,
        };
        let (hops, unproven, mark) = (Some(l.hops), !l.proven, u64::from_le_bytes(l.id));
        let (text, long) = beginning(text);
        let picture = l.picture;
        Kept { chat: chat as u8, text, long, picture, mark, at, sent: l.time, fresh, hops, unproven, ..Kept::NEW }
    }

    /// Shows it to the owner.
    pub(super) fn friend_writes(&mut self, k: Kept) -> Notice {
        let chat = usize::from(k.chat);
        // One stranger at a time: whoever makes themselves a hundred must not
        // have the device show a hundred banners.
        let stranger = self.is_stranger(chat);
        let others = |c: usize| self.is_stranger(c) && self.kept.rooms[c].unread > 0;
        let one_more = stranger && (POST..TEXTS).any(others);
        let Some(r) = self.kept.rooms.get_mut(chat) else { return Notice::Changed };
        r.unread += 1;
        if r.unread == 1 {
            r.read = r.read.max(r.last_stored);
        }
        r.last_stored = r.last_stored.max(k.stored);
        let quiet = r.notify >= 2 || one_more;
        self.keep(k);
        self.touch(chat, SOON_MS);
        self.thin_out_friends(chat);
        if quiet {
            return Notice::Changed;
        }
        Notice::Message { from: self.name(chat), text: k.text.as_str().into(), chat: self.id_of(chat), stranger }
    }

    /// One of the owner's people wanted to send more than fits. They hear that
    /// it was refused; the owner hears it here, once for each.
    pub(super) fn too_large(&mut self, t: &TooLarge, words: &Strings) -> Option<Notice> {
        let chat = self.whose_address(&t.from).filter(|c| !self.is_stranger(*c) && !self.is_hidden(*c))?;
        let [much, most] = [u64::from(t.bytes), LONGEST as u64].map(size);
        let text = text!("{} {much}. {} {most}.", words.too_large[0], words.too_large[1]);
        let at = self.now.unix;
        let again = |k: &Kept| k.aside && k.text == text && at.saturating_sub(k.at) < TOO_OLD;
        if self.lines(chat).any(again) {
            return None;
        }
        Some(self.friend_writes(Kept { chat: chat as u8, text, aside: true, at, sent: at, ..Kept::NEW }))
    }

    /// Gives the connection what waits, the oldest first. Only what is in the
    /// store: after a restart the same message must be known as the same.
    fn give_on<M: RawMutex>(&mut self, line: &Line<M>) {
        let waits = |k: &Kept| is_friend(k.chat) && k.waits();
        line.keep_out(|n| {
            self.kept.lines.iter().flatten().any(|k| k.stored == n && waits(k) && !self.is_hidden(k.chat.into()))
        });
        if self.now.unix == 0 || self.kept.own.secret.is_none() {
            return;
        }
        let next = self.next;
        for i in (0..super::LINES).map(|i| (next + i) % super::LINES) {
            let Some(k) = self.kept.lines[i].as_ref().filter(|k| waits(k)) else { continue };
            let (chat, number) = (usize::from(k.chat), k.stored);
            if self.is_hidden(chat) || number == 0 || line.holds(number) {
                continue;
            }
            if self.now.unix.saturating_sub(k.at) > TOO_OLD {
                self.change(i, |k| k.delivery = Some(Delivery::Unanswered));
                continue;
            }
            let Some(to) = self.friend(chat).map(|f| f.address) else { continue };
            let len = match k.picture {
                0 if k.long == 0 => k.text.len(),
                0 => k.long.into(),
                // As long as it may be: a picture never goes in one packet.
                _ => LONGEST,
            };
            let until = k.at.saturating_add(TOO_OLD);
            if !line.send(&Errand { number, to, time: k.sent, until, text: &k.text, len }) {
                return;
            }
        }
    }

    /// A text of the owner for one of these. False if nobody knows what time
    /// it is, which each message has to carry.
    pub(crate) fn say_to_friend(&mut self, chat: usize, text: &str) -> bool {
        let Some(k) = self.to_friend(chat, text) else { return false };
        if self.is_hidden(chat) {
            self.let_go();
        }
        self.said_to_friend(k);
        true
    }

    /// How a text of the owner for one of these is kept.
    pub(super) fn to_friend(&self, chat: usize, text: &str) -> Option<Kept> {
        if self.now.unix == 0 || self.friend(chat).is_none() {
            return None;
        }
        // The time makes two messages with the same words two.
        let last = self.lines(chat).filter(|k| k.delivery.is_some()).map(|k| k.sent).max().unwrap_or(0);
        let at = self.now.unix.max(last + 1);
        let delivery = Some(Delivery::Waiting);
        let (text, long) = beginning(text);
        Some(Kept { chat: chat as u8, text, long, at, sent: at, delivery, ..Kept::NEW })
    }

    pub(super) fn said_to_friend(&mut self, k: Kept) {
        let chat = usize::from(k.chat);
        self.keep(k);
        self.keep_friend(chat);
        self.touch(chat, 0);
    }

    /// The last message of ours there, if it did not arrive.
    pub(super) fn unsent(&self, chat: usize) -> Option<usize> {
        let last = (1..=super::LINES).map(|i| (self.next + super::LINES - i) % super::LINES).find(|i| {
            self.kept.lines[*i].as_ref().is_some_and(|k| usize::from(k.chat) == chat && k.delivery.is_some())
        })?;
        let failed = |k: &Kept| {
            (is_friend(k.chat) && k.stored != 0 || usize::from(k.chat) < super::POST)
                && k.delivery.is_some_and(Delivery::has_failed)
        };
        self.kept.lines[last].as_ref().is_some_and(failed).then_some(last).filter(|_| !self.is_hidden(chat))
    }

    /// The owner wants this one.
    pub(crate) fn keep_friend(&mut self, chat: usize) {
        if let Some(f) = self.friend_mut(chat).filter(|f| !f.lasting) {
            f.lasting = true;
            self.tell_line(chat);
        }
    }

    /// Nothing that waits can be sent by somebody else.
    fn give_up(&mut self) {
        let waits = |k: &Kept| is_friend(k.chat) && k.waits();
        while let Some(i) = self.oldest(waits) {
            self.change(i, |k| k.delivery = Some(Delivery::Failed));
        }
    }
}

impl Post for Talk<'_> {
    fn post(&self) -> PostState {
        let own = &self.kept.own;
        PostState {
            open: self.open,
            server: own.server,
            port: own.port,
            on: own.on,
            by_itself: own.by_itself,
            strangers: own.strangers,
            address: own.address.map_or(Str::new(), |a| hex(&a)),
            name: self.node.config().name.as_str().into(),
            way: match own.way {
                Way::Off => PostWay::Off,
                Way::Offline => PostWay::Offline,
                Way::Connecting => PostWay::Connecting,
                Way::Failed => PostWay::Failed,
                Way::Open => PostWay::Open,
            },
            said: match own.told {
                Told::Nothing => PostSaid::Nothing,
                Told::Soon => PostSaid::Soon,
                Told::At(t) => PostSaid::Ago(self.minutes_since(t)),
            },
        }
    }
    fn set_server(&mut self, server: &str, port: u16) {
        let own = &mut self.kept.own;
        (own.server, own.port, own.unsaved) = (server.trim().into(), port, true);
    }
    fn set_post(&mut self, on: bool, by_itself: bool, strangers: bool) {
        let own = &mut self.kept.own;
        (own.on, own.by_itself, own.strangers, own.unsaved) = (on, by_itself, strangers, true);
    }
    fn make_identity(&mut self) {
        if self.open && self.kept.own.secret.is_none() {
            let mut secret = [0; 64];
            let random: Dice = self.random;
            random(&mut secret);
            self.kept.own.become_one(secret);
            self.kept.own.unsaved = true;
            secret.zeroize();
        }
    }
    fn forget_identity(&mut self) {
        self.give_up();
        let own = &mut self.kept.own;
        if let Some(s) = &mut own.secret {
            s.zeroize();
        }
        (own.secret, own.stamp, own.address, own.on, own.unsaved) = (None, None, None, false, true);
    }
    fn announce(&mut self) {
        self.kept.own.announce = self.kept.own.secret.is_some();
    }
    fn write_to(&mut self, address: &str, name: &str) -> Option<u32> {
        let address = parse_address(address).filter(|a| Some(*a) != self.kept.own.address)?;
        if !self.open {
            return None;
        }
        let name = Name::new(name);
        let given = !name.as_str().is_empty();
        let chat = match self.whose_address(&address) {
            Some(c) => c,
            None => {
                let new = Friend { address, public: None, name, given, heard: 0, hops: None, lasting: true };
                self.seat_friend(new, true)?
            }
        };
        if self.node_leaves(chat) {
            // They were about to be deleted.
            self.leaving = None;
        }
        self.keep_friend(chat);
        if let Some(f) = self.friend_mut(chat).filter(|_| given) {
            (f.name, f.given) = (name, true);
        }
        self.touch(chat, SOON_MS);
        Some(self.id_of(chat))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_we_are_comes_back_from_the_store() {
        let mut own = Own { server: "rns.example".into(), port: 4965, on: true, strangers: false, ..Own::NEW };
        let back = Own::read(own.write(&mut Own::ROOM.clone())).unwrap();
        assert_eq!((back.server, back.port, back.on, back.by_itself), (own.server, 4965, true, false));
        assert!(back.secret.is_none() && back.address.is_none() && !back.strangers);
        own.become_one([7; 64]);
        own.stamp = Some([5; STAMP]);
        let mut room = Own::ROOM;
        let all = own.write(&mut room);
        let back = Own::read(all).unwrap();
        assert_eq!((back.secret, back.stamp, back.address), (own.secret, own.stamp, own.address));
        // Whatever is cut off or of a later version is not taken for something else.
        for n in 0..all.len() {
            assert!(Own::read(&all[..n]).is_none(), "{n}");
        }
        let mut other = all.to_vec();
        other[0] = 2;
        assert!(Own::read(&other).is_none());
        (other[0], other[4]) = (1, 255);
        assert!(Own::read(&other).is_none());
    }

    #[test]
    fn addresses_as_people_write_them() {
        let a = [0x9f, 0x3a, 0x21, 0xc4, 0xd0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0xAB, 0xCD];
        for s in ["9f3a21c4d00102030405060708 09abcd", "<9F3A21C4D001020304050607 0809ABCD>"] {
            assert_eq!(parse_address(s), Some(a));
        }
        for s in [
            "",
            "9f3a",
            "9f3a21c4d0010203040506070809abc",
            "9f3a21c4d0010203040506070809abcdef",
            "zz3a21c4d0010203040506070809abcd",
        ] {
            assert_eq!(parse_address(s), None, "{s}");
        }
    }

    #[test]
    fn a_key_of_somebody_else_is_not_taken() {
        let public = *Identity::from_bytes(&[3; 64]).public();
        let mut f = Friend {
            address: delivery_address(&public),
            public: Some(public),
            name: Name::new("Sam"),
            given: true,
            heard: 5,
            hops: None,
            lasting: true,
        };
        let back = |f: &Friend| {
            let (data, n) = f.data();
            Friend::read(&f.address, f.name.as_str(), f.lasting, f.heard, &data[..n]).unwrap()
        };
        assert!(back(&f).public == Some(public) && back(&f).given);
        f.address[0] ^= 1;
        assert!(back(&f).public.is_none());
    }
}
