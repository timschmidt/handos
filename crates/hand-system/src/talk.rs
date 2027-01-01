//! Messages and the mesh on `hand-meshcore`.
//!
//! [`Talk`] knows no radio. Whoever has one passes every packet to
//! [`Talk::receive`], calls [`Talk::tick`] and [`Talk::outgoing`] at
//! [`Talk::wake_at`] or after something was typed, and reports what became of
//! each packet. Nothing is sent before [`Talk::set_silent`] allows it.
//!
//! Everything is in memory here. [`Mail`] writes it down and brings it back,
//! with the identity: until [`Talk::begin`] gets one, nothing is received or
//! sent.

mod friends;
mod mail;
mod numbers;
#[cfg(feature = "mesh-sends")]
mod way;

pub use friends::parse_address;
pub use mail::{Bag, Mail, SIZE};
pub use numbers::NUMBERS;
#[cfg(feature = "cellular")]
pub(crate) use numbers::{Past, plain};

use crate::post::{FRIENDS, LONGEST};
use core::fmt::Write as _;
use friends::{Friend, Own};
use hand_apps::Notice;
use hand_apps::services::*;
use hand_map::geo::{bearing, distance_mm};
use hand_map::names::fold;
use hand_meshcore::model::{self, Address, Freshness, Name, Network, Place, Position, Signal};
use hand_meshcore::{
    ChannelId, Config, Contact as Peer, ContactId, Event as News, Identity, MAX_PACKET, MAX_TEXT, MessageId,
    Node as Mc, Now, PublicKey, Reach, SendError, Timing,
};
use hand_pim::zone::{Zone, ZoneRule};
use hand_ui::font::UI_BOLD;
use hand_ui::{Str, TextBuf, text};
use numbers::{Calls, Number, TEXTS, is_text};

/// People, repeaters, rooms and sensors that are remembered.
pub const PEERS: usize = 64;
pub const CHANNELS: usize = 8;
/// Messages of all conversations together that are in memory, and that a search
/// looks through. The store has the older ones.
pub const LINES: usize = 256;
/// Where the people of the other network begin, see [`friends`].
const POST: usize = PEERS + CHANNELS;
const CHATS: usize = TEXTS + NUMBERS;
/// So many people whom the owner has not answered can have a conversation here
/// at most. Then one of them makes room for the next: anybody with a radio can
/// be as many people as they like.
const STRANGERS: usize = 16;

/// True randomness.
pub type Dice = fn(&mut [u8]);

/// A message as it is kept.
#[derive(Clone, Copy)]
pub(crate) struct Kept {
    /// The place in the table of chats.
    chat: u8,
    author: Str<32>,
    /// The beginning, if `long` is not 0: the store has the rest.
    text: Str<240>,
    /// Bytes of a text that is longer than that. Such a message is here only
    /// once it is stored.
    long: u16,
    /// Bytes of a picture, which only the store has.
    picture: u16,
    /// By what the other network knows it; 0 if it does not.
    mark: u64,
    /// Nobody has written it: it tells what happened here.
    aside: bool,
    /// Seconds since 1970, by our clock.
    at: u32,
    /// The same by the sender's clock.
    sent: u32,
    fresh: Freshness,
    hops: Option<u8>,
    dbm: Option<i16>,
    /// Nobody could check who has written it.
    unproven: bool,
    delivery: Option<Delivery>,
    /// Which one of ours it is, while something may still happen to it.
    id: Option<MessageId>,
    /// The store's number, 0 if it has none.
    stored: u32,
    /// It is not in the store as it is here.
    unsaved: bool,
}

impl Kept {
    const NEW: Self = Self {
        chat: 0,
        author: Str::new(),
        text: Str::new(),
        long: 0,
        picture: 0,
        mark: 0,
        aside: false,
        at: 0,
        sent: 0,
        fresh: Freshness::New,
        hops: None,
        dbm: None,
        unproven: false,
        delivery: None,
        id: None,
        stored: 0,
        unsaved: true,
    };

    /// It will be sent, or is being sent, without the owner.
    fn waits(&self) -> bool {
        matches!(self.delivery, Some(Delivery::Waiting | Delivery::Sent | Delivery::Going(_)))
    }
}

/// The text of [`Kept`], and how long it is if that is only the beginning.
fn beginning(text: &str) -> (Str<240>, u16) {
    if text.len() <= 240 {
        return (text.into(), 0);
    }
    let end = text.floor_char_boundary(BEGINNING);
    let word = text[..end].rfind([' ', '\n']).filter(|i| *i > BEGINNING - 40);
    (text[..word.unwrap_or(end)].trim_end().into(), text.len().min(u16::MAX.into()) as u16)
}

/// Of a long message, in bytes: six lines of a bubble.
const BEGINNING: usize = 200;

/// Never, in milliseconds.
const NONE: u64 = u64::MAX;
/// What was typed or chosen is stored so much later, and what the network says
/// of itself.
const SOON_MS: u64 = 1_000;
const LATER_MS: u64 = 60_000;
const REST_MS: u64 = 5_000;
/// Messages that still wait after a restart are sent if they are not older
/// than this, in seconds.
const TOO_OLD: u32 = 86_400;
/// A text for a channel that was sent so much before or after it came shows
/// when, in seconds: nothing else tells that somebody sent it again.
const FAR: u32 = 600;
/// What was deleted can come back for so long, in ms: longer than its toast
/// shows.
const UNDO_MS: u64 = 15_000;
/// Long messages that a search reads whole at most: each takes a millisecond
/// or two.
const MOST_READ: u32 = 48;
/// So far ahead is a clock that nobody set right, in seconds.
const AHEAD: u32 = 86_400;

/// Calls its second argument with the whole text of the message with this
/// number.
type Whole<'a> = dyn Fn(u32, &mut dyn FnMut(&str)) + 'a;

#[derive(Clone, Copy)]
struct Room {
    unread: u32,
    /// What is being written there, unless a [`Desk`] has it.
    draft: Str<240>,
    /// The last message, and when it came compared with others: the inbox
    /// must not lose a person because a channel is busy.
    last: Option<Kept>,
    turn: u32,
    /// The store's number, 0 if it has none, and what is there: up to where
    /// it is read, the last message, and a hash of all.
    stored: u32,
    read: u32,
    last_stored: u32,
    print: u32,
    /// When to store it, ms.
    due: u64,
    /// An index into `Strings::notify`.
    notify: u8,
    share_position: bool,
    /// Somebody has this place, and so many had it before: strangers make
    /// room for others, and what a screen still has open must not become the
    /// conversation with somebody else.
    taken: bool,
    before: u16,
    /// Emptied by the owner. It has to be stored anew before the old one is
    /// deleted, or a power cut in between would lose who it is with.
    emptied: bool,
}

/// What is on its way out: hidden, until it is too late for Undo.
#[derive(Clone, Copy)]
struct Leaving {
    /// The place in the table of chats.
    chat: usize,
    /// The node goes too.
    node: bool,
    until: u64,
}

impl Room {
    const NEW: Self = Self {
        unread: 0,
        draft: Str::new(),
        last: None,
        turn: 0,
        stored: 0,
        read: 0,
        last_stored: 0,
        print: 0,
        due: NONE,
        notify: 0,
        share_position: false,
        taken: false,
        before: 0,
        emptied: false,
    };
}

/// Room for a long text to one of the people of the other network. There are
/// fewer than people: whoever has begun as many long ones writes a short one.
struct Desk {
    /// The place in the table of chats.
    chat: Option<u8>,
    text: Str<LONGEST>,
}

const DESKS: usize = 2;

/// The history, the drafts and the people of the other network, 172 KB. For
/// PSRAM.
pub struct Letters {
    desks: [Desk; DESKS],
    lines: [Option<Kept>; LINES],
    rooms: [Room; CHATS],
    friends: [Option<Friend>; FRIENDS],
    own: Own,
    numbers: [Option<Number>; NUMBERS],
    calls: Calls,
    #[cfg(feature = "mesh-sends")]
    inquiry: way::Inquiry,
}

impl Default for Letters {
    fn default() -> Self {
        Self::new()
    }
}

impl Letters {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            desks: [const { Desk { chat: None, text: Str::new() } }; DESKS],
            lines: [const { None }; LINES],
            rooms: [Room::NEW; CHATS],
            friends: [None; FRIENDS],
            own: Own::NEW,
            numbers: [None; NUMBERS],
            calls: Calls::NEW,
            #[cfg(feature = "mesh-sends")]
            inquiry: way::Inquiry::NEW,
        }
    }
}

/// Where a word of `text` begins with `key`, whose letters are folded.
fn word_at(text: &str, key: &str) -> Option<usize> {
    let begins = |at: usize| {
        let (mut rest, mut same) = (key.chars(), true);
        for c in text.get(at..).unwrap_or("").chars() {
            fold(c, |f| same = same && (rest.as_str().is_empty() || rest.next() == Some(f)));
            if !same || rest.as_str().is_empty() {
                break;
            }
        }
        same && rest.as_str().is_empty()
    };
    let mut before = false;
    text.char_indices().find_map(|(i, c)| {
        let first = !core::mem::replace(&mut before, c.is_alphanumeric()) && c.is_alphanumeric();
        (first && begins(i)).then_some(i)
    })
}

/// Bytes of a text message.
const LONGEST_TEXT: usize = 240;

const fn is_channel(chat: usize) -> bool {
    chat >= PEERS && chat < POST
}

/// See the [module's](self) description. 19 KB, most of it the node.
pub struct Talk<'m> {
    node: Mc<Dice, PEERS, CHANNELS, 8, 8>,
    kept: &'m mut Letters,
    /// Where the next message goes.
    next: usize,
    /// Counts messages, for [`Room::turn`].
    turn: u32,
    /// Conversations that the store is still to delete. None is ever lost:
    /// they were stored, and nothing is stored before these are deleted, so
    /// that they and those in [`Letters`] are never more than places.
    gone: [u32; CHATS],
    leaving: Option<Leaving>,
    /// There is an identity.
    open: bool,
    /// A bit for each friend of whom the connection does not know the latest.
    unknown: u32,
    /// The text message that is just coming in parts was here before.
    #[cfg(feature = "cellular")]
    repeated: bool,
    /// The radio of the mesh listens since then, in ms of the running time.
    listens: Option<u64>,
    /// Until when those who were only heard change no picture.
    heard_ms: u64,
    now: Now,
    zone: Zone,
    /// Where we are, if known.
    here: Option<LatLon>,
    spreading: u8,
    random: Dice,
}

/// Whether somebody could take one of these names for the other: letters and
/// digits count, not their case, their accents or what is between them.
fn alike(a: &str, b: &str) -> bool {
    let plain = |s: &str| {
        let mut out = Str::<64>::new();
        s.chars().for_each(|c| {
            fold(c, |c| {
                if c != ' ' {
                    out.push(c)
                }
            })
        });
        out
    };
    let (x, y) = (plain(a), plain(b));
    if x.is_empty() && y.is_empty() { a == b } else { x == y }
}

/// From these random bytes, or the next that will do: one key in 128 is not
/// allowed.
fn identity(mut seed: [u8; 32]) -> Identity {
    loop {
        if let Some(me) = Identity::from_seed(&seed) {
            return me;
        }
        seed[0] = seed[0].wrapping_add(1);
    }
}

fn kind(k: model::Kind) -> NodeKind {
    match k {
        model::Kind::Person => NodeKind::Person,
        model::Kind::Repeater => NodeKind::Repeater,
        model::Kind::Room => NodeKind::Room,
        model::Kind::Sensor => NodeKind::Sensor,
        _ => NodeKind::Unknown,
    }
}

/// Ten-millionths of a degree from millionths.
fn lat_lon(p: Position) -> LatLon {
    LatLon { lat: p.latitude() * 10, lon: p.longitude() * 10 }
}

impl<'m> Talk<'m> {
    /// `spreading` is the radio's spreading factor, to judge signals by.
    pub fn new(kept: &'m mut Letters, name: &str, timing: Timing, spreading: u8, random: Dice) -> Self {
        // Nobody ever sees this one.
        let nobody = identity([1; 32]);
        let node = Mc::new(nobody, Config::new(name, timing), random);
        let now = Now { ms: 0, unix: 0 };
        let zone = Zone::Floating;
        Self {
            node,
            kept,
            next: 0,
            turn: 0,
            gone: [0; CHATS],
            leaving: None,
            open: false,
            unknown: 0,
            #[cfg(feature = "cellular")]
            repeated: false,
            listens: None,
            heard_ms: 0,
            now,
            zone,
            here: None,
            spreading,
            random,
        }
    }

    /// This is who we are. Contacts, channels and messages come after it.
    #[inline(never)]
    pub fn begin(&mut self, me: Identity) {
        self.node.restart(me);
        // Nothing of somebody else's stays readable in the memory either.
        for l in self.kept.lines.iter_mut().flatten().chain(self.kept.rooms.iter_mut().filter_map(|r| r.last.as_mut()))
        {
            l.author.wipe();
            l.text.wipe();
        }
        self.kept.lines.fill(None);
        for d in &mut self.kept.desks {
            d.chat = None;
            d.text.wipe();
        }
        for r in &mut self.kept.rooms {
            r.draft.wipe();
            *r = Room::NEW;
        }
        (self.next, self.turn, self.gone, self.open) = (0, 0, [0; CHATS], true);
        self.leaving = None;
        self.kept.own.wipe();
        self.kept.friends = [None; FRIENDS];
        (self.kept.numbers, self.kept.calls) = ([None; NUMBERS], Calls::NEW);
        self.unknown = !0;
        #[cfg(feature = "mesh-sends")]
        self.kept.inquiry.wipe();
    }

    /// Who we are, for others to add.
    #[must_use]
    pub fn key(&self) -> Option<PublicKey> {
        self.open.then(|| self.node.identity().public())
    }

    /// Before everything else, and before each call below.
    /// Whether the radio of the mesh is on.
    pub fn set_listening(&mut self, on: bool) {
        self.listens = self.listens.or(Some(self.now.ms)).filter(|_| on);
    }

    pub fn set_time(&mut self, unix: i64, zone: Zone, ms: u64) {
        self.now = Now { ms, unix: u32::try_from(unix).unwrap_or(0) };
        self.zone = zone;
    }

    /// Whether to send nothing at all: no region is chosen, or the radio is
    /// off.
    pub fn set_silent(&mut self, silent: bool) {
        if self.node.config().silent != silent {
            if silent {
                // What has not left yet waits for the next time. Of the rest nobody can say whether it arrives.
                for k in self.kept.lines.iter_mut().flatten().filter(|k| k.delivery == Some(Delivery::Waiting)) {
                    k.id = None;
                }
            }
            self.node.set_config(Config { silent, ..*self.node.config() });
        }
    }

    /// How long packets take on the air, the radio's spreading factor, and how repeaters are named on a way.
    #[cfg(feature = "mesh-sends")]
    pub fn set_link(&mut self, timing: Timing, spreading: u8, path_hash_size: u8) {
        self.spreading = spreading;
        let c = *self.node.config();
        if (c.timing.full_us, c.path_hash_size) != (timing.full_us, path_hash_size) {
            self.node.set_config(Config { timing, path_hash_size, ..c });
        }
    }

    pub fn set_name(&mut self, name: &str) {
        self.node.set_config(Config { name: Name::new(name), ..*self.node.config() });
    }

    pub fn set_position(&mut self, here: Option<LatLon>) {
        self.here = here;
    }

    /// Tells everybody that we are here. Our position goes along only if
    /// `where_too`.
    pub fn introduce(&mut self, where_too: bool) -> bool {
        let at = self.here.filter(|_| where_too).and_then(|p| Position::new(p.lat / 10, p.lon / 10));
        self.open && self.node.advertise(self.now, Reach::Everyone, at).is_ok()
    }

    /// Adds somebody whose key came another way, or who was stored.
    pub fn add_peer(&mut self, p: Peer) -> bool {
        let id = self.node.add_contact(p);
        if let Some(id) = id {
            self.settle(id.0.into());
        }
        id.is_some()
    }

    pub fn add_channel(&mut self, c: hand_meshcore::Channel) -> bool {
        let id = self.node.add_channel(c);
        if let Some(id) = id {
            self.settle(PEERS + usize::from(id.0));
        }
        id.is_some()
    }

    /// The conversation with the owner of this key, minutes since they were
    /// heard, and the repeaters in between.
    #[must_use]
    pub fn whose_key(&self, key: &PublicKey) -> Option<(u32, Option<(u32, u8)>)> {
        let id = self.node.find(key).filter(|id| !self.node_leaves(id.0.into()))?;
        let p = self.node.contact(id)?;
        let heard = (p.heard != 0).then(|| (self.minutes_since(p.heard), p.hops.unwrap_or(0)));
        Some((self.id_of(id.0.into()), heard))
    }

    /// Everybody who told where they are.
    pub fn pins(&self) -> impl Iterator<Item = Pin> + '_ {
        let all = self.node.contacts().filter(|c| c.1.kind == model::Kind::Person && !self.node_leaves(c.0.0.into()));
        all.filter_map(|(_, c)| Some(Pin { at: World::new(lat_lon(c.position?)), name: c.name.as_str().into() }))
    }

    // ---- The radio ----

    /// A packet has come. The screens should hear of the notice.
    pub fn receive(&mut self, raw: &[u8], signal: Signal) -> Option<Notice> {
        if !self.open {
            return None;
        }
        let news = self.node.receive(self.now, raw, signal)?;
        let seen = Seen::of(news)?;
        Some(self.note(seen))
    }

    /// What has waited long enough. Call it until it returns nothing.
    pub fn tick(&mut self) -> Option<Notice> {
        if self.leaving.is_some_and(|l| l.until <= self.now.ms) {
            self.let_go();
        }
        if self.open && self.now.unix != 0 && !self.node.config().silent {
            self.go_on();
        }
        #[cfg(feature = "mesh-sends")]
        if self.trace_is_late() {
            return Some(Notice::Changed);
        }
        while let Some(news) = self.node.tick(self.now) {
            if let Some(seen) = Seen::of(news) {
                return Some(self.note(seen));
            }
        }
        None
    }

    /// The next packet to send, if one is due. Report what became of it
    /// before asking again.
    pub fn outgoing(&mut self, out: &mut [u8; MAX_PACKET]) -> Option<usize> {
        if self.open { self.node.outgoing(self.now, out) } else { None }
    }

    /// One of the mesh that was not given to the node yet.
    fn stands_by(k: &Kept) -> bool {
        k.delivery == Some(Delivery::Waiting) && k.id.is_none() && usize::from(k.chat) < POST
    }

    /// Sends what was written while the radio was off, what still waited when the device was switched off, and what the
    /// owner sends again.
    fn go_on(&mut self) {
        while let Some(i) = self.oldest(Self::stands_by) {
            let Some(k) = self.kept.lines[i] else { return };
            let sent = if self.now.unix.saturating_sub(k.at) > TOO_OLD {
                None
            } else {
                // Nobody knows whether it was out before.
                match self.hand_over(k.chat.into(), &k.text, k.sent, true) {
                    // They go one after the other.
                    Err(SendError::Full | SendError::Silent) => return,
                    sent => sent.ok(),
                }
            };
            self.change(i, |k| {
                k.id = sent;
                if sent.is_none() {
                    k.delivery = Some(Delivery::Failed);
                }
            });
        }
    }

    /// The packet is out. True if a message shows it.
    pub fn sent(&mut self, airtime_us: u32) -> bool {
        let Some(id) = self.node.sent(self.now, airtime_us) else { return false };
        let at = self.oldest(|k| k.delivery == Some(Delivery::Waiting) && k.id == Some(id));
        if let Some(i) = at {
            self.change(i, |k| k.delivery = Some(Delivery::Sent));
        }
        at.is_some()
    }

    /// Somebody else is sending; the packet comes again later.
    pub fn busy(&mut self) {
        self.node.channel_busy(self.now);
    }

    /// The law leaves no time for it now. It comes again after so many ms.
    pub fn hold(&mut self, ms: u64) {
        self.node.hold(self.now, ms);
    }

    /// The radio will not send the packet.
    pub fn refused(&mut self) {
        self.node.refused();
    }

    /// When to call [`tick`](Self::tick) and [`outgoing`](Self::outgoing)
    /// next, in the milliseconds of [`set_time`](Self::set_time).
    #[must_use]
    pub fn wake_at(&self) -> Option<u64> {
        let leaving = self.leaving.map(|l| l.until);
        // The node was full, or has just been allowed to send.
        let ready = self.now.unix != 0 && !self.node.config().silent;
        let next = (ready && self.oldest(Self::stands_by).is_some()).then_some(self.now.ms + 500);
        #[cfg(feature = "mesh-sends")]
        let leaving = [leaving, self.kept.inquiry.wake_at()].into_iter().flatten().min();
        [self.node.wake_at(), leaving, next].into_iter().flatten().min().filter(|_| self.open)
    }

    // ---- What is kept ----

    /// The number of a conversation outside of here. It is of one place, and
    /// of whoever has it now.
    fn id_of(&self, chat: usize) -> u32 {
        chat as u32 | self.kept.rooms.get(chat).map_or(0, |r| u32::from(r.before)) << 8
    }

    /// The place with this number, unless somebody else has it by now.
    fn seat(&self, id: u32) -> Option<usize> {
        let chat = id as usize & 0xff;
        (chat < CHATS && self.id_of(chat) == id && !self.node_leaves(chat)).then_some(chat)
    }

    fn node_leaves(&self, chat: usize) -> bool {
        self.leaving.is_some_and(|l| l.node && l.chat == chat)
    }

    /// What was written there is deleted, though it can still come back.
    fn is_hidden(&self, chat: usize) -> bool {
        self.leaving.is_some_and(|l| l.chat == chat)
    }

    /// Hides something, and deletes for good what was hidden before.
    fn hide(&mut self, chat: usize, node: bool) {
        self.let_go();
        self.leaving = Some(Leaving { chat, node, until: self.now.ms.saturating_add(UNDO_MS) });
    }

    /// Too late for Undo.
    pub(crate) fn let_go(&mut self) {
        let Some(l) = self.leaving.take() else { return };
        if l.node {
            self.node.remove_contact(ContactId(l.chat as u16));
            self.remove_friend(l.chat);
            self.remove_number(l.chat);
            self.forget(l.chat);
            return;
        }
        self.empty(l.chat);
    }

    /// Deletes what was written there, and keeps the partner.
    fn empty(&mut self, chat: usize) {
        let Some(was) = self.kept.rooms.get(chat) else { return };
        // The same partner has it, so that its number stays as well.
        let room = Room {
            notify: was.notify,
            share_position: was.share_position,
            taken: was.taken,
            before: was.before,
            emptied: true,
            ..Room::NEW
        };
        self.forget(chat);
        self.kept.rooms[chat] = room;
        self.touch(chat, 0);
        if chat < PEERS {
            self.node.set_written(ContactId(chat as u16), false);
        }
    }

    /// Somebody whom the owner has neither written to nor kept nor made a
    /// favourite. A channel is nobody.
    pub(crate) fn is_stranger(&self, chat: usize) -> bool {
        if is_text(chat) {
            return !self.is_known(chat);
        }
        if let Some(f) = self.friend(chat) {
            return !f.lasting;
        }
        let who = u16::try_from(chat).ok().filter(|_| chat < PEERS);
        who.and_then(|i| self.node.contact(ContactId(i))).is_some_and(|c| !c.lasting && !c.favourite)
    }

    /// While too many strangers have written, the conversation of one of them
    /// goes, but not the one at `new`: first what was read and not answered,
    /// then the oldest. The owner's own people have nothing to do with it.
    /// Half of the places that these leave stays for those who only tell that
    /// they are there, so that everybody can be heard of.
    fn thin_out(&mut self, new: usize) {
        loop {
            let (mut own, mut strangers, mut first) = (0, 0, None);
            for (id, c) in self.node.contacts() {
                let chat = usize::from(id.0);
                if !self.is_stranger(chat) {
                    own += 1;
                } else if c.written {
                    strangers += 1;
                    let r = &self.kept.rooms[chat];
                    let rank = (r.unread > 0, r.turn, chat);
                    if chat != new && first.is_none_or(|f| rank < f) {
                        first = Some(rank);
                    }
                }
            }
            match first {
                Some((_, _, chat)) if strangers > ((PEERS - own) / 2).clamp(1, STRANGERS) => self.empty(chat),
                _ => return,
            }
        }
    }

    /// Somebody new has this place.
    fn settle(&mut self, chat: usize) {
        self.forget(chat);
        self.touch(chat, SOON_MS);
        if let Some(r) = self.kept.rooms.get_mut(chat) {
            r.taken = true;
        }
    }

    /// An empty conversation for whoever has this place now.
    fn forget(&mut self, chat: usize) {
        #[cfg(feature = "mesh-sends")]
        self.kept.inquiry.forget(chat);
        if self.is_hidden(chat) {
            self.leaving = None;
        }
        self.kept.lines.iter_mut().filter(|l| l.is_some_and(|l| usize::from(l.chat) == chat)).for_each(|l| *l = None);
        self.clear_draft(chat);
        if let Some(r) = self.kept.rooms.get_mut(chat) {
            r.draft.wipe();
            let was = core::mem::replace(r, Room::NEW);
            r.before = was.before.wrapping_add(was.taken.into());
            if was.stored != 0 {
                let free = self.gone.iter_mut().find(|g| **g == 0);
                debug_assert!(free.is_some(), "more were stored than there are places");
                if let Some(free) = free {
                    *free = was.stored;
                }
            }
        }
    }

    fn desk(&self, chat: usize) -> Option<usize> {
        self.kept.desks.iter().position(|d| d.chat.is_some_and(|c| usize::from(c) == chat))
    }

    /// One that this conversation has, or can have: short texts lie elsewhere as well.
    fn desk_for(&self, chat: usize) -> Option<usize> {
        let free = |d: &Desk| d.chat.is_none() || d.text.len() <= 240;
        self.desk(chat).or_else(|| self.kept.desks.iter().position(free)).filter(|_| (POST..TEXTS).contains(&chat))
    }

    /// Gives it one, with what is written there.
    fn take_desk(&mut self, chat: usize) -> Option<usize> {
        let i = self.desk_for(chat)?;
        let Letters { desks, rooms, .. } = &mut *self.kept;
        let d = &mut desks[i];
        if d.chat != Some(chat as u8) {
            if let Some(old) = d.chat.and_then(|c| rooms.get_mut(usize::from(c))) {
                old.draft = d.text.as_str().into();
            }
            d.text.wipe();
            d.text.push_str(&rooms.get(chat)?.draft);
            d.chat = Some(chat as u8);
        }
        Some(i)
    }

    /// What is being written there.
    fn written(&self, chat: usize) -> &str {
        match self.desk(chat) {
            Some(i) => &self.kept.desks[i].text,
            None => self.kept.rooms.get(chat).map_or("", |r| &r.draft),
        }
    }

    fn clear_draft(&mut self, chat: usize) {
        if let Some(i) = self.desk(chat) {
            self.kept.desks[i].chat = None;
            self.kept.desks[i].text.wipe();
        }
        if let Some(r) = self.kept.rooms.get_mut(chat) {
            r.draft.wipe();
        }
    }

    /// The conversation is to be stored in so many milliseconds.
    fn touch(&mut self, chat: usize, delay: u64) {
        let due = self.now.ms.saturating_add(delay);
        if let Some(r) = self.kept.rooms.get_mut(chat) {
            r.due = r.due.min(due);
        }
    }

    fn keep(&mut self, k: Kept) {
        self.turn += 1;
        let chat = usize::from(k.chat);
        if let Some(r) = self.kept.rooms.get_mut(chat) {
            (r.last, r.turn) = (Some(k), self.turn);
        }
        self.kept.lines[self.next] = Some(k);
        self.next = (self.next + 1) % LINES;
    }

    /// The place of the oldest message with something.
    fn oldest(&self, with: impl Fn(&Kept) -> bool) -> Option<usize> {
        let all = (0..LINES).map(|i| (self.next + i) % LINES);
        all.into_iter().find(|i| self.kept.lines[*i].as_ref().is_some_and(&with))
    }

    /// Changes the message at a place.
    fn change(&mut self, i: usize, f: impl FnOnce(&mut Kept)) {
        let Some(k) = self.kept.lines.get_mut(i).and_then(Option::as_mut) else { return };
        f(k);
        k.unsaved = true;
    }

    /// The store's number for a conversation, and how many of its messages
    /// are here and not there; for message `back`, unless that is here.
    pub(crate) fn in_store(&self, chat: u32, back: usize) -> Option<(u32, usize)> {
        let (mut here, mut new) = (0, 0);
        let chat = self.seat(chat).filter(|c| !self.is_hidden(*c))?;
        for k in self.lines(chat) {
            (here, new) = (here + 1, new + usize::from(k.stored == 0));
        }
        let stored = self.kept.rooms[chat].stored;
        (stored != 0 && back >= here).then(|| (stored, back - new))
    }

    pub(crate) fn line(&self, k: &Kept) -> Line {
        let (author, text, at) = (k.author, k.text, self.local(k.at));
        let when = || self.local(k.sent);
        let far = k.sent.abs_diff(k.at) > FAR;
        let sent = match k.fresh {
            _ if k.delivery.is_some() => None,
            Freshness::Old => Some(SentTime::Earlier(when())),
            Freshness::Ahead => Some(SentTime::Ahead(when())),
            Freshness::New if (is_channel(k.chat.into()) || is_text(k.chat.into())) && far => {
                Some(SentTime::At(when()))
            }
            Freshness::New => None,
        };
        let (hops, dbm, unproven, delivery, aside) = (k.hops, k.dbm, k.unproven, k.delivery, k.aside);
        let [whole, picture] = [k.long, k.picture].map(|n| (n != 0).then_some((n, k.stored)));
        Line { author, text, whole, picture, aside, at, sent, hops, dbm, unproven, delivery }
    }

    /// The messages of a conversation, the last one first.
    fn lines(&self, chat: usize) -> impl Iterator<Item = &Kept> {
        let all = (1..=LINES).map(move |i| &self.kept.lines[(self.next + LINES - i) % LINES]);
        let hidden = self.is_hidden(chat);
        all.flatten().filter(move |k| usize::from(k.chat) == chat && !hidden)
    }

    /// The conversations, the latest first, whose name or messages have a word
    /// that begins with `what`. Each comes once, with its newest message that
    /// has it. Only the newest long ones are read whole.
    pub(crate) fn find(&self, what: &str, whole: &Whole<'_>, hit: &mut dyn FnMut(Hit)) {
        let mut key = Str::<48>::new();
        what.trim().chars().for_each(|c| fold(c, |c| key.push_str(c.encode_utf8(&mut [0; 4]))));
        if key.is_empty() {
            return;
        }
        // What was found must be seen in a short line.
        let part = |text: &str| -> Option<Str<64>> {
            let at = word_at(text, &key)?;
            let (dots, from) = if at > 20 { ("…", at) } else { ("", 0) };
            Some(text!("{dots}{}", text.get(from..).unwrap_or("")))
        };
        let mut reads = MOST_READ;
        let mut in_message = |k: &Kept| {
            let mut found = part(&k.text);
            if found.is_none() && k.long != 0 && reads > 0 {
                reads -= 1;
                whole(k.stored, &mut |text| found = part(text));
            }
            found
        };
        let (order, n) = self.inbox();
        for c in order.iter().take(n).map(|c| usize::from(*c)) {
            let found = self.lines(c).find_map(|k| Some((k, in_message(k)?)));
            let name = self.name(c);
            if found.is_none() && word_at(&name, &key).is_none() {
                continue;
            }
            let Some((k, text)) = found.or_else(|| self.lines(c).next().map(|k| (k, k.text.as_str().into()))) else {
                continue;
            };
            let detail = match k.author.is_empty() {
                true => text.as_str().into(),
                false => text!("{}: {text}", k.author),
            };
            hit(Hit { kind: Kind::Message, id: self.id_of(c), title: name.as_str().into(), detail });
        }
    }

    fn local(&self, unix: u32) -> Moment {
        let l = self.zone.rule(&ZoneRule::UTC).to_local(unix.into());
        Moment { day: l.day, minute: (l.secs / 60) as u16 }
    }

    fn minutes_since(&self, unix: u32) -> u32 {
        self.now.unix.saturating_sub(unix) / 60
    }

    /// Which place in the table of chats this is, in the common model.
    fn place(&self, chat: usize) -> Option<Place> {
        if is_text(chat) {
            return Address::new(Network::Sms, self.number(chat)?.number.as_bytes()).map(Place::Direct);
        }
        if chat >= POST {
            return Address::new(Network::Reticulum, &self.friend(chat)?.address).map(Place::Direct);
        }
        match chat.checked_sub(PEERS) {
            None => Some(Place::Direct(self.node.contact(ContactId(chat as u16))?.card().address)),
            Some(i) => {
                let id = ChannelId(i as u8);
                let c = self.node.channel(id)?.card(id);
                Some(Place::Channel { network: c.network, number: c.number })
            }
        }
    }

    /// The name to show. Anybody can take a name that somebody else has here:
    /// then each of them has the end of their key behind it.
    fn name(&self, chat: usize) -> Str<32> {
        if is_text(chat) {
            return self.text_name(chat);
        }
        let name = self.own_name(chat);
        let Some(Place::Direct(address)) = self.place(chat) else { return name };
        let there = |c: usize| c != chat && self.place(c).is_some() && !self.node_leaves(c);
        if !(0..TEXTS).any(|c| there(c) && alike(&name, &self.own_name(c))) {
            return name;
        }
        // So short that every list and title has room for all of it.
        let (short, _) = UI_BOLD.fit(&name[..name.floor_char_boundary(22)], 90);
        let mut out: Str<32> = text!("{} …", short.trim_end());
        for b in address.bytes().iter().rev().take(3).rev() {
            _ = write!(out, "{b:02x}");
        }
        out
    }

    fn own_name(&self, chat: usize) -> Str<32> {
        if chat >= POST {
            return self.friend(chat).map_or(Str::new(), Friend::shown);
        }
        match chat.checked_sub(PEERS) {
            None => self.node.contact(ContactId(chat as u16)).map(|c| c.name),
            Some(i) => self.node.channel(ChannelId(i as u8)).map(|c| c.name),
        }
        .map_or(Str::new(), |n| n.as_str().into())
    }

    fn note(&mut self, seen: Seen) -> Notice {
        match seen {
            Seen::Advert { new: Some(id) } => {
                self.settle(id.0.into());
            }
            Seen::Advert { new: None } => {}
            #[cfg(feature = "mesh-sends")]
            Seen::Found(found) => return self.found(found),
            Seen::Text { chat, author, text, sent, fresh, hops, dbm, key } => {
                #[cfg(feature = "mesh-sends")]
                let author = key.map_or(author, |k| self.writer(k));
                let channel = chat & 0x100 != 0;
                let chat = if channel { PEERS + usize::from(chat & 0xff) } else { usize::from(chat) };
                if self.is_hidden(chat) {
                    // It begins anew with this one; a node that was deleted
                    // stays away.
                    let node = self.node_leaves(chat);
                    self.let_go();
                    if node {
                        return Notice::Changed;
                    }
                }
                // Whoever records a packet can send it again. In a channel
                // nothing else keeps the same words from coming twice.
                // In a room the writer may have got a name since then.
                let same = |k: &Kept| {
                    k.delivery.is_none() && k.sent == sent && k.text == text && (key.is_some() || k.author == author)
                };
                if self.lines(chat).any(same) {
                    return Notice::Changed;
                }
                // A person's time is judged by the node.
                let ahead = channel && self.now.unix != 0 && sent > self.now.unix.saturating_add(AHEAD);
                let fresh = if ahead { Freshness::Ahead } else { fresh };
                let Some(r) = self.kept.rooms.get_mut(chat) else { return Notice::Changed };
                r.unread += 1;
                if r.unread == 1 {
                    // Everything before it has been read, which may not be
                    // written down yet.
                    r.read = r.read.max(r.last_stored);
                }
                // The way there is as good as the way back.
                let way = || Some(self.node.contact(ContactId(chat as u16))?.path?.repeaters().count() as u8);
                let hops = hops.or_else(|| way().filter(|_| chat < PEERS));
                // "Show only" and "Nothing" leave it to the inbox.
                let quiet = r.notify >= 2;
                let at = self.now.unix;
                let k = Kept { chat: chat as u8, author, text, at, sent, fresh, hops, dbm: Some(dbm), ..Kept::NEW };
                self.keep(k);
                self.touch(chat, SOON_MS);
                self.thin_out(chat);
                if !quiet {
                    let from = self.name(chat);
                    let text: Str<64> =
                        if author.is_empty() { text.as_str().into() } else { text!("{author}: {text}") };
                    return Notice::Message { from, text, chat: self.id_of(chat), stranger: self.is_stranger(chat) };
                }
            }
            Seen::Moved(id, to) => {
                let by = match to {
                    Move::Relayed(hash, n) => {
                        let who = self.node.repeater(&hash[..n]).and_then(|r| self.node.contact(r));
                        Delivery::Relayed(who.map_or(Str::new(), |c| c.name.as_str().into()))
                    }
                    Move::Delivered => Delivery::Delivered,
                    Move::Failed => Delivery::Failed,
                };
                if let Some(i) = self.oldest(|k| k.id == Some(id)) {
                    self.change(i, |k| {
                        // In a channel nobody confirms anything. Once it is out, it has not failed.
                        let out = is_channel(k.chat.into()) && k.delivery != Some(Delivery::Waiting);
                        if !(out && by == Delivery::Failed) {
                            k.delivery = Some(by);
                        }
                        if !matches!(by, Delivery::Relayed(_)) {
                            // The number is used again some day.
                            k.id = None;
                        }
                    });
                }
            }
        }
        Notice::Changed
    }

    /// Gives a text to the network, with the time at which it was written.
    fn hand_over(&mut self, chat: usize, text: &str, sent: u32, again: bool) -> Result<MessageId, SendError> {
        let time = Some(sent).filter(|t| *t != 0);
        let sent = match chat.checked_sub(PEERS) {
            None => self.node.send_text_of(self.now, ContactId(chat as u16), text, time, again),
            Some(i) => self.node.send_to_channel_of(self.now, ChannelId(i as u8), text, time),
        };
        if let Ok(id) = sent {
            // Whatever had this number before is long over.
            self.kept.lines.iter_mut().flatten().filter(|k| k.id == Some(id)).for_each(|k| k.id = None);
        }
        sent
    }

    fn say(&mut self, chat: usize, text: &str) -> bool {
        if is_text(chat) {
            return self.say_to_number(chat, text);
        }
        if chat >= POST {
            return self.say_to_friend(chat, text);
        }
        if self.is_hidden(chat) {
            self.let_go();
        }
        let at = self.now.unix;
        // Not before one that was written earlier.
        let first = !self.lines(chat).any(Self::stands_by);
        let sent = if first { self.hand_over(chat, text, at, false) } else { Err(SendError::Full) };
        let (id, delivery) = match sent {
            Ok(id) => (Some(id), Some(Delivery::Waiting)),
            // Until the radio is on, or has sent the others.
            Err(SendError::Silent | SendError::Full) => (None, Some(Delivery::Waiting)),
            Err(_) => (None, Some(Delivery::Failed)),
        };
        self.keep(Kept { chat: chat as u8, text: text.into(), at, sent: at, delivery, id, ..Kept::NEW });
        self.touch(chat, SOON_MS);
        true
    }

    /// Conversations with something in them, the latest first: their places
    /// in the table, and how many there are.
    fn inbox(&self) -> ([u8; CHATS], usize) {
        let (mut order, mut n) = ([0; CHATS], 0);
        for (c, r) in self.kept.rooms.iter().enumerate() {
            // What was begun must be found again, and channels are places to
            // go even while nobody speaks.
            let any = !self.is_hidden(c) && (r.last.is_some() || !self.written(c).is_empty());
            if any || is_channel(c) && self.place(c).is_some() {
                (order[n], n) = (c as u8, n + 1);
            }
        }
        let turn = |c: &u8| (core::cmp::Reverse(self.kept.rooms[usize::from(*c)].turn), *c);
        order[..n].sort_unstable_by_key(turn);
        (order, n)
    }

    /// Everybody, the last one heard first.
    fn nearest_in_time(&self) -> ([u8; PEERS + FRIENDS], usize) {
        let (mut order, mut n) = ([0; PEERS + FRIENDS], 0);
        let friends = (POST..TEXTS).filter(|c| self.friend(*c).is_some());
        let peers = self.node.contacts().map(|c| usize::from(c.0.0));
        for chat in peers.chain(friends).filter(|c| !self.node_leaves(*c)) {
            (order[n], n) = (chat as u8, n + 1);
        }
        let heard = |i: &u8| {
            let peer = self.node.contact(ContactId((*i).into())).map(|c| c.heard);
            core::cmp::Reverse(peer.or_else(|| self.friend((*i).into()).map(|f| f.heard)).unwrap_or(0))
        };
        order[..n].sort_unstable_by_key(heard);
        (order, n)
    }

    fn channel_card(&self, id: ChannelId) -> Option<Channel> {
        let c = self.node.channel(id)?.card(id);
        let chat = PEERS + usize::from(id.0);
        let r = &self.kept.rooms[chat];
        Some(Channel {
            id: id.0.into(),
            name: c.name.as_str().into(),
            net: Net::MeshCore,
            public: c.public,
            // Nobody counts to whom a key was given.
            people: 0,
            key_bits: c.key_bits,
            heard: self.lines(chat).find(|k| k.delivery.is_none()).map(|k| self.local(k.at)),
            notify: r.notify,
            share_position: r.share_position,
            chat: self.id_of(chat),
        })
    }
}

/// The news of the node that the screens show, without its borrows.
#[allow(clippy::large_enum_variant, reason = "without an allocator there is no box")]
enum Seen {
    Advert {
        new: Option<ContactId>,
    },
    Text {
        /// A contact, or with 0x100 a channel.
        chat: u16,
        author: Str<32>,
        text: Str<240>,
        sent: u32,
        fresh: Freshness,
        hops: Option<u8>,
        dbm: i16,
        /// In a room: the beginning of the writer's key.
        key: Option<[u8; 4]>,
    },
    Moved(MessageId, Move),
    #[cfg(feature = "mesh-sends")]
    Found(way::Found),
}

enum Move {
    Relayed([u8; 3], usize),
    Delivered,
    Failed,
}

impl Seen {
    fn of(e: News<'_>) -> Option<Self> {
        Some(match e {
            News::Advert { contact, new, .. } => Self::Advert { new: contact.filter(|_| new) },
            News::Text { from, text, sent_at, freshness, hops, direct, signal } => Self::Text {
                chat: from.0,
                author: Str::new(),
                text: text.into(),
                sent: sent_at,
                fresh: freshness,
                // Along a known way the packet does not count: see `note`.
                hops: (!direct).then_some(hops),
                dbm: signal.rssi_dbm,
                key: None,
            },
            News::Post { room, author, text, sent_at, freshness, signal } => Self::Text {
                chat: room.0,
                author: text!("{:02x}{:02x}", author[0], author[1]),
                text: text.into(),
                sent: sent_at,
                fresh: freshness,
                hops: None,
                dbm: signal.rssi_dbm,
                key: Some(author),
            },
            News::ChannelText { channel, sender, text, sent_at, hops, signal } => Self::Text {
                chat: 0x100 | u16::from(channel.0),
                author: Name::new(sender).as_str().into(),
                text: text.into(),
                sent: sent_at,
                // The node knows no order in channels: see `note`.
                fresh: Freshness::New,
                hops: Some(hops),
                dbm: signal.rssi_dbm,
                key: None,
            },
            News::Relayed { message, by } => {
                let mut hash = [0; 3];
                let n = by.len().min(3);
                hash[..n].copy_from_slice(&by[..n]);
                Self::Moved(message, Move::Relayed(hash, n))
            }
            News::Delivered { message } => Self::Moved(message, Move::Delivered),
            News::Failed { message } => Self::Moved(message, Move::Failed),
            #[cfg(feature = "mesh-sends")]
            other => Self::Found(way::Found::of(&other)?),
            #[cfg(not(feature = "mesh-sends"))]
            _ => return None,
        })
    }
}

impl Messages for Talk<'_> {
    fn unread(&self) -> u32 {
        self.kept.rooms.iter().enumerate().filter(|(c, _)| !self.is_hidden(*c)).map(|(_, r)| r.unread).sum()
    }
    fn unread_from(&self) -> Str<48> {
        let mut s = Str::new();
        let (order, n) = self.inbox();
        for c in
            order[..n].iter().map(|c| usize::from(*c)).filter(|c| self.kept.rooms[*c].unread > 0 && !self.is_hidden(*c))
        {
            s.push_str(if s.is_empty() { "" } else { ", " });
            let name = self.name(c);
            // First names do for people.
            s.push_str(if is_channel(c) { &name } else { name.split(' ').next().unwrap_or("") });
        }
        s
    }
    fn chats(&self) -> usize {
        self.inbox().1
    }
    fn chat_row(&self, i: usize) -> Option<Chat> {
        let (order, n) = self.inbox();
        self.chat(self.id_of((*order[..n].get(i)?).into()))
    }
    fn whereabouts(&self, chat: u32) -> Option<World> {
        let i = self.seat(chat).filter(|i| *i < PEERS)?;
        Some(World::new(lat_lon(self.node.contact(ContactId(i as u16))?.position?)))
    }
    fn chat(&self, id: u32) -> Option<Chat> {
        let c = self.seat(id)?;
        self.place(c)?;
        // What became of a message of ours is known only there.
        let room = (!self.is_hidden(c)).then_some(&self.kept.rooms[c]);
        let last = self.lines(c).next().or(room.and_then(|r| r.last.as_ref()));
        Some(Chat {
            id,
            net: match c {
                _ if is_text(c) => Net::Sms,
                POST.. => Net::Reticulum,
                _ => Net::MeshCore,
            },
            name: self.name(c),
            author: last.map_or(Str::new(), |k| k.author),
            mine: last.is_some_and(|k| k.delivery.is_some()),
            text: last.map_or(Str::new(), |k| k.text.as_str().into()),
            picture: last.is_some_and(|k| k.picture != 0),
            at: last.map_or(self.local(self.now.unix), |k| self.local(k.at)),
            unread: room.map_or(0, |r| r.unread),
            channel: c.checked_sub(PEERS).filter(|_| c < POST).map(|c| c as u32),
            // Of a number it says nothing: the number is what one sees.
            stranger: !is_text(c) && self.is_stranger(c),
        })
    }
    fn message(&self, chat: u32, back: usize) -> Option<Line> {
        let k = self.lines(self.seat(chat)?).nth(back)?;
        Some(self.line(k))
    }
    /// [`Joined`](crate::Joined) has the picture, and the store.
    fn send_picture(&mut self, _: u32, _: usize, _: u8) -> bool {
        false
    }
    fn draft(&mut self, chat: u32) -> Option<&mut dyn TextBuf> {
        let chat = self.seat(chat)?;
        self.place(chat)?;
        // It may be changed now. All of it is written each time.
        self.touch(chat, if self.written(chat).len() > 240 { REST_MS } else { SOON_MS });
        // Whoever somebody is writing to does not make room for others.
        let id = ContactId(chat as u16);
        if chat >= POST {
            if !self.written(chat).is_empty() {
                self.keep_friend(chat);
                self.keep_number(chat);
            }
        } else if !self.kept.rooms[chat].draft.is_empty() && self.node.contact(id).is_some_and(|c| !c.lasting) {
            self.node.set_lasting(id, true);
        }
        if let Some(i) = self.take_desk(chat) {
            return Some(&mut self.kept.desks[i].text);
        }
        self.kept.rooms.get_mut(chat).map(|r| &mut r.draft as &mut dyn TextBuf)
    }
    /// [`Joined`](crate::Joined) knows which radio sends.
    fn can_write(&self, chat: u32) -> bool {
        self.seat(chat).is_some_and(|c| self.place(c).is_some())
    }
    fn limit(&self, chat: u32) -> usize {
        match chat as usize & 0xff {
            0..PEERS => MAX_TEXT,
            PEERS..POST => self.node.channel_text_limit(),
            chat if (POST..TEXTS).contains(&chat) && self.desk_for(chat).is_some() => LONGEST,
            _ => LONGEST_TEXT,
        }
    }
    fn send(&mut self, chat: u32) {
        let limit = self.limit(chat);
        let Some(chat) = self.seat(chat) else { return };
        // Too long a text stays to be shortened. One that has more than a
        // bubble goes to the store first: see `Mail::send`.
        let text = self.written(chat).trim();
        if (1..=limit.min(240)).contains(&text.len()) {
            let text: Str<240> = text.into();
            // What cannot be sent stays.
            if self.say(chat, &text) {
                self.clear_draft(chat);
            }
        }
    }
    /// The store has it, not we: see [`Mail`].
    fn letter(&mut self, _: u32) -> Option<&mut dyn TextBuf> {
        None
    }
    fn letter_chat(&self, stored: u32) -> Option<u32> {
        let c = self.kept.rooms.iter().position(|r| r.stored == stored && stored != 0)?;
        (!self.is_hidden(c)).then(|| self.id_of(c))
    }
    fn has_unsent(&self, chat: u32) -> bool {
        self.seat(chat).is_some_and(|c| self.unsent(c).is_some())
    }
    fn send_again(&mut self, chat: u32) -> bool {
        let Some(i) = self.seat(chat).and_then(|c| self.unsent(c)).filter(|_| self.now.unix != 0) else { return false };
        // It is still the same message for its receiver, whom it may have
        // reached. Only the day in which it is tried begins anew.
        let now = self.now.unix;
        self.change(i, |k| (k.at, k.delivery) = (now, Some(Delivery::Waiting)));
        true
    }
    fn send_position(&mut self, chat: u32) {
        if let (Some(p), Some(chat)) = (self.here, self.seat(chat)) {
            let part = |v: i32| -> Str<16> {
                let v10 = v.unsigned_abs() / 100;
                text!("{}{}.{:05}", if v < 0 { "-" } else { "" }, v10 / 100_000, v10 % 100_000)
            };
            let at: Str<40> = text!("geo:{},{}", part(p.lat), part(p.lon));
            self.say(chat, &at);
        }
    }
    fn delete_chat(&mut self, chat: u32) {
        if let Some(chat) = self.seat(chat).filter(|c| self.place(*c).is_some()) {
            self.hide(chat, false);
        }
    }
    fn restore_chat(&mut self) -> bool {
        self.leaving.take().is_some()
    }
    fn mark_read(&mut self, chat: u32) {
        // Whoever opens it goes on there.
        if self.seat(chat).is_some_and(|c| self.is_hidden(c)) {
            self.let_go();
        }
        if let Some(chat) = self.seat(chat)
            && core::mem::take(&mut self.kept.rooms[chat].unread) > 0
        {
            self.touch(chat, SOON_MS);
        }
    }
}

impl MeshNet for Talk<'_> {
    fn listening(&self) -> Option<u32> {
        self.listens.map(|since| (self.now.ms.saturating_sub(since) / 60_000) as u32)
    }
    fn nodes(&self) -> usize {
        self.nearest_in_time().1
    }
    fn node(&self, i: usize) -> Option<Node> {
        let (order, n) = self.nearest_in_time();
        let id = *order[..n].get(i)?;
        if let Some(f) = self.friend(id.into()) {
            let chat = self.id_of(id.into());
            let heard = if f.heard == 0 { None } else { Some(self.minutes_since(f.heard)) };
            return Some(Node {
                id: chat,
                net: Net::Reticulum,
                stranger: !f.lasting,
                name: self.name(id.into()),
                heard,
                hops: f.hops,
                chat: Some(chat),
                ..Node::default()
            });
        }
        let c = self.node.contact(ContactId(id.into()))?;
        let away = match (c.position.map(lat_lon), self.here) {
            (None, _) => Away::Untold,
            (_, None) => Away::Somewhere,
            (Some(to), Some(me)) => {
                Away::At((distance_mm(me, to) / 1000) as u32, (u32::from(bearing(me, to)) + 50) as u16 / 100)
            }
        };
        Some(Node {
            id: self.id_of(id.into()),
            net: Net::MeshCore,
            stranger: self.is_stranger(id.into()),
            name: self.name(id.into()),
            kind: kind(c.kind),
            away,
            heard: Some(self.minutes_since(c.heard)),
            hops: None,
            bars: c.signal.map_or(1, |s| s.bars(self.spreading)),
            chat: matches!(c.kind, model::Kind::Person | model::Kind::Room).then_some(self.id_of(id.into())),
        })
    }
    fn channels(&self) -> usize {
        self.node.channels().count()
    }
    fn channel(&self, i: usize) -> Option<Channel> {
        let id = self.node.channels().nth(i)?.0;
        self.channel_card(id)
    }
    fn channel_by_id(&self, id: u32) -> Option<Channel> {
        self.channel_card(ChannelId(u8::try_from(id).ok()?))
    }
    fn set_channel(&mut self, id: u32, notify: u8, share_position: bool) {
        if let Some(r) = self.kept.rooms.get_mut(PEERS + id as usize) {
            (r.notify, r.share_position) = (notify, share_position);
            self.touch(PEERS + id as usize, 0);
        }
    }
    fn new_key(&mut self, id: u32) {
        let id = ChannelId(id as u8);
        let Some(name) = self.node.channel(id).map(|c| c.name) else { return };
        self.let_go();
        let mut key = [0; 16];
        (self.random)(&mut key);
        self.node.remove_channel(id);
        // The first free place is at or before the one just left, so the
        // history goes along.
        let new = self.node.add_channel(hand_meshcore::Channel::new(name.as_str(), &key));
        if let Some(new) = new.filter(|n| *n != id) {
            let (from, to) = (PEERS + usize::from(id.0), PEERS + usize::from(new.0));
            self.kept
                .lines
                .iter_mut()
                .flatten()
                .filter(|k| usize::from(k.chat) == from)
                .for_each(|k| k.chat = to as u8);
            let was = core::mem::replace(&mut self.kept.rooms[from], Room::NEW);
            self.kept.rooms[from].before = was.before.wrapping_add(1);
            self.kept.rooms[to] = Room { before: self.kept.rooms[to].before, ..was };
        }
        if let Some(new) = new {
            self.touch(PEERS + usize::from(new.0), 0);
        }
    }
    fn leave(&mut self, id: u32) {
        if let Ok(id) = u8::try_from(id) {
            self.node.remove_channel(ChannelId(id));
            self.forget(PEERS + usize::from(id));
        }
    }
    fn trace(&mut self, i: usize) -> Traced {
        let (order, n) = self.nearest_in_time();
        let Some(id) = order[..n].get(i).filter(|c| usize::from(**c) < PEERS) else { return Traced::No };
        #[cfg(feature = "mesh-sends")]
        return self.trace_to(self.id_of((*id).into()));
        #[cfg(not(feature = "mesh-sends"))]
        {
            _ = id;
            Traced::No
        }
    }
    #[cfg(feature = "mesh-sends")]
    fn introduce(&mut self) -> bool {
        Talk::introduce(self, false)
    }
    #[cfg(feature = "mesh-sends")]
    fn my_link(&self) -> Str<224> {
        self.own_link()
    }
    #[cfg(feature = "mesh-sends")]
    fn make_channel(&mut self, name: &str) -> Option<u32> {
        self.new_channel(name)
    }
    #[cfg(feature = "mesh-sends")]
    fn add_by_text(&mut self, text: &str, name: &str) -> Added {
        self.add_from(text, name)
    }
    #[cfg(feature = "mesh-sends")]
    fn invitation(&self, channel: u32) -> Str<224> {
        self.link_of(channel)
    }
    #[cfg(feature = "mesh-sends")]
    fn way(&self, node: u32) -> Option<Way> {
        self.way_to(node)
    }
    #[cfg(feature = "mesh-sends")]
    fn trace_step(&self, node: u32, i: usize) -> Option<(Str<32>, i8)> {
        self.step_of_trace(node, i)
    }
    #[cfg(feature = "mesh-sends")]
    fn log_in(&mut self, node: u32, password: &str) -> bool {
        self.log_in_to(node, password)
    }
    #[cfg(feature = "mesh-sends")]
    fn ask_status(&mut self, node: u32) -> bool {
        self.ask_status_of(node)
    }
    #[cfg(feature = "mesh-sends")]
    fn find_way(&mut self, node: u32) -> bool {
        self.find_way_to(node)
    }
    #[cfg(feature = "mesh-sends")]
    fn forget_way(&mut self, node: u32) {
        self.forget_way_to(node);
    }
    fn keep_node(&mut self, id: u32) {
        if let Some(chat) = self.seat(id).filter(|c| !is_channel(*c)) {
            if chat < PEERS {
                self.node.set_lasting(ContactId(chat as u16), true);
            }
            self.keep_friend(chat);
            self.touch(chat, SOON_MS);
        }
    }
    fn delete_node(&mut self, id: u32) {
        if let Some(chat) = self.seat(id).filter(|c| !is_channel(*c)) {
            self.hide(chat, true);
        }
    }
}

/// What somebody types to join a channel: its key, as 32 or 64 digits; or its name, if that is its key.
#[cfg(feature = "mesh-sends")]
#[must_use]
pub fn channel_key(text: &str, name: &str) -> Option<hand_meshcore::Channel> {
    use hand_meshcore::Channel;
    let named = |other| if name.is_empty() { other } else { name };
    if text.eq_ignore_ascii_case("public") {
        return Some(Channel::new("Public", &Channel::PUBLIC_KEY));
    }
    // It is made of these letters and no others, so a case or a space that slipped in would be another channel.
    if let Some(rest) = text.strip_prefix('#') {
        let good = !rest.is_empty() && text.len() <= 32 && !rest.contains(|c: char| c.is_whitespace() || c == '#');
        return good.then(|| Channel::open(text).named(named(text)));
    }
    if let Some(key) = parse_key(text) {
        return (!name.is_empty()).then(|| Channel::with_long_key(name, &key.0));
    }
    let mut twice: Str<64> = text.into();
    twice.push_str(text);
    let key = parse_key(&twice).filter(|_| text.len() == 32 && !name.is_empty())?;
    Some(Channel::new(name, key.0.first_chunk()?))
}

/// The key in a contact, as 64 hexadecimal digits.
#[must_use]
pub fn parse_key(s: &str) -> Option<PublicKey> {
    let s = s.trim();
    let mut key = [0; 32];
    if s.len() != 64 {
        return None;
    }
    for (b, h) in key.iter_mut().zip(s.as_bytes().as_chunks::<2>().0) {
        let digit = |c: u8| (c as char).to_digit(16);
        *b = (digit(h[0])? * 16 + digit(h[1])?) as u8;
    }
    Some(PublicKey(key))
}

/// The same conversation in the common model, for whoever stores or sends it
/// on.
impl Talk<'_> {
    #[must_use]
    pub fn address(&self, chat: u32) -> Option<Address> {
        match self.place(self.seat(chat)?)? {
            Place::Direct(a) => Some(a),
            Place::Channel { .. } => None,
        }
    }
}
