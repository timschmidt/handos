//! Bluetooth: the controller for [`hand_blue`], and who may stop it.
//!
//! Without the feature nothing of this is linked. With it, nothing runs and no
//! memory of the heap is taken until the owner switches Bluetooth on. While the
//! controller runs, the device does not sleep between events: it has not been
//! tried whether the controller lives with that.
use crate::{memory, system::System};
use alloc::boxed::Box;
use bt_hci_transport::{PacketToController, PacketToHost, Transport};
use embassy_futures::select::select;
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex as Cs, once_lock::OnceLock};
use embassy_time::Instant;
use esp_hal::peripherals::BT;
use esp_radio::ble::{
    Config,
    controller::{BleConnector, BleConnectorError},
};
use hand_apps::{Id, Shell};
use hand_blue::host::{self, NoRadio, Rest, Source, Times};
use hand_system::keyboards::{Now, Stroke};

/// Between the interface and the radio, in PSRAM.
pub type Line = hand_blue::Line<Cs>;
pub static LINE: OnceLock<&'static Line> = OnceLock::new();
static REST: Rest<Cs> = Rest::new();

/// The controller runs, for whatever.
#[cfg(feature = "doze")]
pub fn is_running() -> bool {
    REST.is_running()
}

pub type Resting = host::Resting<'static, Cs>;

/// For whoever is about to need so much of the heap: stops the controller if
/// that is not there beside it, and keeps it from starting meanwhile. Until the
/// answer is dropped.
pub async fn make_room(bytes: usize) -> Option<Resting> {
    let beside = REST.is_running() && esp_alloc::HEAP.free() >= bytes + RESERVE;
    if beside { None } else { Some(REST.ask().await) }
}

/// Takes something of the heap. If there is not enough, once more without the
/// controller, which then stays off as long as the answer is held.
pub async fn with_room<T>(mut take: impl FnMut() -> Option<T>) -> Option<(T, Option<Resting>)> {
    if let Some(t) = take() {
        return Some((t, None));
    }
    if !REST.is_running() {
        return None;
    }
    println!("hand_bluetooth makes room, heap free={}", esp_alloc::HEAP.free());
    let resting = REST.ask().await;
    Some((take()?, Some(resting)))
}

/// The radio stops the whole device if it finds none, as in `sound`.
const RESERVE: usize = 8 * 1024;

/// What the controller takes of the heap at most: 35 KB were measured with six
/// connections and a longer list, and it stops the whole device if it finds
/// none.
const NEED: usize = 35 * 1024 + RESERVE;

struct Chip(BT<'static>);

impl Source for Chip {
    type Radio<'a> = Near<'a>;

    fn start(&mut self) -> Result<Near<'_>, NoRadio> {
        let (start, free) = (Instant::now(), esp_alloc::HEAP.free());
        if free < NEED {
            println!("hand_bluetooth waits for memory, heap free={free}");
            return Err(NoRadio::Memory);
        }
        let config = Config::default()
            // One is connected, one is called, and one listens.
            .with_max_connections(3)
            // Each device around is told once a second, as long as the list is
            // long enough. Each time takes some of the heap until we read it.
            .with_scan_duplicate_list_count(40)
            .with_scan_duplicate_refresh_period(1);
        match BleConnector::new(self.0.reborrow(), config) {
            Ok(b) => {
                let after = esp_alloc::HEAP.free();
                let ms = start.elapsed().as_millis();
                println!("hand_bluetooth started_ms={ms} takes={} heap free={after}", free.saturating_sub(after));
                Ok(Near(Box::new(b)))
            }
            Err(e) => {
                println!("hand_bluetooth {e:?}");
                Err(NoRadio::Broken)
            }
        }
    }
}

/// The controller. It holds a packet while the hardware takes it, so it is in
/// internal memory, unlike all else here.
struct Near<'a>(Box<BleConnector<'a>>);

impl Drop for Near<'_> {
    fn drop(&mut self) {
        println!("hand_bluetooth stops, heap free={}", esp_alloc::HEAP.free());
    }
}

impl embedded_io::ErrorType for Near<'_> {
    type Error = BleConnectorError;
}

impl Transport for Near<'_> {
    async fn read<'a, P: PacketToHost<'a>>(&self, rx: &'a mut [u8]) -> Result<P, BleConnectorError> {
        Transport::read(&*self.0, rx).await
    }

    async fn write<P: PacketToController>(&self, tx: &P) -> Result<(), BleConnectorError> {
        Transport::write(&*self.0, tx).await
    }
}

pub fn prepare() {
    _ = LINE.init(memory::place(Line::new));
}

pub async fn run(bt: BT<'static>) {
    let Some(line) = LINE.try_get().copied() else { return };
    host::serve(&mut Chip(bt), line, &REST, &Times::default()).await;
}

// -- for the interface ------------------------------------------------------------

/// Waits for a key, or for something to tell.
pub async fn news() {
    match LINE.try_get() {
        Some(l) => _ = select(l.keys.ready_to_receive(), l.news.ready_to_receive()).await,
        None => core::future::pending().await,
    }
}

/// Lets the screens have the keys that came. True if there were any.
pub fn type_in(shell: &mut Shell, sys: &mut System, now: u64) -> bool {
    let (Some(line), mut any) = (LINE.try_get(), false) else { return false };
    while let Ok(s) = line.keys.try_receive() {
        any |= matches!(s, Stroke::Key(_));
        let change = match s {
            Stroke::Key(c) => Some(c),
            Stroke::Release => None,
        };
        shell.outer_key(sys, change, now);
    }
    any
}

/// Orders and answers. Returns when it wants to be called again.
pub fn trade(shell: &mut Shell, sys: &mut System, now: u64) -> Option<u64> {
    let line = LINE.try_get()?;
    let watched = shell.screen() == Id::Bluetooth;
    let how = Now { ms: now, watched, used: shell.used(), plugged: crate::live::on_usb() };
    if let Some(n) = sys.exchange_keyboards(line, how) {
        shell.notify(sys, n, now);
    }
    sys.keyboards_due()
}

/// For the console.
#[cfg(not(feature = "release"))]
pub fn report() {
    println!("hand_bluetooth runs={} heap free={}", REST.is_running(), esp_alloc::HEAP.free());
    for (ms, event, a, b) in hand_blue::trace::last() {
        println!("hand_bluetooth at={ms} event={event:#04x} {a:#04x} {b:#04x}");
    }
}
