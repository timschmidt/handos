//! Playback speed with the pitch kept: a WSOLA time stretch (waveform-similarity overlap-add; after
//! W. Verhelst and S. Hermans, "An overlap-add technique based on waveform
//! similarity for high quality time-scale modification of speech", ICASSP
//! 1993; own derivation from the published method).
//!
//! # Method
//!
//! The output is made of pieces of the source, each played as it is, so the
//! pitch does not change; the pieces are taken closer together (slower) or
//! further apart (faster) than they are played. For every [`HOP_MS`] of
//! output the **nominal** place in the source moves by `HOP_MS × speed`,
//! exactly (the remainder is carried), so the tempo has no error however
//! long the track. The piece itself may start up to [`Plan::seek`] frames
//! after the nominal place:
//!
//! * where the piece before it simply goes on, when that place is in reach:
//!   nothing is cut and nothing is computed (at 0.9× and 1.1× most hops);
//! * else where the source looks most like that continuation (twice the
//!   correlation over the overlap less the energy, the most when equal;
//!   first every fourth frame, then refined), joined to it by a [`OVERLAP_MS`] cross-fade.
//!
//! A cut skips or repeats some of the source, and a drum's stroke with it.
//! `push` notes sudden rises of the level ([`ONSET_RISE`]); a cut that would
//! skip or repeat one waits (the piece before goes on), the time owed is made
//! up at the next cut.
//!
//! A hop and its overlap are a 20 ms window. A cross-fade is a weighted
//! mean, so the output never exceeds the source's peak.
//!
//! What it cannot do: a tone whose period is longer than the
//! search range has no matching place in it. The range is 18 ms, 16.9 ms at
//! 44.1 kHz stereo and 15.0 ms at 48 kHz stereo, so steady tones below 56,
//! 60 and 67 Hz warble (`tests/stretch.rs` prints how much). A short overlap
//! leaves the most room for the range; 4 and 5 ms were measured worse
//! (60 Hz at 1.5×, 44.1 kHz stereo: 3 ms −92 dB, 4 ms −12 dB, 5 ms −7 dB).
//!
//! # Use
//!
//! [`Stretch::push`] takes source samples (as many as fit),
//! [`Stretch::pull`] gives output until it needs more source.
//! [`Stretch::pending`] is the source time taken and not played yet: the
//! player's position is what was pushed less this. [`Stretch::end`] lets
//! the rest play out (a track's end, or speed 1× again): it goes on where
//! the output is, so nothing clicks. A gapless track change just pushes the
//! next track's samples.
//!
//! # Memory
//!
//! A [`Stretch`] is a view of borrowed bytes, aligned to 4: [`STATE_BYTES`]
//! (4 KiB) where there are as many, down to [`STATE_MIN`]. Nothing of it is on the stack.
//!
//! In less than about 4 KiB, stereo is kept packed ([`Stretch::packed`]): the
//! mean of the channels in 16 bits and their difference in 8, once for two
//! frames. At 48 kHz [`STATE_MIN`] then still searches 12.8 ms (steady tones
//! down to 78 Hz). Measured against the full state, voices of 75 to 250 Hz
//! are joined as well within 1.1 dB (`small_state_against_the_full_one`);
//! with whole pairs of samples the range would be 5.9 ms. Equal channels
//! stay exact, the difference of others has an error of about −52 dB of the
//! music and loses its treble above some 10 kHz.

/// Size of a [`Stretch`] where there is room.
pub const STATE_BYTES: usize = 4096;
/// The least a [`Stretch`] works in.
pub const STATE_MIN: usize = 2336;
/// Bytes of the state that are not samples.
const CTL_BYTES: usize = 60;
/// `i16` samples of source kept, at most and at least.
const SAMPLES: usize = (STATE_BYTES - CTL_BYTES) / 2;
const SAMPLES_MIN: usize = (STATE_MIN - CTL_BYTES) / 2;
/// See [`packs`].
const PACK_BELOW: u32 = 14;
/// Frames that share a side when packed.
const PAIR: usize = 2;

/// Output between two decisions, ms (shorter below 0.82×, [`Plan::new`]).
pub const HOP_MS: u32 = 17;
/// Cross-fade between two pieces, ms.
pub const OVERLAP_MS: u32 = 3;
/// The furthest a piece starts after its nominal place, ms (less where the
/// 4 KiB hold less: 48 kHz stereo).
pub const SEEK_MS: u32 = 18;

/// The level is looked at in blocks of this many ms.
const ONSET_MS: u32 = 1;
/// A block this many times louder than any lately is an onset (the memory
/// fades by 1/16 a block, so a low voice's own pulses, 12 ms apart, are
/// none) …
const ONSET_RISE: u32 = 3;
/// … if it is above this (the peak of |left| + |right|, ≈ −42 dBFS).
const ONSET_FLOOR: u32 = 500;
/// Onsets remembered: more than fit the buffer.
const ONSETS: usize = 4;
/// No onset, or one long gone.
const NO_ONSET: i16 = i16::MIN;

/// Speeds, in percent of the source's.
pub const SPEED_MIN: u16 = 50;
pub const SPEED_MAX: u16 = 200;
/// The source's own speed: no stretch is needed.
pub const SPEED_ONE: u16 = 100;

/// The highest rate the state is laid out for (above it the chain has
/// decimated).
pub const RATE_MAX: u32 = 48_000;

/// Frames of each part of a hop, for one format and speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// Frames the buffer holds.
    pub cap: usize,
    /// Output frames of a hop.
    pub hop: usize,
    /// Frames of the cross-fade.
    pub overlap: usize,
    /// Offsets searched: 0 ..= seek.
    pub seek: usize,
    /// Frames after the continuation in which an onset is looked for before
    /// a cut skips them (a hop and an overlap, or what the buffer holds).
    pub look: usize,
}

impl Plan {
    /// The plan for `rate` (≤ [`RATE_MAX`]), `channels` (1 or 2) and
    /// `speed` percent.
    #[must_use]
    pub const fn new(rate: u32, channels: usize, speed: u16) -> Self {
        Self::within(SAMPLES, rate, channels, speed)
    }

    /// The plan in a state of `bytes`, and whether stereo is packed in it.
    #[must_use]
    pub const fn in_bytes(bytes: usize, rate: u32, channels: usize, speed: u16) -> (Self, bool) {
        let samples = (if bytes < STATE_BYTES { bytes } else { STATE_BYTES }).saturating_sub(CTL_BYTES) / 4 * 2;
        (Self::within(samples, rate, channels, speed), packs(samples, rate, channels))
    }

    const fn within(samples: usize, rate: u32, channels: usize, speed: u16) -> Self {
        let packed = packs(samples, rate, channels);
        let cap = if packed {
            cap_packed(samples)
        } else if channels == 2 {
            samples / 2
        } else {
            samples
        };
        let overlap = (rate * OVERLAP_MS / 1000) as usize;
        // Slower than ¾, a shorter hop: what is played again (`back`) stays
        // within an overlap.
        let mut hop = (rate * HOP_MS / 1000) as usize;
        if speed < SPEED_ONE {
            let most = overlap * 100 / (SPEED_ONE - speed) as usize;
            if most < hop {
                hop = most;
            }
        }
        // Behind the search range stay: the continuation (`overlap`) when
        // the source is skipped, the source to be played again when it is
        // repeated.
        let advance = hop * speed as usize / 100;
        let back = hop.saturating_sub(advance);
        let behind = if back > overlap { back } else { overlap };
        // One frame for the carried remainder of the advance.
        let slack = if packed { 1 + 3 * PAIR } else { 1 };
        let room = cap.saturating_sub(overlap + behind + slack);
        let most = (rate * SEEK_MS / 1000) as usize;
        let held = cap.saturating_sub(slack);
        let look = if hop + overlap < held { hop + overlap } else { held };
        Self { cap, hop, overlap, seek: if room < most { room } else { most }, look }
    }
}

/// Stereo in a buffer of `samples` is kept packed ([`Stretch::packed`]): as
/// it is, less than [`PACK_BELOW`] ms would be left to search.
const fn packs(samples: usize, rate: u32, channels: usize) -> bool {
    let kept = 2 * (rate * OVERLAP_MS / 1000) as usize + 1;
    channels == 2 && samples / 2 < kept + (rate * PACK_BELOW / 1000) as usize
}

/// Frames a packed buffer holds: two bytes of mid each, one of side for
/// every [`PAIR`].
const fn cap_packed(samples: usize) -> usize {
    let bytes = samples * 2;
    bytes * PAIR / (2 * PAIR + 1) / 2 * 2
}

/// Every how many frames the first search looks (offsets and samples).
#[must_use]
pub(crate) const fn coarse(rate: u32) -> usize {
    if rate >= 32_000 {
        4
    } else if rate >= 16_000 {
        2
    } else {
        1
    }
}

/// What the output is doing.
const IDLE: u8 = 0;
/// Choosing the next piece (waits for the search range).
const CHOOSE: u8 = 1;
/// Playing the hop.
const PLAY: u8 = 2;
/// Playing what is left ([`Stretch::end`]).
const DRAIN: u8 = 3;

/// The time stretch, a view of its state in borrowed memory
/// ([`Stretch::new_in`], [`Stretch::find`]). See the module documentation.
#[derive(Debug)]
pub struct Stretch<'m> {
    c: &'m mut Ctl,
    /// The source held ([`Ctl::samples`] long): interleaved, or the mids
    /// and behind them the sides ([`Stretch::packed`]).
    buf: &'m mut [i16],
}

/// What a [`Stretch`] keeps besides the source: the state's last bytes, so
/// that it is found whatever the state's size.
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Ctl {
    rate: u32,
    /// Percent of a source frame the nominal place is past `at`.
    frac: u32,
    /// Source frames to drop before the next one is kept (the gap jumped
    /// over at more than twice an overlap's speed-up).
    skip: u32,
    /// Hops that needed a cut (diagnostics and tests).
    cuts: u32,
    /// Nominal start of this hop (below 0 once it is played and dropped).
    at: i32,
    /// The piece played: `buf[piece + i]` is output frame `i`.
    piece: i32,
    /// What `piece` is faded from: `buf[from + i]` for `i < fade`.
    from: i32,
    /// Valid frames in `buf`.
    len: u16,
    /// Output frame of the hop.
    i: u16,
    /// Length of the cross-fade of this hop (0: none).
    fade: u16,
    speed: u16,
    /// The speed asked for: taken up at the next hop.
    want: u16,
    ch: u8,
    state: u8,
    /// [`Stretch::end`] was called.
    ending: u8,
    /// The next place in `onsets`.
    slot: u8,
    /// Places in `buf` where the level rose suddenly.
    onsets: [i16; ONSETS],
    /// The length of the buffer before it.
    samples: u16,
    /// The level lately, and the peak and the frames of the block so far.
    env: u32,
    block: u16,
    blk_n: u16,
}

const _: () = assert!(core::mem::size_of::<Ctl>() == CTL_BYTES);
// The offsets above fit `u16`, and every plan leaves a search range of at
// least 8 ms.
const _: () = {
    assert!(SAMPLES < u16::MAX as usize);
    let rates = [8_000u32, 11_025, 16_000, 22_050, 32_000, 44_100, 48_000];
    let mut r = 0;
    assert!(SAMPLES_MIN.is_multiple_of(2) && PAIR.is_power_of_two());
    while r < rates.len() {
        let mut ch = 1;
        while ch <= 2 {
            let mut s = SPEED_MIN;
            while s <= SPEED_MAX {
                assert!(Plan::new(rates[r], ch, s).seek >= (rates[r] * 8 / 1000) as usize);
                assert!(Plan::within(SAMPLES_MIN, rates[r], ch, s).seek >= (rates[r] * 8 / 1000) as usize);
                s += 1;
            }
            ch += 1;
        }
        r += 1;
    }
};

impl<'m> Stretch<'m> {
    /// A new state at the end of `mem`, idle ([`Stretch::set_format`] before
    /// use): [`STATE_BYTES`], or all of `mem` if that is less. `None`:
    /// `mem` is shorter than [`STATE_MIN`].
    #[must_use]
    pub fn new_in(mem: &'m mut [u8]) -> Option<Self> {
        let (c, before) = split(mem)?;
        let samples = (before.len() / 2).min(SAMPLES);
        if samples < SAMPLES_MIN {
            return None;
        }
        c.samples = samples as u16;
        let mut s = Self::over(c, before)?;
        s.clear();
        Some(s)
    }

    /// The state that [`Stretch::new_in`] made in memory with the same end
    /// as `mem`'s, with what it holds.
    #[must_use]
    pub fn find(mem: &'m mut [u8]) -> Option<Self> {
        let (c, before) = split(mem)?;
        if !(SAMPLES_MIN..=SAMPLES).contains(&usize::from(c.samples)) {
            return None;
        }
        Self::over(c, before)
    }

    fn over(c: &'m mut Ctl, before: &'m mut [u8]) -> Option<Self> {
        let at = before.len().checked_sub(usize::from(c.samples) * 2)?;
        let buf = bytemuck::try_cast_slice_mut(before.get_mut(at..)?).ok()?;
        Some(Self { c, buf })
    }

    /// Whether this can stretch `rate` and `channels`.
    #[must_use]
    pub const fn takes(rate: u32, channels: usize) -> bool {
        rate >= 8_000 && rate <= RATE_MAX && (channels == 1 || channels == 2)
    }

    /// Set up for a stream; the same format as before keeps everything (a
    /// gapless track change). False (and idle) for a format it does not
    /// take.
    pub fn set_format(&mut self, rate: u32, channels: usize) -> bool {
        if !Self::takes(rate, channels) {
            self.c.ch = 0;
            self.reset();
            return false;
        }
        if self.c.rate != rate || usize::from(self.c.ch) != channels {
            self.c.rate = rate;
            self.c.ch = channels as u8;
            self.reset();
        }
        true
    }

    /// As new.
    pub fn clear(&mut self) {
        self.c.rate = 0;
        self.c.ch = 0;
        self.c.want = SPEED_ONE;
        self.c.speed = SPEED_ONE;
        self.reset();
    }

    /// The speed in percent of the source's ([`SPEED_MIN`] …
    /// [`SPEED_MAX`]), from the next hop on.
    pub fn set_speed(&mut self, percent: u16) {
        self.c.want = percent.clamp(SPEED_MIN, SPEED_MAX);
    }

    /// The speed asked for.
    #[must_use]
    #[allow(clippy::misnamed_getters)] // `speed` is the one of the piece now playing.
    pub fn speed(&self) -> u16 {
        self.c.want
    }

    /// Forget the source held (a seek, a new track that is not gapless).
    pub fn reset(&mut self) {
        self.c.frac = 0;
        self.c.skip = 0;
        self.c.len = 0;
        self.c.at = 0;
        self.c.piece = 0;
        self.c.from = 0;
        self.c.i = 0;
        self.c.fade = 0;
        self.c.state = IDLE;
        self.c.ending = 0;
        self.c.onsets = [NO_ONSET; ONSETS];
        self.c.env = 0;
        self.c.block = 0;
        self.c.blk_n = 0;
    }

    /// The channels set last (0: none).
    #[must_use]
    pub fn channels(&self) -> u8 {
        self.c.ch
    }

    /// At 1× and past the last cut: what is held is the source as it is, so
    /// [`Stretch::end`] now plays it out and the source goes on unstretched
    /// without a seam.
    #[must_use]
    pub fn is_plain(&self) -> bool {
        self.c.state == PLAY && self.c.want == SPEED_ONE && self.c.speed == SPEED_ONE && self.c.i >= self.c.fade
    }

    /// No source is held: nothing would come out.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.c.state == IDLE && self.c.len == 0
    }

    /// Hops joined with a cross-fade since the last call.
    pub fn take_cuts(&mut self) -> u32 {
        core::mem::take(&mut self.c.cuts)
    }

    fn plan(&self) -> Plan {
        Plan::within(self.buf.len(), self.c.rate, usize::from(self.c.ch.max(1)), self.c.speed)
    }

    /// Source frames taken and not played yet, on the exact time line (the
    /// nominal place, not the piece's). Negative while a gap is jumped over
    /// that has not been pushed.
    #[must_use]
    pub fn pending(&self) -> i32 {
        let (len, skip) = (i32::from(self.c.len), self.c.skip as i32);
        match self.c.state {
            PLAY => {
                let played = (u32::from(self.c.i) * u32::from(self.c.speed) + self.c.frac) / 100;
                len - skip - self.c.at - played as i32
            }
            DRAIN => len - self.c.piece,
            _ => len - skip - self.c.at,
        }
    }

    /// No more source follows: [`Stretch::pull`] plays what is held to its
    /// end. A later [`Stretch::push`] starts afresh once it is empty.
    pub fn end(&mut self) {
        self.c.ending = 1;
    }

    /// Take source samples (interleaved); returns how many were taken (whole
    /// frames). Fewer than given: pull first.
    pub fn push(&mut self, s: &[i16]) -> usize {
        let ch = usize::from(self.c.ch);
        if ch == 0 || self.c.ending != 0 {
            return 0;
        }
        let frames = s.len() / ch;
        let cap = self.cap();
        // Room first: it may open a gap to drop.
        if frames > cap - usize::from(self.c.len) {
            self.compact();
        }
        let drop = frames.min(self.c.skip as usize);
        self.c.skip -= drop as u32;
        let n = (frames - drop).min(cap - usize::from(self.c.len));
        if let Some(s) = s.get(drop * ch..(drop + n) * ch) {
            self.put(usize::from(self.c.len), s);
        }
        if let Some(s) = s.get(..(drop + n) * ch) {
            self.listen(s, ch, i32::from(self.c.len) - drop as i32);
        }
        self.c.len += n as u16;
        (drop + n) * ch
    }

    /// Note the onsets in source frames that go to `buf[at..]` (below
    /// `buf[len]`: to be dropped).
    fn listen(&mut self, s: &[i16], ch: usize, at: i32) {
        let block = (self.c.rate * ONSET_MS / 1000).max(1) as u16;
        let frames = s.len() / ch;
        let mut i = 0;
        while i < frames {
            let n = frames.min(i + usize::from(block - self.c.blk_n)) - i;
            // Every other sample is enough for a peak over 1 ms.
            let part = s.get(i * ch..(i + n) * ch).unwrap_or(&[]);
            let mut peak = u32::from(self.c.block);
            if ch == 2 {
                for f in part.as_chunks::<2>().0.iter().step_by(2) {
                    peak = peak.max((u32::from(f[0].unsigned_abs()) + u32::from(f[1].unsigned_abs())) / 2);
                }
            } else {
                for v in part.iter().step_by(2) {
                    peak = peak.max(u32::from(v.unsigned_abs()));
                }
            }
            i += n;
            self.c.blk_n += n as u16;
            if self.c.blk_n < block {
                self.c.block = peak as u16;
                break;
            }
            let start = at + i as i32 - i32::from(block);
            if peak > ONSET_FLOOR && peak > self.c.env * ONSET_RISE && start >= i32::from(self.c.len) {
                if let Some(o) = self.c.onsets.get_mut(usize::from(self.c.slot) % ONSETS) {
                    *o = start as i16;
                }
                self.c.slot = (self.c.slot + 1) % ONSETS as u8;
            }
            self.c.env = peak.max(self.c.env - self.c.env.div_ceil(16));
            self.c.block = 0;
            self.c.blk_n = 0;
        }
    }

    /// An onset in `buf[from..to]`: the first.
    fn onset(&self, from: i32, to: i32) -> Option<i32> {
        self.c.onsets.iter().map(|&o| i32::from(o)).filter(|o| (from..to).contains(o)).min()
    }

    /// Whether the cut due now waits for an onset it would skip (`from`
    /// before `at`) or repeat (`from` after the search range), and the
    /// time owed is not too much yet.
    fn guards(&self, p: &Plan) -> bool {
        let (hop, seek, o) = (p.hop as i32, p.seek as i32, p.overlap as i32);
        if self.c.ending != 0 {
            false
        } else if self.c.from < self.c.at {
            let to = (self.c.at + seek).min(self.c.from + p.look as i32 - o / 2);
            self.c.at - self.c.from <= 2 * hop && self.onset(self.c.from - o, to).is_some()
        } else {
            self.c.from - self.c.at <= 2 * seek && self.onset(self.c.from - seek - o, self.c.from).is_some()
        }
    }

    /// Make output (interleaved); returns the samples written. Fewer than
    /// `out` holds: it needs more source ([`Stretch::push`]), or it is at
    /// its end ([`Stretch::end`]).
    pub fn pull(&mut self, out: &mut [i16]) -> usize {
        let ch = usize::from(self.c.ch);
        if ch == 0 {
            return 0;
        }
        let want = out.len() / ch;
        let mut done = 0;
        while done < want {
            match self.c.state {
                IDLE | CHOOSE => {
                    if !self.choose() {
                        break;
                    }
                }
                _ => {
                    let n = self.play(&mut out[done * ch..want * ch]);
                    if n == 0 {
                        break;
                    }
                    done += n;
                }
            }
        }
        done * ch
    }

    /// The next piece. False: more source is needed.
    fn choose(&mut self) -> bool {
        self.c.speed = self.c.want.clamp(SPEED_MIN, SPEED_MAX);
        let p = self.plan();
        let len = self.ready();
        if self.c.state == IDLE {
            // The first piece: from the start, nothing to join it to.
            if len == 0 {
                self.c.ending = 0;
                return false;
            }
            self.c.piece = self.c.at;
            self.c.fade = 0;
            self.c.i = 0;
            self.c.state = PLAY;
            return true;
        }
        // The continuation of the piece before, which ended at `from`.
        self.c.i = 0;
        let seek = p.seek as i32;
        if self.c.from >= self.c.at && self.c.from <= self.c.at + seek {
            self.go_on();
            return true;
        }
        let from = self.c.from.max(0) as usize;
        let skipping = self.c.from < self.c.at;
        // What a cut would skip or repeat must have come to be judged.
        let judged = len >= from + if skipping { p.look } else { p.overlap };
        if self.c.skip == 0 && judged && self.guards(&p) {
            self.go_on();
            return true;
        }
        // A cut jumps at least an overlap (right next to the continuation
        // everything is alike, and nothing gained), back no further than
        // the buffer holds (what was owed for an onset may lie further).
        let o = p.overlap as i32;
        let (at, lo, hi) = if skipping {
            (self.c.at.max(0) as usize, self.c.at.max(self.c.from + o), self.c.at + seek)
        } else {
            (0, self.c.at.max(self.c.from - seek - o), (self.c.at + seek).max(self.c.from - seek).min(self.c.from - o))
        };
        if self.c.skip == 0 && len as i32 >= hi.max(self.c.from) + o {
            self.c.piece = self.search(from, lo.max(0) as usize, hi.max(0) as usize, &p) as i32;
        } else if self.c.ending == 0 {
            return false;
        } else if !skipping {
            // The end is near: the rest goes on from where the output is.
            self.c.piece = self.c.from;
            self.c.state = DRAIN;
            return true;
        } else {
            // The end is near and the gap may be gone already: over to the
            // nominal place, or to silence where the source has ended.
            self.c.skip = 0;
            let to = (at + p.overlap).min(p.cap).max(len);
            self.zero(len, to);
            self.c.len = to as u16;
            self.c.piece = at as i32;
        }
        self.c.fade = p.overlap as u16;
        self.c.cuts = self.c.cuts.wrapping_add(1);
        self.c.state = PLAY;
        true
    }

    /// The piece before goes on for another hop.
    fn go_on(&mut self) {
        self.c.piece = self.c.from;
        self.c.fade = 0;
        self.c.state = PLAY;
    }

    /// The place in `lo ..= hi` whose overlap looks most like the one at
    /// `from`.
    #[inline(never)]
    fn search(&self, from: usize, lo: usize, mut hi: usize, p: &Plan) -> usize {
        // Skipping, the offset shrinks hop by hop until the next cut, and
        // grows when repeating: among equals the one furthest from the next
        // cut (a period of a steady tone looks like every other).
        let down = from < lo;
        // Skipping stops before an onset in the range.
        if down && let Some(t) = self.onset((lo + p.overlap) as i32, hi as i32) {
            hi = t as usize - p.overlap;
        }
        let step = coarse(self.c.rate);
        let c = self.scan(from, (lo, hi), p.overlap, step, step, down);
        if step == 1 {
            return c;
        }
        // Around it frame by frame, every second frame compared.
        let near = (c.saturating_sub(step - 1).max(lo), (c + step - 1).min(hi));
        self.scan(from, near, p.overlap, 1, step / 2, down)
    }

    /// The best of every `by`-th place in `lo ..= hi` (from `hi` down when
    /// `down`), every `stride`-th frame of the overlap `o` compared.
    ///
    /// How alike two pieces `a` and `b` are is twice their correlation less
    /// the energy of `b`: the energy of `a` less that of their difference,
    /// so the most is `a`'s own energy, when they are equal. Against the
    /// normalised correlation it needs no division and tells pieces of the
    /// same shape but another level apart.
    fn scan(&self, from: usize, (lo, hi): (usize, usize), o: usize, by: usize, stride: usize, down: bool) -> usize {
        let ch = self.width();
        // Whole strides only.
        let n = o / stride;
        let piece = |at: usize| self.buf.get(at * ch..(at + n * stride) * ch).unwrap_or(&[]);
        let old = piece(from);
        let dot = |a: &[i16], b: &[i16]| match (ch, stride) {
            (1, 1) => dot::<1, 1>(a, b),
            (1, 2) => dot::<1, 2>(a, b),
            (1, _) => dot::<1, 4>(a, b),
            (_, 1) => dot::<2, 2>(a, b),
            (_, 2) => dot::<2, 4>(a, b),
            _ => dot::<2, 8>(a, b),
        };
        // A later hill must be this much more alike than an earlier one.
        let margin = dot(old, old) / MARGIN;
        let mut best = (if down { hi } else { lo }, i64::MIN);
        // The place before was the best: the same hill still rises (to its
        // top, without the margin: stopping short of it made every cut a
        // little early and a 100 Hz tone 11 cents sharp at 2×).
        let mut rising = true;
        // The energy of `b` moves along with the place when the frames
        // compared are the same ones.
        let mut e = 0i64;
        for k in 0..=(hi.saturating_sub(lo)) / by {
            let at = if down { hi - k * by } else { lo + k * by };
            let b = piece(at);
            if k == 0 || by != stride {
                e = dot(b, b);
            } else {
                // Frames compared: at, at + stride, … (n of them).
                let end = at + n * stride;
                let (new, gone) = if down { (at, end) } else { (end - stride, at - stride) };
                e += self.energy(new) - self.energy(gone);
            }
            let v = 2 * dot(old, b) - e;
            if v > if rising { best.1 } else { best.1 + margin } {
                best = (at, v);
                rising = true;
            } else {
                if k == 1 {
                    // Falling from the edge of the range: the edge is no
                    // hill's top, so it gets no preference.
                    best.1 -= margin;
                }
                rising = false;
            }
        }
        best.0
    }

    /// The energy of frame `i`.
    fn energy(&self, i: usize) -> i64 {
        let ch = self.width();
        let f = self.buf.get(i * ch..(i + 1) * ch).unwrap_or(&[]);
        f.iter().map(|&v| i64::from(i32::from(v) * i32::from(v))).sum()
    }

    /// Play on; returns the frames written (0: more source is needed, or
    /// the hop or the rest is over and nothing was left of it).
    fn play(&mut self, out: &mut [i16]) -> usize {
        let ch = usize::from(self.c.ch);
        let room = out.len() / ch;
        let len = self.ready();
        if self.c.state == DRAIN {
            let at = self.c.piece.max(0) as usize;
            let n = room.min(len.saturating_sub(at));
            self.get(at, &mut out[..n * ch]);
            self.c.piece += n as i32;
            if at + n >= len {
                self.reset();
            }
            return n;
        }
        let hop = self.plan().hop;
        let i = usize::from(self.c.i);
        let fade = usize::from(self.c.fade);
        let src = (self.c.piece + i as i32).max(0) as usize;
        let mut n = room.min(hop - i).min(len.saturating_sub(src));
        if n == 0 {
            if self.c.ending == 0 {
                return 0;
            }
            // The end is inside this hop.
            self.reset();
            return 0;
        }
        if i < fade {
            n = n.min(fade - i);
        }
        let out = &mut out[..n * ch];
        self.get(src, out);
        if i < fade {
            let a = (self.c.from + i as i32).max(0) as usize;
            let step = 32768 / fade as i32;
            let mut w = i as i32 * step + step / 2;
            for (k, o) in out.chunks_exact_mut(ch).enumerate() {
                let mut old = [0i16; 2];
                self.get(a + k, &mut old[..ch]);
                for (o, &a) in o.iter_mut().zip(&old) {
                    let (a, b) = (i32::from(a), i32::from(*o));
                    *o = ((a * (32768 - w) + b * w + 16384) >> 15) as i16;
                }
                w += step;
            }
        }
        self.c.i += n as u16;
        if usize::from(self.c.i) == hop {
            self.next_hop(hop);
        }
        n
    }

    /// The hop is played: the nominal place moves on.
    fn next_hop(&mut self, hop: usize) {
        self.c.from = self.c.piece + hop as i32;
        let adv = hop as u32 * u32::from(self.c.speed) + self.c.frac;
        self.c.frac = adv % 100;
        self.c.at += (adv / 100) as i32;
        self.c.i = 0;
        self.c.state = CHOOSE;
    }

    /// Drop the source nothing needs any more, moving the rest down.
    fn compact(&mut self) {
        let len = usize::from(self.c.len);
        match self.c.state {
            CHOOSE => {
                let p = self.plan();
                let o = p.overlap;
                let (from, at) = (self.c.from.max(0) as usize, self.c.at.max(0) as usize);
                // Whole pairs move.
                let m = self.pair() - 1;
                let front = from & !m..(from + o + m) & !m;
                let next = at & !m;
                if self.c.from >= self.c.at {
                    // As far back as `choose` looks.
                    self.shift(from.saturating_sub(p.seek + o).max(at).min(from).min(len));
                } else if front.end < next && len >= from + p.look && !self.guards(&p) {
                    // The continuation to the front, the search range right
                    // after it, the gap between them dropped (what of it
                    // has not come yet, as it comes).
                    let kept = front.len();
                    self.move_down(front.clone(), 0);
                    if len > next {
                        self.move_down(next..len, kept);
                        self.c.len = (kept + len - next) as u16;
                    } else {
                        self.c.skip += (next - len) as u32;
                        self.c.len = kept as u16;
                    }
                    for x in &mut self.c.onsets {
                        *x = if i32::from(*x) >= self.c.at { *x - (next - kept) as i16 } else { NO_ONSET };
                    }
                    self.c.from = (from - front.start) as i32;
                    self.c.at = (kept + at - next) as i32;
                } else {
                    self.shift(from.min(at).min(len));
                }
            }
            PLAY => {
                let i = i32::from(self.c.i);
                let mut keep = self.c.piece + i;
                if self.c.i < self.c.fade {
                    keep = keep.min(self.c.from + i);
                }
                // Where the next hop's search starts, if behind.
                let p = self.plan();
                let next = self.c.at + (p.hop as u32 * u32::from(self.c.speed) / 100) as i32;
                let next = next.max(self.c.piece + p.hop as i32 - (p.seek + p.overlap) as i32);
                self.shift((keep.min(next).max(0) as usize).min(len));
            }
            DRAIN => self.shift((self.c.piece.max(0) as usize).min(len)),
            _ => {}
        }
    }

    /// Stereo kept in less memory: the mids `(l + r) / 2` as they are, the
    /// sides `l - r` in 8 bits ([`pack_side`]), one for [`PAIR`] frames. The
    /// search compares mids. Equal channels (most speech) stay exact.
    #[must_use]
    pub fn packed(&self) -> bool {
        packs(self.buf.len(), self.c.rate, usize::from(self.c.ch))
    }

    /// Frames that must stay together: a buffer place's parity is its source
    /// frame's.
    fn pair(&self) -> usize {
        if self.packed() { PAIR } else { 1 }
    }

    /// `i16`s a frame takes at the front of the buffer.
    fn width(&self) -> usize {
        if self.packed() { 1 } else { usize::from(self.c.ch) }
    }

    fn cap(&self) -> usize {
        if self.packed() { cap_packed(self.buf.len()) } else { self.buf.len() / usize::from(self.c.ch.max(1)) }
    }

    /// Frames that will not change any more: not the first of a pair whose
    /// side is still to come.
    fn ready(&self) -> usize {
        let len = usize::from(self.c.len);
        if self.c.ending == 0 { len & !(self.pair() - 1) } else { len }
    }

    /// The mids and the sides of a packed buffer.
    fn halves(&mut self) -> (&mut [i16], &mut [u8]) {
        let (mid, side) = self.buf.split_at_mut(cap_packed(self.buf.len()));
        (mid, bytemuck::cast_slice_mut(side))
    }

    /// Source frames into the buffer.
    fn put(&mut self, at: usize, s: &[i16]) {
        if !self.packed() {
            let a = at * usize::from(self.c.ch);
            if let Some(d) = self.buf.get_mut(a..a + s.len()) {
                d.copy_from_slice(s);
            }
            return;
        }
        let (mid, side) = self.halves();
        for ((i, f), m) in (at..).zip(s.as_chunks::<2>().0).zip(mid.iter_mut().skip(at)) {
            let (l, r) = (i32::from(f[0]), i32::from(f[1]));
            *m = ((l + r) >> 1) as i16;
            if let Some(x) = side.get_mut(i / PAIR) {
                let k = (i % PAIR) as i32;
                // The mean of the pair, whatever the blocks it came in.
                let s = if k == 0 { l - r } else { (unpack_side(*x) * k + l - r) / (k + 1) };
                *x = pack_side(s);
            }
        }
    }

    /// Frames from the buffer.
    fn get(&self, at: usize, out: &mut [i16]) {
        if !self.packed() {
            let a = at * usize::from(self.c.ch);
            if let Some(s) = self.buf.get(a..a + out.len()) {
                out.copy_from_slice(s);
            }
            return;
        }
        let (mid, side) = self.buf.split_at(cap_packed(self.buf.len()));
        let side: &[u8] = bytemuck::cast_slice(side);
        for ((i, f), &m) in (at..).zip(out.as_chunks_mut::<2>().0).zip(mid.iter().skip(at)) {
            let s = side.get(i / PAIR).map_or(0, |&x| unpack_side(x));
            let l = i32::from(m) + ((s + 1) >> 1);
            let lim = |v: i32| v.clamp(-32768, 32767) as i16;
            *f = [lim(l), lim(l - s)];
        }
    }

    /// Silence in `from..to`.
    fn zero(&mut self, from: usize, to: usize) {
        let w = self.width();
        if let Some(b) = self.buf.get_mut(from * w..to * w) {
            b.fill(0);
        }
        if self.packed()
            && let Some(b) = self.halves().1.get_mut(from.div_ceil(PAIR)..to.div_ceil(PAIR))
        {
            b.fill(0);
        }
    }

    /// Frames `r` (whole pairs from its start) to `to`, which is one too.
    fn move_down(&mut self, r: core::ops::Range<usize>, to: usize) {
        let w = self.width();
        if r.end * w <= self.buf.len() && r.start <= r.end {
            self.buf.copy_within(r.start * w..r.end * w, to * w);
        }
        if self.packed() {
            let side = self.halves().1;
            let (a, b) = (r.start / PAIR, r.end.div_ceil(PAIR));
            if b <= side.len() && a <= b {
                side.copy_within(a..b, to / PAIR);
            }
        }
    }

    /// Move the buffer down by `n` frames.
    fn shift(&mut self, n: usize) {
        // Whole pairs.
        let n = n & !(self.pair() - 1);
        if n == 0 {
            return;
        }
        self.move_down(n..usize::from(self.c.len), 0);
        self.c.len -= n as u16;
        self.c.at -= n as i32;
        self.c.piece -= n as i32;
        self.c.from -= n as i32;
        for x in &mut self.c.onsets {
            *x = x.saturating_sub(n as i16);
        }
    }
}

/// The control words at the end of `mem` (at a multiple of 4) and what is
/// before them.
fn split(mem: &mut [u8]) -> Option<(&mut Ctl, &mut [u8])> {
    let end = mem.len();
    let end = end - (mem.as_ptr() as usize + end) % 4;
    let (before, c) = mem.get_mut(..end)?.split_at_mut_checked(end.checked_sub(CTL_BYTES)?)?;
    // Whole words of samples.
    let odd = before.len() % 4;
    Some((bytemuck::try_from_bytes_mut(c).ok()?, before.get_mut(odd..)?))
}

/// A side in 8 bits, logarithmic (a sign, 3 bits of exponent, 4 of mantissa;
/// the error is ≤ 1/32 of it or 8 of 65,536; 0 is 0).
fn pack_side(s: i32) -> u8 {
    let x = s.unsigned_abs().min(65_271) + 264;
    let e = x.ilog2() - 8;
    let v = (e << 4 | (x >> (e + 4) & 15)) as u8;
    if s < 0 { v | 0x80 } else { v }
}

fn unpack_side(v: u8) -> i32 {
    let e = u32::from(v >> 4 & 7);
    let x = ((16 + i32::from(v & 15)) << (e + 4)) + (8 << e) - 264;
    if v & 0x80 != 0 { -x } else { x }
}

/// The preference of the search, as a fraction of the overlap's energy.
const MARGIN: i64 = 64;

/// The sum of the products of `a` and `b`, over the first `CH` samples of
/// every `N`.
#[inline(never)]
fn dot<const CH: usize, const N: usize>(a: &[i16], b: &[i16]) -> i64 {
    let word = |x: &[i16; N]| -> i32 {
        let hi = if CH == 2 { x[CH - 1] } else { 0 };
        i32::from(x[0]) & 0xFFFF | i32::from(hi) << 16
    };
    let mut s = 0i64;
    for (x, y) in a.as_chunks::<N>().0.iter().zip(b.as_chunks::<N>().0) {
        let (x, y) = (word(x), word(y));
        s += i64::from(i32::from(x as i16) * i32::from(y as i16));
        if CH == 2 {
            s += i64::from((x >> 16) * (y >> 16));
        }
    }
    s
}
