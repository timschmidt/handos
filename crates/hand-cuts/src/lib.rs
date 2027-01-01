//! Cuts the power at every step of everything that HandOS stores, and looks whether anything that was confirmed is
//! gone or half there.
//!
//! A program for the PC and its tests, not a library for the device: it uses `std` and allocates. `cargo test -p
//! hand-cuts` makes as many cuts as fit into a minute, `cargo xtask cuts` at least 10,000 for each store.
//!
//! # How
//!
//! Each [`Store`] is the code of the device over a medium that lies in memory: the chip's flash, with the model that
//! `hand-pim` tests against, or a memory card with a file system on it. A piece of work, such as "post a message", is
//! done once in peace, which tells how many steps it takes. Then it is done again for each of them and for each kind
//! of [`Tear`], and there the power goes. After that the medium is opened as after a restart:
//!
//! - Everything that was confirmed before is there, and whole.
//! - What was going on is there as a whole or not at all.
//! - Work goes on: another piece is done and is there after one more restart. One time in three the power goes during
//!   the restart as well.
//!
//! All of it is the same for the same seed.

// The model of `hand-pim`'s tests, and the computer and device of `hand-sync`'s. Both files look for these names here.
use hand_pim::store;
use hand_sync::{
    Changes, Consent, Host, Item, Job, Key, Names, Offer, PUBLIC, Pairing, Partner, Question, Reason, SEALED,
    encapsulate,
};
#[allow(dead_code, clippy::should_implement_trait, reason = "shared with hand-pim")]
#[path = "../../hand-pim/src/testing.rs"]
mod flash;
#[allow(dead_code, reason = "shared with hand-sync")]
#[path = "../../hand-sync/src/testing.rs"]
mod testing;

pub mod card;
pub mod chip;
pub mod stores;
mod unit;

use critical_section as _;
pub use flash::{Random as Dice, Tear};
pub use stores::{ALL, Entry};

use std::fmt::Debug;

/// What outlives a power cut.
pub trait Medium: Sized {
    /// What can become of a step.
    const TEARS: &'static [Tear];
    /// Another one with the same contents.
    fn copy(&self) -> Self;
    /// Steps so far: pages written and sectors erased of a flash, blocks written of a card.
    fn steps(&self) -> u64;
    /// The power goes at step `at`, and `seed` says what becomes of that step.
    fn cut(&self, at: u64, tear: Tear, seed: u64);
    fn is_off(&self) -> bool;
    fn power_on(&self);
}

/// Contents, short enough to be read in a message: how long, a hash, and the beginning.
#[derive(Clone, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Sum(usize, u64, String);

impl Sum {
    #[must_use]
    pub fn of(bytes: impl AsRef<[u8]>) -> Self {
        use std::hash::{DefaultHasher, Hasher};
        let (b, mut h) = (bytes.as_ref(), DefaultHasher::new());
        h.write(b);
        Self(
            b.len(),
            h.finish(),
            b.iter().take(6).flat_map(|b| std::ascii::escape_default(*b)).map(char::from).collect(),
        )
    }
}

impl Debug for Sum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}#{:04x}", self.0, self.2, self.1 as u16)
    }
}

/// What was confirmed, and what may be there instead because the power went before the answer.
#[derive(Clone, Debug)]
pub struct Truth<S> {
    pub sure: S,
    pub maybe: Vec<S>,
    /// The last error, for the message.
    pub error: Option<String>,
}

impl<S: Clone> Truth<S> {
    #[must_use]
    pub const fn new(sure: S) -> Self {
        Self { sure, maybe: Vec::new(), error: None }
    }

    /// Something begins that leads to `next`. More than one call: there are steps on the way that may be seen.
    pub fn begins(&mut self, next: S) {
        self.maybe.push(next);
    }

    /// The store has confirmed it.
    pub fn done(&mut self) {
        if let Some(last) = self.maybe.pop() {
            self.sure = last;
        }
        self.maybe.clear();
    }

    /// The store has refused it, with the power on.
    pub fn refused(&mut self) {
        self.maybe.clear();
    }

    /// Does one thing that leads to `next`, if nothing stands in its way.
    pub fn one<T, E: Debug>(&mut self, next: S, done: Result<T, E>) -> Option<T> {
        self.begins(next);
        let done = done.map_err(|e| self.error = Some(format!("{e:?}"))).ok();
        if done.is_some() {
            self.done();
        }
        done
    }
}

/// One store, with the memory that it needs, which every start uses again.
pub trait Store: Sized {
    type Medium: Medium;
    /// All that can be read from it.
    type State: Clone + Debug + PartialEq;

    /// A store with something in it, and what that is.
    fn begin(dice: &mut Dice) -> (Self, Self::Medium, Self::State);

    /// A piece of the owner's work, from the start of the device on. It ends as soon as the power is off, and does the
    /// same again for the same `dice`.
    fn work(&mut self, m: &Self::Medium, dice: &mut Dice, truth: &mut Truth<Self::State>);

    /// Starts the device and reads everything.
    ///
    /// # Errors
    /// What is broken, in words.
    fn read(&mut self, m: &Self::Medium) -> Result<Self::State, String>;

    /// Whether what is there now is right.
    fn fits(&self, now: &Self::State, truth: &Truth<Self::State>) -> bool {
        *now == truth.sure || truth.maybe.contains(now)
    }
}

/// What came of it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Count {
    pub cuts: u64,
    /// So often was the work that was cut there afterwards, though nobody had confirmed it.
    pub ahead: u64,
    /// So often did the power go again during the restart.
    pub twice: u64,
}

impl std::ops::AddAssign for Count {
    fn add_assign(&mut self, o: Self) {
        (self.cuts, self.ahead, self.twice) = (self.cuts + o.cuts, self.ahead + o.ahead, self.twice + o.twice);
    }
}

/// Says where it was when something panics.
struct Place<'a>(&'a str, u64, u64, u64, Tear);

impl Drop for Place<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let Self(name, seed, piece, step, tear) = self;
            eprintln!("{name}: seed {seed}, piece of work {piece}, cut at its step {step}, {tear:?}");
        }
    }
}

/// At least so many cuts; the last piece of work is always cut at each of its steps.
///
/// # Panics
/// If something is lost or broken.
#[must_use]
pub fn cut<S: Store>(name: &str, seed: u64, least: u64) -> Count {
    let mut dice = Dice((seed.wrapping_add(1)).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let (mut store, medium, state) = S::begin(&mut dice);
    let mut truth = Truth::new(state);
    let mut count = Count::default();
    for piece in 0.. {
        let (before, start, seeds) = (medium.copy(), truth.clone(), dice.clone());
        let first = medium.steps();
        {
            let _place = Place(name, seed, piece, 0, Tear::None);
            store.work(&medium, &mut dice, &mut truth);
            assert!(!medium.is_off() && truth.maybe.is_empty(), "not finished: {truth:?}");
            check(&mut store, &medium, &truth);
        }
        // The look above may have written something too.
        let steps = medium.steps() - first;
        for step in 1..=steps {
            for &tear in S::Medium::TEARS {
                let _place = Place(name, seed, piece, step, tear);
                let m = before.copy();
                let mut own = Dice(dice.next() | 1);
                m.cut(m.steps() + step, tear, own.next());
                let mut truth = start.clone();
                store.work(&m, &mut seeds.clone(), &mut truth);
                if !m.is_off() {
                    // The cut came behind the work, in the look at it.
                    assert!(truth.maybe.is_empty());
                    _ = store.read(&m);
                }
                count.cuts += 1;
                m.power_on();
                if own.below(3) == 0 {
                    // And once more, while it starts.
                    m.cut(
                        m.steps() + 1 + own.below(4) as u64,
                        S::Medium::TEARS[own.below(S::Medium::TEARS.len())],
                        own.next(),
                    );
                    _ = store.read(&m);
                    count.twice += u64::from(m.is_off());
                    m.power_on();
                }
                let now = check(&mut store, &m, &truth);
                count.ahead += u64::from(now != truth.sure);
                // It goes on from there.
                let mut truth = Truth::new(now);
                store.work(&m, &mut own, &mut truth);
                assert!(truth.maybe.is_empty(), "does not go on: {truth:?}");
                check(&mut store, &m, &truth);
            }
        }
        if count.cuts >= least {
            break;
        }
    }
    count
}

fn check<S: Store>(store: &mut S, m: &S::Medium, truth: &Truth<S::State>) -> S::State {
    let now = store.read(m).unwrap_or_else(|e| panic!("{e}; was {truth:?}"));
    assert!(store.fits(&now, truth), "there is {now:?}\nand not {truth:?}");
    now
}
