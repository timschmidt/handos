//! What lies in the modem's store, and which of it belongs together.
//!
//! Only this short table is in memory. The parts of a long message stay in the modem until the last one has come, so
//! that neither a restart nor an empty battery loses one.

use crate::pdu::{Deliver, Part};
use heapless::Vec;

/// Messages that are looked at in one go. If there are more, the others come once these are deleted.
const MOST: usize = 64;
/// Parts that are put together: 1836 letters. Of a longer one each part is a message of its own.
pub const PARTS: usize = 12;
/// So long a message waits for its missing parts, in seconds.
const PATIENCE: u32 = 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    pub index: u16,
    /// Of its sender.
    from: u32,
    pub sent: u32,
    part: Option<Part>,
}

/// One message, whole or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Set {
    /// Where its parts lie, in their order. 0 for one that is missing: the store counts from 1.
    pub parts: Vec<u16, PARTS>,
    /// Everything that goes from the store with it, also a part that came twice.
    pub all: Vec<Found, 16>,
    pub sent: u32,
}

pub struct Table {
    all: Vec<Found, MOST>,
    /// The latest time of the network that was seen: often nobody else knows one.
    latest: u32,
}

pub fn hash(s: &str) -> u32 {
    s.bytes().fold(0x811c_9dc5, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193))
}

impl Table {
    pub const fn new() -> Self {
        Self { all: Vec::new(), latest: 0 }
    }

    pub fn clear(&mut self) {
        self.all.clear();
    }

    pub fn put(&mut self, index: u16, m: &Deliver<'_>) {
        self.latest = self.latest.max(m.sent);
        let part = m.part.filter(|p| usize::from(p.of) <= PARTS);
        _ = self.all.push(Found { index, from: hash(&m.from), sent: m.sent, part });
    }

    pub fn drop_these(&mut self, which: impl Fn(&Found) -> bool) {
        self.all.retain(|f| !which(f));
    }

    /// The first message that is whole; or one that nobody will complete any more. `now` is 0 if nobody knows the
    /// time.
    pub fn next(&self, now: u32) -> Option<Set> {
        let whole = self.all.iter().filter_map(|f| self.set(f)).find(|s| !s.parts.contains(&0));
        let now = self.latest.max(now);
        let late = |f: &&Found| now.saturating_sub(f.sent) > PATIENCE || self.all.is_full();
        whole.or_else(|| self.all.iter().find(late).and_then(|f| self.set(f)))
    }

    fn set(&self, first: &Found) -> Option<Set> {
        let mut set = Set { parts: Vec::new(), all: Vec::new(), sent: first.sent };
        let Some(p) = first.part else {
            set.parts.push(first.index).ok()?;
            set.all.push(*first).ok()?;
            return Some(set);
        };
        set.parts.resize(p.of.into(), 0).ok()?;
        for f in &self.all {
            let Some(q) = f.part.filter(|q| f.from == first.from && (q.reference, q.of) == (p.reference, p.of)) else {
                continue;
            };
            if set.all.push(*f).is_err() {
                break;
            }
            let place = set.parts.get_mut(usize::from(q.part) - 1)?;
            if *place == 0 {
                *place = f.index;
            }
            set.sent = set.sent.min(f.sent);
        }
        Some(set)
    }
}
