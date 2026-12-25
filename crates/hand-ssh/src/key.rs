//! The user's own keys, and OpenSSH's file format for them.

use crate::Random;
use crate::public::{BLOB, ED25519, PublicKey};
use aes::Aes256;
use base64ct::{Base64, Encoding};
use cbc::cipher::{BlockModeDecrypt, KeyIvInit, StreamCipher};
use core::fmt::{self, Write};
use ed25519_dalek::SigningKey;
use heapless::String;
use zeroize::{Zeroize, Zeroizing};

/// Longest comment kept. The rest is cut off.
pub const MAX_COMMENT: usize = 64;

/// Largest file that [`PrivateKey::from_openssh`] reads, without its armour lines and line ends.
/// An Ed25519 key with a comment of usual length takes a quarter of it.
const MAX_TEXT: usize = 1600;

/// Rounds of the key derivation when writing a key with a passphrase, as OpenSSH 10 does.
pub const DEFAULT_ROUNDS: u32 = 24;
/// Refuse files that would keep the device busy for minutes.
const MAX_ROUNDS: u32 = 256;

const MAGIC: &[u8] = b"openssh-key-v1\0";
const BEGIN: &str = "-----BEGIN OPENSSH PRIVATE KEY-----";
const END: &str = "-----END OPENSSH PRIVATE KEY-----";

/// Room for a written key file.
pub const MAX_FILE: usize = 700;

/// An Ed25519 key pair with its comment. Wiped from memory when dropped.
#[derive(Clone)]
pub struct PrivateKey {
    secret: SigningKey,
    comment: String<MAX_COMMENT>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyError {
    /// Not a private key in OpenSSH format, or damaged. Older files that begin with
    /// `RSA PRIVATE KEY` and the like must be converted with `ssh-keygen -p` first.
    Malformed,
    /// A key, but not Ed25519.
    OtherType,
    /// Encrypted in a way that OpenSSH doesn't use by default.
    OtherCipher,
    /// It is encrypted, a passphrase is needed.
    NeedsPassphrase,
    WrongPassphrase,
    TooLong,
    /// There are no random numbers of the needed quality.
    NoRandom,
}

impl fmt::Debug for PrivateKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PrivateKey({:?})", self.public())
    }
}

/// Reads the fields of SSH data.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], KeyError> {
        let (a, b) = self.0.split_at_checked(n).ok_or(KeyError::Malformed)?;
        self.0 = b;
        Ok(a)
    }

    fn u32(&mut self) -> Result<u32, KeyError> {
        Ok(self.take(4)?.iter().fold(0, |v, b| v << 8 | *b as u32))
    }

    fn string(&mut self) -> Result<&'a [u8], KeyError> {
        let n = self.u32()? as usize;
        self.take(n)
    }
}

/// Writes them.
struct Out<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl Out<'_> {
    fn raw(&mut self, b: &[u8]) -> Result<(), KeyError> {
        self.buf.get_mut(self.len..self.len + b.len()).ok_or(KeyError::TooLong)?.copy_from_slice(b);
        self.len += b.len();
        Ok(())
    }

    fn u32(&mut self, v: u32) -> Result<(), KeyError> {
        self.raw(&v.to_be_bytes())
    }

    fn string(&mut self, b: &[u8]) -> Result<(), KeyError> {
        self.u32(b.len() as u32)?;
        self.raw(b)
    }
}

/// Key and IV from a passphrase. Slow on purpose.
fn derive(pass: &[u8], salt: &[u8], rounds: u32) -> Result<Zeroizing<[u8; 48]>, KeyError> {
    let mut out = Zeroizing::new([0; 48]);
    let mut memory = Zeroizing::new([0; 64]);
    bcrypt_pbkdf::bcrypt_pbkdf_with_memory(pass, salt, rounds, &mut *out, &mut *memory)
        .map_err(|_| KeyError::Malformed)?;
    Ok(out)
}

impl PrivateKey {
    pub fn generate(random: &mut dyn Random, comment: &str) -> Result<Self, KeyError> {
        let mut seed = Zeroizing::new([0; 32]);
        random.fill(&mut *seed).map_err(|_| KeyError::NoRandom)?;
        Ok(Self::from_seed(&seed, comment))
    }

    /// The key made from 32 secret bytes, for keeping it in a vault of another format.
    pub fn from_seed(seed: &[u8; 32], comment: &str) -> Self {
        let mut c = String::new();
        // One line, and whole characters
        for ch in comment.chars().filter(|c| !c.is_control()) {
            if c.push(ch).is_err() {
                break;
            }
        }
        Self { secret: SigningKey::from_bytes(seed), comment: c }
    }

    pub fn seed(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(self.secret.to_bytes())
    }

    pub fn public(&self) -> PublicKey {
        PublicKey(self.secret.verifying_key().to_bytes())
    }

    pub fn comment(&self) -> &str {
        &self.comment
    }

    /// Writes the line that a server wants in `~/.ssh/authorized_keys`, without a line end.
    pub fn write_public(&self, out: &mut impl Write) -> fmt::Result {
        write!(out, "{}", self.public())?;
        if !self.comment.is_empty() {
            write!(out, " {}", self.comment)?;
        }
        Ok(())
    }

    pub(crate) fn signing_key(&self) -> SigningKey {
        self.secret.clone()
    }

    /// Reads a private key file of OpenSSH. An encrypted one keeps the processor busy for a
    /// while, 24 rounds take about 0.3 s on a PC and many times that on a small device.
    pub fn from_openssh(text: &str, passphrase: Option<&str>) -> Result<Self, KeyError> {
        let at = text.find(BEGIN).ok_or(KeyError::Malformed)? + BEGIN.len();
        let body = &text[at..];
        let body = &body[..body.find(END).ok_or(KeyError::Malformed)?];
        let mut buf = Zeroizing::new([0; MAX_TEXT]);
        let mut n = 0;
        for b in body.bytes().filter(|b| !b.is_ascii_whitespace()) {
            *buf.get_mut(n).ok_or(KeyError::TooLong)? = b;
            n += 1;
        }
        let n = Base64::decode_in_place(&mut buf[..n]).map_err(|_| KeyError::Malformed)?.len();
        Self::from_binary(&mut buf[..n], passphrase)
    }

    fn from_binary(data: &mut [u8], passphrase: Option<&str>) -> Result<Self, KeyError> {
        use KeyError::*;
        let total = data.len();
        let mut f = Fields(data);
        if f.take(MAGIC.len())? != MAGIC {
            return Err(Malformed);
        }
        let cipher = f.string()?;
        let kdf = f.string()?;
        let mut options = Fields(f.string()?);
        if f.u32()? != 1 {
            return Err(Malformed);
        }
        let blob = f.string()?;
        let mut name = Fields(blob);
        if name.string()? != ED25519.as_bytes() {
            return Err(OtherType);
        }
        let public = PublicKey::from_blob(blob).ok_or(Malformed)?;

        enum How {
            Plain,
            Ctr,
            Cbc,
        }
        let how = match (cipher, kdf) {
            (b"none", b"none") => How::Plain,
            (b"aes256-ctr", b"bcrypt") => How::Ctr,
            // The default before OpenSSH 7.6
            (b"aes256-cbc", b"bcrypt") => How::Cbc,
            _ => return Err(OtherCipher),
        };
        let mut key = Zeroizing::new([0; 48]);
        if !matches!(how, How::Plain) {
            let salt = options.string()?;
            let rounds = options.u32()?;
            let pass = passphrase.filter(|p| !p.is_empty()).ok_or(NeedsPassphrase)?;
            if rounds > MAX_ROUNDS {
                return Err(OtherCipher);
            }
            key = derive(pass.as_bytes(), salt, rounds)?;
        }
        let secret_len = f.string()?.len();
        if !f.0.is_empty() || !secret_len.is_multiple_of(if matches!(how, How::Plain) { 8 } else { 16 }) {
            return Err(Malformed);
        }
        let secret = &mut data[total - secret_len..];
        let (k, iv) = key.split_at(32);
        match how {
            How::Plain => (),
            How::Ctr => ctr::Ctr128BE::<Aes256>::new_from_slices(k, iv).map_err(|_| Malformed)?.apply_keystream(secret),
            How::Cbc => {
                let mut c = cbc::Decryptor::<Aes256>::new_from_slices(k, iv).map_err(|_| Malformed)?;
                for b in secret.as_chunks_mut::<16>().0 {
                    c.decrypt_block(b.into());
                }
            }
        }

        let mut f = Fields(secret);
        if f.u32()? != f.u32()? {
            return Err(if matches!(how, How::Plain) { Malformed } else { WrongPassphrase });
        }
        if f.string()? != ED25519.as_bytes() || f.string()? != public.0 {
            return Err(Malformed);
        }
        let pair = f.string()?;
        let seed = Zeroizing::new(pair.get(..32).and_then(|s| <[u8; 32]>::try_from(s).ok()).ok_or(Malformed)?);
        let comment = core::str::from_utf8(f.string()?).unwrap_or("");
        if !f.0.iter().zip(1u8..).all(|(a, b)| *a == b) || f.0.len() >= 16 {
            return Err(Malformed);
        }
        let key = Self::from_seed(&seed, comment);
        // A public half that doesn't belong would leak the secret when signing
        if pair[32..] != public.0 || key.public() != public {
            return Err(Malformed);
        }
        Ok(key)
    }

    /// Writes a private key file as OpenSSH does. With a passphrase it is encrypted, see
    /// [`Self::from_openssh`] for how long that takes. Wipe the text after use.
    pub fn to_openssh(
        &self,
        passphrase: Option<&str>,
        random: &mut dyn Random,
    ) -> Result<Zeroizing<String<MAX_FILE>>, KeyError> {
        let passphrase = passphrase.filter(|p| !p.is_empty());
        let mut salt = [0; 16];
        let mut check = [0; 4];
        random.fill(&mut salt).map_err(|_| KeyError::NoRandom)?;
        random.fill(&mut check).map_err(|_| KeyError::NoRandom)?;

        let mut buf = Zeroizing::new([0; 400]);
        let mut o = Out { buf: &mut *buf, len: 0 };
        o.raw(MAGIC)?;
        if passphrase.is_some() {
            o.string(b"aes256-ctr")?;
            o.string(b"bcrypt")?;
            o.u32(4 + 16 + 4)?;
            o.string(&salt)?;
            o.u32(DEFAULT_ROUNDS)?;
        } else {
            o.string(b"none")?;
            o.string(b"none")?;
            o.string(b"")?;
        }
        o.u32(1)?;
        o.string(&self.public().blob())?;

        let block = if passphrase.is_some() { 16 } else { 8 };
        let len = 8 + BLOB + 4 + 64 + 4 + self.comment.len();
        o.u32(len.next_multiple_of(block) as u32)?;
        let start = o.len;
        o.raw(&check)?;
        o.raw(&check)?;
        // Name and public key, as in the public blob
        o.raw(&self.public().blob())?;
        o.u32(64)?;
        o.raw(&*self.seed())?;
        o.raw(&self.public().0)?;
        o.string(self.comment.as_bytes())?;
        for i in 1..=(len.next_multiple_of(block) - len) as u8 {
            o.raw(&[i])?;
        }
        let end = o.len;
        if let Some(p) = passphrase {
            let key = derive(p.as_bytes(), &salt, DEFAULT_ROUNDS)?;
            let (k, iv) = key.split_at(32);
            ctr::Ctr128BE::<Aes256>::new_from_slices(k, iv)
                .map_err(|_| KeyError::Malformed)?
                .apply_keystream(&mut buf[start..end]);
        }

        let mut text = Zeroizing::new(String::new());
        let mut line = Zeroizing::new([0; 72]);
        writeln!(text, "{BEGIN}").map_err(|_| KeyError::TooLong)?;
        // 70 characters a line are 52.5 bytes: encode pairs of lines
        let mut column = 0;
        for part in buf[..end].chunks(54) {
            let enc = Base64::encode(part, &mut *line).map_err(|_| KeyError::TooLong)?;
            for c in enc.chars() {
                text.push(c).map_err(|_| KeyError::TooLong)?;
                column += 1;
                if column == 70 {
                    text.push('\n').map_err(|_| KeyError::TooLong)?;
                    column = 0;
                }
            }
        }
        if column != 0 {
            text.push('\n').map_err(|_| KeyError::TooLong)?;
        }
        writeln!(text, "{END}").map_err(|_| KeyError::TooLong)?;
        salt.zeroize();
        Ok(text)
    }
}
