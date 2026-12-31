//! This firmware on trial: `hand-trial` on the partition `otadata`.
use crate::{charge, flash, input, last, parts, restart, ui};
use core::sync::atomic::{AtomicBool, Ordering};
use embassy_time::{Instant, Timer};
use hand_trial::Begin;

/// As long as this everything has to go well.
const WELL_SECS: u64 = 60;

static ON_TRIAL: AtomicBool = AtomicBool::new(false);

pub fn is_on() -> bool {
    ON_TRIAL.load(Ordering::Relaxed)
}

/// Counts this start, and gives way to the other firmware after too many.
/// Straight after [`flash::start`]: what stops the device earlier than here is
/// not counted.
pub async fn begin() {
    let Some(mut data) = flash::area(flash::OTADATA) else { return println!("hand_error no boot data") };
    let begun = hand_trial::begin(&mut data, 0, flash::running()).await;
    crate::say::mark("hand_trial slot=");
    println!("hand_trial slot={} {begun:?}", flash::running());
    match begun {
        Ok(Begin::Trial { .. } | Begin::NoWayBack) => ON_TRIAL.store(true, Ordering::Relaxed),
        // The other one sets the charger's limits a second from now.
        Ok(Begin::WentBack) => restart::now(),
        Ok(Begin::Settled) | Err(_) => {}
    }
}

/// Waits until this start has gone well, and ends the trial if nothing was
/// left out.
pub async fn get_well() {
    Timer::at(Instant::from_secs(WELL_SECS)).await;
    while !is_well().await {
        println!("hand_trial not well yet");
        Timer::after_secs(5).await;
    }
    last::reached(last::Step::Well);
    if !is_on() || !parts::is_all() {
        return;
    }
    let Some(mut data) = flash::area(flash::OTADATA) else { return };
    let done = hand_trial::healthy(&mut data, 0, flash::running()).await;
    println!("hand_trial passed {done:?}");
    if done.is_ok() {
        ON_TRIAL.store(false, Ordering::Relaxed);
    }
}

/// The guard works, and the interface has drawn and takes its events.
async fn is_well() -> bool {
    if charge::state().is_err() || !ui::has_drawn() || input::events().is_full() {
        return false;
    }
    input::send(input::What::Live).await;
    Timer::after_secs(2).await;
    input::events().is_empty()
}

/// Before a restart that somebody wants: it is no failure of this firmware.
pub async fn pardon() {
    if let (true, Some(mut data)) = (is_on(), flash::area(flash::OTADATA)) {
        println!("hand_trial pardon {:?}", hand_trial::pardon(&mut data, 0, flash::running()).await);
    }
}
