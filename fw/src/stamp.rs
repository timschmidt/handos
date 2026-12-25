//! Proof of work for the mesh, on a thread of core 0 that gives way to
//! everything but Rune, with which it takes turns.
//!
//! One job at a time. It holds nothing secret and can be put away: a paused
//! one comes back with all its work done so far taken off.
use crate::{memory, sha, ui};
use embassy_futures::yield_now;
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex as Cs, signal::Signal};
use embassy_time::Timer;
use esp_hal::system::Cpu;
use esp_rtos::{embassy::Executor, thread};
use hand_rns::stamp::{Job, STAMP, Search};
use static_cell::StaticCell;

pub enum Outcome {
    #[cfg_attr(feature = "lab", expect(dead_code, reason = "the bench only asks whether"))]
    Found([u8; STAMP]),
    /// For [`begin`] at another time, also after a restart.
    Paused(Job),
}

/// What became of the last [`begin`].
pub static OUTCOME: Signal<Cs, Outcome> = Signal::new();
static BEGIN: Signal<Cs, Job> = Signal::new();
static PAUSE: Signal<Cs, ()> = Signal::new();
static TASKS: StaticCell<Executor> = StaticCell::new();

/// Tries between two looks around: a third of a millisecond.
const TRIES: u32 = 64;

/// A job that is still at work is forgotten; pause it first to keep it.
pub fn begin(job: Job) {
    OUTCOME.reset();
    PAUSE.reset();
    BEGIN.signal(job);
}

/// For low battery, or when the message was taken back.
pub fn pause() {
    PAUSE.signal(());
}

pub fn start() {
    // SAFETY: the bytes of a stack need not be initialised.
    let stack = unsafe { memory::psram::<thread::Stack<{ 8 * 1024 }>>().assume_init_mut() };
    memory::paint("stamps", stack);
    thread::ThreadSpawner::from_static(stack)
        .with_name("stamps")
        .with_priority(0)
        .with_pinned_to(Cpu::ProCpu)
        .spawn(|| TASKS.init(Executor::new()).run(|s| s.spawn(run().unwrap())))
        .detach();
}

#[embassy_executor::task]
async fn run() {
    loop {
        let mut search = Search::from(BEGIN.wait().await);
        while !BEGIN.signaled() {
            if PAUSE.try_take().is_some() {
                OUTCOME.signal(Outcome::Paused(search.job()));
                break;
            }
            while ui::wants_all() {
                Timer::after_millis(1).await;
            }
            let found = {
                let mut unit = sha::UNIT.lock().await;
                let Some(unit) = unit.as_mut() else { break };
                search.step_with(unit, TRIES)
            };
            if let Some(stamp) = found {
                OUTCOME.signal(Outcome::Found(stamp));
                break;
            }
            yield_now().await;
        }
    }
}
