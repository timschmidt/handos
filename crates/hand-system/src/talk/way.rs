//! Rooms, repeaters, and the way to a node. Only a radio that sends needs it, so it is in builds with the feature
//! `mesh-sends` only.
//!
//! The network loses packets and nobody says so. Each question is therefore asked up to three times before the owner
//! reads that there was no answer. A wrong password has none either.

use super::{PEERS, Str, Talk, channel_key};
use core::fmt::Write as _;
use hand_apps::Notice;
use hand_apps::services::{Added, Login, NodeStatus, Quest, Traced, Way};
use hand_meshcore::model::Kind;
use hand_meshcore::uri::write_contact;
use hand_meshcore::{Channel, ChannelId, Contact, ContactId, Event, Path, Request, SendError, Status};
use hand_ui::text;

const TRIES: u8 = 3;
/// So many repeaters of a trace are kept.
const STEPS: usize = 16;
/// A trace has no end of its own. So long, and so much longer for each step, in ms.
const TRACE_MS: u64 = 15_000;
const STEP_MS: u64 = 3_000;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum What {
    #[default]
    Login,
    Status,
    Way,
}

/// What was asked, and what came of it. The numbers are those of the nodes outside, with who had the place before.
pub(super) struct Inquiry {
    asked: Option<(u32, What)>,
    tries: u8,
    password: Str<16>,
    login: (u32, Login),
    /// A bit for each place of somebody who has let us in, and as one who may change things.
    doors: u64,
    keys: u64,
    search: (u32, Quest),
    status: Option<(u32, NodeStatus)>,
    trace: (u32, Quest),
    traces: u8,
    until: u64,
    steps: [([u8; 3], i8); STEPS],
    /// Bytes of each, and how many.
    size: u8,
    count: u8,
    /// How we have heard the last of them.
    last: i8,
}

impl Inquiry {
    pub(super) const NEW: Self = Self {
        asked: None,
        tries: 0,
        password: Str::new(),
        login: (0, Login::No),
        doors: 0,
        keys: 0,
        search: (0, Quest::None),
        status: None,
        trace: (0, Quest::None),
        traces: 0,
        until: 0,
        steps: [([0; 3], 0); STEPS],
        size: 0,
        count: 0,
        last: 0,
    };

    pub(super) fn wipe(&mut self) {
        self.password.wipe();
        *self = Self::NEW;
    }

    /// Somebody else has this place now.
    pub(super) fn forget(&mut self, chat: usize) {
        if chat < PEERS {
            self.doors &= !(1 << chat);
            self.keys &= !(1 << chat);
        }
    }

    /// When the trace is over, in ms.
    pub(super) fn wake_at(&self) -> Option<u64> {
        (self.trace.1 == Quest::Runs).then_some(self.until)
    }
}

/// What one of these questions has brought.
pub(super) enum Found {
    In { from: ContactId, admin: bool },
    Status(ContactId, NodeStatus),
    Way(ContactId),
    Nothing(ContactId),
    Trace { steps: [([u8; 3], i8); STEPS], size: u8, count: u8, last: i8 },
}

impl Found {
    pub(super) fn of(e: &Event<'_>) -> Option<Self> {
        Some(match *e {
            Event::LoggedIn { contact, admin, .. } => Self::In { from: contact, admin },
            Event::Answer { from, request: Request::Status, data } => {
                let s = Status::parse(data)?;
                let (millivolts, up) = (s.battery_mv, s.uptime / 60);
                Self::Status(from, NodeStatus { millivolts, up, received: s.received, sent: s.sent })
            }
            Event::PathFound { contact, .. } => Self::Way(contact),
            Event::NoAnswer { contact } => Self::Nothing(contact),
            Event::Trace { snr, hashes, size, signal } => {
                let mut steps = [([0; 3], 0); STEPS];
                let n = usize::from(size).clamp(1, 3);
                let all = hashes.chunks_exact(usize::from(size).max(1)).zip(snr);
                let mut count = 0;
                for (to, (hash, db)) in steps.iter_mut().zip(all) {
                    to.0[..n].copy_from_slice(&hash[..n]);
                    to.1 = *db as i8;
                    count += 1;
                }
                Self::Trace { steps, size: n as u8, count, last: signal.snr_quarter_db }
            }
            _ => return None,
        })
    }
}

impl Talk<'_> {
    /// The node with this number, if it is one of the mesh.
    fn peer(&self, node: u32) -> Option<ContactId> {
        self.seat(node).filter(|c| *c < PEERS).map(|c| ContactId(c as u16)).filter(|c| self.node.contact(*c).is_some())
    }

    fn ask_once(&mut self, to: ContactId, what: What) -> bool {
        let now = self.now;
        let asked = match what {
            What::Login => {
                let password = self.kept.inquiry.password;
                self.node.log_in(now, to, &password)
            }
            What::Status => self.node.request(now, to, Request::Status),
            What::Way => self.node.find_path(now, to),
        };
        asked.is_ok()
    }

    fn ask(&mut self, node: u32, what: What) -> bool {
        // One at a time: the network has no room for more, and the node keeps one. And without a clock the question
        // would look like an old one that somebody has recorded.
        let free = self.kept.inquiry.asked.is_none() && self.now.unix != 0;
        let Some(to) = self.peer(node).filter(|_| free) else { return false };
        if !self.ask_once(to, what) {
            return false;
        }
        let q = &mut self.kept.inquiry;
        (q.asked, q.tries) = (Some((node, what)), 1);
        match what {
            What::Login => q.login = (node, Login::Asking),
            What::Way => q.search = (node, Quest::Runs),
            What::Status => {}
        }
        true
    }

    pub(super) fn log_in_to(&mut self, node: u32, password: &str) -> bool {
        if self.kept.inquiry.asked.is_some() {
            return false;
        }
        self.kept.inquiry.password = password.into();
        let asked = self.ask(node, What::Login);
        if !asked {
            self.kept.inquiry.password.wipe();
        }
        asked
    }

    pub(super) fn ask_status_of(&mut self, node: u32) -> bool {
        self.ask(node, What::Status)
    }

    pub(super) fn find_way_to(&mut self, node: u32) -> bool {
        self.ask(node, What::Way)
    }

    pub(super) fn forget_way_to(&mut self, node: u32) {
        if let Some(c) = self.peer(node) {
            self.node.forget_path(c);
        }
    }

    pub(super) fn trace_to(&mut self, node: u32) -> Traced {
        let Some(to) = self.peer(node) else { return Traced::No };
        match self.node.trace(self.now, to) {
            Ok(()) => {
                let hops = self.node.contact(to).and_then(|c| c.path).map_or(0, |p| u64::from(p.hops()));
                let q = &mut self.kept.inquiry;
                q.traces = if q.trace == (node, Quest::Runs) { q.traces + 1 } else { 1 };
                (q.trace, q.count) = ((node, Quest::Runs), 0);
                q.until = self.now.ms + TRACE_MS + 2 * hops * STEP_MS;
                Traced::Sent
            }
            Err(SendError::TooLong) => Traced::TooFar,
            Err(_) => Traced::No,
        }
    }

    /// True if a trace has come to an end without an answer.
    pub(super) fn trace_is_late(&mut self) -> bool {
        let q = &mut self.kept.inquiry;
        if q.wake_at().is_none_or(|t| t > self.now.ms) {
            return false;
        }
        let node = q.trace.0;
        if q.traces < TRIES && self.trace_to(node) == Traced::Sent {
            return false;
        }
        self.kept.inquiry.trace.1 = Quest::NoAnswer;
        true
    }

    /// The question of this kind to this node is answered, and no other.
    fn answered(&mut self, from: ContactId, what: What) -> bool {
        let node = self.id_of(from.0.into());
        let q = &mut self.kept.inquiry;
        let done = q.asked == Some((node, what));
        if done {
            q.asked = None;
            q.password.wipe();
        }
        done
    }

    pub(super) fn found(&mut self, found: Found) -> Notice {
        match found {
            Found::In { from, admin } => {
                if self.answered(from, What::Login) {
                    let node = self.id_of(from.0.into());
                    let (q, bit) = (&mut self.kept.inquiry, 1 << (from.0 & 63));
                    q.doors |= bit;
                    q.keys = if admin { q.keys | bit } else { q.keys & !bit };
                    q.login = (node, if admin { Login::Admin } else { Login::In });
                }
            }
            Found::Status(from, status) => {
                if self.answered(from, What::Status) {
                    self.kept.inquiry.status = Some((self.id_of(from.0.into()), status));
                }
            }
            Found::Way(from) => {
                if self.answered(from, What::Way) {
                    self.kept.inquiry.search.1 = Quest::Done;
                }
            }
            Found::Nothing(from) => {
                let Some((node, what)) = self.kept.inquiry.asked else { return Notice::Changed };
                if self.peer(node) != Some(from) {
                    // That node was deleted meanwhile.
                    self.kept.inquiry.asked = None;
                    self.kept.inquiry.password.wipe();
                    return Notice::Changed;
                }
                if self.kept.inquiry.tries < TRIES && self.ask_once(from, what) {
                    self.kept.inquiry.tries += 1;
                    return Notice::Changed;
                }
                _ = self.answered(from, what);
                let q = &mut self.kept.inquiry;
                match what {
                    What::Login => q.login.1 = Login::NoAnswer,
                    What::Way => q.search.1 = Quest::NoAnswer,
                    What::Status => {}
                }
            }
            Found::Trace { steps, size, count, last } => {
                let q = &mut self.kept.inquiry;
                q.trace.1 = Quest::Done;
                (q.steps, q.size, q.count, q.last) = (steps, size, count, last);
            }
        }
        Notice::Changed
    }

    /// The name of a repeater, or the beginning of its key.
    fn called(&self, hash: &[u8]) -> Str<32> {
        if let Some(c) = self.node.repeater(hash).and_then(|r| self.node.contact(r)) {
            return c.name.as_str().into();
        }
        let mut hex = Str::new();
        hash.iter().for_each(|b| _ = write!(hex, "{b:02x}"));
        hex
    }

    fn via(&self, path: &Path) -> Str<96> {
        let mut all = Str::new();
        for hash in path.repeaters() {
            _ = write!(all, "{}{}", if all.is_empty() { "" } else { ", " }, self.called(hash));
        }
        all
    }

    pub(super) fn way_to(&self, node: u32) -> Option<Way> {
        let to = self.peer(node)?;
        let path = self.node.contact(to)?.path;
        let q = &self.kept.inquiry;
        let of = |(of, what): (u32, Quest)| if of == node { what } else { Quest::None };
        let bit = 1 << (to.0 & 63);
        Some(Way {
            hops: path.map(|p| p.hops()),
            via: path.map_or(Str::new(), |p| self.via(&p)),
            login: match q.login {
                (of, login) if of == node && login != Login::No => login,
                _ if q.keys & bit != 0 => Login::Admin,
                _ if q.doors & bit != 0 => Login::In,
                _ => Login::No,
            },
            search: of(q.search),
            trace: of(q.trace),
            status: q.status.filter(|s| s.0 == node).map(|s| s.1),
        })
    }

    pub(super) fn step_of_trace(&self, node: u32, i: usize) -> Option<(Str<32>, i8)> {
        let q = &self.kept.inquiry;
        let count = usize::from(q.count);
        if q.trace != (node, Quest::Done) || i > count {
            return None;
        }
        if i == count {
            return Some((Str::new(), q.last));
        }
        let (hash, db) = q.steps.get(i)?;
        Some((self.called(&hash[..usize::from(q.size).min(3)]), *db))
    }

    // ---- Channels ----

    fn take_channel(&mut self, c: Channel) -> Added {
        if let Some((id, _)) = self.node.channels().find(|(_, o)| o.key() == c.key()) {
            return Added::Channel(id.0.into());
        }
        match self.node.add_channel(c) {
            Some(id) => {
                let chat = PEERS + usize::from(id.0);
                self.settle(chat);
                self.touch(chat, 0);
                Added::Channel(id.0.into())
            }
            None => Added::Full,
        }
    }

    pub(super) fn new_channel(&mut self, name: &str) -> Option<u32> {
        let name = name.trim();
        if !self.open || name.is_empty() {
            return None;
        }
        let mut key = [0; 16];
        (self.random)(&mut key);
        match self.take_channel(Channel::new(name, &key)) {
            Added::Channel(id) => Some(id),
            _ => None,
        }
    }

    /// See [`channel_key`] for what is no link.
    pub(super) fn add_from(&mut self, text: &str, name: &str) -> Added {
        let (text, name) = (text.trim(), name.trim());
        if !self.open {
            return Added::Full;
        }
        if let Some(c) = Channel::from_uri(text) {
            let named = if name.is_empty() { c } else { c.named(name) };
            return if named.name.as_str().is_empty() { Added::Bad } else { self.take_channel(named) };
        }
        if let Some(mut c) = Contact::from_uri(text) {
            if self.node.identity().public() == c.key || c.name.as_str().is_empty() {
                return Added::Bad;
            }
            // Whoever is known already is only kept from now on.
            let there = self.node.find(&c.key).filter(|i| !self.node_leaves(i.0.into()));
            c.lasting = true;
            let id = there.or_else(|| self.node.add_contact(c));
            let Some(id) = id else { return Added::Full };
            if there.is_none() {
                self.settle(id.0.into());
            }
            self.node.set_lasting(id, true);
            self.touch(id.0.into(), 0);
            return Added::Node(self.id_of(id.0.into()));
        }
        channel_key(text, name).map_or(Added::Bad, |c| self.take_channel(c))
    }

    pub(super) fn link_of(&self, channel: u32) -> Str<224> {
        let mut link = Str::new();
        if let Some(c) = u8::try_from(channel).ok().and_then(|i| self.node.channel(ChannelId(i))) {
            _ = c.write_uri(&mut link);
        }
        link
    }

    pub(super) fn own_link(&self) -> Str<224> {
        let mut link = Str::new();
        if let Some(key) = self.key() {
            // Whoever has no name is refused by others.
            let begin: Str<8> = text!("{:02x}{:02x}{:02x}{:02x}", key.0[0], key.0[1], key.0[2], key.0[3]);
            let name = Some(self.node.config().name.as_str()).filter(|n| !n.is_empty()).unwrap_or(&begin);
            _ = write_contact(name, &key, Kind::Person, &mut link);
        }
        link
    }

    /// Who has written in a room: a name if we know them, else the beginning of their key.
    pub(super) fn writer(&self, key: [u8; 4]) -> Str<32> {
        match self.node.contacts().find(|c| c.1.key.0.starts_with(&key)) {
            Some((_, c)) => c.name.as_str().into(),
            None => text!("{:02x}{:02x}", key[0], key[1]),
        }
    }
}

const _: () = assert!(PEERS <= 64, "a bit for each in `Inquiry`");
