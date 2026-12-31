//! The SPI bus that display, SD card and LoRa share. Whoever needs it locks it
//! for one short piece of work; the display's pieces are 2 KB, or 0.5 ms. All
//! users run in the thread of [`crate::hardware`].
use crate::awake::{Awake, Who};
use core::ops::{Deref, DerefMut};
use embassy_sync::{
    blocking_mutex::raw::NoopRawMutex,
    mutex::{Mutex, MutexGuard},
};
use embassy_time::Delay;
use embedded_hal_async::spi::{ErrorType, Operation, SpiBus, SpiDevice};
use esp_hal::{
    Async,
    gpio::Output,
    spi::{
        Mode,
        master::{Address, Command, Config, DataMode, SpiDma},
    },
    time::Rate,
};

pub type Bus = Mutex<NoopRawMutex, SpiDma<'static, Async>>;

/// The bus while somebody has it. The processor stays awake meanwhile: the
/// driver of `esp-hal` does not see to that itself, and a sleep would stop the
/// clock in the middle of a byte.
pub struct Taken {
    // The bus first, then sleep is allowed.
    bus: MutexGuard<'static, NoopRawMutex, SpiDma<'static, Async>>,
    _awake: Awake,
}

pub async fn take(bus: &'static Bus) -> Taken {
    Taken { bus: bus.lock().await, _awake: Awake::new(Who::Spi) }
}

impl Deref for Taken {
    type Target = SpiDma<'static, Async>;
    fn deref(&self) -> &Self::Target {
        &self.bus
    }
}

impl DerefMut for Taken {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.bus
    }
}

/// The speed for the display, which everyone restores after use.
///
/// Not more: at 40 MHz the panel of the bench unit lost single bytes, and the
/// rest of the picture stood 8 dots further left for each. That began after
/// days in which nobody had seen it, and nothing here notices it: the chip had
/// sent everything, and the panel does not answer. At 26.7 MHz, 20 and 10 it
/// lost none. Look at the glass itself after a change here, not at a `shot`.
pub const FAST_KHZ: u32 = 20_000;

pub fn config(khz: u32) -> Config {
    Config::default().with_frequency(Rate::from_khz(khz)).with_mode(Mode::_0)
}

/// The same for the card, which is asked again and again with some bytes: they
/// are over before the hardware for long transfers were set up.
pub fn config_for_card(khz: u32) -> Config {
    config(khz).with_min_async_transfer_size(32)
}

/// The display's share. The panel answers on the data line it listens on, so
/// reads are half duplex, and slower.
pub struct EpdSpi {
    pub bus: &'static Bus,
    pub cs: Output<'static>,
}

impl ErrorType for EpdSpi {
    type Error = esp_hal::spi::Error;
}

impl SpiDevice for EpdSpi {
    async fn transaction(&mut self, operations: &mut [Operation<'_, u8>]) -> Result<(), Self::Error> {
        let bus = &mut *take(self.bus).await;
        self.cs.set_low();
        let mut result = Ok(());
        for op in operations.iter_mut() {
            result = match op {
                Operation::Write(words) => SpiBus::write(bus, words).await,
                Operation::Read(buf) => {
                    let _ = bus.apply_config(&config(1000));
                    let r = bus.half_duplex_read(DataMode::Single, Command::None, Address::None, 0, buf);
                    let _ = bus.apply_config(&config(FAST_KHZ));
                    r
                }
                Operation::Transfer(..) | Operation::TransferInPlace(_) => Ok(()),
                Operation::DelayNs(ns) => {
                    embedded_hal_async::delay::DelayNs::delay_ns(&mut Delay, *ns).await;
                    Ok(())
                }
            };
            if result.is_err() {
                break;
            }
        }
        self.cs.set_high();
        result
    }
}
