#[allow(unused_imports)]
use {
    crate::error::{Error, Result, TrapBug},
    log::{debug, error, info, log, trace, warn},
};

#[cfg(feature = "getrandom")]
pub(crate) fn rng() -> impl rand_core::CryptoRng {
    rand_core::UnwrapErr(getrandom::SysRng)
}

#[cfg(feature = "getrandom")]
pub fn fill_random(buf: &mut [u8]) -> Result<()> {
    getrandom::fill(buf).map_err(|_| Error::msg("RNG failed"))
}

/// Random numbers provided by the application
///
/// For platforms without a `getrandom` backend, or where the application
/// must be able to say that no good random numbers are available. See
/// [`Runner::set_random()`][crate::Runner::set_random].
pub trait Random {
    /// Fill `buf` with random bytes suitable for making keys, or fail.
    fn fill(&mut self, buf: &mut [u8]) -> Result<()>;
}

/// The random numbers of one session
#[derive(Default)]
pub(crate) struct Rand<'a>(Option<&'a mut (dyn Random + Send)>);

impl<'a> Rand<'a> {
    pub fn new(r: &'a mut (dyn Random + Send)) -> Self {
        Self(Some(r))
    }

    pub fn fill(&mut self, buf: &mut [u8]) -> Result<()> {
        if let Some(r) = &mut self.0 {
            return r.fill(buf);
        }
        #[cfg(feature = "getrandom")]
        return fill_random(buf);
        #[cfg(not(feature = "getrandom"))]
        Err(Error::msg("No random numbers, see Runner::set_random()"))
    }
}
