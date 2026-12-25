//! Hashes, key derivation and the encrypted token, all from reviewed crates.

use crate::{Error, Random};
use aes::Aes256;
use cbc::cipher::{Block, BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

/// Bytes a token adds besides padding: iv and message code.
pub const TOKEN_OVERHEAD: usize = 48;
const BLOCK: usize = 16;

pub fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    let mut h = Sha256::new();
    parts.iter().for_each(|p| h.update(p));
    h.finalize().into()
}

/// Hash of the parts and one more.
pub(crate) fn sha256_then(parts: &[&[u8]], last: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    parts.iter().for_each(|p| h.update(p));
    h.chain_update(last).finalize().into()
}

/// The first `N` bytes of a hash.
pub fn short<const N: usize>(hash: &[u8; 32]) -> [u8; N] {
    core::array::from_fn(|i| hash[i])
}

pub fn hash16(parts: &[&[u8]]) -> [u8; 16] {
    short(&sha256(parts))
}

/// Keys for a token: the first half authenticates, the second encrypts.
pub type TokenKey = [u8; 64];

pub fn derive(secret: &[u8; 32], salt: &[u8]) -> TokenKey {
    let mut out = [0; 64];
    // Fails only for outputs above 8160 bytes.
    let _ = hkdf::Hkdf::<Sha256>::new(Some(salt), secret).expand(&[], &mut out);
    out
}

fn mac(key: &TokenKey) -> Hmac<Sha256> {
    // HMAC fills short keys up with zeros to a full block; so written, it cannot fail.
    let block: [u8; 64] = core::array::from_fn(|i| if i < 32 { key[i] } else { 0 });
    Hmac::new(&block.into())
}

fn cipher_key(key: &TokenKey) -> [u8; 32] {
    core::array::from_fn(|i| key[32 + i])
}

/// Size of the token for `n` bytes.
pub const fn token_len(n: usize) -> usize {
    (n / BLOCK + 1) * BLOCK + TOKEN_OVERHEAD
}

/// Encrypts the parts, joined, into `out`. Returns the length.
pub fn seal(key: &TokenKey, rng: &mut impl Random, parts: &[&[u8]], out: &mut [u8]) -> Result<usize, Error> {
    let len = token_len(parts.iter().map(|p| p.len()).sum());
    let out = out.get_mut(..len).ok_or(Error::Full)?;
    let iv: [u8; BLOCK] = rng.bytes();
    out[..BLOCK].copy_from_slice(&iv);
    let mut at = BLOCK;
    for p in parts {
        out[at..at + p.len()].copy_from_slice(p);
        at += p.len();
    }
    let end = len - 32;
    out[at..end].fill((end - at) as u8);
    let mut cbc = cbc::Encryptor::<Aes256>::new(&cipher_key(key).into(), &iv.into());
    for b in out[BLOCK..end].as_chunks_mut::<BLOCK>().0 {
        let block: &mut Block<Aes256> = b.into();
        cbc.encrypt_block(block);
    }
    let tag = mac(key).chain_update(&out[..end]).finalize().into_bytes();
    out[end..].copy_from_slice(&tag);
    Ok(len)
}

/// Checks and decrypts a token in place. The plain text is the returned part of it.
pub fn open_in_place<'a>(key: &TokenKey, token: &'a mut [u8]) -> Result<&'a mut [u8], Error> {
    if token.len() < TOKEN_OVERHEAD + BLOCK || !token.len().is_multiple_of(BLOCK) {
        return Err(Error::Malformed);
    }
    let (body, tag) = token.split_at_mut(token.len() - 32);
    mac(key).chain_update(&*body).verify_slice(tag).map_err(|_| Error::Forged)?;
    let (iv, text) = body.split_at_mut(BLOCK);
    let iv: [u8; BLOCK] = core::array::from_fn(|i| iv[i]);
    let mut cbc = cbc::Decryptor::<Aes256>::new(&cipher_key(key).into(), &iv.into());
    for b in text.as_chunks_mut::<BLOCK>().0 {
        let block: &mut Block<Aes256> = b.into();
        cbc.decrypt_block(block);
    }
    let pad = text[text.len() - 1] as usize;
    if pad == 0 || pad > BLOCK || text[text.len() - pad..].iter().any(|&b| b as usize != pad) {
        return Err(Error::Malformed);
    }
    let len = text.len() - pad;
    Ok(&mut text[..len])
}

/// As [`open_in_place`], leaving the token as it is.
pub fn open<'a>(key: &TokenKey, token: &[u8], out: &'a mut [u8]) -> Result<&'a mut [u8], Error> {
    let out = out.get_mut(..token.len()).ok_or(Error::Full)?;
    out.copy_from_slice(token);
    open_in_place(key, out)
}
