//! ID3 `SYLT` (synchronised lyrics) frame bodies: encoding, language,
//! time-stamp format, content type, descriptor, then (text, time) pairs.
//! Start the reader at [`crate::Lyrics::at`] of a `Synced` lyrics location
//! (`at.unsync` set: the caller removes unsynchronisation first).

use hand_audio::{ByteSource, View};

use crate::text::{CodePage, Encoding, Text};

const MAX_ITEM: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyltEntry {
    /// Milliseconds if [`SyltReader::ms`], else MPEG frames.
    pub time: u32,
    pub text: Text,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyltStep {
    Entry(SyltEntry),
    NeedData(usize),
    Done,
}

#[derive(Debug, Clone, Copy)]
pub struct SyltReader {
    left: u64,
    enc: Option<Encoding>,
    /// Time stamps are milliseconds (format 2); else MPEG frames (1).
    pub ms: bool,
    cp: CodePage,
}

impl SyltReader {
    /// A reader for a frame body of `len` bytes.
    #[must_use]
    pub fn new(len: u32, cp: CodePage) -> Self {
        Self { left: u64::from(len), enc: None, ms: true, cp }
    }

    pub fn next(&mut self, src: &mut dyn ByteSource) -> SyltStep {
        loop {
            if let Some(step) = self.item(src) {
                return step;
            }
        }
    }

    /// One header or entry; `None` after the header (read on).
    fn item(&mut self, src: &mut dyn ByteSource) -> Option<SyltStep> {
        if src.at_end() {
            // A length beyond the file's end: what is there counts.
            self.left = self.left.min(src.available() as u64);
        }
        let want = (self.left as usize).min(MAX_ITEM + 6);
        if want == 0 {
            return Some(SyltStep::Done);
        }
        let Some(v) = View::peek(src, want) else {
            return Some(SyltStep::NeedData(want));
        };
        let mut b = [0u8; MAX_ITEM + 6];
        v.copy_to(0, &mut b[..want]);
        let b = &b[..want];
        let Some(enc) = self.enc else {
            let Some(enc) = b.first().copied().and_then(Encoding::from_id3) else {
                self.left = 0;
                return Some(SyltStep::Done);
            };
            let Some((_, after)) = b.get(6..).and_then(|d| enc.terminated(d)) else {
                self.left = 0;
                return Some(SyltStep::Done);
            };
            self.ms = b[4] == 2;
            self.enc = Some(enc);
            src.consume(6 + after);
            self.left -= (6 + after) as u64;
            return None;
        };
        let Some((tl, after)) = enc.terminated(b) else {
            self.left = 0;
            return Some(SyltStep::Done);
        };
        let Some(t) = b.get(after..after + 4) else {
            self.left = 0;
            return Some(SyltStep::Done);
        };
        let time = u32::from_be_bytes([t[0], t[1], t[2], t[3]]);
        let text = enc.decode(&b[..tl], self.cp);
        src.consume(after + 4);
        self.left -= (after + 4) as u64;
        Some(SyltStep::Entry(SyltEntry { time, text }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hand_audio::SliceSource;

    #[test]
    fn entries() {
        let mut body = std::vec::Vec::new();
        body.extend_from_slice(&[3, b'e', b'n', b'g', 2, 1]);
        body.extend_from_slice(b"desc\0");
        for (t, s) in [(1000u32, "one"), (2500, "two")] {
            body.extend_from_slice(s.as_bytes());
            body.push(0);
            body.extend_from_slice(&t.to_be_bytes());
        }
        let mut src = SliceSource::new(&body);
        let mut r = SyltReader::new(body.len() as u32, CodePage::Latin1);
        let mut got = std::vec::Vec::new();
        while let SyltStep::Entry(e) = r.next(&mut src) {
            got.push((e.time, std::string::String::from(e.text.as_str())));
        }
        assert!(r.ms);
        assert_eq!(got, std::vec![(1000, "one".into()), (2500, "two".into())]);
    }

    fn all(body: &[u8], len: u32) -> (std::vec::Vec<(u32, std::string::String)>, bool) {
        let mut src = SliceSource::ring(body, 600);
        let mut r = SyltReader::new(len, CodePage::Latin1);
        let mut got = std::vec::Vec::new();
        for _ in 0..10_000 {
            match r.next(&mut src) {
                SyltStep::Entry(e) => got.push((e.time, e.text.as_str().into())),
                SyltStep::NeedData(n) => {
                    assert!(n > src.available() && !src.at_end());
                    src.trickle(11);
                }
                // It stays at the end.
                SyltStep::Done => {
                    assert_eq!(r.next(&mut src), SyltStep::Done);
                    return (got, r.ms);
                }
            }
        }
        panic!("no end")
    }

    /// More than the buffer holds, arriving slowly.
    #[test]
    fn long_lyrics() {
        let mut body = std::vec::Vec::from(*b"\x03eng\x02\x01\0");
        for t in 0..300u32 {
            body.extend_from_slice(b"la\0");
            body.extend_from_slice(&t.to_be_bytes());
        }
        let (got, ms) = all(&body, body.len() as u32);
        assert!(ms && got.len() == 300 && got.iter().zip(0..).all(|(g, t)| *g == (t, "la".into())));
    }

    #[test]
    fn damaged() {
        let body = b"\x02eng\x01\x01\0\0\0a\0\0\0\0\0\x05\0b\0\0\0\0\0\x09";
        let two = std::vec![(5, "a".into()), (9, "b".into())];
        // UTF-16, times in frames; what follows the frame is not read.
        assert_eq!(all(body, body.len() as u32), (two.clone(), false));
        let more = [&body[..], b"\0c\0\0\0\0\0\x0A"].concat();
        assert_eq!(all(&more, body.len() as u32), (two.clone(), false));
        // The last entry without its time or the end of its text: left out.
        for cut in [2, 5, 6] {
            assert_eq!(all(&body[..body.len() - cut], (body.len() - cut) as u32).0, two[..1]);
        }
        // Nothing, an unknown encoding, no end of the descriptor, more
        // promised than there is.
        for b in [&b""[..], b"\x04eng\x02\x01\0", b"\x03eng", b"\x03eng\x02\x01desc"] {
            assert!(all(b, b.len() as u32).0.is_empty());
        }
        assert_eq!(all(body, 5000).0, two);
    }
}
