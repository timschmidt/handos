//! The modem of the 4G model. Only in a firmware with the feature `cellular`, which is off: nobody has tried any of this
//! on a device, and whatever registers in a network transmits.
//!
//! The modem has the pins that the converter for sound has on the other model. No pin says which one it is, so nothing
//! is touched before the owner has chosen "4G model", and what the pins are for stays as it is until the next start.
//! Then the modem still has no supply until Cellular is switched on in Radios.
//!
//! No voice passes through here: its microphone and speaker are wired to the modem (schematic of V1.1). No number and
//! no text is ever printed.
use crate::{
    dice,
    hardware::{MOTOR, Motor},
    light, live, memory,
    system::System,
};
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use embassy_futures::select::select;
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex as Cs, once_lock::OnceLock, signal::Signal};
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_hal::{
    gpio::{DriveMode, Level, Output, OutputConfig, Pull},
    peripherals::{GPIO8, GPIO9, GPIO10, GPIO11, GPIO40, GPIO41, UART2},
    uart::{Config, RxConfig, Uart},
};
use hand_apps::{
    Id, Notice, Shell,
    services::{MODEL_4G, Phone as _, Pref, Radio, Settings as _},
};
use hand_system::cell::{self, Pins, Work};

type Line = cell::Line<Cs>;

/// In PSRAM, as internal memory is short: 17 KB.
struct Shared {
    line: Line,
    work: Signal<Cs, &'static mut Work>,
    /// The pins are the modem's.
    ours: Signal<Cs, ()>,
}
static SHARED: OnceLock<&'static Shared> = OnceLock::new();

fn line() -> Option<&'static Line> {
    SHARED.try_get().map(|s| &s.line)
}

/// \[HD\] 3.4: what it has without being told.
const BAUD: u32 = 115_200;
/// Longer than the driver takes to switch it off, also if it does not answer.
const ENDING: Duration = Duration::from_secs(25);

pub struct Parts {
    pub uart: UART2<'static>,
    /// Towards the modem, and from it.
    pub tx: GPIO10<'static>,
    pub rx: GPIO11<'static>,
    pub key: GPIO40<'static>,
}

// ------------------------------------------------------------ whose pins they are

/// What pins 7, 8, 9 and 41 are for since this start.
static ROLE: AtomicU8 = AtomicU8::new(NOBODY);
const NOBODY: u8 = 0;
const SOUND: u8 = 1;
const MODEM: u8 = 2;

fn claim(role: u8) -> bool {
    match ROLE.compare_exchange(NOBODY, role, Ordering::Relaxed, Ordering::Relaxed) {
        Ok(_) => true,
        Err(has) => has == role,
    }
}

/// Whether the converter may have them. Not any more once a modem had them: it might still run.
pub fn leaves_pins() -> bool {
    claim(SOUND)
}

/// Shows the telephone on the 4G model, as `sound::allow` shows sound on the other one. After a wrong choice the
/// device has to be started again.
pub fn allow(sys: &mut System) {
    let ours = sys.pref(Pref::Model) == MODEL_4G && claim(MODEM);
    let radio = &mut sys.rest.radios[Radio::Cellular as usize];
    if ours {
        radio.get_or_insert(false);
        if let Some(s) = SHARED.try_get() {
            s.ours.signal(());
        }
    } else {
        // Then nobody wants it any more, and it goes off.
        *radio = None;
    }
    sys.rest.modem = ours;
}

struct Lines {
    supply: Output<'static>,
    key: Output<'static>,
    reset: Output<'static>,
    /// Low: it must not sleep. High with its supply off would feed it through this line.
    _ready: Output<'static>,
}

impl Pins for Lines {
    fn supply(&mut self, on: bool) {
        println!("hand_cell supply={on}");
        self.supply.set_level(on.into());
    }
    fn key(&mut self, pressed: bool) {
        // Through a transistor: high presses it.
        self.key.set_level(pressed.into());
    }
    fn reset(&mut self, held: bool) {
        self.reset.set_level((!held).into());
    }
}

/// On the large stack of the start.
pub fn prepare() {
    let all = memory::place(|| Shared { line: Line::new(), work: Signal::new(), ours: Signal::new() });
    all.work.signal(memory::place(Work::new));
    _ = SHARED.init(all);
}

#[embassy_executor::task]
pub async fn task(work: memory::Far) {
    work.await;
}

pub async fn run(p: Parts) {
    let Some(Shared { line, work, ours }) = SHARED.try_get().copied() else { return };
    let work = work.wait().await;
    ours.wait().await;
    // SAFETY: `ROLE` is ours until the next start, so `sound` waits for ever in front of its first use of these pins.
    let (supply, reset, ready) = unsafe { (GPIO41::steal(), GPIO9::steal(), GPIO8::steal()) };
    let low = OutputConfig::default();
    // The modem's own 1.8 V hold this line up: 3.3 V must not.
    let open = low.with_drive_mode(DriveMode::OpenDrain).with_pull(Pull::None);
    let pins = Lines {
        supply: Output::new(supply, Level::Low, low),
        key: Output::new(p.key, Level::Low, low),
        reset: Output::new(reset, Level::High, open),
        _ready: Output::new(ready, Level::Low, low),
    };
    // Its line has 128 bytes of its own, 11 ms: what comes while the flash is erased is lost. The driver asks again.
    let config = Config::default().with_baudrate(BAUD).with_rx(RxConfig::default().with_fifo_full_threshold(32));
    let uart = match Uart::new(p.uart, config) {
        Ok(u) => u.with_rx(p.rx).with_tx(p.tx).into_async(),
        Err(e) => return println!("hand_error cell: {e:?}"),
    };
    // Only while the modem is on: see [`is_on`].
    esp_hal::rtc_cntl::WakeLock::release();
    let mut first = [0];
    dice::fill(&mut first);
    cell::run(line, uart, pins, &Now, work, first[0]).await;
}

struct Now;

impl hand_ssh::Time for Now {
    fn now(&self) -> u64 {
        Instant::now().as_millis()
    }
    async fn sleep(&self, ms: u64) {
        Timer::after_millis(ms).await;
    }
}

// ------------------------------------------------------------ for the interface

/// Resolves when [`trade`] has something to do.
pub async fn news() {
    match line() {
        Some(l) => l.news().await,
        None => core::future::pending().await,
    }
}

/// The modem has a supply, so the device must stay awake.
#[cfg(feature = "doze")]
pub fn is_on() -> bool {
    line().is_some_and(|l| !l.is_off())
}

/// Carries things between the screens and the modem.
#[inline(never)]
pub fn trade(shell: &mut Shell, sys: &mut System, now: u64) {
    let Some(line) = line() else { return };
    let before = sys.modem();
    // One after the other, but nobody waits for ever.
    for _ in 0..8 {
        let Some(n) = sys.exchange_cell(line) else { break };
        // Behind the lock only a call and a message are a reason to draw.
        if n != Notice::Changed || !shell.is_locked(sys) || shell.screen() == Id::InCall {
            shell.notify(sys, n, now);
        }
        match n {
            Notice::Changed => break,
            Notice::Call => light::stir(),
            _ => {}
        }
    }
    let after = sys.modem();
    if before != after {
        println!("hand_cell {}", after.place().map_or("ready", |i| sys.words.modem_says[i]));
    }
    if let Some((unix, at)) = line.time_hint() {
        live::hint_time(unix, Instant::from_millis(at));
    }
}

/// Shakes while somebody rings. An alarm is louder.
pub fn shake(sys: &System, alarm: bool) {
    static SHAKES: AtomicBool = AtomicBool::new(false);
    let rings = !alarm && sys.call().is_some_and(|c| c.incoming && c.seconds.is_none());
    if SHAKES.swap(rings, Ordering::Relaxed) != rings && !alarm {
        MOTOR.signal(if rings { Motor::Alarm } else { Motor::Off });
    }
}

/// Before the device goes off or starts again: the modem's flash can break if its supply just goes (\[HD\] 3.2.2).
/// What it still had to say is taken over.
pub async fn end(sys: &mut System) {
    let Some(line) = line() else { return };
    line.close(true);
    let off = async {
        while !line.is_off() {
            select(line.news(), Timer::after_millis(200)).await;
            while sys.exchange_cell(line).is_some_and(|n| n != Notice::Changed) {}
        }
    };
    if with_timeout(ENDING, off).await.is_err() {
        println!("hand_error the modem does not switch off");
    }
}

/// The device stays on after all.
pub fn stay() {
    if let Some(line) = line() {
        line.close(false);
    }
}
