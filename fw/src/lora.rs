//! The LoRa radio. It listens for the mesh as long as the owner has it on, and
//! it cannot send.
//!
//! Nothing may be sent before the owner has confirmed the module's band and an
//! antenna: without one the chip can be damaged, and on another band it is not
//! allowed. So `hand-radio` is built here without the code that sends, between
//! it and the bus is a lock that knows the commands of a receiver only, and
//! nobody asks the mesh for a packet of ours. `tools/check_radio.py` looks at
//! the finished firmware for all that.
//!
//! The chip has no supply until [`wish`] has come, thus not before the owner's
//! settings were read, whatever this start came from. One that does not answer
//! or stays busy is left alone after a few tries, and the bus is never held
//! while we wait for it.
#![cfg_attr(feature = "lora-trial", allow(dead_code, reason = "the trial has the radio"))]
use crate::{input, live, memory, nap, spi, system::System};
use core::{
    cell::Cell,
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};
use embassy_futures::select::{Either4, select4};
use embassy_sync::{
    blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs},
    channel::Channel,
    once_lock::OnceLock,
    signal::Signal,
};
use embassy_time::{Delay, Duration, Instant, block_for};
use embedded_hal_async::spi::{ErrorType, Operation, SpiBus, SpiDevice};
use esp_hal::gpio::{Input, Output};
use hand_apps::Notice;
use hand_meshcore::{model::Signal as Heard, presets::USA};
use hand_radio::{
    Bandwidth, Coding, Link, Listen, Listener, MAX_PACKET, Pins, Radio, SYNC_PRIVATE, Spreading, T_DECK_PRO,
    listener::State,
};

// A build with the code that sends must not exist, but for the trial at the
// bench, which has another task for the radio.
const _: () = assert!(hand_radio::CAN_TRANSMIT == cfg!(feature = "lora-trial"));
#[cfg(all(feature = "lora-trial", feature = "release"))]
compile_error!("the trial of sending is for the bench only");

/// Where MeshCore is in the United States. Nobody can choose another place
/// yet: the region is hidden as long as nothing is sent.
const LINK: Link = Link {
    frequency_hz: USA.frequency_hz,
    bandwidth: Bandwidth::Khz62,
    spreading: Spreading::Sf7,
    coding: Coding::Of5,
    preamble: USA.preamble(),
    sync_word: SYNC_PRIVATE,
};
const _: () = assert!(USA.bandwidth_hz == 62_500 && USA.spreading_factor == 7 && USA.coding_rate == 5);

/// Half of what the chip allows.
const KHZ: u32 = 8000;
/// The chip says that it is busy only so long after its last command, and
/// nobody may ask before (data sheet 8.3.1: 600 ns).
const TELLS: Duration = Duration::from_micros(1);
/// Whether it still works.
const CHECK_MS: u64 = 60_000;

pub struct Parts {
    /// High: nobody else's words are for it.
    pub cs: Output<'static>,
    /// Low, as the chip has no supply.
    pub reset: Output<'static>,
    pub supply: Output<'static>,
    pub busy: Input<'static>,
    pub dio1: Input<'static>,
}

/// The radio's share of the bus. Nobody goes around the lock with it, but for
/// the trial.
pub(crate) struct Wire {
    pub(crate) bus: &'static spi::Bus,
    pub(crate) cs: Output<'static>,
}

/// The chip is selected, and is not any more when this goes, also if somebody
/// stops waiting in the middle.
struct Turn<'a> {
    bus: spi::Taken,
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
        let mut bus = spi::take(self.bus).await;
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

#[cfg(not(feature = "release"))]
pub type Places = heapless::Vec<u32, 16>;
/// What the bench wants.
#[cfg(not(feature = "release"))]
pub enum Ask {
    /// One line about everything.
    Tell,
    /// Switch it on, ask who it is, switch it off. It does not listen.
    Look,
    /// Levels on these frequencies, in kHz.
    Floor(Places),
    /// The same in the mesh's narrow channel, without breaks and in turns.
    Compare(Places),
    /// Without breaks, in turns with sleep, or as the battery wants it.
    How(Option<bool>),
}
#[cfg(not(feature = "release"))]
pub static ASK: Channel<Cs, Ask, 2> = Channel::new();

/// Where to listen for noise, in kHz: in the places where television, telephones and pagers are strong in the
/// United States, and in the bands that such modules are made for.
#[cfg(not(feature = "release"))]
pub const PLACES: [u32; 14] = [
    315_000, 433_920, 470_000, 490_000, 510_000, 740_000, 779_000, 868_300, 880_000, 902_500, 910_525, 915_000,
    927_500, 930_000,
];

/// Where the bench unit heard a strong station, where it heard only itself, and the mesh.
#[cfg(not(feature = "release"))]
pub const FEW: [u32; 4] = [740_000, 510_000, 880_000, 910_525];

static WISH: Signal<Cs, bool> = Signal::new();
/// For the page of the radios.
static FAILS: AtomicBool = AtomicBool::new(false);

struct Packet {
    data: [u8; MAX_PACKET],
    len: usize,
    signal: Heard,
}
type Packets = Channel<Cs, Packet, 4>;
/// In PSRAM, on the way to the services.
static HEARD: OnceLock<&'static Packets> = OnceLock::new();
/// So many found no place there.
static LOST: AtomicU32 = AtomicU32::new(0);

/// Whether the owner has it on.
pub fn wish(on: bool) {
    static LAST: Mutex<Cs, Cell<bool>> = Mutex::new(Cell::new(false));
    if LAST.lock(|l| l.replace(on)) != on {
        WISH.signal(on);
    }
}

/// Gives the services one packet: to check a signature takes a while. Nothing
/// ever goes the other way.
#[inline(never)]
pub fn trade(sys: &mut System) -> Option<Notice> {
    let fails = FAILS.load(Ordering::Relaxed);
    let mut news = (core::mem::replace(&mut sys.rest.mesh_fails, fails) != fails).then_some(Notice::Changed);
    let packets = HEARD.try_get()?;
    if let Ok(p) = packets.try_receive() {
        let start = Instant::now();
        let heard = sys.talk.receive(p.data.get(..p.len)?, p.signal);
        println!("hand_lora given ms={} news={}", start.elapsed().as_millis(), heard.is_some());
        news = heard.or(news);
        let pins = sys.talk.pins();
        sys.map.set_pins(pins);
        if !packets.is_empty() {
            input::offer(input::What::Services);
        }
    }
    // What it wanted to try again, and gives up as nothing is sent.
    sys.talk.tick().or(news)
}

fn ms() -> u64 {
    Instant::now().as_millis()
}

/// To sleep between listening windows while on battery. Not before the unit
/// has shown that it hears in turns what it hears without breaks: `lora
/// compare`, and packets.
const TURNS_ON_BATTERY: bool = false;

/// Asleep nearly half of the time it misses packets with a short preamble,
/// which older nodes send. So it never does that on USB.
fn how(fixed: Option<bool>) -> Listen {
    if fixed.unwrap_or(!TURNS_ON_BATTERY || live::on_usb()) { Listen::Continuous { boosted: true } } else { TURNS }
}
const TURNS: Listen = Listen::DutyCycled { shortest_preamble: LINK.preamble };

type Ears = Listener<Wire, Output<'static>, Input<'static>, Input<'static>, Output<'static>, Delay>;

/// It uses the SPI bus, so this must not be [`memory::far`].
#[embassy_executor::task]
pub async fn run(bus: &'static spi::Bus, p: Parts) {
    let pins = Pins { reset: p.reset, busy: p.busy, dio1: p.dio1, power: p.supply };
    let radio = Radio::receiver(Wire { bus, cs: p.cs }, pins, Delay, T_DECK_PRO);
    let mut ears = Listener::new(radio, Delay, LINK, how(None));
    if let Some(place) = memory::try_psram::<Packets>() {
        _ = HEARD.init(place.write(Channel::new()));
    }
    let mut on = false;
    #[cfg_attr(feature = "release", expect(unused_mut, reason = "only the bench changes it"))]
    let mut steady = None;
    let mut was = State::Off;
    #[cfg(not(feature = "release"))]
    let mut last = Heard { rssi_dbm: 0, snr_quarter_db: 0 };
    let mut buf = [0; MAX_PACKET];
    loop {
        ears.switch(on, how(steady), ms()).await;
        if ears.state() != was {
            was = ears.state();
            match was {
                State::Off => println!("hand_lora off"),
                State::Listening => println!("hand_lora listens"),
                State::GivenUp(e) => {
                    nap::note(nap::Fault::Lora);
                    println!("hand_error lora given up {e:?}");
                }
            }
            FAILS.store(matches!(was, State::GivenUp(_)), Ordering::Relaxed);
            input::offer(input::What::Services);
        }
        #[cfg(not(feature = "release"))]
        let asked = ASK.receive();
        // Nobody can ask.
        #[cfg(feature = "release")]
        let asked = core::future::pending();
        // One that is off needs no look.
        let check = async {
            match was {
                State::Off => core::future::pending().await,
                _ => crate::awake::round(CHECK_MS).await,
            }
        };
        match select4(WISH.wait(), asked, ears.wait(), check).await {
            Either4::First(wanted) => on = wanted,
            #[cfg(not(feature = "release"))]
            Either4::Second(Ask::Tell) => {
                ears.check().await;
                tell(&ears.report(ms()), last);
            }
            #[cfg(not(feature = "release"))]
            Either4::Second(ask) => answer(&mut ears, ask, &mut steady).await,
            #[cfg(feature = "release")]
            Either4::Second(()) => {}
            Either4::Third(()) => {
                let Some(r) = ears.take(&mut buf).await else { continue };
                nap::note(nap::Fault::Packet);
                // What it says is nobody's business here, only how it came.
                println!("hand_lora packet len={} rssi={} snr_quarters={}", r.len, r.rssi_dbm, r.snr_quarter_db);
                let signal = Heard { rssi_dbm: r.rssi_dbm, snr_quarter_db: r.snr_quarter_db };
                #[cfg(not(feature = "release"))]
                {
                    last = signal;
                }
                let packet = Packet { data: buf, len: r.len.into(), signal };
                if HEARD.try_get().is_some_and(|h| h.try_send(packet).is_ok()) {
                    input::offer(input::What::Services);
                } else {
                    LOST.fetch_add(1, Ordering::Relaxed);
                }
            }
            Either4::Fourth(()) => ears.check().await,
        }
    }
}

#[cfg(not(feature = "release"))]
#[inline(never)]
fn tell(r: &hand_radio::listener::Report, last: Heard) {
    let state = match r.state {
        State::Off => "off",
        State::Listening if r.in_turns => "turns",
        State::Listening => "steady",
        State::GivenUp(_) => "given_up",
    };
    let ((status, errors), (refused, which)) = (r.chip, r.refused);
    println!("hand_lora {state} status={status:#04x} errors={errors:#06x} heard_s={}", r.ms / 1000);
    println!(
        "hand_lora packets={} damaged={} lost={} last_rssi={} last_snr_quarters={}",
        r.counts.received,
        r.counts.damaged,
        LOST.load(Ordering::Relaxed),
        last.rssi_dbm,
        last.snr_quarter_db
    );
    println!(
        "hand_lora starts={} false_alarms={} refused={refused} which={which:#04x}",
        r.counts.starts, r.false_alarms
    );
}

#[cfg(not(feature = "release"))]
async fn answer(ears: &mut Ears, ask: Ask, steady: &mut Option<bool>) {
    match ask {
        // Done already.
        Ask::Tell => {}
        Ask::Look => match ears.look(ms()).await {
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
        },
        // Mostly the noise of the chip itself, wherever it listens. Only a strong sender nearby stands out, and only
        // if module and antenna let it through.
        Ask::Floor(all) => {
            for khz in &all {
                let link = Link { frequency_hz: khz.saturating_mul(1000), bandwidth: Bandwidth::Khz500, ..LINK };
                match ears.levels(link, Listen::Continuous { boosted: true }, ms()).await {
                    Ok(l) => {
                        println!("hand_lora floor khz={khz} least={} middle={} most={}", l.least, l.middle, l.most)
                    }
                    Err(e) => println!("hand_error lora floor khz={khz} {e:?}"),
                }
            }
            println!("hand_lora floor end");
        }
        // A station that stands out in both was heard in both: then the receiver runs in turns, on the right frequency.
        Ask::Compare(all) => {
            for khz in &all {
                let link = Link { frequency_hz: khz.saturating_mul(1000), ..LINK };
                // With the same gain as in turns.
                for (name, how) in [("steady", Listen::Continuous { boosted: false }), ("turns", TURNS)] {
                    match ears.levels(link, how, ms()).await {
                        Ok(l) => println!(
                            "hand_lora compare khz={khz} {name} least={} middle={} most={}",
                            l.least, l.middle, l.most
                        ),
                        Err(e) => println!("hand_error lora compare khz={khz} {name} {e:?}"),
                    }
                }
            }
            println!("hand_lora compare end");
        }
        Ask::How(fixed) => *steady = fixed,
    }
}
