//! Random numbers for keys.
//!
//! The chip's generator is only truly random while the radio runs, or while
//! an ADC feeds it noise, and that must not happen together with the radio.
//! So the ADC gives a seed at the start, before there is a radio, and from
//! then on each request hashes the state onwards together with what the chip's
//! generator says. Nobody who learns the state later can go back.
use crate::charge::Guarded;
use core::cell::Cell;
use embassy_sync::blocking_mutex::{Mutex, raw::CriticalSectionRawMutex as Cs};
use esp_hal::{
    delay::Delay,
    peripherals::{ADC1, RNG},
    rng::{Rng, Trng, TrngSource},
};
use sha2::{Digest, Sha256};

static STATE: Mutex<Cs, Cell<Option<[u8; 32]>>> = Mutex::new(Cell::new(None));

/// Before the radio is ever started, and while nobody else sets up hardware.
/// esp-hal changes registers here that hold the clocks and resets of all
/// peripherals, without the lock that it uses for them elsewhere: a change of
/// the other core in the same moment would be lost.
pub fn start(rng: RNG<'static>, adc: ADC1<'static>, _: Guarded) {
    let noise = TrngSource::new(rng, adc);
    let Ok(dice) = Trng::try_new() else {
        // No seed at all: whoever wants numbers stops the device. The charger
        // has its guard already, and keeps it after each start.
        return println!("hand_error the chip gives no random numbers");
    };
    let mut hash = Sha256::new();
    // Far more than the 32 bytes that are wanted, and slowly.
    for _ in 0..32 {
        let mut b = [0; 32];
        Delay::new().delay_micros(100);
        dice.read(&mut b);
        hash.update(b);
    }
    drop((dice, noise));
    STATE.lock(|s| s.set(Some(hash.finalize().into())));
}

/// Instead of [`start`], for trying the device without it: nothing made from
/// these numbers may be kept.
pub fn poor() {
    let mut seed = [0; 32];
    Rng::new().read(&mut seed);
    STATE.lock(|s| s.set(Some(seed)));
}

/// Fills `out`, or stops the device if there never was a seed. The services
/// call this for keys and nonces.
pub fn fill(out: &mut [u8]) {
    for part in out.chunks_mut(32) {
        let mut fresh = [0; 32];
        Rng::new().read(&mut fresh);
        let made: [u8; 32] = STATE.lock(|s| {
            let old = s.get().expect("the dice were not started");
            let hash = |use_: u8| Sha256::new().chain_update(old).chain_update(fresh).chain_update([use_]).finalize();
            s.set(Some(hash(1).into()));
            hash(2).into()
        });
        part.copy_from_slice(&made[..part.len()]);
    }
}
