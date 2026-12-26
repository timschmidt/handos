//! Sounds that are reckoned: sines with a soft beginning and end.

use hand_dsp::math::db_to_lin;
use hand_speech::math::sin_turns;

/// A sound without a file.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tone {
    /// The three alarms go on until they are stopped.
    Bell,
    Birds,
    Beeps,
    /// The three sounds of a message.
    Drop,
    Knock,
    Chirp,
    /// What a program asks for.
    Beep {
        hertz: u16,
        ms: u16,
    },
    /// For the bench: this one alone has a level, in percent of full scale.
    Test {
        hertz: u16,
        ms: u32,
        percent: u8,
    },
}

impl Tone {
    /// By the place in the list of the settings.
    #[must_use]
    pub fn alarm(choice: i32) -> Self {
        match choice {
            1 => Self::Birds,
            2 => Self::Beeps,
            _ => Self::Bell,
        }
    }

    /// The last choice is none.
    #[must_use]
    pub fn message(choice: i32) -> Option<Self> {
        match choice {
            0 => Some(Self::Drop),
            1 => Some(Self::Knock),
            2 => Some(Self::Chirp),
            _ => None,
        }
    }
}

/// The peak of every tone at full volume, 12 dB below full scale: as loud as
/// music is on average, though a sine has no peaks to leave room for.
pub const PEAK: f32 = 0.25;
/// The most that a test may ask for, in percent.
pub const TEST_MOST: u8 = 50;
const TEST_MOST_MS: u32 = 60_000;
/// A program's beep takes no longer: nothing on the screen stops it.
pub const BEEP_MOST: u16 = 5000;
/// What a person can hear and the converter can play.
const HERTZ: core::ops::RangeInclusive<u16> = 20..=15_000;

/// An alarm that nobody answers ends after so long.
pub const ALARM_MS: u32 = 5 * 60_000;

/// Beginning and end of each note: shorter ones click.
const SOFT_MS: u32 = 5;
/// So soon a tone that is stopped has ended.
const STOP_MS: u32 = 10;
/// What is left of a struck note at its end: 48 dB less.
const REST_DB: f32 = -48.;

/// One sine, gliding from one pitch to another.
#[derive(Clone, Copy)]
struct Note {
    at: u32,
    ms: u32,
    hertz: [u16; 2],
    /// Its part of [`PEAK`]. Those that sound together make up 1 at the most.
    part: f32,
    /// It dies away like something struck. Otherwise it keeps its level.
    rings: bool,
}

const fn struck(at: u32, ms: u32, hertz: u16, part: f32) -> Note {
    Note { at, ms, hertz: [hertz; 2], part, rings: true }
}

const fn glide(at: u32, ms: u32, from: u16, to: u16) -> Note {
    Note { at, ms, hertz: [from, to], part: 1., rings: false }
}

/// A bell's overtones are no whole multiples of the lowest.
const BELL: [Note; 6] = [
    struck(0, 900, 784, 0.5),
    struck(0, 700, 1568, 0.3),
    struck(0, 400, 2352, 0.2),
    struck(900, 1600, 659, 0.5),
    struck(900, 1200, 1318, 0.3),
    struck(900, 600, 1977, 0.2),
];
const BIRDS: [Note; 6] = [
    glide(0, 90, 2300, 3100),
    glide(120, 90, 3100, 2500),
    glide(240, 140, 2600, 3400),
    glide(900, 70, 2900, 3500),
    glide(1000, 70, 2900, 3500),
    glide(1100, 160, 3500, 2400),
];
const BEEPS: [Note; 4] =
    [glide(0, 100, 1000, 1000), glide(200, 100, 1000, 1000), glide(400, 100, 1000, 1000), glide(600, 100, 1000, 1000)];
const DROP: [Note; 1] = [Note { at: 0, ms: 260, hertz: [1250, 620], part: 1., rings: true }];
const KNOCK: [Note; 4] =
    [struck(0, 110, 420, 0.7), struck(0, 60, 1130, 0.3), struck(170, 110, 420, 0.7), struck(170, 60, 1130, 0.3)];
const CHIRP: [Note; 2] = [glide(0, 70, 2100, 2900), glide(100, 90, 2500, 3300)];

/// The most notes in a tone.
const NOTES: usize = 6;

impl Tone {
    /// Its notes, and after how long they begin again.
    fn score(self) -> ([Option<Note>; NOTES], Option<u32>) {
        let one;
        let (notes, again): (&[Note], _) = match self {
            Self::Bell => (&BELL, Some(3000)),
            Self::Birds => (&BIRDS, Some(2400)),
            Self::Beeps => (&BEEPS, Some(1400)),
            Self::Drop => (&DROP, None),
            Self::Knock => (&KNOCK, None),
            Self::Chirp => (&CHIRP, None),
            Self::Beep { hertz, ms } => {
                one = [glide(0, ms.min(BEEP_MOST).into(), hertz, hertz)];
                (&one, None)
            }
            Self::Test { hertz, ms, .. } => {
                one = [glide(0, ms.min(TEST_MOST_MS), hertz, hertz)];
                (&one, None)
            }
        };
        let mut all = [None; NOTES];
        all.iter_mut().zip(notes).for_each(|(to, n)| *to = Some(*n));
        (all, again)
    }

    fn peak(self) -> f32 {
        match self {
            Self::Test { percent, .. } => f32::from(percent.min(TEST_MOST)) / 100.,
            _ => PEAK,
        }
    }
}

/// A note on its way, in samples.
#[derive(Clone, Copy, Default)]
struct Voice {
    begin: u32,
    end: u32,
    /// Turns, and turns a sample at the beginning.
    phase: f32,
    step: f32,
    /// What a sample adds to the step.
    bend: f32,
    part: f32,
    level: f32,
    fall: f32,
}

/// Plays one [`Tone`].
#[derive(Clone)]
pub struct Player {
    voices: [Voice; NOTES],
    now: u32,
    /// So many samples make up one round.
    len: u32,
    /// And so many follow.
    rounds: u32,
    soft: u32,
    peak: f32,
    /// Samples until it has stopped, once somebody wants that.
    left: Option<u32>,
    fade: u32,
}

impl Player {
    /// `rate`: of the converter, in Hz. `goes_on`: an alarm begins again and
    /// again; without, it is heard once.
    #[must_use]
    pub fn new(tone: Tone, rate: u32, goes_on: bool) -> Self {
        let samples = |ms: u32| (u64::from(ms) * u64::from(rate) / 1000) as u32;
        let (score, again) = tone.score();
        let voices = score.map(|note| {
            let Some(n) = note else { return Voice::default() };
            let len = samples(n.ms).max(1);
            let [from, to] = n.hertz.map(|h| f32::from(h.clamp(*HERTZ.start(), *HERTZ.end())) / rate as f32);
            Voice {
                begin: samples(n.at),
                end: samples(n.at) + len,
                phase: 0.,
                step: from,
                bend: (to - from) / len as f32,
                part: n.part,
                level: 1.,
                fall: if n.rings { db_to_lin(REST_DB / len as f32) } else { 1. },
            }
        });
        let end = voices.iter().map(|v| v.end).max().unwrap_or(0);
        Self {
            voices,
            now: 0,
            len: again.map_or(end, samples).max(end),
            rounds: again.filter(|_| goes_on).map_or(0, |ms| ALARM_MS / ms - 1),
            soft: samples(SOFT_MS).max(1),
            peak: tone.peak(),
            left: None,
            fade: samples(STOP_MS).max(1),
        }
    }

    /// Ends it within some milliseconds.
    pub fn stop(&mut self) {
        self.left.get_or_insert(self.fade);
    }
}

/// The samples, with 1 for full scale.
impl Iterator for Player {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.now >= self.len {
            self.rounds = self.rounds.checked_sub(1)?;
            self.now = 0;
        }
        let mut sum = 0.;
        for v in &mut self.voices {
            if !(v.begin..v.end).contains(&self.now) {
                continue;
            }
            let (since, left) = (self.now - v.begin, v.end - self.now);
            if since == 0 {
                (v.phase, v.level) = (0., 1.);
            }
            let soft = since.min(left).min(self.soft) as f32 / self.soft as f32;
            sum += sin_turns(v.phase) * v.level * v.part * soft;
            v.level *= v.fall;
            v.phase += v.step + v.bend * since as f32;
            if v.phase >= 1. {
                v.phase -= 1.;
            }
        }
        self.now += 1;
        let mut gain = self.peak;
        if let Some(left) = &mut self.left {
            *left = left.checked_sub(1)?;
            gain *= *left as f32 / self.fade as f32;
        }
        Some(sum * gain)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Tone; 6] = [Tone::Bell, Tone::Birds, Tone::Beeps, Tone::Drop, Tone::Knock, Tone::Chirp];

    fn play(tone: Tone, rate: u32, most: usize) -> Vec<f32> {
        Player::new(tone, rate, true).take(most).collect()
    }

    /// How strong one pitch is, by its definition.
    fn strength(all: &[f32], hertz: f64, rate: u32) -> f64 {
        let (mut re, mut im) = (0., 0.);
        for (i, x) in all.iter().enumerate() {
            let a = std::f64::consts::TAU * hertz * i as f64 / f64::from(rate);
            re += f64::from(*x) * a.cos();
            im += f64::from(*x) * a.sin();
        }
        2. * re.hypot(im) / all.len() as f64
    }

    #[test]
    fn nothing_is_louder_than_a_quarter_and_nothing_clicks() {
        for tone in ALL {
            for rate in [32_000, 44_100, 48_000] {
                let all = play(tone, rate, 4 * rate as usize);
                let peak = all.iter().fold(0f32, |m, x| m.max(x.abs()));
                assert!((0.1..=PEAK).contains(&peak), "{tone:?} {rate}: {peak}");
                assert!(all[0].abs() < 1e-3, "{tone:?} begins with {}", all[0]);
                // A sine of 3.5 kHz at that level takes no larger steps.
                let most = PEAK * std::f32::consts::TAU * 3600. / rate as f32;
                let step = all.windows(2).fold(0f32, |m, w| m.max((w[1] - w[0]).abs()));
                assert!(step < most, "{tone:?} {rate}: {step} of {most}");
            }
        }
    }

    #[test]
    fn alarms_go_on_and_messages_end() {
        for tone in ALL {
            let len = play(tone, 32_000, 10 * 32_000).len();
            let goes_on = matches!(tone, Tone::Bell | Tone::Birds | Tone::Beeps);
            assert_eq!(len == 10 * 32_000, goes_on, "{tone:?}");
            assert!(goes_on || len < 16_000, "{tone:?} takes {len}");
        }
        let five = play(Tone::Beeps, 8000, usize::MAX).len() / 8000;
        assert!((290..=300).contains(&five), "{five} s");
        assert_eq!(Player::new(Tone::Birds, 32_000, false).count(), 2400 * 32);
        let all = play(Tone::Beeps, 32_000, 2 * 1400 * 32);
        assert_eq!(all[..1400 * 32], all[1400 * 32..], "each round is the same");
    }

    #[test]
    fn a_beep_has_its_pitch_length_and_level() {
        for rate in [32_000, 44_100] {
            let all = play(Tone::Beep { hertz: 440, ms: 500 }, rate, usize::MAX);
            assert_eq!(all.len(), rate as usize / 2);
            let right = strength(&all, 440., rate);
            assert!((right - 0.25).abs() < 0.005, "{right}");
            assert!(strength(&all, 880., rate) < 1e-3);
        }
        let quiet = play(Tone::Test { hertz: 1000, ms: 100, percent: 10 }, 32_000, usize::MAX);
        let peak = quiet.iter().fold(0f32, |m, x| m.max(x.abs()));
        assert!((peak - 0.1).abs() < 1e-3, "{peak}");
    }

    #[test]
    fn nobody_can_ask_for_too_much() {
        let loud = play(Tone::Test { hertz: 1000, ms: 100, percent: 255 }, 32_000, usize::MAX);
        assert!(loud.iter().all(|x| x.abs() <= 0.5));
        for hertz in [0, 1, u16::MAX] {
            for ms in [0, 1, 3, u16::MAX] {
                let all = play(Tone::Beep { hertz, ms }, 32_000, usize::MAX);
                assert!(!all.is_empty() && all.len() <= usize::from(BEEP_MOST) * 32);
                assert!(all.iter().all(|x| x.abs() <= PEAK), "{hertz} {ms}");
            }
        }
        assert_eq!(play(Tone::Test { hertz: 100, ms: u32::MAX, percent: 1 }, 32_000, usize::MAX).len(), 60 * 32_000);
    }

    #[test]
    fn a_stop_is_soft_and_soon() {
        let mut p = Player::new(Tone::Beeps, 32_000, true);
        let mut last = 0.;
        for _ in 0..40 * 32 {
            last = p.next().unwrap();
        }
        p.stop();
        let mut n = 0;
        while let Some(x) = p.next() {
            assert!((x - last).abs() < 0.06, "{last} then {x}");
            (last, n) = (x, n + 1);
            // Asking twice changes nothing.
            p.stop();
        }
        assert_eq!(n, 320);
        assert!(last.abs() < 1e-2);
    }

    #[test]
    fn settings_have_the_names_of_the_page() {
        assert_eq!([0, 1, 2].map(Tone::alarm), [Tone::Bell, Tone::Birds, Tone::Beeps]);
        assert_eq!(Tone::alarm(-7), Tone::Bell, "an alarm always sounds");
        assert_eq!([0, 1, 2].map(Tone::message), [Tone::Drop, Tone::Knock, Tone::Chirp].map(Some));
        assert_eq!(Tone::message(3), None);
    }
}
