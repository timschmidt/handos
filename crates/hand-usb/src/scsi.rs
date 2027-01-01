//! What the commands of a computer mean for a drive: the part of SBC that
//! Linux, Windows, macOS and firmware menus use.

/// Why a command failed: key, code and qualifier of SPC-4.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sense {
    pub key: u8,
    pub asc: u8,
    pub ascq: u8,
}

const fn sense(key: u8, asc: u8, ascq: u8) -> Sense {
    Sense { key, asc, ascq }
}

impl Sense {
    pub const NONE: Self = sense(0, 0, 0);
    pub const INVALID_COMMAND: Self = sense(5, 0x20, 0);
    pub const OUT_OF_RANGE: Self = sense(5, 0x21, 0);
    pub const INVALID_FIELD: Self = sense(5, 0x24, 0);
    pub const NO_SUCH_UNIT: Self = sense(5, 0x25, 0);
    pub const REMOVAL_PREVENTED: Self = sense(5, 0x53, 2);
    pub const NO_MEDIUM: Self = sense(2, 0x3A, 0);
    pub const READ_ERROR: Self = sense(3, 0x11, 0);
    pub const WRITE_ERROR: Self = sense(3, 0x0C, 0);
    pub const PROTECTED: Self = sense(7, 0x27, 0);
}

/// What the drive is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Unit {
    /// Of 512 bytes.
    pub sectors: u32,
    pub read_only: bool,
    /// There is a card in it.
    pub present: bool,
    pub vendor: [u8; 8],
    pub product: [u8; 16],
    pub revision: [u8; 4],
}

impl Unit {
    /// The card of a device with HandOS.
    #[must_use]
    pub const fn new(sectors: u32, read_only: bool) -> Self {
        let (vendor, product, revision) = (*b"HandOS  ", *b"Memory card     ", *b"1   ");
        Self { sectors, read_only, present: true, vendor, product, revision }
    }
}

/// What is to be done for a command.
#[derive(Debug, Eq, PartialEq)]
pub enum Plan<'a> {
    /// Nothing more: it is done.
    Done,
    /// What was written has to be on the card.
    Sync,
    /// These bytes go to the computer.
    Send(&'a [u8]),
    /// All of them are on the card.
    Read {
        lba: u32,
        count: u32,
    },
    Write {
        lba: u32,
        count: u32,
    },
    /// It failed, and [`Scsi::sense`] has the reason.
    Fail,
}

/// The state between the commands.
#[derive(Debug)]
pub struct Scsi {
    sense: Sense,
    buf: [u8; 36],
    /// The computer has let go of the card, by a command.
    pub is_ejected: bool,
    /// It has asked that nobody takes the card out.
    is_kept: bool,
}

impl Default for Scsi {
    fn default() -> Self {
        Self::new()
    }
}

/// Of a command that is too short the missing bytes count as 0.
fn byte(cdb: &[u8], at: usize) -> u8 {
    cdb.get(at).copied().unwrap_or(0)
}

fn be16(cdb: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([byte(cdb, at), byte(cdb, at + 1)])
}

fn be32(cdb: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([byte(cdb, at), byte(cdb, at + 1), byte(cdb, at + 2), byte(cdb, at + 3)])
}

impl Scsi {
    #[must_use]
    pub const fn new() -> Self {
        Self { sense: Sense::NONE, buf: [0; 36], is_ejected: false, is_kept: false }
    }

    #[must_use]
    pub fn sense(&self) -> Sense {
        self.sense
    }

    /// Something went wrong after the command was understood.
    pub fn set_sense(&mut self, s: Sense) {
        self.sense = s;
    }

    fn fail(&mut self, s: Sense) -> Plan<'_> {
        self.sense = s;
        Plan::Fail
    }

    /// At most `room` bytes of `data`, for which the computer has room.
    fn send(&mut self, data: &[u8], room: usize) -> Plan<'_> {
        let n = data.len().min(room).min(self.buf.len());
        self.buf[..n].copy_from_slice(&data[..n]);
        Plan::Send(&self.buf[..n])
    }

    /// One command, from the block of the computer.
    pub fn command(&mut self, unit: &Unit, cdb: &[u8]) -> Plan<'_> {
        let op = byte(cdb, 0);
        // These are answered without a card too.
        match op {
            0x03 => return self.request_sense(cdb),
            0x12 => return self.inquiry(unit, cdb),
            // REPORT LUNS: there is one, number 0.
            0xA0 => return self.send(&[0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], be32(cdb, 6) as usize),
            _ => {}
        }
        if !unit.present || self.is_ejected {
            return self.fail(Sense::NO_MEDIUM);
        }
        let last = unit.sectors.saturating_sub(1).to_be_bytes();
        match op {
            // TEST UNIT READY
            0x00 => Plan::Done,
            // START STOP UNIT: only "eject" is for us. A computer that sleeps
            // stops its drives too, and wants them back.
            0x1B if byte(cdb, 4) & 3 != 2 => Plan::Sync,
            0x1B if self.is_kept => self.fail(Sense::REMOVAL_PREVENTED),
            0x1B => {
                self.is_ejected = true;
                Plan::Sync
            }
            // PREVENT ALLOW MEDIUM REMOVAL
            0x1E => {
                self.is_kept = byte(cdb, 4) & 1 != 0;
                Plan::Done
            }
            // READ CAPACITY
            0x25 => {
                let mut b = [0, 0, 0, 0, 0, 0, 2, 0];
                b[..4].copy_from_slice(&last);
                self.send(&b, b.len())
            }
            0x9E if byte(cdb, 1) & 0x1F == 0x10 => {
                let mut b = [0; 32];
                b[4..8].copy_from_slice(&last);
                b[10] = 2;
                self.send(&b, be32(cdb, 10) as usize)
            }
            // READ FORMAT CAPACITIES: one, and it is in use.
            0x23 => {
                let mut b = [0, 0, 0, 8, 0, 0, 0, 0, 2, 0, 2, 0];
                b[4..8].copy_from_slice(&unit.sectors.to_be_bytes());
                self.send(&b, be16(cdb, 7).into())
            }
            0x1A | 0x5A => self.mode_sense(unit, cdb),
            // VERIFY without a comparison. Nobody sends the other kind.
            0x2F if byte(cdb, 1) & 2 == 0 => Plan::Done,
            // SYNCHRONIZE CACHE
            0x35 | 0x91 => Plan::Sync,
            0x28 | 0x2A => self.sectors(unit, op == 0x2A, be32(cdb, 2).into(), be16(cdb, 7).into()),
            0xA8 | 0xAA => self.sectors(unit, op == 0xAA, be32(cdb, 2).into(), be32(cdb, 6)),
            0x88 | 0x8A => {
                let lba = u64::from(be32(cdb, 2)) << 32 | u64::from(be32(cdb, 6));
                self.sectors(unit, op == 0x8A, lba, be32(cdb, 10))
            }
            _ => self.fail(Sense::INVALID_COMMAND),
        }
    }

    fn sectors(&mut self, unit: &Unit, write: bool, lba: u64, count: u32) -> Plan<'_> {
        let end = lba.saturating_add(count.into());
        let Some(lba) = u32::try_from(lba).ok().filter(|_| end <= unit.sectors.into()) else {
            return self.fail(Sense::OUT_OF_RANGE);
        };
        match (write, count) {
            (true, _) if unit.read_only => self.fail(Sense::PROTECTED),
            (_, 0) => Plan::Done,
            (true, _) => Plan::Write { lba, count },
            (false, _) => Plan::Read { lba, count },
        }
    }

    fn request_sense(&mut self, cdb: &[u8]) -> Plan<'_> {
        let s = core::mem::replace(&mut self.sense, Sense::NONE);
        let mut b = [0; 18];
        (b[0], b[2], b[7], b[12], b[13]) = (0x70, s.key, 10, s.asc, s.ascq);
        self.send(&b, byte(cdb, 4).into())
    }

    fn inquiry(&mut self, unit: &Unit, cdb: &[u8]) -> Plan<'_> {
        let room = usize::from(be16(cdb, 3));
        match (byte(cdb, 1) & 1, byte(cdb, 2)) {
            (0, 0) => {
                // A disk that can be taken out, by SPC-4.
                let mut b = [0; 36];
                b[..5].copy_from_slice(&[0, 0x80, 6, 2, 31]);
                b[8..16].copy_from_slice(&unit.vendor);
                b[16..32].copy_from_slice(&unit.product);
                b[32..].copy_from_slice(&unit.revision);
                self.send(&b, room)
            }
            // Which pages there are: only this one. The serial number is in the descriptor.
            (1, 0) => self.send(&[0, 0, 0, 1, 0], room),
            _ => self.fail(Sense::INVALID_FIELD),
        }
    }

    /// The header says whether it may be written. Of the pages there is the one
    /// about caching: we keep nothing back, so a write that is answered is done.
    fn mode_sense(&mut self, unit: &Unit, cdb: &[u8]) -> Plan<'_> {
        let is_long = byte(cdb, 0) == 0x5A;
        let caching: &[u8] = match byte(cdb, 2) & 0x3F {
            0x08 | 0x3F => &[8, 18],
            0x00 | 0x1C => &[],
            _ => return self.fail(Sense::INVALID_FIELD),
        };
        let page = if caching.is_empty() { 0 } else { 20 };
        let protected = if unit.read_only { 0x80 } else { 0 };
        let mut b = [0; 28];
        let head = if is_long { 8 } else { 4 };
        let n = head + page;
        // The length does not count itself.
        if is_long {
            (b[1], b[3]) = (n as u8 - 2, protected);
        } else {
            (b[0], b[2]) = (n as u8 - 1, protected);
        }
        b[head..head + caching.len()].copy_from_slice(caching);
        let room = if is_long { be16(cdb, 7).into() } else { byte(cdb, 4).into() };
        self.send(&b[..n], room)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    const UNIT: Unit = Unit::new(1000, false);

    fn sent(s: &mut Scsi, unit: &Unit, cdb: &[u8]) -> Vec<u8> {
        match s.command(unit, cdb) {
            Plan::Send(d) => d.to_vec(),
            p => panic!("{p:?}"),
        }
    }

    fn fails(s: &mut Scsi, unit: &Unit, cdb: &[u8]) -> Sense {
        assert_eq!(s.command(unit, cdb), Plan::Fail, "{cdb:x?}");
        s.sense()
    }

    #[test]
    fn says_what_it_is_and_how_large() {
        let mut s = Scsi::new();
        let all = sent(&mut s, &UNIT, &[0x12, 0, 0, 0, 36, 0]);
        assert_eq!((all.len(), all[1], &all[8..16]), (36, 0x80, &b"HandOS  "[..]));
        assert_eq!(sent(&mut s, &UNIT, &[0x12, 0, 0, 0, 5, 0]).len(), 5, "no more than wanted");
        assert_eq!(sent(&mut s, &UNIT, &[0x12, 1, 0, 0, 255, 0]), [0, 0, 0, 1, 0]);
        assert_eq!(fails(&mut s, &UNIT, &[0x12, 1, 0x83, 0, 255, 0]), Sense::INVALID_FIELD);
        assert_eq!(sent(&mut s, &UNIT, &[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0]), [0, 0, 3, 0xE7, 0, 0, 2, 0]);
        let long = sent(&mut s, &UNIT, &[0x9E, 0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 32, 0, 0]);
        assert_eq!((long.len(), &long[..12]), (32, &[0, 0, 0, 0, 0, 0, 3, 0xE7, 0, 0, 2, 0][..]));
        let formats = sent(&mut s, &UNIT, &[0x23, 0, 0, 0, 0, 0, 0, 0, 252, 0]);
        assert_eq!(formats, [0, 0, 0, 8, 0, 0, 3, 0xE8, 2, 0, 2, 0]);
        assert_eq!(sent(&mut s, &UNIT, &[0xA0, 0, 0, 0, 0, 0, 0, 0, 0, 16, 0, 0]).len(), 16);
    }

    #[test]
    fn nothing_outside_the_card() {
        let mut s = Scsi::new();
        assert_eq!(s.command(&UNIT, &[0x28, 0, 0, 0, 0, 10, 0, 0, 8, 0]), Plan::Read { lba: 10, count: 8 });
        assert_eq!(s.command(&UNIT, &[0x2A, 0, 0, 0, 3, 0xE0, 0, 0, 8, 0]), Plan::Write { lba: 992, count: 8 });
        assert_eq!(s.command(&UNIT, &[0x28, 0, 0, 0, 3, 0xE8, 0, 0, 0, 0]), Plan::Done);
        for op in [0x28, 0x2A] {
            assert_eq!(fails(&mut s, &UNIT, &[op, 0, 0, 0, 3, 0xE1, 0, 0, 8, 0]), Sense::OUT_OF_RANGE);
        }
        // The same places in the two longer forms.
        assert_eq!(s.command(&UNIT, &[0xA8, 0, 0, 0, 0, 10, 0, 0, 0, 8, 0, 0]), Plan::Read { lba: 10, count: 8 });
        let mut long = [0u8; 16];
        (long[0], long[9], long[13]) = (0x8A, 10, 8);
        assert_eq!(s.command(&UNIT, &long), Plan::Write { lba: 10, count: 8 });
        for far in [2, 5] {
            let mut c = long;
            c[far] = 0xFF;
            assert_eq!(fails(&mut s, &UNIT, &c), Sense::OUT_OF_RANGE);
        }
        let all = [[0x88].as_slice(), &[0xFF; 15]].concat();
        assert_eq!(fails(&mut s, &UNIT, &all), Sense::OUT_OF_RANGE);
    }

    #[test]
    fn a_locked_card_is_not_written() {
        let mut s = Scsi::new();
        let unit = Unit::new(1000, true);
        for c in [&[0x2A, 0, 0, 0, 0, 0, 0, 0, 1, 0][..], &[0xAA, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0]] {
            assert_eq!(fails(&mut s, &unit, c), Sense::PROTECTED);
        }
        // And the computer is told before it tries.
        for (unit, flag) in [(&unit, 0x80), (&UNIT, 0)] {
            let short = sent(&mut s, unit, &[0x1A, 0, 0x3F, 0, 192, 0]);
            assert_eq!((short.len(), short[0], short[2], short[4]), (24, 23, flag, 8));
            let long = sent(&mut s, unit, &[0x5A, 0, 0x3F, 0, 0, 0, 0, 0, 192, 0]);
            assert_eq!((long.len(), long[1], long[3], long[8]), (28, 26, flag, 8));
        }
    }

    #[test]
    fn the_reason_is_told_once() {
        let mut s = Scsi::new();
        assert_eq!(fails(&mut s, &UNIT, &[0xEE, 0, 0, 0, 0, 0]), Sense::INVALID_COMMAND);
        let told = sent(&mut s, &UNIT, &[3, 0, 0, 0, 18, 0]);
        assert_eq!((told.len(), told[2], told[12]), (18, 5, 0x20));
        assert_eq!(sent(&mut s, &UNIT, &[3, 0, 0, 0, 18, 0])[2], 0);
        let gone = Unit { present: false, ..UNIT };
        for c in [[0u8; 10], [0x28, 0, 0, 0, 0, 0, 0, 0, 1, 0], [0x2A, 0, 0, 0, 0, 0, 0, 0, 1, 0]] {
            assert_eq!(fails(&mut s, &gone, &c), Sense::NO_MEDIUM);
        }
        assert_eq!(sent(&mut s, &gone, &[0x12, 0, 0, 0, 36, 0]).len(), 36);
    }

    #[test]
    fn after_ejecting_there_is_no_card() {
        let mut s = Scsi::new();
        // A computer that goes to sleep.
        assert_eq!(s.command(&UNIT, &[0x1B, 0, 0, 0, 0, 0]), Plan::Sync);
        assert!(!s.is_ejected);
        // It has files open on it.
        assert_eq!(s.command(&UNIT, &[0x1E, 0, 0, 0, 1, 0]), Plan::Done);
        assert_eq!(fails(&mut s, &UNIT, &[0x1B, 0, 0, 0, 2, 0]), Sense::REMOVAL_PREVENTED);
        assert_eq!(s.command(&UNIT, &[0x1E, 0, 0, 0, 0, 0]), Plan::Done);
        assert_eq!(s.command(&UNIT, &[0x1B, 0, 0, 0, 2, 0]), Plan::Sync);
        assert!(s.is_ejected);
        assert_eq!(fails(&mut s, &UNIT, &[0; 6]), Sense::NO_MEDIUM);
        assert_eq!(fails(&mut s, &UNIT, &[0x2A, 0, 0, 0, 0, 0, 0, 0, 1, 0]), Sense::NO_MEDIUM);
    }

    /// Those of the player's maker, which Orpheus answers.
    #[test]
    fn no_command_of_a_maker_does_anything() {
        let mut s = Scsi::new();
        for op in 0xC0..=0xFF {
            assert_eq!(fails(&mut s, &UNIT, &[op, 0x21, 0, 0, 0, 0, 0, 2, 0, 0]), Sense::INVALID_COMMAND);
        }
    }
}
