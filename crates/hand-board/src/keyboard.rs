//! The keyboard: a TCA8418 that scans a matrix of 4 rows and 10 columns with 35 keys, and the side key.
//!
//! The chip stores up to 10 presses and releases and holds its interrupt line low while there is something to report.
//! It does not say which keys are down now, so a lost release would leave a key stuck. This driver therefore keeps its
//! own list of keys that are down, and reports all of them as released whenever it cannot be sure: after an overflow,
//! a failed transfer, a reset of the chip, or an event that cannot be true.
use embassy_futures::select::select;
use embedded_hal_async::delay::DelayNs;
use embedded_hal_async::digital::Wait;
use embedded_hal_async::i2c::I2c;
use hand_ui::keys::Switch;

use crate::bus::{Error, Link};

/// TCA8418 DS 8.6.1.
pub const ADDRESS: u8 = 0x34;

const CFG: u8 = 0x01;
const INT_STAT: u8 = 0x02;
const KEY_EVENT_A: u8 = 0x04;
const KP_GPIO1: u8 = 0x1D;

/// Address counts up (bit 7), a full store drops the oldest event (5) and says so (3), events interrupt (0).
/// Overflow is only signalled with bits 3 and 5 both set (TCA8418 DS 8.6.4). LilyGO's code sets none of 0, 3 and 5
/// and asks the chip in a loop instead.
const CONFIG: u8 = 0b1010_1001;
/// Rows 0 to 3 and columns 0 to 9 belong to the matrix (Schematic).
const MATRIX: [u8; 3] = [0x0F, 0xFF, 0x03];
const OVERFLOWED: u8 = 1 << 3;
/// Every interrupt bit. Bit 4, "ctrl-alt-del", comes by itself with some ordinary keys (TCA8418 DS 8.6.3): ignored.
const ALL_INTERRUPTS: u8 = 0x1F;
/// TCA8418 DS 8.3.1.4.
const STORE: u8 = 10;

/// How long [`Keyboard::wait`] trusts the interrupt line while a key is down.
pub const CHECK_WITH_KEY_DOWN_MS: u32 = 250;
/// The same while no key is down. One check costs 0.2 ms of bus time.
pub const CHECK_IDLE_MS: u32 = 2_000;

/// The key with this number: row times 10 plus column plus 1 (TCA8418 DS 8.3.1.1). The columns run from right to left
/// (LilyGO code, `examples/factory`, and tried on the unit by nobody yet).
#[must_use]
pub const fn switch(number: u8) -> Option<Switch> {
    const LETTERS: [&[u8; 10]; 3] = [b"poiuytrewq", b"\x08lkjhgfdsa", b"\r$mnbvcxz\x00"];
    Some(match number {
        1..=30 => match LETTERS[(number as usize - 1) / 10][(number as usize - 1) % 10] {
            0x08 => Switch::Backspace,
            b'\r' => Switch::Enter,
            b'$' => Switch::Dollar,
            0 => Switch::Alt,
            letter => Switch::Letter(letter),
        },
        // Right and left shift.
        31 | 35 => Switch::Shift,
        32 => Switch::Sym,
        33 => Switch::Space,
        34 => Switch::Mic,
        _ => return None,
    })
}

const SHIFTS: u64 = 1 << 31 | 1 << 35;

/// What went wrong since the start.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Health {
    /// The chip's store was full and events are lost.
    pub overflows: u32,
    /// The chip had lost its settings.
    pub resets: u32,
    pub failed_transfers: u32,
    /// Events that cannot be true.
    pub damaged: u32,
}

pub struct Keyboard<I, D> {
    link: Link<I, D>,
    ready: bool,
    /// Bit n: key n was reported as pressed and not yet as released.
    down: u64,
    /// Bit n: key n was reported as released without the chip saying so. Its real release is still to come.
    given_up: u64,
    health: Health,
}

impl<I: I2c, D: DelayNs> Keyboard<I, D> {
    pub fn new(i2c: I, delay: D) -> Self {
        Self { link: Link::new(i2c, delay, ADDRESS), ready: false, down: 0, given_up: 0, health: Health::default() }
    }

    pub fn health(&self) -> Health {
        self.health
    }

    pub fn any_down(&self) -> bool {
        self.down != 0
    }

    /// Waits until the chip has something to say, or until it is time to look without being asked. `interrupt` is the
    /// chip's line: low while events are waiting, so an edge that was missed does no harm.
    pub async fn wait<W: Wait>(&mut self, interrupt: &mut W) {
        let pause = if self.down == 0 { CHECK_IDLE_MS } else { CHECK_WITH_KEY_DOWN_MS };
        select(interrupt.wait_for_low(), self.link.delay.delay_ms(pause)).await;
    }

    /// Takes everything out of the chip and calls `emit` for each key that went down (true) or up (false).
    ///
    /// Sets the chip up when needed: at the first call, and after a reset or an error. On an error, all keys that were
    /// down have been reported as up; call again, not more often than every 100 ms or so.
    pub async fn service(&mut self, mut emit: impl FnMut(Switch, bool)) -> Result<(), Error<I::Error>> {
        let result = self.run(&mut emit).await;
        if let Err(error) = &result {
            match error {
                Error::Bus(_) | Error::Timeout => self.health.failed_transfers += 1,
                _ => self.health.damaged += 1,
            }
            self.ready = false;
            self.release_all(&mut emit);
        }
        result
    }

    async fn run(&mut self, emit: &mut impl FnMut(Switch, bool)) -> Result<(), Error<I::Error>> {
        if !self.ready {
            self.set_up().await?;
            self.ready = true;
        }
        // Events that arrive meanwhile need another round. The bound keeps a broken chip from holding this task.
        for _ in 0..4 {
            let mut status = [0; 3];
            self.link.read_again(&[CFG], &mut status).await?;
            let [config, interrupts, count] = status;
            if config != CONFIG {
                self.health.resets += 1;
                self.release_all(emit);
                self.set_up().await?;
                continue;
            }
            if interrupts & OVERFLOWED != 0 {
                // What is still stored are the newest events, in order. They are used below.
                self.health.overflows += 1;
                self.release_all(emit);
            }
            let count = count & 0x0F;
            if count > STORE {
                return Err(Error::Damaged);
            }
            for _ in 0..count {
                // Not repeated on failure: reading takes the event out, and it may be gone.
                let event = self.link.read_byte(KEY_EVENT_A).await?;
                self.take(event, emit)?;
            }
            if interrupts & ALL_INTERRUPTS != 0 {
                self.link.write_byte(INT_STAT, interrupts & ALL_INTERRUPTS).await?;
            } else if count == 0 {
                break;
            }
        }
        Ok(())
    }

    async fn set_up(&mut self) -> Result<(), Error<I::Error>> {
        // One by one: the address does not count up before CFG is written.
        for (register, value) in (KP_GPIO1..).zip(MATRIX) {
            self.link.write_byte(register, value).await?;
        }
        self.link.write_byte(CFG, CONFIG).await?;
        let mut back = [0; 3];
        self.link.read_again(&[KP_GPIO1], &mut back).await?;
        if back != MATRIX || self.link.read_byte(CFG).await? != CONFIG {
            return Err(Error::State);
        }
        // Events from before are of no use: nobody knows how old they are.
        for _ in 0..=STORE {
            if self.link.read_byte(KEY_EVENT_A).await? == 0 {
                break;
            }
        }
        self.link.write_byte(INT_STAT, ALL_INTERRUPTS).await
    }

    fn take(&mut self, event: u8, emit: &mut impl FnMut(Switch, bool)) -> Result<(), Error<I::Error>> {
        let (number, pressed) = (event & 0x7F, event & 0x80 != 0);
        if switch(number).is_none() {
            // Zero means "nothing stored", although the count said otherwise.
            return Err(Error::Damaged);
        }
        let bit = 1 << number;
        match (pressed, self.down & bit != 0) {
            (true, false) => {
                self.set(number, true, emit);
                self.given_up &= !bit;
            }
            (false, true) => self.set(number, false, emit),
            // The late release of a key that was given up. After an error it may also be another key's, which would
            // then stay down for ever: better that all go up too early.
            (false, false) if self.given_up & bit != 0 => {
                self.release_all(emit);
                self.given_up &= !bit;
            }
            // A second press or a second release: an event was misread, and another key may be the one meant.
            _ => {
                self.health.damaged += 1;
                self.release_all(emit);
            }
        }
        Ok(())
    }

    fn release_all(&mut self, emit: &mut impl FnMut(Switch, bool)) {
        self.given_up |= self.down;
        for number in 1..=35 {
            self.set(number, false, emit);
        }
    }

    /// Notes a key as down or up, and tells the caller when that changes the switch. Both shift keys are one switch.
    fn set(&mut self, number: u8, pressed: bool, emit: &mut impl FnMut(Switch, bool)) {
        let Some(switch) = switch(number) else { return };
        let bit = 1 << number;
        let group = if bit & SHIFTS != 0 { SHIFTS } else { bit };
        let before = self.down & group != 0;
        self.down = if pressed { self.down | bit } else { self.down & !bit };
        let after = self.down & group != 0;
        if before != after {
            emit(switch, after);
        }
    }
}

/// How long the side key must rest before its new state counts. Guess, usual for such keys.
pub const SIDE_KEY_REST_MS: u64 = 20;

/// The side key hangs on a pin of its own and bounces. A press is reported at once, and then nothing changes until
/// the key has been in the other state for [`SIDE_KEY_REST_MS`].
#[derive(Clone, Copy, Debug, Default)]
pub struct SideKey {
    down: bool,
    /// Since when the pin has differed from `down`.
    since: Option<u64>,
    /// Bounces of a new press are ignored until then.
    deaf_until: u64,
}

impl SideKey {
    /// The state of the pin now. Returns the new state when the key went down (true) or up (false). Call it on every
    /// edge and, while [`SideKey::unsettled`], again after [`SIDE_KEY_REST_MS`].
    pub fn sample(&mut self, pressed: bool, now_ms: u64) -> Option<bool> {
        if pressed == self.down || now_ms < self.deaf_until {
            self.since = (pressed != self.down).then_some(now_ms);
            return None;
        }
        let since = *self.since.get_or_insert(now_ms);
        if !pressed && now_ms - since.min(now_ms) < SIDE_KEY_REST_MS {
            return None;
        }
        self.since = None;
        self.down = pressed;
        self.deaf_until = now_ms + SIDE_KEY_REST_MS;
        Some(pressed)
    }

    pub fn unsettled(&self) -> bool {
        self.since.is_some()
    }
}
