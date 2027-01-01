//! A repeater or a room, for the simulator and for tests. It is in builds with the feature `server` only.
//!
//! It keeps to what the original's `simple_repeater` and `simple_room_server` do with packets of companions; whatever
//! else these can do is missing. That [`Node`](crate::Node) gets on with the originals themselves is for
//! `tests/interop.rs` to show.

use crate::crypto::{Identity, PublicKey, hash, open};
use crate::model::{Kind, Name};
use crate::text::{MAX_TEXT, padded};
use crate::wire::{MAX_PACKET, MAX_PAYLOAD, Packet, Path, Route, kind};

const CLIENTS: usize = 4;
const POSTS: usize = 16;
const QUEUE: usize = 16;
const SEEN: usize = 128;

/// As in the original: how long a new post waits, and the pauses between two.
const POST_DELAY: u32 = 6;
const PUSH_PAUSE: u64 = 1200;
const LOGIN_PAUSE: u64 = 2000;
const ANSWER_DELAY: u64 = 300;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rights {
    Read,
    Write,
    Admin,
}

struct Client {
    key: PublicKey,
    rights: Rights,
    path: Option<Path>,
    /// Of the last message and the last question, by the client's clock.
    time: u32,
    asked: u32,
    synced: u32,
    ack: Option<([u8; 4], u32, u64)>,
    failures: u8,
}

struct Post {
    author: [u8; 4],
    at: u32,
    text: [u8; MAX_TEXT],
    len: u8,
}

struct Queued {
    packet: Packet,
    due: u64,
}

/// See the module.
pub struct Server {
    me: Identity,
    name: Name,
    kind: Kind,
    admin: &'static str,
    guest: &'static str,
    /// Everybody may read, whatever the password.
    pub open: bool,
    clients: [Option<Client>; CLIENTS],
    posts: [Option<Post>; POSTS],
    next_post: usize,
    last_post: u32,
    queue: [Option<Queued>; QUEUE],
    seen: [[u8; 8]; SEEN],
    next_seen: usize,
    dice: u32,
    push_at: u64,
    started: u64,
    received: u32,
    sent: u32,
}

impl Server {
    #[must_use]
    pub fn new(me: Identity, name: &str, kind: Kind, admin: &'static str, guest: &'static str) -> Self {
        Self {
            dice: u32::from_le_bytes(hash(&[&me.public().0])),
            me,
            name: Name::new(name),
            kind,
            admin,
            guest,
            open: false,
            clients: [const { None }; CLIENTS],
            posts: [const { None }; POSTS],
            next_post: 0,
            last_post: 0,
            queue: [const { None }; QUEUE],
            seen: [[0; 8]; SEEN],
            next_seen: 0,
            push_at: 0,
            started: 0,
            received: 0,
            sent: 0,
        }
    }

    #[must_use]
    pub fn key(&self) -> PublicKey {
        self.me.public()
    }

    /// It lost its power: posts and clients are gone.
    pub fn restart(&mut self, ms: u64) {
        self.clients = [const { None }; CLIENTS];
        self.posts = [const { None }; POSTS];
        self.queue = [const { None }; QUEUE];
        self.started = ms;
    }

    /// The texts in the room, the oldest first.
    pub fn posts(&self) -> impl Iterator<Item = &str> {
        let all = self.posts[self.next_post..].iter().chain(&self.posts[..self.next_post]).flatten();
        all.filter_map(|p| core::str::from_utf8(&p.text[..usize::from(p.len)]).ok())
    }

    fn roll(&mut self) -> [u8; 4] {
        self.dice = self.dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        hash(&[&self.dice.to_le_bytes()])
    }

    fn mark(&mut self, id: [u8; 8]) -> bool {
        if self.seen.contains(&id) {
            return false;
        }
        self.seen[self.next_seen] = id;
        self.next_seen = (self.next_seen + 1) % SEEN;
        true
    }

    fn queue(&mut self, packet: Packet, due: u64) {
        if let Some(place) = self.queue.iter_mut().find(|q| q.is_none()) {
            *place = Some(Queued { packet, due });
        }
    }

    fn send(&mut self, mut packet: Packet, path: Option<Path>, due: u64) {
        (packet.route, packet.path) = path.map_or((Route::Flood, Path::empty(1)), |p| (Route::Direct, p));
        self.mark(packet.hash());
        self.queue(packet, due);
    }

    fn sealed(&self, kind: u8, to: &PublicKey, plain: &[u8]) -> Option<Packet> {
        let secret = self.me.shared(to)?;
        let mut packet = Packet::new(kind, &[&[to.short(), self.key().short()]])?;
        packet.seal(&secret, plain)?;
        Some(packet)
    }

    /// Everybody shall know of it.
    pub fn advertise(&mut self, ms: u64, unix: u32) {
        let (key, time) = (self.key(), unix.to_le_bytes());
        let mut about = [0; 32];
        about[0] = 0x80 | if self.kind == Kind::Room { 3 } else { 2 };
        let name = crate::text::fit(self.name.as_str(), 31);
        about[1..=name.len()].copy_from_slice(name.as_bytes());
        let about = &about[..=name.len()];
        let mut signed = [0; 36 + 32];
        signed[..32].copy_from_slice(&key.0);
        signed[32..36].copy_from_slice(&time);
        signed[36..36 + about.len()].copy_from_slice(about);
        let signature = self.me.sign(&signed[..36 + about.len()]);
        if let Some(packet) = Packet::new(kind::ADVERT, &[&key.0, &time, &signature, about]) {
            self.send(packet, None, ms);
        }
    }

    /// Somebody else writes in the room.
    pub fn post(&mut self, unix: u32, author: &PublicKey, text: &str) {
        let text = crate::text::fit(text, MAX_TEXT).as_bytes();
        // No two at the same second: the time is the number of a post.
        self.last_post = unix.max(self.last_post + 1);
        let [a, b, c, d, ..] = author.0;
        let mut post = Post { author: [a, b, c, d], at: self.last_post, text: [0; MAX_TEXT], len: text.len() as u8 };
        post.text[..text.len()].copy_from_slice(text);
        self.posts[self.next_post] = Some(post);
        self.next_post = (self.next_post + 1) % POSTS;
    }

    /// The next packet, if it is time. It counts as sent.
    pub fn outgoing(&mut self, ms: u64, out: &mut [u8; MAX_PACKET]) -> Option<usize> {
        let due = self.queue.iter_mut().filter(|q| q.as_ref().is_some_and(|q| q.due <= ms));
        let next = due.min_by_key(|q| q.as_ref().map(|q| q.due))?.take()?;
        self.sent += 1;
        Some(next.packet.write(out))
    }

    /// Hands out posts.
    pub fn tick(&mut self, ms: u64, unix: u32) {
        if self.kind != Kind::Room || ms < self.push_at {
            return;
        }
        self.push_at = ms + PUSH_PAUSE;
        for i in 0..CLIENTS {
            let Some(c) = &mut self.clients[i] else { continue };
            if let Some((_, _, late)) = c.ack {
                if late > ms {
                    continue;
                }
                (c.ack, c.failures) = (None, c.failures + 1);
            }
            if c.failures >= 3 {
                continue;
            }
            let [a, b, c4, d, ..] = c.key.0;
            let own = [a, b, c4, d];
            let (key, path, synced) = (c.key, c.path, c.synced);
            let fresh = |p: &&Post| p.at > synced && unix >= p.at + POST_DELAY && p.author != own;
            let Some(p) = self.posts.iter().flatten().filter(fresh).min_by_key(|p| p.at) else { continue };
            let mut plain = [0; 9 + MAX_TEXT];
            let len = 9 + usize::from(p.len);
            plain[..4].copy_from_slice(&p.at.to_le_bytes());
            plain[5..9].copy_from_slice(&p.author);
            plain[9..len].copy_from_slice(&p.text[..usize::from(p.len)]);
            let at = p.at;
            plain[4] = 2 << 2 | self.roll()[0] & 3;
            let ack = hash(&[&plain[..len], &key.0]);
            if let (Some(packet), Some(c)) = (self.sealed(kind::TEXT, &key, &plain[..len]), &mut self.clients[i]) {
                let wait = path.map_or(12_000, |p| 4000 + 2000 * (u64::from(p.hops()) + 1));
                c.ack = Some((ack, at, ms + wait));
                self.send(packet, path, ms);
            }
            return;
        }
    }

    /// A packet from the air. `snr` is how well it came, in quarters of a decibel.
    pub fn receive(&mut self, ms: u64, unix: u32, raw: &[u8], snr: i8) {
        let Some(packet) = Packet::parse(raw) else { return };
        self.received += 1;
        if packet.kind == kind::TRACE && !packet.route.is_flood() {
            return self.pass_trace(packet, ms, snr);
        }
        let mine = packet.route.is_flood() || packet.path.hops() == 0;
        if !mine {
            return self.pass_on(packet, ms);
        }
        if !self.mark(packet.hash()) {
            return;
        }
        let for_me = packet.payload().first() == Some(&self.key().short());
        let taken = match packet.kind {
            kind::ACK => packet.payload().first_chunk().is_some_and(|a| self.confirmed(*a)),
            kind::ANONYMOUS if for_me => self.log_in(&packet, ms, unix).is_some(),
            kind::TEXT | kind::REQUEST | kind::PATH if for_me => self.private(&packet, ms, unix).is_some(),
            _ => false,
        };
        if !taken && packet.route.is_flood() {
            self.repeat(packet, ms);
        }
    }

    /// The last step of a path, and the traces along it, go through without being looked at twice.
    fn pass_on(&mut self, mut packet: Packet, ms: u64) {
        let key = self.key();
        let size = packet.path.hash_size();
        let bytes = packet.path.bytes();
        if self.kind != Kind::Repeater || !key.0.starts_with(&bytes[..size]) || !self.mark(packet.hash()) {
            return;
        }
        if let Some((path, _)) = Path::split(packet.path.code() - 1, &bytes[size..]) {
            packet.path = path;
            self.queue(packet, ms + 200);
        }
    }

    fn repeat(&mut self, mut packet: Packet, ms: u64) {
        let size = packet.path.hash_size();
        let old = packet.path;
        let len = old.bytes().len();
        let mut way = [0; 64 + 3];
        way[..len].copy_from_slice(old.bytes());
        way[len..len + size].copy_from_slice(&self.key().0[..size]);
        if self.kind == Kind::Repeater
            && old.hops() < 63
            && let Some((path, _)) = Path::split(old.code() + 1, &way[..len + size])
        {
            packet.path = path;
            self.queue(packet, ms + 200);
        }
    }

    fn pass_trace(&mut self, mut packet: Packet, ms: u64, snr: i8) {
        let Some((head, hashes)) = packet.payload().split_first_chunk::<9>() else { return };
        let size = 1usize << (head[8] & 3);
        let at = packet.path.bytes().len();
        let next = hashes.chunks_exact(size).nth(at);
        if self.kind != Kind::Repeater || !next.is_some_and(|h| self.key().0.starts_with(h)) || at >= 63 {
            return;
        }
        let mut way = [0; 64];
        way[..at].copy_from_slice(packet.path.bytes());
        way[at] = snr as u8;
        if self.mark(packet.hash())
            && let Some((path, _)) = Path::split(at as u8 + 1, &way[..=at])
        {
            packet.path = path;
            self.queue(packet, ms + 200);
        }
    }

    fn confirmed(&mut self, ack: [u8; 4]) -> bool {
        for c in self.clients.iter_mut().flatten() {
            if let Some((_, at, _)) = c.ack.filter(|a| a.0 == ack) {
                (c.ack, c.synced, c.failures) = (None, at, 0);
                return true;
            }
        }
        false
    }

    fn log_in(&mut self, packet: &Packet, ms: u64, unix: u32) -> Option<()> {
        let (key, sealed) = packet.payload()[1..].split_first_chunk()?;
        let key = PublicKey(*key);
        let secret = self.me.shared(&key)?;
        let mut plain = [0; MAX_PAYLOAD];
        let plain = open(&secret, sealed, &mut plain)?;
        let time = u32::from_le_bytes(*plain.first_chunk()?);
        let room = self.kind == Kind::Room;
        let synced = if room { u32::from_le_bytes(*plain.get(4..)?.first_chunk()?) } else { 0 };
        let password = padded(&plain[if room { 8 } else { 4 }..])?;
        let known = self.clients.iter().position(|c| c.as_ref().is_some_and(|c| c.key == key));
        let rights = match known.and_then(|i| self.clients[i].as_ref()) {
            Some(c) if password.is_empty() => c.rights,
            _ if password == self.admin => Rights::Admin,
            _ if password == self.guest => Rights::Write,
            _ if self.open => Rights::Read,
            // It says nothing at all.
            _ => return Some(()),
        };
        let place = known.or_else(|| self.clients.iter().position(Option::is_none)).unwrap_or(0);
        if known.and_then(|i| self.clients[i].as_ref()).is_some_and(|c| time <= c.time) {
            return Some(());
        }
        let path = self.clients[place].as_ref().filter(|_| known.is_some() && !packet.route.is_flood());
        let path = path.and_then(|c| c.path);
        let asked = time;
        self.clients[place] = Some(Client { key, rights, path, time, asked, synced, ack: None, failures: 0 });
        self.push_at = ms + LOGIN_PAUSE;
        let mut answer = [0; 13];
        answer[..4].copy_from_slice(&unix.to_le_bytes());
        answer[6] = match rights {
            Rights::Admin => 1,
            Rights::Write => 0,
            Rights::Read => 2,
        };
        answer[7] = match rights {
            Rights::Admin => 3,
            Rights::Write => 2,
            Rights::Read => 0,
        };
        answer[8..12].copy_from_slice(&self.roll());
        self.answer(packet, &key, path, &answer, ms)
    }

    fn answer(&mut self, to: &Packet, key: &PublicKey, path: Option<Path>, data: &[u8], ms: u64) -> Option<()> {
        if to.route.is_flood() {
            let mut plain = [0; 64 + 2 + 64];
            let way = to.path.bytes();
            let len = 2 + way.len();
            plain[0] = to.path.code();
            plain[1..1 + way.len()].copy_from_slice(way);
            plain[1 + way.len()] = kind::RESPONSE;
            plain.get_mut(len..len + data.len())?.copy_from_slice(data);
            let packet = self.sealed(kind::PATH, key, &plain[..len + data.len()])?;
            self.send(packet, None, ms + ANSWER_DELAY);
        } else {
            let packet = self.sealed(kind::RESPONSE, key, data)?;
            self.send(packet, path, ms + ANSWER_DELAY);
        }
        Some(())
    }

    fn private(&mut self, packet: &Packet, ms: u64, unix: u32) -> Option<()> {
        let (&[_, from], sealed) = packet.payload().split_first_chunk()?;
        let mut plain = [0; MAX_PAYLOAD];
        let (at, len) = self.clients.iter().enumerate().find_map(|(i, c)| {
            let c = c.as_ref().filter(|c| c.key.short() == from)?;
            open(&self.me.shared(&c.key)?, sealed, &mut plain).map(|p| (i, p.len()))
        })?;
        let plain = &plain[..len];
        let c = self.clients[at].as_mut()?;
        let (key, rights) = (c.key, c.rights);
        if packet.kind == kind::PATH {
            let (&code, rest) = plain.split_first()?;
            let (path, rest) = Path::split(code, rest)?;
            c.path = Some(path);
            if rest.first().is_some_and(|k| k & 15 == kind::ACK) {
                self.confirmed(*rest.get(1..)?.first_chunk()?);
            }
            return Some(());
        }
        let time = u32::from_le_bytes(*plain.first_chunk()?);
        c.failures = 0;
        if packet.kind == kind::REQUEST {
            if time < c.asked {
                return Some(());
            }
            (c.asked, c.failures) = (time, 0);
            let path = c.path;
            // The answer begins with the time of the question, by which it is known.
            let mut data = [0; 4 + 56];
            data[..4].copy_from_slice(&plain[..4]);
            let len = match plain.get(4)? {
                1 => {
                    let up = ((ms - self.started) / 1000) as u32;
                    data[4..6].copy_from_slice(&4012u16.to_le_bytes());
                    data[12..16].copy_from_slice(&self.received.to_le_bytes());
                    data[16..20].copy_from_slice(&self.sent.to_le_bytes());
                    data[24..28].copy_from_slice(&up.to_le_bytes());
                    60
                }
                // The battery: channel 1, kind "voltage", in hundredths of a volt.
                3 => {
                    data[4..8].copy_from_slice(&[1, 116, 1, 145]);
                    8
                }
                _ => return Some(()),
            };
            return self.answer(packet, &key, path, &data[..len], ms);
        }
        if self.kind != Kind::Room || plain.get(4)? >> 2 != 0 || rights == Rights::Read || time < c.time {
            return Some(());
        }
        let again = time == c.time;
        c.time = time;
        let path = c.path;
        let text = padded(plain.get(5..)?)?;
        if !again {
            self.post(unix, &key, text);
        }
        let ack: [u8; 4] = hash(&[&plain[..5 + text.len()], &key.0]);
        self.send(Packet::new(kind::ACK, &[&ack])?, path, ms + 200);
        Some(())
    }
}
