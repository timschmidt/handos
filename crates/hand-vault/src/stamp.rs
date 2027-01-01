//! How a device knows its own backups.
//!
//! A backup holds the stores as they lie in flash, and not the lock. So it has
//! to say which master key its sealed part belongs to, and that nobody has
//! changed the rest, which is not sealed. Both follow from the key of the
//! messages, which is there from the first unlocking on: a backup at night
//! needs nobody to type the PIN.

use crate::Error;
use crate::keys::Keys;
use crate::secret::{SHALLOW, Secret, scrub};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

/// Bytes of [`Stamp::id`] and of a tag.
pub const ID: usize = 8;
pub const TAG: usize = 32;

/// See the [module's](self) description. It opens nothing.
pub struct Stamp {
    /// The same for every backup under one master key. It says nothing about
    /// the key.
    pub id: [u8; ID],
    key: Secret<TAG>,
}

impl Stamp {
    /// # Errors
    /// [`Error::Locked`] before the first unlocking.
    #[inline(never)]
    pub fn of(keys: &Keys) -> Result<Self, Error> {
        let h = Hkdf::<Sha256>::from_prk(keys.messages()?).map_err(|_| Error::Malformed)?;
        let mut s = Stamp { id: [0; ID], key: Secret::new() };
        h.expand(b"HandOS 1 backup id", &mut s.id).map_err(|_| Error::Malformed)?;
        h.expand(b"HandOS 1 backup tag", &mut s.key.0).map_err(|_| Error::Malformed)?;
        Ok(s)
    }

    fn mac(&self, what: &[u8]) -> Result<Hmac<Sha256>, Error> {
        let mut m = Hmac::<Sha256>::new_from_slice(&self.key.0).map_err(|_| Error::Malformed)?;
        m.update(what);
        Ok(m)
    }

    /// What only this lock can say of these bytes.
    ///
    /// # Errors
    /// None in practice.
    pub fn tag(&self, what: &[u8]) -> Result<[u8; TAG], Error> {
        let tag = self.mac(what)?.finalize().into_bytes().into();
        scrub::<SHALLOW>();
        Ok(tag)
    }

    /// Whether [`Stamp::tag`] of this lock has made it of these bytes.
    #[must_use]
    pub fn fits(&self, what: &[u8], tag: &[u8; TAG]) -> bool {
        let good = self.mac(what).is_ok_and(|m| m.verify_slice(tag).is_ok());
        scrub::<SHALLOW>();
        good
    }
}
