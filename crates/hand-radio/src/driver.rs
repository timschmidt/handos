use embassy_futures::select::{Either, select};
use embedded_hal::digital::{InputPin, OutputPin};
use embedded_hal_async::delay::DelayNs;
use embedded_hal_async::digital::Wait;
use embedded_hal_async::spi::{Operation, SpiDevice};

use crate::airtime::{Airtime, Hold, Record};
use crate::lora::{Bandwidth, Link, Spreading};
use crate::region::{AntennaFitted, Grant, Refusal, Region, Rule};

pub const MAX_PACKET: usize = 255;

/// Commands, data sheet chapter 13. Missing on purpose: SetTxContinuousWave (0xD1), SetTxInfinitePreamble (0xD2).
mod op {
    pub const CLEAR_IRQ: u8 = 0x02;
    pub const CLEAR_ERRORS: u8 = 0x07;
    pub const DIO_IRQ: u8 = 0x08;
    pub const WRITE_REGISTER: u8 = 0x0D;
    pub const WRITE_BUFFER: u8 = 0x0E;
    pub const GET_IRQ: u8 = 0x12;
    pub const RX_BUFFER_STATUS: u8 = 0x13;
    pub const PACKET_STATUS: u8 = 0x14;
    pub const RSSI: u8 = 0x15;
    pub const GET_ERRORS: u8 = 0x17;
    pub const READ_REGISTER: u8 = 0x1D;
    pub const READ_BUFFER: u8 = 0x1E;
    pub const STANDBY: u8 = 0x80;
    pub const RX: u8 = 0x82;
    pub const TX: u8 = 0x83;
    pub const FREQUENCY: u8 = 0x86;
    pub const CAD_PARAMS: u8 = 0x88;
    pub const CALIBRATE: u8 = 0x89;
    pub const PACKET_TYPE: u8 = 0x8A;
    pub const MODULATION: u8 = 0x8B;
    pub const PACKET_PARAMS: u8 = 0x8C;
    pub const TX_PARAMS: u8 = 0x8E;
    pub const BUFFER_BASE: u8 = 0x8F;
    pub const FALLBACK: u8 = 0x93;
    pub const RX_DUTY_CYCLE: u8 = 0x94;
    pub const PA_CONFIG: u8 = 0x95;
    pub const REGULATOR: u8 = 0x96;
    pub const TCXO: u8 = 0x97;
    pub const CALIBRATE_IMAGE: u8 = 0x98;
    pub const DIO2_SWITCH: u8 = 0x9D;
    pub const STATUS: u8 = 0xC0;
    pub const CAD: u8 = 0xC5;
}

mod reg {
    pub const RETENTION: u16 = 0x029F;
    pub const IQ_POLARITY: u16 = 0x0736;
    pub const SYNC_WORD: u16 = 0x0740;
    pub const HEADER_CRC: u16 = 0x076B;
    pub const TX_MODULATION: u16 = 0x0889;
    pub const RX_GAIN: u16 = 0x08AC;
    pub const TX_CLAMP: u16 = 0x08D8;
    pub const CURRENT_LIMIT: u16 = 0x08E7;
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
/// Our own limit, not a rule: nothing a messenger sends justifies holding a shared channel for longer.
const MAX_AIRTIME_US: u32 = 20_000_000;
/// Above this level something else is using the channel, even if it is not LoRa.
const CHANNEL_USED_DBM: i16 = -80;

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
pub enum SendError {
    /// The radio is in receive-only mode, which is the normal state.
    ReceiveOnly,
    /// [`Radio::listen`] has not set a channel yet.
    NoChannel,
    Refused(Refusal),
    Airtime(Hold),
    /// Somebody else is sending, or a packet waits to be read. Try again after a random time.
    Busy,
    /// Empty, longer than [`MAX_PACKET`], or on the air for more than 20 s.
    Length,
    Radio(Error),
}

impl From<Error> for SendError {
    fn from(e: Error) -> Self {
        Self::Radio(e)
    }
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
pub struct Sent {
    pub airtime_us: u32,
    pub power_dbm: i8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Good,
    /// The chip had lost its settings or stopped listening, and was started again.
    Restarted,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Statistics {
    pub received: u32,
    /// Packets with a wrong checksum, or without one.
    pub damaged: u32,
    pub sent: u32,
    /// Times the chip was started. More than one, without calls of [`Radio::off`], means it had to be recovered.
    pub starts: u32,
}

/// Exists only while transmitting is enabled.
struct Permit {
    region: Region,
    antenna: AntennaFitted,
    airtime: Airtime,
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
    permit: Option<Permit>,
    statistics: Statistics,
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
    /// A radio in receive-only mode. The chip is not touched until the first call that needs it.
    pub fn new(spi: SPI, pins: Pins<RST, BUSY, DIO1, PWR>, delay: D, board: Board) -> Self {
        let statistics = Statistics { received: 0, damaged: 0, sent: 0, starts: 0 };
        Self { spi, pins, delay, board, channel: None, ready: false, cycling: false, permit: None, statistics }
    }

    /// Leave receive-only mode. This is the only way to do so, and it does not outlive the `Radio`.
    pub fn enable_transmit(&mut self, region: Region, antenna: AntennaFitted, airtime: Airtime) {
        self.permit = Some(Permit { region, antenna, airtime });
    }

    /// Back to receive-only. Returns the airtime account, which must be kept for the next time.
    pub fn disable_transmit(&mut self) -> Option<Airtime> {
        self.permit.take().map(|p| p.airtime)
    }

    pub fn can_transmit(&self) -> bool {
        self.permit.is_some()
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
        if flags & irq::RX_DONE == 0 {
            if self.cycling && mode(status) != MODE_RX {
                // It fell asleep at this moment, and our question ended the cycle.
                self.stop_and_resume().await?;
            }
            return Ok(None);
        }
        let mut packet = None;
        let mut header = [0];
        self.read_register(reg::HEADER_CRC, &mut header).await?;
        // A sender without checksum cannot be told from a damaged header, so its packets are not trusted.
        if flags & (irq::CRC_ERROR | irq::HEADER_ERROR) == 0 && header[0] & 0x10 != 0 {
            let mut place = [0; 2];
            self.query(&[op::RX_BUFFER_STATUS, 0], &mut place).await?;
            let mut level = [0; 3];
            self.query(&[op::PACKET_STATUS, 0], &mut level).await?;
            let [len, start] = place;
            self.query(&[op::READ_BUFFER, start, 0], &mut buf[..len as usize]).await?;
            let snr = level[1] as i8;
            packet = Some(Received { len, rssi_dbm: -(level[0] as i16) / 2, snr_quarter_db: snr });
            self.statistics.received = self.statistics.received.wrapping_add(1);
        } else {
            self.statistics.damaged = self.statistics.damaged.wrapping_add(1);
        }
        self.clear_irq(flags).await?;
        if self.cycling {
            // The chip ends the cycle when it has received something.
            self.stop_and_resume().await?;
        }
        Ok(packet)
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

    /// Is a LoRa signal with our settings on the air? Interrupts listening for a few symbols.
    pub async fn channel_active(&mut self) -> Result<bool, Error> {
        self.ready().await?;
        let Some((link, _)) = self.channel else { return Err(Error::Frequency) };
        self.wake_to_standby().await?;
        let active = self.detect(&link).await?;
        self.stop_and_resume().await?;
        Ok(active)
    }

    /// Call this every minute or so. It finds a chip that has silently stopped or lost its settings, and restarts it.
    pub async fn check(&mut self) -> Result<Health, Error> {
        self.ready().await?;
        let before = self.statistics.starts;
        if let Some((link, _)) = self.channel {
            let cycling = self.cycling;
            if cycling {
                self.wake_to_standby().await?;
            }
            let mut status = [0];
            self.query(&[op::STATUS], &mut status).await?;
            let mut sync = [0; 2];
            self.read_register(reg::SYNC_WORD, &mut sync).await?;
            let listening = cycling || mode(status[0]) == MODE_RX;
            if !listening || sync != link.sync_word.to_be_bytes() || self.device_errors().await? != 0 {
                self.ready = false;
                self.ready().await?;
            } else if cycling {
                self.stop_and_resume().await?;
            } else {
                // A header without an end would make the channel look busy for ever.
                let (_, flags) = self.irq().await?;
                if flags & (irq::HEADER_VALID | irq::RX_DONE) == irq::HEADER_VALID {
                    self.clear_irq(irq::HEADER_VALID).await?;
                }
            }
        }
        Ok(if self.statistics.starts == before { Health::Good } else { Health::Restarted })
    }

    /// Switch the radio off. The next call that needs it switches it on again.
    pub async fn off(&mut self) -> Result<(), Error> {
        self.ready = false;
        // Low as well, or the pin would feed the unpowered chip.
        self.pins.reset.set_low().map_err(|_| Error::Bus)?;
        self.pins.power.set_low().map_err(|_| Error::Bus)
    }

    // ---- Transmitting ----

    /// What one packet of this length costs, if it may be sent at all.
    fn price(&self, len: usize, wish_dbm: i8) -> Result<(Link, Grant, u32), SendError> {
        let permit = self.permit.as_ref().ok_or(SendError::ReceiveOnly)?;
        let (link, _) = self.channel.ok_or(SendError::NoChannel)?;
        if len == 0 || len > MAX_PACKET {
            return Err(SendError::Length);
        }
        let grant = permit.region.grant(&link, permit.antenna, wish_dbm).map_err(SendError::Refused)?;
        let us = link.airtime_us(len);
        if us > MAX_AIRTIME_US {
            return Err(SendError::Length);
        }
        Ok((link, grant, us))
    }

    /// A record to store after [`Hold::StoreFirst`]. `None` if nothing needs to be stored for such a packet.
    pub fn airtime_record(&mut self, len: usize, now_ms: u64) -> Option<Record> {
        let (_, grant, us) = self.price(len, 0).ok()?;
        let Rule::Eu(band) = grant.rule else { return None };
        Some(self.permit.as_mut()?.airtime.record(band, us.div_ceil(1000), now_ms))
    }

    /// The record is safely stored.
    pub fn airtime_stored(&mut self, record: &Record) {
        if let Some(permit) = &mut self.permit {
            permit.airtime.stored(record);
        }
    }

    /// Send one packet if the region allows it and the channel is free. Listens first, always.
    ///
    /// `wish_dbm` is reduced to what is allowed. `now_ms` is a clock that never runs backwards. Let this future run to
    /// its end; if it is dropped, the next call resets the chip.
    pub async fn send(&mut self, data: &[u8], wish_dbm: i8, now_ms: u64) -> Result<Sent, SendError> {
        let (link, grant, us) = self.price(data.len(), wish_dbm)?;
        if let Rule::Eu(band) = grant.rule {
            let permit = self.permit.as_mut().ok_or(SendError::ReceiveOnly)?;
            permit.airtime.check(band, us.div_ceil(1000), now_ms).map_err(SendError::Airtime)?;
        }
        self.ready().await?;
        if self.receiving().await? {
            return Err(SendError::Busy);
        }
        self.wake_to_standby().await?;
        if self.detect(&link).await? {
            self.stop_and_resume().await?;
            return Err(SendError::Busy);
        }
        self.transmit(data, &link, grant, us).await?;
        // The packet is out, whatever happens now. If this fails, the next call starts the chip again.
        let _ = self.stop_and_resume().await;
        self.statistics.sent = self.statistics.sent.wrapping_add(1);
        Ok(Sent { airtime_us: us, power_dbm: grant.power_dbm })
    }

    /// The only place that starts the transmitter.
    async fn transmit(&mut self, data: &[u8], link: &Link, grant: Grant, us: u32) -> Result<(), SendError> {
        // SX1262 at up to +22 dBm, table 13-21.
        self.command(&[op::PA_CONFIG, 0x04, 0x07, 0x00, 0x01]).await?;
        self.write_register(reg::CURRENT_LIMIT, &[0x38]).await?;
        // 200 us ramp keeps the edges of the signal inside its channel.
        self.command(&[op::TX_PARAMS, grant.power_dbm as u8, 0x04]).await?;
        // Erratum 15.1: signal quality at 500 kHz.
        let keep = if link.bandwidth == Bandwidth::Khz500 { 0 } else { 0x04 };
        self.change_register(reg::TX_MODULATION, !0x04, keep).await?;
        self.packet_params(link, data.len() as u8).await?;
        self.idle().await?;
        let sent = self.spi.transaction(&mut [Operation::Write(&[op::WRITE_BUFFER, 0]), Operation::Write(data)]).await;
        self.outcome(sent.map_err(|_| Error::Bus))?;
        self.clear_irq(!0).await?;

        // Taken from the account first: a crash from here on may cost airtime, but never hides any.
        let permit = self.permit.as_mut().ok_or(SendError::ReceiveOnly)?;
        if let Rule::Eu(band) = grant.rule {
            permit.airtime.spend(band, us.div_ceil(1000));
        }
        // The chip stops by itself a little after the packet should be over. Until the end is seen, its state counts as
        // unknown, so that a dropped future leads to a reset.
        let limit = steps(us + us / 8 + 20_000).to_be_bytes();
        let start = [op::TX, limit[1], limit[2], limit[3]];
        self.ready = false;
        self.command(&start).await?;
        let limit_us = us + us / 4 + 50_000;
        match select(self.pins.dio1.wait_for_high(), self.delay.delay_us(limit_us)).await {
            Either::First(Ok(())) => self.ready = true,
            Either::First(Err(_)) => return Err(Error::Bus.into()),
            Either::Second(()) => return Err(self.abandon().await.into()),
        }
        let (_, flags) = self.irq().await?;
        if flags & irq::TX_DONE == 0 {
            return Err(self.abandon().await.into());
        }
        self.clear_irq(!0).await?;
        Ok(())
    }

    /// Something went wrong with the transmitter running: reset at once instead of at the next call.
    async fn abandon(&mut self) -> Error {
        self.ready = false;
        self.ready().await.err().unwrap_or(Error::Hung)
    }

    /// Is a packet coming in or waiting to be read, or is the channel loud?
    async fn receiving(&mut self) -> Result<bool, Error> {
        if self.cycling && self.asleep()? {
            return Ok(false);
        }
        let (status, flags) = self.irq().await?;
        if mode(status) != MODE_RX && flags & irq::RX_DONE == 0 {
            // Just fell asleep.
            return Ok(false);
        }
        if flags & (irq::RX_DONE | irq::HEADER_VALID) != 0 {
            return Ok(true);
        }
        if flags & irq::PREAMBLE != 0 {
            // Noise can look like a preamble. Clear the mark: if it is back at the next try, it is a new one.
            self.clear_irq(flags).await?;
            return Ok(true);
        }
        Ok(self.level_now().await? > CHANNEL_USED_DBM)
    }

    /// Channel activity detection, from standby and back to standby.
    async fn detect(&mut self, link: &Link) -> Result<bool, Error> {
        // Four symbols. Peak values are those Semtech gives for 125 kHz in AN1200.48.
        let peak = match link.spreading {
            Spreading::Sf5 | Spreading::Sf6 | Spreading::Sf7 | Spreading::Sf8 => 22,
            Spreading::Sf9 => 24,
            Spreading::Sf10 => 25,
            Spreading::Sf11 => 26,
            Spreading::Sf12 => 30,
        };
        self.clear_irq(!0).await?;
        self.command(&[op::CAD_PARAMS, 0x02, peak, 10, 0, 0, 0, 0]).await?;
        self.command(&[op::CAD]).await?;
        let limit_us = link.symbol_us() * 16 + 20_000;
        match select(self.pins.dio1.wait_for_high(), self.delay.delay_us(limit_us)).await {
            Either::First(Ok(())) => {}
            Either::First(Err(_)) => return self.outcome(Err(Error::Bus)),
            Either::Second(()) => return self.outcome(Err(Error::Hung)),
        }
        let (_, flags) = self.irq().await?;
        self.clear_irq(!0).await?;
        Ok(flags & irq::CAD_DETECTED != 0)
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
        match cycle {
            None => self.command(&[op::RX, 0xFF, 0xFF, 0xFF]).await,
            Some((listen, sleep)) => {
                let [_, l1, l2, l3] = steps(listen).to_be_bytes();
                let [_, s1, s2, s3] = steps(sleep).to_be_bytes();
                self.command(&[op::RX_DUTY_CYCLE, l1, l2, l3, s1, s2, s3]).await
            }
        }
    }

    /// Set the chip to the chosen channel and listen, starting from any state it can be in.
    async fn stop_and_resume(&mut self) -> Result<(), Error> {
        self.wake_to_standby().await?;
        let Some((link, how)) = self.channel else { return Ok(()) };
        self.command(&[op::PACKET_TYPE, 0x01]).await?;
        // Steps of 32 MHz / 2^25.
        let [f1, f2, f3, f4] = (((link.frequency_hz as u64) << 25) / 32_000_000).to_be_bytes()[4..] else {
            return Err(Error::Frequency);
        };
        self.command(&[op::FREQUENCY, f1, f2, f3, f4]).await?;
        let (sf, cr) = (link.spreading as u8, link.coding as u8 - 4);
        self.command(&[op::MODULATION, sf, link.bandwidth.code(), cr, link.low_data_rate() as u8]).await?;
        self.packet_params(&link, MAX_PACKET as u8).await?;
        self.write_register(reg::SYNC_WORD, &link.sync_word.to_be_bytes()).await?;
        // Erratum 15.4: receiving with standard polarity needs bit 2 set.
        self.change_register(reg::IQ_POLARITY, !0, 0x04).await?;
        let boosted = how == Listen::Continuous { boosted: true };
        self.write_register(reg::RX_GAIN, &[if boosted { 0x96 } else { 0x94 }]).await?;
        self.clear_irq(!0).await?;
        self.start_receiver(self.duty_cycle()).await
    }

    async fn packet_params(&mut self, link: &Link, len: u8) -> Result<(), Error> {
        let [p1, p2] = link.preamble.to_be_bytes();
        // Explicit header, CRC on, standard polarity.
        self.command(&[op::PACKET_PARAMS, p1, p2, 0x00, len, 0x01, 0x00]).await
    }

    async fn level_now(&mut self) -> Result<i16, Error> {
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

    async fn start_up(&mut self) -> Result<(), Error> {
        self.cycling = false;
        self.pins.power.set_high().map_err(|_| Error::Bus)?;
        self.pins.reset.set_low().map_err(|_| Error::Bus)?;
        // 100 us are enough for a reset; the rest is for the supply to settle after a power cycle.
        self.delay.delay_ms(5).await;
        self.pins.reset.set_high().map_err(|_| Error::Bus)?;
        self.delay.delay_ms(5).await;
        self.command(&[op::STANDBY, 0x00]).await?;

        // Is this an SX1262 at all, and can it be written to? The sync word has a known value after reset.
        let mut sync = [0; 2];
        self.read_register(reg::SYNC_WORD, &mut sync).await?;
        if sync != [0x14, 0x24] {
            return Err(Error::Fault(0));
        }
        if let Some(tcxo) = self.board.tcxo {
            let [_, t1, t2, t3] = steps(tcxo.start_us).to_be_bytes();
            self.command(&[op::TCXO, tcxo.voltage, t1, t2, t3]).await?;
        }
        // With a TCXO the first start of the oscillator always reports a failure (data sheet 13.3.6).
        self.command(&[op::CLEAR_ERRORS, 0, 0]).await?;
        self.command(&[op::REGULATOR, self.board.dcdc as u8]).await?;
        self.command(&[op::CALIBRATE, 0x7F]).await?;
        if let Some((link, _)) = self.channel
            && let Some([from, to]) = image_band(link.frequency_hz)
        {
            self.command(&[op::CALIBRATE_IMAGE, from, to]).await?;
        }
        let errors = self.device_errors().await?;
        if errors != 0 {
            return Err(Error::Fault(errors));
        }
        self.command(&[op::DIO2_SWITCH, self.board.dio2_switch as u8]).await?;
        self.command(&[op::PACKET_TYPE, 0x01]).await?;
        self.command(&[op::BUFFER_BASE, 0, 0]).await?;
        // After sending or detecting: standby on the RC oscillator.
        self.command(&[op::FALLBACK, 0x20]).await?;
        let [u1, u2] = irq::USED.to_be_bytes();
        let [w1, w2] = irq::WAKING.to_be_bytes();
        self.command(&[op::DIO_IRQ, u1, u2, w1, w2, 0, 0, 0, 0]).await?;
        // Erratum 15.2: a mismatched antenna must not trip the amplifier's protection too early.
        self.change_register(reg::TX_CLAMP, !0, 0x1E).await?;
        // Keep the receiver gain through the sleep of the duty cycle (data sheet 9.6).
        self.write_register(reg::RETENTION, &[0x01, 0x08, 0xAC]).await?;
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
        self.command(&[op::STANDBY, 0x00]).await?;
        self.cycling = false;
        if was_cycling {
            // Erratum 15.3: a receive timer left running would end the next reception early.
            self.write_register(reg::RTC_CONTROL, &[0x00]).await?;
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
        self.idle().await?;
        let result = self.spi.write(bytes).await.map_err(|_| Error::Bus);
        self.outcome(result)
    }

    async fn query(&mut self, bytes: &[u8], answer: &mut [u8]) -> Result<(), Error> {
        self.idle().await?;
        let result = self.spi.transaction(&mut [Operation::Write(bytes), Operation::Read(answer)]).await;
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

    async fn write_register(&mut self, at: u16, bytes: &[u8]) -> Result<(), Error> {
        let [a, b] = at.to_be_bytes();
        self.idle().await?;
        let address = [op::WRITE_REGISTER, a, b];
        let result = self.spi.transaction(&mut [Operation::Write(&address), Operation::Write(bytes)]).await;
        self.outcome(result.map_err(|_| Error::Bus))
    }

    async fn change_register(&mut self, at: u16, keep: u8, set: u8) -> Result<(), Error> {
        let mut value = [0];
        self.read_register(at, &mut value).await?;
        self.write_register(at, &[value[0] & keep | set]).await
    }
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
