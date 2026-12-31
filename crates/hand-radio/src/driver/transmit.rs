//! Everything that ends in sending, and what only serves it. The feature `transmit` brings it in; the firmware is built
//! without, see [`crate::lock`].

use embassy_futures::select::{Either, select};
use embedded_hal::digital::{InputPin, OutputPin};
use embedded_hal_async::delay::DelayNs;
use embedded_hal_async::digital::Wait;
use embedded_hal_async::spi::{Operation, SpiDevice};

use super::{Board, Error, MAX_PACKET, MODE_RX, Pins, Radio, irq, mode, packet_params, steps};
use crate::airtime::{Airtime, Hold, Record};
use crate::lora::{Bandwidth, Link, Spreading};
use crate::region::{AntennaFitted, Grant, Refusal, Region, Rule};

/// Missing on purpose: SetTxContinuousWave (0xD1), SetTxInfinitePreamble (0xD2).
mod op {
    pub const WRITE_BUFFER: u8 = 0x0E;
    pub const TX: u8 = 0x83;
    pub const CAD_PARAMS: u8 = 0x88;
    pub const TX_PARAMS: u8 = 0x8E;
    pub const PA_CONFIG: u8 = 0x95;
    pub const CAD: u8 = 0xC5;
}

mod reg {
    pub const TX_MODULATION: u16 = 0x0889;
    pub const TX_CLAMP: u16 = 0x08D8;
    pub const CURRENT_LIMIT: u16 = 0x08E7;
}

/// Our own limit, not a rule: nothing a messenger sends justifies holding a shared channel for longer.
const MAX_AIRTIME_US: u32 = 20_000_000;
/// Above this level something else is using the channel, even if it is not LoRa.
const CHANNEL_USED_DBM: i16 = -80;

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
pub struct Sent {
    pub airtime_us: u32,
    pub power_dbm: i8,
}

/// Exists only while transmitting is enabled.
pub(super) struct Permit {
    region: Region,
    antenna: AntennaFitted,
    airtime: Airtime,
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
    /// A radio that can be allowed to send. It is in receive-only mode, and the chip is not touched until the first call
    /// that needs it.
    pub fn new(spi: SPI, pins: Pins<RST, BUSY, DIO1, PWR>, delay: D, board: Board) -> Self {
        Self::with(spi, pins, delay, board)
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

    /// Is a LoRa signal with our settings on the air? Interrupts listening for a few symbols.
    pub async fn channel_active(&mut self) -> Result<bool, Error> {
        self.ready().await?;
        let Some((link, _)) = self.channel else { return Err(Error::Frequency) };
        self.wake_to_standby().await?;
        let active = self.detect(&link).await?;
        self.stop_and_resume().await?;
        Ok(active)
    }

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
        // Erratum 15.2: a mismatched antenna must not trip the amplifier's protection too early.
        self.change_register(reg::TX_CLAMP, !0, 0x1E).await?;
        // SX1262 at up to +22 dBm, table 13-21.
        self.command(&[op::PA_CONFIG, 0x04, 0x07, 0x00, 0x01]).await?;
        self.write_register(reg::CURRENT_LIMIT, 0x38).await?;
        // 200 us ramp keeps the edges of the signal inside its channel.
        self.command(&[op::TX_PARAMS, grant.power_dbm as u8, 0x04]).await?;
        // Erratum 15.1: signal quality at 500 kHz.
        let keep = if link.bandwidth == Bandwidth::Khz500 { 0 } else { 0x04 };
        self.change_register(reg::TX_MODULATION, !0x04, keep).await?;
        self.command(&packet_params(link, data.len() as u8)).await?;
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
}
