//! Works a [`Radio`] that only listens, for as long as its owner wants, and gives up on a chip that does not work.
//!
//! The firmware has one task for it. The task waits with [`Listener::wait`], which may be dropped at any time, and
//! calls one of the others when something is to be done. Those run to their end; none waits for the chip for longer
//! than some tenths of a second, and none holds the bus while it waits.

use embedded_hal::digital::{InputPin, OutputPin};
use embedded_hal_async::delay::DelayNs;
use embedded_hal_async::digital::Wait;
use embedded_hal_async::spi::SpiDevice;

use crate::driver::{Error, Listen, Look, MAX_PACKET, Radio, Received, Statistics};
use crate::lock::ListenOnly;
use crate::lora::{Bandwidth, Link};

/// So many faults in a row, and the chip is left alone until the owner switches it off and on again.
const FAULTS: u8 = 3;
/// DIO1 may call so often in a row without a packet before that counts as a fault. A line that stays high would keep
/// the processor busy for ever.
const FALSE_ALARMS: u8 = 20;
/// Between two of those.
const PAUSE_MS: u32 = 10;
/// Levels that are read on each frequency, one a millisecond.
pub const LEVELS: usize = 64;

/// What the radio does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Without a supply.
    Off,
    Listening,
    /// Without a supply too, because of this.
    GivenUp(Error),
}

/// Levels on one frequency, in dBm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Levels {
    pub least: i16,
    pub middle: i16,
    pub most: i16,
}

/// How it went, since the start of the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
    pub state: State,
    /// It sleeps between two listening windows.
    pub in_turns: bool,
    /// The chip's status byte and device errors, if it could be asked.
    pub chip: Option<(u8, u16)>,
    pub counts: Statistics,
    /// How long it has listened.
    pub ms: u64,
    pub false_alarms: u32,
    /// What the lock did not let through, see [`ListenOnly::refused`].
    pub refused: (u32, u8),
}

pub struct Listener<SPI, RST, BUSY, DIO1, PWR, D> {
    radio: Radio<ListenOnly<SPI>, RST, BUSY, DIO1, PWR, D>,
    delay: D,
    link: Link,
    how: Listen,
    state: State,
    faults: u8,
    alarms: u8,
    false_alarms: u32,
    /// How long it listened before `since`, both in milliseconds.
    before: u64,
    since: u64,
}

impl<SPI, RST, BUSY, DIO1, PWR, D> Listener<SPI, RST, BUSY, DIO1, PWR, D>
where
    SPI: SpiDevice,
    RST: OutputPin,
    BUSY: InputPin + Wait,
    DIO1: Wait,
    PWR: OutputPin,
    D: DelayNs,
{
    /// The radio stays off until [`switch`](Self::switch).
    pub fn new(radio: Radio<ListenOnly<SPI>, RST, BUSY, DIO1, PWR, D>, delay: D, link: Link, how: Listen) -> Self {
        let (state, faults, alarms, false_alarms, before, since) = (State::Off, 0, 0, 0, 0, 0);
        Self { radio, delay, link, how, state, faults, alarms, false_alarms, before, since }
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// What the owner wants, and how to listen. Off is always possible, and ends giving up. True if the state is
    /// another one now.
    pub async fn switch(&mut self, on: bool, how: Listen, now_ms: u64) -> bool {
        let was = self.state;
        match (on, was) {
            (false, State::Off) => {}
            (false, _) => {
                self.stop(State::Off, now_ms).await;
                self.faults = 0;
            }
            (true, State::GivenUp(_)) => {}
            (true, State::Listening) if self.how == how => {}
            (true, _) => {
                self.how = how;
                self.tune(now_ms).await;
            }
        }
        self.state != was
    }

    /// Waits until [`take`](Self::take) should be called; for ever if the radio is off. It may be dropped.
    pub async fn wait(&mut self) {
        if self.state != State::Listening {
            return core::future::pending().await;
        }
        // `take` finds out what an error means.
        let _ = self.radio.wait().await;
    }

    /// A packet, if one is there and whole.
    pub async fn take(&mut self, buf: &mut [u8; MAX_PACKET], now_ms: u64) -> Option<Received> {
        if self.state != State::Listening {
            return None;
        }
        let before = self.radio.statistics();
        match self.radio.read(buf).await {
            Ok(packet) => {
                if self.radio.statistics() != before {
                    // It works: one came, damaged or not.
                    (self.faults, self.alarms) = (0, 0);
                    return packet;
                }
                self.false_alarms = self.false_alarms.saturating_add(1);
                self.alarms += 1;
                if self.alarms >= FALSE_ALARMS {
                    self.alarms = 0;
                    self.fault(Error::Fault(0), now_ms).await;
                } else {
                    self.delay.delay_ms(PAUSE_MS).await;
                }
                None
            }
            Err(e) => {
                self.fault(e, now_ms).await;
                None
            }
        }
    }

    /// Every minute or so: finds a chip that has stopped.
    pub async fn check(&mut self, now_ms: u64) {
        if self.state != State::Listening {
            return;
        }
        match self.radio.check().await {
            Ok(crate::Health::Good) => self.faults = 0,
            // It was started again, and has yet to show that it works.
            Ok(crate::Health::Restarted) => self.count_fault(Error::Fault(0), now_ms).await,
            Err(e) => self.fault(e, now_ms).await,
        }
    }

    /// Switches the chip on, asks it who it is, and switches it off, without listening. A radio that was on goes on
    /// afterwards.
    pub async fn look(&mut self, now_ms: u64) -> Result<Look, Error> {
        self.pause(now_ms);
        let look = self.radio.look().await;
        self.go_on(now_ms).await;
        look
    }

    /// Listens on another frequency for a moment, in the widest channel. Call [`resume`](Self::resume) after the last
    /// one: also a radio that is off is switched on for this.
    pub async fn levels(&mut self, frequency_hz: u32, now_ms: u64) -> Result<Levels, Error> {
        self.pause(now_ms);
        let link = Link { frequency_hz, bandwidth: Bandwidth::Khz500, ..self.link };
        self.radio.listen(link, Listen::Continuous { boosted: true }).await?;
        // The oscillator starts, and the gain settles.
        self.delay.delay_ms(PAUSE_MS).await;
        let mut all = [0; LEVELS];
        for level in &mut all {
            *level = self.radio.level().await?;
            self.delay.delay_ms(1).await;
        }
        all.sort_unstable();
        Ok(Levels { least: all[0], middle: all[LEVELS / 2], most: all[LEVELS - 1] })
    }

    /// Back to what the owner wants, after [`levels`](Self::levels).
    pub async fn resume(&mut self, now_ms: u64) {
        self.go_on(now_ms).await;
    }

    pub async fn report(&mut self, now_ms: u64) -> Report {
        let is_on = self.state == State::Listening;
        let chip = if is_on { self.radio.state().await.ok() } else { None };
        let ms = self.before + if is_on { now_ms.saturating_sub(self.since) } else { 0 };
        Report {
            state: self.state,
            in_turns: is_on && self.radio.is_cycling(),
            chip,
            counts: self.radio.statistics(),
            ms,
            false_alarms: self.false_alarms,
            refused: self.radio.refused(),
        }
    }

    // ---- Inside ----

    /// The time until now counts, and nothing after it before [`go_on`](Self::go_on).
    fn pause(&mut self, now_ms: u64) {
        if self.state == State::Listening {
            self.before += now_ms.saturating_sub(self.since);
        }
        self.since = u64::MAX;
    }

    async fn go_on(&mut self, now_ms: u64) {
        if self.state == State::Listening {
            self.tune(now_ms).await;
        } else {
            // A pin that cannot be set cannot be helped.
            let _ = self.radio.off().await;
        }
    }

    async fn tune(&mut self, now_ms: u64) {
        let was_on = self.state == State::Listening && self.since != u64::MAX;
        match self.radio.listen(self.link, self.how).await {
            Ok(()) => {
                if !was_on {
                    self.since = now_ms;
                }
                self.state = State::Listening;
            }
            Err(e) => self.stop(State::GivenUp(e), now_ms).await,
        }
    }

    /// The driver has already tried a reset and a new start of the supply. One more time, and not for ever.
    async fn fault(&mut self, e: Error, now_ms: u64) {
        self.count_fault(e, now_ms).await;
        if self.state == State::Listening {
            self.tune(now_ms).await;
        }
    }

    async fn count_fault(&mut self, e: Error, now_ms: u64) {
        self.faults += 1;
        if self.faults >= FAULTS {
            self.stop(State::GivenUp(e), now_ms).await;
        }
    }

    async fn stop(&mut self, state: State, now_ms: u64) {
        if self.state == State::Listening {
            self.before += now_ms.saturating_sub(self.since);
        }
        self.state = state;
        let _ = self.radio.off().await;
    }
}
