//! The loader in the ROM of the ESP32-S3, and how to reach it over its USB unit.
//!
//! Sources: Espressif's "Serial Protocol" (docs.espressif.com, esptool, ESP32-S3), its Apache-2.0 library
//! `esp-serial-flasher` for the numbers which that page leaves out (reading flash, the registers), and the chip's
//! Technical Reference Manual, chapter "USB Serial/JTAG Controller", for the two lines. Nothing here is from esptool
//! itself, whose licence is another.
use std::collections::VecDeque;

use crate::io::Io;
use crate::slip::{self, Decoder};
use crate::stop::Stop;

mod op {
    pub const FLASH_BEGIN: u8 = 0x02;
    pub const FLASH_DATA: u8 = 0x03;
    pub const SYNC: u8 = 0x08;
    pub const WRITE_REG: u8 = 0x09;
    pub const READ_REG: u8 = 0x0A;
    pub const SPI_SET_PARAMS: u8 = 0x0B;
    pub const SPI_ATTACH: u8 = 0x0D;
    pub const READ_FLASH: u8 = 0x0E;
    pub const SPI_FLASH_MD5: u8 = 0x13;
    pub const GET_SECURITY_INFO: u8 = 0x14;
}

/// The registers that are used, and all that may be written. None of them belongs to the fuses.
pub mod reg {
    const SPI1: u32 = 0x6000_2000;
    pub const SPI_CMD: u32 = SPI1;
    pub const SPI_USER: u32 = SPI1 + 0x18;
    pub const SPI_USER2: u32 = SPI1 + 0x20;
    pub const SPI_MISO_LEN: u32 = SPI1 + 0x28;
    pub const SPI_W0: u32 = SPI1 + 0x58;
    const RTC: u32 = 0x6000_8000;
    pub const WDT_CONFIG0: u32 = RTC + 0x98;
    pub const WDT_CONFIG1: u32 = RTC + 0x9C;
    pub const WDT_LOCK: u32 = RTC + 0xB0;
    pub const SWD_CONFIG: u32 = RTC + 0xB4;
    pub const SWD_LOCK: u32 = RTC + 0xB8;
    pub const OPTION1: u32 = RTC + 0x12C;
    /// The chip's own address in its fuses: only read.
    pub const MAC_LOW: u32 = 0x6000_7044;
    pub const MAC_HIGH: u32 = 0x6000_7048;

    pub const WRITTEN: [u32; 11] = [
        SPI_CMD,
        SPI_USER,
        SPI_USER2,
        SPI_MISO_LEN,
        SPI_W0,
        WDT_CONFIG0,
        WDT_CONFIG1,
        WDT_LOCK,
        SWD_CONFIG,
        SWD_LOCK,
        OPTION1,
    ];
    pub const WDT_KEY: u32 = 0x50D8_3AA1;
    pub const SWD_KEY: u32 = 0x8F1D_312A;
}

/// The loader takes flash in pieces of this size.
pub const PACKET: usize = 1024;
/// And gives it in pieces of this one.
pub const CHUNK: usize = 64;
/// The number of the ESP32-S3.
const CHIP: u32 = 9;

/// How long an answer may take, in ms.
const SOON: u32 = 3_000;
/// 64 KB are erased within 2 s by any usual flash chip, in sectors within 7.
const ERASE: u32 = 20_000;
/// So often is a question asked that changes nothing.
const TRIES: u32 = 3;

/// The address of the chip. It says for ever which device this is, so it never leaves the module as it is, and nobody
/// can print it by mistake.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Mac(pub(crate) [u8; 6]);

impl std::fmt::Debug for Mac {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Mac(not shown)")
    }
}

pub struct Rom {
    io: Io,
    decoder: Decoder,
    came: VecDeque<Vec<u8>>,
}

fn words<const N: usize>(w: [u32; N]) -> Vec<u8> {
    w.iter().flat_map(|w| w.to_le_bytes()).collect()
}

fn word(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
}

impl Rom {
    #[must_use]
    pub fn new(io: Io) -> Self {
        Self { io, decoder: Decoder::default(), came: VecDeque::new() }
    }

    #[must_use]
    pub fn io(&self) -> &Io {
        &self.io
    }

    /// Restarts the chip into its loader. The USB unit keeps a flag that `DTR` alone sets and both lines low clear;
    /// `RTS` alone restarts. In between both are high, which does nothing: a system that sets one line after the other
    /// then never passes through "clear" on its way.
    pub async fn enter(&mut self) -> Result<(), Stop> {
        let io = self.io.clone();
        io.lines(false, false).await?;
        io.sleep(100).await?;
        io.lines(true, false).await?;
        io.sleep(100).await?;
        io.lines(true, true).await?;
        io.lines(false, true).await?;
        io.sleep(100).await?;
        io.lines(false, false).await?;
        io.sleep(300).await?;
        self.decoder = Decoder::default();
        self.came.clear();
        Ok(())
    }

    /// Restarts the chip from its flash, if it came into the loader by [`Rom::enter`].
    pub async fn restart(&mut self) -> Result<(), Stop> {
        self.io.lines(false, false).await?;
        self.io.sleep(100).await?;
        self.io.lines(false, true).await?;
        self.io.sleep(100).await?;
        self.io.lines(false, false).await
    }

    /// The same if somebody held the key BOOT. The chip remembers that key over a usual restart, so its watchdog has to
    /// do it, which restarts everything. The connection ends with it.
    pub async fn restart_by_watchdog(&mut self) -> Result<(), Stop> {
        self.set(reg::OPTION1, 0).await?;
        self.set(reg::WDT_LOCK, reg::WDT_KEY).await?;
        // Some 0.15 s of the slow clock, enough for the answers that follow.
        self.set(reg::WDT_CONFIG1, 20_000).await?;
        // On; the first step resets the whole chip with the RTC; the usual lengths.
        self.set(reg::WDT_CONFIG0, 1 << 31 | 4 << 28 | 1 << 16 | 1 << 13 | 1 << 8 | 0x14).await?;
        // The chip may be gone before it answers. No second try: that would be to the running firmware.
        let lock = words([reg::WDT_LOCK, 0, u32::MAX, 0]);
        let _ = self.command(op::WRITE_REG, 0, &lock, 0, 200).await;
        Ok(())
    }

    /// Says hello until the loader answers.
    pub async fn sync(&mut self) -> Result<(), Stop> {
        let hello = [&[0x07, 0x07, 0x12, 0x20][..], &[0x55; 32]].concat();
        for _ in 0..10 {
            match self.command(op::SYNC, 0, &hello, 0, 200).await {
                Ok(Some(_)) => {
                    // It answers several times.
                    self.quiet().await?;
                    return Ok(());
                }
                Err(Stop::Lost) => return Err(Stop::Lost),
                // A strange answer is as good as none here.
                Ok(None) | Err(_) => {}
            }
        }
        Err(Stop::Silent)
    }

    /// Whether it is the right chip, and an open one.
    pub async fn check_chip(&mut self) -> Result<(), Stop> {
        // The older ones do not know this command, and one of them leaves the number out.
        let info = match self.again(op::GET_SECURITY_INFO, &[], 20, SOON).await {
            Ok((_, info)) => info,
            Err(Stop::Refused | Stop::Garbled) => return Err(Stop::NotS3),
            Err(e) => return Err(e),
        };
        if word(&info, 12) != CHIP {
            return Err(Stop::NotS3);
        }
        const SECURE_BOOT: u32 = 1;
        const SECURE_DOWNLOAD: u32 = 1 << 2;
        // The flash is encrypted if the number of set bits is odd.
        let encrypted = info[4].count_ones() % 2 == 1;
        if word(&info, 0) & (SECURE_BOOT | SECURE_DOWNLOAD) != 0 || encrypted {
            return Err(Stop::Protected);
        }
        Ok(())
    }

    /// The chip's watchdogs run on after a restart over USB, and would end a long copy.
    pub async fn calm_watchdogs(&mut self) -> Result<(), Stop> {
        self.set(reg::WDT_LOCK, reg::WDT_KEY).await?;
        self.set(reg::WDT_CONFIG0, 0).await?;
        self.set(reg::WDT_LOCK, 0).await?;
        self.set(reg::SWD_LOCK, reg::SWD_KEY).await?;
        let config = self.get(reg::SWD_CONFIG).await?;
        self.set(reg::SWD_CONFIG, config | 1 << 31).await?;
        self.set(reg::SWD_LOCK, 0).await
    }

    pub async fn mac(&mut self) -> Result<Mac, Stop> {
        let (low, high) = (self.get(reg::MAC_LOW).await?.to_be_bytes(), self.get(reg::MAC_HIGH).await?.to_be_bytes());
        Ok(Mac([high[2], high[3], low[0], low[1], low[2], low[3]]))
    }

    /// Connects the flash, and says how large it is: from the chip itself, by its command 9Fh.
    pub async fn flash_size(&mut self) -> Result<u32, Stop> {
        self.again(op::SPI_ATTACH, &words([0, 0]), 0, SOON).await?;
        let (user, user2) = (self.get(reg::SPI_USER).await?, self.get(reg::SPI_USER2).await?);
        self.set(reg::SPI_MISO_LEN, 24 - 1).await?;
        self.set(reg::SPI_USER, 1 << 31 | 1 << 28).await?;
        self.set(reg::SPI_USER2, 7 << 28 | 0x9F).await?;
        self.set(reg::SPI_W0, 0).await?;
        const START: u32 = 1 << 18;
        self.set(reg::SPI_CMD, START).await?;
        let mut left = 10;
        while self.get(reg::SPI_CMD).await? & START != 0 {
            left -= 1;
            if left == 0 {
                return Err(Stop::Refused);
            }
        }
        let id = self.get(reg::SPI_W0).await?;
        self.set(reg::SPI_USER, user).await?;
        self.set(reg::SPI_USER2, user2).await?;
        // Two ways to count are in use; both mean 2 to that power in their lower half.
        let size = match id >> 16 & 0xFF {
            n @ 0x14..=0x19 => 1 << n,
            n @ 0x34..=0x39 => 1 << (n - 0x20),
            _ => 0,
        };
        if size != 0 {
            self.again(op::SPI_SET_PARAMS, &words([0, size, 0x1_0000, 0x1000, 0x100, 0xFFFF]), 0, SOON).await?;
        }
        Ok(size)
    }

    pub async fn read(&mut self, at: u32) -> Result<Vec<u8>, Stop> {
        Ok(self.again(op::READ_FLASH, &words([at, CHUNK as u32]), CHUNK, SOON).await?.1)
    }

    /// The MD5 of a part of the flash, as the chip reckons it.
    pub async fn md5(&mut self, at: u32, len: u32) -> Result<[u8; 16], Stop> {
        // Espressif's library allows 8 s for a megabyte.
        let ms = SOON + len / 1024 * 8;
        let text = self.again(op::SPI_FLASH_MD5, &words([at, len, 0, 0]), 32, ms).await?.1;
        let digit = |c: u8| char::from(c).to_digit(16);
        let mut sum = [0; 16];
        for (s, d) in sum.iter_mut().zip(text.as_chunks::<2>().0) {
            let (Some(a), Some(b)) = (digit(d[0]), digit(d[1])) else { return Err(Stop::Garbled) };
            *s = (a << 4 | b) as u8;
        }
        Ok(sum)
    }

    /// Erases, and writes `data` if there is any. Not to be repeated by halves: after an error all of it is unknown.
    pub async fn write(&mut self, at: u32, len: u32, data: &[u8]) -> Result<(), Stop> {
        let packets = len.div_ceil(PACKET as u32);
        self.once(op::FLASH_BEGIN, 0, &words([len, packets, PACKET as u32, at, 0]), ERASE).await?;
        for (n, part) in data.chunks(PACKET).enumerate() {
            let mut packet = words([PACKET as u32, n as u32, 0, 0]);
            packet.extend(part);
            packet.resize(16 + PACKET, 0xFF);
            let sum = packet[16..].iter().fold(0xEF, |s, b| s ^ b);
            self.once(op::FLASH_DATA, sum.into(), &packet, SOON).await?;
        }
        Ok(())
    }

    async fn get(&mut self, register: u32) -> Result<u32, Stop> {
        Ok(self.again(op::READ_REG, &words([register]), 0, SOON).await?.0)
    }

    async fn set(&mut self, register: u32, value: u32) -> Result<(), Stop> {
        assert!(reg::WRITTEN.contains(&register), "no such register is written");
        self.again(op::WRITE_REG, &words([register, value, u32::MAX, 0]), 0, SOON).await.map(|_| ())
    }

    /// For what may be asked twice.
    async fn again(&mut self, op: u8, data: &[u8], want: usize, ms: u32) -> Result<(u32, Vec<u8>), Stop> {
        let mut why = Stop::Silent;
        for n in 0..TRIES {
            if n > 0 {
                // A late answer to the first question must not pass for that to the second.
                self.quiet().await?;
            }
            match self.command(op, 0, data, want, ms).await {
                Ok(Some(answer)) => return Ok(answer),
                Ok(None) => why = Stop::Silent,
                Err(Stop::Lost) => return Err(Stop::Lost),
                Err(e) => why = e,
            }
        }
        Err(why)
    }

    async fn once(&mut self, op: u8, sum: u32, data: &[u8], ms: u32) -> Result<(), Stop> {
        self.command(op, sum, data, 0, ms).await?.map(|_| ()).ok_or(Stop::Silent)
    }

    /// Until nothing comes any more.
    pub async fn quiet(&mut self) -> Result<(), Stop> {
        // A port that never ends to talk is no loader; the next question will find out.
        for _ in 0..200 {
            if self.io.read(60).await?.is_empty() {
                break;
            }
        }
        self.decoder = Decoder::default();
        self.came.clear();
        Ok(())
    }

    /// One command and its answer: the number and the `want` bytes in it. `None` if none came in time.
    async fn command(
        &mut self,
        op: u8,
        sum: u32,
        data: &[u8],
        want: usize,
        ms: u32,
    ) -> Result<Option<(u32, Vec<u8>)>, Stop> {
        let mut packet = vec![0, op];
        packet.extend((data.len() as u16).to_le_bytes());
        packet.extend(sum.to_le_bytes());
        packet.extend(data);
        self.io.write(slip::encode(&packet)).await?;
        let until = self.io.now() + f64::from(ms);
        loop {
            while let Some(p) = self.came.pop_front() {
                // Another command's, or half a packet.
                if p.len() < 8
                    || p[0] != 1
                    || p[1] != op
                    || usize::from(u16::from_le_bytes([p[2], p[3]])) != p.len() - 8
                {
                    continue;
                }
                // The loader in ROM ends with four bytes: failed or not, why, and two that say nothing.
                let Some((body, status)) = p[8..].split_last_chunk::<4>() else { return Err(Stop::Garbled) };
                if status[0] != 0 {
                    return Err(Stop::Refused);
                }
                if body.len() != want {
                    return Err(Stop::Garbled);
                }
                return Ok(Some((word(&p, 4), body.to_vec())));
            }
            let left = until - self.io.now();
            if left <= 0.0 {
                return Ok(None);
            }
            for b in self.io.read(left.ceil() as u32).await? {
                self.came.extend(self.decoder.push(b));
            }
        }
    }
}
