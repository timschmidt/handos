//! The comments of Ogg Vorbis and Ogg Opus files: the second packet, behind
//! the page with the codec's own header. It may run over many pages, as a
//! picture is a comment too; the bytes are gathered across them, and what is
//! too long for a field is skipped.

use hand_audio::{SeekSource, View};

use crate::io::{peek, skip};
use crate::text::Encoding;
use crate::{BUF, MetaError, Progress, SCRATCH, Tags, apply_key, tryp};

/// Bytes of a page's header before the list of its segments.
const HEADER: usize = 27;

struct Page {
    /// Which of the streams in the file it belongs to.
    serial: u32,
    /// The first page of its stream.
    begins: bool,
    header: u32,
    body: u32,
}

impl Page {
    fn parse(v: &View<'_>) -> Option<Self> {
        let segments = usize::from(v.get(HEADER - 1)?);
        (v.starts_with_at(0, b"OggS") && v.byte(4) == 0).then(|| Self {
            serial: v.u32_le(14).unwrap_or(0),
            begins: v.byte(5) & 2 != 0,
            header: (HEADER + segments) as u32,
            body: (0..segments).map(|i| u32::from(v.byte(HEADER + i))).sum(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum O {
    /// "\x03vorbis" or "OpusTags".
    Name,
    VendorLen,
    Count,
    ItemLen,
    /// An item of so many bytes, of which the first ones are looked at.
    Item(u32),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Ogg {
    /// The stream whose first page came first.
    serial: Option<u32>,
    /// Bytes of the present page that were not read yet.
    page: u32,
    phase: O,
    /// Bytes to pass over before the next field.
    skip: u32,
    /// Bytes of the present field that lie in the scratch.
    have: usize,
    items: u32,
}

impl Ogg {
    pub(crate) fn new() -> Self {
        Self { serial: None, page: 0, phase: O::Name, skip: 0, have: 0, items: 0 }
    }

    pub(crate) fn step(
        &mut self,
        src: &mut dyn SeekSource,
        tags: &mut Tags,
        scratch: &mut [u8; BUF],
    ) -> Result<Progress, MetaError> {
        loop {
            if self.page == 0 {
                // Another stream's pages may lie between.
                let Some(page) = Page::parse(&tryp!(header(src))) else { return Ok(Progress::Done) };
                let first = self.serial.is_none();
                if first && !page.begins {
                    return Ok(Progress::Done);
                }
                let ours = !first && self.serial == Some(page.serial);
                self.serial = self.serial.or(Some(page.serial));
                let pass = if ours { page.header } else { page.header + page.body };
                if skip(src, u64::from(pass)).is_err() {
                    return Ok(Progress::Done);
                }
                self.page = if ours { page.body } else { 0 };
                continue;
            }
            if self.skip > 0 {
                let n = self.skip.min(self.page);
                if skip(src, u64::from(n)).is_err() {
                    return Ok(Progress::Done);
                }
                (self.skip, self.page) = (self.skip - n, self.page - n);
                continue;
            }
            let want = match self.phase {
                O::Name => 8,
                O::Item(n) => (n as usize).min(SCRATCH),
                _ => 4,
            };
            if self.have < want {
                let n = (want - self.have).min(self.page as usize);
                let v = tryp!(peek(src, n));
                v.copy_to(0, &mut scratch[self.have..self.have + n]);
                src.consume(n);
                (self.have, self.page) = (self.have + n, self.page - n as u32);
                continue;
            }
            self.have = 0;
            let number = u32::from_le_bytes([scratch[0], scratch[1], scratch[2], scratch[3]]);
            match self.phase {
                O::Name if &scratch[..8] == b"OpusTags" => self.phase = O::VendorLen,
                O::Name if &scratch[..7] == b"\x03vorbis" => {
                    // The eighth byte belongs to the vendor's length already.
                    (scratch[0], self.have, self.phase) = (scratch[7], 1, O::VendorLen);
                }
                O::Name => return Ok(Progress::Done),
                O::VendorLen => (self.skip, self.phase) = (number, O::Count),
                O::Count => (self.items, self.phase) = (number, O::ItemLen),
                O::ItemLen if self.items == 0 => return Ok(Progress::Done),
                O::ItemLen => (self.items, self.phase) = (self.items - 1, O::Item(number)),
                O::Item(n) => {
                    let item = &scratch[..want];
                    if let Some(eq) = item.iter().position(|&c| c == b'=') {
                        let value = Encoding::Utf8.decode(&item[eq + 1..], Default::default());
                        apply_key(tags, &item[..eq], value.as_str(), false);
                    }
                    self.skip = n - want as u32;
                    // The last one: do not ask for the next page.
                    if self.items == 0 {
                        return Ok(Progress::Done);
                    }
                    self.phase = O::ItemLen;
                }
            }
        }
    }
}

/// A page's header with the list of its segments.
fn header(src: &dyn SeekSource) -> Result<View<'_>, crate::io::Pending> {
    let segments = peek(src, HEADER)?.byte(HEADER - 1);
    peek(src, HEADER + usize::from(segments))
}

/// How an Ogg file counts its playing time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Clock {
    serial: u32,
    rate: u32,
    /// Samples that are decoded but not played.
    before: u64,
}

/// The least that can be a page.
pub(crate) const PAGE_MIN: usize = HEADER;

impl Clock {
    /// From the beginning of the file.
    pub(crate) fn new(head: &[u8]) -> Option<Self> {
        let body = head.get(HEADER + usize::from(*head.get(HEADER - 1)?)..)?;
        let (rate, before) = if body.starts_with(b"\x01vorbis") {
            (le32(body, 12)?, 0)
        } else if body.starts_with(b"OpusHead") {
            (48_000, u64::from(u16::from_le_bytes([*body.get(10)?, *body.get(11)?])))
        } else {
            return None;
        };
        (rate > 0 && head.starts_with(b"OggS")).then_some(Self { serial: le32(head, 14)?, rate, before })
    }

    /// The playing time in milliseconds up to the last page that begins in
    /// `part` of the file: a page says how many samples there were with it.
    pub(crate) fn end_ms(&self, part: &[u8]) -> Option<u32> {
        let last = part.windows(PAGE_MIN).rev().find_map(|page| {
            let samples = u64::from_le_bytes(page.get(6..14)?.try_into().ok()?);
            let ours = page.starts_with(b"OggS\0") && le32(page, 14) == Some(self.serial);
            (ours && samples != u64::MAX).then_some(samples)
        })?;
        let ms = last.saturating_sub(self.before).checked_mul(1000)? / u64::from(self.rate);
        u32::try_from(ms).ok()
    }
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
