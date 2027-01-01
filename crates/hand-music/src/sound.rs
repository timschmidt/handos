//! The decoded sound on its way to the converter: a ring of stereo frames,
//! and next to it what they are (songs, their beginnings and ends).
//!
//! One side fills the ring ([`Sound::put`]), the other empties it
//! ([`Speaker::fill`]), each in its own time and on whichever core. The frames
//! themselves are atomic words that are only loaded and stored, which PSRAM
//! can do; everything else sits behind one short lock.
//!
//! Volume, pause and fades are made as the sound leaves, not as it enters:
//! they act at once though more than a second lies ahead.
//!
//! Whoever changes what is to be decoded next bumps the *turn*
//! ([`Sound::order`]). A decoder that is still busy with the old turn cannot
//! add sound any more.

use core::cell::RefCell;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use embassy_sync::blocking_mutex::{Mutex, raw::RawMutex};
use embassy_sync::signal::Signal;

use crate::Complaint;
use crate::tempo::NORMAL;
use hand_dsp::stretch::{SPEED_MAX, SPEED_MIN};

/// Frames of a fade, 5 to 16 ms: enough that nothing clicks.
const FADE: u32 = 256;
/// So many frames must lie ready before a song begins, unless it is shorter;
/// at most a quarter of the ring.
const START: u64 = 4096;
/// Beginnings and ends that may lie in the ring at once.
const MARKS: usize = 8;
/// Full volume; it leaves the samples as they are.
const FULL: u32 = 1 << 16;

/// What the decoder is to do. There is one at a time, and a new one replaces
/// it: the decoder only ever has to do the last.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Order {
    /// Decode the stream that is in the stream ring now, from this frame.
    Open(u64),
    /// Go on elsewhere in it.
    Seek(u64),
    /// Go on with the stream that follows it.
    Next,
    Stop,
}

/// Where a song's sound begins, or goes on after a jump.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Start {
    pub song: u32,
    /// The song's frame there, in the song's own rate.
    pub frame: u64,
    pub rate: u32,
    /// The converter's rate.
    pub out: u32,
    /// The song's length, if known.
    pub frames: Option<u64>,
    /// How fast it goes, in percent of the song's own speed.
    pub speed: u16,
    /// How fast it was to go.
    pub wanted: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum What {
    Start(Start),
    /// The song is over, or cannot be played any further.
    End(u32, Option<Complaint>),
}

#[derive(Clone, Copy, Debug)]
struct Mark {
    at: u64,
    what: What,
}

/// What the ring says to one who would add to it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Put {
    Took(usize),
    Full,
    /// There is another order by now.
    Late,
}

struct State {
    /// Frames ever added and played: places in the ring, modulo its size.
    head: u64,
    tail: u64,
    turn: u32,
    order: Option<Order>,
    /// The rate at `tail`, and from where on it is another.
    rate: u32,
    change: Option<(u64, u32)>,
    marks: [Option<Mark>; MARKS],
    now: Option<Start>,
    now_at: u64,
    /// The song that a decoder is at work on: only this one can seek.
    decoding: Option<u32>,
    /// Sound that was cut off while it could be heard: it is faded out from
    /// here, at most to there. Its frames stay until the ring has gone round.
    cut: Option<(u64, u64)>,
    /// Nothing follows for now: play to the last frame.
    whole: bool,
    /// Not enough sound yet to begin.
    filling: bool,
    /// Begin with a fade, for the sound begins in the middle of something.
    soft: bool,
    play: bool,
    gain: u32,
    /// Percent, for what is decoded from now on.
    speed: u16,
    /// The decoder waits for room.
    waits: bool,
    starved: u32,
}

pub(crate) struct Sound<'d, M: RawMutex> {
    ring: &'d [AtomicU32],
    state: Mutex<M, RefCell<State>>,
    /// For the decoder: an order, more bytes, or room.
    pub(crate) wake: Signal<M, ()>,
    /// For the converter: there is something to play.
    ready: Signal<M, ()>,
}

fn pack([l, r]: [i16; 2]) -> u32 {
    u32::from(l as u16) << 16 | u32::from(r as u16)
}

fn gain(volume: u8) -> u32 {
    (hand_dsp::gain::volume(volume) * FULL as f32 + 0.5) as u32
}

impl<'d, M: RawMutex> Sound<'d, M> {
    /// Only a power of two of `ring` is used.
    pub(crate) fn new(ring: &'d [AtomicU32]) -> Self {
        let len = if ring.is_empty() { 0 } else { 1 << ring.len().ilog2() };
        Self {
            ring: &ring[..len],
            state: Mutex::new(RefCell::new(State {
                head: 0,
                tail: 0,
                turn: 0,
                order: None,
                rate: 44_100,
                change: None,
                marks: [None; MARKS],
                now: None,
                now_at: 0,
                decoding: None,
                cut: None,
                whole: true,
                filling: true,
                soft: false,
                play: false,
                gain: gain(60),
                speed: NORMAL,
                waits: false,
                starved: 0,
            })),
            wake: Signal::new(),
            ready: Signal::new(),
        }
    }

    fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        self.state.lock(|s| f(&mut s.borrow_mut()))
    }

    fn word(&self, at: u64) -> Option<&AtomicU32> {
        self.ring.get(at as usize & self.ring.len().wrapping_sub(1))
    }

    fn start(&self) -> u64 {
        START.min(self.ring.len() as u64 / 4)
    }

    // ------------------------------------------------------ for everybody

    pub(crate) fn set_volume(&self, volume: u8) {
        self.with(|s| s.gain = gain(volume));
    }

    /// Lets the sound out, or holds it.
    pub(crate) fn set_play(&self, play: bool) {
        self.with(|s| s.play = play);
        self.call();
    }

    /// How fast the songs are to go, in percent.
    pub(crate) fn speed(&self) -> u16 {
        self.with(|s| s.speed)
    }

    /// For what is decoded from now on; the [`Reader`](crate::Reader) has what
    /// lies ready decoded again.
    pub(crate) fn set_speed(&self, percent: u16) {
        self.with(|s| s.speed = percent.clamp(SPEED_MIN, SPEED_MAX));
    }

    /// Enough lies ready, and may sound.
    fn has_sound(&self) -> bool {
        let start = self.start();
        self.with(|s| s.play && (s.head - s.tail >= start || (s.whole && s.head > s.tail)))
    }

    fn call(&self) {
        if self.has_sound() {
            self.ready.signal(());
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.with(|s| s.play)
    }

    /// How often sound ran out in the middle of a song.
    pub(crate) fn starved(&self) -> u32 {
        self.with(|s| s.starved)
    }

    /// Frames that lie ready.
    pub(crate) fn ready(&self) -> usize {
        self.with(|s| (s.head - s.tail) as usize)
    }

    /// The song that can be heard, and its frame. Nothing between an order and
    /// the first sound that follows from it.
    pub(crate) fn heard(&self) -> Option<(Start, u64)> {
        self.with(|s| {
            let later = s.marks.iter().flatten().filter(|m| m.at <= s.tail);
            let mut later = later.filter_map(|m| if let What::Start(w) = m.what { Some((w, m.at)) } else { None });
            let (start, at) = later.next_back().or(s.now.map(|n| (n, s.now_at)))?;
            let passed = (s.tail - at) * u64::from(start.rate) * u64::from(start.speed);
            let passed = passed / (u64::from(start.out.max(1)) * u64::from(NORMAL));
            Some((start, start.frame + passed))
        })
    }

    // ------------------------------------------- for the side of the card

    /// Has `order` done, and drops all sound that has not been heard. `soft`:
    /// the new sound begins in the middle of a song.
    pub(crate) fn order(&self, order: Order, soft: bool) {
        self.with(|s| s.order(order, soft));
        self.wake.signal(());
    }

    /// Goes on at `frame` of `song`. False if no decoder is at work on it.
    pub(crate) fn seek(&self, song: u32, frame: u64) -> bool {
        let done = self.with(|s| {
            let can = s.decoding == Some(song);
            if can {
                s.order(Order::Seek(frame), true);
            }
            can
        });
        self.wake.signal(());
        done
    }

    /// Drops what was decoded behind the end of `song`, and has the decoder
    /// wait for another song to follow. False if that end is not in the ring,
    /// or was passed.
    pub(crate) fn drop_after(&self, song: u32) -> bool {
        let done = self.with(|s| {
            let end = |m: &Option<Mark>| m.is_some_and(|m| matches!(m.what, What::End(e, _) if e == song));
            let Some(i) = s.marks.iter().position(end) else { return false };
            let at = s.marks[i].map_or(0, |m| m.at);
            if at < s.tail {
                return false;
            }
            s.marks[i + 1..].fill(None);
            s.change = s.change.filter(|c| c.0 < at);
            (s.head, s.whole, s.order, s.decoding) = (at, true, Some(Order::Next), None);
            s.turn = s.turn.wrapping_add(1);
            true
        });
        self.wake.signal(());
        done
    }

    /// The next beginning or end that the sound has reached.
    pub(crate) fn reached(&self) -> Option<What> {
        self.with(|s| {
            let m = s.marks[0].filter(|m| m.at <= s.tail)?;
            s.marks[0] = None;
            s.marks.rotate_left(1);
            if let What::Start(start) = m.what {
                (s.now, s.now_at) = (Some(start), m.at);
            }
            Some(m.what)
        })
    }

    // ---------------------------------------------------- for the decoder

    /// The order, once; and the turn that goes with it.
    pub(crate) fn take_order(&self) -> Option<(Order, u32)> {
        self.with(|s| s.order.take().map(|o| (o, s.turn)))
    }

    /// The order, if it is only a jump within the present song.
    pub(crate) fn take_seek(&self) -> Option<(Order, u32)> {
        self.with(|s| s.order.take_if(|o| matches!(o, Order::Seek(_))).map(|o| (o, s.turn)))
    }

    pub(crate) fn is_late(&self, turn: u32) -> bool {
        self.with(|s| s.turn != turn)
    }

    /// Notes what begins or ends behind the sound so far.
    pub(crate) fn mark(&self, turn: u32, what: What) -> Put {
        let put = self.with(|s| {
            if s.turn != turn {
                return Put::Late;
            }
            let Some(free) = s.marks.iter().position(Option::is_none) else {
                s.waits = true;
                return Put::Full;
            };
            match what {
                What::Start(start) => {
                    let last = s.change.map_or(s.rate, |c| c.1);
                    if start.out != last {
                        if s.head == s.tail {
                            (s.rate, s.change) = (start.out, None);
                        } else if s.change.is_some() {
                            s.waits = true;
                            return Put::Full;
                        } else {
                            s.change = Some((s.head, start.out));
                        }
                    }
                    (s.decoding, s.whole) = (Some(start.song), false);
                }
                What::End(..) => (s.decoding, s.whole) = (None, true),
            }
            s.marks[free] = Some(Mark { at: s.head, what });
            Put::Took(0)
        });
        // The end of a short song makes it ready.
        self.call();
        put
    }

    /// Adds as many of `frames` as there is room for. After [`Put::Full`] the
    /// decoder is woken when an eighth of the ring is free again.
    pub(crate) fn put(&self, turn: u32, frames: &[[i16; 2]]) -> Put {
        let size = self.ring.len() as u64;
        let state = self.with(|s| {
            let room = size - (s.head - s.tail);
            s.waits |= room == 0;
            (s.turn == turn).then_some((s.head, room))
        });
        let Some((head, room)) = state else { return Put::Late };
        if room == 0 {
            return Put::Full;
        }
        let n = frames.len().min(room as usize);
        for (i, f) in frames[..n].iter().enumerate() {
            if let Some(w) = self.word(head + i as u64) {
                w.store(pack(*f), Relaxed);
            }
        }
        // The lock orders these stores before the new head.
        let put = self.with(|s| {
            if s.turn != turn {
                return Put::Late;
            }
            s.head += n as u64;
            Put::Took(n)
        });
        self.call();
        put
    }
}

impl State {
    fn order(&mut self, order: Order, soft: bool) {
        if self.play && !self.filling && self.head > self.tail {
            self.cut = Some((self.tail, self.head));
        }
        if let Some((_, rate)) = self.change.take() {
            self.rate = rate;
        }
        self.tail = self.head;
        self.marks = [None; MARKS];
        (self.now, self.decoding, self.order) = (None, None, Some(order));
        (self.whole, self.filling, self.soft, self.waits) = (order == Order::Stop, true, soft, false);
        self.turn = self.turn.wrapping_add(1);
    }
}

/// What the owner of the converter is to do, see [`Speaker::fill`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Out {
    /// Sound went out.
    Sound,
    /// Only zeros: nothing plays, or not yet. If it stays so for a while the
    /// converter may be stopped; keep asking [`Speaker::fill`] or
    /// [`Speaker::has_sound`] when to start it.
    Silence,
    /// Zeros, for what follows needs this sample rate: play out what was
    /// handed over, change the clocks, go on.
    Rate(u32),
}

/// The end of the way: it belongs to whoever feeds the converter.
pub struct Speaker<'d, M: RawMutex> {
    sound: &'d Sound<'d, M>,
    /// The present gain, on its way to the wanted one.
    gain: u32,
    /// Sound cut off that still fades out, and its end.
    cut: Option<(u64, u64)>,
}

struct Piece {
    at: u64,
    n: usize,
    to: u32,
    turn: u32,
}

impl<'d, M: RawMutex> Speaker<'d, M> {
    pub(crate) fn new(sound: &'d Sound<'d, M>) -> Self {
        Self { sound, gain: 0, cut: None }
    }

    /// The rate that the next sound wants.
    #[must_use]
    pub fn rate(&self) -> u32 {
        self.sound.with(|s| s.rate)
    }

    /// There is something to play: time to start the converter.
    #[must_use]
    pub fn has_sound(&self) -> bool {
        self.sound.has_sound()
    }

    /// Ready when it is worth asking [`Speaker::has_sound`] again.
    pub async fn ready(&self) {
        self.sound.ready.wait().await;
    }

    /// Fills `out` with left and right in turn, 32 bits each with the sample at
    /// the top. `rate` is what the converter runs at. It never waits; what
    /// is missing becomes silence, with fades around it.
    ///
    /// The locks inside are held for well under a microsecond each, so this may
    /// be called from an interrupt.
    pub fn fill(&mut self, out: &mut [i32], rate: u32) -> Out {
        let mut heard = Out::Silence;
        let mut rest = &mut out[..];
        while rest.len() >= 2 {
            let want = rest.len() / 2;
            let n = match self.piece(want, rate) {
                Ok(p) => {
                    let n = self.copy(&p, rest);
                    heard = Out::Sound;
                    n
                }
                Err(o) => {
                    rest.fill(0);
                    return if heard == Out::Sound { heard } else { o };
                }
            };
            rest = &mut rest[2 * n..];
        }
        rest.fill(0);
        heard
    }

    /// What to play next, or why nothing.
    fn piece(&mut self, want: usize, rate: u32) -> Result<Piece, Out> {
        let sound = self.sound;
        let start = sound.start();
        let (piece, wake) = sound.with(|s| {
            if let Some(at) = s.cut.take()
                && self.gain > 0
            {
                self.cut = Some(at);
            }
            if let Some((at, end)) = self.cut {
                let n = want.min(self.gain.div_ceil(FULL / FADE) as usize).min((end - at) as usize);
                return (Ok(Piece { at, n, to: 0, turn: s.turn.wrapping_sub(1) }), false);
            }
            let mut wake = false;
            if let Some((at, new)) = s.change
                && at == s.tail
            {
                (s.rate, s.change, s.filling, s.soft, wake) = (new, None, true, false, s.waits);
            }
            let ahead = s.change.map_or(s.head, |c| c.0) - s.tail;
            let whole = s.whole || s.change.is_some();
            if ahead == 0 {
                if !s.filling && !whole {
                    (s.starved, s.soft) = (s.starved.wrapping_add(1), true);
                }
                s.filling = true;
                self.gain = 0;
            } else if ahead >= start || whole {
                s.filling = false;
            }
            if s.filling || (!s.play && self.gain == 0) {
                return (Err(Out::Silence), wake);
            }
            if s.rate != rate {
                self.gain = 0;
                return (Err(Out::Rate(s.rate)), wake);
            }
            let to = if s.play { s.gain } else { 0 };
            if self.gain == 0 && !s.soft {
                self.gain = to;
            }
            // From the first sound on, whoever pauses gets fades.
            s.soft = true;
            let mut n = (want as u64).min(ahead);
            let mut to = to;
            if !whole {
                // About to run out: fade over the last of it.
                match ahead.checked_sub(u64::from(FADE)) {
                    Some(calm) if calm > 0 => n = n.min(calm),
                    _ => to = 0,
                }
            }
            if to == 0 {
                n = n.min(u64::from(self.gain.div_ceil(FULL / FADE)).max(1));
                if self.gain == 0 {
                    // Muted: time passes all the same.
                    n = (want as u64).min(ahead);
                }
            }
            (Ok(Piece { at: s.tail, n: n as usize, to, turn: s.turn }), wake)
        });
        if wake {
            sound.wake.signal(());
        }
        piece
    }

    fn copy(&mut self, p: &Piece, out: &mut [i32]) -> usize {
        const STEP: u32 = FULL / FADE;
        let sound = self.sound;
        for (i, [left, right]) in out.as_chunks_mut().0.iter_mut().take(p.n).enumerate() {
            let w = sound.word(p.at + i as u64).map_or(0, |w| w.load(Relaxed));
            if self.gain != p.to {
                self.gain = if self.gain < p.to {
                    (self.gain + STEP).min(p.to)
                } else {
                    self.gain.saturating_sub(STEP).max(p.to)
                };
            }
            *left = i32::from((w >> 16) as i16).wrapping_mul(self.gain as i32);
            *right = i32::from(w as i16).wrapping_mul(self.gain as i32);
        }
        if let Some((_, end)) = self.cut {
            let at = p.at + p.n as u64;
            self.cut = (self.gain > 0 && at < end).then_some((at, end));
            if self.cut.is_none() {
                self.gain = 0;
            }
            return p.n;
        }
        let size = sound.ring.len() as u64;
        let wake = sound.with(|s| {
            // An order that came meanwhile has moved the tail itself.
            if s.turn == p.turn || s.tail == p.at {
                s.tail = (p.at + p.n as u64).min(s.head);
            }
            let wake = s.waits && size - (s.head - s.tail) >= size / 8;
            s.waits &= !wake;
            wake
        });
        if wake {
            sound.wake.signal(());
        }
        p.n
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    use std::vec::Vec;

    fn ring(n: usize) -> Vec<AtomicU32> {
        (0..n).map(|_| AtomicU32::new(0)).collect()
    }

    fn start(song: u32, out: u32) -> What {
        What::Start(Start { song, frame: 0, rate: out, out, frames: None, speed: 100, wanted: 100 })
    }

    fn frames(from: i16, n: usize) -> Vec<[i16; 2]> {
        (0..n).map(|i| [from + i as i16, -(from + i as i16)]).collect()
    }

    fn left(out: &[i32]) -> Vec<i32> {
        out.chunks(2).map(|f| f[0] >> 16).collect()
    }

    /// At full volume the samples pass bit by bit, also over the boundary of
    /// two songs, and are only called heard when they are.
    #[test]
    fn sound_passes_unchanged() {
        let mem = ring(8192);
        let sound = Sound::<NoopRawMutex>::new(&mem);
        let mut speaker = Speaker::new(&sound);
        sound.set_volume(100);
        sound.set_play(true);
        sound.order(Order::Open(0), false);
        let (_, turn) = sound.take_order().unwrap();
        assert_eq!(sound.mark(turn, start(1, 44_100)), Put::Took(0));
        let mut out = [1; 512];
        assert_eq!(sound.put(turn, &frames(0, 2000)), Put::Took(2000));
        assert_eq!(speaker.fill(&mut out, 44_100), Out::Silence, "not enough yet");
        assert!(out == [0; 512] && !speaker.has_sound());
        sound.put(turn, &frames(2000, 1000));
        sound.mark(turn, What::End(1, None));
        sound.mark(turn, start(2, 44_100));
        assert_eq!(sound.put(turn, &frames(3000, 3000)), Put::Took(3000));
        assert_eq!(speaker.fill(&mut out, 48_000), Out::Rate(44_100));
        assert_eq!(sound.reached(), Some(start(1, 44_100)));
        assert_eq!(sound.reached(), None);
        let mut got = Vec::new();
        for _ in 0..11 {
            assert_eq!(speaker.fill(&mut out, 44_100), Out::Sound);
            got.extend(left(&out));
            assert!(out.chunks(2).all(|f| f[0] == -f[1]));
        }
        assert!(got.iter().enumerate().all(|(i, x)| *x == i as i32));
        assert_eq!(sound.heard().map(|(s, f)| (s.song, f)), Some((1, 2816)));
        assert_eq!(sound.reached(), None);
        speaker.fill(&mut out, 44_100);
        assert_eq!(sound.heard().map(|(s, f)| (s.song, f)), Some((2, 72)));
        assert_eq!((sound.reached(), sound.reached()), (Some(What::End(1, None)), Some(start(2, 44_100))));
    }

    /// The converter is off meanwhile, and nobody asks again and again.
    #[test]
    fn the_converter_is_called_when_there_is_sound() {
        let mem = ring(8192);
        let sound = Sound::<NoopRawMutex>::new(&mem);
        let speaker = Speaker::new(&sound);
        let called = || sound.ready.try_take().is_some() && speaker.has_sound();
        sound.set_play(true);
        sound.order(Order::Open(0), false);
        let (_, turn) = sound.take_order().unwrap();
        sound.mark(turn, start(1, 44_100));
        sound.put(turn, &frames(0, 100));
        assert!(!called(), "not enough yet");
        sound.put(turn, &frames(100, 4000));
        assert!(called());
        sound.set_play(false);
        assert!(!called(), "a pause needs no converter");
        sound.set_play(true);
        assert!(called());
    }

    fn steepest(x: &[i32]) -> i32 {
        x.windows(2).map(|w| (w[1] - w[0]).abs()).max().unwrap()
    }

    /// Pause, resume, jumps and running dry: nothing jumps, and nothing is lost
    /// by a pause.
    #[test]
    fn nothing_clicks() {
        let mem = ring(16_384);
        let sound = Sound::<NoopRawMutex>::new(&mem);
        let mut speaker = Speaker::new(&sound);
        sound.set_volume(100);
        sound.set_play(true);
        sound.order(Order::Open(500), true);
        let turn = sound.take_order().unwrap().1;
        sound.mark(turn, start(1, 48_000));
        let loud = std::vec![[30_000i16, -30_000]; 6000];
        sound.put(turn, &loud);
        let mut all = Vec::new();
        let mut play = |speaker: &mut Speaker<'_, _>, times: usize| {
            let mut last = Out::Silence;
            for _ in 0..times {
                let mut out = [0; 200];
                last = speaker.fill(&mut out, 48_000);
                all.extend(left(&out));
            }
            (last, all.last().copied().unwrap())
        };
        assert_eq!(play(&mut speaker, 6), (Out::Sound, 30_000));
        sound.set_play(false);
        assert_eq!(play(&mut speaker, 6), (Out::Silence, 0));
        let held = sound.ready();
        play(&mut speaker, 6);
        assert_eq!(sound.ready(), held);
        sound.set_play(true);
        assert_eq!(play(&mut speaker, 6), (Out::Sound, 30_000));
        // A jump: the old sound fades though it is gone already.
        sound.order(Order::Seek(9), true);
        assert_eq!((sound.ready(), sound.heard()), (0, None));
        assert_eq!(sound.put(turn, &loud), Put::Late);
        let turn = sound.take_order().unwrap().1;
        sound.mark(turn, start(1, 48_000));
        sound.put(turn, &loud);
        assert_eq!(play(&mut speaker, 10), (Out::Sound, 30_000));
        // It runs dry, and then goes on.
        assert_eq!((play(&mut speaker, 80), sound.starved()), ((Out::Silence, 0), 1));
        sound.put(turn, &loud);
        assert_eq!(play(&mut speaker, 10), (Out::Sound, 30_000));
        sound.set_volume(0);
        play(&mut speaker, 10);
        assert!(steepest(&all) <= 30_000 / 256 + 2, "{}", steepest(&all));
    }

    #[test]
    fn another_rate_waits_for_the_clocks() {
        let mem = ring(4096);
        let sound = Sound::<NoopRawMutex>::new(&mem);
        let mut speaker = Speaker::new(&sound);
        sound.set_volume(100);
        sound.set_play(true);
        sound.order(Order::Open(0), false);
        let turn = sound.take_order().unwrap().1;
        sound.mark(turn, start(1, 44_100));
        sound.put(turn, &frames(1, 300));
        sound.mark(turn, What::End(1, None));
        sound.mark(turn, start(2, 48_000));
        sound.put(turn, &frames(301, 300));
        sound.mark(turn, What::End(2, None));
        assert_eq!(sound.mark(turn, start(3, 16_000)), Put::Full);
        let mut out = [0; 1000];
        assert_eq!(speaker.fill(&mut out, 44_100), Out::Sound);
        assert!(left(&out) == [(1..=300).collect(), std::vec![0; 200]].concat());
        assert_eq!(speaker.fill(&mut out, 44_100), Out::Rate(48_000));
        assert_eq!(speaker.fill(&mut out, 48_000), Out::Sound);
        assert_eq!(left(&out)[..300], (301..=600).collect::<Vec<_>>());
        assert_eq!(sound.mark(turn, start(3, 16_000)), Put::Took(0));
    }

    /// The next song changed though it was decoded already.
    #[test]
    fn what_follows_can_be_dropped() {
        let mem = ring(4096);
        let sound = Sound::<NoopRawMutex>::new(&mem);
        sound.order(Order::Open(0), false);
        let turn = sound.take_order().unwrap().1;
        sound.mark(turn, start(1, 44_100));
        sound.put(turn, &frames(1, 300));
        assert!(!sound.drop_after(1), "its end is not known yet");
        sound.mark(turn, What::End(1, None));
        sound.mark(turn, start(2, 48_000));
        sound.put(turn, &frames(1, 500));
        assert!(sound.drop_after(1));
        assert_eq!((sound.ready(), sound.is_late(turn)), (300, true));
        let (order, turn) = sound.take_order().unwrap();
        assert_eq!(order, Order::Next);
        assert_eq!(sound.mark(turn, start(3, 44_100)), Put::Took(0));
        assert!(!sound.seek(2, 0) && sound.seek(3, 7));
    }

    #[test]
    fn volume_steps() {
        assert_eq!((gain(0), gain(100), gain(255)), (0, FULL, FULL));
        assert!((1..100).all(|v| gain(v) < gain(v + 1)) && gain(1) > 150);
    }
}
