//! Keys and fingers, from the hardware or from the bench, as one stream of
//! events for the interface.
use crate::{charge::Bus, memory, nap, off, panel, restart::How};
use core::cell::Cell;
use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_futures::select::{Either, select};
use embassy_sync::{
    blocking_mutex::{
        Mutex,
        raw::{CriticalSectionRawMutex, NoopRawMutex},
    },
    channel::Channel,
    once_lock::OnceLock,
    signal::Signal,
};
use embassy_time::{Delay, Duration, Instant, Timer};
#[cfg(feature = "doze")]
use esp_hal::gpio::WakeupConfig;
use esp_hal::{
    Async,
    gpio::{Input, Output},
    i2c::master::I2c,
};
use hand_apps::Notice;
use hand_board::{
    keyboard::{Keyboard, SIDE_KEY_REST_MS, SideKey},
    touch::{CHECK_WITH_FINGER_MS, Touch},
};
use hand_ui::{Point, Switch};

/// The interface knows gestures with two fingers at most.
pub type Fingers = [Option<Point>; 2];

#[derive(Clone, Copy)]
pub enum What {
    Key(Switch, bool),
    Touch(Fingers),
    Notice(Notice),
    /// Values of [`crate::live`] have changed.
    Live,
    /// The position or the satellites have.
    Place,
    /// The network or the card has something for the services.
    Services,
    /// Store everything, then restart.
    Restart(How),
    /// The same, then switch off.
    #[cfg(feature = "off-timer")]
    Off(off::Wake),
}

#[derive(Clone, Copy)]
pub struct Event {
    pub at: Instant,
    pub what: What,
}

pub type Events = Channel<CriticalSectionRawMutex, Event, 32>;

/// In PSRAM: internal memory is short. No interrupt handler comes here, and
/// nobody runs while the flash is erased.
static EVENTS: OnceLock<&'static Events> = OnceLock::new();

/// After [`memory::start`], and before anybody has an event. Without PSRAM
/// there are none, but the guard of the battery, who offers some, goes on.
#[inline(never)]
pub fn start() {
    if let Some(place) = memory::try_psram() {
        _ = EVENTS.init(place.write(Channel::new()));
    }
}

/// For those who run only if there is PSRAM.
pub fn events() -> &'static Events {
    EVENTS.try_get().expect("input::start comes first")
}

/// Wipes what was typed and touched from the queue: a code may be among it,
/// and memory outlives a restart. What waits stays.
pub fn wipe() {
    if let Some(events) = EVENTS.try_get() {
        let at = Instant::MIN;
        let key = Event { at, what: What::Key(Switch::Letter(0), false) };
        let touch = Event { at, what: What::Touch([Some(Point::new(0, 0)); 2]) };
        critical_section::with(|_| hand_system::queue::overwrite(events, &[key, touch]));
    }
}

pub async fn send(what: What) {
    put(Instant::now(), what).await;
}

/// The same, for somebody who cannot wait. With a full queue it is lost.
pub fn offer(what: What) {
    if let Some(events) = EVENTS.try_get() {
        _ = events.try_send(Event { at: Instant::now(), what });
    }
}

async fn put(at: Instant, what: What) {
    if matches!(what, What::Key(_, true) | What::Touch([Some(_), _])) {
        panel::WAKE.signal(());
        #[cfg(feature = "doze")]
        crate::doze::STIR.signal(());
    }
    if let Some(events) = EVENTS.try_get() {
        events.send(Event { at, what }).await;
    }
}

#[embassy_executor::task]
pub async fn keyboard(bus: &'static Bus, mut interrupt: Input<'static>) {
    let mut keyboard = Keyboard::new(I2cDevice::new(bus), Delay);
    let mut health = keyboard.health();
    loop {
        // The interrupt is the moment of the key; reading it takes a while.
        let at = Instant::now();
        let mut keys = heapless::Vec::<_, 64>::new();
        let done = keyboard.service(|s, down| _ = keys.push((s, down))).await;
        for (s, down) in keys {
            put(at, What::Key(s, down)).await;
        }
        if keyboard.health() != health {
            health = keyboard.health();
            println!("hand_keyboard {health:?}");
        }
        if let Err(e) = done {
            nap::note(nap::Fault::I2c);
            println!("hand_keyboard {e:?}");
            Timer::after_millis(500).await;
        }
        keyboard.wait(&mut interrupt).await;
    }
}

/// The key marked BOOT.
#[embassy_executor::task]
pub async fn side_key(mut pin: Input<'static>) {
    let mut key = SideKey::default();
    loop {
        let now = Instant::now();
        if let Some(down) = key.sample(pin.is_low(), now.as_millis()) {
            put(now, What::Key(Switch::Side, down)).await;
        }
        let change = async {
            if key.unsettled() {
                Timer::after_millis(SIDE_KEY_REST_MS).await;
            } else if pin.is_low() {
                // Level, not edge: a bounce between two looks must not be lost.
                select(pin.wait_for_high(), Timer::after_millis(SIDE_KEY_REST_MS)).await;
            } else {
                pin.wait_for_low().await;
            }
        };
        if let Either::Second(wake) = select(change, off::GO.wait()).await {
            off::now(&mut pin, wake).await;
        }
    }
}

/// The glass is wanted no more until the next start.
pub static BLIND: Signal<CriticalSectionRawMutex, ()> = Signal::new();
/// It sleeps, or does not answer.
pub static BLINDED: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// The glass has woken the device. It gives a short pulse, and the interrupt
/// for its edge does not come: the pin belonged to the low-power part then.
#[cfg(feature = "doze")]
pub static TOUCHED: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// A finger comes, moves or goes.
async fn felt(line: &mut Input<'static>) {
    #[cfg(feature = "doze")]
    select(line.wait_for_falling_edge(), TOUCHED.wait()).await;
    #[cfg(not(feature = "doze"))]
    line.wait_for_falling_edge().await;
}

type Glass = Touch<I2cDevice<'static, NoopRawMutex, I2c<'static, Async>>, Delay, Output<'static>>;

#[embassy_executor::task]
pub async fn touch(bus: &'static Bus, reset: Output<'static>, interrupt: Input<'static>) {
    let mut touch = Touch::new(I2cDevice::new(bus), Delay, reset);
    select(feel(&mut touch, interrupt), BLIND.wait()).await;
    for _ in 0..3 {
        let done = touch.sleep().await;
        println!("hand_touch asleep {done:?}");
        if done.is_ok() {
            break;
        }
        Timer::after_millis(20).await;
    }
    BLINDED.signal(());
}

async fn feel(touch: &mut Glass, mut interrupt: Input<'static>) {
    // The ordinary way out of a sleep sees levels only, and this line is low
    // for a moment. The low-power part takes the end of the edge for one.
    #[cfg(feature = "doze")]
    if interrupt.apply_wakeup_config(&WakeupConfig::default().with_low_power_path(true)).is_err() {
        println!("hand_error the glass cannot wake the device");
    }
    let mut failures = 0;
    loop {
        match touch.start().await {
            // Not the size and type only: which family it is was unknown.
            Ok(info) => println!("hand_touch {info:?}"),
            Err(e) => {
                println!("hand_touch start failed {e:?}");
                Timer::after_secs(5).await;
                continue;
            }
        }
        let mut last: Fingers = [None; 2];
        while failures < 5 {
            if last[0].is_some() {
                select(felt(&mut interrupt), Timer::after_millis(CHECK_WITH_FINGER_MS.into())).await;
            } else {
                felt(&mut interrupt).await;
            }
            let at = Instant::now();
            let now = match touch.read().await {
                Ok(Some(report)) => {
                    failures = 0;
                    let mut f = report.fingers().iter().map(|f| Point { x: f.x.into(), y: f.y.into() });
                    [f.next(), f.next()]
                }
                Ok(None) => continue,
                Err(e) => {
                    failures += 1;
                    nap::note(nap::Fault::I2c);
                    println!("hand_touch {e:?}");
                    [None; 2]
                }
            };
            if now != last {
                last = now;
                put(at, What::Touch(now)).await;
            }
        }
        failures = 0;
    }
}

/// A key by the name that the bench uses: a letter or a word.
pub fn switch(name: &str) -> Option<Switch> {
    Some(match name {
        "space" => Switch::Space,
        "enter" => Switch::Enter,
        "back" => Switch::Backspace,
        "dollar" => Switch::Dollar,
        "shift" => Switch::Shift,
        "alt" => Switch::Alt,
        "sym" => Switch::Sym,
        "mic" => Switch::Mic,
        "side" => Switch::Side,
        _ => match name.as_bytes() {
            [c @ b'a'..=b'z'] => Switch::Letter(*c),
            _ => return None,
        },
    })
}

/// When a computer last did so.
static TYPED: Mutex<CriticalSectionRawMutex, Cell<Option<Instant>>> = Mutex::new(Cell::new(None));

/// Whether a computer has pressed anything in the last minute. There are
/// things that it may not do for the owner.
pub fn is_typed() -> bool {
    TYPED.lock(Cell::get).is_some_and(|t| t.elapsed() < Duration::from_secs(60))
}

/// Presses keys and moves a finger as a person would. False if the command
/// is not one of these.
pub async fn act(command: &str, mut words: core::str::SplitWhitespace<'_>) -> bool {
    if matches!(command, "key" | "down" | "up" | "tap" | "drag") {
        TYPED.lock(|t| t.set(Some(Instant::now())));
    }
    match command {
        "key" => {
            for s in words.filter_map(switch) {
                send(What::Key(s, true)).await;
                Timer::after_millis(40).await;
                send(What::Key(s, false)).await;
                Timer::after_millis(40).await;
            }
        }
        "down" | "up" => {
            for s in words.filter_map(switch) {
                send(What::Key(s, command == "down")).await;
            }
        }
        // `tap X Y [MS]`, `drag X Y X Y [MS]`
        "tap" | "drag" => {
            let mut n = || words.next().and_then(|w| w.parse::<i32>().ok());
            let (Some(x), Some(y)) = (n(), n()) else { return false };
            let to = if command == "drag" { n().zip(n()).unwrap_or((x, y)) } else { (x, y) };
            let ms = n().unwrap_or(60).clamp(20, 5000);
            // About as often as the glass reports.
            let steps = ms / 12;
            send(What::Touch([Some(Point { x, y }), None])).await;
            for i in 1..=steps {
                Timer::after_millis(12).await;
                if to != (x, y) {
                    let at = Point { x: x + (to.0 - x) * i / steps, y: y + (to.1 - y) * i / steps };
                    send(What::Touch([Some(at), None])).await;
                }
            }
            send(What::Touch([None; 2])).await;
        }
        _ => return false,
    }
    println!("hand_ok");
    true
}
