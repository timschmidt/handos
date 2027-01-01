//! The card reader: a computer gets the SD card as a USB drive, `hand_usb` on
//! the chip's OTG controller. Called by [`crate::card`], who has the card.
//!
//! The chip has one pair of USB pins and two units that want it: the serial
//! port with the console, which also installs, and the OTG controller. After a
//! reset the serial port has the pins. Two bits of the low-power part give them
//! to the other one (Technical Reference Manual 1.8, 33.3.1 and register 10.56),
//! and a restart by the program does NOT clear them (table 7.1-1). `esp-hal`
//! sets them and never takes them back. So this file does, wherever a session
//! can end:
//!
//! - in order, [`Port`] is dropped;
//! - at a restart and after a panic: [`fall`];
//! - at the start, whatever was before: [`start`];
//! - if a session hangs, [`is_overdue`] lets the watchdog go hungry, and that
//!   resets the low-power part as well.
//!
//! A computer sees the serial port go, then a drive, then the serial port again,
//! with a pause between each two, so that it notices.
use crate::{cable, live, port};
use core::{
    cell::Cell,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};
use embassy_sync::blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs};
use embassy_time::{Duration, Instant, Timer};
use esp_hal::{
    delay::Delay,
    peripherals::{GPIO19, GPIO20, LPWR, USB_DEVICE, USB_FS},
    rtc_cntl::WakeLock,
    usb::otg::{
        Usb,
        embassy_usb_device::{Config, Driver},
    },
};
use hand_apps::Notice;
use hand_fs::{BlockDevice, Sector};
use hand_system::lend;
use hand_usb::{
    End, Identity, Look, Outside, Progress, Summary,
    scsi::Unit,
    watch::{Arrival, Limits, Link},
};

/// So long the line is silent, before something else answers on it. A hub's
/// driver looks after 0.1 s whether a device has really gone.
const PAUSE: Duration = Duration::from_millis(400);
/// Somebody looks each quarter of a second. A card that is dying takes 3 s for
/// a sector at most, and that does not hold this up.
const OVERDUE_SECS: u32 = 20;
/// How often the page shows how far it is: it is drawn on paper, and over the
/// bus that the card hangs on, too.
const SHOW: Duration = Duration::from_secs(3);

/// The pins are not the serial port's.
static AWAY: AtomicBool = AtomicBool::new(false);
/// When the session was last seen alive, in seconds since the start.
static BEAT: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Copy, Default)]
struct Talk {
    /// Why it is to end.
    end: Option<End>,
    /// How far it is, if the interface does not know it yet.
    news: Option<Progress>,
}
static TALK: Mutex<Cs, Cell<Talk>> = Mutex::new(Cell::new(Talk { end: None, news: None }));

fn talk<T>(f: impl FnOnce(&mut Talk) -> T) -> T {
    TALK.lock(|t| {
        let mut all = t.get();
        let done = f(&mut all);
        t.set(all);
        done
    })
}

fn secs() -> u32 {
    Instant::now().as_secs() as u32
}

/// The serial port has the pins again. Whether they were the other one's.
fn take_back() -> bool {
    let conf = LPWR::regs().usb_conf();
    let was = conf.read().sw_hw_usb_phy_sel().bit_is_set() || conf.read().sw_usb_phy_sel().bit_is_set();
    conf.modify(|_, w| w.sw_hw_usb_phy_sel().clear_bit().sw_usb_phy_sel().clear_bit());
    was
}

/// At each start, before anybody opens the serial port. After a fall in the
/// middle of a session the line was silent, and is so a little longer.
pub fn start() {
    let was_closed = USB_DEVICE::regs().conf0().read().usb_pad_enable().bit_is_clear();
    if take_back() || was_closed {
        cable::close();
        Delay::new().delay_millis(PAUSE.as_millis() as u32);
        // A release stays off the bus.
        #[cfg(not(feature = "release"))]
        cable::open();
    }
}

/// The device restarts in a moment, in order or not. Nothing is heard from now
/// on, and the next [`start`] opens the port.
pub fn fall() {
    if AWAY.load(Ordering::Relaxed) {
        cable::close();
        take_back();
    }
}

/// A drive has the line.
pub fn is_on() -> bool {
    AWAY.load(Ordering::Relaxed)
}

/// Nobody has looked after the session for too long: for the dog.
pub fn is_overdue() -> bool {
    is_on() && secs().saturating_sub(BEAT.load(Ordering::Relaxed)) >= OVERDUE_SECS
}

/// Why it cannot begin, if it cannot.
pub fn is_hindered() -> bool {
    // A firmware on trial must be able to say how it does.
    port::is_busy() || crate::trial::is_on() || !live::on_usb()
}

/// The interface says whether the owner, or the lock, wants it to end.
pub fn wish(end: Option<End>) {
    talk(|t| t.end = end.or(t.end));
}

/// How far it is, if that is new.
pub fn news() -> Option<Progress> {
    talk(|t| t.news.take())
}

/// The line, as long as it is not the serial port's.
struct Port(#[allow(dead_code, reason = "held")] WakeLock);

impl Port {
    async fn take() -> Self {
        println!("hand_reader the serial port goes away now and comes back by itself");
        Timer::after_millis(100).await;
        talk(|t| *t = Talk::default());
        BEAT.store(secs(), Ordering::Relaxed);
        AWAY.store(true, Ordering::Relaxed);
        port::hush(true);
        cable::close();
        let port = Self(WakeLock::new());
        Timer::after(PAUSE).await;
        port
    }

    async fn give_back(self) {
        BEAT.store(secs(), Ordering::Relaxed);
        take_back();
        Timer::after(PAUSE).await;
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        // Also in a release, whose owner may have opened it meanwhile.
        cable::close();
        take_back();
        AWAY.store(false, Ordering::Relaxed);
        #[cfg(not(feature = "release"))]
        cable::open();
        #[cfg(feature = "release")]
        if port::wants_open() {
            cable::listen();
        }
        port::hush(false);
    }
}

struct Window {
    shown: Instant,
    last: Progress,
}

impl Outside for Window {
    async fn look(&mut self, p: &Progress) -> Look {
        Timer::after_millis(250).await;
        BEAT.store(secs(), Ordering::Relaxed);
        let moved = p.read != self.last.read || p.written != self.last.written;
        if p.is_used != self.last.is_used || moved && self.shown.elapsed() >= SHOW {
            (self.shown, self.last) = (Instant::now(), *p);
            talk(|t| t.news = Some(*p));
            crate::input::offer(crate::input::What::Services);
        }
        // The last one that changed nothing is for the time without work.
        if self.shown.elapsed() >= Duration::from_secs(20) {
            self.shown = Instant::now();
            talk(|t| t.news = Some(*p));
            crate::input::offer(crate::input::What::Services);
        }
        let end = talk(|t| t.end).or_else(|| crate::card::is_lost().then_some(End::Failed));
        Look { now: Instant::now().as_millis(), has_power: live::on_usb(), end }
    }
}

/// Gives the card away until it is over. `buf` is for the data.
pub async fn run(card: impl BlockDevice, unit: Unit, limits: Limits, buf: &mut [Sector]) -> Summary {
    let port = Port::take().await;
    let mac = esp_hal::efuse::base_mac_address();
    let mut serial = [0; 12];
    for (to, half) in serial.iter_mut().zip(mac.as_bytes().iter().flat_map(|b| [b >> 4, b & 15])) {
        *to = b"0123456789ABCDEF"[usize::from(half)];
    }
    // The number is Espressif's for a drive made with their own library. See
    // docs/WORKING.md on what a product needs.
    let id = Identity {
        vendor: 0x303A,
        product: 0x4002,
        maker: "HandOS",
        name: "HandOS card",
        serial: core::str::from_utf8(&serial).unwrap_or("0"),
    };
    // What arrives for the two ways to us, of 64 bytes each.
    let mut arrivals = [0; 256];
    // SAFETY: nobody else uses this unit. The serial port's driver has the pins
    // for ever, but is cut off from them while `port` is there.
    let usb = unsafe { Usb::new_fs(USB_FS::steal(), GPIO20::steal(), GPIO19::steal()) };
    let driver = Driver::new(usb, &mut arrivals, Config::default());
    let mut window = Window { shown: Instant::now(), last: Progress::default() };
    let done = hand_usb::lend(driver, card, unit, &id, limits, buf, &mut window).await;
    port.give_back().await;
    println!("hand_reader {done:?}");
    done
}

/// A computer that is there when the cable comes in. A release sees none, as it
/// is off the bus: there the owner begins on the page.
pub async fn watch() {
    let mut arrival = Arrival::new();
    loop {
        Timer::after_secs(if live::on_usb() { 1 } else { 5 }).await;
        if is_on() {
            continue;
        }
        // A number that each millisecond of a computer counts up.
        let frame = USB_DEVICE::regs().fram_num().read().sof_frame_index().bits();
        let notice = match arrival.step(live::on_usb(), frame.into()) {
            Some(Link::Computer) => Notice::UsbConnected,
            Some(Link::Unplugged) => Notice::UsbGone,
            None => continue,
        };
        crate::input::send(crate::input::What::Notice(notice)).await;
    }
}

/// The steps of a first trial, one a little further than the other. Each has an
/// end, whatever the computer does.
#[cfg(not(feature = "release"))]
#[derive(Clone, Copy, Debug)]
pub enum Trial {
    /// Only the line changes hands, and nobody answers on it.
    Bare,
    /// A drive without a card in it.
    Empty,
    /// The card, to be read only.
    Look,
    /// As the owner gets it.
    Whole,
}

/// The trial that was asked for, and after how many seconds it ends.
#[cfg(not(feature = "release"))]
static TRIAL: Mutex<Cs, Cell<Option<(Trial, u32)>>> = Mutex::new(Cell::new(None));

/// The console's `reader [bare|empty|look] SECONDS`.
#[cfg(not(feature = "release"))]
pub fn command(mut words: core::str::SplitWhitespace<'_>) {
    let mut next = words.next();
    let trial = match next {
        Some("bare") => Trial::Bare,
        Some("empty") => Trial::Empty,
        Some("look") => Trial::Look,
        _ => Trial::Whole,
    };
    if !matches!(trial, Trial::Whole) {
        next = words.next();
    }
    let Some(secs @ 5..=600) = next.and_then(|n| n.parse().ok()) else {
        println!("hand_error reader [bare|empty|look] SECONDS, 5 to 600");
        return;
    };
    if is_on() || is_hindered() {
        println!("hand_error not now: on trial, in use, or no power at the cable");
        return;
    }
    println!("hand_ok");
    TRIAL.lock(|t| t.set(Some((trial, secs))));
    match trial {
        Trial::Bare | Trial::Empty => crate::card::TRY.signal(crate::card::Try::Reader),
        // The services let go of the card first, as for the owner.
        Trial::Look | Trial::Whole => crate::input::offer(crate::input::What::Services),
    }
}

/// The interface is to ask for the card, once for each trial.
#[cfg(not(feature = "release"))]
pub fn is_called() -> bool {
    static CALLED: AtomicBool = AtomicBool::new(false);
    let waits = TRIAL.lock(Cell::get).is_some_and(|t| matches!(t.0, Trial::Look | Trial::Whole));
    !CALLED.swap(waits, Ordering::Relaxed) && waits
}

/// How long it may last, and whether nothing may be written. A trial counts once.
pub fn terms() -> (Limits, bool) {
    #[cfg(not(feature = "release"))]
    if let Some((trial, secs)) = TRIAL.lock(Cell::take) {
        return (Limits { all: Some(u64::from(secs) * 1000), ..Limits::USUAL }, matches!(trial, Trial::Look));
    }
    (Limits::USUAL, false)
}

/// It did not come to a session.
pub fn forget_trial() {
    #[cfg(not(feature = "release"))]
    TRIAL.lock(Cell::take);
}

/// [`Trial::Bare`] and [`Trial::Empty`], without any card.
#[cfg(not(feature = "release"))]
pub async fn without_card(buf: &mut [Sector]) {
    /// Nothing ever asks it.
    struct Nothing;
    impl BlockDevice for Nothing {
        type Error = crate::card::Failed;
        async fn read(&mut self, _: u32, _: &mut [Sector]) -> Result<(), Self::Error> {
            Err(crate::card::Failed)
        }
        async fn write(&mut self, _: u32, _: &[Sector]) -> Result<(), Self::Error> {
            Err(crate::card::Failed)
        }
        fn sector_count(&self) -> u32 {
            0
        }
    }
    let Some((trial, secs)) = TRIAL.lock(Cell::take) else { return };
    if matches!(trial, Trial::Bare) {
        let port = Port::take().await;
        // As `esp-hal` does it, but for the unit behind it, which stays off.
        LPWR::regs().usb_conf().modify(|_, w| w.sw_hw_usb_phy_sel().set_bit().sw_usb_phy_sel().set_bit());
        for _ in 0..secs {
            Timer::after_secs(1).await;
            BEAT.store(self::secs(), Ordering::Relaxed);
        }
        port.give_back().await;
        println!("hand_reader bare done");
        return;
    }
    let all = Some(u64::from(secs) * 1000);
    let unit = Unit { present: false, ..Unit::new(0, true) };
    run(Nothing, unit, Limits { all, ..Limits::USUAL }, buf).await;
}

/// The words for the page.
pub fn back(s: &Summary) -> hand_apps::services::Back {
    lend::back(s.end)
}
