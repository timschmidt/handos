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
#[inline(never)]
pub(crate) fn scrub<const N: usize>() {
    let mut a = [0u64; N];
    a.zeroize();
    core::hint::black_box(&a);
}

/// Depth for sealing and opening: 4 KB.
pub(crate) const SHALLOW: usize = 512;
/// Depth for Argon2, which keeps whole blocks on the stack: 10 KB.
pub(crate) const DEEP: usize = 1280;
