//! Slower and faster, with the pitch kept.

mod common;

use common::*;
use hand_apps::services::{Player, PlayerKey};
use hand_music::Complaint;
use std::f64::consts::TAU;

const RATE: u32 = 44_100;

/// A tone of `f` Hz in both channels.
fn tone(f: f64, frames: usize) -> Vec<[i16; 2]> {
    (0..frames).map(|i| [((i as f64 * f * TAU / f64::from(RATE)).sin() * 12_000.) as i16; 2]).collect()
}

/// The pitch, from where the left channel crosses zero.
fn pitch(s: &[[i16; 2]]) -> f64 {
    let ups: Vec<_> = (1..s.len()).filter(|i| s[i - 1][0] < 0 && s[*i][0] >= 0).collect();
    (ups.len() - 1) as f64 * f64::from(RATE) / (ups[ups.len() - 1] - ups[0]) as f64
}

/// What a firmware without Vorbis and Opus gives the decoder.
const SMALL: usize = 40 * 1024;

/// Where MP3 or FLAC plays, there is room for it.
#[test]
fn it_fits_beside_the_decoders() {
    let left = [
        hand_audio::wav::ARENA,
        hand_audio::mp3::ARENA,
        hand_audio::flac::arena_for(2, 4096),
        hand_audio::flac::arena_for(2, 4608),
    ]
    .map(|n| SMALL as i64 - n as i64);
    assert!(left.iter().all(|n| *n >= hand_dsp::stretch::STATE_MIN as i64 + 3), "{left:?}");
}

#[test]
fn two_songs_at_each_speed() {
    let (a, b) = (tone(440., 200_001), tone(880., 150_000));
    let files = [("/Music/A/1.wav", &wav(RATE, &a)[..]), ("/Music/A/2.wav", &wav(RATE, &b)[..])];
    let disk = shared(card_with(&files));
    let all = a.len() + b.len();
    for speed in [50, 75, 90, 110, 125, 150, 200] {
        with_arena(&disk, &Card::slow(), SMALL, |rig| {
            rig.music.set_speed(speed);
            rig.music.play_path(files[0].0, false);
            let begun = rig.now();
            rig.run_ms(1500);
            // The place is that in the song.
            let went = (rig.now() - begun) / 1000 * u64::from(speed) / 100_000;
            assert!(u64::from(rig.track().at).abs_diff(went) <= 1, "{speed} %: {} s", rig.track().at);
            rig.run_ms(all as u64 * 1000 / u64::from(RATE) * 100 / u64::from(speed));
            let (sound, want) = (rig.sound(), all * 100 / usize::from(speed));
            assert!(sound.len().abs_diff(want) < 3000, "{speed} %: {} frames for {want}", sound.len());
            let second = a.len() * 100 / usize::from(speed);
            for (part, f) in [(&sound[9000..second - 9000], 440.), (&sound[second + 9000..sound.len() - 9000], 880.)] {
                assert!((pitch(part) / f - 1.).abs() < 0.003, "{speed} %: {} Hz", pitch(part));
            }
            // No gap between the two.
            let loud = |w: &[[i16; 2]]| w.iter().any(|f| f[0].abs() > 6000);
            assert!(sound[1000..sound.len() - 1000].chunks(200).all(loud), "{speed} %");
            assert_eq!((rig.music.starved(), rig.music.take_trouble()), (0, None));
            assert!(rig.track().paused);
        });
    }
}

/// It is heard at once, not after all that is decoded, and the song goes on
/// where it was; also out of a pause, and back at its own speed to the bit.
#[test]
fn the_speed_changes_while_it_plays() {
    let song = noise(7, RATE as usize * 40);
    let disk = shared(card_with(&[("/a.wav", &wav(RATE, &song))]));
    let find = |part: &[[i16; 2]]| song.windows(part.len()).position(|w| w == part);
    with_rig(&disk, &Card::slow(), |rig| {
        rig.music.play_path("/a.wav", true);
        rig.run_ms(5000);
        let at = rig.track().at;
        rig.music.set_speed(200);
        rig.run_ms(300);
        assert!(rig.track().at.abs_diff(at) <= 1);
        rig.run_ms(4700);
        assert!(rig.track().at.abs_diff(at + 10) <= 1, "{at}, then {}", rig.track().at);
        rig.music.player_key(PlayerKey::Toggle);
        rig.run_ms(300);
        let at = rig.track().at;
        rig.music.set_speed(100);
        rig.run_ms(1000);
        assert_eq!((rig.track().at, rig.track().paused), (at, true));
        rig.music.player_key(PlayerKey::Toggle);
        rig.run_ms(2000);
        assert!(rig.track().at.abs_diff(at + 2) <= 1);
        let sound = rig.sound();
        let place = find(&sound[sound.len() - 5000..][..500]).expect("the samples of the file");
        assert!((place / RATE as usize).abs_diff(at as usize + 2) <= 1);
        assert_eq!(rig.music.starved(), 0);
    });
}

#[test]
fn a_song_without_room_for_it_says_so() {
    let song = noise(9, 60_000);
    let disk = shared(card_with(&[("/a.wav", &wav(RATE, &song))]));
    with_arena(&disk, &Card::slow(), hand_audio::wav::ARENA + 2000, |rig| {
        rig.music.set_speed(150);
        rig.music.play_path("/a.wav", true);
        rig.run_ms(3000);
        assert!(rig.sound() == song);
        let t = rig.music.take_trouble().unwrap();
        assert_eq!((t.what, t.name.as_str()), (Complaint::Speed, "a"));
    });
}
