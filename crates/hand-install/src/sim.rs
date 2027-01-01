//! **An ESP32-S3 that is none:** its USB unit, the loader in its ROM and its flash, for tests. Written from the same
//! documents as [`crate::rom`], but without a line of it: what one of them got wrong, the other one should notice.
//!
//! It panics when it is asked for something that this crate must never do, such as writing to an unknown register.
use std::collections::VecDeque;

use md5::{Digest, Md5};
use sha2::Sha256;

use crate::io::{Answer, Ask};

const FLASH: usize = 16 << 20;
const SECTOR: usize = 4096;

/// What goes wrong.
#[derive(Clone, Debug, Default)]
pub struct Faults {
    /// The cable is pulled after so many changes of the flash (sectors erased, packets written), in the middle of the
    /// next one.
    pub cut_after_changes: Option<u64>,
    /// The cable is pulled after so many bytes from the computer.
    pub cut_after_bytes: Option<u64>,
    /// One byte in so many is lost or changed on its way to the computer.
    pub noise: Option<u32>,
    /// One byte in so many is lost on its way to the chip. None is changed: the loader's commands have no checksum of
    /// their own but for the data of the flash, so this rests on that of USB, which sends a damaged packet again.
    pub loss_out: Option<u32>,
    /// Every so many commands, the answer says that it failed.
    pub refuse_every: Option<u32>,
    /// Never keeps what is written to this sector.
    pub worn: Option<usize>,
    /// With this change, something elsewhere is lost that was good before.
    pub spoils: Option<(u64, usize)>,
    /// Says that all went well and does nothing.
    pub lies: bool,
    /// Never answers.
    pub is_dumb: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Loader,
    Firmware,
}

pub struct Sim {
    pub flash: Vec<u8>,
    pub faults: Faults,
    /// The number of the kind of chip.
    pub chip: u32,
    /// The third byte of what the flash says about itself: 0x18 are 16 MB.
    pub flash_id: u8,
    pub security: [u8; 5],
    pub mac: [u8; 6],
    /// What this device answers in its firmware: nothing, if that has closed the port.
    pub firmware_has_port: bool,
    /// Milliseconds. An estimate, not measured on a device: see [`Sim::spend`].
    pub now: f64,
    pub changes: u64,
    pub bytes: u64,
    pub commands: u64,
    /// Beginnings of all places that were changed, in their order.
    pub log: Vec<usize>,
    plugged: bool,
    mode: Mode,
    boot_key: bool,
    /// The two lines as they stand, and the flag that they set.
    lines: (bool, bool),
    download: bool,
    /// Millisecond of the restart by a watchdog, if one runs.
    dog: Option<f64>,
    dog_is_open: bool,
    super_dog_is_open: bool,
    attached: bool,
    writing: Option<Writing>,
    registers: std::collections::BTreeMap<u32, u32>,
    input: Vec<u8>,
    inside: bool,
    output: VecDeque<u8>,
    dice: u32,
}

struct Writing {
    at: usize,
    packets: u32,
    next: u32,
}

fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

impl Sim {
    #[must_use]
    pub fn new(flash: Vec<u8>) -> Self {
        assert_eq!(flash.len(), FLASH);
        Self {
            flash,
            faults: Faults::default(),
            chip: 9,
            flash_id: 0x18,
            security: [0; 5],
            mac: [2, 0, 0, 0xAA, 0xBB, 0xCC],
            firmware_has_port: true,
            now: 0.0,
            changes: 0,
            bytes: 0,
            commands: 0,
            log: Vec::new(),
            plugged: true,
            mode: Mode::Firmware,
            boot_key: false,
            lines: (false, false),
            download: false,
            dog: None,
            dog_is_open: false,
            super_dog_is_open: false,
            attached: false,
            writing: None,
            registers: std::collections::BTreeMap::new(),
            input: Vec::new(),
            inside: false,
            output: VecDeque::new(),
            dice: 0x1234_5678,
        }
    }

    /// The cable comes back. The battery kept the chip going, in whatever mode it was.
    pub fn plug_in(&mut self) {
        self.faults.cut_after_bytes = None;
        self.faults.cut_after_changes = None;
        self.plugged = true;
        self.input.clear();
        self.inside = false;
        self.output.clear();
    }

    /// Somebody holds the key BOOT while the chip is reset.
    pub fn reset_with_boot_key(&mut self) {
        self.boot_key = true;
        self.reset();
    }

    #[must_use]
    pub fn is_in_loader(&self) -> bool {
        self.mode == Mode::Loader
    }

    pub fn answer(&mut self, ask: &Ask) -> Answer {
        if let Ask::Sleep { ms } = ask {
            self.now += f64::from(*ms);
        }
        self.dogs();
        if !self.plugged || self.mode == Mode::Firmware && !self.firmware_has_port {
            return Answer::Lost;
        }
        match ask {
            Ask::Sleep { .. } => Answer::Done,
            Ask::Lines { dtr, rts } => {
                self.set_lines(*dtr, *rts);
                Answer::Done
            }
            Ask::Write(data) => {
                for b in data {
                    if self.faults.cut_after_bytes.is_some_and(|n| self.bytes >= n) {
                        self.plugged = false;
                    }
                    if !self.plugged {
                        return Answer::Lost;
                    }
                    self.bytes += 1;
                    if self.faults.loss_out.is_none_or(|n| !self.roll().is_multiple_of(n)) {
                        self.take(*b);
                    }
                }
                Answer::Done
            }
            Ask::Read { ms } => {
                if self.output.is_empty() {
                    self.now += f64::from(*ms);
                    return Answer::Bytes(Vec::new());
                }
                // A port gives what it has, cut anywhere.
                let n = (1 + self.roll() as usize % 90).min(self.output.len());
                Answer::Bytes(self.output.drain(..n).collect())
            }
        }
    }

    fn roll(&mut self) -> u32 {
        self.dice ^= self.dice << 13;
        self.dice ^= self.dice >> 17;
        self.dice ^= self.dice << 5;
        self.dice
    }

    fn noisy(&mut self, b: u8, one_in: Option<u32>) -> Option<u8> {
        let Some(n) = one_in else { return Some(b) };
        match self.roll() % (2 * n) {
            0 => None,
            1 => Some(b ^ 1 << (self.roll() % 8)),
            _ => Some(b),
        }
    }

    /// Technical Reference Manual, "USB Serial/JTAG Controller", the table of the two lines: both low clear the flag for
    /// the loader, DTR alone sets it, RTS alone resets the chip.
    fn set_lines(&mut self, dtr: bool, rts: bool) {
        if self.lines == (dtr, rts) {
            return;
        }
        self.lines = (dtr, rts);
        match (dtr, rts) {
            (false, false) => self.download = false,
            (true, false) => self.download = true,
            (false, true) => self.reset(),
            (true, true) => {}
        }
    }

    fn reset(&mut self) {
        self.attached = false;
        self.writing = None;
        self.input.clear();
        self.inside = false;
        self.output.clear();
        self.registers.clear();
        (self.dog_is_open, self.super_dog_is_open) = (false, false);
        if self.download || self.boot_key {
            self.mode = Mode::Loader;
            // One that was left on, and ends a long copy if nobody stops it.
            self.dog = Some(self.now + 9_000.0);
            self.output.extend(b"ESP-ROM:esp32s3\r\nwaiting for download\r\n");
        } else {
            self.mode = Mode::Firmware;
            self.dog = None;
        }
    }

    fn dogs(&mut self) {
        if self.dog.is_some_and(|t| self.now >= t) {
            // This one resets everything, also what the chip remembers of its keys.
            (self.boot_key, self.download) = (false, false);
            self.reset();
        }
    }

    /// A round trip is taken for 3 ms, which is a guess for a page in a browser; what the flash takes is usual for its
    /// kind (0.15 s to erase 64 KB, 0.4 ms for 256 bytes), and the chip's sum is taken for 8 MB in a second.
    fn spend(&mut self, ms: f64) {
        self.now += ms;
    }

    fn take(&mut self, b: u8) {
        if b != 0xC0 {
            if self.inside {
                self.input.push(b);
            }
            return;
        }
        let raw = std::mem::take(&mut self.input);
        self.inside = true;
        if raw.is_empty() || self.mode == Mode::Firmware || self.faults.is_dumb {
            return;
        }
        let mut packet = Vec::new();
        let mut it = raw.into_iter();
        while let Some(b) = it.next() {
            packet.push(match b {
                0xDB => match it.next() {
                    Some(0xDC) => 0xC0,
                    Some(0xDD) => 0xDB,
                    _ => return,
                },
                b => b,
            });
        }
        if packet.len() < 8
            || packet[0] != 0
            || usize::from(u16::from_le_bytes([packet[2], packet[3]])) + 8 != packet.len()
        {
            return;
        }
        self.commands += 1;
        self.spend(3.0);
        let (op, sum) = (packet[1], word(&packet, 4));
        let done = self.command(op, sum, &packet[8..]);
        if !self.plugged {
            return;
        }
        let refused = self.faults.refuse_every.is_some_and(|n| self.commands.is_multiple_of(n.into()));
        let (value, data, status) = match done {
            Ok((v, d)) if !refused => (v, d, [0, 0, 0, 0]),
            _ => (0, Vec::new(), [1, 5, 0, 0]),
        };
        let times = if op == 8 { 8 } else { 1 };
        for _ in 0..times {
            let mut p = vec![1, op];
            p.extend(((data.len() + 4) as u16).to_le_bytes());
            p.extend(value.to_le_bytes());
            p.extend(&data);
            p.extend(status);
            self.send(0xC0);
            for b in p {
                match b {
                    0xC0 => [0xDB, 0xDC].map(|b| self.send(b)).len(),
                    0xDB => [0xDB, 0xDD].map(|b| self.send(b)).len(),
                    b => [b].map(|b| self.send(b)).len(),
                };
            }
            self.send(0xC0);
        }
    }

    fn send(&mut self, b: u8) {
        if let Some(b) = self.noisy(b, self.faults.noise) {
            self.output.push_back(b);
        }
    }

    fn command(&mut self, op: u8, sum: u32, d: &[u8]) -> Result<(u32, Vec<u8>), ()> {
        let none = Ok((0, Vec::new()));
        let words = |n: usize| if d.len() == n * 4 { Ok(()) } else { Err(()) };
        match op {
            0x08 => {
                if d.len() != 36 || d[..4] != [7, 7, 0x12, 0x20] || d[4..].iter().any(|b| *b != 0x55) {
                    return Err(());
                }
                none
            }
            0x14 => {
                let mut info = self.security.to_vec();
                info.resize(12, 0);
                info.extend(self.chip.to_le_bytes());
                info.extend([0; 4]);
                Ok((0, info))
            }
            0x0A => {
                words(1)?;
                Ok((self.read_register(word(d, 0)), Vec::new()))
            }
            0x09 => {
                words(4)?;
                assert_eq!((word(d, 8), word(d, 12)), (u32::MAX, 0));
                self.write_register(word(d, 0), word(d, 4));
                none
            }
            0x0D => {
                words(2)?;
                self.attached = true;
                none
            }
            0x0B => {
                words(6)?;
                none
            }
            0x0E => {
                words(2)?;
                let (at, len) = (word(d, 0) as usize, word(d, 4) as usize);
                if !self.attached || len > 64 || at + len > FLASH {
                    return Err(());
                }
                Ok((0, self.flash[at..at + len].to_vec()))
            }
            0x13 => {
                words(4)?;
                let (at, len) = (word(d, 0) as usize, word(d, 4) as usize);
                if !self.attached || at + len > FLASH {
                    return Err(());
                }
                self.spend(len as f64 / 8192.0);
                let sum = Md5::digest(&self.flash[at..at + len]);
                Ok((0, sum.iter().flat_map(|b| format!("{b:02x}").into_bytes()).collect()))
            }
            0x02 => {
                words(5)?;
                let (len, packets, size, at) = (word(d, 0), word(d, 4), word(d, 8), word(d, 12) as usize);
                assert_eq!(word(d, 16), 0, "nothing is ever written encrypted");
                assert!(at.is_multiple_of(SECTOR) && size == 1024 && len.div_ceil(size) == packets);
                assert!((len as usize) < FLASH / 2, "the whole chip is never erased at once");
                if !self.attached || at + len as usize > FLASH {
                    return Err(());
                }
                for s in (at..at + len as usize).step_by(SECTOR) {
                    self.change(s, None);
                    if !self.plugged {
                        return none;
                    }
                }
                self.spend(f64::from(len) / 65_536.0 * 150.0);
                self.writing = Some(Writing { at, packets, next: 0 });
                none
            }
            0x03 => {
                let w = self.writing.as_mut().ok_or(())?;
                if d.len() != 16 + 1024 || word(d, 0) != 1024 || word(d, 4) != w.next || w.next >= w.packets {
                    return Err(());
                }
                if d[16..].iter().fold(0xEF, |s, b| s ^ b) != sum as u8 {
                    return Err(());
                }
                let at = w.at + w.next as usize * 1024;
                w.next += 1;
                self.change(at, Some(&d[16..]));
                self.spend(1.6);
                none
            }
            _ => Err(()),
        }
    }

    /// Erases a sector, or writes a packet: bits only go from 1 to 0.
    fn change(&mut self, at: usize, data: Option<&[u8]>) {
        let is_cut = self.faults.cut_after_changes.is_some_and(|n| self.changes >= n);
        self.changes += 1;
        self.log.push(at);
        if self.faults.lies {
            return;
        }
        match data {
            None => {
                // An erase that was cut leaves anything.
                let n = if is_cut { SECTOR / 3 } else { SECTOR };
                self.flash[at..at + n].fill(0xFF);
            }
            Some(d) => {
                let n = if is_cut { d.len() / 3 } else { d.len() };
                self.flash[at..at + n].iter_mut().zip(d).for_each(|(f, d)| *f &= d);
            }
        }
        if let Some((n, at)) = self.faults.spoils
            && self.changes == n
        {
            self.flash[at] ^= 0x10;
        }
        if self.faults.worn.is_some_and(|w| at / SECTOR == w / SECTOR) {
            self.flash[self.faults.worn.unwrap()] = 0;
        }
        if is_cut {
            self.plugged = false;
        }
    }

    fn read_register(&mut self, at: u32) -> u32 {
        match at {
            0x6000_7044 => u32::from_be_bytes(self.mac[2..].try_into().unwrap()),
            0x6000_7048 => u32::from_be_bytes([0x55, 0x66, self.mac[0], self.mac[1]]),
            _ => self.registers.get(&at).copied().unwrap_or(0),
        }
    }

    fn write_register(&mut self, at: u32, value: u32) {
        const RTC: u32 = 0x6000_8000;
        const SPI1: u32 = 0x6000_2000;
        match at {
            // Its lock, that of the other one, and these behind them.
            a if a == RTC + 0xB0 => self.dog_is_open = value == 0x50D8_3AA1,
            a if a == RTC + 0xB8 => self.super_dog_is_open = value == 0x8F1D_312A,
            a if a == RTC + 0x98 && self.dog_is_open => {
                let ticks = self.registers.get(&(RTC + 0x9C)).copied().unwrap_or(0);
                // 136 kHz.
                self.dog = (value >> 31 == 1).then(|| self.now + f64::from(ticks) / 136.0);
            }
            a if a == RTC + 0x9C && self.dog_is_open => {}
            a if a == RTC + 0xB4 && self.super_dog_is_open => {}
            a if a == RTC + 0x12C => {
                if value & 1 == 0 {
                    self.download = false;
                }
            }
            a if a == SPI1 => {
                let (user, user2) = (self.read_register(SPI1 + 0x18), self.read_register(SPI1 + 0x20));
                if value == 1 << 18 && user == 1 << 31 | 1 << 28 && user2 == 7 << 28 | 0x9F && self.attached {
                    self.registers.insert(SPI1 + 0x58, u32::from_le_bytes([0xEF, 0x40, self.flash_id, 0]));
                }
                // Done at once.
                return;
            }
            a if [0x18, 0x20, 0x28, 0x58].map(|o| SPI1 + o).contains(&a) => {}
            _ => panic!("register {at:#x} is written, or its lock is closed"),
        }
        self.registers.insert(at, value);
    }
}

/// What Espressif's boot loader makes of a flash, by itself: where the firmware begins that it starts, if one does. As
/// `starts` in tools/relayout.py, which was compared with the device.
#[must_use]
pub fn starts(flash: &[u8]) -> Option<usize> {
    whole(&flash[..0x8000])?;
    let (mut data, mut slots, mut others) = (None, [None; 2], Vec::new());
    for e in flash[0x8000..0x8C00].chunks(32) {
        let (at, len) = (word(e, 4) as usize, word(e, 8) as usize);
        match e[..4] {
            [0xEB, 0xEB, _, _] => {
                let n = e.as_ptr() as usize - flash[0x8000..].as_ptr() as usize;
                (Md5::digest(&flash[0x8000..0x8000 + n])[..] == e[16..]).then_some(())?;
                break;
            }
            [0xAA, 0x50, 1, 0] => data = Some(at),
            [0xAA, 0x50, 0, n @ (0x10 | 0x11)] => slots[usize::from(n - 0x10)] = Some((at, len)),
            [0xAA, 0x50, 0, _] => others.push((at, len)),
            [0xAA, 0x50, _, _] => {}
            _ => break,
        }
    }
    let mut best = None;
    for i in 0..data.map_or(0, |_| 2) {
        let r = &flash[data? + i * SECTOR..][..32];
        let (n, state) = (word(r, 0), word(r, 24));
        if n != u32::MAX && word(r, 28) == crc(n) && state != 3 && state != 4 {
            best = best.max(Some(n));
        }
    }
    let first = best.map(|n| (n as usize - 1) % 2);
    let order = match first {
        Some(s) => vec![slots[s], slots[1 - s], others.first().copied()],
        None => vec![others.first().copied(), slots[0], slots[1]],
    };
    order.into_iter().flatten().find(|(at, len)| whole(&flash[*at..at + len]).is_some()).map(|(at, _)| at)
}

fn crc(n: u32) -> u32 {
    let mut c = n;
    for _ in 0..32 {
        c = c >> 1 ^ if c & 1 == 1 { 0xEDB8_8320 } else { 0 };
    }
    !c
}

/// The length of the image that begins here, if it is whole.
fn whole(b: &[u8]) -> Option<usize> {
    if b[0] != 0xE9 {
        return None;
    }
    let (mut at, mut sum) = (24, 0xEFu8);
    for _ in 0..b[1] {
        let len = u32::from_le_bytes(b.get(at + 4..at + 8)?.try_into().ok()?) as usize;
        // Erased flash names a length that has no room beside anything else in 32 bits.
        let end = at.checked_add(8)?.checked_add(len)?;
        for x in b.get(at + 8..end)? {
            sum ^= x;
        }
        at = end;
    }
    let end = at / 16 * 16 + 16;
    (*b.get(end - 1)? == sum && Sha256::digest(&b[..end])[..] == *b.get(end..end + 32)?).then_some(end + 32)
}

/// An image for the ESP32-S3 with this description and these constants, of some `len` bytes. It runs nowhere.
#[must_use]
pub fn image(name: &str, version: &str, constants: &[&[u8]], len: usize) -> Vec<u8> {
    let mut segment = vec![0; 256];
    segment[..4].copy_from_slice(&0xABCD_5432u32.to_le_bytes());
    segment[16..16 + version.len()].copy_from_slice(version.as_bytes());
    segment[48..48 + name.len()].copy_from_slice(name.as_bytes());
    segment[96..107].copy_from_slice(b"Dec 31 2026");
    let mut dice = len as u32 | 1;
    while segment.len() < len {
        dice ^= dice << 13;
        dice ^= dice >> 17;
        dice ^= dice << 5;
        segment.extend(dice.to_le_bytes());
    }
    segment.resize(segment.len().next_multiple_of(4), 0);
    // Where the linker put the number of the build so far, or as far behind as there is room.
    let mut at = 0x8C4.min(segment.len() / 2);
    for c in constants {
        segment[at..at + c.len()].copy_from_slice(c);
        at += c.len().next_multiple_of(16);
    }
    let mut b = vec![0xE9, 1, 2, 0x4F, 0, 0, 0, 0, 0xEE, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
    b.extend(0x3C00_0020u32.to_le_bytes());
    b.extend((segment.len() as u32).to_le_bytes());
    b.extend(&segment);
    let sum = segment.iter().fold(0xEF, |s, b| s ^ b);
    b.resize(b.len() / 16 * 16 + 15, 0);
    b.push(sum);
    let hash = Sha256::digest(&b);
    b.extend(hash);
    b
}
