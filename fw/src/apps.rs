//! Rune apps in the interface: the desk with the editor and the app that
//! runs, on this side of the link; and a caretaker on core 0 that starts Rune
//! and puts a new one in the place of a dead one.
use crate::{input, rune, sound, system::System};
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex as Cs, once_lock::OnceLock, signal::Signal};
use hand_apps::services::{Programs as _, RunState};
use hand_system::pieces::Pieces;

/// The words of the link, which lie in the desk's memory.
pub static RING: OnceLock<&'static [AtomicU32]> = OnceLock::new();

#[derive(Clone, Copy)]
enum Want {
    Start,
    End,
}
enum Done {
    Started(rune::State),
    Ended,
}
static WANT: Signal<Cs, Want> = Signal::new();
static DONE: Signal<Cs, Done> = Signal::new();

/// On core 0, where Rune's thread is. Once there are services: also without
/// Rune somebody has to say so.
pub async fn care() {
    let Some(ring) = RING.try_get().copied() else { return };
    loop {
        DONE.signal(match WANT.wait().await {
            // The interface has made the link, and may have used it already.
            Want::Start => {
                let state = rune::start(ring, false).await;
                println!("hand_rune {state:?}");
                Done::Started(state)
            }
            Want::End => {
                rune::end().await;
                Done::Ended
            }
        });
        // The interface may be waiting for nothing else.
        input::send(input::What::Services).await;
    }
}

/// For the owner, when an app cannot start.
fn why(s: rune::State) -> &'static str {
    match s {
        rune::State::Missing => "Rune is not installed",
        rune::State::Damaged => "Rune is damaged. Install it again",
        rune::State::Unsigned => "Install Rune again: its signature is not right",
        rune::State::LeftOut => "Rune was left out of this start",
        rune::State::Resting => "Rune is being updated. Try again soon",
        rune::State::Version => "Rune and HandOS are not of the same version",
        _ => "Rune does not fit into the memory",
    }
}

/// What lies beside Rune in its image, to all who use it; or nothing more.
pub fn give(sys: &mut System, pieces: &Pieces) {
    sys.set_pieces(pieces);
    sound::set_lexicon(pieces.lexicon);
}

/// What the interface knows of all this.
#[derive(Default)]
pub struct Apps {
    asked: bool,
    active: bool,
    /// Rune was ended for an update.
    rests: bool,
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
        self.ask(Want::Start);
    }

    /// An app runs, or is about to.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Handles what came from Rune. True if something changed that can be seen.
    pub fn step(&mut self, sys: &mut System) -> bool {
        let mut seen = sys.poll_rune();
        let done = DONE.try_take();
        self.asked &= done.is_none();
        match done {
            Some(Done::Started(rune::State::On)) | None => {}
            Some(Done::Started(s)) => sys.refuse_rune(why(s)),
            Some(Done::Ended) => {
                // This makes the link anew, so there must be no Rune now.
                self.rests = rune::should_rest();
                if sys.rune_is_dead() || self.rests {
                    sys.bury_rune();
                }
                seen = true;
                if self.rests {
                    sys.close_reference();
                    give(sys, &Pieces::NONE);
                    rune::RESTS.signal(());
                } else {
                    self.ask(Want::Start);
                }
            }
        }
        let run = sys.progress().1;
        if sys.rune_is_dead() {
            self.ask(Want::End);
        } else if (run == RunState::Starting || sys.is_waking()) && rune::state() != rune::State::On {
            self.ask(Want::Start);
        }
        if !rune::should_rest() {
            if core::mem::take(&mut self.rests) {
                // The new image brings its own.
                if let Some(book) = rune::reference() {
                    sys.open_reference(book);
                }
                give(sys, &rune::pieces());
                self.ask(Want::Start);
            }
        } else if !self.rests && !self.active {
            // A person's app is not cut off: then there is no update now.
            self.ask(Want::End);
        }
        // Also one that works without a screen, because its time has come.
        let starts = matches!(run, RunState::Starting | RunState::Slow);
        let active = starts || run == RunState::Open || sys.is_waking();
        if core::mem::replace(&mut self.active, active) || active {
            rune::COMPILING.store(starts, Ordering::Relaxed);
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
