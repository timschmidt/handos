//! Maps from a server that the owner sets; there is no default.
//!
//! **The list** is a text with a line for each file: `bytes sha256 name`, or
//! `bytes - name` for a PMTiles file, from which [`crate::pick`] takes parts.
//! The files lie beside the list. `cargo xtask maps serve` answers like this,
//! and `cargo xtask maps list` prints the list for any other web server.
//! Lines that do not fit are skipped, so the format can grow.
//!
//! **A download** goes on after any break: of the network, the power, or a
//! card taken out. It is complete only when length and checksum are right as
//! read back from the card; until then the file keeps a name that is not a
//! map's.

use embedded_nal_async::{Dns, TcpConnect};
use sha2::{Digest, Sha256};

use crate::Error;
use crate::http::{Client, Get, MAX_TAG};
use crate::tiles::Purpose::Keep;
use crate::url::{MAX, Text, Url, join, push_segment};

pub const MAX_NAME: usize = 96;
/// So many lines are read of a list.
const MAX_LINES: usize = 10_000;
/// Left free on the card, for what else is written.
pub(crate) const RESERVE: u64 = 4 << 20;
/// Bytes between two moments at which the card is up to date.
const STRIDE: u64 = 1 << 20;

/// A file that the server offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub name: Text<MAX_NAME>,
    pub bytes: u64,
    /// `None` for a PMTiles file, which is not downloaded as a whole.
    pub sha256: Option<[u8; 32]>,
}

impl Region {
    /// A line of the list.
    pub fn parse(line: &str) -> Option<Self> {
        let (bytes, rest) = line.trim_end().split_once(' ')?;
        let (sum, name) = rest.split_once(' ')?;
        let bytes: u64 = Some(bytes).filter(|b| b.bytes().all(|b| b.is_ascii_digit()))?.parse().ok()?;
        // The name becomes one on the card.
        let bad = |c: char| c.is_control() || "/\\:*?\"<>|".contains(c);
        if name.starts_with(['.', ' ']) || name.contains(bad) {
            return None;
        }
        let sha256 = if name.ends_with(".hmap") {
            // The format, like the card's, ends at 4 GB.
            u32::try_from(bytes).ok()?;
            Some(unhex(sum)?)
        } else if name.ends_with(".pmtiles") {
            None
        } else {
            return None;
        };
        Some(Self { name: Text::of(name)?, bytes, sha256 })
    }

    /// Where it lies, from the address of the list.
    pub fn url(&self, list: &str) -> Result<Text<MAX>, Error> {
        let mut name = Text::<{ 3 * MAX_NAME }>::new();
        push_segment(&mut name, self.name.as_str()).ok_or(Error::Address)?;
        join(&Url::parse(list)?, name.as_str())
    }
}

fn unhex(s: &str) -> Option<[u8; 32]> {
    let mut out = [0; 32];
    let digit = |b: u8| (b as char).to_digit(16);
    let b = s.as_bytes();
    if b.len() != 64 {
        return None;
    }
    for (o, two) in out.iter_mut().zip(b.chunks(2)) {
        *o = (digit(two[0])? << 4 | digit(two[1])?) as u8;
    }
    Some(out)
}

/// Read the list and hand over each file, until `each` says no.
pub async fn list<'a, T: TcpConnect + 'a, D: Dns>(
    client: &mut Client<'a, T, D>,
    url: &str,
    mut each: impl FnMut(Region) -> bool,
) -> Result<(), Error> {
    // A list has some hundred lines. The client's own limit is enough.
    let mut reply = client.get(&Get::new(url, Keep)).await?;
    let (mut buf, mut n) = ([0; 512], 0);
    // The rest of a line that is too long.
    let mut skip = false;
    let (mut lines, mut good) = (0, 0);
    loop {
        let more = reply.read(&mut buf[n..]).await?;
        n += more;
        let mut from = 0;
        let end = more == 0;
        while let Some(at) = buf[from..n].iter().position(|b| *b == b'\n').or((end && from < n).then_some(n - from)) {
            let line = &buf[from..from + at];
            from = n.min(from + at + 1);
            lines += 1;
            if let Some(r) = core::str::from_utf8(line).ok().filter(|_| !skip).and_then(Region::parse) {
                good += 1;
                if !each(r) {
                    return Ok(());
                }
            }
            skip = false;
        }
        if end || lines > MAX_LINES {
            // A page that is something else altogether.
            return if good == 0 && lines > 0 { Err(Error::Answer) } else { Ok(()) };
        }
        buf.copy_within(from..n, 0);
        n -= from;
        if n == buf.len() {
            (skip, n) = (true, 0);
        }
    }
}

/// The card did not do what it should.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failed;

impl From<Failed> for Error {
    fn from(_: Failed) -> Self {
        Error::Storage
    }
}

/// Bytes of a note.
pub const NOTE: usize = 256;

/// One file in the making: the unfinished file under a name of its own, and
/// a note beside it that says what it is.
#[allow(async_fn_in_trait)]
#[expect(clippy::len_without_is_empty, reason = "nobody asks")]
pub trait Card {
    /// Free bytes on the card.
    async fn free(&mut self) -> Result<u64, Failed>;
    /// Length of the unfinished file; 0 if there is none.
    async fn len(&mut self) -> Result<u64, Failed>;
    /// All of `out`, or an error.
    async fn read(&mut self, at: u64, out: &mut [u8]) -> Result<(), Failed>;
    /// Never beyond the present end.
    async fn write(&mut self, at: u64, data: &[u8]) -> Result<(), Failed>;
    /// Afterwards a power cut takes nothing that was written.
    async fn flush(&mut self) -> Result<(), Failed>;
    /// The note, or false if there is none.
    async fn note(&mut self, out: &mut [u8; NOTE]) -> Result<bool, Failed>;
    async fn set_note(&mut self, note: &[u8; NOTE]) -> Result<(), Failed>;
    /// Remove the unfinished file and the note.
    async fn discard(&mut self) -> Result<(), Failed>;
    /// Give the file its real name, in place of an older one, and remove the
    /// note.
    async fn finish(&mut self) -> Result<(), Failed>;
}

/// What a note says. `about` tells one job from another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Note {
    pub about: [u8; 32],
    pub tag: Text<MAX_TAG>,
    /// Up to the job.
    pub counts: [u32; 4],
}

impl Note {
    fn sum(b: &[u8]) -> [u8; 32] {
        Sha256::digest(b).into()
    }

    fn encode(&self) -> [u8; NOTE] {
        let mut b = [0; NOTE];
        b[..32].copy_from_slice(&self.about);
        for (at, v) in b[32..48].as_chunks_mut::<4>().0.iter_mut().zip(self.counts) {
            at.copy_from_slice(&v.to_le_bytes());
        }
        let tag = self.tag.as_str().as_bytes();
        b[48] = tag.len() as u8;
        b[49..49 + tag.len()].copy_from_slice(tag);
        let sum = Self::sum(&b[..NOTE - 32]);
        b[NOTE - 32..].copy_from_slice(&sum);
        b
    }

    fn decode(b: &[u8; NOTE]) -> Option<Self> {
        if Self::sum(&b[..NOTE - 32]) != b[NOTE - 32..] {
            return None;
        }
        let int = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let tag = b.get(49..49 + usize::from(b[48]))?;
        Some(Self {
            about: *b.first_chunk()?,
            tag: Text::of(core::str::from_utf8(tag).ok()?)?,
            counts: [int(32), int(36), int(40), int(44)],
        })
    }

    pub async fn load(card: &mut impl Card) -> Result<Option<Self>, Failed> {
        let mut b = [0; NOTE];
        Ok(if card.note(&mut b).await? { Self::decode(&b) } else { None })
    }

    pub async fn save(&self, card: &mut impl Card) -> Result<(), Failed> {
        card.set_note(&self.encode()).await
    }
}

/// Whether so many more bytes fit.
pub(crate) async fn has_room(card: &mut impl Card, bytes: u64) -> Result<(), Error> {
    match (bytes + RESERVE).saturating_sub(card.free().await?) {
        0 => Ok(()),
        missing => Err(Error::Full(missing)),
    }
}

/// A file of which everything is known before.
pub(crate) struct Whole<'u> {
    pub url: &'u str,
    pub bytes: u64,
    pub sha256: [u8; 32],
    /// The server's mark has to stay the same.
    pub marked: bool,
}

/// Load a file of the list. After an error for which [`Error::passes`] says
/// yes, call again, even after a restart: it goes on where it was. `buf` is
/// written to the card at once; 4 KB or more, a power of two, are good.
/// `progress` gets the bytes that are there.
pub async fn download<'a, T: TcpConnect + 'a, D: Dns>(
    client: &mut Client<'a, T, D>,
    list: &str,
    region: &Region,
    card: &mut impl Card,
    buf: &mut [u8],
    progress: impl FnMut(u64),
) -> Result<(), Error> {
    let url = region.url(list)?;
    let sha256 = region.sha256.ok_or(Error::Unusable)?;
    let whole = Whole { url: url.as_str(), bytes: region.bytes, sha256, marked: true };
    let is_map = |head: &[u8; hand_map::format::HEADER_LEN]| {
        hand_map::format::Header::decode(head).is_ok_and(|h| h.fits(region.bytes))
    };
    fetch(client, &whole, card, buf, is_map, progress).await
}

/// See [`download`]. `is_good` looks at the start of a file that is right.
pub(crate) async fn fetch<'a, T: TcpConnect + 'a, D: Dns>(
    client: &mut Client<'a, T, D>,
    region: &Whole<'_>,
    card: &mut impl Card,
    buf: &mut [u8],
    is_good: impl Fn(&[u8; hand_map::format::HEADER_LEN]) -> bool,
    mut progress: impl FnMut(u64),
) -> Result<(), Error> {
    let sha256 = region.sha256;
    if buf.is_empty() {
        return Err(Error::Storage);
    }
    let about = Sha256::new().chain_update(b"download").chain_update(sha256).finalize().into();
    let known = Note::load(card).await?.filter(|n| n.about == about);
    let mut have = card.len().await?;
    let mut note = known.unwrap_or(Note { about, tag: Text::new(), counts: [0; 4] });
    if known.is_none() || have > region.bytes {
        card.discard().await?;
        have = 0;
        note.tag.clear();
    }
    has_room(card, region.bytes - have).await?;
    if known.is_none() {
        note.save(card).await?;
    }
    progress(have);
    while have < region.bytes {
        let get = Get::new(region.url, Keep).tag(note.tag.as_str()).up_to(region.bytes - have);
        let get = if have > 0 { get.range(have, None) } else { get };
        let mut reply = match client.get(&get).await {
            Err(e @ (Error::NoRanges | Error::Changed)) => {
                // From the start, then, if it still is the file of the list.
                card.discard().await?;
                note.tag.clear();
                note.save(card).await?;
                have = 0;
                progress(0);
                if e == Error::Changed {
                    return Err(e);
                }
                continue;
            }
            other => other?,
        };
        if reply.answer.total.is_some_and(|t| t != region.bytes) {
            return Err(Error::Changed);
        }
        if region.marked && note.tag != reply.answer.tag {
            note.tag = reply.answer.tag;
            note.save(card).await?;
        }
        let mut flushed = have;
        let result = loop {
            // Whole buffers from round places are quickest for the card.
            let mut n = 0;
            let most = buf.len() - (have % buf.len() as u64) as usize;
            let read = loop {
                match reply.read(&mut buf[n..most]).await {
                    Ok(0) => break Err(Error::Cut),
                    Ok(more) => n += more,
                    Err(e) => break Err(e),
                }
                if n == most || have + n as u64 >= region.bytes {
                    break Ok(());
                }
            };
            if have + n as u64 > region.bytes {
                break Err(Error::Changed);
            }
            card.write(have, &buf[..n]).await?;
            have += n as u64;
            progress(have);
            if have - flushed >= STRIDE {
                card.flush().await?;
                flushed = have;
            }
            if read.is_err() || have == region.bytes {
                break read;
            }
        };
        card.flush().await?;
        result?;
    }

    let mut sum = Sha256::new();
    let mut at = 0;
    let mut head = [0; hand_map::format::HEADER_LEN];
    while at < region.bytes {
        let n = buf.len().min((region.bytes - at) as usize);
        card.read(at, &mut buf[..n]).await?;
        sum.update(&buf[..n]);
        at += n as u64;
    }
    let right = <[u8; 32]>::from(sum.finalize()) == sha256;
    if right && region.bytes >= head.len() as u64 {
        card.read(0, &mut head).await?;
    }
    if !right || !is_good(&head) {
        card.discard().await?;
        // The right bytes, but for another version of this software.
        return Err(if right { Error::Unusable } else { Error::Damaged });
    }
    card.finish().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::format;
    use std::string::ToString;

    #[test]
    fn lines() {
        let sum = "0123456789abcdef".repeat(4);
        let r = Region::parse(&format!("1000 {sum} north ridge.hmap\r")).unwrap();
        assert_eq!((r.name.as_str(), r.bytes, r.sha256.unwrap()[1]), ("north ridge.hmap", 1000, 0x23));
        assert_eq!(r.url("https://a.org/maps/").unwrap().as_str(), "https://a.org:443/maps/north%20ridge.hmap");
        let p = Region::parse("120000000000 - planet.pmtiles").unwrap();
        assert_eq!((p.bytes, p.sha256), (120_000_000_000, None));
        for bad in [
            "".to_string(),
            format!("1000 {sum}"),
            "1000 name.hmap".to_string(),
            "1000 - name.hmap".to_string(),
            format!("1000 {} name.hmap", &sum[1..]),
            format!("1000 {}g name.hmap", &sum[1..]),
            format!("-5 {sum} name.hmap"),
            format!("5000000000 {sum} name.hmap"),
            format!("1000 {sum} ../name.hmap"),
            format!("1000 {sum} .name.hmap"),
            format!("1000 {sum} name.exe"),
            format!("1000 {sum} {}.hmap", "x".repeat(100)),
        ] {
            assert_eq!(Region::parse(&bad), None, "{bad}");
        }
    }

    #[test]
    fn notes() {
        let n = Note { about: [7; 32], tag: Text::of(&"x".repeat(MAX_TAG)).unwrap(), counts: [1, 2, 3, u32::MAX] };
        let b = n.encode();
        assert_eq!(Note::decode(&b), Some(n));
        for i in 0..NOTE {
            let mut bad = b;
            bad[i] ^= 1;
            assert_eq!(Note::decode(&bad), None);
        }
        assert_eq!(Note::decode(&[0; NOTE]), None);
    }
}
