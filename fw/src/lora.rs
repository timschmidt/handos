//! The LoRa radio. So far it can only be looked at: `lora look` on the console
//! gives the chip its supply, asks it who it is, and takes the supply away.
//!
//! Nothing may be sent before the owner has confirmed the module's band and an
//! antenna: without one the chip can be damaged, and on another band it is not
//! allowed. So `hand-radio` is built here without the code that sends, and
//! between it and the bus is a lock that knows the commands of a receiver only.
//! `tools/check_radio.py` looks at the finished firmware for that.
//!
//! A chip that does not answer or stays busy is left alone, and the bus is
//! never held while we wait for it.
use crate::spi;
use embassy_sync::{
    blocking_mutex::raw::{CriticalSectionRawMutex as Cs, NoopRawMutex},
    mutex::MutexGuard,
    signal::Signal,
};
use embassy_time::{Delay, Duration, block_for};
use embedded_hal_async::spi::{ErrorType, Operation, SpiBus, SpiDevice};
use esp_hal::{
    Async,
    gpio::{Input, Output},
    spi::master::SpiDma,
};
use hand_radio::{Pins, Radio, T_DECK_PRO};

// A build with the code that sends must not exist.
const _: () = assert!(!hand_radio::CAN_TRANSMIT);

/// Half of what the chip allows.
const KHZ: u32 = 8000;
/// The chip says that it is busy only so long after its last command, and
/// nobody may ask before (data sheet 8.3.1: 600 ns).
const TELLS: Duration = Duration::from_micros(1);

pub struct Parts {
    /// High: nobody else's words are for it.
    pub cs: Output<'static>,
    /// Low, as the chip has no supply.
    pub reset: Output<'static>,
    pub supply: Output<'static>,
    pub busy: Input<'static>,
    pub dio1: Input<'static>,
}

/// The radio's share of the bus. Private, so that nobody can go around the
/// lock.
struct Wire {
    bus: &'static spi::Bus,
    cs: Output<'static>,
}

/// The chip is selected, and is not any more when this goes, also if somebody
/// stops waiting in the middle.
struct Turn<'a> {
    bus: MutexGuard<'static, NoopRawMutex, SpiDma<'static, Async>>,
    cs: &'a mut Output<'static>,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.cs.set_high();
        _ = self.bus.apply_config(&spi::config(spi::FAST_KHZ));
    }
}

impl ErrorType for Wire {
    type Error = esp_hal::spi::Error;
}

impl SpiDevice for Wire {
    async fn transaction(&mut self, operations: &mut [Operation<'_, u8>]) -> Result<(), Self::Error> {
        let mut bus = self.bus.lock().await;
        // Its commands have some bytes, like the card's.
        _ = bus.apply_config(&spi::config_for_card(KHZ));
        self.cs.set_low();
        let mut turn = Turn { bus, cs: &mut self.cs };
        let bus = &mut *turn.bus;
        for o in operations {
            match o {
                Operation::Write(words) => SpiBus::write(bus, words).await?,
                Operation::Read(buf) => SpiBus::read(bus, buf).await?,
                // The lock lets none of these through.
                Operation::Transfer(..) | Operation::TransferInPlace(_) | Operation::DelayNs(_) => {}
            }
        }
        SpiBus::flush(bus).await?;
        drop(turn);
        block_for(TELLS);
        Ok(())
    }
}

/// The bench wants to know who it is.
pub static LOOK: Signal<Cs, ()> = Signal::new();

/// It uses the SPI bus, so this must not be [`crate::memory::far`].
#[embassy_executor::task]
pub async fn run(bus: &'static spi::Bus, p: Parts) {
    let pins = Pins { reset: p.reset, busy: p.busy, dio1: p.dio1, power: p.supply };
    let mut radio = Radio::receiver(Wire { bus, cs: p.cs }, pins, Delay, T_DECK_PRO);
    loop {
        LOOK.wait().await;
        match radio.look().await {
            Ok(l) => println!(
                "hand_lora look status={:#04x} errors={:#06x} sync={:#06x} iq={:#04x} gain={:#04x} version={}",
                l.status,
                l.errors,
                l.sync_word,
                l.iq_polarity,
                l.gain,
                l.version.escape_ascii()
            ),
            Err(e) => println!("hand_error lora look {e:?}"),
        }
        println!("hand_lora refused={}", radio.refused().0);
    }
}
