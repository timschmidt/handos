//! Packets on byte streams. TCP and serial lines use one framing; modems that
//! speak KISS use another. Datagrams such as UDP need none.

use crate::{Error, MTU};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Framing {
    /// `7e … 7e` with `7d` as escape.
    Hdlc,
    /// `c0 00 … c0` with `db` as escape.
    Kiss,
}

impl Framing {
    /// Mark, escape, and what stands for each of them after an escape.
    fn codes(self) -> [u8; 4] {
        match self {
            Self::Hdlc => [0x7e, 0x7d, 0x5e, 0x5d],
            Self::Kiss => [0xc0, 0xdb, 0xdc, 0xdd],
        }
    }

    /// The bytes to send for a packet. At most twice its size and three.
    pub fn encode(self, packet: &[u8]) -> impl Iterator<Item = u8> {
        let [mark, escape, for_mark, for_escape] = self.codes();
        let body = packet.iter().flat_map(move |&b| {
            let (first, second) = match b {
                _ if b == mark => (escape, Some(for_mark)),
                _ if b == escape => (escape, Some(for_escape)),
                _ => (b, None),
            };
            [Some(first), second].into_iter().flatten()
        });
        let command = (self == Self::Kiss).then_some(0);
        [mark].into_iter().chain(command).chain(body).chain([mark])
    }

    /// As [`Self::encode`], into a buffer.
    pub fn write(self, packet: &[u8], out: &mut [u8]) -> Result<usize, Error> {
        let mut n = 0;
        for b in self.encode(packet) {
            *out.get_mut(n).ok_or(Error::Full)? = b;
            n += 1;
        }
        Ok(n)
    }
}

/// Finds the packets in received bytes. Damage costs only the packet it hits.
pub struct Decoder {
    framing: Framing,
    buf: [u8; MTU + 1],
    len: usize,
    escaped: bool,
    /// Too long or broken: wait for the next mark.
    skip: bool,
}

impl Decoder {
    pub const fn new(framing: Framing) -> Self {
        // Whatever comes before the first mark is the end of something else.
        Self { framing, buf: [0; MTU + 1], len: 0, escaped: false, skip: true }
    }

    /// Takes one byte and returns the packet it completes.
    pub fn push(&mut self, byte: u8) -> Option<&[u8]> {
        let [mark, escape, for_mark, for_escape] = self.framing.codes();
        if byte == mark {
            let whole = !self.skip && !self.escaped;
            let len = core::mem::take(&mut self.len);
            (self.escaped, self.skip) = (false, false);
            let frame = &self.buf[..len];
            return match self.framing {
                _ if !whole => None,
                Framing::Hdlc => Some(frame).filter(|f| !f.is_empty()),
                // The command byte: its lower half is 0 for data, the upper half a port.
                Framing::Kiss => frame.split_first().filter(|(c, f)| **c & 15 == 0 && !f.is_empty()).map(|(_, f)| f),
            };
        }
        if self.skip {
            return None;
        }
        let byte = match (self.escaped, byte) {
            (false, b) if b == escape => {
                self.escaped = true;
                return None;
            }
            (false, b) => b,
            (true, b) if b == for_mark => mark,
            (true, b) if b == for_escape => escape,
            (true, _) => {
                self.skip = true;
                return None;
            }
        };
        self.escaped = false;
        match self.buf.get_mut(self.len) {
            Some(room) => {
                *room = byte;
                self.len += 1;
            }
            None => self.skip = true,
        }
        None
    }
}
