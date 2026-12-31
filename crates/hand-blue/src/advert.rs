//! What a device tells about itself to everybody around.

use crate::bond::{Address, Name, clean};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Advert {
    pub address: Address,
    /// It waits for a connection. If not, this only adds to what it said.
    pub open: bool,
    pub keyboard: bool,
    pub name: Name,
    /// In dBm.
    pub signal: i8,
}

/// The human interface devices, and among them the keyboards.
const HID_SERVICE: u16 = 0x1812;
const HID: u16 = 0x03c0;
const KEYBOARD: u16 = 0x03c1;

impl Advert {
    /// Reads the first report of an event and says where the next begins.
    pub fn read(event: &[u8]) -> Option<(Self, &[u8])> {
        let (head, rest) = event.split_first_chunk::<9>()?;
        let (data, rest) = rest.split_at_checked(usize::from(head[8]))?;
        let (signal, rest) = rest.split_first()?;
        let mut bytes = [0; 6];
        bytes.copy_from_slice(&head[2..8]);
        // Connectable to all, connectable for us, only to be scanned, neither,
        // or the answer to a scan.
        let open = head[0] <= 1;
        let mut out = Self {
            address: Address { bytes, random: head[1] & 1 != 0 },
            open,
            signal: *signal as i8,
            ..Self::default()
        };
        out.tell(data);
        Some((out, rest))
    }

    fn tell(&mut self, mut data: &[u8]) {
        let (mut service, mut looks) = (false, None);
        // Each piece says its length, without the byte that says it.
        while let Some((len, rest)) = data.split_first() {
            let Some((piece, rest)) = rest.split_at_checked(usize::from(*len)) else { break };
            data = rest;
            let Some((kind, piece)) = piece.split_first() else { continue };
            match kind {
                2 | 3 => service |= piece.as_chunks::<2>().0.contains(&HID_SERVICE.to_le_bytes()),
                8 | 9 => self.name = clean(piece),
                0x19 => looks = piece.try_into().ok().map(u16::from_le_bytes),
                _ => {}
            }
        }
        self.keyboard = match looks {
            Some(KEYBOARD) => true,
            Some(HID) | None => service,
            Some(_) => false,
        };
    }
}
