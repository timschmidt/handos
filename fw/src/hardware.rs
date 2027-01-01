//! The thread that owns the shared buses and serves what hangs on them:
//! charger, display, keys, touch, motor, card and LoRa.
//!
//! It has the highest priority on core 1. A thread rather than an interrupt
//! executor, because an interrupt handler runs on the stack of whatever it
//! interrupts, and the radio's threads have small ones.
use crate::{
    card,
    charge::{self, Guarded},
    dice, input, light, live, lora, memory, mic, motion, panel, parts, probe, sound, spi,
};
use core::sync::atomic::{AtomicBool, Ordering};
use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex, channel::Channel, signal::Signal};
use embassy_time::{Delay, Duration, Instant, Timer};
use embedded_hal::digital::OutputPin;
use esp_hal::{
    dma_rx_buffer, dma_tx_buffer,
    gpio::{AnyPin, Input, InputConfig, Level, Output, OutputConfig, Pull},
    i2c::master::{Config, I2c},
    peripherals::{ADC1, DMA_CH0, GPIO13, GPIO14, GPIO33, GPIO36, GPIO47, I2C0, RNG, SPI2},
    spi::master::Spi,
    time::Rate,
};
use esp_rtos::embassy::Executor;
use hand_board::{
    haptics::{Effect, Haptics},
    pins,
};
use static_cell::StaticCell;

pub fn high(pin: AnyPin<'static>) -> Output<'static> {
    Output::new(pin, Level::High, OutputConfig::default())
}
pub fn low(pin: AnyPin<'static>) -> Output<'static> {
    Output::new(pin, Level::Low, OutputConfig::default())
}
pub fn input(pin: AnyPin<'static>, pull: Pull) -> Input<'static> {
    Input::new(pin, InputConfig::default().with_pull(pull))
}

pub struct Parts {
    pub rng: RNG<'static>,
    pub adc: ADC1<'static>,
    pub i2c: I2C0<'static>,
    pub sda: GPIO13<'static>,
    pub scl: GPIO14<'static>,
    pub spi: SPI2<'static>,
    pub dma: DMA_CH0<'static>,
    pub sck: GPIO36<'static>,
    pub mosi: GPIO33<'static>,
    pub miso: GPIO47<'static>,
    pub epd_cs: Output<'static>,
    pub card_cs: Output<'static>,
    pub lora: lora::Parts,
    pub epd_dc: Output<'static>,
    pub epd_busy: Input<'static>,
    pub keys: Input<'static>,
    pub side_key: Input<'static>,
    pub touch: Input<'static>,
    /// Not an output before the board's revision is known.
    pub touch_reset: AnyPin<'static>,
    pub motor: Output<'static>,
    pub motion: Input<'static>,
    /// Not outputs either before the revision is known.
    pub light: light::Parts,
    pub sound: sound::Parts,
    pub microphone: mic::Parts,
}

/// Small things that other tasks want done here.
pub enum Ask {
    /// One short tick of the motor.
    Buzz,
    /// List the chips on the bus.
    Probe,
    /// See [`crate::wanted`].
    #[cfg(not(feature = "release"))]
    Panic,
}
pub static ASK: Channel<CriticalSectionRawMutex, Ask, 2> = Channel::new();

/// What the motor does until it is told something else.
#[derive(Clone, Copy)]
pub enum Motor {
    Off,
    Alarm,
    /// Three times, for the eyes of the hardware test: also if the owner has
    /// switched it off, who asks for it just now.
    Test,
    /// Milliseconds on, off, on and so on, up to the first two zeros.
    Program([u16; 16]),
}
pub static MOTOR: Signal<CriticalSectionRawMutex, Motor> = Signal::new();

/// The owner lets the motor run: "Vibrate" in the settings. It counts for
/// whatever wants to shake, also in the middle of it.
static MAY: AtomicBool = AtomicBool::new(true);

pub fn let_shake(may: bool) {
    MAY.store(may, Ordering::Relaxed);
}

fn may_shake() -> bool {
    MAY.load(Ordering::Relaxed)
}

/// An alarm that nobody answers stops shaking the table after this. Its page
/// stays open.
const ALARM_SECS: u64 = 5 * 60;
/// Between two rounds of an alarm.
const PAUSE_MS: u32 = 1000;
/// The longest effect shakes without a break for so long.
const STEADY_MS: u16 = 700;

/// Shakes until it is over or something else is asked for.
async fn shake<I: embedded_hal_async::i2c::I2c, E: OutputPin>(motor: &mut Haptics<I, Delay, E>, what: Motor) {
    let wait = |ms: u32| select(MOTOR.wait(), Timer::after_millis(ms.into()));
    let mut next = Some(what);
    while let Some(what) = next.take() {
        match what {
            Motor::Off => {}
            Motor::Alarm => {
                let end = Instant::now() + Duration::from_secs(ALARM_SECS);
                while next.is_none() && may_shake() && Instant::now() < end {
                    if let Err(e) = motor.play(Effect::Alarm).await {
                        println!("hand_error motor {e:?}");
                    }
                    if let Either::First(m) = wait(Effect::Alarm.longest_ms() + PAUSE_MS).await {
                        next = Some(m);
                    }
                }
            }
            Motor::Test => {
                for _ in 0..3 {
                    if let Err(e) = motor.play(Effect::Key).await {
                        println!("hand_error motor {e:?}");
                    }
                    if let Either::First(m) = wait(400).await {
                        next = Some(m);
                        break;
                    }
                }
            }
            Motor::Program(times) => {
                let used = times.iter().rposition(|t| *t != 0).map_or(0, |i| i + 1);
                'all: for (i, t) in times[..used].iter().enumerate() {
                    let mut left = *t;
                    while left > 0 {
                        if !may_shake() {
                            break 'all;
                        }
                        let part = left.min(STEADY_MS);
                        if i % 2 == 0 && motor.play(Effect::Alarm).await.is_err() {
                            break 'all;
                        }
                        if let Either::First(m) = wait(part.into()).await {
                            next = Some(m);
                            break 'all;
                        }
                        left -= part;
                    }
                    motor.sleep();
                }
            }
        }
        motor.sleep();
    }
}

/// The battery is guarded and the dice are ready. Core 0 waits for this
/// before it goes on.
pub static READY: Signal<CriticalSectionRawMutex, Guarded> = Signal::new();

static TASKS: StaticCell<Executor> = StaticCell::new();
static I2C: StaticCell<charge::Bus> = StaticCell::new();
static SPI: StaticCell<spi::Bus> = StaticCell::new();

/// The thread. The buses are set up here, because their interrupts belong to
/// the core that does it.
pub fn run(parts: Parts) -> ! {
    TASKS.init(Executor::new()).run(|s| s.spawn(start(s, parts).unwrap()))
}

#[embassy_executor::task]
async fn start(spawner: Spawner, p: Parts) {
    let i2c = I2c::new(p.i2c, Config::default().with_frequency(Rate::from_hz(pins::I2C_HZ)))
        .unwrap()
        .with_sda(p.sda)
        .with_scl(p.scl)
        .into_async();
    let i2c: &'static charge::Bus = I2C.init(charge::Bus::new(i2c));
    // First of all: the charger's own limits are too high for this battery.
    spawner.spawn(charge::keep(i2c).unwrap());
    let guarded = charge::guarded().await;
    println!("hand_boot guarded");
    // Here and now: this thread sets up all hardware of core 1, and core 0
    // waits for `READY`.
    if parts::has(parts::DICE) {
        dice::start(p.rng, p.adc, guarded);
    } else {
        dice::poor();
    }
    println!("hand_boot dice");
    READY.signal(guarded);
    // The code to unlock comes in here, key by key.
    spawner.spawn(memory::wiper("hardware", &memory::LOCKED[1]).unwrap());

    let revision = probe::revision(&mut *i2c.lock().await);
    println!("hand_revision {revision:?}");
    if revision != probe::Revision::V1_1 {
        // Pins 38 and 45 mean something else on the other board.
        println!("hand_error this firmware is for V1.1 only");
        return;
    }
    // These buffers are only for data that lies in the flash, such as commands
    // for the panel, and longer data goes in parts. All else goes directly.
    let bus = Spi::new(p.spi, spi::config(spi::FAST_KHZ))
        .unwrap()
        .with_sck(p.sck)
        .with_sio0(p.mosi)
        .with_miso(p.miso)
        .with_dma(p.dma)
        .with_buffers(dma_rx_buffer!(64).unwrap(), dma_tx_buffer!(256).unwrap())
        .into_async();
    let bus: &'static spi::Bus = SPI.init(spi::Bus::new(bus));
    let reader = card::Reader::new(bus, p.card_cs).await;
    spawner.spawn(panel::run(spi::EpdSpi { bus, cs: p.epd_cs }, p.epd_dc, p.epd_busy).unwrap());

    spawner.spawn(input::keyboard(i2c, p.keys).unwrap());
    spawner.spawn(memory::far(memory::far_away(input::side_key(p.side_key))).unwrap());
    spawner.spawn(input::touch(i2c, high(p.touch_reset), p.touch).unwrap());
    spawner.spawn(light::run(p.light).unwrap());
    spawner.spawn(memory::far(memory::far_away(live::battery(i2c))).unwrap());
    if parts::has(parts::SERVICES) {
        spawner.spawn(memory::far(memory::far_away(motion::run(i2c, p.motion))).unwrap());
        #[cfg(feature = "doze-trial")]
        spawner.spawn(memory::far(memory::far_away(crate::nap::watch_charger(i2c))).unwrap());
    }
    spawner.spawn(card::run(reader).unwrap());
    #[cfg(not(feature = "lora-trial"))]
    spawner.spawn(lora::run(bus, p.lora).unwrap());
    #[cfg(feature = "lora-trial")]
    spawner.spawn(crate::lora_trial::run(bus, p.lora).unwrap());
    mic::PARTS.signal(p.microphone);
    spawner.spawn(sound::run(p.sound).unwrap());

    let mut motor = Haptics::new(I2cDevice::new(i2c), Delay, p.motor);
    // The loader of the touch chip may answer at the motor's address.
    Timer::after_secs(1).await;
    loop {
        let ask = match select(ASK.receive(), MOTOR.wait()).await {
            Either::First(ask) => ask,
            Either::Second(what) => {
                shake(&mut motor, what).await;
                continue;
            }
        };
        match ask {
            Ask::Buzz if !may_shake() => println!("hand_buzz Vibrate is off"),
            Ask::Buzz => {
                println!("hand_buzz {:?}", motor.play(Effect::Key).await);
                Timer::after_millis(Effect::Key.longest_ms().into()).await;
                motor.sleep();
            }
            #[cfg(not(feature = "release"))]
            Ask::Panic => crate::wanted::here(),
            Ask::Probe => {
                let mut bus = i2c.lock().await;
                probe::scan(&mut *bus);
                probe::chips(&mut *bus);
            }
        }
    }
}
