//! The bodies of the fuzz targets, also replayed on stable by
//! `tests/fuzz_corpus.rs`.

#![allow(clippy::missing_panics_doc)]

use hand_audio::{Format, OggCodec};

/// Ring refill sizes; 0: as much as fits.
const CHUNKS: [usize; 5] = [0, 1, 7, 509, 4096];

/// Steps a file of `len` bytes may take.
fn budget(len: usize) -> u64 {
    200_000 + 8 * len as u64
}

/// Tag reader over a simulated ring: byte 0 picks the container and the
/// refill size. It must finish without breaking the `NeedData` contract
/// and with a bounded number of `Continue`s.
pub fn meta(data: &[u8]) {
    use hand_audio::{ByteSource, SliceSource};
    use hand_tags::{MetaStep, Opts, TagReader, Tags};
    let Some((&sel, file)) = data.split_first() else { return };
    let format = [Format::Mpeg, Format::Flac, Format::Wav, Format::Aiff][usize::from(sel & 3)];
    let format = if file.starts_with(b"OggS") { Format::Ogg(OggCodec::Vorbis) } else { format };
    let chunk = CHUNKS[usize::from(sel >> 2) % CHUNKS.len()];
    let mut src = SliceSource::ring(file, 32 * 1024);
    let mut r = TagReader::new(format, Opts::default());
    let mut tags = Tags::default();
    let mut continues = 0usize;
    for _ in 0..budget(file.len()) {
        match r.step(&mut src, &mut tags) {
            Ok(MetaStep::Done) | Err(_) => return,
            Ok(MetaStep::Continue) => {
                continues += 1;
                assert!(continues <= file.len() + 16, "tag reader spins");
            }
            Ok(MetaStep::NeedData(n)) => {
                assert!(n > src.available() && !src.at_end(), "tag reader NeedData contract");
                if chunk == 0 { src.refill() } else { src.trickle(chunk) }
            }
        }
    }
    panic!("tag reader does not finish");
}

/// LRC and SYLT readers over arbitrary bytes.
pub fn lyrics(data: &[u8]) {
    use hand_audio::SliceSource;
    use hand_tags::lrc::{LrcReader, LrcStep};
    use hand_tags::sylt::{SyltReader, SyltStep};
    let mut src = SliceSource::ring(data, 4096);
    let mut r = LrcReader::new(hand_tags::CodePage::Windows1251);
    for _ in 0..budget(data.len()) {
        match r.next(&mut src) {
            LrcStep::Done => break,
            LrcStep::NeedData(_) => src.trickle(97),
            LrcStep::Line(_) => {}
        }
    }
    let mut src = SliceSource::new(data);
    let mut s = SyltReader::new(data.len() as u32, hand_tags::CodePage::Latin1);
    for _ in 0..budget(data.len()) {
        if !matches!(s.next(&mut src), SyltStep::Entry(_)) {
            return;
        }
    }
    panic!("SYLT reader does not finish");
}
