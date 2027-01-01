//! Rune apps in the interface: the desk with the editor and the app that
//! runs, on this side of the link; and a caretaker on core 0 that starts Rune
//! and puts a new one in the place of a dead one.
use crate::{input, rune, sound, system::System};
use core::sync::atomic::{AtomicU32, Ordering};
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex as Cs, once_lock::OnceLock, signal::Signal};
use hand_apps::{
    Notice,
    services::{Device as _, Programs as _, RunState},
    strings::Strings,
};
use hand_system::{pieces::Pieces, tongue::Tongue};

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
fn why(s: rune::State, w: &'static Strings) -> &'static str {
    w.no_rune[match s {
        rune::State::Missing => 0,
        rune::State::Damaged => 1,
        rune::State::Unsigned => 2,
        rune::State::LeftOut => 3,
        rune::State::Resting => 4,
        rune::State::Version => 5,
        _ => 6,
    }]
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
    /// The language of the screens, whose words come out of the image and lie
    /// in Rune's memory.
    tongue: Tongue,
    /// It waits for the end of Rune.
    wants: Option<usize>,
}

impl Apps {
    fn ask(&mut self, w: Want) {
        if !core::mem::replace(&mut self.asked, true) {
            WANT.signal(w);
        }
    }

    /// Brings the language of the owner. Before Rune is ready for the first
    /// time, so that no picture is in English first. True if it is there.
    pub fn speak(&mut self, sys: &mut System) -> bool {
        let Some(n) = self.tongue.follow(sys).0 else { return false };
        self.tongue.bring(sys, n, rune::words(n)) == Notice::Changed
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

    /// Handles what came from Rune. Returns what is to be seen or said.
    pub fn step(&mut self, sys: &mut System) -> Option<Notice> {
        let mut seen = sys.poll_rune().then_some(Notice::Changed);
        let done = DONE.try_take();
        self.asked &= done.is_none();
        match done {
            Some(Done::Started(rune::State::On)) | None => {}
            Some(Done::Started(s)) => sys.refuse_rune(why(s, sys.words())),
            Some(Done::Ended) => {
                // This makes the link anew, so there must be no Rune now.
                self.rests = rune::should_rest();
                let wants = self.wants.take();
                if sys.rune_is_dead() || self.rests || wants.is_some() {
                    sys.bury_rune();
                }
                seen = Some(Notice::Changed);
                if let Some(n) = wants.filter(|_| !self.rests) {
                    seen = Some(self.tongue.bring(sys, n, rune::words(n)));
                }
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
                self.tongue.retry();
                self.ask(Want::Start);
            }
        } else if !self.rests && !self.active {
            // A person's app is not cut off: then there is no update now.
            self.ask(Want::End);
        }
        // Nobody's app is cut off for it, and it waits for an update.
        if !rune::should_rest() && !self.rests && !self.active && !self.asked {
            let (wants, news) = self.tongue.follow(sys);
            self.wants = wants;
            if wants.is_some() {
                self.ask(Want::End);
            }
            seen = news.or(seen);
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
