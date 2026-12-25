//! Private records are sealed with XChaCha20-Poly1305 (RFC 8439 with the
//! 24-byte nonce of draft-irtf-cfrg-xchacha), from a crate that has been
//! audited. The key comes from the caller; how it follows from the owner's
//! PIN is `hand-vault`'s business. Changing the PIN should wrap this key
//! anew, not change it.
//!
//! What stays readable without the key: that a record exists, its id, kind,
//! category, size, change counter and time of the last change.
//!
//! **Not noticed: an old version put back.** Text cannot be changed or moved to
//! another record, but whoever can write the flash and has an earlier copy of
//! it can put that back, whole or for one record. Sealing the change counter
//! too would not help: the old frame has its own right counter, and the newer
//! one only has to go. (It would also need the key for moving a record to the
//! trash or to another category, which works while locked.) Only a counter
//! outside of this flash could tell, and the device has none. So a removed
//! partner of `hand-sync` or an old password can come back this way.

use chacha20poly1305::aead::{AeadInOut, KeyInit};
use chacha20poly1305::{Tag, XChaCha20Poly1305, XNonce};

pub const KEY: usize = 32;
pub(crate) const NONCE: usize = 24;
pub(crate) const TAG: usize = 16;
pub(crate) const OVERHEAD: usize = NONCE + TAG;

/// Wiped when dropped.
pub(crate) struct Sealer(XChaCha20Poly1305);

impl Sealer {
    pub fn new(key: &[u8; KEY]) -> Self {
        Sealer(XChaCha20Poly1305::new(key.into()))
    }

    /// `buf` is room for the nonce, the text, and room for the tag. `bound`
    /// is not stored here but must be the same when opening.
    pub fn seal(&self, nonce: &[u8; NONCE], bound: &[u8], buf: &mut [u8]) -> Option<()> {
        let (head, rest) = buf.split_first_chunk_mut::<NONCE>()?;
        let (body, end) = rest.split_last_chunk_mut::<TAG>()?;
        *head = *nonce;
        let tag = self.0.encrypt_inout_detached(&XNonce::from(*nonce), bound, body.into()).ok()?;
        *end = tag.into();
        Some(())
    }

    /// Opens in place; the text is what lies between nonce and tag.
    pub fn open<'b>(&self, bound: &[u8], buf: &'b mut [u8]) -> Option<&'b mut [u8]> {
        let (nonce, rest) = buf.split_first_chunk::<NONCE>()?;
        let nonce = XNonce::from(*nonce);
        let tag = Tag::from(*rest.split_last_chunk::<TAG>()?.1);
        let end = buf.len() - TAG;
        let body = buf.get_mut(NONCE..end)?;
        self.0.decrypt_inout_detached(&nonce, bound, (&mut *body).into(), &tag).ok()?;
        Some(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Appendix A.3.1 of draft-irtf-cfrg-xchacha-03.
    #[test]
    fn published_vector() {
        let hex = |s: &str| -> Vec<u8> {
            (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()).collect()
        };
        let text = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the fut\
            ure, sunscreen would be it.";
        let key: Vec<u8> = (0x80..0xa0).collect();
        let nonce: Vec<u8> = (0x40..0x58).collect();
        let bound = hex("50515253c0c1c2c3c4c5c6c7");
        let mut buf = vec![0; NONCE];
        buf.extend(text);
        buf.extend([0; TAG]);
        let s = Sealer::new(&key.try_into().unwrap());
        s.seal(&nonce.try_into().unwrap(), &bound, &mut buf).unwrap();
        assert_eq!(&buf[NONCE..NONCE + 8], hex("bd6d179d3e83d43b"));
        assert_eq!(&buf[buf.len() - TAG..], hex("c0875924c1c7987947deafd8780acf49"));
        assert_eq!(s.open(&bound, &mut buf.clone()).unwrap(), text);
        for i in 0..buf.len() {
            let mut b = buf.clone();
            b[i] ^= 1;
            assert_eq!(s.open(&bound, &mut b), None);
        }
        assert_eq!((s.open(&bound[1..], &mut buf), s.open(&[], &mut [0; 39])), (None, None));
    }
}
