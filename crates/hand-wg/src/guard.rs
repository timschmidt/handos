//! What may leave a device beside its tunnel. Whoever hands frames to the radio
//! asks [`Rule::lets`] for each, whoever has made it: then nothing gets out
//! by a way that was forgotten.
//!
//! Three things a tunnel itself cannot do without, and they stay near or say
//! little: ARP and DHCP, which nobody passes on; its own datagrams to the other
//! side; and the question where the other side is, for its name and no
//! other. Everything else is held back, or, if the owner wants only
//! some networks to go through the tunnel, what goes to those.

use crate::conf::{Conf, HOST, NETS, NOTHING};
use crate::{Endpoint, Net, addresses};

const ETHERNET: usize = 14;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    /// There is no tunnel.
    Free,
    /// Only what the tunnel needs.
    Shut,
    /// Everything, but not to the networks behind the tunnel.
    Beside,
}

/// See the [module's](self) description.
#[derive(Clone)]
pub struct Rule {
    way: Way,
    /// Where the datagrams of the tunnel go to, and the port that they come from.
    tunnel: Option<(Endpoint, u16)>,
    nets: [Net; NETS],
    host: [u8; HOST],
    host_len: u8,
}

impl Rule {
    /// Without a tunnel, or with one that is switched off.
    pub const FREE: Self = Self { way: Way::Free, tunnel: None, nets: [NOTHING; NETS], host: [0; HOST], host_len: 0 };
    /// With one that cannot be read yet, as nobody has unlocked the device.
    pub const SHUT: Self = Self { way: Way::Shut, ..Self::FREE };

    /// `all`: nothing leaves beside it. Otherwise only what the file gives to
    /// the tunnel has to go through it.
    #[must_use]
    pub fn new(conf: &Conf, all: bool) -> Self {
        let way = if all || conf.is_all() { Way::Shut } else { Way::Beside };
        let mut rule = Self { way, nets: conf.allowed, ..Self::FREE };
        let host = conf.host().as_bytes();
        rule.host[..host.len()].copy_from_slice(host);
        rule.host_len = host.len() as u8;
        rule
    }

    /// The other side has moved, or our port is another one.
    pub fn set_tunnel(&mut self, to: Option<(Endpoint, u16)>) {
        self.tunnel = to;
    }

    #[must_use]
    pub fn is_free(&self) -> bool {
        self.way == Way::Free
    }

    /// Nothing but the tunnel.
    #[must_use]
    pub fn is_shut(&self) -> bool {
        self.way == Way::Shut
    }

    /// Whether this Ethernet frame may go.
    #[must_use]
    pub fn lets(&self, frame: &[u8]) -> bool {
        if self.way == Way::Free {
            return true;
        }
        let Some((head, packet)) = frame.split_first_chunk::<ETHERNET>() else { return false };
        match [head[12], head[13]] {
            [8, 6] => return true,
            [8, 0] => {}
            // IPv6 and whatever else has no way through the tunnel.
            _ => return false,
        }
        let Some((_, to, len)) = addresses(packet) else { return false };
        // Of a part of a packet nobody knows the ports, and we make none.
        let whole = packet[6] & 0x3f == 0 && packet[7] == 0;
        let Some(after) = packet[..len].get(usize::from(packet[0] & 15) * 4..) else { return false };
        let udp = (whole && packet[9] == 17).then(|| after.split_first_chunk::<8>()).flatten();
        if let Some((ports, text)) = udp {
            let (source, port) = (u16::from_be_bytes([ports[0], ports[1]]), u16::from_be_bytes([ports[2], ports[3]]));
            let ours = self.tunnel.is_some_and(|(e, p)| e == Endpoint { ip: to, port } && p == source);
            if ours || (source, port) == (68, 67) || (port == 53 && self.asks_for_host(text)) {
                return true;
            }
        }
        self.way == Way::Beside && !self.nets.iter().any(|n| n.has(to))
    }

    /// One question, and it is for the other side of the tunnel.
    fn asks_for_host(&self, m: &[u8]) -> bool {
        let Some((head, mut q)) = m.split_first_chunk::<12>() else { return false };
        // A question; one of them, and nothing else that could carry words.
        if head[2] & 0x80 != 0 || head[4..] != [0, 1, 0, 0, 0, 0, 0, 0] || self.host_len == 0 {
            return false;
        }
        for part in self.host[..self.host_len.into()].split(|c| *c == b'.') {
            let Some((n, rest)) = q.split_first() else { return false };
            let Some((name, rest)) = rest.split_at_checked(part.len()) else { return false };
            if usize::from(*n) != part.len() || !name.eq_ignore_ascii_case(part) {
                return false;
            }
            q = rest;
        }
        // The end of the name, kind and class.
        q.len() == 5 && q[0] == 0
    }
}
