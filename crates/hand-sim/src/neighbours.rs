//! Others on the mesh, so that messages have somewhere to go: Sam, who
//! answers, and the room of a hut, both behind the repeater on the ridge, and
//! Kestrel, who is out of reach. No radio is involved: packets go from one to
//! the other in memory.
//!
//! Our own packets are asked of `hand-radio` all the same, as they would be on
//! a device that sends: whether the chosen region allows them, and whether
//! this hour has time left for them.

use hand_apps::Notice;
use hand_apps::services::MeshNet as _;
use hand_meshcore::model::{Kind, Position, Signal};
use hand_meshcore::server::Server;
use hand_meshcore::{Channel, Config, Contact, Event, Identity, MAX_PACKET, Node, Now, Reach, Timing};
use hand_radio::region::{EU_BANDS, Rule};
use hand_system::air::{ANTENNA, Plan};
use hand_system::talk::Talk;
use std::collections::VecDeque;

/// Of an empty and of a full packet, near enough to the US preset.
pub const TIMING: Timing = Timing { empty_us: 60_000, full_us: 1_000_000 };
/// Of the group that we and Sam are in.
const GROUP: [u8; 16] = *b"a made-up secret";
/// Milliseconds of one step.
const STEP: u64 = 10;
const HOUR: u64 = 3_600_000;
/// The first byte of the repeater's and of the room's seed.
const RIDGE: u8 = 3;
const HUT: u8 = 5;
/// The words to get in as a guest, and as the one who runs it.
pub const PASSWORD: &str = "hello";
pub const ADMIN: &str = "ridgeway";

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
    /// 0 is us, 1 the repeater, 2 Sam, 3 the room.
    from: usize,
    raw: Vec<u8>,
    end: u64,
    /// Another one was in the air at the same time.
    broken: bool,
}

/// What happens to packets on the way, each in so many of a thousand.
#[derive(Clone, Copy, Debug, Default)]
pub struct Weather {
    pub lost: u32,
    pub damaged: u32,
    /// They come once more, some seconds later.
    pub doubled: u32,
    pub late: u32,
}

/// The air and everybody else in it.
pub struct Neighbours {
    ms: u64,
    air: Vec<Packet>,
    sam: Box<Sam>,
    ridge: Box<Server>,
    hut: Box<Server>,
    /// What Sam is about to write, when, and whether to the group.
    answers: Vec<(u64, bool)>,
    count: usize,
    /// We know of them.
    met: bool,
    pub weather: Weather,
    /// What comes later: when, and to whom.
    later: Vec<(u64, usize, Vec<u8>)>,
    dice: u32,
    /// Our radio is switched on, and how it is set if it may send.
    on: bool,
    plan: Option<Plan>,
    /// When our packets of the last hour ended, and how long they took, in ms and us.
    spent: VecDeque<(u64, u32)>,
    /// The most that any hour had, in us.
    pub most: u64,
    /// So many of our packets went out.
    pub sent: u32,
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
            ridge: Box::new(Server::new(identity(RIDGE), "Ridge Repeater", Kind::Repeater, ADMIN, PASSWORD)),
            hut: Box::new(Server::new(identity(HUT), "Hut board", Kind::Room, ADMIN, PASSWORD)),
            answers: Vec::new(),
            count: 0,
            met: false,
            weather: Weather::default(),
            later: Vec::new(),
            dice: 1,
            on: false,
            plan: None,
            spent: VecDeque::new(),
            most: 0,
            sent: 0,
        }
    }

    /// How our radio is set. The others have the same network.
    pub fn tune(&mut self, on: bool, plan: Option<Plan>) {
        if self.plan != plan {
            let timing = plan.map_or(TIMING, |p| p.timing());
            self.sam.set_config(Config { timing, ..*self.sam.config() });
        }
        (self.on, self.plan) = (on, plan);
    }

    /// The room, for what somebody else writes there.
    pub fn room(&mut self) -> &mut Server {
        &mut self.hut
    }

    /// Everybody else has forgotten what was on its way, and the room who was in it.
    pub fn restart(&mut self) {
        self.air.clear();
        self.later.clear();
        self.ridge.restart(self.ms);
        self.hut.restart(self.ms);
    }

    fn chance(&mut self, of_thousand: u32) -> bool {
        self.dice = self.dice.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.dice >> 16) % 1000 < of_thousand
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
            while let Some(i) = self.later.iter().position(|l| l.0 <= self.ms) {
                let (_, to, raw) = self.later.swap_remove(i);
                self.hear(me, to, &raw, now, &mut news);
            }
            // Not at once: our own packet would meet this one at the repeater.
            if self.ms == 3000 {
                // On the ridge, a kilometre to the north-east.
                _ = self.sam.advertise(now, Reach::Everyone, Position::new(51_009_500, -981_000));
            }
            if self.ms == 7000 {
                self.hut.advertise(self.ms, now.unix);
            }
            self.think(now);
            self.hut.tick(self.ms, now.unix);
            while let Some(n) = me.tick() {
                news.push(n);
            }
            self.send(me, now);
        }
        news
    }

    /// Everybody but the repeater hears only that one.
    fn linked(a: usize, b: usize) -> bool {
        a != b && (a == 1 || b == 1)
    }

    fn land(&mut self, me: &mut Talk<'_>, p: &Packet, now: Now, news: &mut Vec<Notice>) {
        let airtime = self.airtime_us(p.raw.len());
        match p.from {
            0 if me.sent(airtime) => news.push(Notice::Changed),
            2 => _ = self.sam.sent(now, airtime),
            _ => {}
        }
        if p.broken {
            return;
        }
        for to in (0..4).filter(|to| Self::linked(p.from, *to)) {
            if self.chance(self.weather.lost) {
                continue;
            }
            let mut raw = p.raw.clone();
            if self.chance(self.weather.damaged) {
                let at = self.dice as usize % raw.len();
                raw[at] ^= 1 << (self.dice >> 8 & 7);
            }
            if self.chance(self.weather.doubled) {
                self.later.push((self.ms + 4000, to, raw.clone()));
            }
            if self.chance(self.weather.late) {
                self.later.push((self.ms + 2500, to, raw));
            } else {
                self.hear(me, to, &raw, now, news);
            }
        }
    }

    fn hear(&mut self, me: &mut Talk<'_>, to: usize, raw: &[u8], now: Now, news: &mut Vec<Notice>) {
        let signal = Signal { rssi_dbm: -97, snr_quarter_db: 14 };
        match to {
            0 if self.on => news.extend(me.receive(raw, signal)),
            1 => self.ridge.receive(self.ms, now.unix, raw, 26),
            2 => {
                let event = self.sam.receive(now, raw, signal);
                let group = match event {
                    Some(Event::Text { .. }) => Some(false),
                    Some(Event::ChannelText { .. }) => Some(true),
                    _ => None,
                };
                // Reading and typing takes a while.
                self.answers.extend(group.map(|g| (self.ms + 9000, g)));
            }
            3 => self.hut.receive(self.ms, now.unix, raw, 9),
            _ => {}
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

    fn airtime_us(&self, len: usize) -> u32 {
        match &self.plan {
            Some(p) => p.link.airtime_us(len),
            None => TIMING.empty_us + (TIMING.full_us - TIMING.empty_us) * len as u32 / 255,
        }
    }

    /// The law for one packet of ours: true if it may go now.
    fn may_send(&mut self, me: &mut Talk<'_>, us: u32) -> bool {
        let Some(plan) = &self.plan else {
            me.refused();
            return false;
        };
        let Ok(grant) = plan.region.grant(&plan.link, ANTENNA, 22) else {
            me.refused();
            return false;
        };
        let end = self.ms + u64::from(us) / 1000;
        while self.spent.front().is_some_and(|s| s.0 + HOUR <= self.ms) {
            self.spent.pop_front();
        }
        let sum = self.spent.iter().map(|s| u64::from(s.1)).sum::<u64>() + u64::from(us);
        if let Rule::Eu(band) = grant.rule
            && sum > HOUR * u64::from(EU_BANDS[usize::from(band)].duty_permille)
        {
            let free = self.spent.front().map_or(HOUR, |s| s.0 + HOUR - self.ms);
            me.hold(free);
            return false;
        }
        self.spent.push_back((end, us));
        self.most = self.most.max(sum);
        self.sent += 1;
        true
    }

    fn send(&mut self, me: &mut Talk<'_>, now: Now) {
        for who in 0..4 {
            if self.air.iter().any(|p| p.from == who) {
                continue;
            }
            let busy = self.air.iter().any(|p| Self::linked(p.from, who));
            let mut buf = [0; MAX_PACKET];
            let len = match who {
                0 => me.outgoing(&mut buf),
                2 => self.sam.outgoing(now, &mut buf),
                _ if busy => None,
                1 => self.ridge.outgoing(self.ms, &mut buf),
                _ => self.hut.outgoing(self.ms, &mut buf),
            };
            let Some(raw) = len.map(|n| buf[..n].to_vec()) else { continue };
            if busy {
                if who == 0 {
                    me.busy()
                } else {
                    self.sam.channel_busy(now)
                }
                continue;
            }
            let us = self.airtime_us(raw.len());
            if who == 0 && !self.may_send(me, us) {
                continue;
            }
            // Two at once at the repeater disturb each other.
            let mut broken = false;
            for p in self.air.iter_mut().filter(|p| p.from != 1 && who != 1) {
                (p.broken, broken) = (true, true);
            }
            self.air.push(Packet { from: who, end: self.ms + u64::from(us) / 1000, raw, broken });
        }
    }
}
