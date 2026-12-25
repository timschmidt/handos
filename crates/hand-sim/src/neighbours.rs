//! Others on the mesh, so that messages have somewhere to go: Sam, who
//! answers, behind the repeater on the ridge, and Kestrel, who is out of
//! reach. No radio is involved: packets go from one to the other in memory.

use hand_apps::Notice;
use hand_apps::services::MeshNet as _;
use hand_meshcore::model::{Kind, Position, Signal};
use hand_meshcore::{Channel, Config, Contact, Event, Identity, MAX_PACKET, Node, Now, Reach, Timing};
use hand_system::talk::Talk;
use std::collections::HashSet;

/// Of an empty and of a full packet, near enough to the US preset.
pub const TIMING: Timing = Timing { empty_us: 60_000, full_us: 1_000_000 };
/// Of the group that we and Sam are in.
const GROUP: [u8; 16] = *b"a made-up secret";
/// Milliseconds of one step.
const STEP: u64 = 10;
/// The first byte of the repeater's key.
const RIDGE: u8 = 3;

const ANSWERS: [&str; 4] = [
    "Leaving in ten minutes",
    "OK. Bring the rope?",
    "At the hut, 2 °C and clear",
    "Can hardly hear you, say it again further up",
];

fn identity(seed: u8) -> Identity {
    Identity::from_seed(&[seed; 32]).expect("any seed gives a key")
}

type Sam = Node<fn(&mut [u8]), 8, 2, 8, 4>;

fn dice(out: &mut [u8]) {
    crate::machine::random(out);
}

struct Packet {
    /// 0 is us, 1 the repeater, 2 Sam.
    from: usize,
    raw: Vec<u8>,
    end: u64,
    /// Another one was in the air at the same time.
    broken: bool,
}

/// The air and everybody else in it.
pub struct Neighbours {
    ms: u64,
    air: Vec<Packet>,
    sam: Box<Sam>,
    /// What Sam is about to write, when, and whether to the group.
    answers: Vec<(u64, bool)>,
    count: usize,
    /// What the repeater has passed on, and what it will.
    seen: HashSet<Vec<u8>>,
    queue: Vec<(u64, Vec<u8>)>,
    /// We know of them.
    met: bool,
}

impl Default for Neighbours {
    fn default() -> Self {
        Self::new()
    }
}

impl Neighbours {
    #[must_use]
    pub fn new() -> Self {
        let config = Config { silent: false, ..Config::new("Sam Bright", TIMING) };
        let mut sam: Box<Sam> = Box::new(Node::new(identity(2), config, dice));
        sam.add_channel(Channel::new("Ridge group", &GROUP));
        Self {
            ms: 0,
            air: Vec::new(),
            sam,
            answers: Vec::new(),
            count: 0,
            seen: HashSet::new(),
            queue: Vec::new(),
            met: false,
        }
    }

    /// What we know of the others from the start, unless it is stored
    /// already.
    fn meet(&mut self, me: &mut Talk<'_>, unix: u32) {
        self.met = true;
        if (0..).map_while(|i| me.channel(i)).any(|c| c.name == "Ridge group") {
            return;
        }
        me.add_channel(Channel::new("Ridge group", &GROUP));
        for (seed, name, kind, heard) in
            [(RIDGE, "Ridge Repeater", Kind::Repeater, 60), (4, "Kestrel", Kind::Person, 25_200)]
        {
            let mut c = Contact::new(identity(seed).public(), name, kind);
            c.heard = unix.saturating_sub(heard);
            me.add_peer(c);
        }
    }

    /// Lets time pass up to `ms`. Returns what the shell should hear.
    pub fn run(&mut self, me: &mut Talk<'_>, ms: u64, unix: i64, zone: hand_pim::zone::Zone) -> Vec<Notice> {
        let mut news = Vec::new();
        while self.ms + STEP <= ms {
            self.ms += STEP;
            let now = Now { ms: self.ms, unix: unix as u32 };
            me.set_time(unix, zone, self.ms);
            if !self.met && me.key().is_some() {
                self.meet(me, now.unix);
            }
            for i in (0..self.air.len()).rev() {
                if self.air[i].end <= self.ms {
                    let p = self.air.swap_remove(i);
                    self.land(me, &p, now, &mut news);
                }
            }
            // Not at once: our own packet would meet this one at the repeater.
            if self.ms == 3000 {
                // On the ridge, a kilometre to the north-east.
                _ = self.sam.advertise(now, Reach::Everyone, Position::new(51_009_500, -981_000));
            }
            self.think(now);
            while let Some(n) = me.tick() {
                news.push(n);
            }
            self.send(me, now);
        }
        news
    }

    /// Who hears whom: we and Sam only the repeater.
    fn linked(a: usize, b: usize) -> bool {
        a.abs_diff(b) == 1
    }

    fn land(&mut self, me: &mut Talk<'_>, p: &Packet, now: Now, news: &mut Vec<Notice>) {
        let airtime = Self::airtime(p.raw.len()) as u32 * 1000;
        match p.from {
            0 if me.sent(&p.raw, airtime) => news.push(Notice::Changed),
            2 => self.sam.sent(now, airtime),
            _ => {}
        }
        if p.broken {
            return;
        }
        let signal = Signal { rssi_dbm: -97, snr_quarter_db: 14 };
        if Self::linked(p.from, 0) {
            news.extend(me.receive(&p.raw, signal));
        }
        if Self::linked(p.from, 1) {
            self.repeat(&p.raw);
        }
        if Self::linked(p.from, 2) {
            let event = self.sam.receive(now, &p.raw, signal);
            let group = match event {
                Some(Event::Text { .. }) => Some(false),
                Some(Event::ChannelText { .. }) => Some(true),
                _ => None,
            };
            // Reading and typing takes a while.
            self.answers.extend(group.map(|g| (self.ms + 9000, g)));
        }
    }

    /// Packets that go to everybody get this repeater's name on their list;
    /// those that follow a path lose it.
    fn repeat(&mut self, raw: &[u8]) {
        let (Some(header), Some(hops)) = (raw.first(), raw.get(1).map(|h| usize::from(h & 63))) else { return };
        let mut id = raw.get(2 + hops..).unwrap_or(&[]).to_vec();
        id.push(header >> 2);
        let mut raw = raw.to_vec();
        match header & 3 {
            1 => {
                raw.insert(2 + hops, identity(RIDGE).public().0[0]);
                raw[1] += 1;
            }
            2 if hops > 0 && raw[2] == identity(RIDGE).public().0[0] => {
                raw.remove(2);
                raw[1] -= 1;
            }
            _ => return,
        }
        if self.seen.insert(id) {
            self.queue.push((self.ms + 200, raw));
        }
    }

    /// Sam's answers.
    fn think(&mut self, now: Now) {
        while self.sam.tick(now).is_some() {}
        if let Some(i) = self.answers.iter().position(|a| a.0 <= self.ms) {
            let group = self.answers.remove(i).1;
            let text = ANSWERS[self.count % ANSWERS.len()];
            self.count += 1;
            let channel = self.sam.channels().next().map(|c| c.0);
            let person = self.sam.contacts().find(|c| c.1.kind == Kind::Person).map(|c| c.0);
            match (group, channel, person) {
                (true, Some(c), _) => _ = self.sam.send_to_channel(now, c, text),
                (false, _, Some(p)) => _ = self.sam.send_text(now, p, text),
                _ => {}
            }
        }
    }

    fn airtime(len: usize) -> u64 {
        u64::from(TIMING.empty_us + (TIMING.full_us - TIMING.empty_us) * len as u32 / 255) / 1000
    }

    fn send(&mut self, me: &mut Talk<'_>, now: Now) {
        for who in 0..3 {
            if self.air.iter().any(|p| p.from == who) {
                continue;
            }
            let busy = self.air.iter().any(|p| Self::linked(p.from, who));
            let mut buf = [0; MAX_PACKET];
            let raw = match who {
                0 => me.outgoing(&mut buf).map(|n| buf[..n].to_vec()),
                2 => self.sam.outgoing(now, &mut buf).map(|n| buf[..n].to_vec()),
                _ if busy => None,
                _ => self.queue.iter().position(|q| q.0 <= self.ms).map(|i| self.queue.remove(i).1),
            };
            let Some(raw) = raw else { continue };
            if busy {
                if who == 0 {
                    me.busy()
                } else {
                    self.sam.channel_busy(now)
                }
                continue;
            }
            // Two at once at the repeater disturb each other.
            let mut broken = false;
            for p in self.air.iter_mut().filter(|p| p.from != 1 && who != 1) {
                (p.broken, broken) = (true, true);
            }
            self.air.push(Packet { from: who, end: self.ms + Self::airtime(raw.len()), raw, broken });
        }
    }
}
