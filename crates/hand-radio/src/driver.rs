use embassy_futures::select::{Either, select};
use embedded_hal::digital::{InputPin, OutputPin};
use embedded_hal_async::delay::DelayNs;
use embedded_hal_async::digital::Wait;
use embedded_hal_async::spi::{Operation, SpiDevice};

use crate::lock::ListenOnly;
use crate::lora::Link;

#[cfg(feature = "transmit")]
mod transmit;
#[cfg(feature = "transmit")]
pub use transmit::{SendError, Sent};

pub const MAX_PACKET: usize = 255;

/// Commands, data sheet chapter 13. Those that lead to sending are in `transmit.rs`. [`crate::lock`] has the list of what
/// may reach the chip in a build without that file.
mod op {
    pub const CLEAR_IRQ: u8 = 0x02;
    pub const CLEAR_ERRORS: u8 = 0x07;
    pub const DIO_IRQ: u8 = 0x08;
    pub const WRITE_REGISTER: u8 = 0x0D;
    pub const GET_IRQ: u8 = 0x12;
    pub const RX_BUFFER_STATUS: u8 = 0x13;
    pub const PACKET_STATUS: u8 = 0x14;
    pub const RSSI: u8 = 0x15;
    pub const GET_ERRORS: u8 = 0x17;
    pub const READ_REGISTER: u8 = 0x1D;
    pub const READ_BUFFER: u8 = 0x1E;
    pub const STANDBY: u8 = 0x80;
    pub const RX: u8 = 0x82;
    pub const FREQUENCY: u8 = 0x86;
    pub const CALIBRATE: u8 = 0x89;
    pub const PACKET_TYPE: u8 = 0x8A;
    pub const MODULATION: u8 = 0x8B;
    pub const PACKET_PARAMS: u8 = 0x8C;
    pub const BUFFER_BASE: u8 = 0x8F;
    pub const FALLBACK: u8 = 0x93;
    pub const RX_DUTY_CYCLE: u8 = 0x94;
    pub const REGULATOR: u8 = 0x96;
    pub const TCXO: u8 = 0x97;
    pub const CALIBRATE_IMAGE: u8 = 0x98;
    pub const DIO2_SWITCH: u8 = 0x9D;
    pub const STATUS: u8 = 0xC0;
}

mod reg {
    pub const RETENTION: u16 = 0x029F;
    pub const VERSION: u16 = 0x0320;
    pub const IQ_POLARITY: u16 = 0x0736;
    pub const SYNC_WORD: u16 = 0x0740;
    pub const HEADER_CRC: u16 = 0x076B;
    pub const RX_GAIN: u16 = 0x08AC;
    pub const RTC_CONTROL: u16 = 0x0902;
    pub const EVENT_MASK: u16 = 0x0944;
}

mod irq {
    pub const TX_DONE: u16 = 1 << 0;
    pub const RX_DONE: u16 = 1 << 1;
    pub const PREAMBLE: u16 = 1 << 2;
    pub const HEADER_VALID: u16 = 1 << 4;
    pub const HEADER_ERROR: u16 = 1 << 5;
    pub const CRC_ERROR: u16 = 1 << 6;
    pub const CAD_DONE: u16 = 1 << 7;
    pub const CAD_DETECTED: u16 = 1 << 8;
    /// Recorded by the chip.
    pub const USED: u16 =
        TX_DONE | RX_DONE | PREAMBLE | HEADER_VALID | HEADER_ERROR | CRC_ERROR | CAD_DONE | CAD_DETECTED;
    /// Of those, the ones that raise DIO1. Preambles are left out: noise would wake the processor all day.
    pub const WAKING: u16 = TX_DONE | RX_DONE | CAD_DONE;
}

const MODE_RX: u8 = 5;
/// The longest any command keeps the chip busy is the calibration, 3.5 ms.
const BUSY_LIMIT_MS: u32 = 20;
/// Device error of data sheet table 13-85: the oscillator did not start.
const XOSC_START: u16 = 1 << 5;
/// Listening windows that a check may miss because others have the bus.
const TRIES: u8 = 3;

/// A crystal oscillator supplied from the chip's DIO3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tcxo {
    /// Voltage code of data sheet table 13-35.
    pub voltage: u8,
    pub start_us: u32,
}

/// How the chip is wired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Board {
    pub tcxo: Option<Tcxo>,
    /// The coil for the switching regulator is fitted. It halves the receive current.
    pub dcdc: bool,
    /// DIO2 drives the switch between receive and transmit path.
    pub dio2_switch: bool,
}

/// LilyGO T-Deck Pro. From examples/factory/peri_lora.cpp in LilyGO's repository: TCXO at 2.4 V, DIO2 as RF switch, and
/// RadioLib's defaults for the rest, which are the switching regulator and 5 ms for the oscillator.
pub const T_DECK_PRO: Board = Board { tcxo: Some(Tcxo { voltage: 4, start_us: 5000 }), dcdc: true, dio2_switch: true };

pub struct Pins<RST, BUSY, DIO1, PWR> {
    pub reset: RST,
    pub busy: BUSY,
    pub dio1: DIO1,
    /// The supply switch, high for on.
    pub power: PWR,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The SPI bus or a pin reported an error.
    Bus,
    /// The chip did not become ready, even after a reset and a power cycle if this comes from a public call.
    Hung,
    /// The chip answers, but not like an SX1262, or reports these device errors.
    Fault(u16),
    /// The chip cannot tune to this frequency.
    Frequency,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listen {
    /// Always on. `boosted` hears about 2 dB better for about 0.7 mA more.
    Continuous { boosted: bool },
    /// Sleep and wake in turns, such that a preamble of this many symbols is still caught. Packets with a shorter
    /// preamble are missed. If the preamble is too short to sleep at all, the receiver stays on.
    DutyCycled { shortest_preamble: u16 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Received {
    pub len: u8,
    pub rssi_dbm: i16,
    /// Signal to noise in quarters of a decibel.
    pub snr_quarter_db: i8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Good,
    /// The chip had lost its settings or stopped listening, and was started again.
    Restarted,
}

/// What [`Radio::look`] has read. After a reset an SX1262 has the sync word 0x1424, IQ polarity 0x0D and gain 0x94.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub status: u8,
    /// 0x20, the oscillator did not start, is usual here if that is one the chip has yet to supply (data sheet 13.3.6).
    pub errors: u16,
    pub sync_word: u16,
    pub iq_polarity: u8,
    pub gain: u8,
    /// A text that the data sheet does not mention. RadioLib (MIT) tells the chips of the family apart by it.
    pub version: [u8; 16],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Statistics {
    pub received: u32,
    /// Packets with a wrong checksum, or without one.
    pub damaged: u32,
    #[cfg(feature = "transmit")]
    pub sent: u32,
    /// Times the chip was started. More than one, without calls of [`Radio::off`], means it had to be recovered.
    pub starts: u32,
}

pub struct Radio<SPI, RST, BUSY, DIO1, PWR, D> {
    spi: SPI,
    pins: Pins<RST, BUSY, DIO1, PWR>,
    delay: D,
    board: Board,
    channel: Option<(Link, Listen)>,
    /// False when the state of the chip is not known. The next call then starts it afresh.
    ready: bool,
    /// The chip alternates between listening and sleeping, so it may be asleep at any moment.
    cycling: bool,
    #[cfg(feature = "transmit")]
    permit: Option<transmit::Permit>,
    statistics: Statistics,
    /// Status and errors at the last look.
    state: (u8, u16),
}

impl<SPI, RST, BUSY, DIO1, PWR, D> Radio<ListenOnly<SPI>, RST, BUSY, DIO1, PWR, D>
where
    SPI: SpiDevice,
    RST: OutputPin,
    BUSY: InputPin + Wait,
    DIO1: Wait,
    PWR: OutputPin,
    D: DelayNs,
{
    /// A radio that only listens, whatever it is asked: the lock between it and the bus lets nothing else through.
    /// Without the feature `transmit` there is no other one. The chip is not touched until the first call that needs it.
    pub fn receiver(spi: SPI, pins: Pins<RST, BUSY, DIO1, PWR>, delay: D, board: Board) -> Self {
        Self::with(ListenOnly::new(spi), pins, delay, board)
    }

    /// How many commands the lock has refused, and the last one. More than none is a mistake in this crate.
    pub fn refused(&self) -> (u32, u8) {
        self.spi.refused()
    }
}

impl<SPI, RST, BUSY, DIO1, PWR, D> Radio<SPI, RST, BUSY, DIO1, PWR, D>
where
    SPI: SpiDevice,
    RST: OutputPin,
    BUSY: InputPin + Wait,
    DIO1: Wait,
    PWR: OutputPin,
    D: DelayNs,
{
    fn with(spi: SPI, pins: Pins<RST, BUSY, DIO1, PWR>, delay: D, board: Board) -> Self {
        Self {
            spi,
            pins,
            delay,
            board,
            channel: None,
            ready: false,
            cycling: false,
            #[cfg(feature = "transmit")]
            permit: None,
            statistics: Statistics::default(),
            state: (0, 0),
        }
    }

    pub fn statistics(&self) -> Statistics {
        self.statistics
    }

    /// Tune to a channel and listen there. After every other call the radio goes back to this by itself.
    pub async fn listen(&mut self, link: Link, how: Listen) -> Result<(), Error> {
        // Data sheet table 3-1; the band filters of a module are usually much narrower.
        if !(150_000_000..=960_000_000).contains(&link.frequency_hz) {
            return Err(Error::Frequency);
        }
        // The image rejection is calibrated for one band, at the start.
        let old_band = self.channel.map(|(old, _)| image_band(old.frequency_hz));
        self.ready &= old_band == Some(image_band(link.frequency_hz));
        let known = self.ready;
        self.channel = Some((link, how));
        self.ready().await?;
        if known {
            self.stop_and_resume().await?;
        }
        Ok(())
    }

    /// Wait until [`read`](Self::read) has something. The future may be dropped at any time.
    pub async fn wait(&mut self) -> Result<(), Error> {
        self.ready().await?;
        self.pins.dio1.wait_for_high().await.map_err(|_| Error::Bus)
    }

    /// Fetch a packet, if one is there and undamaged. Let this future run to its end.
    pub async fn read(&mut self, buf: &mut [u8; MAX_PACKET]) -> Result<Option<Received>, Error> {
        self.ready().await?;
        if self.cycling && self.asleep()? {
            return Ok(None);
        }
        let (status, flags) = self.irq().await?;
        let mut packet = None;
        // The chip ends the cycle when it has received something, or when it fell asleep at this moment and our question
        // woke it.
        let mut resumes = self.cycling;
        if flags & irq::RX_DONE == 0 {
            resumes &= mode(status) != MODE_RX;
        } else {
            let (mut header, mut place, mut level) = ([0], [0; 2], [0; 3]);
            let [h1, h2] = reg::HEADER_CRC.to_be_bytes();
            self.queries(&mut [
                (&[op::READ_REGISTER, h1, h2, 0], &mut header),
                (&[op::RX_BUFFER_STATUS, 0], &mut place),
                (&[op::PACKET_STATUS, 0], &mut level),
            ])
            .await?;
            // A sender without checksum cannot be told from a damaged header, so its packets are not trusted.
            if flags & (irq::CRC_ERROR | irq::HEADER_ERROR) == 0 && header[0] & 0x10 != 0 {
                let [len, start] = place;
                self.query(&[op::READ_BUFFER, start, 0], &mut buf[..len as usize]).await?;
                let snr = level[1] as i8;
                packet = Some(Received { len, rssi_dbm: -(level[0] as i16) / 2, snr_quarter_db: snr });
                self.statistics.received = self.statistics.received.wrapping_add(1);
            } else {
                self.statistics.damaged = self.statistics.damaged.wrapping_add(1);
            }
            self.clear_irq(flags).await?;
        }
        if resumes {
            self.stop_and_resume().await?;
        }
        Ok(packet)
    }

    /// For the first meeting with a board: switch the chip on, reset it, ask, and switch it off again. Only questions
    /// are sent, so it stays in standby, as after every reset.
    pub async fn look(&mut self) -> Result<Look, Error> {
        self.off()?;
        self.delay.delay_ms(50).await;
        let answer = self.ask_only().await;
        self.off()?;
        answer
    }

    async fn ask_only(&mut self) -> Result<Look, Error> {
        self.reset().await?;
        let (mut look, mut errors, mut sync) = (Look::default(), [0; 2], [0; 2]);
        let at = |register: u16| {
            let [a, b] = register.to_be_bytes();
            [op::READ_REGISTER, a, b, 0]
        };
        self.queries(&mut [
            (&[op::STATUS], core::slice::from_mut(&mut look.status)),
            (&[op::GET_ERRORS, 0], &mut errors),
            (&at(reg::SYNC_WORD), &mut sync),
            (&at(reg::IQ_POLARITY), core::slice::from_mut(&mut look.iq_polarity)),
            (&at(reg::RX_GAIN), core::slice::from_mut(&mut look.gain)),
            (&at(reg::VERSION), &mut look.version),
        ])
        .await?;
        (look.errors, look.sync_word) = (u16::from_be_bytes(errors), u16::from_be_bytes(sync));
        Ok(look)
    }

    /// What the chip said of itself at the last [`check`](Self::check): its status byte and its device errors, data
    /// sheet tables 13-76 and 13-85.
    pub fn state(&self) -> (u8, u16) {
        self.state
    }

    /// Whether it sleeps and wakes in turns now.
    pub fn is_cycling(&self) -> bool {
        self.cycling
    }

    /// Signal level on the channel at this moment, in dBm. For the noise display; the radio must be listening.
    pub async fn level(&mut self) -> Result<i16, Error> {
        self.ready().await?;
        let cycling = self.cycling;
        if cycling {
            self.wake_to_standby().await?;
            self.start_receiver(None).await?;
            // The oscillator starts first, then the level needs a few symbols to settle.
            self.delay.delay_ms(10).await;
        }
        let level = self.level_now().await?;
        if cycling {
            self.stop_and_resume().await?;
        }
        Ok(level)
    }

    /// Call this every minute or so. It finds a chip that has silently stopped or lost its settings, and restarts it.
    pub async fn check(&mut self) -> Result<Health, Error> {
        self.ready().await?;
        let Some((link, _)) = self.channel else { return Ok(Health::Good) };
        let turns = self.cycling;
        // With a TCXO the chip marks its oscillator as failed whenever it wakes from the sleep of the cycle. The data
        // sheet says so of power-on and cold starts only (13.3.6), others have measured it at warm ones as well. In turns
        // the mark alone says nothing, then; that the chip is receiving at the same moment does.
        let known = if turns { XOSC_START } else { 0 };
        for _ in 0..TRIES {
            let opened = !turns || self.window().await?;
            let (mut sync, mut errors) = ([0; 2], [0; 2]);
            let [a, b] = reg::SYNC_WORD.to_be_bytes();
            self.queries(&mut [(&[op::READ_REGISTER, a, b, 0], &mut sync), (&[op::GET_ERRORS, 0], &mut errors)])
                .await?;
            // Last, as it also tells whether the chip was still awake for the two before.
            let (status, flags) = self.irq().await?;
            let errors = u16::from_be_bytes(errors);
            self.state = (status, errors);
            // A packet ends the cycle, and waits for `read`.
            if turns && flags & irq::RX_DONE != 0 {
                return Ok(Health::Good);
            }
            let receives = mode(status) == MODE_RX;
            if opened && receives && sync == link.sync_word.to_be_bytes() && errors & !known == 0 {
                // A header without an end would make the channel look busy for ever.
                if flags & (irq::HEADER_VALID | irq::RX_DONE) == irq::HEADER_VALID {
                    self.clear_irq(irq::HEADER_VALID).await?;
                }
                return Ok(Health::Good);
            }
            if !turns || !opened || receives {
                break;
            }
            // Others had the bus until the window was over, and our question woke the chip.
            self.stop_and_resume().await?;
        }
        self.ready = false;
        self.ready().await?;
        Ok(Health::Restarted)
    }

    /// In turns: waits until a listening window begins. BUSY is high while the chip sleeps, and low as soon as it
    /// receives (data sheet 13.1.1 and 9.6). Nobody selects the chip for that, so the cycle goes on. False if it does
    /// not take turns.
    pub(crate) async fn window(&mut self) -> Result<bool, Error> {
        let Some((listen, sleep)) = self.duty_cycle() else { return Ok(false) };
        let busy = &mut self.pins.busy;
        let turn = async {
            busy.wait_for_high().await?;
            busy.wait_for_low().await
        };
        // After something like a preamble a window lasts for up to 3 * listen + sleep.
        let result = match select(turn, self.delay.delay_us(4 * (listen + sleep))).await {
            Either::First(level) => level.map(|()| true).map_err(|_| Error::Bus),
            Either::Second(()) => Ok(false),
        };
        self.outcome(result)
    }

    /// Whether it receives at this moment.
    pub(crate) async fn receives(&mut self) -> Result<bool, Error> {
        Ok(mode(self.irq().await?.0) == MODE_RX)
    }

    /// Switch the radio off. The next call that needs it switches it on again.
    pub fn off(&mut self) -> Result<(), Error> {
        self.ready = false;
        // Low as well, or the pin would feed the unpowered chip.
        self.pins.reset.set_low().map_err(|_| Error::Bus)?;
        self.pins.power.set_low().map_err(|_| Error::Bus)
    }

    // ---- Receiving ----

    /// Receive and sleep times in microseconds, or `None` for continuous listening.
    fn duty_cycle(&self) -> Option<(u32, u32)> {
        let (link, Listen::DutyCycled { shortest_preamble }) = self.channel? else { return None };
        // To be recognised, a preamble needs about 8 symbols inside one listening window. If it begins just too late
        // for that, the next window must still find 8. Waking costs the oscillator start and 1 ms.
        const NEEDED: u32 = 8;
        let symbol = link.symbol_us();
        let preamble = shortest_preamble as u32;
        let wake = self.board.tcxo.map_or(0, |t| t.start_us) + 1000;
        let sleep = (symbol * preamble.checked_sub(2 * NEEDED)?).checked_sub(wake)?;
        if sleep < 2000 {
            return None;
        }
        // Data sheet 13.1.7: once a preamble is found, the receiver stays on for 2 * listen + sleep, which must
        // cover preamble and header.
        let listen = (symbol * (preamble + 13)).saturating_sub(sleep).div_ceil(2).max(symbol * (NEEDED + 1));
        Some((listen, sleep))
    }

    async fn start_receiver(&mut self, cycle: Option<(u32, u32)>) -> Result<(), Error> {
        self.cycling = cycle.is_some();
        let (bytes, len) = receive_command(cycle);
        self.command(&bytes[..len]).await
    }

    /// Set the chip to the chosen channel and listen, starting from any state it can be in.
    async fn stop_and_resume(&mut self) -> Result<(), Error> {
        self.wake_to_standby().await?;
        let Some((link, how)) = self.channel else { return Ok(()) };
        // Erratum 15.4: receiving with standard polarity needs bit 2 set. It is after a reset, and nothing here clears it.
        let mut polarity = [0];
        self.read_register(reg::IQ_POLARITY, &mut polarity).await?;
        if polarity[0] & 0x04 == 0 {
            self.ready = false;
            return Err(Error::Fault(0));
        }
        // Steps of 32 MHz / 2^25.
        let [f1, f2, f3, f4] = (((link.frequency_hz as u64) << 25) / 32_000_000).to_be_bytes()[4..] else {
            return Err(Error::Frequency);
        };
        let (sf, cr) = (link.spreading as u8, link.coding as u8 - 4);
        let [s1, s2] = link.sync_word.to_be_bytes();
        let [a1, a2] = reg::SYNC_WORD.to_be_bytes();
        let [g1, g2] = reg::RX_GAIN.to_be_bytes();
        let boosted = how == Listen::Continuous { boosted: true };
        let cycle = self.duty_cycle();
        let (receive, len) = receive_command(cycle);
        self.cycling = cycle.is_some();
        self.commands(&[
            // What the last way of listening left behind says nothing about this one.
            &[op::CLEAR_ERRORS, 0, 0],
            &[op::PACKET_TYPE, 0x01],
            &[op::FREQUENCY, f1, f2, f3, f4],
            &[op::MODULATION, sf, link.bandwidth.code(), cr, link.low_data_rate() as u8],
            &packet_params(&link, MAX_PACKET as u8),
            &[op::WRITE_REGISTER, a1, a2, s1, s2],
            &[op::WRITE_REGISTER, g1, g2, if boosted { 0x96 } else { 0x94 }],
            &[op::CLEAR_IRQ, 0xFF, 0xFF],
            &receive[..len],
        ])
        .await
    }

    pub(crate) async fn level_now(&mut self) -> Result<i16, Error> {
        let mut level = [0];
        self.query(&[op::RSSI, 0], &mut level).await?;
        Ok(-(level[0] as i16) / 2)
    }

    // ---- Starting and recovering ----

    /// Make sure the chip runs and has our settings.
    async fn ready(&mut self) -> Result<(), Error> {
        if self.ready {
            return Ok(());
        }
        // The reset pin first. If that is not enough, take the supply away.
        let mut result = self.start_up().await;
        if result.is_err() {
            self.pins.power.set_low().map_err(|_| Error::Bus)?;
            self.delay.delay_ms(50).await;
            result = self.start_up().await;
        }
        self.ready = result.is_ok();
        self.statistics.starts = self.statistics.starts.wrapping_add(1);
        result
    }

    /// On, and in standby as after every reset.
    async fn reset(&mut self) -> Result<(), Error> {
        self.cycling = false;
        self.pins.power.set_high().map_err(|_| Error::Bus)?;
        self.pins.reset.set_low().map_err(|_| Error::Bus)?;
        // 100 us are enough for a reset; the rest is for the supply to settle after a power cycle.
        self.delay.delay_ms(5).await;
        self.pins.reset.set_high().map_err(|_| Error::Bus)?;
        self.delay.delay_ms(5).await;
        self.idle().await
    }

    async fn start_up(&mut self) -> Result<(), Error> {
        self.reset().await?;
        self.command(&[op::STANDBY, 0x00]).await?;

        // Is this an SX1262 at all, and can it be written to? The sync word has a known value after reset.
        let mut sync = [0; 2];
        self.read_register(reg::SYNC_WORD, &mut sync).await?;
        if sync != [0x14, 0x24] {
            return Err(Error::Fault(0));
        }
        // With a TCXO the first start of the oscillator always reports a failure (data sheet 13.3.6).
        let tcxo = self.board.tcxo.map(|t| {
            let [_, t1, t2, t3] = steps(t.start_us).to_be_bytes();
            [op::TCXO, t.voltage, t1, t2, t3]
        });
        let band = self.channel.and_then(|(link, _)| image_band(link.frequency_hz));
        let image = band.map(|[from, to]| [op::CALIBRATE_IMAGE, from, to]);
        self.commands(&[
            tcxo.as_ref().map_or(&[], |t| t),
            &[op::CLEAR_ERRORS, 0, 0],
            &[op::REGULATOR, self.board.dcdc as u8],
            &[op::CALIBRATE, 0x7F],
            image.as_ref().map_or(&[], |i| i),
        ])
        .await?;
        let errors = self.device_errors().await?;
        if errors != 0 {
            return Err(Error::Fault(errors));
        }
        let [u1, u2] = irq::USED.to_be_bytes();
        let [w1, w2] = irq::WAKING.to_be_bytes();
        let [r1, r2] = reg::RETENTION.to_be_bytes();
        self.commands(&[
            &[op::DIO2_SWITCH, self.board.dio2_switch as u8],
            &[op::PACKET_TYPE, 0x01],
            &[op::BUFFER_BASE, 0, 0],
            // After sending or detecting: standby on the RC oscillator.
            &[op::FALLBACK, 0x20],
            &[op::DIO_IRQ, u1, u2, w1, w2, 0, 0, 0, 0],
            // Keep the receiver gain through the sleep of the duty cycle (data sheet 9.6).
            &[op::WRITE_REGISTER, r1, r2, 0x01, 0x08, 0xAC],
        ])
        .await?;
        self.stop_and_resume().await
    }

    async fn device_errors(&mut self) -> Result<u16, Error> {
        let mut errors = [0; 2];
        self.query(&[op::GET_ERRORS, 0], &mut errors).await?;
        Ok(u16::from_be_bytes(errors))
    }

    /// From receiving, sleeping between two listening windows, or standby, to standby.
    async fn wake_to_standby(&mut self) -> Result<(), Error> {
        let was_cycling = self.cycling;
        if was_cycling {
            // Selecting a sleeping chip wakes it, and swallows the command. Whether it sleeps can change at any moment.
            let woken = self.spi.write(&[op::STATUS, 0]).await.map_err(|_| Error::Bus);
            self.outcome(woken)?;
            self.delay.delay_us(10).await;
        }
        // Erratum 15.3: a receive timer left running would end the next reception early.
        let [r1, r2] = reg::RTC_CONTROL.to_be_bytes();
        let timer: &[u8] = if was_cycling { &[op::WRITE_REGISTER, r1, r2, 0x00] } else { &[] };
        self.commands(&[&[op::STANDBY, 0x00], timer]).await?;
        self.cycling = false;
        if was_cycling {
            self.change_register(reg::EVENT_MASK, !0, 0x02).await?;
        }
        Ok(())
    }

    // ---- Talking to the chip ----

    fn outcome<T>(&mut self, result: Result<T, Error>) -> Result<T, Error> {
        if result.is_err() {
            self.ready = false;
        }
        result
    }

    fn asleep(&mut self) -> Result<bool, Error> {
        let busy = self.pins.busy.is_high().map_err(|_| Error::Bus);
        self.outcome(busy)
    }

    async fn idle(&mut self) -> Result<(), Error> {
        let result = match select(self.pins.busy.wait_for_low(), self.delay.delay_ms(BUSY_LIMIT_MS)).await {
            Either::First(level) => level.map_err(|_| Error::Bus),
            Either::Second(()) => Err(Error::Hung),
        };
        self.outcome(result)
    }

    async fn command(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.commands(&[bytes]).await
    }

    /// One after the other, without those that are empty. Each place that waits for the chip costs some 100 bytes of
    /// the firmware, so there is one for all of a list.
    async fn commands(&mut self, all: &[&[u8]]) -> Result<(), Error> {
        for bytes in all.iter().filter(|b| !b.is_empty()) {
            self.query(bytes, &mut []).await?;
        }
        Ok(())
    }

    /// The same for questions, each with the place for its answer.
    async fn queries(&mut self, all: &mut [(&[u8], &mut [u8])]) -> Result<(), Error> {
        for (bytes, answer) in all {
            self.query(bytes, answer).await?;
        }
        Ok(())
    }

    async fn query(&mut self, bytes: &[u8], answer: &mut [u8]) -> Result<(), Error> {
        self.idle().await?;
        let parts = if answer.is_empty() { 1 } else { 2 };
        let mut all = [Operation::Write(bytes), Operation::Read(answer)];
        let result = self.spi.transaction(&mut all[..parts]).await;
        self.outcome(result.map_err(|_| Error::Bus))
    }

    async fn irq(&mut self) -> Result<(u8, u16), Error> {
        let mut answer = [0; 3];
        self.query(&[op::GET_IRQ], &mut answer).await?;
        // A chip that was just falling asleep does not answer, and the lines read as all zeros or ones.
        let valid = (2..=6).contains(&mode(answer[0]));
        Ok((answer[0], if valid { u16::from_be_bytes([answer[1], answer[2]]) } else { 0 }))
    }

    async fn clear_irq(&mut self, flags: u16) -> Result<(), Error> {
        let [a, b] = flags.to_be_bytes();
        self.command(&[op::CLEAR_IRQ, a, b]).await
    }

    async fn read_register(&mut self, at: u16, answer: &mut [u8]) -> Result<(), Error> {
        let [a, b] = at.to_be_bytes();
        self.query(&[op::READ_REGISTER, a, b, 0], answer).await
    }

    async fn write_register(&mut self, at: u16, value: u8) -> Result<(), Error> {
        let [a, b] = at.to_be_bytes();
        self.command(&[op::WRITE_REGISTER, a, b, value]).await
    }

    async fn change_register(&mut self, at: u16, keep: u8, set: u8) -> Result<(), Error> {
        let mut value = [0];
        self.read_register(at, &mut value).await?;
        self.write_register(at, value[0] & keep | set).await
    }
}

/// Listening without an end, or in turns with sleep: the command, and how long it is.
fn receive_command(cycle: Option<(u32, u32)>) -> ([u8; 7], usize) {
    let Some((listen, sleep)) = cycle else { return ([op::RX, 0xFF, 0xFF, 0xFF, 0, 0, 0], 4) };
    let [_, l1, l2, l3] = steps(listen).to_be_bytes();
    let [_, s1, s2, s3] = steps(sleep).to_be_bytes();
    ([op::RX_DUTY_CYCLE, l1, l2, l3, s1, s2, s3], 7)
}

fn packet_params(link: &Link, len: u8) -> [u8; 7] {
    let [p1, p2] = link.preamble.to_be_bytes();
    // Explicit header, CRC on, standard polarity.
    [op::PACKET_PARAMS, p1, p2, 0x00, len, 0x01, 0x00]
}

fn mode(status: u8) -> u8 {
    status >> 4 & 7
}

/// Microseconds in the chip's timer steps of 15.625 us, limited to its 24 bits. The top value means "for ever".
fn steps(us: u32) -> u32 {
    (us as u64 * 8 / 125).min(0xFF_FFFE) as u32
}

/// Frequencies for the image calibration, data sheet table 9-2.
fn image_band(hz: u32) -> Option<[u8; 2]> {
    Some(match hz / 1_000_000 {
        430..=440 => [0x6B, 0x6F],
        470..=510 => [0x75, 0x81],
        779..=787 => [0xC1, 0xC5],
        863..=870 => [0xD7, 0xDB],
        902..=928 => [0xE1, 0xE9],
        _ => return None,
    })
}
