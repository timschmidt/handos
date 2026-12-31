//! Works a [`Radio`] that only listens, for as long as its owner wants, and gives up on a chip that does not work.
//!
//! The firmware has one task for it. In each round the task calls [`Listener::switch`], which does whatever is due to
//! the chip, waits with [`Listener::wait`], which may be dropped at any time, and calls one of the others when
//! something is to be done. All but `wait` run to their end; none waits for the chip for longer than some tenths of a
//! second, and none holds the bus while it waits.
//!
//! One place that tunes the chip, instead of one after each thing that can happen, saves some KB of the firmware.

use embedded_hal::digital::{InputPin, OutputPin};
use embedded_hal_async::delay::DelayNs;
use embedded_hal_async::digital::Wait;
use embedded_hal_async::spi::SpiDevice;

use crate::driver::{Error, Listen, Look, MAX_PACKET, Radio, Received, Statistics};
use crate::lock::ListenOnly;
use crate::lora::Link;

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
    /// The chip's status byte and device errors at the last [`Listener::check`].
    pub chip: (u8, u16),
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
    /// The chip does what `state` and `how` say. If not, the next [`switch`](Self::switch) sees to it.
    settled: bool,
    /// How long it listened before `since`, both in milliseconds. `None`: it does not listen to the mesh.
    before: u64,
    since: Option<u64>,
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
        let (state, settled) = (State::Off, true);
        Self { radio, delay, link, how, state, settled, faults: 0, alarms: 0, false_alarms: 0, before: 0, since: None }
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// What the owner wants, and how to listen. Off is always possible, and ends giving up. Call it before each
    /// [`wait`](Self::wait): it also brings the chip back after a fault or a measurement. True if the state is another
    /// one now.
    pub async fn switch(&mut self, on: bool, how: Listen, now_ms: u64) -> bool {
        let was = self.state;
        if !on {
            (self.state, self.faults) = (State::Off, 0);
        }
        if self.how != how {
            // What went wrong with one way of listening does not count against the other.
            (self.faults, self.alarms) = (0, 0);
        }
        self.settled &= self.state == was && (self.how == how || was != State::Listening);
        self.how = how;
        let listens = on && !matches!(was, State::GivenUp(_));
        if listens && !(self.settled && was == State::Listening) {
            self.state = match self.radio.listen(self.link, how).await {
                Ok(()) => State::Listening,
                Err(e) => State::GivenUp(e),
            };
            self.settled = self.state == State::Listening;
        }
        if self.state == State::Listening {
            self.since.get_or_insert(now_ms);
        } else {
            self.pause(now_ms);
        }
        if !self.settled {
            // A pin that cannot be set cannot be helped.
            let _ = self.radio.off();
            self.settled = true;
        }
        self.state != was
    }

    /// Waits until [`take`](Self::take) should be called; for ever if the radio is off. It may be dropped.
    pub async fn wait(&mut self) {
        if !self.listens() {
            return core::future::pending().await;
        }
        // `take` finds out what an error means.
        let _ = self.radio.wait().await;
    }

    /// A packet, if one is there and whole.
    pub async fn take(&mut self, buf: &mut [u8; MAX_PACKET]) -> Option<Received> {
        if !self.listens() {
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
                    self.fault(Error::Fault(0));
                } else {
                    self.delay.delay_ms(PAUSE_MS).await;
                }
                None
            }
            Err(e) => {
                self.fault(e);
                None
            }
        }
    }

    /// Every minute or so: finds a chip that has stopped.
    pub async fn check(&mut self) {
        if !self.listens() {
            return;
        }
        match self.radio.check().await {
            Ok(crate::Health::Good) => self.faults = 0,
            // It was started again, and has yet to show that it works.
            Ok(crate::Health::Restarted) => self.fault(Error::Fault(0)),
            Err(e) => self.fault(e),
        }
    }

    /// Switches the chip on, asks it who it is, and switches it off, without listening. A radio that was on goes on
    /// with the next [`switch`](Self::switch).
    pub async fn look(&mut self, now_ms: u64) -> Result<Look, Error> {
        self.pause(now_ms);
        self.settled = false;
        self.radio.look().await
    }

    /// Listens somewhere else for a moment, also with a radio that is off. The next [`switch`](Self::switch) brings back
    /// what the owner wants. In turns the levels come from eight windows, and it is a fault if there are none.
    pub async fn levels(&mut self, link: Link, how: Listen, now_ms: u64) -> Result<Levels, Error> {
        self.pause(now_ms);
        self.settled = false;
        self.radio.listen(link, how).await?;
        let turns = self.radio.is_cycling();
        let windows = if turns { 8 } else { 1 };
        // How often each was read, from 0 down to -127 dBm. To sort them would take more of the firmware.
        let mut often = [0u8; 128];
        for _ in 0..windows {
            if turns && !self.radio.window().await? {
                return Err(Error::Fault(0));
            }
            // The oscillator starts, and the gain settles.
            self.delay.delay_ms(PAUSE_MS).await;
            for _ in 0..LEVELS / windows {
                self.delay.delay_ms(1).await;
                let level = self.radio.level_now().await?;
                if let Some(n) = often.get_mut(usize::from(level.unsigned_abs())) {
                    *n += 1;
                }
            }
            // Without this the levels of a chip that slept meanwhile would look like some.
            if turns && !self.radio.receives().await? {
                return Err(Error::Fault(0));
            }
        }
        // So many are as loud or louder.
        let louder = |many: usize| {
            let mut sum = 0;
            let at = often.iter().position(|n| {
                sum += usize::from(*n);
                sum >= many
            });
            -(at.unwrap_or(0) as i16)
        };
        Ok(Levels { least: louder(LEVELS), middle: louder(LEVELS / 2), most: louder(1) })
    }

    /// The chip is not asked for this: call [`check`](Self::check) before to have it fresh.
    pub fn report(&self, now_ms: u64) -> Report {
        Report {
            state: self.state,
            in_turns: self.state == State::Listening && self.radio.is_cycling(),
            chip: self.radio.state(),
            counts: self.radio.statistics(),
            ms: self.before + self.since.map_or(0, |s| now_ms.saturating_sub(s)),
            false_alarms: self.false_alarms,
            refused: self.radio.refused(),
        }
    }

    // ---- Inside ----

    fn listens(&self) -> bool {
        self.settled && self.state == State::Listening
    }

    /// The time until now counts, and what follows does not.
    fn pause(&mut self, now_ms: u64) {
        self.before += self.since.take().map_or(0, |s| now_ms.saturating_sub(s));
    }

    /// The driver has already tried a reset and a new start of the supply. It gets some more tries, and not for ever.
    fn fault(&mut self, e: Error) {
        self.faults += 1;
        self.settled = false;
        if self.faults >= FAULTS {
            self.state = State::GivenUp(e);
        }
    }
}
