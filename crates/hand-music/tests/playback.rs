//! From the file on the card to the converter, with WAV files, whose sound can
//! be compared to the last bit.

mod common;

use common::*;
use hand_apps::services::{Player, PlayerKey};
use hand_music::Complaint;

/// Where `part` begins in `all`.
fn find(all: &[[i16; 2]], part: &[[i16; 2]]) -> Option<usize> {
    all.windows(part.len()).position(|w| w == part)
}

#[test]
fn songs_follow_each_other_without_a_gap() {
    // Odd lengths, one of them no longer than a word.
    let songs = [noise(1, 100_001), noise(2, 8111), noise(3, 60_123), noise(4, 90_000)];
    let files: Vec<_> = songs.iter().map(|s| wav(44_100, s)).collect();
    let names = ["/Music/A/1.wav", "/Music/A/2.wav", "/Music/A/3.WAV", "/Music/A/4.wav"];
    let list: Vec<_> = names.iter().zip(&files).map(|(n, f)| (*n, &f[..])).collect();
    let disk = shared(card_with(&list));
    with_rig(&disk, &Card::slow(), |rig| {
        assert!(rig.music.play_path(names[0], false));
        rig.run_ms(300);
        assert_eq!((rig.track().title.as_str(), rig.track().place, rig.track().of), ("1", 1, 4));
        rig.run_ms(7000);
        let all = songs.concat();
        let sound = rig.sound();
        assert_eq!(sound.len(), all.len());
        assert!(sound == all, "first difference at {:?}", sound.iter().zip(&all).position(|(a, b)| a != b));
        assert_eq!(rig.music.starved(), 0);
        assert_eq!(rig.music.take_trouble(), None);
        // Stopped at the end, ready to begin anew.
        assert!(rig.track().paused);
    });
}

/// 50 dB in 100 steps, once and not twice.
#[test]
fn the_volume_counts_once() {
    let song = noise(8, 44_100 * 2);
    let loudest = |all: &[[i16; 2]]| f64::from(all.iter().flatten().map(|x| x.unsigned_abs()).max().unwrap());
    let disk = shared(card_with(&[("/a.wav", &wav(44_100, &song))]));
    for (volume, db) in [(100, 0.), (60, -20.), (20, -40.)] {
        with_rig(&disk, &Card::slow(), |rig| {
            rig.music.set_volume(volume);
            rig.music.play_path("/a.wav", true);
            rig.run_ms(1500);
            let is = 20. * (loudest(&rig.sound()) / loudest(&song)).log10();
            assert!((is - db).abs() < 0.1, "{volume} %: {is} dB");
        });
    }
}

#[test]
fn a_pause_and_a_jump() {
    let song = noise(5, 44_100 * 20);
    let disk = shared(card_with(&[("/a.wav", &wav(44_100, &song))]));
    with_rig(&disk, &Card::slow(), |rig| {
        rig.music.play_path("/a.wav", true);
        rig.run_ms(1000);
        rig.music.player_key(PlayerKey::Toggle);
        rig.run_ms(100);
        let quiet = rig.heard[0].1.len();
        rig.run_ms(500);
        assert!(rig.heard[0].1[quiet..].iter().all(|f| *f == [0; 2]) && rig.track().paused);
        rig.music.player_key(PlayerKey::Toggle);
        rig.run_ms(1000);
        // Nothing is lost or heard twice but in the fades.
        let first = rig.sound();
        let at = find(&song, &first[first.len() - 500..]).expect("the song goes on");
        assert!((at as i64 - 88_200).abs() < 12_000, "{at}");

        rig.music.player_key(PlayerKey::Seek(12));
        let before = rig.heard[0].1.len();
        rig.run_ms(700);
        assert_eq!(rig.track().at, 12);
        let after = &rig.heard[0].1[before..];
        let from = find(after, &song[12 * 44_100 + 300..][..100]).expect("twelve seconds in");
        assert!(from < 10_000, "after {from} frames");
        // The clicks of a cut are faded away: no jump right behind silence.
        rig.music.player_key(PlayerKey::Seek(19));
        rig.run_ms(3000);
        assert!(rig.track().paused);
        assert_eq!(rig.sound().last(), song.last());
        assert_eq!(rig.music.starved(), 0);
    });
}

#[test]
fn every_rate_of_a_file() {
    for rate in [8000, 11_025, 12_000, 16_000, 22_050, 24_000, 32_000, 37_800, 44_100, 48_000, 88_200, 96_000] {
        let n = rate as usize * 2;
        let song = chord(7, rate, n);
        let next = chord(9, 44_100, 30_000);
        let disk = shared(card_with(&[("/a.wav", &wav(rate, &song)), ("/b.wav", &wav(44_100, &next))]));
        with_rig(&disk, &Card::slow(), |rig| {
            rig.music.play_path("/a.wav", false);
            rig.run_ms(1000);
            let out = rig.rate;
            assert!([16_000, 32_000, 44_100, 48_000].contains(&out), "{rate} at {out}");
            assert!(rig.track().length == 2 && rig.track().at < 2, "{rate}");
            rig.run_ms(3000);
            assert_eq!(rig.rate, 44_100);
            let frames: usize = rig.sound().len();
            let same = if out == 44_100 { 0 } else { n as u64 * u64::from(out) / u64::from(rate) };
            let whole = if out == 44_100 { n as u64 * 44_100 / u64::from(rate) } else { same } + 30_000;
            // With a change of rate there is a rest while the clocks change.
            let rest = frames as i64 - whole as i64;
            assert!((-200..=3000).contains(&rest), "{rate}: {frames} instead of {whole}");
            assert_eq!(rig.music.starved(), 0);
        });
    }
}

/// The longest silence of the card that is not heard.
fn survives(rate: u32, file: &[u8], name: &str) -> u64 {
    let disk = shared(card_with(&[(name, file)]));
    let (mut good, mut bad) = (0, 4000);
    while bad - good > 25 {
        let ms = (good + bad) / 2;
        let card = Card::slow();
        let starved = with_rig(&disk, &card, |rig| {
            rig.music.play_path(name, true);
            // At several moments, as the rings are not always as full.
            for wait in [5000, 1130, 1270, 1310, 1490] {
                rig.run_ms(wait);
                card.stall.set(Some((rig.now(), ms * 1000)));
                rig.run_ms(ms + 1500);
                assert!(card.stall.get().is_none() && rig.rate == rate);
            }
            rig.music.starved()
        });
        *(if starved == 0 { &mut good } else { &mut bad }) = ms;
    }
    good
}

#[test]
fn the_card_falls_silent() {
    let song = noise(6, 44_100 * 45);
    let ms = survives(44_100, &wav(44_100, &song), "/a.wav");
    println!("WAV: the card may be silent for {ms} ms");
    assert!(ms >= 1350, "{ms}");
    let song = noise(6, 48_000 * 45);
    let ms = survives(48_000, &wav(48_000, &song), "/a.wav");
    println!("WAV at 48 kHz: the card may be silent for {ms} ms");
    assert!(ms >= 1200, "{ms}");
}

#[test]
fn after_too_long_a_silence_it_goes_on() {
    let song = noise(6, 44_100 * 12);
    let disk = shared(card_with(&[("/a.wav", &wav(44_100, &song))]));
    let card = Card::slow();
    with_rig(&disk, &card, |rig| {
        rig.music.play_path("/a.wav", true);
        rig.run_ms(3000);
        card.stall.set(Some((rig.now(), 5_000_000)));
        rig.run_ms(16_000);
        assert_eq!(rig.music.starved(), 1);
        let sound = rig.sound();
        assert_eq!(sound.last(), song.last());
        // All of it was heard, with one silence in it.
        let quiet = sound.iter().filter(|f| **f == [0; 2]).count();
        // (The end of a fade is silent too.)
        assert!((sound.len() - quiet).abs_diff(song.len()) < 10);
    });
}

#[test]
fn others_use_the_card_too() {
    // WAV at 48 kHz stereo is 192 KB/s of the card's 1 MB/s, and somebody else
    // takes 15 ms after every step that is not urgent.
    let song = noise(8, 48_000 * 20);
    let disk = shared(card_with(&[("/a.wav", &wav(48_000, &song))]));
    with_rig(&disk, &Card::slow(), |rig| {
        rig.others = 15_000;
        rig.music.play_path("/a.wav", true);
        rig.run_ms(21_500);
        assert!(rig.sound() == song);
        // None of the steps took long.
        println!("the longest step: {} us", rig.longest);
        assert!(rig.longest <= 25_000, "{}", rig.longest);
    });
}

#[test]
fn a_card_that_fails() {
    let song = noise(8, 44_100 * 10);
    let next = noise(9, 44_100 * 2);
    let files = [("/a.wav", &wav(44_100, &song)[..]), ("/b.wav", &wav(44_100, &next))];
    let disk = shared(card_with(&files));
    // A few errors are not heard at all.
    let card = Card::slow();
    with_rig(&disk, &card, |rig| {
        rig.music.play_path("/a.wav", true);
        rig.run_ms(2000);
        card.broken.set((rig.now(), rig.now() + 1500));
        rig.run_ms(9000);
        assert!(rig.sound() == song);
        assert_eq!(rig.music.take_trouble(), None);
    });
    // For longer: a sentence, and no endless trying.
    let card = Card::slow();
    with_rig(&disk, &card, |rig| {
        rig.music.play_path("/a.wav", false);
        rig.run_ms(2000);
        card.broken.set((rig.now(), u64::MAX));
        rig.run_ms(12_000);
        assert_eq!(rig.music.take_trouble().map(|t| t.what), Some(Complaint::Card));
        assert!(rig.track().paused);
        let steps = rig.steps;
        rig.run_ms(5000);
        assert!(rig.steps - steps < 200, "{} steps for nothing", rig.steps - steps);
        // And it plays again when the card does.
        card.broken.set((0, 0));
        rig.music.play_path("/b.wav", true);
        let before = rig.sound().len();
        rig.run_ms(3500);
        assert!(rig.sound().ends_with(&next) && before > 0);
    });
}

#[test]
fn what_cannot_be_played_is_passed_over() {
    let song = noise(8, 44_100);
    let good = wav(44_100, &song);
    let mut six = good.clone();
    six[22] = 6;
    six[32] = 12;
    let files = [
        ("/1.wav", &good[..]),
        ("/2.mp3", b"no sound at all, only words. ".as_slice()),
        ("/3.flac", b""),
        ("/4.wav", &six),
        ("/5.ogg", &good[..100]),
        ("/6.wav", &good),
    ];
    let disk = shared(card_with(&files));
    with_rig(&disk, &Card::slow(), |rig| {
        rig.music.play_path("/1.wav", false);
        let mut said = Vec::new();
        let end = rig.now() + 6_000_000;
        while rig.now() < end {
            rig.step();
            said.extend(rig.music.take_trouble());
        }
        println!("{said:?}");
        let what: Vec<_> = said.iter().map(|t| t.name.to_string()).collect();
        assert_eq!(what, ["2", "3", "4"]);
        assert_eq!(said[2].what, Complaint::Channels);
        let sound = rig.sound();
        assert!(sound.starts_with(&song) && sound.ends_with(&song) && rig.track().paused);
    });
}
