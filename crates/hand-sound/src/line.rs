//! What passes between the threads.
//!
//! The interface asks: for an alarm, a short tone, a text, an app's file. The
//! newest request of each kind replaces the one before. The thread of
//! [`Voice`](crate::Voice) turns texts and files into samples, half a second
//! ahead of the converter. Large things lie in atomic bytes that are only
//! loaded and stored, which PSRAM can do; the rest is behind one short lock.

use crate::tone::Tone;
use core::cell::RefCell;
use core::sync::atomic::{AtomicU8, AtomicU16, Ordering::Relaxed};
use embassy_sync::blocking_mutex::{Mutex, raw::RawMutex};
use embassy_sync::signal::Signal;
use hand_speech::{Speed, lexicon::Lexicon, mix};

/// The longest file that an app can have.
pub const LONGEST: usize = 34 << 10;
/// The longest text that is spoken at once; the rest is left out.
pub const TEXT: usize = 1536;
/// Samples between the two threads: half a second of speech.
pub(crate) const RING: usize = 8192;
/// Bytes that are moved or wiped under one lock.
const PIECE: usize = 128;

/// What is to be spoken or played.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum What {
    /// Be quiet, and forget what was said.
    Nothing,
    Text(Speed),
    File,
}

/// How something sounds that has no file.
type Loud = (Tone, f32);

#[derive(Clone, Copy)]
pub(crate) struct Wish {
    pub turn: u32,
    /// One after the other.
    pub tones: [Option<Loud>; 2],
}

impl Wish {
    const NONE: Self = Self { turn: 0, tones: [None; 2] };

    fn next(&mut self, tones: [Option<Loud>; 2]) {
        *self = Self { turn: self.turn.wrapping_add(1), tones };
    }
}

struct State {
    alarm: Wish,
    short: Wish,
    /// Odd while the bytes change.
    turn: u32,
    /// This turn cannot be heard: the converter does not start.
    refused: u32,
    what: What,
    len: usize,
    /// For what is asked for, and for what sounds.
    asked: f32,
    gain: f32,
    /// Samples ever added and taken: places in the ring, modulo its size.
    head: u32,
    tail: u32,
    /// What lies before this place was stopped.
    cut: Option<u32>,
    /// More samples follow.
    speaks: bool,
    gaps: u32,
    lexicon: Option<Lexicon<'static>>,
    /// The voice reads in it.
    lent: bool,
}

/// See the [module's](self) description. One thread asks, one speaks and one
/// takes.
pub struct Line<M: RawMutex> {
    state: Mutex<M, RefCell<State>>,
    bytes: [AtomicU8; LONGEST],
    ring: [AtomicU16; RING],
    /// For the converter: something is to sound.
    pub wake: Signal<M, ()>,
    /// For [`Voice`](crate::Voice).
    pub(crate) job: Signal<M, ()>,
}

impl<M: RawMutex> Default for Line<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: RawMutex> Line<M> {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(RefCell::new(State {
                alarm: Wish::NONE,
                short: Wish::NONE,
                turn: 0,
                refused: 0,
                what: What::Nothing,
                len: 0,
                asked: 0.,
                gain: 0.,
                head: 0,
                tail: 0,
                cut: None,
                speaks: false,
                gaps: 0,
                lexicon: None,
                lent: false,
            })),
            bytes: [const { AtomicU8::new(0) }; LONGEST],
            ring: [const { AtomicU16::new(0) }; RING],
            wake: Signal::new(),
            job: Signal::new(),
        }
    }

    fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        self.state.lock(|s| f(&mut s.borrow_mut()))
    }

    // ------------------------------------------------------ whoever asks

    /// Lets an alarm sound until something else is asked for, but no longer
    /// than [`ALARM_MS`](crate::tone::ALARM_MS). `None` ends it.
    pub fn alarm(&self, tone: Option<(Tone, f32)>) {
        self.with(|s| s.alarm.next([tone, None]));
        self.wake.signal(());
    }

    /// Plays a tone once, in place of the last one.
    pub fn play(&self, tone: Tone, gain: f32) {
        self.play_two([Some((tone, gain)), None]);
    }

    /// The same for two, with a pause between them.
    pub fn play_two(&self, tones: [Option<(Tone, f32)>; 2]) {
        self.with(|s| s.short.next(tones));
        self.wake.signal(());
    }

    /// Ends such a tone.
    pub fn quiet(&self) {
        self.play_two([None; 2]);
    }

    /// Speaks this, in place of what is spoken now. `percent`: how fast, as in
    /// the settings.
    pub fn say(&self, text: &str, percent: i32, gain: f32) {
        self.ask(What::Text(speed(percent)), &text.as_bytes()[..text.floor_char_boundary(TEXT)], gain);
    }

    /// Plays an app's WAV file, in place of what is spoken now. False if it is
    /// too long.
    pub fn file(&self, wav: &[u8], gain: f32) -> bool {
        let fits = wav.len() <= LONGEST;
        if fits {
            self.ask(What::File, wav, gain);
        }
        fits
    }

    /// Ends what is spoken, and nothing of it stays in memory.
    pub fn hush(&self) {
        if self.with(|s| s.what != What::Nothing || s.speaks) {
            self.ask(What::Nothing, &[], 0.);
        }
    }

    /// The words that the rules get wrong, for the texts from now on. `None`
    /// takes them away, also in the middle of a text: nobody reads them any
    /// more once [`Line::has_lexicon_out`] says so.
    pub fn set_lexicon(&self, lexicon: Option<Lexicon<'static>>) {
        self.with(|s| s.lexicon = lexicon);
    }

    /// The voice still reads in a lexicon.
    pub fn has_lexicon_out(&self) -> bool {
        self.with(|s| s.lent)
    }

    fn ask(&self, what: What, bytes: &[u8], gain: f32) {
        let before = self.with(|s| {
            s.turn = s.turn.wrapping_add(1) | 1;
            core::mem::take(&mut s.len)
        });
        self.bytes.iter().zip(bytes).for_each(|(to, b)| to.store(*b, Relaxed));
        // Of a longer text before nothing is left behind.
        if before > bytes.len() {
            self.bytes[bytes.len()..before].iter().for_each(|b| b.store(0, Relaxed));
        }
        self.with(|s| {
            s.turn = s.turn.wrapping_add(1);
            (s.what, s.len, s.asked) = (what, bytes.len(), gain);
        });
        self.job.signal(());
    }

    // ------------------------------------------------------ the voice

    /// An empty one if there is none. To be given back.
    pub(crate) fn borrow_lexicon(&self) -> Lexicon<'static> {
        self.with(|s| {
            s.lent = s.lexicon.is_some();
            s.lexicon.unwrap_or(Lexicon::empty())
        })
    }

    pub(crate) fn wants_lexicon_back(&self) -> bool {
        self.with(|s| s.lent && s.lexicon.is_none())
    }

    pub(crate) fn return_lexicon(&self) {
        self.with(|s| s.lent = false);
    }

    /// What is asked for now, unless it is still this turn. The bytes are
    /// copied into `to` and wiped here.
    pub(crate) fn take_job(&self, last: u32, to: &mut [u8; LONGEST]) -> Option<(u32, What, usize)> {
        let (turn, what, len) = self.with(|s| (s.turn, s.what, s.len));
        if turn == last || turn % 2 == 1 {
            return None;
        }
        for (to, from) in to[..len].chunks_mut(PIECE).zip(self.bytes.chunks(PIECE)) {
            let same = self.with(|s| {
                if s.turn == turn {
                    for (to, b) in to.iter_mut().zip(from) {
                        *to = b.load(Relaxed);
                        b.store(0, Relaxed);
                    }
                }
                s.turn == turn
            });
            if !same {
                return None;
            }
        }
        Some((turn, what, len))
    }

    pub(crate) fn turn(&self) -> u32 {
        self.with(|s| s.turn)
    }

    /// Whether the voice should go on with this.
    pub(crate) fn goes_on(&self, turn: u32) -> bool {
        self.with(|s| s.turn == turn && s.refused != turn)
    }

    /// Something new begins: what lies in the ring is faded out.
    pub(crate) fn begin(&self, what: What) {
        self.with(|s| {
            if s.head != s.tail {
                s.cut = Some(s.head);
            }
            s.gain = if what == What::Nothing { s.gain } else { s.asked };
            s.speaks = what != What::Nothing;
        });
    }

    /// Nothing follows.
    pub(crate) fn end(&self) {
        self.with(|s| s.speaks = false);
    }

    /// Adds what there is room for.
    pub(crate) fn push(&self, samples: &[i16]) -> usize {
        // Only we move the head, and the room behind it only grows.
        let (head, tail) = self.with(|s| (s.head, s.tail));
        let n = samples.len().min(RING - head.wrapping_sub(tail) as usize);
        for (i, x) in samples[..n].iter().enumerate() {
            self.ring[head.wrapping_add(i as u32) as usize % RING].store(x.cast_unsigned(), Relaxed);
        }
        self.with(|s| s.head = head.wrapping_add(n as u32));
        if n > 0 {
            self.wake.signal(());
        }
        n
    }

    // ------------------------------------------------------ the converter

    pub(crate) fn wishes(&self) -> (Wish, Wish) {
        self.with(|s| (s.alarm, s.short))
    }

    /// Nothing can be heard: ends what is spoken now.
    pub(crate) fn refuse(&self) {
        self.with(|s| (s.refused, s.tail) = (s.turn, s.head));
    }

    /// How often the voice was too slow, since the last call.
    pub fn take_gaps(&self) -> u32 {
        self.with(|s| core::mem::take(&mut s.gaps))
    }

    /// Speech is on its way, or waits for the converter.
    pub(crate) fn speaks(&self) -> bool {
        self.with(|s| s.speaks || s.head != s.tail)
    }

    /// `fading`: what [`Listen::done`] said last.
    pub(crate) fn listen(&self, fading: Option<u32>) -> Listen<'_, M> {
        self.with(|s| {
            let cut = s.cut.take();
            Listen {
                line: self,
                from: s.tail,
                tail: s.tail,
                head: s.head,
                speaks: s.speaks,
                gain: s.gain,
                begins: cut.is_some() && fading.is_none(),
                cut: cut.or(fading),
            }
        })
    }
}

/// How fast to speak, for the slider of the settings: 40 % is normal, 100 %
/// four times as fast.
fn speed(percent: i32) -> Speed {
    let p = percent.clamp(0, 100) as u8;
    Speed::from_quarters(if p <= 40 { 2 + p / 20 } else { 4 + (p - 40) / 5 })
}

/// Speech for one round of the converter.
pub(crate) struct Listen<'a, M: RawMutex> {
    line: &'a Line<M>,
    from: u32,
    tail: u32,
    head: u32,
    speaks: bool,
    pub gain: f32,
    /// What lies before this place is on its way out, and that begins now.
    cut: Option<u32>,
    begins: bool,
}

impl<M: RawMutex> mix::Source for Listen<'_, M> {
    fn next(&mut self) -> Option<i16> {
        if self.tail == self.head {
            return None;
        }
        let x = self.line.ring[self.tail as usize % RING].load(Relaxed).cast_signed();
        self.tail = self.tail.wrapping_add(1);
        Some(x)
    }

    fn sounding(&self) -> bool {
        self.speaks || self.tail != self.head
    }

    fn stopped(&mut self) -> bool {
        core::mem::take(&mut self.begins) && self.rest().is_some()
    }

    fn drop_stopped(&mut self) {
        self.tail = self.rest().unwrap_or(self.tail);
        self.cut = None;
    }
}

impl<M: RawMutex> Listen<'_, M> {
    /// Where that ends which was stopped, if we are not there yet.
    fn rest(&self) -> Option<u32> {
        self.cut.filter(|c| (c.wrapping_sub(self.tail) as i32) > 0)
    }

    /// Makes room, and returns what goes on fading in the next round.
    pub fn done(self) -> Option<u32> {
        self.line.with(|s| {
            s.tail = self.tail;
            // The first samples may not be there yet, which is no gap.
            s.gaps += u32::from(self.speaks && self.tail == self.head && self.tail != self.from);
        });
        self.rest()
    }
}
