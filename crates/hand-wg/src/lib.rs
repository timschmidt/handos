//! WireGuard for one tunnel to one other side, after the paper "WireGuard: Next
//! Generation Kernel Network Tunnel" by J. A. Donenfeld and the page
//! wireguard.com/protocol. Neither the kernel's code nor that of
//! wireguard-tools was read: they are GPL.
//!
//! - [`tunnel`]: keys that are agreed on, packets that are sealed and opened, and
//!   when something is due. It is handed the time, random numbers and
//!   datagrams, and says what to send; sockets are the caller's.
//! - [`conf`]: the `.conf` files that everybody else uses, and a record of the
//!   same for a store that seals it.
//! - [`guard`]: which frames may leave a device beside the tunnel.
//!
//! **What it cannot do:** IPv6, inside or outside; several other sides.
//!
//! **Quantum computers.** The exchange is X25519 alone, so whoever records it may
//! read it one day. Only the preshared key of the `.conf` file protects from that,
//! and it is mixed in as the paper says.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub mod conf;
pub mod guard;
mod noise;
mod session;
pub mod tunnel;

pub use conf::Conf;
pub use noise::public_key;
pub use tunnel::{Heard, Tunnel};

/// An address, IPv4 only.
pub type Ip = [u8; 4];

/// Where datagrams go to and come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub ip: Ip,
    pub port: u16,
}

/// A network, `10.0.0.0/24`; or an address with the size of its network.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Net {
    pub ip: Ip,
    pub bits: u8,
}

impl Net {
    pub const ALL: Self = Self { ip: [0; 4], bits: 0 };

    #[must_use]
    pub fn has(&self, ip: Ip) -> bool {
        let mask = u32::MAX.checked_shl(32 - u32::from(self.bits.min(32))).unwrap_or(0);
        (u32::from_be_bytes(self.ip) ^ u32::from_be_bytes(ip)) & mask == 0
    }
}

/// Where an IPv4 packet comes from, where it goes, and how long it is by its own
/// account. `None` if it is none, or cut off.
#[must_use]
pub fn addresses(packet: &[u8]) -> Option<(Ip, Ip, usize)> {
    let head = packet.first_chunk::<20>()?;
    let len = usize::from(u16::from_be_bytes([head[2], head[3]]));
    let good = head[0] >> 4 == 4 && head[0] & 15 >= 5 && len >= 20 && len <= packet.len();
    good.then_some(([head[12], head[13], head[14], head[15]], [head[16], head[17], head[18], head[19]], len))
}

/// Tells both ends of a connection that begins how long a packet may be: a
/// tunnel may carry less than the stack before it believes. Only the option that
/// says so in the first packet of TCP is changed, and only to something smaller.
pub fn clamp(packet: &mut [u8], mtu: u16) {
    const SYN: u8 = 2;
    const MSS: u8 = 2;
    let Some((_, _, len)) = addresses(packet) else { return };
    let (head, first) = (usize::from(packet[0] & 15) * 4, packet[6] & 0x1f == 0 && packet[7] == 0);
    if packet[9] != 6 || !first {
        return;
    }
    let Some(tcp) = packet.get_mut(head..len).filter(|t| t.len() >= 20 && t[13] & SYN != 0) else { return };
    let most = mtu.saturating_sub(40);
    let (mut at, end) = (20, tcp.len().min(usize::from(tcp[12] >> 4) * 4));
    while at + 4 <= end {
        match tcp[at] {
            0 => return,
            1 => at += 1,
            MSS if tcp[at + 1] == 4 => {
                let old = u16::from_be_bytes([tcp[at + 2], tcp[at + 3]]);
                if old > most {
                    tcp[at + 2..at + 4].copy_from_slice(&most.to_be_bytes());
                    // RFC 1624. Beside a border of 16 bits the bytes count the
                    // other way round.
                    let turn = |v: u16| if at % 2 == 0 { v } else { v.swap_bytes() };
                    let sum = u32::from(!u16::from_be_bytes([tcp[16], tcp[17]]));
                    let sum = sum + u32::from(!turn(old)) + u32::from(turn(most));
                    let sum = (sum & 0xffff) + (sum >> 16);
                    let sum = !(((sum & 0xffff) + (sum >> 16)) as u16);
                    tcp[16..18].copy_from_slice(&sum.to_be_bytes());
                }
                return;
            }
            _ => at += usize::from(tcp[at + 1]).max(2),
        }
    }
}
