//! Keeps the battery charger inside safe limits.
//!
//! After every reset the chip would charge with 2048 mA, 1.5 times what this
//! battery holds. So this task starts before anything else and then watches
//! that the limits stay. Charging itself is off until a bench test has shown
//! that the battery's temperature is measured (docs/STATUS.md).
use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, mutex::Mutex};
use embassy_time::{Delay, Timer};
use esp_hal::{Async, i2c::master::I2c};
use esp_println::println;
use hand_board::charger::{CHECK_MS, Charger, Current, Input, Settings, Voltage};

/// The I2C bus. All its users run in the thread of [`crate::hardware`].
pub type Bus = Mutex<NoopRawMutex, I2c<'static, Async>>;

const SETTINGS: Settings =
    Settings { charge: false, current: Current::Slow, voltage: Voltage::LongLife, input: Input::Usb };

#[embassy_executor::task]
pub async fn keep(bus: &'static Bus) {
    let mut charger = Charger::new(I2cDevice::new(bus), Delay);
    while let Err(e) = charger.start(SETTINGS).await {
        println!("hand_charge start failed {e:?}");
        Timer::after_millis(200).await;
    }
    println!("hand_charge limits set {SETTINGS:?}");
    println!("hand_charge {:?}", charger.measure().await);
    let mut last = None;
    loop {
        let status = charger.check().await;
        if last != Some(status) {
            println!("hand_charge {status:?}");
            if let Ok(s) = status {
                crate::live::set_phase(s.phase);
            }
            last = Some(status);
        }
        crate::dog::feed();
        Timer::after_millis(CHECK_MS.into()).await;
    }
}
