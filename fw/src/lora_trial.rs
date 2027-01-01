//! The first packets by LoRa: a firmware for the bench only, built with the
//! feature `lora-trial`, in place of the radio that listens for the mesh.
//!
//! The owner allowed this on 31 December 2026: a few very short packets on a
//! quiet frequency in the band of the United States, as weak as the chip can,
//! through the antenna in the case. So all of that is fixed here, and the
//! console can only say "now", once after each start. They hold a pattern and
//! nothing about the device, and are nothing that a mesh would pass on.
//!
//! The crate below listens before each packet, asks what the law allows, and
//! resets the chip if the end of a packet does not come.
use crate::{
    lora::{Parts, Wire},
    spi,
};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex as Cs, signal::Signal};
use embassy_time::{Delay, Duration, Instant, Timer};
use hand_radio::{
    Airtime, AntennaFitted, Bandwidth, Coding, Link, Listen, Pins, Radio, Region, SYNC_PRIVATE, SendError, Spreading,
    T_DECK_PRO,
};

pub static NOW: Signal<Cs, ()> = Signal::new();

/// Between the channels of LoRaWAN for devices and those for its stations,
/// and far from those of MeshCore and Meshtastic.
const LINK: Link = Link {
    frequency_hz: 919_300_000,
    bandwidth: Bandwidth::Khz125,
    spreading: Spreading::Sf7,
    coding: Coding::Of5,
    preamble: 16,
    sync_word: SYNC_PRIVATE,
};
/// As weak as the chip can: an eighth of a milliwatt.
const POWER_DBM: i8 = -9;
/// What nobody knows is taken for too much: that of a perfect half wave.
const ANTENNA: AntennaFitted = AntennaFitted::confirmed_by_owner(215);
const PACKETS: [&[u8]; 3] = [b"TEST 1 TEST 1", b"TEST 2 TEST 2", b"TEST 3 TEST 3"];
const TRIES: usize = 5;

#[embassy_executor::task]
pub async fn run(bus: &'static spi::Bus, p: Parts) {
    let pins = Pins { reset: p.reset, busy: p.busy, dio1: p.dio1, power: p.supply };
    let mut radio = Radio::new(Wire { bus, cs: p.cs }, pins, Delay, T_DECK_PRO);
    NOW.wait().await;
    let how = Listen::Continuous { boosted: true };
    if let Err(e) = radio.listen(LINK, how).await {
        println!("hand_error trial listen {e:?}");
        _ = radio.off();
        return;
    }
    Timer::after(Duration::from_millis(50)).await;
    let (mut least, mut most) = (i16::MAX, i16::MIN);
    for _ in 0..100 {
        if let Ok(l) = radio.level().await {
            (least, most) = (least.min(l), most.max(l));
        }
        Timer::after(Duration::from_millis(10)).await;
    }
    println!("hand_trial khz={} noise least={least} most={most}", LINK.frequency_hz / 1000);
    radio.enable_transmit(Region::Us902, ANTENNA, Airtime::never_used());
    'all: for (i, data) in (1..).zip(PACKETS) {
        for _ in 0..TRIES {
            let start = Instant::now();
            match radio.send(data, POWER_DBM, start.as_millis()).await {
                Ok(s) => {
                    let took = start.elapsed().as_micros();
                    println!("hand_trial sent={i} power={} airtime_us={} took_us={took}", s.power_dbm, s.airtime_us);
                    break;
                }
                // Somebody else has the channel.
                Err(SendError::Busy) => println!("hand_trial busy={i}"),
                Err(e) => {
                    println!("hand_error trial packet={i} {e:?}");
                    break 'all;
                }
            }
            Timer::after(Duration::from_secs(2)).await;
        }
        let health = radio.check().await;
        let (status, errors) = radio.state();
        println!("hand_trial after={i} {health:?} status={status:#04x} errors={errors:#06x}");
        Timer::after(Duration::from_secs(2)).await;
    }
    _ = radio.disable_transmit();
    let counts = radio.statistics();
    _ = radio.off();
    println!("hand_trial end sent={} starts={}", counts.sent, counts.starts);
}
