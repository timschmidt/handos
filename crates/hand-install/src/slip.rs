//! Packets on a serial line: SLIP, RFC 1055.
const END: u8 = 0xC0;
const ESC: u8 = 0xDB;
const ESC_END: u8 = 0xDC;
const ESC_ESC: u8 = 0xDD;

/// No answer of the loader is longer. What is longer is noise.
const LONGEST: usize = 1024;

#[must_use]
pub fn encode(packet: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(packet.len() + 16);
    out.push(END);
    for &b in packet {
        match b {
            END => out.extend([ESC, ESC_END]),
            ESC => out.extend([ESC, ESC_ESC]),
            _ => out.push(b),
        }
    }
    out.push(END);
    out
}

/// Finds the packets in what comes. What stands outside of them, such as the text the chip prints when it starts, is
/// left out; so is a packet with a wrong escape.
#[derive(Default)]
pub struct Decoder {
    packet: Vec<u8>,
    inside: bool,
    escaped: bool,
}

impl Decoder {
    /// The packet that ends with this byte.
    pub fn push(&mut self, b: u8) -> Option<Vec<u8>> {
        if b == END {
            self.escaped = false;
            // Two in a row: an end and a beginning. After noise this may be a beginning only, so it always is one too.
            let whole = std::mem::take(&mut self.packet);
            let good = std::mem::replace(&mut self.inside, true) && !whole.is_empty();
            return good.then_some(whole);
        }
        if !self.inside {
            return None;
        }
        let b = match (std::mem::take(&mut self.escaped), b) {
            (false, ESC) => {
                self.escaped = true;
                return None;
            }
            (true, ESC_END) => END,
            (true, ESC_ESC) => ESC,
            (false, b) => b,
            (true, _) => return self.give_up(),
        };
        if self.packet.len() == LONGEST {
            return self.give_up();
        }
        self.packet.push(b);
        None
    }

    fn give_up(&mut self) -> Option<Vec<u8>> {
        *self = Self::default();
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(d: &mut Decoder, bytes: &[u8]) -> Vec<Vec<u8>> {
        bytes.iter().filter_map(|b| d.push(*b)).collect()
    }

    #[test]
    fn as_in_the_rfc() {
        assert_eq!(encode(&[1, 0xC0, 2, 0xDB, 3]), [0xC0, 1, 0xDB, 0xDC, 2, 0xDB, 0xDD, 3, 0xC0]);
        let every: Vec<u8> = (0..=255).collect();
        assert_eq!(all(&mut Decoder::default(), &encode(&every)), [every]);
    }

    #[test]
    fn noise_is_left_out() {
        let mut d = Decoder::default();
        let mut line = b"ESP-ROM:esp32s3\r\nwaiting for download\r\n".to_vec();
        line.extend(encode(b"one"));
        line.extend([0xC0, b'x', 0xDB, b'?', b'y']); // a wrong escape
        line.extend(encode(b"two"));
        line.extend([7; 3000]);
        line.extend(encode(b"three"));
        assert_eq!(all(&mut d, &line), [&b"one"[..], b"two", b"three"]);
    }
}
