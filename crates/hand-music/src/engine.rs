//! From the bytes of a file to sound in the ring.
//!
//! The engine is one endless piece of work: find out what the file is, open
//! its decoder, and block by block turn it into stereo in 16 bits at a rate
//! that the converter can run at. It gives way after every block and
//! sleeps while there is no room, no bytes or nothing to do.
//!
//! At the end of a file it goes straight on with the one that the
//! [`Reader`](crate::Reader) has begun to read behind it: the new decoder
//! opens while there is more than a second of sound left. That is what makes
//! songs follow each other without a gap.

use embassy_futures::yield_now;
use embassy_sync::blocking_mutex::raw::RawMutex;
use hand_audio::any::{self, AnyDecoder};
use hand_audio::{
    ByteSource, ContainerInfo, DecodeError, Format, OpenError, PcmBlock, Probe, SeekStep, Step, StreamInfo, StreamRing,
    Unsupported, probe,
};
use hand_dsp::Resampler;
use hand_dsp::decimate::{Decimator, Source};
use hand_ui::Str;

use crate::sound::{Order, Put, Start, What};
use crate::tempo::Tempo;
use crate::{Complaint, Deck};

/// A song is given up when so many bytes in a row made no sound.
const HOPELESS: u64 = 256 * 1024;
/// Frames that go into the ring at once: 1.5 KB for the steps between.
const BATCH: usize = 128;
/// The rates that [`hand_dsp`] passes or divides by itself.
const DIRECT: [u32; 8] = [16_000, 32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000];
/// Those that the converter runs at (its data sheet, table 11), without the
/// ones above hearing.
const RATES: [u32; 4] = [16_000, 32_000, 44_100, 48_000];

/// One file in the stream ring.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Tape {
    pub song: u32,
    /// What its name ends with.
    pub kind: Str<8>,
}

/// The bytes of the present file and the next one.
pub(crate) struct Stream<'d> {
    pub ring: StreamRing<'d>,
    pub now: Option<Tape>,
    pub next: Option<Tape>,
}

/// What the engine needs beside the decoder's memory.
pub struct Bench {
    halves: Decimator,
    resampler: Resampler,
    /// Samples with room above for what the filters add: full scale is 2^27.
    wide: [i32; 2 * BATCH],
    batch: [[i16; 2]; BATCH],
}

impl Bench {
    #[must_use]
    pub fn new() -> Self {
        Self { halves: Decimator::new(), resampler: Resampler::new(), wide: [0; 2 * BATCH], batch: [[0; 2]; BATCH] }
    }
}

impl Default for Bench {
    fn default() -> Self {
        Self::new()
    }
}

/// See the [module's](self) description.
pub struct Engine<'d, M: RawMutex> {
    deck: &'d Deck<'d, M>,
    arena: &'d mut [u8],
    bench: &'d mut Bench,
    /// The turn of the order that is being done.
    turn: u32,
}

/// Why a song does not go on.
enum Break {
    /// There is another order.
    Late,
    Bad(Complaint),
}

impl From<Complaint> for Break {
    fn from(c: Complaint) -> Self {
        Self::Bad(c)
    }
}

impl From<OpenError> for Break {
    fn from(e: OpenError) -> Self {
        Self::Bad(match e {
            OpenError::Unsupported(Unsupported::Channels(_)) => Complaint::Channels,
            OpenError::Unsupported(Unsupported::Rate(_)) => Complaint::Rate,
            OpenError::Unsupported(Unsupported::BadHeader) | OpenError::NeedData(_) => Complaint::Damaged,
            _ => Complaint::Unknown,
        })
    }
}

/// How a stream reaches the converter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Path {
    out: u32,
    resample: bool,
}

/// The rate for the converter: the song's own where it can, else the nearest
/// above that has a simple ratio to it.
fn path(rate: u32) -> Option<Path> {
    if DIRECT.contains(&rate) {
        let out = RATES.into_iter().find(|r| rate.is_multiple_of(*r) && rate / r <= 4 && *r >= rate.min(44_100))?;
        return Some(Path { out, resample: false });
    }
    if !(4000..=100_000).contains(&rate) {
        return None;
    }
    let simple = |out: &u32| {
        let (mut a, mut b) = (*out, rate);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        *out / a <= hand_dsp::resample::PLACES as u32
    };
    let above = RATES.into_iter().filter(|r| *r >= rate);
    let out = above.clone().find(simple).or(above.min()).unwrap_or(48_000);
    Some(Path { out: if rate > 48_000 { 48_000 } else { out }, resample: true })
}

impl<'d, M: RawMutex> Engine<'d, M> {
    pub(crate) fn new(deck: &'d Deck<'d, M>, arena: &'d mut [u8], bench: &'d mut Bench) -> Self {
        Self { deck, arena, bench, turn: 0 }
    }

    /// Does the work for ever. Between two of its rests it decodes one block.
    pub async fn run(&mut self) -> ! {
        // The last song ended by itself: its follower may be taken over.
        let mut follow = false;
        loop {
            if let Some((order, turn)) = self.deck.sound.take_order() {
                self.turn = turn;
                follow = match order {
                    Order::Open(at) => self.song(at).await,
                    Order::Seek(at) => {
                        // The song had just come to its end.
                        if let Some(s) = &mut *self.deck.stream.lock().await {
                            s.ring.skip_to(0);
                        }
                        self.song(at).await
                    }
                    Order::Next => true,
                    Order::Stop => false,
                };
                continue;
            }
            if follow && self.hand_over().await {
                follow = self.song(0).await;
                continue;
            }
            self.deck.sound.wake.wait().await;
        }
    }

    /// The next file becomes the present one, if there is one.
    async fn hand_over(&mut self) -> bool {
        let mut s = self.deck.stream.lock().await;
        let Some(s) = &mut *s else { return false };
        if self.deck.sound.is_late(self.turn) || s.next.is_none() || !s.ring.hand_over() {
            return false;
        }
        s.now = s.next.take();
        true
    }

    /// Plays the present file. True if it came to its natural end.
    async fn song(&mut self, from: u64) -> bool {
        let Some(tape) = self.deck.stream.lock().await.as_ref().and_then(|s| s.now) else { return false };
        let done = self.play(tape, from).await;
        let end = match done {
            Ok(()) => What::End(tape.song, None),
            Err(Break::Bad(c)) => What::End(tape.song, Some(c)),
            Err(Break::Late) => return false,
        };
        mark(self.deck, self.turn, end).await.is_ok() && done.is_ok()
    }

    async fn play(&mut self, tape: Tape, from: u64) -> Result<(), Break> {
        let (deck, mut turn) = (self.deck, self.turn);
        let kind = Some(tape.kind.as_bytes()).filter(|k| !k.is_empty());
        let format = find_format(deck, turn, kind).await?;
        let hint = ContainerInfo { format, gapless: None, stream_len: None };
        let plan = loop {
            let need = {
                let s = deck.stream.lock().await;
                let s = s.as_ref().ok_or(Break::Late)?;
                match any::inspect(format, &s.ring, &hint) {
                    Err(OpenError::NeedData(n)) if !s.ring.at_end() => n,
                    r => break r?,
                }
            };
            more(deck, turn, need).await?;
        };
        let info = plan.info;
        let way = path(info.rate).ok_or(Complaint::Rate)?;
        if !(1..=2).contains(&info.channels) {
            return Err(Complaint::Channels.into());
        }
        let (arena, rest) = self.arena.split_at_mut_checked(plan.arena).ok_or(Complaint::Unknown)?;
        let mut tempo = Tempo::new(rest);
        let (mut decoder, info) = {
            let mut s = deck.stream.lock().await;
            let s = s.as_mut().filter(|_| !deck.sound.is_late(turn)).ok_or(Break::Late)?;
            any::open(format, &mut s.ring, arena, &hint)?
        };
        self.bench.halves.set_factor(if way.resample { 1 } else { (info.rate / way.out) as u8 });
        if way.resample {
            self.bench.resampler.set(info.rate, way.out);
        }
        let mut frame = 0;
        if from > 0 {
            frame = seek(deck, turn, &mut decoder, from).await?;
        }
        begin(deck, turn, tape.song, frame, &info, way.out, &mut tempo).await?;
        // After a jump nothing need be left.
        let mut heard = from > 0;
        let mut since = position(deck).await;
        loop {
            if deck.sound.is_late(turn) {
                // Only a jump keeps this decoder.
                let Some((Order::Seek(to), new)) = deck.sound.take_seek() else { return Err(Break::Late) };
                (turn, self.turn, heard) = (new, new, true);
                self.bench.halves.reset();
                self.bench.resampler.reset();
                let frame = seek(deck, turn, &mut decoder, to).await?;
                begin(deck, turn, tape.song, frame, &info, way.out, &mut tempo).await?;
                since = position(deck).await;
            }
            let (step, at, end) = {
                let mut s = deck.stream.lock().await;
                if deck.sound.is_late(turn) {
                    continue;
                }
                let s = s.as_mut().ok_or(Break::Late)?;
                let step = decoder.decode(&mut s.ring);
                if s.ring.available() < s.ring.capacity() / 4 * 3 {
                    deck.card_wake.signal(());
                }
                (step, s.ring.position(), s.ring.at_end())
            };
            match step {
                Ok(Step::Pcm(mut block)) => {
                    (heard, since) = (true, at);
                    match self.bench.give(deck, turn, &mut block, info.channels, way.resample, &mut tempo).await {
                        Err(Break::Late) | Ok(()) => {}
                        Err(e) => return Err(e),
                    }
                }
                Ok(Step::NeedData(n)) if !end => match more(deck, turn, n).await {
                    Err(Break::Late) | Ok(()) => {}
                    Err(e) => return Err(e),
                },
                Ok(Step::NeedData(_) | Step::EndOfStream) => break,
                Err(DecodeError::Corrupt) if at.abs_diff(since) < HOPELESS => {}
                Err(_) => return Err(Complaint::Damaged.into()),
            }
            yield_now().await;
        }
        if !heard && info.frames != Some(0) {
            return Err(Complaint::Damaged.into());
        }
        if way.resample {
            self.bench.finish(deck, turn, &mut tempo).await?;
        }
        if tempo.is_on() {
            tempo.end();
            stretch(deck, turn, &mut tempo, &[]).await?;
        }
        Ok(())
    }
}

async fn position<M: RawMutex>(deck: &Deck<'_, M>) -> u64 {
    deck.stream.lock().await.as_ref().map_or(0, |s| s.ring.position())
}

/// Waits for bytes, room or an order; which it was, the caller finds out.
async fn more<M: RawMutex>(deck: &Deck<'_, M>, turn: u32, need: usize) -> Result<(), Break> {
    deck.card_wake.signal(());
    loop {
        if deck.sound.is_late(turn) {
            return Err(Break::Late);
        }
        {
            let s = deck.stream.lock().await;
            let s = s.as_ref().ok_or(Break::Late)?;
            if s.ring.available() >= need || s.ring.at_end() {
                return Ok(());
            }
            if need > s.ring.capacity() {
                return Err(Complaint::Unknown.into());
            }
        }
        deck.sound.wake.wait().await;
    }
}

async fn mark<M: RawMutex>(deck: &Deck<'_, M>, turn: u32, what: What) -> Result<(), Break> {
    loop {
        match deck.sound.mark(turn, what) {
            Put::Took(_) => break,
            Put::Late => return Err(Break::Late),
            Put::Full => deck.sound.wake.wait().await,
        }
    }
    deck.card_wake.signal(());
    Ok(())
}

async fn begin<M: RawMutex>(
    deck: &Deck<'_, M>,
    turn: u32,
    song: u32,
    frame: u64,
    info: &StreamInfo,
    out: u32,
    tempo: &mut Tempo<'_>,
) -> Result<(), Break> {
    let wanted = deck.sound.speed();
    let speed = tempo.begin(out, wanted);
    mark(deck, turn, What::Start(Start { song, frame, rate: info.rate, out, frames: info.frames, speed, wanted })).await
}

/// What the file is; its read position is behind any tags then.
async fn find_format<M: RawMutex>(deck: &Deck<'_, M>, turn: u32, kind: Option<&[u8]>) -> Result<Format, Break> {
    loop {
        let need = {
            let mut s = deck.stream.lock().await;
            let s = s.as_mut().filter(|_| !deck.sound.is_late(turn)).ok_or(Break::Late)?;
            match probe(&s.ring, kind) {
                Probe::Found(f) => return Ok(f),
                Probe::Skip(n) => {
                    match usize::try_from(n) {
                        Ok(n) if n <= s.ring.available() => s.ring.consume(n),
                        _ => {
                            let to = s.ring.position().saturating_add(n);
                            if s.ring.len().is_some_and(|l| to > l) {
                                return Err(Complaint::Damaged.into());
                            }
                            s.ring.skip_to(to);
                        }
                    }
                    1
                }
                Probe::NeedData(n) if !s.ring.at_end() => n,
                Probe::NeedData(_) if s.ring.len() == Some(0) => return Err(Complaint::Damaged.into()),
                _ => return Err(Complaint::Unknown.into()),
            }
        };
        more(deck, turn, need).await?;
    }
}

/// Moves the decoder; the frame where it goes on.
async fn seek<M: RawMutex>(deck: &Deck<'_, M>, turn: u32, decoder: &mut AnyDecoder<'_>, to: u64) -> Result<u64, Break> {
    loop {
        let need = {
            let mut s = deck.stream.lock().await;
            let s = s.as_mut().filter(|_| !deck.sound.is_late(turn)).ok_or(Break::Late)?;
            match decoder.seek(&mut s.ring, to) {
                Ok(SeekStep::Done(f)) => return Ok(f),
                Ok(SeekStep::NeedData(n)) => n,
                Err(_) => return Err(Complaint::Damaged.into()),
            }
        };
        more(deck, turn, need).await?;
        yield_now().await;
    }
}

impl Bench {
    async fn give<M: RawMutex>(
        &mut self,
        deck: &Deck<'_, M>,
        turn: u32,
        block: &mut PcmBlock<'_>,
        channels: u8,
        resample: bool,
        tempo: &mut Tempo<'_>,
    ) -> Result<(), Break> {
        let ch = if channels == 1 { 1 } else { 2 };
        let frames = block.len() / ch;
        // One frame becomes up to four, or five where the ratio is odd.
        let most = if resample { BATCH / 8 } else { BATCH };
        let mut done = 0;
        while done < frames {
            let n = most.min(frames - done);
            let part = done * ch..(done + n) * ch;
            done += n;
            let part = match &*block {
                PcmBlock::I16(s) => Source::I16(s.get(part).unwrap_or(&[])),
                PcmBlock::I32(s) => Source::I32(s.get(part).unwrap_or(&[])),
            };
            let n = match part {
                _ if self.halves.is_active() => self.halves.process(part, &mut self.wide, ch),
                Source::I16(s) => {
                    self.wide.iter_mut().zip(s).for_each(|(to, x)| *to = i32::from(*x) << 12);
                    n
                }
                Source::I32(s) => {
                    self.wide.iter_mut().zip(s).for_each(|(to, x)| *to = x >> 4);
                    n
                }
            };
            let mut filled = 0;
            for wide in self.wide[..n * ch].chunks_exact(ch) {
                let round = |x: i32| ((x + (1 << 11)) >> 12).clamp(-32_768, 32_767) as i16;
                let frame = [round(wide[0]), round(wide[ch - 1])];
                let batch = &mut self.batch;
                let mut add = |f| {
                    if let Some(to) = batch.get_mut(filled) {
                        *to = f;
                        filled += 1;
                    }
                };
                if resample { self.resampler.feed(frame, add) } else { add(frame) }
            }
            emit(deck, turn, tempo, &self.batch[..filled]).await?;
        }
        Ok(())
    }

    /// What the resampler still holds.
    async fn finish<M: RawMutex>(&mut self, deck: &Deck<'_, M>, turn: u32, tempo: &mut Tempo<'_>) -> Result<(), Break> {
        let (mut n, batch) = (0, &mut self.batch);
        self.resampler.finish(|f| {
            if let Some(to) = batch.get_mut(n) {
                *to = f;
                n += 1;
            }
        });
        emit(deck, turn, tempo, &self.batch[..n]).await
    }
}

async fn emit<M: RawMutex>(
    deck: &Deck<'_, M>,
    turn: u32,
    tempo: &mut Tempo<'_>,
    frames: &[[i16; 2]],
) -> Result<(), Break> {
    if tempo.is_on() { stretch(deck, turn, tempo, frames).await } else { put(deck, turn, frames).await }
}

/// Gives out all that becomes of `frames` at another speed.
async fn stretch<M: RawMutex>(
    deck: &Deck<'_, M>,
    turn: u32,
    tempo: &mut Tempo<'_>,
    mut frames: &[[i16; 2]],
) -> Result<(), Break> {
    loop {
        let (took, made) = tempo.turn(frames);
        if (took, made) == (0, 0) {
            return Ok(());
        }
        frames = &frames[took..];
        put(deck, turn, &tempo.out[..made]).await?;
    }
}

async fn put<M: RawMutex>(deck: &Deck<'_, M>, turn: u32, mut frames: &[[i16; 2]]) -> Result<(), Break> {
    while !frames.is_empty() {
        match deck.sound.put(turn, frames) {
            Put::Took(n) => frames = &frames[n..],
            Put::Full => deck.sound.wake.wait().await,
            Put::Late => return Err(Break::Late),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_rate_becomes_one_of_the_converters() {
        let to = |r| path(r).map(|p| (p.out, p.resample));
        for r in RATES {
            assert_eq!(to(r), Some((r, false)));
        }
        for (r, out) in [(88_200, 44_100), (96_000, 48_000), (176_400, 44_100), (192_000, 48_000)] {
            assert_eq!(to(r), Some((out, false)));
        }
        for (r, out) in [
            (8000, 16_000),
            (11_025, 44_100),
            (12_000, 16_000),
            (22_050, 44_100),
            (24_000, 32_000),
            (37_800, 44_100),
            (64_000, 48_000),
            (44_099, 44_100),
            (47_999, 48_000),
        ] {
            assert_eq!(to(r), Some((out, true)), "{r}");
        }
        assert_eq!((to(0), to(3999), to(352_800), to(u32::MAX)), (None, None, None, None));
    }
}
