//! Everything that sounds, together: an alarm, a short tone, speech, and
//! music below them.

use crate::line::{Line, Wish};
use crate::tone::{Player, Tone};
use embassy_sync::blocking_mutex::raw::RawMutex;
use hand_dsp::meter::{Levels, Meter, MeterMode};
use hand_speech::mix::{Gains, Mixer, Q15_ONE, Q16_ONE};

/// Left and right, with the top bit of 32 as the sign.
pub type Frame = [i32; 2];

/// The music while something else sounds: 12 dB less.
const DUCK: f32 = 0.25;
/// So fast it goes down, stays there and comes back.
const DOWN_MS: u32 = 20;
const HOLD_MS: u32 = 300;
const UP_MS: u32 = 300;
/// Between two tones that were asked for together.
const PAUSE_MS: u32 = 400;

/// One kind of tone: what sounds, and what follows when that has faded out.
#[derive(Default)]
struct Slot {
    turn: u32,
    now: Option<(Player, f32)>,
    next: [Option<(Tone, f32)>; 2],
    /// Samples until the next one may begin.
    pause: u32,
    /// Alarms go on, all else plays once.
    goes_on: bool,
}

impl Slot {
    fn follow(&mut self, wish: Wish) {
        if wish.turn != self.turn {
            (self.turn, self.next, self.pause) = (wish.turn, wish.tones, 0);
            if let Some((p, _)) = &mut self.now {
                p.stop();
            }
        }
    }

    fn sounds(&self) -> bool {
        self.now.is_some() || self.next.iter().any(Option::is_some)
    }

    fn next(&mut self, rate: u32) -> f32 {
        if let Some((p, gain)) = &mut self.now {
            if let Some(x) = p.next() {
                return x * *gain;
            }
            self.now = None;
            return 0.;
        }
        if self.pause > 0 {
            self.pause -= 1;
        } else if let Some((tone, gain)) = self.next[0].take().or_else(|| self.next[1].take()) {
            self.now = Some((Player::new(tone, rate, self.goes_on), gain));
            self.pause = rate * PAUSE_MS / 1000;
        }
        // Every tone begins with a zero anyway.
        0.
    }
}

/// See the [module's](self) description.
pub struct Output {
    rate: u32,
    alarm: Slot,
    short: Slot,
    speech: Mixer,
    fading: Option<u32>,
    /// The music's factor, and frames until it may rise.
    duck: f32,
    hold: u32,
    meter: Meter,
}

/// A sample for full scale at 1.
fn fixed(x: f32) -> i32 {
    (x * -(i32::MIN as f32)) as i32
}

/// A sample in 16 bits, rounded.
#[must_use]
pub fn to_16(x: i32) -> i16 {
    (x.saturating_add(1 << 15) >> 16) as i16
}

impl Output {
    #[must_use]
    pub fn new(rate: u32) -> Self {
        let mut meter = Meter::new();
        meter.set_mode(MeterMode::PeakRms);
        Self {
            rate,
            alarm: Slot { goes_on: true, ..Slot::default() },
            short: Slot::default(),
            speech: Mixer::new(rate),
            fading: None,
            duck: 1.,
            hold: 0,
            meter,
        }
    }

    /// The converter runs at another rate from here on. An alarm begins anew,
    /// and a short tone that has begun is over.
    pub fn set_rate(&mut self, rate: u32) {
        if rate == self.rate {
            return;
        }
        self.rate = rate;
        if self.alarm.sounds() {
            // Any other turn than the wish has.
            self.alarm.turn = self.alarm.turn.wrapping_sub(1);
        }
        (self.alarm.now, self.short.now) = (None, None);
        (self.speech, self.fading, self.hold) = (Mixer::new(rate), None, 0);
    }

    /// Something other than music sounds or waits.
    pub fn is_wanted<M: RawMutex>(&mut self, line: &Line<M>) -> bool {
        let (alarm, short) = line.wishes();
        self.alarm.follow(alarm);
        self.short.follow(short);
        self.alarm.sounds() || self.short.sounds() || line.speaks()
    }

    /// The converter cannot start: what was short is not to come later.
    pub fn give_up<M: RawMutex>(&mut self, line: &Line<M>) {
        self.short = Slot { turn: line.wishes().1.turn, ..Slot::default() };
        line.refuse();
    }

    /// Adds everything to the music in `out`, or with `music` false to
    /// silence. False if nothing sounded but the music.
    pub fn fill<M: RawMutex>(&mut self, line: &Line<M>, out: &mut [Frame], music: bool) -> bool {
        if !music {
            out.fill([0; 2]);
        }
        let wanted = self.is_wanted(line);
        let tones = self.alarm.sounds() || self.short.sounds();
        if wanted {
            self.hold = self.rate * HOLD_MS / 1000;
        }
        if music && (wanted || self.duck < 1.) {
            for f in out.iter_mut() {
                self.step_duck(wanted);
                *f = f.map(|x| (x as f32 * self.duck) as i32);
            }
        } else if !music {
            self.duck = if wanted { DUCK } else { 1. };
        }
        if tones {
            for f in out.iter_mut() {
                let x = fixed(self.alarm.next(self.rate) + self.short.next(self.rate));
                *f = f.map(|y| y.saturating_add(x));
            }
        }
        let mut speech = line.listen(self.fading);
        let speaks = self.speech.busy(&speech);
        if speaks {
            let gains = Gains { speech: (speech.gain * Q15_ONE as f32) as u32, duck: Q16_ONE };
            self.speech.mix_i32(out.as_flattened_mut(), 2, gains, &mut speech);
        }
        self.fading = speech.done();
        self.meter.measure(out.as_flattened(), 2, |x| to_16(x).into());
        tones || speaks
    }

    fn step_duck(&mut self, wanted: bool) {
        let a = |ms: u32| (1. - DUCK) * 1000. / (self.rate * ms) as f32;
        if wanted {
            self.duck = (self.duck - a(DOWN_MS)).max(DUCK);
        } else if self.hold > 0 {
            self.hold -= 1;
        } else {
            self.duck = (self.duck + a(UP_MS)).min(1.);
        }
    }

    /// Peak and mean of what left, since the last call.
    pub fn take_levels(&mut self) -> Levels {
        self.meter.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tone::PEAK;
    use embassy_sync::blocking_mutex::raw::NoopRawMutex;

    type L = Box<Line<NoopRawMutex>>;

    fn start(rate: u32) -> (L, Output) {
        (Box::new(Line::new()), Output::new(rate))
    }

    /// So many milliseconds over constant music, and the largest sample of
    /// each.
    fn hear(line: &L, o: &mut Output, ms: usize, music: Option<f32>) -> Vec<f32> {
        let n = o.rate as usize / 1000;
        let mut all = Vec::new();
        for _ in 0..ms {
            let mut out = vec![[music.map_or(1234, fixed); 2]; n];
            o.fill(line, &mut out, music.is_some());
            assert!(out.iter().all(|f| f[0] == f[1]));
            all.push(out.iter().fold(0f32, |m, f| m.max((f[0] as f32 / 2f32.powi(31)).abs())));
        }
        all
    }

    fn most(all: &[f32]) -> f32 {
        all.iter().copied().fold(0., f32::max)
    }

    #[test]
    fn it_is_silent_until_somebody_asks() {
        let (line, mut o) = start(32_000);
        assert!(!o.is_wanted(&line));
        assert_eq!(most(&hear(&line, &mut o, 50, None)), 0.);
        line.play(Tone::Knock, 0.5);
        assert!(o.is_wanted(&line));
        let all = hear(&line, &mut o, 1000, None);
        assert!((0.05..=PEAK / 2.).contains(&most(&all)), "{}", most(&all));
        assert_eq!(most(&all[400..]), 0.);
        assert!(!o.is_wanted(&line));
    }

    #[test]
    fn an_alarm_goes_on_until_it_is_ended_and_ends_softly() {
        let (line, mut o) = start(32_000);
        line.alarm(Some((Tone::Beeps, 1.)));
        let all = hear(&line, &mut o, 20 * 1400, None);
        for round in all.chunks(1400) {
            assert!(most(round) > 0.2);
        }
        hear(&line, &mut o, 50, None);
        line.alarm(None);
        let end = hear(&line, &mut o, 100, None);
        assert!(end[0] > 0.1 && most(&end[11..]) == 0., "{:?}", &end[..20]);
        assert!(!o.is_wanted(&line));
    }

    #[test]
    fn a_new_alarm_takes_the_place_of_the_old_one() {
        let (line, mut o) = start(32_000);
        line.alarm(Some((Tone::Bell, 1.)));
        hear(&line, &mut o, 30, None);
        line.alarm(Some((Tone::Beeps, 0.1)));
        let all = hear(&line, &mut o, 1000, None);
        assert!(most(&all[20..]) <= PEAK / 10. + 1e-3, "the bell is gone: {}", most(&all[20..]));
        assert!(most(&all[20..]) > 0.02);
    }

    #[test]
    fn two_tones_follow_each_other_and_an_alarm_comes_once() {
        let (line, mut o) = start(32_000);
        line.play_two([Some((Tone::Drop, 1.)), Some((Tone::Beeps, 1.))]);
        let all = hear(&line, &mut o, 3000, None);
        assert!(most(&all[..200]) > 0.1 && most(&all[300..600]) == 0.);
        assert!(most(&all[660..1300]) > 0.2 && most(&all[1500..]) == 0.);
        // Without the first, the second does not wait.
        line.play_two([None, Some((Tone::Beeps, 1.))]);
        assert!(most(&hear(&line, &mut o, 50, None)) > 0.2);
        line.quiet();
        assert_eq!(most(&hear(&line, &mut o, 100, None)[12..]), 0.);
        assert!(!o.is_wanted(&line));
    }

    #[test]
    fn another_rate_keeps_the_pitch_and_the_alarm() {
        let (line, mut o) = start(32_000);
        let turns = |o: &mut Output, line: &L, rate: usize| {
            let mut out = vec![[0; 2]; rate / 10];
            o.fill(line, &mut out, false);
            out.windows(2).filter(|w| w[0][0] < 0 && w[1][0] >= 0).count()
        };
        line.alarm(Some((Tone::Beeps, 1.)));
        let before = turns(&mut o, &line, 32_000);
        assert!(before > 50);
        o.set_rate(48_000);
        assert!(turns(&mut o, &line, 48_000).abs_diff(before) < 2, "it begins anew, as high as before");
        // One that rang out does not come back.
        line.alarm(None);
        hear(&line, &mut o, 100, None);
        o.set_rate(44_100);
        assert!(!o.is_wanted(&line));
        line.play(Tone::Knock, 1.);
        hear(&line, &mut o, 10, None);
        o.set_rate(48_000);
        assert!(!o.is_wanted(&line));
    }

    #[test]
    fn music_makes_room_and_comes_back() {
        for rate in [44_100, 48_000] {
            let (line, mut o) = start(rate);
            let before = hear(&line, &mut o, 20, Some(0.4));
            assert!(before.iter().all(|x| (x - 0.4).abs() < 1e-3));
            line.play(Tone::Beep { hertz: 500, ms: 400 }, 0.);
            let all = hear(&line, &mut o, 1200, Some(0.4));
            assert!(all.windows(2).all(|w| (w[1] - w[0]).abs() < 0.02), "no jump");
            assert!((all[100] - 0.1).abs() < 2e-3 && (all[600] - 0.1).abs() < 2e-3, "{} {}", all[100], all[600]);
            assert!((all[1100] - 0.4).abs() < 2e-3, "{}", all[1100]);
        }
    }

    #[test]
    fn it_never_wraps_around() {
        let (line, mut o) = start(48_000);
        line.alarm(Some((Tone::Bell, 1.)));
        line.play(Tone::Beep { hertz: 440, ms: 2000 }, 1.);
        // Music at the very top: what adds to it is cut, and keeps its sign.
        let mut out = vec![[i32::MAX; 2]; 480];
        for _ in 0..200 {
            out.fill([i32::MAX; 2]);
            o.fill(&line, &mut out, true);
            assert!(out.iter().all(|f| f[0] > -0x4000_0000));
        }
        assert_eq!((to_16(i32::MAX), to_16(i32::MIN), to_16(0x7fff), to_16(0x8000)), (32767, -32768, 0, 1));
    }

    #[test]
    fn the_meter_tells_what_left() {
        let (line, mut o) = start(32_000);
        line.play(Tone::Test { hertz: 1000, ms: 1000, percent: 10 }, 1.);
        hear(&line, &mut o, 1000, None);
        let l = o.take_levels();
        let (peak, rms) = (f32::from(l.peak[0]) / 32768., f32::from(l.rms[1]) / 32768.);
        assert!((peak - 0.1).abs() < 1e-3, "{peak}");
        // A sine: the root of a half.
        assert!((rms - 0.0707).abs() < 1e-3, "{rms}");
        assert_eq!((l.frames, l.clipped), (32_000, 0));
    }
}
