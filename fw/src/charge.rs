//! Keeps the battery charger inside safe limits.
//!
//! After every reset the chip would charge with 2048 mA, 1.5 times what this
//! battery holds. So this task starts before anything else and then watches
//! that the limits stay. Charging itself is off until a bench test has shown
//! that the battery's temperature is measured (docs/STATUS.md).
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_sync::{
    blocking_mutex::raw::{CriticalSectionRawMutex, NoopRawMutex},
    mutex::Mutex,
    signal::Signal,
};
use embassy_time::{Delay, Duration, Instant, Timer, with_timeout};
use esp_hal::{Async, i2c::master::I2c};
use hand_board::charger::{CHECK_MS, Charger, Current, Input, Phase, Settings, Voltage};

/// The I2C bus. All its users run in the thread of [`crate::hardware`].
pub type Bus = Mutex<NoopRawMutex, I2c<'static, Async>>;

static SAFE: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Shows that the battery comes first: whoever does something large or new at
/// the start asks for it, and only [`guarded`] makes it. If the rest fails and
/// starts again for ever, the limits are still set each time.
#[derive(Clone, Copy)]
pub struct Guarded(());

/// Waits until the limits are set. A charger that does not answer must not
/// stop the rest, so not for long. Once.
pub async fn guarded() -> Guarded {
    if with_timeout(Duration::from_secs(3), SAFE.wait()).await.is_err() {
        println!("hand_error the charger does not answer");
        // It would restart the device for ever.
        crate::dog::let_go(false);
    }
    Guarded(())
}

/// When the charger was last found as it should be, in seconds since the
/// start and one more; 0: not when it was looked at last.
static GOOD: AtomicU32 = AtomicU32::new(0);

/// Whether the battery is safe without this task, or why not.
pub fn state() -> Result<(), &'static str> {
    let good = GOOD.load(Ordering::Relaxed);
    if SETTINGS.charge || good == 0 {
        return Err("Charger not in a safe state");
    }
    let age = (Instant::now().as_secs() as u32 + 1).saturating_sub(good);
    if age > 3 * CHECK_MS / 1000 { Err("Charger not checked lately") } else { Ok(()) }
}

/// To allow charging, change `state` too: while the device is off or in the
/// loader nobody watches. And let the question before switching off say that it
/// does not charge then (`off_note`).
const SETTINGS: Settings =
    Settings { charge: false, current: Current::Slow, voltage: Voltage::LongLife, input: Input::Usb };

#[embassy_executor::task]
pub async fn keep(bus: &'static Bus) {
    let mut charger = Charger::new(I2cDevice::new(bus), Delay);
    while let Err(e) = charger.start(SETTINGS).await {
        println!("hand_charge start failed {e:?}");
        Timer::after_millis(200).await;
    }
    crate::say::mark("hand_charge limits set");
    println!("hand_charge limits set {SETTINGS:?}");
    SAFE.signal(());
    println!("hand_charge {:?}", charger.measure().await);
    let mut last = None;
    loop {
        let status = charger.check().await;
        // `check` has read the limits back.
        let good = status.is_ok_and(|s| !matches!(s.phase, Phase::Precharge | Phase::Charging));
        GOOD.store(if good { Instant::now().as_secs() as u32 + 1 } else { 0 }, Ordering::Relaxed);
        if last != Some(status) {
            println!("hand_charge {status:?}");
            if let Ok(s) = status {
                crate::live::set_charger(s.phase, s.usb);
            }
            last = Some(status);
        }
        crate::dog::feed();
        // Never later than that after the last one.
        crate::awake::round(CHECK_MS.into()).await;
    }
}
