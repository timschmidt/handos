//! An SD card on the shared SPI bus.
//!
//! Several sectors go in one transfer, which ends when the caller says that others wait for the bus. What is written
//! the card stores by itself, for up to half a second; the bus is free meanwhile: see [`Card::write_many`].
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
//!
//! **A card that waits for the next sector of a transfer hears no command**, not even the one that resets it, and only
//! a loss of power or the sign that no more comes gets it out of there. **While it is busy, nothing may be sent to it**
//! at all. So this module keeps in mind what the card waits for, and looks at the line before every command.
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
    /// The card holds the line, as it does while it stores, so nothing was sent to it. One was seen on the unit that
    /// did so for ever, after a transfer broke off: it hears nothing until it loses its power.
    Busy,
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
const STOP: u8 = 12;
const SEND_STATUS: u8 = 13;
const READ_SECTOR: u8 = 17;
const READ_SECTORS: u8 = 18;
/// After [`APP`]: so many sectors will be written, and what they hold is not needed any more.
const WILL_WRITE: u8 = 23;
const WRITE_SECTOR: u8 = 24;
const WRITE_SECTORS: u8 = 25;
const APP_SEND_OP_COND: u8 = 41;
const APP: u8 = 55;
const READ_OCR: u8 = 58;
const CHECK_SUMS: u8 = 59;

const IDLE: u8 = 1;

/// The signs that a block begins, or that no more comes (*SD* 7.3.3.2).
const BLOCK: u8 = 0xFE;
const ONE_OF_MANY: u8 = 0xFC;
const NO_MORE: u8 = 0xFD;

/// A busy card is asked so often, 8 bytes each time, before the bus is given back: 0.1 ms or more.
const PATIENCE: usize = 32;

/// What the card waits for, as far as this module knows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Waits {
    Command,
    /// This one, or the sign that no more come. It understands nothing else.
    Sector(u32),
    /// An answer did not come, so it may be anywhere in a transfer.
    Unclear,
}

/// One card. Every call gets the bus for as long as it runs; its clock is the caller's to set.
pub struct Card<C> {
    select: C,
    info: Option<Info>,
    waits: Waits,
    /// The last command, and the last answer to it or to a block.
    last: (u8, u8),
}

impl<C: OutputPin> Card<C> {
    pub fn new(select: C) -> Self {
        Self { select, info: None, waits: Waits::Command, last: (0, 0) }
    }

    pub fn info(&self) -> Option<Info> {
        self.info
    }

    /// For the search of a fault: the last command, the last answer to it or to a block, 0xFF if none came, and what
    /// the card waits for.
    pub fn trace(&self) -> (u8, u8, Waits) {
        (self.last.0, self.last.1, self.waits)
    }

    /// Puts a card, if there is one, into the mode where it obeys the select line. At [`START_KHZ`], 14 ms, and up to
    /// 0.4 s if the card is busy.
    ///
    /// It may still be in the middle of a transfer: this processor can start anew at any time, and the card does not
    /// notice.
    pub async fn quiet<B: SpiBus>(&mut self, bus: &mut B) -> Result<(), Error<B::Error>> {
        self.waits = Waits::Unclear;
        bus.write(&[0xFF; 10]).await.map_err(Error::Spi)?;
        for _ in 0..700 {
            match self.loosen(bus).await {
                Err(Error::Busy) => {}
                other => return other.and(self.greet(bus).await),
            }
        }
        // It obeys the select line already. Whoever resets it now may spoil what it stores.
        Err(Error::Busy)
    }

    /// Gets the card out of any transfer, or finds it busy, and that within 0.6 ms at [`START_KHZ`].
    async fn loosen<B: SpiBus>(&mut self, bus: &mut B) -> Result<(), Error<B::Error>> {
        let _ = self.select.set_low();
        let result = self.end_any(bus).await;
        self.release(bus).await?;
        result
    }

    async fn end_any<B: SpiBus>(&mut self, bus: &mut B) -> Result<(), Error<B::Error>> {
        let mut line = listen(bus, 2).await?;
        if line == Line::High && self.waits != Waits::Command {
            // This is also the rest of a block, if it waits for that. The sum is wrong then, so it is not stored. And
            // in so many bytes one that sends begins with a block.
            line = listen(bus, SECTOR / 8 + 3).await?;
        }
        match line {
            Line::Low => return Err(Error::Busy),
            Line::High => {}
            // It sends, or has found an error, and waits for this (*SD* 7.2.3 and 7.2.4).
            Line::Talks => self.halt(bus).await?,
        }
        // If it waits for the next sector, it hears only this.
        self.no_more(bus).await?;
        if !idle(bus).await? {
            return Err(Error::Busy);
        }
        // It may have found an error that nobody heard of. Now it is not in a transfer to it any more, and if it has
        // nothing to stop it says so.
        self.halt(bus).await
    }

    /// Stops the card, also if it does not answer.
    async fn halt<B: SpiBus>(&mut self, bus: &mut B) -> Result<(), Error<B::Error>> {
        match self.stop(bus, || true).await {
            Err(Error::Spi(e)) => Err(Error::Spi(e)),
            _ if idle(bus).await? => Ok(()),
            _ => Err(Error::Busy),
        }
    }

    async fn greet<B: SpiBus>(&mut self, bus: &mut B) -> Result<(), Error<B::Error>> {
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

    /// The first of three steps to start a card, 3 ms, also without a card, and once 14 ms if it was taken out in the
    /// middle of a transfer. A busy one is told from none after 0.6 ms. True for one of today, which [`Card::ready`]
    /// and [`Card::describe`] want to know. At [`START_KHZ`]. Others may use the bus between all steps.
    pub async fn begin<B: SpiBus>(&mut self, bus: &mut B) -> Result<bool, Error<B::Error>> {
        self.info = None;
        if let Waits::Sector(_) = self.waits {
            self.waits = Waits::Unclear;
        }
        self.loosen(bus).await?;
        self.greet(bus).await?;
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

    /// Reads sectors one after another, until all are there or `enough` says that others want the bus. How many there
    /// are now: at least one. 0.2 ms for each at [`READ_KHZ`], and before the first one what [`Card::read`] says.
    pub async fn read_many<B: SpiBus>(
        &mut self,
        bus: &mut B,
        first: u32,
        out: &mut [[u8; SECTOR]],
        late: impl Fn() -> bool,
        enough: impl Fn() -> bool,
    ) -> Result<usize, Error<B::Error>> {
        let at = self.info.ok_or(Error::Missing)?.place(first);
        // The select line has to stay low until the end (*SD* 7.1).
        let _ = self.select.set_low();
        let mut result = self.exchange(bus, READ_SECTORS, at, &mut []).await;
        if let Ok(answer) = result {
            result = Err(Error::Refused(READ_SECTORS, answer));
            if answer == 0 {
                let (mut n, mut ahead) = (0, Ahead::default());
                let mut good = Ok(());
                while good.is_ok() && n < out.len() && (n == 0 || !enough()) {
                    // The caller's memory may be slow; this one the hardware reaches by itself.
                    let mut one = [0; SECTOR];
                    good = ahead.block(bus, READ_SECTORS, &mut one, &late).await;
                    if good.is_ok() {
                        out[n] = one;
                        n += 1;
                    }
                }
                let stopped = self.stop(bus, &late).await;
                self.release(bus).await?;
                return good.and(stopped).map(|()| n);
            }
        }
        self.release(bus).await?;
        result.map(usize::from)
    }

    /// Ends a transfer of several sectors, when the card sends, or when it did not like what it got.
    async fn stop<B: SpiBus>(&mut self, bus: &mut B, late: impl Fn() -> bool) -> Result<(), Error<B::Error>> {
        self.last = (STOP, 0xFF);
        bus.write(&[0xFF]).await.map_err(Error::Spi)?;
        bus.write(&frame(STOP, 0)).await.map_err(Error::Spi)?;
        // The first byte is still of the block that was on its way (*SD* 7.5.1.3).
        get(bus, &mut [0]).await?;
        self.answer(bus, &mut []).await?;
        for _ in 0..WAIT_BYTES {
            let mut line = [0];
            get(bus, &mut line).await?;
            if line[0] == 0xFF {
                return Ok(());
            }
            if late() {
                break;
            }
        }
        Err(Error::Timeout)
    }

    /// Sends the sectors of `data` that belong to `first` and after it, from number `sent` on, until all are sent,
    /// `enough` says that others want the bus, or the card needs time to store. Then others may use the bus. How many
    /// are sent now; call it again with that, and after the last one [`Card::finish`] and [`Card::stored`].
    ///
    /// After an error, or to give up, wait for [`Card::stored`], whatever it says, and begin anew. After
    /// [`Error::Damaged`] a sector was spoiled on its way and not stored; those before it may be stored.
    pub async fn write_many<B: SpiBus>(
        &mut self,
        bus: &mut B,
        first: u32,
        data: &[[u8; SECTOR]],
        sent: usize,
        enough: impl Fn() -> bool,
    ) -> Result<usize, Error<B::Error>> {
        let info = self.info.ok_or(Error::Missing)?;
        // A wrong place would hit what belongs to something else.
        let count = data.len() as u32;
        if !info.writable || count == 0 || first.checked_add(count).is_none_or(|end| end > info.sectors) {
            return Err(Error::Refused(WRITE_SECTORS, 0));
        }
        if sent == 0 && !matches!(self.waits, Waits::Sector(_)) {
            // It is a help for the card, and one that does not know it writes as well.
            self.command(bus, APP, 0, &mut []).await?;
            self.command(bus, WILL_WRITE, count, &mut []).await?;
        } else if self.waits != Waits::Sector(first + sent as u32) {
            // What is open belongs to another call, and this would get into its place.
            return Err(Error::Refused(WRITE_SECTORS, 0));
        }
        let _ = self.select.set_low();
        let result = self.send_many(bus, info, first, data, sent, enough).await;
        self.release(bus).await?;
        result
    }

    async fn send_many<B: SpiBus>(
        &mut self,
        bus: &mut B,
        info: Info,
        first: u32,
        data: &[[u8; SECTOR]],
        mut sent: usize,
        enough: impl Fn() -> bool,
    ) -> Result<usize, Error<B::Error>> {
        if self.waits == Waits::Command {
            // If its answer gets lost it may have understood.
            let answer = self.exchange(bus, WRITE_SECTORS, info.place(first), &mut []).await;
            self.waits = match answer {
                Ok(0) => Waits::Sector(first),
                Ok(_) | Err(Error::Busy) => Waits::Command,
                Err(_) => Waits::Unclear,
            };
            match answer? {
                0 => {}
                answer => return Err(Error::Refused(WRITE_SECTORS, answer)),
            }
        }
        while let Some(next) = data.get(sent) {
            if !idle(bus).await? {
                break;
            }
            // As above.
            let one = *next;
            if let Err(e) = self.send(bus, ONE_OF_MANY, WRITE_SECTORS, &one).await {
                // The caller waits until it is done, and hears of the first error. If the card has found one too, it
                // waits for the command that stops (*SD* 7.2.4).
                if self.waits != Waits::Unclear {
                    self.waits = match self.stop(bus, || true).await {
                        Ok(()) | Err(Error::Timeout) => Waits::Command,
                        Err(_) => Waits::Unclear,
                    };
                }
                return Err(e);
            }
            sent += 1;
            self.waits = Waits::Sector(first + sent as u32);
            if enough() {
                break;
            }
        }
        Ok(sent)
    }

    /// Says that no more sectors come. False if the card is busy: ask again, for [`STORE_MS`] and some more. Then
    /// [`Card::stored`] says when all are stored.
    pub async fn finish<B: SpiBus>(&mut self, bus: &mut B) -> Result<bool, Error<B::Error>> {
        match self.waits {
            Waits::Command => return Ok(true),
            Waits::Sector(_) => {}
            Waits::Unclear => return Err(Error::Refused(WRITE_SECTORS, 0)),
        }
        let _ = self.select.set_low();
        let mut result = idle(bus).await;
        if matches!(result, Ok(true)) {
            result = self.no_more(bus).await.map(|()| true);
        }
        self.release(bus).await?;
        result
    }

    /// Ends a transfer to the card in which all was well. In the middle of one this is the only thing that it hears.
    async fn no_more<B: SpiBus>(&mut self, bus: &mut B) -> Result<(), Error<B::Error>> {
        // The card needs a byte before it says that it is busy (*SD* 7.5.2.2).
        bus.write(&[NO_MORE, 0xFF]).await.map_err(Error::Spi)?;
        self.waits = Waits::Command;
        Ok(())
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
        let result = match self.exchange(bus, WRITE_SECTOR, info.place(sector), &mut []).await {
            Ok(0) => self.send(bus, BLOCK, WRITE_SECTOR, data).await,
            Ok(answer) => Err(Error::Refused(WRITE_SECTOR, answer)),
            Err(e) => Err(e),
        };
        self.release(bus).await?;
        result
    }

    /// Whether the card is done with the sector of [`Card::write`]; an error if it could not store it. Ask again and
    /// again, for [`STORE_MS`] and some more. This takes some microseconds.
    pub async fn stored<B: SpiBus>(&mut self, bus: &mut B) -> Result<bool, Error<B::Error>> {
        let _ = self.select.set_low();
        let line = listen(bus, 0).await;
        let is_idle = matches!(line, Ok(Line::High));
        let mut result = line.map(|_| ());
        let was_open = is_idle && self.waits != Waits::Command;
        if was_open {
            // Given up in the middle. What it does with this is asked the next time.
            result = match self.waits {
                Waits::Sector(_) => self.no_more(bus).await,
                _ => match self.end_any(bus).await {
                    Err(Error::Busy) => Ok(()),
                    other => other,
                },
            };
        }
        self.release(bus).await?;
        result?;
        if !is_idle || was_open {
            return Ok(false);
        }
        let mut more = [0];
        match (self.command(bus, SEND_STATUS, 0, &mut more).await?, more[0]) {
            (0, 0) => Ok(true),
            (0, error) | (error, _) => Err(Error::Refused(SEND_STATUS, error)),
        }
    }

    async fn send<B: SpiBus>(
        &mut self,
        bus: &mut B,
        sign: u8,
        command: u8,
        data: &[u8; SECTOR],
    ) -> Result<(), Error<B::Error>> {
        // A byte to breathe, and the sign that the data begins (*SD* 7.3.3.2 and 7.5.2).
        bus.write(&[0xFF, sign]).await.map_err(Error::Spi)?;
        bus.write(data).await.map_err(Error::Spi)?;
        bus.write(&crc16(data).to_be_bytes()).await.map_err(Error::Spi)?;
        let mut answer = [0xFF];
        for _ in 0..8 {
            get(bus, &mut answer).await?;
            if answer[0] != 0xFF {
                break;
            }
        }
        self.last.1 = answer[0];
        // *SD* 7.3.3.1: the upper three bits mean nothing.
        match answer[0] & 0x1F {
            0b0_0101 => Ok(()),
            0b0_1011 => Err(Error::Damaged),
            // It could not write.
            0b0_1101 => Err(Error::Refused(command, answer[0])),
            _ => {
                self.waits = Waits::Unclear;
                Err(Error::Refused(command, answer[0]))
            }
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
            0 => Ahead::default().block(bus, command, out, &late).await,
            answer => Err(Error::Refused(command, answer)),
        }
    }

    async fn exchange<B: SpiBus>(
        &mut self,
        bus: &mut B,
        command: u8,
        argument: u32,
        rest: &mut [u8],
    ) -> Result<u8, Error<B::Error>> {
        match self.waits {
            Waits::Command => {}
            // Its bytes would be taken for data.
            Waits::Sector(_) => return Err(Error::Refused(command, 0)),
            Waits::Unclear => self.end_any(bus).await?,
        }
        if listen(bus, 0).await? == Line::Low {
            return Err(Error::Busy);
        }
        self.last = (command, 0xFF);
        bus.write(&frame(command, argument)).await.map_err(Error::Spi)?;
        self.answer(bus, rest).await
    }

    async fn answer<B: SpiBus>(&mut self, bus: &mut B, rest: &mut [u8]) -> Result<u8, Error<B::Error>> {
        // The answer comes within 8 bytes (*SD* 7.5.4.1); its top bit is 0.
        let mut answer = [0xFF];
        for _ in 0..9 {
            get(bus, &mut answer).await?;
            if answer[0] & 0x80 == 0 {
                self.last.1 = answer[0];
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

/// The bytes of a command.
fn frame(command: u8, argument: u32) -> [u8; 6] {
    let mut frame = [0x40 | command, 0, 0, 0, 0, 0];
    frame[1..5].copy_from_slice(&argument.to_be_bytes());
    frame[5] = crc7(&frame[..5]) << 1 | 1;
    frame
}

/// What a selected card does with its line, while it gets only ones.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Line {
    /// Nothing, or there is none.
    High,
    /// It is busy.
    Low,
    /// It sends a block, or says that one was wrong.
    Talks,
}

/// Listens for so many times 8 bytes, after 8 more: some bytes may pass after a card is selected, or has got something,
/// before it shows that it is busy.
async fn listen<B: SpiBus>(bus: &mut B, eights: usize) -> Result<Line, Error<B::Error>> {
    let mut eight = [0; 8];
    get(bus, &mut eight).await?;
    let mut talks = false;
    for _ in 0..eights {
        get(bus, &mut eight).await?;
        // Zeros and then ones: it stops being busy.
        talks |= eight.iter().any(|b| *b != 0xFF && b & (b + 1) != 0);
    }
    Ok(match eight[7] {
        _ if talks => Line::Talks,
        0xFF => Line::High,
        _ => Line::Low,
    })
}

/// Whether the card lets the line go: it holds it low as long as it works.
async fn idle<B: SpiBus>(bus: &mut B) -> Result<bool, Error<B::Error>> {
    for _ in 0..PATIENCE {
        let mut line = [0; 8];
        get(bus, &mut line).await?;
        if line[7] == 0xFF {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Bytes that were read before anybody knew what they are: one by one they would take ten times as long.
#[derive(Default)]
struct Ahead {
    bytes: [u8; 8],
    /// So many at the end were not used yet.
    left: usize,
}

impl Ahead {
    async fn next<B: SpiBus>(&mut self, bus: &mut B) -> Result<u8, Error<B::Error>> {
        if self.left == 0 {
            get(bus, &mut self.bytes).await?;
            self.left = self.bytes.len();
        }
        self.left -= 1;
        Ok(self.bytes[self.bytes.len() - 1 - self.left])
    }

    /// Waits for a block, which answers `command`, and reads it.
    async fn block<B: SpiBus>(
        &mut self,
        bus: &mut B,
        command: u8,
        out: &mut [u8],
        late: &impl Fn() -> bool,
    ) -> Result<(), Error<B::Error>> {
        for _ in 0..WAIT_BYTES {
            match self.next(bus).await? {
                0xFF if self.left == 0 && late() => break,
                0xFF => {}
                BLOCK => {
                    let n = self.left.min(out.len());
                    for to in &mut out[..n] {
                        *to = self.next(bus).await?;
                    }
                    if n < out.len() {
                        get(bus, &mut out[n..]).await?;
                    }
                    let sum = [self.next(bus).await?, self.next(bus).await?];
                    return if u16::from_be_bytes(sum) == crc16(out) { Ok(()) } else { Err(Error::Damaged) };
                }
                error => return Err(Error::Refused(command, error)),
            }
        }
        Err(Error::Timeout)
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
