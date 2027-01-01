//! The slow thread's work: text to speech, and an app's files to samples.

use crate::line::{LONGEST, Line, What};
use embassy_sync::blocking_mutex::raw::RawMutex;
use hand_audio::wav::{ARENA, WavDecoder};
use hand_audio::{ContainerInfo, Decoder, PcmBlock, Step};
use hand_dsp::resample::Resampler;
use hand_speech::lexicon::Lexicon;
use hand_speech::{Config, Options, Speaker, Speed, Stop, mix};
use hand_stream::SliceSource;

/// Samples that are made at once: 10 ms.
const PIECE: usize = 160;
/// Channels that a file can have.
const CHANNELS: usize = 8;

/// See the [module's](self) description. 60 KB: for PSRAM.
pub struct Voice {
    speaker: Speaker,
    resampler: Resampler,
    arena: Aligned,
    own: [u8; LONGEST],
}

#[repr(align(16))]
struct Aligned([u8; ARENA]);

fn speaker() -> Speaker {
    // A line of the screen is a pause.
    let config = Config { rate: mix::RATE, channels: 1, ..Config::default() };
    // It comes with each text: see `Line::set_lexicon`.
    Speaker::with_lexicon(config, Options { spell: false, lines: true }, Lexicon::empty())
}

impl Default for Voice {
    fn default() -> Self {
        Self::new()
    }
}

impl Voice {
    #[must_use]
    pub fn new() -> Self {
        Self { speaker: speaker(), resampler: Resampler::new(), arena: Aligned([0; ARENA]), own: [0; LONGEST] }
    }

    /// Does what the line asks for, for ever. `wait`: some 20 ms, while there
    /// is enough for the converter.
    pub async fn run<M: RawMutex, W: AsyncFn()>(&mut self, line: &Line<M>, wait: W) -> ! {
        let mut turn = 0;
        loop {
            let Some((new, what, len)) = line.take_job(turn, &mut self.own) else {
                line.job.wait().await;
                continue;
            };
            turn = new;
            line.begin(what);
            let to = To { line, turn, wait: &wait };
            match what {
                What::Nothing => {}
                What::Text(speed) => self.speak(len, speed, &to).await,
                What::File => self.play(len, &to).await,
            }
            // What the screen said may be secret.
            self.own[..len].fill(0);
            if what == What::Nothing {
                self.forget();
            }
            if line.turn() == turn {
                line.end();
            }
        }
    }

    /// Also what the parts of the speaker still know.
    #[inline(never)]
    fn forget(&mut self) {
        self.speaker = speaker();
    }

    async fn speak<M: RawMutex, W: AsyncFn()>(&mut self, len: usize, speed: Speed, to: &To<'_, M, W>) {
        let mut out = [0; PIECE];
        // What the last text left behind goes nowhere.
        self.speaker.stop(Stop::Now);
        while !self.speaker.is_idle() && self.speaker.render(&mut out, |_, _| {}) > 0 {}
        self.speaker.set_speed(speed);
        self.speaker.converter().set_lexicon(to.line.borrow_lexicon());
        self.say(len, to).await;
        self.return_lexicon(to.line);
    }

    /// Nothing reads it from here on.
    fn return_lexicon<M: RawMutex>(&mut self, line: &Line<M>) {
        self.speaker.converter().set_lexicon(Lexicon::empty());
        line.return_lexicon();
    }

    async fn say<M: RawMutex, W: AsyncFn()>(&mut self, len: usize, to: &To<'_, M, W>) {
        let mut out = [0; PIECE];
        let mut at = 0;
        loop {
            // The rest of the text goes by the rules.
            if to.line.wants_lexicon_back() {
                self.return_lexicon(to.line);
            }
            let fed = self.speaker.feed(&self.own[at..len]);
            at += fed;
            if at == len {
                self.speaker.finish();
            }
            let n = self.speaker.render(&mut out, |_, _| {});
            if n == 0 && fed == 0 || !to.put(&out[..n]).await {
                return;
            }
        }
    }

    async fn play<M: RawMutex, W: AsyncFn()>(&mut self, len: usize, to: &To<'_, M, W>) {
        let mut src = SliceSource::new(&self.own[..len]);
        let Ok((mut wav, info)) = WavDecoder::open(&mut src, &mut self.arena.0, &ContainerInfo::default()) else {
            return;
        };
        let channels = usize::from(info.channels);
        if !(1..=CHANNELS).contains(&channels) || !(4_000..=192_000).contains(&info.rate) {
            return;
        }
        self.resampler.set(info.rate, mix::RATE);
        // From 4 kHz one sample becomes four.
        let mut out = Batch { all: [0; PIECE], n: 0 };
        while let Ok(Step::Pcm(block)) = wav.decode(&mut src) {
            for f in 0..block.len() / channels {
                let sum: i32 = (0..channels).map(|c| i32::from(sample(&block, f * channels + c))).sum();
                self.resampler.feed([(sum / channels as i32) as i16; 2], |y| out.add(y[0]));
                if out.n + 4 > PIECE && !to.put(out.take()).await {
                    return;
                }
            }
        }
        // The whole file was there: that was its end, or it is broken.
        if to.put(out.take()).await {
            self.resampler.finish(|y| out.add(y[0]));
            to.put(out.take()).await;
        }
    }
}

struct Batch {
    all: [i16; PIECE],
    n: usize,
}

impl Batch {
    fn add(&mut self, x: i16) {
        if let Some(to) = self.all.get_mut(self.n) {
            (*to, self.n) = (x, self.n + 1);
        }
    }

    fn take(&mut self) -> &[i16] {
        &self.all[..core::mem::take(&mut self.n)]
    }
}

fn sample(block: &PcmBlock<'_>, i: usize) -> i16 {
    match block {
        PcmBlock::I16(all) => all[i],
        PcmBlock::I32(all) => (all[i] >> 16) as i16,
    }
}

/// Where the samples go, as long as nothing else is asked for.
struct To<'a, M: RawMutex, W> {
    line: &'a Line<M>,
    turn: u32,
    wait: &'a W,
}

impl<M: RawMutex, W: AsyncFn()> To<'_, M, W> {
    async fn put(&self, mut samples: &[i16]) -> bool {
        while !samples.is_empty() {
            if !self.line.goes_on(self.turn) {
                return false;
            }
            samples = &samples[self.line.push(samples)..];
            if !samples.is_empty() {
                (self.wait)().await;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::{Frame, Output};
    use crate::{RATE, Tone};
    use core::cell::{Cell, RefCell};
    use core::future::Future;
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};
    use embassy_sync::blocking_mutex::raw::NoopRawMutex;

    /// The converter: it takes 20 ms whenever the voice waits.
    struct Bench {
        line: Line<NoopRawMutex>,
        output: RefCell<Output>,
        heard: RefCell<Vec<Frame>>,
        /// It does not start.
        dead: Cell<bool>,
    }

    impl Bench {
        fn new() -> Box<Self> {
            Box::new(Self {
                line: Line::new(),
                output: RefCell::new(Output::new(RATE)),
                heard: RefCell::default(),
                dead: Cell::new(false),
            })
        }

        /// Lets `ms` pass for the converter.
        fn hear(&self, ms: usize) {
            for _ in 0..ms {
                let mut out = [[7; 2]; 32];
                self.output.borrow_mut().fill(&self.line, &mut out, false);
                self.heard.borrow_mut().extend(out);
            }
        }

        fn mono(&self) -> Vec<f64> {
            self.heard.borrow().iter().map(|f| f64::from(f[0]) / 2f64.powi(31)).collect()
        }

        /// Lets the voice work, with the converter taking what it makes, until
        /// both have nothing to do. `then` is called every 20 ms.
        fn run(&self, voice: &mut Voice, then: impl Fn(usize)) {
            let n = Cell::new(0);
            let wait = async || {
                let mut first = true;
                core::future::poll_fn(|_| if core::mem::take(&mut first) { Poll::Pending } else { Poll::Ready(()) })
                    .await;
            };
            let mut work = pin!(voice.run(&self.line, wait));
            for _ in 0..30_000 {
                assert!(work.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_pending());
                then(n.replace(n.get() + 1));
                let mut out = self.output.borrow_mut();
                if !out.is_wanted(&self.line) {
                    return;
                }
                if self.dead.get() {
                    out.give_up(&self.line);
                    continue;
                }
                drop(out);
                self.hear(20);
            }
            panic!("it never ends");
        }
    }

    fn peak(all: &[f64]) -> f64 {
        all.iter().fold(0., |m, x| m.max(x.abs()))
    }

    /// Samples up to the last one that can be heard.
    fn length(all: &[f64]) -> usize {
        all.iter().rposition(|x| x.abs() > 1e-4).map_or(0, |i| i + 1)
    }

    #[test]
    fn a_text_is_spoken_like_the_speaker_does() {
        let (b, mut v) = (Bench::new(), Box::new(Voice::new()));
        b.line.set_lexicon(Some(Lexicon::builtin()));
        b.line.say("Volume, sixty percent", 40, 1.);
        b.run(&mut v, |_| {});
        let all = b.mono();
        assert!(!b.line.has_lexicon_out());
        // The same words, straight from the speaker at the converter's rate.
        let config = Config { rate: RATE, channels: 1, ..Config::default() };
        let mut s = Speaker::new(config, Options { spell: false, lines: true });
        let mut direct = Vec::new();
        s.feed(b"Volume, sixty percent");
        s.finish();
        let mut out = [0i16; 320];
        while let n @ 1.. = s.render(&mut out, |_, _| {}) {
            direct.extend(out[..n].iter().map(|x| f64::from(*x) / 32768.));
        }
        let (a, d) = (length(&all) as f64, length(&direct) as f64);
        assert!((a / d - 1.).abs() < 0.03, "{a} and {d} samples");
        let power = |x: &[f64]| x.iter().map(|x| x * x).sum::<f64>();
        assert!((power(&all) / power(&direct) - 1.).abs() < 0.05, "{} {}", power(&all), power(&direct));
        assert_eq!(b.line.take_gaps(), 0);
        // Nothing of it is left.
        assert!(v.own.iter().all(|x| *x == 0));
        assert!(b.line.take_job(0, &mut [0; LONGEST]).is_some_and(|j| j.2 == 21));
    }

    /// An update writes where the lexicon lies. It gets it back in the middle of
    /// a text, and the rest is spoken by the rules.
    #[test]
    fn the_lexicon_can_be_taken_back() {
        let text = "Women in the colonel's office. ".repeat(6);
        let speak = |before: bool, taken: bool| {
            let (b, mut v) = (Bench::new(), Box::new(Voice::new()));
            b.line.set_lexicon(before.then(Lexicon::builtin));
            b.line.say(&text, 40, 1.);
            // The voice is done half a second before all is said: so much waits for the converter.
            let after = Cell::new(0);
            b.run(&mut v, |n| {
                let wanted = before && (!taken || n < 41);
                if b.line.has_lexicon_out() {
                    assert!(wanted && after.get() == 0, "{n}");
                } else if wanted {
                    after.set(after.get() + 1);
                }
                if taken && n == 40 {
                    b.line.set_lexicon(None);
                }
            });
            assert!(after.get() < 30, "{}", after.get());
            assert!(!b.line.has_lexicon_out());
            b.mono()
        };
        let (all, none, some) = (speak(true, false), speak(false, false), speak(true, true));
        assert!(length(&none) > 32_000 && length(&some) > 32_000);
        assert!(all != none && some != all && some != none);
        assert!(some[..20_000] == all[..20_000]);
    }

    #[test]
    fn the_newest_text_wins_at_once() {
        let (b, mut v) = (Bench::new(), Box::new(Voice::new()));
        let long = "This is a rather long sentence that nobody wants to hear to its end. ".repeat(12);
        b.line.say(&long, 40, 1.);
        b.run(&mut v, |n| {
            if n == 20 {
                b.line.say("Yes", 40, 1.);
            }
        });
        let all = b.mono();
        let ms = length(&all) / 32;
        assert!((500..1700).contains(&ms), "{ms} ms");
        // It fades out in place of clicking.
        let step = all.windows(2).fold(0f64, |m, w| m.max((w[1] - w[0]).abs()));
        assert!(step < 0.35, "{step}");
    }

    #[test]
    fn hush_ends_it_and_forgets_it() {
        let (b, mut v) = (Bench::new(), Box::new(Voice::new()));
        b.line.say(&"My password is seven eight nine. ".repeat(20), 40, 1.);
        b.run(&mut v, |n| {
            if n == 15 {
                b.line.hush();
            }
        });
        assert!(length(&b.mono()) / 32 < 400);
        assert!(v.own.iter().all(|x| *x == 0));
        // And again nothing happens.
        b.line.hush();
        b.run(&mut v, |_| {});
        b.line.say("Back", 40, 1.);
        b.heard.borrow_mut().clear();
        b.run(&mut v, |_| {});
        assert!(peak(&b.mono()) > 0.05);
    }

    #[test]
    fn a_converter_that_does_not_start_holds_nobody_up() {
        let (b, mut v) = (Bench::new(), Box::new(Voice::new()));
        b.dead.set(true);
        b.line.say(&"Is anybody there? ".repeat(30), 40, 1.);
        b.line.play(Tone::Drop, 1.);
        let rounds = Cell::new(0);
        b.run(&mut v, |n| rounds.set(n));
        assert!(rounds.get() < 5, "{}", rounds.get());
        b.dead.set(false);
        b.line.say("Now", 40, 1.);
        b.run(&mut v, |_| {});
        assert!(peak(&b.mono()) > 0.05);
    }

    #[test]
    fn odd_texts_end_too() {
        let (b, mut v) = (Bench::new(), Box::new(Voice::new()));
        let long = "ä€𝄞".repeat(1000);
        for text in ["", " ", "*", "\n\n\n", "…", "a", long.as_str(), &"x".repeat(5000)] {
            b.line.say(text, 100, 0.5);
            b.run(&mut v, |_| {});
        }
    }

    /// A WAV file by its definition: 16 bits.
    fn wav(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut f = Vec::new();
        f.extend(b"RIFF");
        f.extend((36 + bytes.len() as u32).to_le_bytes());
        f.extend(b"WAVEfmt \x10\0\0\0\x01\0");
        f.extend(channels.to_le_bytes());
        f.extend(rate.to_le_bytes());
        f.extend((rate * u32::from(channels) * 2).to_le_bytes());
        f.extend((channels * 2).to_le_bytes());
        f.extend(b"\x10\0data");
        f.extend((bytes.len() as u32).to_le_bytes());
        f.extend(bytes);
        f
    }

    #[test]
    fn an_apps_file_keeps_its_pitch_and_length() {
        for (rate, channels) in [(8_000u32, 1u16), (16_000, 2), (22_050, 1), (44_100, 1)] {
            let (b, mut v) = (Bench::new(), Box::new(Voice::new()));
            let n = rate as usize * 3 / 10;
            let tone = |i: usize| {
                ((i / usize::from(channels)) as f64 * 600. * std::f64::consts::TAU / f64::from(rate)).sin() * 16_000.
            };
            let samples: Vec<i16> = (0..n * usize::from(channels)).map(|i| tone(i) as i16).collect();
            assert!(b.line.file(&wav(rate, channels, &samples), 0.5));
            b.run(&mut v, |_| {});
            let all = b.mono();
            let ms = length(&all) as f64 / 32.;
            assert!((ms - 300.).abs() < 8., "{rate}: {ms} ms");
            let middle = &all[2000..8000];
            assert!((peak(middle) - 0.244).abs() < 0.01, "{rate}: {}", peak(middle));
            let rises = middle.windows(2).filter(|w| w[0] < 0. && w[1] >= 0.).count() as f64;
            assert!((rises * 32_000. / 6000. - 600.).abs() < 6., "{rate}: {rises}");
        }
    }

    #[test]
    fn broken_files_end_quietly() {
        let good = wav(16_000, 1, &[9000; 400]);
        let (b, mut v) = (Bench::new(), Box::new(Voice::new()));
        let mut try_it = |case: &[u8]| {
            assert!(b.line.file(case, 1.));
            b.run(&mut v, |_| {});
        };
        hand_testkit::adversarial::prefixes(&good[..200], &mut try_it);
        hand_testkit::adversarial::damaged(&good[..200], |_, case| try_it(case));
        assert!(!Bench::new().line.file(&vec![0; LONGEST + 1], 1.));
    }
}
