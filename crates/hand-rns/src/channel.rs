//! Messages over a link that arrive once, in order, and are repeated until confirmed.

use crate::link::{Link, MAX_DATA};
use crate::packet::{PacketBuf, context};
use crate::{Error, Random};

const HEAD: usize = 6;
/// Most bytes in one message.
pub const MAX_MESSAGE: usize = MAX_DATA - HEAD;
const TRIES: u8 = 5;

/// Kinds from here on are used by the protocol itself.
pub const RESERVED: u16 = 0xf000;
/// A piece of a byte stream; see [`Piece`].
pub const STREAM: u16 = 0xff00;

#[derive(Clone, Copy)]
struct Sent {
    seq: u16,
    packet: PacketBuf,
    hash: [u8; 32],
    at: u64,
    tries: u8,
}

#[derive(Clone, Copy)]
struct Early {
    seq: u16,
    kind: u16,
    len: u16,
    data: [u8; MAX_MESSAGE],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Message<'a> {
    pub kind: u16,
    pub data: &'a [u8],
}

/// Keeps up to `TX` unconfirmed messages (560 bytes each) and `RX`
/// messages that arrived early (about 430 each).
pub struct Channel<const TX: usize, const RX: usize> {
    next_out: u16,
    next_in: u16,
    sent: [Option<Sent>; TX],
    early: [Option<Early>; RX],
}

impl<const TX: usize, const RX: usize> Default for Channel<TX, RX> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const TX: usize, const RX: usize> Channel<TX, RX> {
    pub const fn new() -> Self {
        Self { next_out: 0, next_in: 0, sent: [None; TX], early: [None; RX] }
    }

    /// Whether another message can be sent. The oldest unconfirmed one holds up
    /// the rest even if later ones are confirmed: the receiver has to keep those
    /// until it arrives, and its room is limited too.
    pub fn ready(&self) -> bool {
        self.sent.iter().flatten().all(|s| usize::from(self.next_out.wrapping_sub(s.seq)) < TX)
    }

    /// Packs a message. [`Error::Full`] if too many are unconfirmed or it is too long.
    pub fn send(
        &mut self,
        link: &Link,
        kind: u16,
        parts: &[&[u8]],
        now: u64,
        rng: &mut impl Random,
    ) -> Result<PacketBuf, Error> {
        if !self.ready() {
            return Err(Error::Full);
        }
        let slot = self.sent.iter_mut().find(|s| s.is_none()).ok_or(Error::Full)?;
        let len: usize = parts.iter().map(|p| p.len()).sum();
        let mut b = [0; MAX_DATA];
        let mut w = crate::msgpack::Writer::new(&mut b);
        w.raw(&kind.to_be_bytes()).raw(&self.next_out.to_be_bytes()).raw(&(len as u16).to_be_bytes());
        parts.iter().for_each(|p| _ = w.raw(p));
        let n = w.finish()?;
        let packet = link.seal(context::CHANNEL, &[&b[..n]], rng)?;
        *slot = Some(Sent { seq: self.next_out, packet, hash: packet.hash(), at: now, tries: 1 });
        self.next_out = self.next_out.wrapping_add(1);
        Ok(packet)
    }

    /// Tells of a confirmation on this link. Returns whether it was for one of our messages.
    pub fn proven(&mut self, hash: &[u8; 32]) -> bool {
        let found = self.sent.iter_mut().find(|s| s.is_some_and(|s| s.hash == *hash));
        found.map(|s| *s = None).is_some()
    }

    /// The next unconfirmed message that is due to be sent again. Call often, about
    /// every 100 ms while something is unconfirmed. After [`Error::NoAnswer`] the
    /// link is of no use any more and should be closed.
    pub fn repeat(&mut self, link: &Link, now: u64) -> Result<Option<&PacketBuf>, Error> {
        let wait = u64::from(link.round_trip()) * 5 / 2 + 250;
        for s in self.sent.iter_mut().flatten() {
            // Each try waits longer, so a slow link is not made slower still.
            if now.saturating_sub(s.at) >= wait * u64::from(s.tries) {
                if s.tries >= TRIES {
                    return Err(Error::NoAnswer);
                }
                (s.at, s.tries) = (now, s.tries + 1);
                return Ok(Some(&s.packet));
            }
        }
        Ok(None)
    }

    /// Takes in content of context [`context::CHANNEL`]. If this succeeds, answer
    /// the packet with [`Link::prove`], also when it is a repeated one and there
    /// is no message. Afterwards take what became due with [`Self::next_early`].
    pub fn receive<'a>(&mut self, plain: &'a [u8]) -> Result<Option<Message<'a>>, Error> {
        let (h, data) = plain.split_first_chunk::<HEAD>().ok_or(Error::Malformed)?;
        let word = |i: usize| u16::from_be_bytes([h[i], h[i + 1]]);
        let (kind, seq, len) = (word(0), word(2), word(4));
        if usize::from(len) != data.len() || data.len() > MAX_MESSAGE {
            return Err(Error::Malformed);
        }
        match seq.wrapping_sub(self.next_in) {
            0 => {
                self.next_in = self.next_in.wrapping_add(1);
                Ok(Some(Message { kind, data }))
            }
            0x8000.. => Ok(None),
            _ if self.early.iter().flatten().any(|e| e.seq == seq) => Ok(None),
            _ => {
                let slot = self.early.iter_mut().find(|e| e.is_none()).ok_or(Error::Full)?;
                let mut e = Early { seq, kind, len, data: [0; MAX_MESSAGE] };
                e.data[..data.len()].copy_from_slice(data);
                *slot = Some(e);
                Ok(None)
            }
        }
    }

    /// The next message, if it arrived before its turn. Copies it to `out`.
    pub fn next_early<'a>(&mut self, out: &'a mut [u8; MAX_MESSAGE]) -> Option<Message<'a>> {
        let slot = self.early.iter_mut().find(|e| e.is_some_and(|e| e.seq == self.next_in))?;
        let e = slot.take()?;
        self.next_in = self.next_in.wrapping_add(1);
        *out = e.data;
        Some(Message { kind: e.kind, data: &out[..e.len.into()] })
    }
}

/// A piece of a byte stream, the content of a [`STREAM`] message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece<'a> {
    pub stream: u16,
    /// Nothing follows on this stream.
    pub end: bool,
    /// The data is bzip2; see [`crate::bunzip`].
    pub compressed: bool,
    pub data: &'a [u8],
}

impl<'a> Piece<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, Error> {
        let (h, data) = data.split_first_chunk::<2>().ok_or(Error::Malformed)?;
        let h = u16::from_be_bytes(*h);
        Ok(Self { stream: h & 0x3fff, end: h & 0x8000 != 0, compressed: h & 0x4000 != 0, data })
    }

    /// The two bytes in front of the data.
    pub fn head(&self) -> [u8; 2] {
        (self.stream & 0x3fff | (self.end as u16) << 15 | (self.compressed as u16) << 14).to_be_bytes()
    }
}
