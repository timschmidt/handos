//! What Rune asks its surroundings for: a count of its memory, a budget of
//! instructions, and a place for what is running.
//!
//! Rune calls these functions by name, hence `no_mangle` and `unsafe`. One
//! program runs at a time, on one thread. For tests on the PC, each thread has
//! its own set, so that they can run side by side.
//!
//! **The budget is a watchdog here.** Rune takes one permit for each
//! instruction and each step of its own loops, also inside functions that
//! native code calls. Instead of counting down, [`WATCHED`] stays in place and
//! about every 1024th permit looks at the clock, the stop signal and the limits.
//!
//! **A condemned program gets no permit any more.** Some of Rune's functions go
//! on after a function that they call has failed: `sort_by` compares the rest.
//! If that function sorts again, and so on, the work grows with every level. So
//! the first refusal, for whatever reason, is followed by nothing but refusals,
//! until [`pardon`].

use crate::engine::Shared;
use core::cell::Cell;
use core::ptr::{NonNull, null};
use rune::no_std::RawEnv;

/// The budget that means: ask the watchdog.
const WATCHED: usize = usize::MAX - 1;
/// Permits between two looks, at most.
const STEP: u32 = 1024;
/// Milliseconds between two looks that are too many: some permits stand for a
/// lot of work.
const LONG: u64 = 20;
/// Pieces of memory between two times to give way.
const TAKES: u32 = 64;

/// What a piece of a tree is larger by if it has others below it: see [`must_have`].
const BRANCHES: usize = 12 * size_of::<usize>();
/// Bytes of a piece that is given beyond the limit, at most.
const PIECE: usize = 16 * 1024;

/// Everything, in one place.
pub(crate) struct Env {
    used: Cell<usize>,
    peak: Cell<usize>,
    limit: Cell<usize>,
    /// Bytes that the memory of the device still has, and how many of them stay
    /// for what Rune cannot do without.
    room: Cell<fn() -> usize>,
    rest: Cell<usize>,
    /// The limit refused something since it was last asked.
    refused: Cell<bool>,
    budget: Cell<usize>,
    /// Permits until the next look, and from one look to the next.
    ticks: Cell<u32>,
    step: Cell<u32>,
    condemned: Cell<bool>,
    /// Counts what was taken, to give way while there are no permits: the
    /// compiler takes none.
    takes: Cell<u32>,
    /// The size of the last piece, and which one of a chain it was: see [`must_have`].
    last: Cell<usize>,
    chain: Cell<u8>,
    /// A piece was given that should have been refused, so the next one is.
    owed: Cell<bool>,
    raw: Cell<RawEnv>,
    /// The address that the stack should not grow below, or 0.
    floor: Cell<usize>,
    /// It did since this was last asked.
    deep: Cell<bool>,
    /// The engine at work, for the native functions.
    shared: Cell<*const Shared<'static>>,
}

impl Env {
    const fn new() -> Self {
        Self {
            used: Cell::new(0),
            peak: Cell::new(0),
            limit: Cell::new(usize::MAX),
            room: Cell::new(|| usize::MAX),
            rest: Cell::new(0),
            refused: Cell::new(false),
            budget: Cell::new(usize::MAX),
            ticks: Cell::new(1),
            step: Cell::new(1),
            condemned: Cell::new(false),
            takes: Cell::new(0),
            last: Cell::new(0),
            chain: Cell::new(0),
            owed: Cell::new(false),
            raw: Cell::new(RawEnv::null()),
            floor: Cell::new(0),
            deep: Cell::new(false),
            shared: Cell::new(null()),
        }
    }
}

#[cfg(feature = "std")]
fn with<T>(f: impl FnOnce(&Env) -> T) -> T {
    std::thread_local!(static ENV: Env = const { Env::new() });
    ENV.with(f)
}

#[cfg(not(feature = "std"))]
fn with<T>(f: impl FnOnce(&Env) -> T) -> T {
    struct OneThread(Env);
    // SAFETY: on the device only the Rune thread enters this crate; the
    // contract of `device::serve` says so.
    unsafe impl Sync for OneThread {}
    static ENV: OneThread = OneThread(Env::new());
    f(&ENV.0)
}

// -- memory --

#[unsafe(no_mangle)]
extern "C" fn __rune_alloc_memory_take(amount: usize) -> bool {
    with(|e| {
        let used = e.used.get().saturating_add(amount);
        let must = must_have(e, amount);
        let mut no = e.owed.get();
        if used > e.limit.get() || is_short(e, amount) {
            e.refused.set(true);
            e.condemned.set(true);
            no = true;
        } else {
            let takes = e.takes.get().wrapping_add(1);
            e.takes.set(takes);
            no |= takes % TAKES == 0 && !e.condemned.get() && look(e).is_none();
        }
        e.owed.set(no && must);
        if no && !must {
            return false;
        }
        e.used.set(used);
        e.peak.set(e.peak.get().max(used));
        true
    })
}

/// Whether the device has too little for this piece.
fn is_short(e: &Env, amount: usize) -> bool {
    let rest = e.rest.get();
    rest > 0 && (e.room.get())() < rest.saturating_add(amount)
}

/// Whether Rune ends everything, [`__rune_alloc_abort`], if it does not get this
/// piece: with it one of its trees gets another level, in the middle of an
/// exchange that cannot fail. Just before that it takes a leaf, and for each level
/// that there is already a piece like this one, with branches. Something
/// else can have these sizes too; then it is only refused a little later.
fn must_have(e: &Env, amount: usize) -> bool {
    let last = e.last.replace(amount);
    let chain = match e.chain.get() {
        _ if amount > PIECE => 0,
        _ if last > 0 && amount == last + BRANCHES => 1,
        n @ 1..8 if amount == last => n + 1,
        _ => 0,
    };
    e.chain.set(chain);
    chain > 0
}

#[unsafe(no_mangle)]
extern "C" fn __rune_alloc_memory_release(amount: usize) {
    with(|e| e.used.set(e.used.get().saturating_sub(amount)));
}

#[unsafe(no_mangle)]
extern "C" fn __rune_alloc_memory_get() -> usize {
    with(left)
}

#[unsafe(no_mangle)]
extern "C" fn __rune_alloc_memory_replace(value: usize) -> usize {
    with(|e| {
        let old = left(e);
        e.limit.set(e.used.get().saturating_add(value));
        old
    })
}

#[unsafe(no_mangle)]
extern "C" fn __rune_alloc_abort() -> ! {
    panic!("no memory left for Rune")
}

fn left(e: &Env) -> usize {
    match e.limit.get() {
        usize::MAX => usize::MAX,
        limit => limit.saturating_sub(e.used.get()),
    }
}

/// Bytes that Rune holds now, and at most since [`reset_peak`].
pub(crate) fn memory() -> (usize, usize) {
    with(|e| (e.used.get(), e.peak.get()))
}

pub(crate) fn reset_peak() {
    with(|e| e.peak.set(e.used.get()));
}

/// Who knows what the device has left.
pub(crate) fn room(room: fn() -> usize) {
    with(|e| e.room.set(room));
}

/// Until the next [`limit`], Rune leaves so many bytes of the device alone.
pub(crate) fn leave(rest: usize) {
    with(|e| e.rest.set(rest));
}

/// Lets Rune have `more` bytes than now, or any number.
pub(crate) fn limit(more: Option<usize>) {
    with(|e| {
        e.rest.set(0);
        e.owed.set(false);
        e.limit.set(more.map_or(usize::MAX, |m| e.used.get().saturating_add(m)));
    });
}

/// Whether the limit was hit since the last call.
pub(crate) fn was_refused() -> bool {
    with(|e| e.refused.replace(false))
}

// -- budget --

#[unsafe(no_mangle)]
extern "C" fn __rune_budget_get() -> usize {
    with(|e| {
        if e.condemned.get() {
            return 0;
        }
        // Constants are worked out with a budget that counts.
        let b = e.budget.get();
        if b == usize::MAX {
            return b;
        }
        // Rune limits how deep calls and values nest, but for the stack of a
        // PC. Each level takes a permit, so this is the place to end it.
        if here() < e.floor.get() {
            e.deep.set(true);
            e.condemned.set(true);
            return 0;
        }
        e.ticks.set(e.ticks.get().saturating_sub(1));
        if e.ticks.get() > 0 {
            return b;
        }
        let Some(took) = look(e) else { return 0 };
        let step = e.step.get();
        e.step.set(if took > LONG { (step / 8).max(1) } else { (step * 2).min(STEP) });
        e.ticks.set(e.step.get());
        b
    })
}

/// Whether the program may go on, and the milliseconds since the last look.
fn look(e: &Env) -> Option<u64> {
    let may = shared(|s| s.watch()).unwrap_or(Some(0));
    if may.is_none() {
        e.condemned.set(true);
    }
    may
}

/// The program gets no permit any more.
pub(crate) fn condemn() {
    with(|e| e.condemned.set(true));
}

/// Something of the program runs again, or of another one.
pub(crate) fn pardon() {
    with(|e| {
        e.condemned.set(false);
        e.ticks.set(1);
        e.step.set(1);
    });
}

#[unsafe(no_mangle)]
extern "C" fn __rune_budget_replace(value: usize) -> usize {
    with(|e| {
        let old = e.budget.get();
        // One permit less is how Rune takes one: nothing to keep.
        if !(old == WATCHED && value == WATCHED - 1) {
            e.budget.set(value);
        }
        old
    })
}

/// About where the stack ends now.
#[inline(always)]
fn here() -> usize {
    let mark = 0u8;
    core::ptr::from_ref(core::hint::black_box(&mark)).addr()
}

/// The thread has a stack of so many bytes, and only just begun with it. The
/// last quarter is for what happens between two permits. With 0 nothing is
/// checked.
pub(crate) fn stack(bytes: usize) {
    with(|e| e.floor.set(if bytes == 0 { 0 } else { here().saturating_sub(bytes / 4 * 3) }));
}

/// Whether the stack was nearly full since the last call.
pub(crate) fn was_deep() -> bool {
    with(|e| e.deep.replace(false))
}

// -- what is running --

#[unsafe(no_mangle)]
extern "C" fn __rune_env_get() -> RawEnv {
    with(|e| e.raw.get())
}

#[unsafe(no_mangle)]
extern "C" fn __rune_env_replace(env: RawEnv) -> RawEnv {
    with(|e| e.raw.replace(env))
}

/// Calls `f` with the engine at work, if there is one.
pub(crate) fn shared<T>(f: impl FnOnce(&Shared<'_>) -> T) -> Option<T> {
    let p = NonNull::new(with(|e| e.shared.get()).cast_mut())?;
    // SAFETY: `Working` sets the pointer to something that it borrows, and
    // takes it away before the borrow ends. `f` cannot keep the reference.
    Some(f(unsafe { p.as_ref() }))
}

/// While this lives, Rune's functions find `shared` and the watchdog watches.
#[derive(Debug)]
pub(crate) struct Working<'a>(core::marker::PhantomData<&'a Shared<'a>>);

impl<'a> Working<'a> {
    pub(crate) fn new(shared: &'a Shared<'a>) -> Self {
        with(|e| {
            e.shared.set(core::ptr::from_ref(shared).cast());
            e.budget.set(WATCHED);
            e.raw.set(RawEnv::null());
        });
        pardon();
        Self(core::marker::PhantomData)
    }
}

impl Drop for Working<'_> {
    fn drop(&mut self) {
        // Also after a panic in the middle of a program, which leaves its own
        // marks here.
        with(|e| {
            e.shared.set(null());
            e.budget.set(usize::MAX);
            e.raw.set(RawEnv::null());
            e.limit.set(usize::MAX);
            e.deep.set(false);
            e.condemned.set(false);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::alloc::BTreeMap;

    /// Wherever the memory ends, a tree that grows gives an error. It ended the
    /// whole process where it would have got another level.
    #[test]
    fn a_tree_can_run_out_of_memory_anywhere() {
        for bytes in (0..40_000).step_by(50) {
            limit(Some(bytes));
            let mut tree = BTreeMap::<usize, [u8; 40]>::new();
            let got = (0..1000).take_while(|i| tree.try_insert(*i, [0; 40]).is_ok()).count();
            assert!(was_refused() && got < 1000, "{bytes}");
            assert!(memory().0 <= bytes + 2 * 1024, "{bytes} {}", memory().0);
            drop(tree);
            assert_eq!(memory().0, 0);
        }
        limit(None);
    }
}
