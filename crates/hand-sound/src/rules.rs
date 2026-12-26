//! How loud something may be.

use hand_dsp::gain::volume;

/// What wants to sound.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    /// An alarm or a timer: for these a silent device still sounds.
    Alarm,
    /// A message came.
    Message,
    /// A program of the owner.
    App,
    /// The screen reader.
    Speech,
}

/// The owner's settings, as far as they matter here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rules {
    /// 0 to 100.
    pub volume: u8,
    /// The same for the screen reader alone.
    pub speech: u8,
    pub silent: bool,
    pub night: bool,
}

/// An alarm is never set lower than this volume: whoever turns the music down
/// in the evening wants to wake up.
pub const ALARM_LEAST: u8 = 50;
/// Whoever turned the screen reader down to nothing could not find the way back.
pub const SPEECH_LEAST: u8 = 10;
/// A message at night, against one by day: a quarter, 12 dB less.
const NIGHT: f32 = 0.25;

impl Rules {
    /// The factor for its samples, or `None` if it has to be quiet.
    #[must_use]
    pub fn gain(&self, kind: Kind) -> Option<f32> {
        let level = match kind {
            Kind::Alarm => return Some(volume(self.volume.max(ALARM_LEAST))),
            // It is what its owner sees with, so nothing else makes it quiet.
            Kind::Speech => return Some(volume(self.speech.max(SPEECH_LEAST))),
            _ if self.silent || self.volume == 0 => return None,
            Kind::Message if self.night => NIGHT,
            Kind::Message | Kind::App => 1.,
        };
        Some(level * volume(self.volume))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: Rules = Rules { volume: 60, speech: 40, silent: false, night: false };

    fn db(x: Option<f32>) -> f32 {
        20. * x.unwrap().log10()
    }

    #[test]
    fn silent_leaves_only_alarms_and_the_screen_reader() {
        let silent = Rules { silent: true, night: true, ..DAY };
        assert_eq!(silent.gain(Kind::Alarm), DAY.gain(Kind::Alarm));
        for volume in [0, 60, 100] {
            assert_eq!(Rules { volume, ..silent }.gain(Kind::Speech), DAY.gain(Kind::Speech));
        }
        assert!(Rules { speech: 0, ..silent }.gain(Kind::Speech).is_some_and(|g| g > 0.));
        assert!(Rules { speech: 41, ..DAY }.gain(Kind::Speech) > DAY.gain(Kind::Speech));
        for kind in [Kind::Message, Kind::App] {
            assert!(DAY.gain(kind).is_some(), "{kind:?}");
            assert_eq!(silent.gain(kind), None, "{kind:?}");
            assert_eq!(Rules { volume: 0, ..DAY }.gain(kind), None, "{kind:?}");
        }
    }

    #[test]
    fn an_alarm_is_heard_at_any_volume() {
        for v in 0..=ALARM_LEAST {
            let g = Rules { volume: v, ..DAY }.gain(Kind::Alarm);
            assert!((db(g) + 25.).abs() < 0.1, "{v}: {g:?}");
        }
        assert!((db(Rules { volume: 100, ..DAY }.gain(Kind::Alarm))).abs() < 0.01);
    }

    #[test]
    fn night_lowers_messages_alone() {
        let night = Rules { night: true, ..DAY };
        assert!((db(DAY.gain(Kind::Message)) - db(night.gain(Kind::Message)) - 12.).abs() < 0.1);
        for kind in [Kind::Alarm, Kind::App, Kind::Speech] {
            assert_eq!(night.gain(kind), DAY.gain(kind));
        }
    }

    #[test]
    fn no_volume_is_more_than_all() {
        let g = Rules { volume: 255, ..DAY }.gain(Kind::App).unwrap();
        assert!((g - 1.).abs() < 1e-4, "{g}");
    }
}
