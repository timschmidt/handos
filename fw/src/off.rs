//! Switching off: deep sleep, from which only the side key wakes the device.
//!
//! The battery stays connected, and nothing is written to the charger that its
//! guard would not write anyway: charging stays off, and the chip's own
//! watchdog, which would bring its defaults back, stays off too. So its limits
//! outlive this. Waking is a start like any other, with the guard first.
//!
//! [`crate::ui`] stores everything, wipes the keys and draws the last page.
//! Then the task of the side key does the rest, see [`now`].
use crate::{charge, dog, last, live, restart, trial};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, signal::Signal};
use embassy_time::{Duration, Timer, with_timeout};
use esp_hal::{
    gpio::{Event, Input, WakeupConfig},
    peripherals::{GPIO, LPWR},
    rtc_cntl::sleep::{LowPower, RtcSleepConfig},
};

/// When it wakes without the key. For the bench, where nobody can press it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wake {
    Key,
    #[cfg(feature = "off-timer")]
    Secs(u32),
}

/// Everything else is done: sleep.
pub static GO: Signal<CriticalSectionRawMutex, Wake> = Signal::new();

/// Whether it may be switched off now, or why not.
pub fn can(wake: Wake) -> Result<(), &'static str> {
    // It would vanish from the computer, and could not notice the plug being
    // pulled. A test on the bench wants just that.
    if wake == Wake::Key && live::on_usb() {
        return Err("Unplug USB first");
    }
    // Nobody watches the charger meanwhile, so it must have been left safe.
    charge::state()
}

/// Low in the end, whatever their drivers were doing: motor, GPS, sound, LoRa,
/// and the lights of keys and screen.
///
/// Pin 45 also chooses the voltage of the flash, but only at a reset of the
/// whole chip. That ends every hold, and 100 kOhm to ground and the chip's own
/// resistor pull it down, which is what the flash wants (data sheet 2.2, 3.3).
const LOW: [u8; 6] = [2, 39, 41, 42, 45, 46];
/// Of these the pulses of [`crate::light`] have the pins until now.
const PULSED: [usize; 2] = [42, 45];
/// In the choice of a pin's source: the plain output register.
const PLAIN: u16 = 256;
/// These stay as they are: the chips that nobody may select (display and
/// card), the display's data line, and the reset of the touch controller,
/// which would otherwise end its sleep.
const KEPT: [u8; 4] = [34, 35, 38, 48];

/// The bits of these pins from `first` on.
const fn bits(pins: &[u8], first: u8) -> u32 {
    let (mut all, mut i) = (0, 0);
    while i < pins.len() {
        if pins[i] >= first {
            all |= 1 << (pins[i] - first);
        }
        i += 1;
    }
    all
}

/// The pins would float in deep sleep, and with them the switches of the
/// supplies. A held pin is let go when its driver takes it after waking.
fn hold_pins() {
    let low = bits(&LOW, 32);
    // SAFETY: these registers take any bits. They touch the pins above only,
    // whose drivers have nothing to do any more.
    unsafe {
        GPIO::regs().out_w1tc().write(|w| w.bits(1 << LOW[0]));
        GPIO::regs().out1_w1tc().write(|w| w.bits(low));
        for pin in PULSED {
            GPIO::regs().func_out_sel_cfg(pin).modify(|_, w| w.out_sel().bits(PLAIN));
        }
        LPWR::regs().dig_pad_hold().modify(|r, w| w.bits(r.bits() | bits(&LOW, 21) | bits(&KEPT, 21)));
    }
    // Pin 2 belongs to the low-power pins, which have a register of their own.
    LPWR::regs().pad_hold().modify(|_, w| w.touch_pad2().set_bit());
}

/// Sleeps. The key that wakes it also chooses the loader, but only at a reset
/// of the whole chip. Waking resets the core only, which leaves that choice
/// alone (Technical Reference Manual 1.8, 8.1 and table 7.1-1).
///
/// Whatever goes wrong from here on ends in a restart: the page says
/// already that the device is off, and the keys are gone.
pub async fn now(key: &mut Input<'static>, wake: Wake) -> ! {
    // A pressed key would wake it at once.
    while with_timeout(Duration::from_millis(100), key.wait_for_low()).await.is_ok() {
        if with_timeout(Duration::from_secs(10), key.wait_for_high()).await.is_err() {
            println!("hand_error the side key is stuck");
            restart::now();
        }
    }
    trial::pardon().await;
    if let Err(why) = can(wake) {
        println!("hand_error {why}");
        restart::now();
    }
    println!("hand_off {wake:?}");
    // For this line to leave.
    Timer::after_millis(50).await;
    last::on_purpose();
    // The dog would go on counting. From here to the sleep is a millisecond.
    dog::let_go(true);
    critical_section::with(|_| {
        key.listen(Event::LowLevel);
        if key.apply_wakeup_config(&WakeupConfig::default().with_low_power_path(true)).is_err() {
            restart::now();
        }
        hold_pins();
        #[cfg(feature = "doze")]
        crate::doze::over();
        live::carry();
        let mut how = RtcSleepConfig::deep();
        // The clock and the traces of the last start lie there.
        how.set_rtc_fastmem_pd_en(false);
        // SAFETY: nobody else puts this chip to sleep.
        let mut chip = LowPower::new(unsafe { LPWR::steal() });
        #[cfg(feature = "off-timer")]
        if let Wake::Secs(s) = wake {
            chip.set_wakeup_deadline(esp_hal::time::Instant::now() + esp_hal::time::Duration::from_secs(s.into()));
        }
        // It comes back only if somebody presses the key just now.
        chip.sleep_deep_with_rejection(how);
        restart::now()
    })
}
