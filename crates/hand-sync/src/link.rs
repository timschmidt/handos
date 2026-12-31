//! Frames on a byte stream.
//!
//! A frame starts with a byte that no text in UTF-8 contains, so that what a
//! console prints between frames is passed over. Everything after the
//! handshake is encrypted; the head of the frame is part of what is checked.

use crate::message::Names;
use crate::noise::{Cipher, HELLO, TAG};
use crate::{Error, Reason};
use embedded_io_async::{ErrorKind, Read, ReadExactError, Write};
use hand_pim::store::MAX_CONTENT;
use sha2::{Digest as _, Sha256};
use zeroize::Zeroize;

pub(crate) const MARK: u8 = 0xf5;
pub(crate) const HEAD: usize = 5;
/// The longest message: a record with what belongs to it.
pub(crate) const MESSAGE: usize = MAX_CONTENT + 32;
pub(crate) const FRAME: usize = HEAD + MESSAGE + TAG;
/// So much that is no frame may come before one.
const NOISE: usize = 64 * 1024;
/// The first message of each side is no longer. Those of ML-KEM are.
pub(crate) const PLAIN: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Kind {
    /// Version, and the beginning of the handshake's first message: so much
    /// that a device of an earlier version takes it for its own, and says that
    /// the versions do not fit. The rest it would not even read.
    Hello = 1,
    /// The handshake's second message.
    Answer = 2,
    /// Version, name of the run, the computer's half of the pairing.
    Pair = 3,
    /// The device's half.
    Half = 4,
    /// No, and why. Not encrypted, so it proves nothing.
    No = 5,
    /// Anything after that.
    Data = 6,
    /// The device knows this version and wants the rest of the first message.
    More = 7,
    /// That rest.
    Rest = 8,
}

impl Kind {
    fn of(b: u8) -> Option<Self> {
        use Kind::*;
        [Hello, Answer, Pair, Half, No, Data, More, Rest].into_iter().find(|k| *k as u8 == b)
    }
}

/// Room for one frame, 34.9 KB, and 2 KB more. Meant for PSRAM.
pub struct Memory {
    pub(crate) named: Named,
    pub(crate) bytes: [u8; FRAME],
    /// So much of it may hold something of the last messages.
    used: usize,
}

impl Memory {
    pub const NEW: Memory = Memory { named: Named { salt: [0; 16], marks: [0; 512] }, bytes: [0; FRAME], used: 0 };

    /// Where a message is written before it is sent.
    pub(crate) fn text(&mut self) -> &mut [u8] {
        &mut self.bytes[HEAD..HEAD + MESSAGE]
    }

    /// Two places for messages of the handshake, one behind the other in
    /// [`Memory::text`].
    pub(crate) fn two(&mut self) -> Option<(&mut [u8; HELLO], &mut [u8; HELLO])> {
        self.uses(2 * HELLO);
        let (a, rest) = self.text().split_first_chunk_mut()?;
        Some((a, rest.first_chunk_mut()?))
    }

    /// [`Memory::text`], and beside it the marks.
    pub(crate) fn text_and_named(&mut self) -> (&mut [u8], &mut Named) {
        (&mut self.bytes[HEAD..HEAD + MESSAGE], &mut self.named)
    }

    pub(crate) fn wipe(&mut self) {
        self.bytes.zeroize();
        self.named.salt = [0; 16];
        self.named.marks.fill(0);
        self.used = 0;
    }

    fn uses(&mut self, len: usize) {
        self.used = self.used.max(HEAD + len + TAG);
    }

    /// Something was written there that will not be sent.
    pub(crate) fn uses_all(&mut self) {
        self.used = FRAME;
    }

    /// The same as [`Memory::wipe`], without going over what is clean.
    fn wipe_used(&mut self) {
        self.bytes[..self.used.min(FRAME)].zeroize();
        self.used = 0;
    }
}

/// The names of one question, as marks: there may be more names than there is
/// room for. Each sets eight bits, at places that a computer cannot work out.
/// So a name that is not among them passes one time in 50,000 if there are 600,
/// and one time in 100 if there are 1700. Number and bytes are counted besides.
pub(crate) struct Named {
    salt: [u8; 16],
    marks: [u32; 512],
}

impl Named {
    /// Forgets all names but these.
    #[inline(never)]
    pub fn start(&mut self, salt: [u8; 16], names: &Names<'_>) {
        self.salt = salt;
        self.marks.fill(0);
        names.iter().for_each(|n| _ = self.find(n, true));
    }

    /// Whether it is among them.
    pub fn has(&mut self, name: &str) -> bool {
        self.find(name, false)
    }

    #[inline(never)]
    fn find(&mut self, name: &str, add: bool) -> bool {
        let mut hash = Sha256::new();
        hash.update(self.salt);
        hash.update(name);
        let mut all = true;
        for at in hash.finalize()[..16].as_chunks::<2>().0 {
            let at = usize::from(u16::from_le_bytes(*at));
            let (word, bit) = (&mut self.marks[at / 32 % 512], 1 << (at % 32));
            all &= *word & bit != 0;
            if add {
                *word |= bit;
            }
        }
        all
    }
}

/// The line may say that it has waited long enough.
fn gone(e: &impl embedded_io_async::Error) -> Error {
    if e.kind() == ErrorKind::TimedOut { Error::Late } else { Error::Cut }
}

fn head(kind: Kind, len: usize) -> [u8; HEAD] {
    let [lo, hi] = (len as u16).to_le_bytes();
    [MARK, kind as u8, lo, hi, !(kind as u8 ^ lo ^ hi)]
}

pub(crate) struct Link<S> {
    stream: S,
    /// What is sent, and what is received.
    ciphers: Option<(Cipher, Cipher)>,
    /// So many bytes may still come after the end was said.
    ahead: usize,
}

impl<S: Read + Write> Link<S> {
    pub fn new(stream: S) -> Self {
        Link { stream, ciphers: None, ahead: 0 }
    }

    pub fn encrypt(&mut self, send: Cipher, receive: Cipher) {
        self.ciphers = Some((send, receive));
    }

    pub fn is_encrypted(&self) -> bool {
        self.ciphers.is_some()
    }

    pub fn expect(&mut self, ahead: usize) {
        self.ahead = ahead;
    }

    /// Reads what was on its way, until the other side has hung up.
    pub async fn pass_over(&mut self) -> Result<(), Error> {
        let mut b = [0; 64];
        while self.ahead > 0 {
            match self.stream.read(&mut b).await {
                Ok(n @ 1..) => self.ahead = self.ahead.saturating_sub(n),
                _ => break,
            }
        }
        Ok(())
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), Error> {
        self.stream.write_all(bytes).await.map_err(|_| Error::Cut)?;
        self.stream.flush().await.map_err(|_| Error::Cut)
    }

    /// A short message of the handshake.
    pub async fn plain(&mut self, kind: Kind, body: &[u8]) -> Result<(), Error> {
        let mut b = [0; HEAD + PLAIN];
        let to = b.get_mut(HEAD..HEAD + body.len()).ok_or(Error::Broken)?;
        to.copy_from_slice(body);
        b[..HEAD].copy_from_slice(&head(kind, body.len()));
        self.write(&b[..HEAD + body.len()]).await
    }

    /// A longer one, whose `len` bytes lie in [`Memory::text`].
    pub async fn plain_text(&mut self, memory: &mut Memory, kind: Kind, len: usize) -> Result<(), Error> {
        memory.uses(len);
        memory.bytes[..HEAD].copy_from_slice(&head(kind, len));
        self.write(memory.bytes.get(..HEAD + len).ok_or(Error::Broken)?).await
    }

    /// Encrypt and send the message of `len` bytes that lies in [`Memory::text`].
    pub async fn send(&mut self, memory: &mut Memory, len: usize) -> Result<(), Error> {
        let (cipher, _) = self.ciphers.as_mut().ok_or(Error::Broken)?;
        if len > MESSAGE {
            return Err(Error::Broken);
        }
        memory.uses(len);
        let head = head(Kind::Data, len + TAG);
        let (start, rest) = memory.bytes.split_at_mut(HEAD);
        start.copy_from_slice(&head);
        let tag = cipher.seal(&head, &mut rest[..len]).ok_or(Error::Broken)?;
        rest[len..len + TAG].copy_from_slice(&tag);
        self.write(&memory.bytes[..HEAD + len + TAG]).await
    }

    async fn bytes(&mut self, to: &mut [u8]) -> Result<(), Error> {
        self.stream.read_exact(to).await.map_err(|e| match e {
            ReadExactError::UnexpectedEof => Error::Cut,
            ReadExactError::Other(e) => gone(&e),
        })
    }

    /// One byte that nobody asked for, or the end of the stream: ends the
    /// waiting for the owner.
    pub async fn interrupted(&mut self) -> Error {
        match self.bytes(&mut [0]).await {
            Ok(()) => Error::Broken,
            Err(e) => e,
        }
    }

    async fn frame(&mut self, memory: &mut Memory, limit: usize) -> Result<(Kind, usize), Error> {
        // It may be long until the next one comes: nothing of the last stays.
        memory.wipe_used();
        let mut h = [0; HEAD];
        self.bytes(&mut h).await?;
        for _ in 0..NOISE {
            let [mark, kind, lo, hi, check] = h;
            if mark == MARK
                && check == !(kind ^ lo ^ hi)
                && let Some(kind) = Kind::of(kind)
            {
                let len = usize::from(u16::from_le_bytes([lo, hi]));
                if len > limit {
                    return Err(Error::Broken);
                }
                memory.uses(len);
                memory.bytes[..HEAD].copy_from_slice(&h);
                self.bytes(&mut memory.bytes[HEAD..HEAD + len]).await?;
                return Ok((kind, len));
            }
            h.copy_within(1.., 0);
            self.bytes(&mut h[HEAD - 1..]).await?;
        }
        Err(Error::Broken)
    }

    /// A message of the handshake with at most `most` bytes: what kind, and its
    /// text.
    pub async fn receive_plain<'m>(&mut self, memory: &'m mut Memory, most: usize) -> Result<(Kind, &'m [u8]), Error> {
        let (kind, len) = self.frame(memory, most).await?;
        let body = &memory.bytes[HEAD..HEAD + len];
        match (kind, body) {
            (Kind::No, [why, ..]) => Err(Error::Ended(Reason::of(*why))),
            _ => Ok((kind, body)),
        }
    }

    /// The next message, decrypted; its length in [`Memory::text`].
    pub async fn receive(&mut self, memory: &mut Memory) -> Result<usize, Error> {
        let (kind, len) = self.frame(memory, MESSAGE + TAG).await?;
        let (_, cipher) = self.ciphers.as_mut().ok_or(Error::Broken)?;
        let (head, rest) = memory.bytes.split_at_mut(HEAD);
        let (text, tag) = rest[..len].split_last_chunk_mut::<TAG>().ok_or(Error::Broken)?;
        if kind != Kind::Data {
            return Err(Error::Broken);
        }
        cipher.open(head, text, tag).ok_or(Error::Broken)?;
        Ok(text.len())
    }
}
