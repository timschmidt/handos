//! Memory for secrets.

use crate::{Error, Random};
use zeroize::Zeroize;

/// Wiped when dropped. It can be neither copied nor printed; pass it by
/// reference, because moving it leaves a copy behind that nobody wipes.
pub struct Secret<const N: usize>(pub(crate) [u8; N]);

impl<const N: usize> Secret<N> {
    pub const fn new() -> Self {
        Secret([0; N])
    }

    pub fn wipe(&mut self) {
        self.0.zeroize();
    }
}

impl<const N: usize> Default for Secret<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Drop for Secret<N> {
    fn drop(&mut self) {
        self.wipe();
    }
}

/// Fill with randomness that will be a key. A generator that hands out the
/// same bytes twice, or one byte over and over, is found here; a subtler
/// fault is not.
pub(crate) fn fresh<const N: usize>(out: &mut Secret<N>, random: &mut impl Random) -> Result<(), Error> {
    let mut before = Secret::<N>::new();
    random.fill(&mut before.0)?;
    random.fill(&mut out.0)?;
    let constant = out.0.iter().all(|b| *b == out.0[0]);
    if constant || before.0 == out.0 {
        out.wipe();
        return Err(Error::NoRandom);
    }
    Ok(())
}

/// Overwrites the unused stack below the caller, where called functions have
/// left copies. `N` counts eight bytes each and must reach as deep as they did.
/// Whatever handles secrets must itself be `inline(never)`, or its copies lie
/// in the caller's part of the stack.
#[inline(always)]
#[cfg_attr(test, track_caller)]
pub(crate) fn scrub<const N: usize>() {
    #[cfg(all(test, target_os = "linux"))]
    crate::depth_tests::before(N * 8);
    overwrite::<N>();
    #[cfg(all(test, target_os = "linux"))]
    crate::depth_tests::after();
}

#[inline(never)]
fn overwrite<const N: usize>() {
    let mut a = [0u64; N];
    a.zeroize();
    core::hint::black_box(&a);
}

// Both depths are measured by `depth_tests`, which wants a quarter to spare.
// On a PC, where the ciphers use wider registers than on the device, sealing
// needs 4.1 KB and Argon2 10.9 KB.
/// Depth for everything but Argon2: 8 KB.
pub(crate) const SHALLOW: usize = 1024;
/// Depth for Argon2, which keeps whole blocks on the stack: 16 KB.
pub(crate) const DEEP: usize = 2048;

/// Overwrites all of the unused stack, from here down to the address `bottom`,
/// the lowest that the stack may use. For the moment after locking: unlike the
/// wiping after each step it does not depend on how deep the compiled code
/// went. Call it from the main loop and not from inside a screen, because what
/// lies above the caller stays. The last kilobyte above `bottom` is left alone.
///
/// Every thread and every core has its own stack and must do this for itself.
#[inline(never)]
pub fn wipe_stack(bottom: usize) {
    wipe_down(bottom);
    // Between the pieces are gaps of a few bytes for saved registers. They
    // fall on other places the second time.
    wipe_shifted(bottom);
}

#[inline(never)]
fn wipe_shifted(bottom: usize) {
    let shift = [0u64; 16];
    core::hint::black_box(&shift);
    wipe_down(bottom);
    core::hint::black_box(&shift);
}

/// One piece, then the next one below it.
#[inline(never)]
fn wipe_down(bottom: usize) {
    let mut a = [0u64; 64];
    a.zeroize();
    if (a.as_ptr() as usize).saturating_sub(bottom) > 1024 + size_of_val(&a) {
        wipe_down(bottom);
    }
    // Also keeps the call above from becoming a jump that reuses this piece.
    core::hint::black_box(&a);
}
