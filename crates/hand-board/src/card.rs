//! An SD card on the shared SPI bus.
//!
//! One sector at a time, so that the display never waits long for the bus. A written sector is stored by the card
//! itself, for up to half a second; the bus is free meanwhile: see [`Card::write`].
//!
//! From the SD Association's "Physical Layer Simplified Specification", version 6.00, chapter 7 (*SD*).
//!
//! **Before anyone else uses the bus after power-up, call [`Card::quiet`].** Until its first reset command with the
//! select line low, a card listens in its other mode, in which the select line means nothing (*SD* 7.2.1). It could
//! take traffic for the display as commands. That holds for a card that is put in later, too, so look for one often.
//!
//! **Nothing tells when a card comes or goes.** But one that has lost its power, if only for a moment, obeys nothing
//! before it is started anew, and so does another one in its place. So what was read from a card is true for as long as
//! [`Card::is_same`] says so, and a write can never reach a card that nobody has started.
use embedded_hal::digital::OutputPin;
use embedded_hal_async::spi::SpiBus;

/// The most that is allowed before the card is ready (*SD* 7.2.1 with 4.2.1.1: 100 to 400 kHz).
pub const START_KHZ: u32 = 400;
/// The most in the default speed class (*SD* 6.6.6 names 25 MHz).
pub const READ_KHZ: u32 = 20_000;
pub const SECTOR: usize = 512;
/// The longest that a card may take to store what was written (*SD* 4.6.2.2, for SDXC), in ms.
pub const STORE_MS: u32 = 500;
/// The longest that a card may take to wake up (*SD* 4.2.3).
pub const WAKE_MS: u32 = 1000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error<E> {
    Spi(E),
    /// Nothing answers: no card.
    Missing,
    /// Something answers, but not in time.
    Timeout,
    /// The card refused this command and gave these reasons (*SD* 7.3.2.1).
    Refused(u8, u8),
    /// The check sum of what was read is wrong, or the card says so of what it got, and then nothing was written.
    Damaged,
    /// Not a card this module knows.
    Unknown,
}

/// What a card calls itself: maker, name and serial number (*SD* 5.2). The number is the owner's business, so it is
/// never printed.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Id(pub [u8; 16]);

impl core::fmt::Debug for Id {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Id")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Info {
    pub sectors: u32,
    /// The card counts in sectors, not bytes: SDHC and SDXC.
    pub by_sector: bool,
    /// It is not locked, and it looks at check sums before it stores anything.
    pub writable: bool,
    pub id: Id,
}

impl Info {
    fn place(self, sector: u32) -> u32 {
        if self.by_sector { sector } else { sector.wrapping_mul(SECTOR as u32) }
    }
}

/// How often to ask for the first byte of a block, if nobody says before that it is late. One byte takes 2 us or more
/// with all that surrounds it.
const WAIT_BYTES: u32 = 50_000;

const GO_IDLE: u8 = 0;
const SEND_IF_COND: u8 = 8;
const SEND_CSD: u8 = 9;
const SEND_CID: u8 = 10;
const SEND_STATUS: u8 = 13;
const READ_SECTOR: u8 = 17;
const WRITE_SECTOR: u8 = 24;
const APP_SEND_OP_COND: u8 = 41;
const APP: u8 = 55;
const READ_OCR: u8 = 58;
const CHECK_SUMS: u8 = 59;

const IDLE: u8 = 1;

/// One card. Every call gets the bus for as long as it runs; its clock is the caller's to set.
pub struct Card<C> {
    select: C,
    info: Option<Info>,
}

impl<C: OutputPin> Card<C> {
    pub fn new(select: C) -> Self {
        Self { select, info: None }
    }

    pub fn info(&self) -> Option<Info> {
        self.info
    }

    /// Puts a card, if there is one, into the mode where it obeys the select line. At [`START_KHZ`].
    pub async fn quiet<B: SpiBus>(&mut self, bus: &mut B) -> Result<(), Error<B::Error>> {
        // At least 74 clocks without being selected.
        bus.write(&[0xFF; 10]).await.map_err(Error::Spi)?;
        let mut answer = Err(Error::Missing);
        for _ in 0..3 {
            answer = self.command(bus, GO_IDLE, 0, &mut []).await;
            if matches!(answer, Ok(IDLE)) {
                return Ok(());
            }
        }
        answer.and(Err(Error::Missing))
    }

    /// The first of three steps to start a card, 2 ms; without a card 1 ms. True for one of today, which [`Card::ready`]
    /// and [`Card::describe`] want to know. At [`START_KHZ`]. Others may use the bus between all steps.
    pub async fn begin<B: SpiBus>(&mut self, bus: &mut B) -> Result<bool, Error<B::Error>> {
        self.info = None;
        self.quiet(bus).await?;
        // 2.7 to 3.6 V, and a pattern that must come back. Cards from before version 2 do not know the command.
        let mut echo = [0; 4];
        let modern = self.command(bus, SEND_IF_COND, 0x1AA, &mut echo).await? == IDLE;
        if modern && echo[2..] != [0x01, 0xAA] {
            return Err(Error::Unknown);
        }
        Ok(modern)
    }

    /// Whether the card has woken up. Ask every some milliseconds, for [`WAKE_MS`]. At [`START_KHZ`], 1 ms.
    pub async fn ready<B: SpiBus>(&mut self, bus: &mut B, modern: bool) -> Result<bool, Error<B::Error>> {
        self.command(bus, APP, 0, &mut []).await?;
        match self.command(bus, APP_SEND_OP_COND, u32::from(modern) << 30, &mut []).await? {
            0 => Ok(true),
            IDLE => Ok(false),
            other => Err(Error::Refused(APP_SEND_OP_COND, other)),
        }
    }

    /// Asks the card what it is. At [`READ_KHZ`], 1 ms.
    pub async fn describe<B: SpiBus>(&mut self, bus: &mut B, modern: bool) -> Result<Info, Error<B::Error>> {
        let mut ocr = [0; 4];
        self.expect(bus, READ_OCR, 0, &mut ocr).await?;
        let by_sector = modern && ocr[0] & 0x40 != 0;
        // In this mode a card believes everything until it is told to look (*SD* 7.2.2).
        let checks = self.command(bus, CHECK_SUMS, 1, &mut []).await? == 0;
        let mut csd = [0; 16];
        self.data(bus, SEND_CSD, 0, &mut csd, || false).await?;
        let mut id = Id([0; 16]);
        self.data(bus, SEND_CID, 0, &mut id.0, || false).await?;
        // Locked for good, or for now.
        let writable = checks && csd[14] & 0x30 == 0;
        let info = Info { sectors: sectors(&csd).ok_or(Error::Unknown)?, by_sector, writable, id };
        self.info = Some(info);
        Ok(info)
    }

    /// Whether the card that was started is still there and had power all the time. If not, nothing is read or written
    /// any more until the next start. 0.2 ms at [`READ_KHZ`]; `late` as in [`Card::read`].
    pub async fn is_same<B: SpiBus>(&mut self, bus: &mut B, late: impl Fn() -> bool) -> Result<bool, Error<B::Error>> {
        let Some(info) = self.info else { return Ok(false) };
        let mut id = Id([0; 16]);
        let same = match self.data(bus, SEND_CID, 0, &mut id.0, late).await {
            Ok(()) => id == info.id,
            // One without a start does not answer, or says that it does not know the command yet.
            Err(Error::Missing | Error::Refused(..)) => false,
            Err(e) => return Err(e),
        };
        if !same {
            self.info = None;
        }
        Ok(same)
    }

    /// Reads one sector: 0.3 ms at [`READ_KHZ`], and what the card takes to find it. That is 100 ms at most
    /// (*SD* 4.6.2.1), but a dying one takes for ever, so `late` says when to give up. This module has no clock.
    pub async fn read<B: SpiBus>(
        &mut self,
        bus: &mut B,
        sector: u32,
        out: &mut [u8; SECTOR],
        late: impl Fn() -> bool,
    ) -> Result<(), Error<B::Error>> {
        let at = self.info.ok_or(Error::Missing)?.place(sector);
        self.data(bus, READ_SECTOR, at, out, late).await
    }

    /// Sends one sector to the card: 0.3 ms. It is not stored before [`Card::stored`] says so, and until then the card
    /// understands nothing else. The bus may be used for others in between.
    ///
    /// After [`Error::Damaged`] nothing was written, and it may be sent again. After any other error the sector may
    /// hold the old bytes, the new ones or neither.
    pub async fn write<B: SpiBus>(
        &mut self,
        bus: &mut B,
        sector: u32,
        data: &[u8; SECTOR],
    ) -> Result<(), Error<B::Error>> {
        let info = self.info.ok_or(Error::Missing)?;
        // A wrong place would hit what belongs to something else.
        if !info.writable || sector >= info.sectors {
            return Err(Error::Refused(WRITE_SECTOR, 0));
        }
        let _ = self.select.set_low();
        let result = self.send(bus, info.place(sector), data).await;
        self.release(bus).await?;
        result
    }

    /// Whether the card is done with the sector of [`Card::write`]; an error if it could not store it. Ask again and
    /// again, for [`STORE_MS`] and some more. This takes some microseconds.
    pub async fn stored<B: SpiBus>(&mut self, bus: &mut B) -> Result<bool, Error<B::Error>> {
        let _ = self.select.set_low();
        let mut line = [0; 2];
        let result = get(bus, &mut line).await;
        self.release(bus).await?;
        result?;
        // It holds the line low as long as it works.
        if line[1] != 0xFF {
            return Ok(false);
        }
        let mut more = [0];
        match (self.command(bus, SEND_STATUS, 0, &mut more).await?, more[0]) {
            (0, 0) => Ok(true),
            (0, error) | (error, _) => Err(Error::Refused(SEND_STATUS, error)),
        }
    }

    async fn send<B: SpiBus>(&mut self, bus: &mut B, at: u32, data: &[u8; SECTOR]) -> Result<(), Error<B::Error>> {
        match self.exchange(bus, WRITE_SECTOR, at, &mut []).await? {
            0 => {}
            answer => return Err(Error::Refused(WRITE_SECTOR, answer)),
        }
        // A byte to breathe, and the sign that the data begins (*SD* 7.3.3.2 and 7.5.2).
        bus.write(&[0xFF, 0xFE]).await.map_err(Error::Spi)?;
        bus.write(data).await.map_err(Error::Spi)?;
        bus.write(&crc16(data).to_be_bytes()).await.map_err(Error::Spi)?;
        let mut answer = [0xFF];
        for _ in 0..8 {
            get(bus, &mut answer).await?;
            if answer[0] != 0xFF {
                break;
            }
        }
        // *SD* 7.3.3.1: the upper three bits mean nothing.
        match answer[0] & 0x1F {
            0b0_0101 => Ok(()),
            0b0_1011 => Err(Error::Damaged),
            _ => Err(Error::Refused(WRITE_SECTOR, answer[0])),
        }
    }

    async fn expect<B: SpiBus>(
        &mut self,
        bus: &mut B,
        command: u8,
        argument: u32,
        rest: &mut [u8],
    ) -> Result<(), Error<B::Error>> {
        match self.command(bus, command, argument, rest).await? {
            0 => Ok(()),
            answer => Err(Error::Refused(command, answer)),
        }
    }

    /// Sends a command and reads its first answer byte, then as many as `rest` holds.
    async fn command<B: SpiBus>(
        &mut self,
        bus: &mut B,
        command: u8,
        argument: u32,
        rest: &mut [u8],
    ) -> Result<u8, Error<B::Error>> {
        // A pin of the ESP32 cannot fail.
        let _ = self.select.set_low();
        let result = self.exchange(bus, command, argument, rest).await;
        self.release(bus).await?;
        result
    }

    /// A command that is answered with a block of data.
    async fn data<B: SpiBus>(
        &mut self,
        bus: &mut B,
        command: u8,
        argument: u32,
        out: &mut [u8],
        late: impl Fn() -> bool,
    ) -> Result<(), Error<B::Error>> {
        let _ = self.select.set_low();
        let result = self.block(bus, command, argument, out, late).await;
        self.release(bus).await?;
        result
    }

    async fn block<B: SpiBus>(
        &mut self,
        bus: &mut B,
        command: u8,
        argument: u32,
        out: &mut [u8],
        late: impl Fn() -> bool,
    ) -> Result<(), Error<B::Error>> {
        match self.exchange(bus, command, argument, &mut []).await? {
            0 => {}
            answer => return Err(Error::Refused(command, answer)),
        }
        let mut first = [0xFF; 1];
        for _ in 0..WAIT_BYTES {
            get(bus, &mut first).await?;
            match first[0] {
                0xFF if late() => break,
                0xFF => {}
                0xFE => {
                    get(bus, out).await?;
                    let mut sum = [0; 2];
                    get(bus, &mut sum).await?;
                    return if u16::from_be_bytes(sum) == crc16(out) { Ok(()) } else { Err(Error::Damaged) };
                }
                error => return Err(Error::Refused(command, error)),
            }
        }
        Err(Error::Timeout)
    }

    async fn exchange<B: SpiBus>(
        &mut self,
        bus: &mut B,
        command: u8,
        argument: u32,
        rest: &mut [u8],
    ) -> Result<u8, Error<B::Error>> {
        let mut frame = [0xFF, 0x40 | command, 0, 0, 0, 0, 0];
        frame[2..6].copy_from_slice(&argument.to_be_bytes());
        frame[6] = crc7(&frame[1..6]) << 1 | 1;
        bus.write(&frame).await.map_err(Error::Spi)?;
        // The answer comes within 8 bytes (*SD* 7.5.4.1); its top bit is 0.
        let mut answer = [0xFF];
        for _ in 0..9 {
            get(bus, &mut answer).await?;
            if answer[0] & 0x80 == 0 {
                if !rest.is_empty() {
                    get(bus, rest).await?;
                }
                return Ok(answer[0]);
            }
        }
        Err(Error::Missing)
    }

    /// The card lets go of the data line only with the clock (*SD* 7.5.1.1).
    async fn release<B: SpiBus>(&mut self, bus: &mut B) -> Result<(), Error<B::Error>> {
        bus.flush().await.map_err(Error::Spi)?;
        let _ = self.select.set_high();
        bus.write(&[0xFF]).await.map_err(Error::Spi)?;
        bus.flush().await.map_err(Error::Spi)
    }
}

/// Reads while sending ones, as the card wants it (*SD* 7.2.4 and the figures of 7.5): a plain `read` may send zeros.
async fn get<B: SpiBus>(bus: &mut B, out: &mut [u8]) -> Result<(), Error<B::Error>> {
    out.fill(0xFF);
    bus.transfer_in_place(out).await.map_err(Error::Spi)
}

/// The size from the card's own description (*SD* 5.3).
fn sectors(csd: &[u8; 16]) -> Option<u32> {
    match csd[0] >> 6 {
        0 => {
            let size = u32::from(csd[6] & 3) << 10 | u32::from(csd[7]) << 2 | u32::from(csd[8] >> 6);
            let shift = u32::from(csd[9] & 3) << 1 | u32::from(csd[10] >> 7);
            // Blocks of 512, 1024 or 2048 bytes.
            let block = u32::from(csd[5] & 15).checked_sub(9).filter(|b| *b <= 2)?;
            Some((size + 1) << (shift + 2 + block))
        }
        1 => {
            let size = u32::from(csd[7] & 0x3F) << 16 | u32::from(csd[8]) << 8 | u32::from(csd[9]);
            (size + 1).checked_mul(1024)
        }
        _ => None,
    }
}

fn crc7(data: &[u8]) -> u8 {
    data.iter().fold(0, |crc, byte| {
        (0..8).fold(crc, |crc: u8, bit| {
            let high = (crc >> 6 ^ byte >> (7 - bit)) & 1;
            ((crc << 1) ^ (high * 0x09)) & 0x7F
        })
    })
}

fn crc16(data: &[u8]) -> u16 {
    data.iter().fold(0, |crc: u16, byte| {
        let mut x = (crc >> 8) as u8 ^ byte;
        x ^= x >> 4;
        crc << 8 ^ u16::from(x) << 12 ^ u16::from(x) << 5 ^ u16::from(x)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The three examples of *SD* 4.5, and that of 512 bytes of 0xFF.
    #[test]
    fn check_sums() {
        assert_eq!(crc7(&[0x40, 0, 0, 0, 0]), 0b100_1010);
        assert_eq!(crc7(&[0x51, 0, 0, 0, 0]), 0b010_1010);
        assert_eq!(crc7(&[0x11, 0, 0, 0x09, 0]), 0b011_0011);
        assert_eq!(crc16(&[0xFF; 512]), 0x7FA1);
    }

    /// Counted by hand from the fields of *SD* 5.3.2 and 5.3.3.
    #[test]
    fn sizes() {
        let mut old = [0; 16];
        // READ_BL_LEN 10, C_SIZE 4095, C_SIZE_MULT 7: the 2 GB card.
        (old[5], old[6], old[7], old[8], old[9], old[10]) = (0x5A, 0x83, 0xFF, 0xC0, 0x03, 0x80);
        assert_eq!(sectors(&old), Some(4096 * 512 * 2));
        old[5] = 0x55;
        assert_eq!(sectors(&old), None);
        let mut new = [0; 16];
        // C_SIZE 15159: 7.4 GiB.
        (new[0], new[8], new[9]) = (0x40, 0x3B, 0x37);
        assert_eq!(sectors(&new), Some(15_160 * 1024));
        new[7] = 0x3F;
        (new[8], new[9]) = (0xFF, 0xFF);
        assert_eq!(sectors(&new), None, "2 TB does not fit");
        assert_eq!(sectors(&[0xFF; 16]), None);
    }
}
