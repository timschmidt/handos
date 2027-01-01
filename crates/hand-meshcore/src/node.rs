use core::ops::Range;
use zeroize::Zeroize;

use crate::advert::{About, MAX_DATA};
use crate::crypto::{Identity, PublicKey, hash, open, region_code, sealed_len};
use crate::model::{self, Address, Freshness, Kind, Name, Network, Position, Signal};
use crate::request::Request;
use crate::text::{MAX_TEXT, padded};
use crate::wire::{MAX_PACKET, MAX_PATH, MAX_PAYLOAD, Packet, Path, Route, kind};

/// Kinds of text, in the upper bits of the byte after the time.
mod text_kind {
    pub const PLAIN: u8 = 0;
    pub const REPLY: u8 = 1;
    pub const SIGNED: u8 = 2;
    pub const COMMAND: u8 = 3;
}

// Pauses before an answer, in milliseconds, as in the original.
const ACK_DELAY: u64 = 200;
const RETURN_PATH_DELAY: u64 = 500;
const REPEATED_PATH_DELAY: u64 = 3000;

/// Tries for one message. The last one goes to everybody, in case the known path is broken.
const TRIES: u8 = 4;
/// Without a known path every try already goes to everybody, which is expensive for the whole network.
const FLOOD_TRIES: u8 = 3;
/// How long to listen for somebody passing a channel message on.
const RELAY_WAIT: u64 = 30_000;

const SEEN: usize = 160;
const RECENT_TEXTS: usize = 32;

/// Each step of a trace adds one byte to the path of its packet, and the path's length has six bits.
const MAX_STEPS: usize = 63;
/// Traces know no hashes of three bytes, so ours have at most two for each step.
const MAX_WAY: usize = 2 * MAX_STEPS;
/// The longest answers: a decrypted payload, or the path of a trace followed by its hashes.
const SCRATCH: usize = {
    let trace = MAX_PATH + MAX_WAY;
    if trace > MAX_PAYLOAD { trace } else { MAX_PAYLOAD }
};

/// A clock that shows less than this, the first day of 2026, has not been set.
const CLOCK_SET: u32 = 1_767_225_600;
/// Clocks may differ by this much, in seconds, for example because of a wrong time zone.
const TOLERANCE: u32 = 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Now {
    /// Milliseconds of a clock that never runs backwards.
    pub ms: u64,
    /// Seconds since 1970. Others ignore adverts that are older than the last one they saw from us, so this must be
    /// about right before the first advert.
    pub unix: u32,
}

/// Unpredictable bytes.
pub trait Random {
    fn fill(&mut self, bytes: &mut [u8]);
}

impl<F: FnMut(&mut [u8])> Random for F {
    fn fill(&mut self, bytes: &mut [u8]) {
        self(bytes);
    }
}

/// Time on air of an empty and of a full packet with the radio settings in use. What lies between is estimated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    pub empty_us: u32,
    pub full_us: u32,
}

impl Timing {
    fn airtime_ms(&self, len: usize) -> u64 {
        let more = self.full_us.saturating_sub(self.empty_us) as u64;
        (self.empty_us as u64 + more * len as u64 / MAX_PACKET as u64) / 1000
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub name: Name,
    pub timing: Timing,
    /// Send nothing at all, not even acknowledgements. Use it while the radio is in receive-only mode. Senders then
    /// believe that their messages did not arrive.
    pub silent: bool,
    /// Bytes each repeater adds to a path, 1 to 3. More tells repeaters apart better and makes packets longer. Some
    /// regional networks ask for 3.
    pub path_hash_size: u8,
    /// Key of the region that floods are limited to, see [`region_key`](crate::uri::region_key).
    pub region: Option<[u8; 16]>,
    /// Remember everyone whose advert is heard.
    pub add_contacts: bool,
    /// When there is no room for a new contact, forget the one not heard for longest that is neither
    /// [`lasting`](Contact::lasting) nor a favourite and has not [`written`](Contact::written). The new one then has
    /// its place, and comes as [`Event::Advert`] with `new` set. Whoever has written goes only for somebody whom the
    /// owner adds. So the caller must see to it that strangers who write cannot take all places, by
    /// [`Node::set_written`].
    pub replace_contacts: bool,
}

impl Config {
    /// Silent, and otherwise like the original.
    pub fn new(name: &str, timing: Timing) -> Self {
        Self {
            name: Name::new(name),
            timing,
            silent: true,
            path_hash_size: 1,
            region: None,
            add_contacts: true,
            replace_contacts: true,
        }
    }
}

/// Place of a contact in the table. Another contact can have it after this one was removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContactId(pub u16);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelId(pub u8);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MessageId(pub u16);

#[derive(Clone, Debug)]
pub struct Contact {
    pub key: PublicKey,
    pub name: Name,
    pub kind: Kind,
    pub favourite: bool,
    /// The owner has answered or added them. Never forgotten to make room, like a favourite; everybody else is a
    /// stranger who gives way.
    pub lasting: bool,
    /// Something they wrote is kept, so an advert of somebody else does not take their place. Not part of the record:
    /// whoever keeps the messages knows it, see [`Node::set_written`].
    pub written: bool,
    /// The way there, once known. Without one, packets go to everybody.
    pub path: Option<Path>,
    pub position: Option<Position>,
    /// Time of the last advert, by the contact's clock.
    pub advert_time: u32,
    /// Last sign of life, by our clock.
    pub heard: u32,
    /// Time of the newest message or post that has arrived, by the contact's clock. Tells old ones that come again,
    /// see [`Freshness`], and rooms where to go on.
    pub synced: u32,
    pub signal: Option<Signal>,
    pub hops: Option<u8>,
    /// Computed when first needed, because it takes the processor some milliseconds.
    secret: Option<[u8; 32]>,
    changed: bool,
    /// Counts signs of life of all contacts, 0 for none since the start. Unlike `heard`, it is right without a clock.
    turn: u32,
}

/// Length of [`Contact::to_bytes`].
pub const CONTACT_RECORD: usize = 152;

impl Contact {
    /// From an address passed on in another way, such as a scanned code. The owner wants this one, so it is lasting.
    pub fn new(key: PublicKey, name: &str, kind: Kind) -> Self {
        Self {
            key,
            name: Name::new(name),
            kind,
            favourite: false,
            lasting: true,
            written: false,
            path: None,
            position: None,
            advert_time: 0,
            heard: 0,
            synced: 0,
            signal: None,
            hops: None,
            secret: None,
            changed: true,
            turn: 0,
        }
    }

    pub fn to_bytes(&self) -> [u8; CONTACT_RECORD] {
        let mut out = [0; CONTACT_RECORD];
        let mut len = 0;
        let mut put = |bytes: &[u8], room: usize| {
            out[len..len + bytes.len()].copy_from_slice(bytes);
            len += room;
        };
        let kind = match self.kind {
            Kind::Unknown => 0,
            Kind::Person => 1,
            Kind::Repeater => 2,
            Kind::Room => 3,
            Kind::Sensor => 4,
        };
        let (latitude, longitude) = self.position.map_or((0, 0), |p| (p.latitude(), p.longitude()));
        put(&self.key.0, 32);
        put(self.name.as_str().as_bytes(), 32);
        put(
            &[
                kind,
                self.favourite as u8 | (self.lasting as u8) << 1,
                self.path.is_some() as u8,
                self.path.map_or(0, |p| p.code()),
            ],
            4,
        );
        put(self.path.as_ref().map_or(&[], |p| p.bytes()), 64);
        for number in [self.advert_time, self.heard, self.synced, latitude as u32, longitude as u32] {
            put(&number.to_le_bytes(), 4);
        }
        out
    }

    /// `None` if damaged beyond use.
    pub fn from_bytes(record: &[u8; CONTACT_RECORD]) -> Option<Self> {
        let (key, rest) = record.split_first_chunk::<32>()?;
        let (name, rest) = rest.split_first_chunk::<32>()?;
        let ([kind, stays, has_path, code], rest) = rest.split_first_chunk::<4>()?;
        let (path, numbers) = rest.split_first_chunk::<64>()?;
        let number = |i: usize| numbers.as_chunks::<4>().0.get(i).map_or(0, |b| u32::from_le_bytes(*b));
        let kind = match kind {
            1 => Kind::Person,
            2 => Kind::Repeater,
            3 => Kind::Room,
            4 => Kind::Sensor,
            _ => Kind::Unknown,
        };
        let path = if *has_path == 1 { Some(Path::split(*code, path)?.0) } else { None };
        Some(Self {
            favourite: stays & 1 != 0,
            // Never set in records from before there was this bit.
            lasting: stays & 2 != 0,
            path,
            position: Position::new(number(3) as i32, number(4) as i32),
            advert_time: number(0),
            heard: number(1),
            synced: number(2),
            name: Name::from_bytes(name),
            changed: false,
            ..Self::new(PublicKey(*key), "", kind)
        })
    }

    /// For Messages and Maps.
    pub fn card(&self) -> model::Contact {
        model::Contact {
            address: self.key.address(),
            name: self.name,
            kind: self.kind,
            position: self.position,
            last_heard: (self.heard != 0).then_some(self.heard),
            signal: self.signal,
            hops: self.hops,
            favourite: self.favourite,
            lasting: self.lasting,
        }
    }

    fn update(&mut self, about: &About, time: u32) {
        self.name = about.name;
        self.kind = about.kind;
        self.position = about.position.or(self.position);
        self.advert_time = time;
        self.changed = true;
    }

    fn alive(&mut self, now: Now, turn: &mut u32) {
        *turn = turn.saturating_add(1);
        (self.heard, self.turn) = (now.unix, *turn);
    }

    /// Compare the time of a message with the newest one so far, and remember it.
    fn judge(&mut self, now: Now, sent_at: u32) -> Freshness {
        let clock = now.unix >= CLOCK_SET;
        let ahead = |time: u32| clock && time > now.unix.saturating_add(TOLERANCE);
        if sent_at <= self.synced {
            if ahead(self.synced) && !ahead(sent_at) {
                // The clock there was far ahead and seems right again. Without this, everything would be old for
                // years. This one may be a copy from before; whatever is sent from now on is not.
                self.synced = now.unix;
                self.changed = true;
            }
            return Freshness::Old;
        }
        // Rooms pass on posts of any age, a person's message is on its way for some minutes at most.
        let first = self.synced == 0 && self.kind != Kind::Room;
        self.synced = sent_at;
        self.changed = true;
        if ahead(sent_at) {
            Freshness::Ahead
        } else if first && clock && sent_at < now.unix - TOLERANCE {
            Freshness::Old
        } else {
            Freshness::New
        }
    }

    fn secret(&mut self, me: &Identity) -> Option<[u8; 32]> {
        if self.secret.is_none() {
            self.secret = me.shared(&self.key);
        }
        self.secret
    }
}

impl PublicKey {
    pub fn address(&self) -> Address {
        // 32 bytes always fit.
        Address::new(Network::MeshCore, &self.0).unwrap_or(Address::EMPTY)
    }
}

#[derive(Clone, Debug)]
pub struct Channel {
    pub name: Name,
    secret: [u8; 32],
    short: bool,
    hash: u8,
}

impl Channel {
    /// The key everybody knows; every MeshCore device has this channel from the start.
    pub const PUBLIC_KEY: [u8; 16] =
        [0x8b, 0x33, 0x87, 0xe9, 0xc5, 0xcd, 0xea, 0x6a, 0xc9, 0xe5, 0xed, 0xba, 0xa1, 0x15, 0xcd, 0x72];

    /// The usual kind. For a new channel, take 16 bytes of true randomness.
    pub fn new(name: &str, key: &[u8; 16]) -> Self {
        let mut secret = [0; 32];
        secret[..16].copy_from_slice(key);
        Self { name: Name::new(name), secret, short: true, hash: hash::<1>(&[key])[0] }
    }

    /// With a 256-bit key.
    pub fn with_long_key(name: &str, key: &[u8; 32]) -> Self {
        Self { name: Name::new(name), secret: *key, short: false, hash: hash::<1>(&[key])[0] }
    }

    /// The one that is open to all who know its name, which begins with `#`: the name is the key.
    pub fn open(name: &str) -> Self {
        Self::new(name, &hash(&[name.as_bytes()]))
    }

    /// With another name. Only the owner sees it.
    pub fn named(self, name: &str) -> Self {
        Self { name: Name::new(name), ..self }
    }

    /// 16 or 32 bytes. Whoever has them can read and write here.
    pub fn key(&self) -> &[u8] {
        if self.short { &self.secret[..16] } else { &self.secret }
    }

    /// For Messages.
    pub fn card(&self, id: ChannelId) -> model::Channel {
        model::Channel {
            network: Network::MeshCore,
            number: id.0 as u16,
            name: self.name,
            key_bits: if self.short { 128 } else { 256 },
            public: self.key() == Self::PUBLIC_KEY,
        }
    }
}

/// How far an advert goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// To those in direct range.
    Neighbours,
    /// Repeated through the whole network. Costs airtime at every repeater, so use it rarely.
    Everyone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendError {
    /// [`Config::silent`] is set.
    Silent,
    Unknown,
    /// The contact's key is not a valid one.
    BadKey,
    TooLong,
    /// Too much is waiting to be sent, or too many messages are waiting for an answer.
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event<'a> {
    /// Somebody made themselves known. `contact` is `None` if they were not added.
    Advert {
        contact: Option<ContactId>,
        key: PublicKey,
        name: Name,
        kind: Kind,
        new: bool,
        hops: u8,
    },
    /// `direct` means the sender knew the way here.
    Text {
        from: ContactId,
        text: &'a str,
        sent_at: u32,
        freshness: Freshness,
        hops: u8,
        direct: bool,
        signal: Signal,
    },
    /// `author` is the beginning of the writer's key.
    Post {
        room: ContactId,
        author: [u8; 4],
        text: &'a str,
        sent_at: u32,
        freshness: Freshness,
        signal: Signal,
    },
    /// Anyone in the channel can write under any name.
    ChannelText {
        channel: ChannelId,
        sender: &'a str,
        text: &'a str,
        sent_at: u32,
        hops: u8,
        signal: Signal,
    },
    ChannelData {
        channel: ChannelId,
        format: u16,
        data: &'a [u8],
    },
    /// Somebody passed our message on. `by` is the beginning of the repeater's key.
    Relayed {
        message: MessageId,
        by: &'a [u8],
    },
    Delivered {
        message: MessageId,
    },
    /// No acknowledgement after all tries. The message may have arrived all the same.
    Failed {
        message: MessageId,
    },
    LoggedIn {
        contact: ContactId,
        admin: bool,
        rights: u8,
    },
    /// To [`Node::command`].
    Reply {
        from: ContactId,
        text: &'a str,
    },
    Answer {
        from: ContactId,
        request: Request,
        data: &'a [u8],
    },
    /// `there` is the way our packets take, `back` the way the answer took.
    PathFound {
        contact: ContactId,
        there: Path,
        back: Path,
    },
    /// A login, request or path search had no answer in time. Wrong passwords are never answered.
    NoAnswer {
        contact: ContactId,
    },
    /// `snr` holds the reception at every step, in quarters of a decibel; `hashes` the repeaters, `size` bytes each.
    /// The last step, back to us, is `signal`.
    Trace {
        snr: &'a [u8],
        hashes: &'a [u8],
        size: u8,
        signal: Signal,
    },
    /// A repeater in direct range. `snr_there` is how well it hears us.
    Nearby {
        key: PublicKey,
        snr_there: i8,
        signal: Signal,
    },
}

/// An event while it is being found: texts are places in the scratch buffer.
enum Note {
    Advert { contact: Option<ContactId>, key: PublicKey, name: Name, kind: Kind, new: bool, hops: u8 },
    Text { from: ContactId, text: Range<usize>, sent_at: u32, freshness: Freshness, hops: u8, direct: bool },
    Post { room: ContactId, author: [u8; 4], text: Range<usize>, sent_at: u32, freshness: Freshness },
    ChannelText { channel: ChannelId, text: Range<usize>, sent_at: u32, hops: u8 },
    ChannelData { channel: ChannelId, format: u16, data: Range<usize> },
    Relayed { message: MessageId, by: Range<usize> },
    Delivered { message: MessageId },
    Failed { message: MessageId },
    LoggedIn { contact: ContactId, admin: bool, rights: u8 },
    Reply { from: ContactId, text: Range<usize> },
    Answer { from: ContactId, request: Request, data: Range<usize> },
    PathFound { contact: ContactId, there: Path, back: Path },
    NoAnswer { contact: ContactId },
    Trace { snr: Range<usize>, hashes: Range<usize>, size: u8 },
    Nearby { key: PublicKey, snr_there: i8 },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Contact(ContactId),
    Channel,
}

/// A message on its way out.
struct Pending {
    id: MessageId,
    to: Target,
    /// Time and kind as sent, then the text. Kept for the next tries.
    plain: [u8; 5 + MAX_TEXT],
    len: u8,
    /// Added to the count of tries: another round of the same message must not look like the first one, or whoever has
    /// passed that on takes it for a copy.
    base: u8,
    /// Tries so far.
    tries: u8,
    /// The acknowledgement to each try.
    acks: [Option<[u8; 4]>; TRIES as usize],
    packet: [u8; 8],
    relayed: bool,
    /// Set when the packet has left.
    deadline: Option<u64>,
}

enum Asked {
    Login,
    Request(Request),
    Path,
}

/// A question that waits for its answer. One at a time, as in the original's app.
struct Question {
    contact: ContactId,
    asked: Asked,
    tag: u32,
    timeout: u64,
    deadline: Option<u64>,
}

/// For [`Node::restart`]. `Option<T>` overwrites all bytes of its place itself, whatever `T` does; these take care of
/// what matters most a second time.
impl Zeroize for Contact {
    fn zeroize(&mut self) {
        self.key.0.zeroize();
        self.secret.zeroize();
    }
}

impl Zeroize for Channel {
    fn zeroize(&mut self) {
        self.secret.zeroize();
    }
}

impl Zeroize for Pending {
    fn zeroize(&mut self) {
        self.plain.zeroize();
    }
}

impl Zeroize for Question {
    fn zeroize(&mut self) {
        self.tag.zeroize();
    }
}

impl Zeroize for Queued {
    fn zeroize(&mut self) {
        self.due.zeroize();
    }
}

struct Queued {
    packet: Packet,
    /// Lower goes first.
    priority: u8,
    due: u64,
    message: Option<MessageId>,
    question: bool,
    /// Handed to the radio.
    leaving: bool,
}

/// See the crate's description. `CONTACTS`, `CHANNELS`: size of the tables. `QUEUE`: packets waiting to be sent, 8 is
/// enough. `MESSAGES`: own messages waiting for their acknowledgement at the same time.
pub struct Node<R, const CONTACTS: usize, const CHANNELS: usize, const QUEUE: usize, const MESSAGES: usize> {
    me: Identity,
    config: Config,
    random: R,
    contacts: [Option<Contact>; CONTACTS],
    channels: [Option<Channel>; CHANNELS],
    queue: [Option<Queued>; QUEUE],
    pending: [Option<Pending>; MESSAGES],
    question: Option<Question>,
    /// Hashes of packets already handled, so that copies from other repeaters are not handled again.
    seen: [[u8; 8]; SEEN],
    next_seen: usize,
    /// Texts already shown. A sender who missed our acknowledgement sends the text again in a new packet.
    texts: [[u8; 4]; RECENT_TEXTS],
    next_text: usize,
    trace: Option<u32>,
    discovery: Option<u32>,
    next_id: u16,
    last_time: u32,
    /// The last [`Contact::turn`].
    turn: u32,
    /// After sending, stay quiet for as long as the sending took.
    quiet_until: u64,
    scratch: [u8; SCRATCH],
}

impl<R: Random, const CONTACTS: usize, const CHANNELS: usize, const QUEUE: usize, const MESSAGES: usize>
    Node<R, CONTACTS, CHANNELS, QUEUE, MESSAGES>
{
    pub fn new(me: Identity, config: Config, random: R) -> Self {
        Self {
            me,
            config,
            random,
            contacts: [const { None }; CONTACTS],
            channels: [const { None }; CHANNELS],
            queue: [const { None }; QUEUE],
            pending: [const { None }; MESSAGES],
            question: None,
            seen: [[0; 8]; SEEN],
            next_seen: 0,
            texts: [[0; 4]; RECENT_TEXTS],
            next_text: 0,
            trace: None,
            discovery: None,
            next_id: 0,
            last_time: 0,
            turn: 0,
            quiet_until: 0,
            scratch: [0; SCRATCH],
        }
    }

    /// Become somebody else, like a node made with [`new`](Self::new) but in place: a whole node is too much for the
    /// stack of a small thread. Settings and random generator stay. All else is overwritten, also where something was
    /// removed earlier: the old private key, contacts, channels, and whatever was waiting.
    pub fn restart(&mut self, me: Identity) {
        // Named one by one, so that a new field cannot be forgotten.
        let Self {
            me: old,
            config: _,
            random: _,
            contacts,
            channels,
            queue,
            pending,
            question,
            seen,
            next_seen,
            texts,
            next_text,
            trace,
            discovery,
            next_id,
            last_time,
            turn,
            quiet_until,
            scratch,
        } = self;
        old.wipe();
        *old = me;
        // One slot at a time, and all its bytes: writing `None` alone would leave the rest readable.
        contacts.iter_mut().for_each(Zeroize::zeroize);
        channels.iter_mut().for_each(Zeroize::zeroize);
        queue.iter_mut().for_each(Zeroize::zeroize);
        pending.iter_mut().for_each(Zeroize::zeroize);
        question.zeroize();
        seen.as_flattened_mut().zeroize();
        texts.as_flattened_mut().zeroize();
        scratch.zeroize();
        (*next_seen, *next_text, *next_id, *last_time, *turn, *quiet_until) = (0, 0, 0, 0, 0, 0);
        (*trace, *discovery) = (None, None);
    }

    pub fn identity(&self) -> &Identity {
        &self.me
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Change the settings. Going silent also drops what waits to be sent; its messages fail at the next tick.
    pub fn set_config(&mut self, config: Config) {
        self.config = config;
        if config.silent {
            self.queue.fill_with(|| None);
            for pending in self.pending.iter_mut().flatten() {
                pending.tries = TRIES;
                pending.deadline = Some(0);
            }
            if let Some(question) = &mut self.question {
                question.deadline = Some(0);
            }
        }
    }

    // ---- Contacts and channels ----

    pub fn contact(&self, id: ContactId) -> Option<&Contact> {
        self.contacts.get(id.0 as usize)?.as_ref()
    }

    pub fn contacts(&self) -> impl Iterator<Item = (ContactId, &Contact)> {
        self.contacts.iter().enumerate().filter_map(|(i, c)| Some((ContactId(i as u16), c.as_ref()?)))
    }

    pub fn find(&self, key: &PublicKey) -> Option<ContactId> {
        self.contacts().find(|(_, c)| c.key == *key).map(|(id, _)| id)
    }

    /// The repeater a path entry or [`Event::Relayed`] most likely means. Two can share the same beginning.
    pub fn repeater(&self, hash: &[u8]) -> Option<ContactId> {
        self.contacts().find(|(_, c)| c.kind == Kind::Repeater && c.key.0.starts_with(hash)).map(|(id, _)| id)
    }

    /// Add a contact or replace the one with the same key. `None` if there is no room. See
    /// [`Config::replace_contacts`] for who may have to go.
    pub fn add_contact(&mut self, mut contact: Contact) -> Option<ContactId> {
        if contact.key == self.me.public() {
            return None;
        }
        let id = match self.find(&contact.key) {
            Some(id) => {
                // Otherwise old packets would count as new again.
                if let Some(old) = self.contact(id) {
                    contact.advert_time = contact.advert_time.max(old.advert_time);
                    contact.synced = contact.synced.max(old.synced);
                    contact.written |= old.written;
                }
                id
            }
            None => self.free_slot(contact.lasting || contact.favourite)?,
        };
        *self.contacts.get_mut(id.0 as usize)? = Some(contact);
        Some(id)
    }

    /// `wanted`: the owner adds this one.
    fn free_slot(&self, wanted: bool) -> Option<ContactId> {
        let busy = |id: ContactId| {
            self.pending.iter().flatten().any(|p| p.to == Target::Contact(id))
                || self.question.as_ref().is_some_and(|q| q.contact == id)
        };
        let oldest = || {
            let candidates = self.contacts().filter(|(id, c)| !c.favourite && !c.lasting && !busy(*id));
            let candidates = candidates.filter(|(_, c)| wanted || !c.written);
            candidates.min_by_key(|(_, c)| (c.written, c.turn, c.heard)).map(|(id, _)| id)
        };
        match self.contacts.iter().position(Option::is_none) {
            Some(i) => Some(ContactId(i as u16)),
            None if self.config.replace_contacts => oldest(),
            None => None,
        }
    }

    /// Forget somebody, with all that still waits for them: their messages have no further events. The next advert
    /// brings them back as a stranger, if [`Config::add_contacts`] is set.
    pub fn remove_contact(&mut self, id: ContactId) {
        let Some(slot @ Some(_)) = self.contacts.get_mut(id.0 as usize) else { return };
        slot.zeroize();
        while let Some(message) = self.pending.iter().flatten().find(|p| p.to == Target::Contact(id)).map(|p| p.id) {
            self.finish(message);
        }
        if self.question.as_ref().is_some_and(|q| q.contact == id) {
            self.question.zeroize();
            for queued in self.queue.iter_mut().filter(|q| q.as_ref().is_some_and(|q| q.question && !q.leaving)) {
                queued.zeroize();
            }
        }
        // It may still hold their last text.
        self.scratch.zeroize();
    }

    pub fn set_favourite(&mut self, id: ContactId, favourite: bool) {
        if let Some(Some(c)) = self.contacts.get_mut(id.0 as usize) {
            c.favourite = favourite;
            c.changed = true;
        }
    }

    /// The owner wants to have to do with this one.
    fn befriend(&mut self, id: ContactId) {
        if self.contact(id).is_some_and(|c| !c.lasting) {
            self.set_lasting(id, true);
        }
    }

    /// Whether a contact stays when room is needed. [`send_text`](Self::send_text) and [`log_in`](Self::log_in) set
    /// it by themselves.
    pub fn set_lasting(&mut self, id: ContactId, lasting: bool) {
        if let Some(Some(c)) = self.contacts.get_mut(id.0 as usize) {
            c.lasting = lasting;
            c.changed = true;
        }
    }

    /// Whether anything that a contact wrote is kept. A text or post that comes in sets it by itself.
    pub fn set_written(&mut self, id: ContactId, written: bool) {
        if let Some(Some(c)) = self.contacts.get_mut(id.0 as usize) {
            c.written = written;
        }
    }

    /// Forget the way to a contact; the next message looks for a new one.
    pub fn forget_path(&mut self, id: ContactId) {
        if let Some(Some(c)) = self.contacts.get_mut(id.0 as usize) {
            c.path = None;
            c.changed = true;
        }
    }

    /// The next contact that should be stored. Being heard again alone is not a reason, to spare the storage.
    pub fn take_changed(&mut self) -> Option<ContactId> {
        let at = self.contacts.iter().position(|c| c.as_ref().is_some_and(|c| c.changed))?;
        self.contacts[at].as_mut()?.changed = false;
        Some(ContactId(at as u16))
    }

    pub fn channel(&self, id: ChannelId) -> Option<&Channel> {
        self.channels.get(id.0 as usize)?.as_ref()
    }

    pub fn channels(&self) -> impl Iterator<Item = (ChannelId, &Channel)> {
        self.channels.iter().enumerate().filter_map(|(i, c)| Some((ChannelId(i as u8), c.as_ref()?)))
    }

    pub fn add_channel(&mut self, channel: Channel) -> Option<ChannelId> {
        let at = self.channels.iter().position(Option::is_none)?;
        self.channels[at] = Some(channel);
        Some(ChannelId(at as u8))
    }

    pub fn remove_channel(&mut self, id: ChannelId) {
        if let Some(slot) = self.channels.get_mut(id.0 as usize) {
            *slot = None;
        }
    }

    /// Bytes a text for a channel may have, since our name is sent along.
    pub fn channel_text_limit(&self) -> usize {
        MAX_TEXT - 2 - self.config.name.as_str().len()
    }

    // ---- Sending ----

    fn unique_time(&mut self, now: Now) -> u32 {
        self.last_time = now.unix.max(self.last_time.saturating_add(1));
        self.last_time
    }

    fn random<const N: usize>(&mut self) -> [u8; N] {
        let mut bytes = [0; N];
        self.random.fill(&mut bytes);
        bytes
    }

    fn mark_seen(&mut self, packet: [u8; 8]) {
        self.seen[self.next_seen] = packet;
        self.next_seen = (self.next_seen + 1) % SEEN;
    }

    /// Queue a packet. Along the path if there is one, otherwise to everybody. Returns its length.
    fn send(&mut self, mut packet: Packet, path: Option<Path>, due: u64) -> Result<usize, SendError> {
        let priority = match path {
            Some(path) => {
                packet.route = Route::Direct;
                packet.path = path;
                match packet.kind {
                    kind::TRACE => 5,
                    kind::PATH => 1,
                    _ => 0,
                }
            }
            None => {
                packet.path = Path::empty(self.config.path_hash_size);
                packet.route = Route::Flood;
                if let Some(key) = &self.config.region {
                    packet.route = Route::RegionFlood;
                    packet.codes = [region_code(key, packet.kind, packet.payload()), 0];
                }
                match packet.kind {
                    kind::PATH => 2,
                    kind::ADVERT => 3,
                    _ => 1,
                }
            }
        };
        self.enqueue(packet, priority, due)
    }

    fn enqueue(&mut self, packet: Packet, priority: u8, due: u64) -> Result<usize, SendError> {
        if self.config.silent {
            return Err(SendError::Silent);
        }
        let slot = self.queue.iter().position(Option::is_none).ok_or(SendError::Full)?;
        // So that we ignore it when a repeater sends it on.
        self.mark_seen(packet.hash());
        let len = packet.raw_len();
        self.queue[slot] = Some(Queued { packet, priority, due, message: None, question: false, leaving: false });
        Ok(len)
    }

    /// A packet that only this contact can read, and the way there.
    fn sealed(&mut self, kind: u8, to: ContactId, plain: &[u8]) -> Result<(Packet, Option<Path>), SendError> {
        let contact = self.contacts.get_mut(to.0 as usize).and_then(Option::as_mut).ok_or(SendError::Unknown)?;
        let secret = contact.secret(&self.me).ok_or(SendError::BadKey)?;
        let me = self.me.public();
        let to = [contact.key.short()];
        let mut packet = if kind == kind::ANONYMOUS {
            Packet::new(kind, &[&to, &me.0])
        } else {
            Packet::new(kind, &[&to, &[me.short()]])
        }
        .ok_or(SendError::TooLong)?;
        packet.seal(&secret, plain).ok_or(SendError::TooLong)?;
        Ok((packet, contact.path))
    }

    /// How long an answer may take: the times of the original.
    fn timeout(&self, len: usize, path: Option<Path>) -> u64 {
        let airtime = self.config.timing.airtime_ms(len);
        match path {
            Some(path) => 500 + (6 * airtime + 250) * (path.hops() as u64 + 1),
            None => 500 + 16 * airtime,
        }
    }

    /// Tell others who we are. Without this, nobody can write to us. The position is only included if given.
    pub fn advertise(&mut self, now: Now, reach: Reach, position: Option<Position>) -> Result<(), SendError> {
        let mut about = [0; MAX_DATA];
        let len = About::write(self.config.name.as_str(), position, &mut about);
        let time = self.unique_time(now).to_le_bytes();
        let key = self.me.public();
        let mut signed = [0; 36 + MAX_DATA];
        signed[..32].copy_from_slice(&key.0);
        signed[32..36].copy_from_slice(&time);
        signed[36..36 + len].copy_from_slice(&about[..len]);
        let signature = self.me.sign(&signed[..36 + len]);
        let packet =
            Packet::new(kind::ADVERT, &[&key.0, &time, &signature, &about[..len]]).ok_or(SendError::TooLong)?;
        match reach {
            Reach::Everyone => self.send(packet, None, now.ms)?,
            // Priority 0, unlike an advert to everyone: nobody passes it on.
            Reach::Neighbours => self.enqueue(packet, 0, now.ms)?,
        };
        Ok(())
    }

    /// Write to a person, or post in a room after logging in. Up to [`MAX_TEXT`](crate::MAX_TEXT) bytes.
    ///
    /// Tries again by itself. Ends with [`Event::Delivered`] or [`Event::Failed`]. Whoever is written to is no
    /// stranger any more, see [`Contact::lasting`], also if this fails.
    pub fn send_text(&mut self, now: Now, to: ContactId, text: &str) -> Result<MessageId, SendError> {
        self.send_text_of(now, to, text, None, false)
    }

    /// The same for a text that was written at `time`, if that is known, and is perhaps sent `again`: with the same
    /// time it is the same message for its receiver, who shows it once.
    ///
    /// A room takes nothing that is older than the last thing it heard from us, so there the time is always a new one.
    pub fn send_text_of(
        &mut self,
        now: Now,
        to: ContactId,
        text: &str,
        time: Option<u32>,
        again: bool,
    ) -> Result<MessageId, SendError> {
        let kind = self.contact(to).ok_or(SendError::Unknown)?.kind;
        self.befriend(to);
        let id = self.compose(now, Target::Contact(to), &[text], time.filter(|_| kind != Kind::Room))?;
        let [chance] = self.random();
        if let Some(pending) = self.pending(id).filter(|_| again) {
            // Never 0, and no round overlaps with another.
            pending.base = (1 + chance % 60) * TRIES;
        }
        self.first_try(now, id, None)
    }

    /// Write to a channel, up to [`channel_text_limit`](Self::channel_text_limit) bytes. There are no
    /// acknowledgements; the best to hope for is [`Event::Relayed`].
    pub fn send_to_channel(&mut self, now: Now, to: ChannelId, text: &str) -> Result<MessageId, SendError> {
        self.send_to_channel_of(now, to, text, None)
    }

    /// The same for a text that was written at `time`, if that is known.
    pub fn send_to_channel_of(
        &mut self,
        now: Now,
        to: ChannelId,
        text: &str,
        time: Option<u32>,
    ) -> Result<MessageId, SendError> {
        self.channel(to).ok_or(SendError::Unknown)?;
        let name = self.config.name;
        let id = self.compose(now, Target::Channel, &[name.as_str(), ": ", text], time)?;
        self.first_try(now, id, Some(to))
    }

    fn first_try(&mut self, now: Now, id: MessageId, channel: Option<ChannelId>) -> Result<MessageId, SendError> {
        let result = match channel {
            Some(channel) => self.try_channel(now, id, channel),
            None => self.try_message(now, id),
        };
        if result.is_err() {
            self.finish(id);
        }
        result.map(|()| id)
    }

    fn compose(&mut self, now: Now, to: Target, parts: &[&str], time: Option<u32>) -> Result<MessageId, SendError> {
        if parts.iter().map(|p| p.len()).sum::<usize>() > MAX_TEXT {
            return Err(SendError::TooLong);
        }
        let slot = self.pending.iter().position(Option::is_none).ok_or(SendError::Full)?;
        let id = MessageId(self.next_id);
        self.next_id = self.next_id.wrapping_add(1);
        let mut plain = [0; 5 + MAX_TEXT];
        let time = time.unwrap_or_else(|| self.unique_time(now));
        plain[..4].copy_from_slice(&time.to_le_bytes());
        let mut len = 5;
        for part in parts {
            plain[len..len + part.len()].copy_from_slice(part.as_bytes());
            len += part.len();
        }
        self.pending[slot] = Some(Pending {
            id,
            to,
            plain,
            len: len as u8,
            base: 0,
            tries: 0,
            acks: [None; TRIES as usize],
            packet: [0; 8],
            relayed: false,
            deadline: None,
        });
        Ok(id)
    }

    fn pending(&mut self, id: MessageId) -> Option<&mut Pending> {
        self.pending.iter_mut().flatten().find(|p| p.id == id)
    }

    /// Forget a message that has reached its end.
    fn finish(&mut self, id: MessageId) {
        for pending in self.pending.iter_mut().filter(|p| p.as_ref().is_some_and(|p| p.id == id)) {
            pending.zeroize();
        }
        // A try that has not left yet is no longer needed.
        for queued in self.queue.iter_mut().filter(|q| q.as_ref().is_some_and(|q| q.message == Some(id) && !q.leaving))
        {
            queued.zeroize();
        }
    }

    fn try_message(&mut self, now: Now, id: MessageId) -> Result<(), SendError> {
        let me = self.me.public();
        let pending = self.pending(id).ok_or(SendError::Unknown)?;
        let Target::Contact(to) = pending.to else { return Err(SendError::Unknown) };
        let try_number = pending.tries;
        pending.tries += 1;
        pending.deadline = None;
        let count = pending.base.saturating_add(try_number);
        pending.plain[4] = text_kind::PLAIN << 2 | count & 3;
        let (mut len, mut plain) = (pending.len as usize, [0; 5 + MAX_TEXT + 2]);
        plain[..len].copy_from_slice(&pending.plain[..len]);
        if let Some(ack) = pending.acks.get_mut(try_number as usize) {
            *ack = Some(hash(&[&plain[..len], &me.0]));
        }
        if count > 3 {
            // As the original does: behind the end of the text, where only the packet gets different by it.
            plain[len + 1] = count;
            len += 2;
        }
        if try_number + 1 == TRIES {
            self.forget_path(to);
        }
        let (packet, path) = self.sealed(kind::TEXT, to, &plain[..len])?;
        self.send_message(now, id, packet, path)
    }

    fn try_channel(&mut self, now: Now, id: MessageId, channel: ChannelId) -> Result<(), SendError> {
        let pending = self.pending(id).ok_or(SendError::Unknown)?;
        pending.tries = TRIES;
        let (plain, len) = (pending.plain, pending.len as usize);
        let channel = self.channel(channel).ok_or(SendError::Unknown)?;
        let mut packet = Packet::new(kind::GROUP_TEXT, &[&[channel.hash]]).ok_or(SendError::TooLong)?;
        packet.seal(&channel.secret, &plain[..len]).ok_or(SendError::TooLong)?;
        self.send_message(now, id, packet, None)
    }

    fn send_message(&mut self, now: Now, id: MessageId, packet: Packet, path: Option<Path>) -> Result<(), SendError> {
        let hash = packet.hash();
        self.send(packet, path, now.ms)?;
        if let Some(queued) = self.queue.iter_mut().flatten().find(|q| q.packet.hash() == hash) {
            queued.message = Some(id);
        }
        if let Some(pending) = self.pending(id) {
            pending.packet = hash;
        }
        Ok(())
    }

    /// Data for other programs in a channel. `format` is a number agreed on in MeshCore's docs/number_allocations.md.
    pub fn send_channel_data(&mut self, now: Now, to: ChannelId, format: u16, data: &[u8]) -> Result<(), SendError> {
        let channel = self.channel(to).ok_or(SendError::Unknown)?;
        let mut plain = [0; 168];
        let len = 3 + data.len();
        plain.get_mut(3..len).ok_or(SendError::TooLong)?.copy_from_slice(data);
        plain[..2].copy_from_slice(&format.to_le_bytes());
        plain[2] = data.len() as u8;
        let mut packet = Packet::new(kind::GROUP_DATA, &[&[channel.hash]]).ok_or(SendError::TooLong)?;
        packet.seal(&channel.secret, &plain[..len]).ok_or(SendError::TooLong)?;
        self.send(packet, None, now.ms).map(|_| ())
    }

    /// A line for a repeater's or room's command line, for administrators. Answered with [`Event::Reply`], or not.
    pub fn command(&mut self, now: Now, to: ContactId, command: &str) -> Result<(), SendError> {
        let mut plain = [0; 5 + MAX_TEXT];
        let len = 5 + command.len();
        plain.get_mut(5..len).ok_or(SendError::TooLong)?.copy_from_slice(command.as_bytes());
        plain[..4].copy_from_slice(&self.unique_time(now).to_le_bytes());
        plain[4] = text_kind::COMMAND << 2;
        let (packet, path) = self.sealed(kind::TEXT, to, &plain[..len])?;
        self.send(packet, path, now.ms).map(|_| ())
    }

    fn ask(
        &mut self,
        now: Now,
        contact: ContactId,
        asked: Asked,
        tag: u32,
        packet: Packet,
        path: Option<Path>,
    ) -> Result<(), SendError> {
        if self.question.is_some() {
            return Err(SendError::Full);
        }
        let hash = packet.hash();
        let len = self.send(packet, path, now.ms)?;
        if let Some(queued) = self.queue.iter_mut().flatten().find(|q| q.packet.hash() == hash) {
            queued.question = true;
        }
        self.question = Some(Question { contact, asked, tag, timeout: self.timeout(len, path), deadline: None });
        Ok(())
    }

    /// Log in to a repeater or room. Up to 15 bytes of the password count. Answered with [`Event::LoggedIn`]; a wrong
    /// password only with [`Event::NoAnswer`]. After logging in to a room, it sends the posts we have missed.
    pub fn log_in(&mut self, now: Now, to: ContactId, password: &str) -> Result<(), SendError> {
        let contact = self.contact(to).ok_or(SendError::Unknown)?;
        let (is_room, synced) = (contact.kind == Kind::Room, contact.synced);
        self.befriend(to);
        let tag = self.unique_time(now);
        let mut plain = [0; 8 + 15];
        plain[..4].copy_from_slice(&tag.to_le_bytes());
        let mut len = 4;
        if is_room {
            plain[4..8].copy_from_slice(&synced.to_le_bytes());
            len = 8;
        }
        let password = &password.as_bytes()[..password.len().min(15)];
        plain[len..len + password.len()].copy_from_slice(password);
        let (packet, path) = self.sealed(kind::ANONYMOUS, to, &plain[..len + password.len()])?;
        self.ask(now, to, Asked::Login, tag, packet, path)
    }

    fn request_packet(
        &mut self,
        now: Now,
        to: ContactId,
        request: Request,
        mask: u8,
    ) -> Result<(u32, Packet, Option<Path>), SendError> {
        let tag = self.unique_time(now);
        let mut plain = [0; 13];
        plain[..4].copy_from_slice(&tag.to_le_bytes());
        plain[4] = request as u8;
        plain[5] = mask;
        plain[9..].copy_from_slice(&self.random::<4>());
        let (packet, path) = self.sealed(kind::REQUEST, to, &plain)?;
        Ok((tag, packet, path))
    }

    pub fn request(&mut self, now: Now, to: ContactId, request: Request) -> Result<(), SendError> {
        let (tag, packet, path) = self.request_packet(now, to, request, 0)?;
        self.ask(now, to, Asked::Request(request), tag, packet, path)
    }

    /// Look for the best way to a contact, whether or not one is known. Answered with [`Event::PathFound`], if the
    /// contact allows it: this is a request for measurements to everybody, and the answer brings the path.
    pub fn find_path(&mut self, now: Now, to: ContactId) -> Result<(), SendError> {
        // The mask names what we do not want: everything but the battery.
        let (tag, packet, _) = self.request_packet(now, to, Request::Telemetry, !1)?;
        self.ask(now, to, Asked::Path, tag, packet, None)
    }

    /// Measure the reception at every step to a contact and back. Only repeaters take part, so for a person the last
    /// repeater before them is the turning point. Answered with [`Event::Trace`], or not at all.
    ///
    /// [`SendError::TooLong`] for a contact so far away that the packet could not come back: 32 repeaters before one
    /// that is asked itself, 33 before a person.
    pub fn trace(&mut self, now: Now, to: ContactId) -> Result<(), SendError> {
        let contact = self.contact(to).ok_or(SendError::Unknown)?;
        let path = contact.path.ok_or(SendError::Unknown)?;
        // Traces only know sizes of 1, 2, 4 and 8 bytes. The first two bytes of a hash of three are a hash of two.
        let size = path.hash_size().min(2);
        let hops = path.hops() as usize;
        let steps = if contact.kind == Kind::Person { (2 * hops).saturating_sub(1) } else { 2 * hops + 1 };
        match steps {
            0 => return Err(SendError::Unknown),
            1..=MAX_STEPS => {}
            _ => return Err(SendError::TooLong),
        }
        let mut way = [0; MAX_WAY];
        let mut len = 0;
        let mut put = |hash: &[u8]| {
            way[len..len + size].copy_from_slice(&hash[..size]);
            len += size;
        };
        path.repeaters().for_each(&mut put);
        if contact.kind == Kind::Person {
            path.repeaters().rev().skip(1).for_each(&mut put);
        } else {
            put(&contact.key.0);
            path.repeaters().rev().for_each(&mut put);
        }
        let tag = u32::from_le_bytes(self.random());
        let packet = Packet::new(kind::TRACE, &[&tag.to_le_bytes(), &[0; 4], &[size as u8 - 1], &way[..len]]);
        self.send(packet.ok_or(SendError::TooLong)?, Some(Path::empty(1)), now.ms)?;
        self.trace = Some(tag);
        Ok(())
    }

    /// Ask the repeaters in direct range to show themselves. Each answers with [`Event::Nearby`] within some seconds.
    pub fn discover(&mut self, now: Now) -> Result<(), SendError> {
        let tag = self.random::<4>();
        // Whole keys, from repeaters, however long they have been unchanged.
        let packet = Packet::new(kind::CONTROL, &[&[0x80, 1 << 2], &tag, &[0; 4]]).ok_or(SendError::TooLong)?;
        self.enqueue(packet, 0, now.ms)?;
        self.discovery = Some(u32::from_le_bytes(tag));
        Ok(())
    }

    /// Pass the advert of somebody else to those in direct range. `raw` is the packet as it was received.
    pub fn share_advert(&mut self, now: Now, raw: &[u8]) -> Result<(), SendError> {
        let mut packet = Packet::parse(raw).filter(|p| p.kind == kind::ADVERT).ok_or(SendError::Unknown)?;
        // Codes of zero mean that nobody shall pass it on.
        (packet.route, packet.codes, packet.path) = (Route::RegionDirect, [0; 2], Path::empty(1));
        self.enqueue(packet, 0, now.ms).map(|_| ())
    }

    // ---- The radio takes packets ----

    /// The next packet to send, if one is due. Report what became of it before asking again.
    pub fn outgoing(&mut self, now: Now, out: &mut [u8; MAX_PACKET]) -> Option<usize> {
        if now.ms < self.quiet_until {
            return None;
        }
        let due = self.queue.iter_mut().flatten().filter(|q| q.due <= now.ms);
        let next = due.min_by_key(|q| (!q.leaving, q.priority, q.due))?;
        next.leaving = true;
        Some(next.packet.write(out))
    }

    fn take_leaving(&mut self) -> Option<Queued> {
        self.queue.iter_mut().find(|q| q.as_ref().is_some_and(|q| q.leaving))?.take()
    }

    /// The packet is out. `now` is the time of its end. Gives the message that was in it, if it was one.
    pub fn sent(&mut self, now: Now, airtime_us: u32) -> Option<MessageId> {
        // As the original does by default, use at most half of the time for sending.
        self.quiet_until = now.ms + airtime_us as u64 / 1000;
        let sent = self.take_leaving()?;
        let path = (!sent.packet.route.is_flood()).then_some(sent.packet.path);
        // Up to a quarter longer by chance. Otherwise two nodes that sent at the same moment once would do so again
        // with every try.
        let timeout = self.timeout(sent.packet.raw_len(), path);
        let [r] = self.random::<1>();
        let timeout = timeout + timeout * r as u64 / 1024;
        if let Some(pending) = sent.message.and_then(|id| self.pending(id)) {
            let wait = if pending.to == Target::Channel { RELAY_WAIT } else { timeout };
            pending.deadline = Some(now.ms + wait);
        }
        if sent.question
            && let Some(question) = &mut self.question
        {
            question.deadline = Some(now.ms + question.timeout);
        }
        sent.message
    }

    /// Somebody else is sending. The packet stays and is given out again after a random time.
    pub fn channel_busy(&mut self, now: Now) {
        let [r] = self.random::<1>();
        self.hold(now, 120 * (1 + r as u64 % 3));
    }

    /// Nothing may be sent for so many milliseconds, as where the law limits the time. The packet stays.
    pub fn hold(&mut self, now: Now, ms: u64) {
        self.quiet_until = now.ms.saturating_add(ms);
        for queued in self.queue.iter_mut().flatten() {
            queued.leaving = false;
        }
    }

    /// The radio will not send this packet, for a reason that does not go away soon. Its message fails at the next
    /// tick.
    pub fn refused(&mut self) {
        let Some(refused) = self.take_leaving() else { return };
        if let Some(pending) = refused.message.and_then(|id| self.pending(id)) {
            pending.tries = TRIES;
            pending.deadline = Some(0);
        }
        if refused.question
            && let Some(question) = &mut self.question
        {
            question.deadline = Some(0);
        }
    }

    /// When to call [`tick`](Self::tick) and [`outgoing`](Self::outgoing) next, on the clock of [`Now::ms`].
    pub fn wake_at(&self) -> Option<u64> {
        let queued = self.queue.iter().flatten().map(|q| q.due.max(self.quiet_until));
        let pending = self.pending.iter().flatten().filter_map(|p| p.deadline);
        let question = self.question.as_ref().and_then(|q| q.deadline);
        queued.chain(pending).chain(question).min()
    }

    /// Handle what has waited long enough. Call until it returns `None`.
    pub fn tick(&mut self, now: Now) -> Option<Event<'_>> {
        let note = self.expire(now)?;
        Some(self.event(note, Signal { rssi_dbm: 0, snr_quarter_db: 0 }))
    }

    fn expire(&mut self, now: Now) -> Option<Note> {
        if self.question.as_ref().is_some_and(|q| q.deadline.is_some_and(|d| d <= now.ms)) {
            return self.question.take().map(|q| Note::NoAnswer { contact: q.contact });
        }
        // Each round ends one deadline, so this ends.
        loop {
            let late = self.pending.iter().flatten().find(|p| p.deadline.is_some_and(|d| d <= now.ms))?;
            let (id, tries) = (late.id, late.tries);
            let (contact, relayed) = match late.to {
                // Nobody passed a channel message on; that is no failure, somebody may have heard it.
                Target::Channel => (None, late.relayed || late.deadline != Some(0)),
                Target::Contact(contact) => (Some(contact), false),
            };
            let Some(contact) = contact else {
                self.finish(id);
                if relayed {
                    continue;
                }
                return Some(Note::Failed { message: id });
            };
            let has_path = self.contact(contact).is_some_and(|c| c.path.is_some());
            let more = tries < if has_path { TRIES } else { FLOOD_TRIES };
            if more && !self.config.silent {
                match self.try_message(now, id) {
                    Ok(()) => continue,
                    Err(SendError::Full) => {
                        // Give the queue time to empty, and count this try as not made.
                        if let Some(pending) = self.pending(id) {
                            pending.tries = tries;
                            pending.deadline = Some(now.ms + 1000);
                        }
                        continue;
                    }
                    Err(_) => {}
                }
            }
            self.finish(id);
            return Some(Note::Failed { message: id });
        }
    }

    // ---- Receiving ----

    /// Handle a packet from the radio. Anything that is damaged, foreign or a copy leads to nothing.
    pub fn receive(&mut self, now: Now, raw: &[u8], signal: Signal) -> Option<Event<'_>> {
        let packet = Packet::parse(raw)?;
        let note = self.handle(now, &packet, signal)?;
        Some(self.event(note, signal))
    }

    /// Add somebody from an advert packet that came another way, such as [`share_advert`](Self::share_advert)'s, or was
    /// received while [`Config::add_contacts`] was off. The contact is lasting, also if it was a stranger until now.
    pub fn import(&mut self, now: Now, raw: &[u8]) -> Option<ContactId> {
        let packet = Packet::parse(raw).filter(|p| p.kind == kind::ADVERT)?;
        let id = match self.on_advert(now, &packet, None, true) {
            Some(Note::Advert { contact, .. }) => contact?,
            // Perhaps not newer than what we know.
            _ => self.find(&PublicKey(*packet.payload().first_chunk()?))?,
        };
        self.befriend(id);
        Some(id)
    }

    fn event(&self, note: Note, signal: Signal) -> Event<'_> {
        let bytes = |range: Range<usize>| self.scratch.get(range).unwrap_or(&[]);
        let text = |range| core::str::from_utf8(bytes(range)).unwrap_or("");
        match note {
            Note::Advert { contact, key, name, kind, new, hops } => {
                Event::Advert { contact, key, name, kind, new, hops }
            }
            Note::Text { from, text: range, sent_at, freshness, hops, direct } => {
                Event::Text { from, text: text(range), sent_at, freshness, hops, direct, signal }
            }
            Note::Post { room, author, text: range, sent_at, freshness } => {
                Event::Post { room, author, text: text(range), sent_at, freshness, signal }
            }
            Note::ChannelText { channel, text: range, sent_at, hops } => {
                let all = text(range);
                let (sender, text) = all.split_once(": ").unwrap_or(("", all));
                Event::ChannelText { channel, sender, text, sent_at, hops, signal }
            }
            Note::ChannelData { channel, format, data } => Event::ChannelData { channel, format, data: bytes(data) },
            Note::Relayed { message, by } => Event::Relayed { message, by: bytes(by) },
            Note::Delivered { message } => Event::Delivered { message },
            Note::Failed { message } => Event::Failed { message },
            Note::LoggedIn { contact, admin, rights } => Event::LoggedIn { contact, admin, rights },
            Note::Reply { from, text: range } => Event::Reply { from, text: text(range) },
            Note::Answer { from, request, data } => Event::Answer { from, request, data: bytes(data) },
            Note::PathFound { contact, there, back } => Event::PathFound { contact, there, back },
            Note::NoAnswer { contact } => Event::NoAnswer { contact },
            Note::Trace { snr, hashes, size } => Event::Trace { snr: bytes(snr), hashes: bytes(hashes), size, signal },
            Note::Nearby { key, snr_there } => Event::Nearby { key, snr_there, signal },
        }
    }

    fn was_seen(&self, packet: &Packet) -> bool {
        self.seen.contains(&packet.hash())
    }

    fn handle(&mut self, now: Now, packet: &Packet, signal: Signal) -> Option<Note> {
        let direct = !packet.route.is_flood();
        let payload = packet.payload();
        if direct && packet.kind == kind::TRACE {
            return self.on_trace(packet);
        }
        if direct && packet.kind == kind::CONTROL {
            return if packet.path.hops() == 0 { self.on_control(payload) } else { None };
        }
        if let Some(note) = self.on_relayed(packet) {
            return Some(note);
        }
        if direct && packet.path.hops() > 0 {
            // For somebody else to pass on. But an acknowledgement for us may be heard early.
            return if packet.kind == kind::ACK { self.on_ack(now, packet, payload) } else { None };
        }
        if packet.kind == kind::MULTIPART {
            // An acknowledgement sent several times, with a count in front that would make each look new.
            let (first, ack) = payload.split_first()?;
            let ack = Packet::new(kind::ACK, &[ack])?;
            if first & 15 != kind::ACK || self.was_seen(&ack) {
                return None;
            }
            self.mark_seen(ack.hash());
            return self.on_ack(now, packet, ack.payload());
        }
        if self.was_seen(packet) {
            return None;
        }
        self.mark_seen(packet.hash());
        match packet.kind {
            kind::ACK => self.on_ack(now, packet, payload),
            kind::PATH | kind::REQUEST | kind::RESPONSE | kind::TEXT => self.on_private(now, packet, signal),
            kind::GROUP_TEXT | kind::GROUP_DATA => self.on_channel(packet),
            kind::ADVERT => self.on_advert(now, packet, Some(signal), self.config.add_contacts),
            _ => None,
        }
    }

    /// Is this our own message, passed on by a repeater?
    fn on_relayed(&mut self, packet: &Packet) -> Option<Note> {
        if packet.kind != kind::TEXT && packet.kind != kind::GROUP_TEXT {
            return None;
        }
        let hash = packet.hash();
        let pending = self.pending.iter_mut().flatten().find(|p| p.packet == hash && !p.relayed)?;
        let (message, to) = (pending.id, pending.to);
        let flood = packet.route.is_flood();
        let path = match to {
            _ if flood => packet.path,
            Target::Contact(to) => self.contacts.get(to.0 as usize)?.as_ref()?.path?,
            Target::Channel => return None,
        };
        // The last to add itself to a flood is the one we hear. Along a path it is the first, which has already taken
        // itself out of the packet.
        let by = if flood { path.repeaters().next_back() } else { path.repeaters().next() }?;
        self.scratch[..by.len()].copy_from_slice(by);
        let len = by.len();
        self.pending(message)?.relayed = true;
        Some(Note::Relayed { message, by: 0..len })
    }

    /// Repeat the way back to a contact that evidently does not know it, since it still sends to everybody.
    fn repeat_path(&mut self, now: Now, contact: ContactId, packet: &Packet) {
        let there = self.contact(contact).and_then(|c| c.path);
        if packet.route.is_flood() && there.is_some() {
            self.send_path(contact, &packet.path, None, there, now.ms + REPEATED_PATH_DELAY);
        }
    }

    /// Tell a contact the way its packet took, so that it can use it. Failing to is no harm.
    fn send_path(&mut self, to: ContactId, way: &Path, extra: Option<(u8, &[u8])>, route: Option<Path>, due: u64) {
        let filler = self.random::<4>();
        let (extra_kind, extra) = extra.unwrap_or((0xFF, &filler));
        let mut plain = [0; 80];
        let mut len = 0;
        for part in [&[way.code()], way.bytes(), &[extra_kind], extra] {
            plain[len..len + part.len()].copy_from_slice(part);
            len += part.len();
        }
        if let Ok((packet, _)) = self.sealed(kind::PATH, to, &plain[..len]) {
            let _ = self.send(packet, route, due);
        }
    }

    fn on_ack(&mut self, now: Now, packet: &Packet, ack: &[u8]) -> Option<Note> {
        let ack: &[u8; 4] = ack.first_chunk()?;
        let found = self.pending.iter().flatten().find(|p| p.acks.contains(&Some(*ack)))?;
        let (message, to) = (found.id, found.to);
        self.finish(message);
        if let Target::Contact(contact) = to {
            self.touch(now, contact);
            self.repeat_path(now, contact, packet);
        }
        Some(Note::Delivered { message })
    }

    fn touch(&mut self, now: Now, contact: ContactId) {
        if let Some(Some(c)) = self.contacts.get_mut(contact.0 as usize) {
            c.alive(now, &mut self.turn);
        }
    }

    fn on_private(&mut self, now: Now, packet: &Packet, signal: Signal) -> Option<Note> {
        let ([to, from], sealed) = packet.payload().split_first_chunk()?;
        if *to != self.me.public().short() {
            return None;
        }
        // Several contacts can share the first byte. The right one is the one whose key fits.
        let (at, len) = self.contacts.iter_mut().enumerate().find_map(|(i, slot)| {
            let contact = slot.as_mut().filter(|c| c.key.short() == *from)?;
            let secret = contact.secret(&self.me)?;
            open(&secret, sealed, &mut self.scratch).map(|plain| (i, plain.len()))
        })?;
        let from = ContactId(at as u16);
        let contact = self.contacts[at].as_mut()?;
        contact.alive(now, &mut self.turn);
        if packet.route.is_flood() {
            contact.hops = Some(packet.path.hops());
            if packet.path.hops() == 0 {
                contact.signal = Some(signal);
            }
        }
        match packet.kind {
            kind::TEXT => self.on_text(now, packet, from, len),
            kind::RESPONSE => {
                let note = self.on_response(from, 0..len);
                self.repeat_path(now, from, packet);
                note
            }
            kind::PATH => self.on_path(now, packet, from, len),
            // Requests: we answer none, so nobody learns our battery or position by asking.
            _ => None,
        }
    }

    fn on_text(&mut self, now: Now, packet: &Packet, from: ContactId, len: usize) -> Option<Note> {
        let plain = &self.scratch[..len];
        let sent_at = u32::from_le_bytes(*plain.first_chunk()?);
        let kind = plain.get(4)? >> 2;
        let start = if kind == text_kind::SIGNED { 9 } else { 5 };
        let text = padded(plain.get(start..)?)?;
        let range = start..start + text.len();
        let key = self.contact(from)?.key;
        match kind {
            text_kind::PLAIN => {
                // The acknowledgement proves to the sender that we could read it. The other two bytes only make the
                // packet different from others: the sender's count of tries, and chance.
                let [a, b, c, d] = hash(&[&plain[..range.end], &key.0]);
                let try_number = plain.get(range.end + 1).copied().unwrap_or(0);
                let shown = self.is_new_text(&key, range.clone());
                let [r] = self.random();
                self.acknowledge(now, packet, from, &[a, b, c, d, try_number, r]);
                let direct = !packet.route.is_flood();
                if !shown {
                    return None;
                }
                let contact = self.contacts.get_mut(from.0 as usize)?.as_mut()?;
                contact.written = true;
                let synced = contact.synced;
                let freshness = contact.judge(now, sent_at);
                if contact.kind == Kind::Room {
                    // Only posts count there, or the next login would skip some.
                    contact.synced = synced;
                }
                Some(Note::Text { from, text: range, sent_at, freshness, hops: packet.path.hops(), direct })
            }
            text_kind::SIGNED => {
                let author = *plain[5..].first_chunk()?;
                let ack = hash::<4>(&[&plain[..range.end], &self.me.public().0]);
                let contact = self.contacts.get_mut(from.0 as usize)?.as_mut()?;
                if contact.kind != Kind::Room {
                    // Only a room may speak for others.
                    return None;
                }
                let freshness = contact.judge(now, sent_at);
                let shown = self.is_new_text(&key, range.clone());
                self.acknowledge(now, packet, from, &ack);
                self.set_written(from, true);
                shown.then_some(Note::Post { room: from, author, text: range, sent_at, freshness })
            }
            text_kind::REPLY => Some(Note::Reply { from, text: range }),
            // We take no commands.
            _ => None,
        }
    }

    /// The text in the scratch buffer was not shown lately. Also remembers it.
    fn is_new_text(&mut self, from: &PublicKey, text: Range<usize>) -> bool {
        // Without the byte that counts the tries.
        let id = hash(&[&from.0, &self.scratch[..4], &self.scratch[5..text.end]]);
        if self.texts.contains(&id) {
            return false;
        }
        self.texts[self.next_text] = id;
        self.next_text = (self.next_text + 1) % RECENT_TEXTS;
        true
    }

    fn acknowledge(&mut self, now: Now, packet: &Packet, to: ContactId, ack: &[u8]) {
        let due = now.ms + ACK_DELAY;
        if packet.route.is_flood() {
            // The sender does not know the way yet: tell it, together with the acknowledgement.
            self.send_path(to, &packet.path, Some((kind::ACK, ack)), None, due);
        } else if let Some(ack) = Packet::new(kind::ACK, &[ack]) {
            let path = self.contact(to).and_then(|c| c.path);
            let _ = self.send(ack, path, due);
        }
    }

    fn on_path(&mut self, now: Now, packet: &Packet, from: ContactId, len: usize) -> Option<Note> {
        let (&code, rest) = self.scratch[..len].split_first()?;
        let (there, rest) = Path::split(code, rest)?;
        let (&extra_kind, extra) = rest.split_first()?;
        let start = len - extra.len();
        let ack: Option<[u8; 4]> = extra.first_chunk().copied();
        let contact = self.contacts.get_mut(from.0 as usize)?.as_mut()?;
        if contact.path != Some(there) {
            contact.path = Some(there);
            contact.changed = true;
        }
        contact.hops = Some(there.hops());
        let note = match extra_kind & 15 {
            kind::ACK => {
                let ack = ack?;
                let found = self.pending.iter().flatten().find(|p| p.acks.contains(&Some(ack))).map(|p| p.id);
                found.map(|message| {
                    self.finish(message);
                    Note::Delivered { message }
                })
            }
            kind::RESPONSE => {
                let searching = |q: &Question| {
                    matches!(q.asked, Asked::Path) && q.contact == from && ack == Some(q.tag.to_le_bytes())
                };
                if self.question.as_ref().is_some_and(searching) {
                    self.question = None;
                    // Nothing more: the other side did not ask for a path.
                    return Some(Note::PathFound { contact: from, there, back: packet.path });
                }
                self.on_response(from, start..len)
            }
            _ => None,
        };
        if packet.route.is_flood() {
            self.send_path(from, &packet.path, None, Some(there), now.ms + RETURN_PATH_DELAY);
        }
        note
    }

    /// The answer to a login or request lies in the scratch buffer.
    fn on_response(&mut self, from: ContactId, range: Range<usize>) -> Option<Note> {
        let question = self.question.as_ref().filter(|q| q.contact == from)?;
        let data = &self.scratch[range.clone()];
        let tag = u32::from_le_bytes(*data.first_chunk()?);
        let note = match question.asked {
            Asked::Login => {
                if data[4..].starts_with(b"OK") {
                    // Servers of 2024 say no more than this.
                    Note::LoggedIn { contact: from, admin: false, rights: 0 }
                } else {
                    // Kind of answer (0: welcome), unused, administrator, rights.
                    let [0, _, admin, rights] = *data[4..].first_chunk()? else { return None };
                    Note::LoggedIn { contact: from, admin: admin == 1, rights }
                }
            }
            Asked::Request(request) if tag == question.tag => {
                Note::Answer { from, request, data: range.start + 4..range.end }
            }
            // An answer that came along a known path. It says nothing about the way.
            Asked::Path | Asked::Request(_) => return None,
        };
        self.question = None;
        Some(note)
    }

    fn on_channel(&mut self, packet: &Packet) -> Option<Note> {
        let (hash, sealed) = packet.payload().split_first()?;
        let (at, len) = self.channels.iter().enumerate().find_map(|(i, channel)| {
            let channel = channel.as_ref().filter(|c| c.hash == *hash)?;
            open(&channel.secret, sealed, &mut self.scratch).map(|plain| (i, plain.len()))
        })?;
        let channel = ChannelId(at as u8);
        let plain = &self.scratch[..len];
        if packet.kind == kind::GROUP_DATA {
            let ([a, b, size], data) = plain.split_first_chunk()?;
            data.get(..*size as usize)?;
            let format = u16::from_le_bytes([*a, *b]);
            return Some(Note::ChannelData { channel, format, data: 3..3 + *size as usize });
        }
        let sent_at = u32::from_le_bytes(*plain.first_chunk()?);
        if plain.get(4)? >> 2 != text_kind::PLAIN {
            return None;
        }
        let text = padded(&plain[5..])?;
        Some(Note::ChannelText { channel, text: 5..5 + text.len(), sent_at, hops: packet.path.hops() })
    }

    fn on_advert(&mut self, now: Now, packet: &Packet, signal: Option<Signal>, add: bool) -> Option<Note> {
        let payload = packet.payload();
        let (key, rest) = payload.split_first_chunk()?;
        let (time, rest) = rest.split_first_chunk()?;
        let (signature, data) = rest.split_first_chunk()?;
        let key = PublicKey(*key);
        let data = &data[..data.len().min(MAX_DATA)];
        if key == self.me.public() {
            return None;
        }
        let time_number = u32::from_le_bytes(*time);
        let known = self.find(&key);
        // An old one, sent again by somebody else. This check also saves the work of checking the signature.
        if known.and_then(|id| self.contact(id)).is_some_and(|c| time_number <= c.advert_time) {
            return None;
        }
        let mut signed = [0; 36 + MAX_DATA];
        signed[..32].copy_from_slice(&key.0);
        signed[32..36].copy_from_slice(time);
        signed[36..36 + data.len()].copy_from_slice(data);
        if !key.verify(&signed[..36 + data.len()], signature) {
            return None;
        }
        let about = About::parse(data)?;
        if about.name.as_str().is_empty() {
            return None;
        }
        let contact = match known {
            // One that did not come by radio is wanted.
            None if add => self.add_contact(Contact { lasting: signal.is_none(), ..Contact::new(key, "", about.kind) }),
            known => known,
        };
        let hops = packet.path.hops();
        if let Some(c) = contact.and_then(|id| self.contacts.get_mut(id.0 as usize)?.as_mut()) {
            c.update(&about, time_number);
            if let Some(signal) = signal {
                c.alive(now, &mut self.turn);
                // An advert to neighbours has no hops either, and both mean direct range.
                c.hops = Some(hops);
                c.signal = (hops == 0).then_some(signal);
            }
        }
        Some(Note::Advert { contact, key, name: about.name, kind: about.kind, new: known.is_none(), hops })
    }

    fn on_trace(&mut self, packet: &Packet) -> Option<Note> {
        let (head, hashes) = packet.payload().split_first_chunk::<9>()?;
        let size = 1u8 << (head[8] & 3);
        let tag = u32::from_le_bytes(*head.first_chunk()?);
        // Here the path holds the reception at each step so far, one byte for each, whatever its code says.
        let snr = packet.path.bytes();
        if self.trace != Some(tag) || snr.len() * (size as usize) < hashes.len() {
            return None;
        }
        self.trace = None;
        self.scratch[..snr.len()].copy_from_slice(snr);
        // Our own traces are never longer than this.
        let hashes = &hashes[..hashes.len().min(MAX_WAY)];
        let end = MAX_PATH + hashes.len();
        self.scratch[MAX_PATH..end].copy_from_slice(hashes);
        Some(Note::Trace { snr: 0..snr.len(), hashes: MAX_PATH..end, size })
    }

    fn on_control(&mut self, payload: &[u8]) -> Option<Note> {
        let ([kind, snr, tag @ ..], key) = payload.split_first_chunk::<6>()?;
        // An answer to our call, from a repeater, with its whole key.
        if *kind != 0x92 || self.discovery != Some(u32::from_le_bytes(*tag)) {
            return None;
        }
        Some(Note::Nearby { key: PublicKey(*key.first_chunk()?), snr_there: *snr as i8 })
    }
}

// The longest trace must fit into a packet, and the longest message, encrypted.
const _: () = assert!(9 + MAX_WAY <= MAX_PAYLOAD);
const _: () = assert!(2 + sealed_len(5 + MAX_TEXT + 2) <= MAX_PAYLOAD && sealed_len(3 + 165) < MAX_PAYLOAD);
