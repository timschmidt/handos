//! What each fuzz target does with its input.
//!
//! A target panics only for a real bug: a panic inside a decoder, a broken
//! contract (`NeedData` that cannot be satisfied, an empty PCM block), or a
//! stream that does not end within the iteration budget.

use hand_audio::{Format, SeekStep};

use super::drive::{self, Cfg, Fail, Next};

/// Ring refill granularities the fuzzer chooses from.
const CHUNKS: [usize; 5] = [0, 1, 7, 509, 4096];

fn cfg(sel: u8, force: Option<Format>) -> Cfg {
    Cfg { ring: 32 * 1024, chunk: CHUNKS[usize::from(sel) % CHUNKS.len()], arena: 72 * 1024, force }
}

fn verdict(r: Result<(), Fail>) {
    match r {
        Ok(()) | Err(Fail::Probe | Fail::Open(_) | Fail::ArenaBudget { .. } | Fail::Decode(_)) => {}
        Err(f @ (Fail::Contract(_) | Fail::NoEnd { .. })) => panic!("decoder bug: {f:?}"),
    }
}

/// Decode `file` to the end; after `seek_after` blocks, seek to `target`.
fn run(file: &[u8], cfg: &Cfg, seek_after: Option<(u32, u64)>) -> Result<(), Fail> {
    let mut src =
        if cfg.ring == 0 { hand_audio::SliceSource::new(file) } else { hand_audio::SliceSource::ring(file, cfg.ring) };
    let (format, hint) = drive::probe(&mut src, cfg, None)?;
    let mut arena = vec![0u8; cfg.arena];
    let (mut d, _, _) = drive::open(&mut src, cfg, format, &hint, &mut arena)?;
    let (mut out, mut corrupt, mut ns) = (Vec::new(), 0u32, 0u128);
    let max = drive::budget(file.len());
    let mut blocks = 0u32;
    let mut iters = 0u64;
    loop {
        iters += 1;
        if iters > max {
            return Err(Fail::NoEnd { iters });
        }
        if let Some((after, target)) = seek_after
            && blocks == after
        {
            blocks += 1;
            loop {
                iters += 1;
                if iters > max {
                    return Err(Fail::NoEnd { iters });
                }
                match d.seek(&mut src, target).map_err(Fail::Decode)? {
                    SeekStep::Done(_) => break,
                    SeekStep::NeedData(n) => {
                        if n <= hand_audio::ByteSource::available(&src) || n > hand_audio::MAX_PEEK {
                            return Err(Fail::Contract("seek NeedData out of range"));
                        }
                        if hand_audio::ByteSource::at_end(&src) {
                            return Err(Fail::Contract("seek NeedData at the end"));
                        }
                        drive::refill(&mut src, cfg);
                    }
                }
            }
        }
        out.clear();
        match drive::step(&mut d, &mut src, cfg, &mut out, &mut corrupt, &mut ns)? {
            Some(Next::End) => return Ok(()),
            Some(Next::Pcm) => blocks += 1,
            None => {}
        }
    }
}

/// Probe and decode anything. Byte 0 selects the refill pattern, bytes 1–2
/// an optional seek; the rest is the file.
pub fn decode_any(data: &[u8]) {
    decode_with(data, None);
}

/// Decode with a forced decoder (the decoder's frame entry, whatever the
/// probe would say).
pub fn decode_with(data: &[u8], force: Option<Format>) {
    if data.len() < 3 {
        return;
    }
    let cfg = cfg(data[0], force);
    let s = u16::from_le_bytes([data[1], data[2]]);
    let seek = (s != 0).then(|| (u32::from(s & 7), u64::from(s >> 3) * 1153));
    verdict(run(&data[3..], &cfg, seek));
}

pub fn wav(data: &[u8]) {
    decode_with(data, Some(Format::Wav));
}

pub fn mp3(data: &[u8]) {
    decode_with(data, Some(Format::Mpeg));
}

pub fn flac(data: &[u8]) {
    decode_with(data, Some(Format::Flac));
}

pub fn vorbis(data: &[u8]) {
    decode_with(data, Some(Format::Ogg(hand_audio::OggCodec::Vorbis)));
}

pub fn opus(data: &[u8]) {
    decode_with(data, Some(Format::Ogg(hand_audio::OggCodec::Opus)));
}

/// The Ogg packet readers alone (zero-copy and reassembling), over a
/// simulated ring.
pub fn ogg(data: &[u8]) {
    use hand_audio::ogg::{Next, assembled, ranges};
    use hand_audio::{ByteSource, SliceSource};
    let Some((&sel, file)) = data.split_first() else { return };
    let chunk = CHUNKS[usize::from(sel) % CHUNKS.len()];
    let feed = |src: &mut SliceSource<'_>, n: usize| {
        assert!(n > src.available() && n <= hand_audio::MAX_PEEK && !src.at_end(), "ogg NeedData contract");
        if chunk == 0 { src.refill() } else { src.trickle(chunk) }
    };
    let mut src = SliceSource::ring(file, 32 * 1024);
    let mut r = ranges::Reader::new();
    let mut done = false;
    for _ in 0..drive::budget(file.len()) {
        match r.next(&mut src) {
            Next::Packet(p) => {
                let v = hand_audio::View::of(&src);
                let _ = p.byte(&v, p.len.saturating_sub(1));
                r.commit(&mut src, &p);
            }
            Next::NeedData(n) => feed(&mut src, n),
            Next::End => {
                done = true;
                break;
            }
            Next::Corrupt => {}
        }
    }
    assert!(done, "ogg range reader does not finish");
    let mut src = SliceSource::ring(file, 32 * 1024);
    let mut r = assembled::PacketReader::new();
    let mut buf = [0u8; 1024];
    for _ in 0..drive::budget(file.len()) {
        match r.next_packet(&mut src, &mut buf) {
            Next::Packet(p) => {
                assert!(p.len <= buf.len());
                if p.bos && r.selected().is_none() {
                    r.select(p.serial);
                }
            }
            Next::NeedData(n) => feed(&mut src, n),
            Next::End => return,
            Next::Corrupt => {}
        }
    }
    panic!("ogg packet reader does not finish");
}

/// Probe only.
pub fn probe(data: &[u8]) {
    let src = hand_audio::SliceSource::new(data);
    let _ = hand_audio::probe(&src, Some(b"mp3"));
    let _ = hand_audio::probe(&src, None);
}

/// A named target body.
pub type Target = (&'static str, fn(&[u8]));

/// The targets, by name.
pub const TARGETS: &[Target] = &[
    ("decode_any", decode_any),
    ("wav", wav),
    ("mp3", mp3),
    ("flac", flac),
    ("vorbis", vorbis),
    ("opus", opus),
    ("ogg", ogg),
    ("probe", probe),
];
