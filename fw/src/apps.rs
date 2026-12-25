//! Rune apps in the interface: the desk with the editor and the app that
//! runs, on this side of the link; and a caretaker on core 0 that starts Rune
//! and puts a new one in the place of a dead one.
use crate::{memory, rune};
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex as Cs, once_lock::OnceLock, signal::Signal};
use esp_println::println;
use hand_apps::{
    bench::Memory,
    fake::{Fake, rune::Desk},
    services::{Programs as _, RunState},
};
use hand_rune_abi::{host::Phase, link::Link};

/// The words of the link, which lie in the desk's memory.
static RING: OnceLock<&'static [AtomicU32]> = OnceLock::new();

#[derive(Clone, Copy, PartialEq, Eq)]
enum Want {
    /// What the interface has already put into the link is for this one.
    First,
    /// The link has to be made again.
    New,
}
static WANT: Signal<Cs, Want> = Signal::new();
static STARTED: Signal<Cs, rune::State> = Signal::new();

/// 800 KB. Only on a stack that has room for the desk three times.
pub fn desk() -> Option<&'static mut Desk> {
    let memory = memory::psram().write(Memory::new());
    let (desk, ring) = memory::psram().write(Desk::for_rune(memory)?);
    RING.init(ring).ok()?;
    Some(desk)
}

/// On core 0, where Rune's thread is.
#[embassy_executor::task]
pub async fn care() {
    let ring = *RING.get().await;
    loop {
        let want = WANT.wait().await;
        let state = rune::start(ring, want == Want::New).await;
        println!("hand_rune {state:?}");
        STARTED.signal(state);
    }
}

/// For the owner, when an app cannot start.
fn why(s: rune::State) -> &'static str {
    match s {
        rune::State::Missing => "Rune is not installed",
        rune::State::Damaged => "Rune is damaged. Install it again",
        rune::State::Version => "Rune and HandOS are not of the same version",
        _ => "Rune does not fit into the memory",
    }
}

/// What the interface knows of all this.
#[derive(Default)]
pub struct Apps {
    asked: bool,
    active: bool,
}

impl Apps {
    fn ask(&mut self, w: Want) {
        if !core::mem::replace(&mut self.asked, true) {
            WANT.signal(w);
        }
    }

    /// Makes Rune ready before the first app is opened: it needs a second for
    /// itself.
    pub fn prepare(&mut self) {
        self.ask(Want::First);
    }

    /// An app runs, or is about to.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Handles what came from Rune. True if something changed that can be seen.
    pub fn step(&mut self, sys: &mut Fake, now: u64) -> bool {
        let started = STARTED.try_take();
        self.asked &= started.is_none();
        let mut seen = sys.poll_rune(now);
        let mut phase = Phase::Idle;
        sys.stage(&mut |session, _, services, _| {
            if let Some(state) = started.filter(|s| *s != rune::State::On)
                && session.phase() != Phase::Dead
            {
                session.give_up(services, why(state));
            }
            if started.is_some() && session.phase() == Phase::Dead {
                // Without an image the next app gets a link to nobody, and
                // then the same answer.
                let ring = RING.try_get().filter(|_| rune::state() != rune::State::On);
                if let Some(link) = ring.and_then(|r| Link::create(r)).or_else(rune::link) {
                    session.buried(services, link);
                    seen = true;
                }
            }
            phase = session.phase();
        });
        match phase {
            Phase::Dead => self.ask(Want::New),
            Phase::Starting if rune::state() != rune::State::On => self.ask(Want::First),
            _ => {}
        }
        let active = !matches!(phase, Phase::Idle | Phase::Ended | Phase::Failed);
        if core::mem::replace(&mut self.active, active) || active {
            rune::COMPILING.store(sys.progress().1 == RunState::Starting, Ordering::Relaxed);
        }
        self.tell();
        seen
    }

    /// Whatever the interface did, there may be something for Rune.
    pub fn tell(&self) {
        if self.active {
            rune::wake();
        }
    }
}
