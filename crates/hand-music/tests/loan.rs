//! The recorder has the player's memory for a while, and the music is where it was.

mod common;

use common::*;
use hand_apps::services::{MusicFault, Player, PlayerKey};
use hand_fs::host::block_on;
use hand_music::STREAM;

const RATE: u32 = 16_000;

fn songs() -> Vec<Vec<[i16; 2]>> {
    (0..3).map(|i| noise(i, RATE as usize * 60)).collect()
}

fn play(f: impl FnOnce(&mut Rig<'_>, &[Vec<[i16; 2]>])) {
    let songs = songs();
    let names: Vec<_> = (0..3).map(|i| format!("/Music/{i}.wav")).collect();
    let files: Vec<_> = songs.iter().map(|s| wav(RATE, s)).collect();
    let list: Vec<_> = names.iter().zip(&files).map(|(n, f)| (&n[..], &f[..])).collect();
    with_rig(&shared(card_with(&list)), &Card::slow(), |rig| {
        rig.music.play_path("/Music/1.wav", false);
        f(rig, &songs);
    });
}

/// Where in `song` the last sound was, in frames.
fn at(rig: &Rig<'_>, song: &[[i16; 2]]) -> Option<usize> {
    let sound = rig.sound();
    let part = &sound[sound.len() - 2000..][..100];
    song.windows(100).position(|w| w == part)
}

#[test]
fn music_goes_on_where_a_recording_stopped_it() {
    // The recorder forgets nothing if the owner paused before, or not.
    for paused in [false, true] {
        play(|rig, songs| {
            rig.run_ms(5000);
            if paused {
                rig.music.pause();
                rig.run_ms(100);
            }
            let deck = rig.deck;
            let mut loan = deck.lend().unwrap();
            assert!(deck.lend().is_none(), "one at a time");
            rig.run_ms(300);
            let before = rig.sound().len();
            let bytes = block_on(loan.memory());
            assert_eq!(bytes.len(), STREAM);
            // Whatever is left there must not be heard.
            bytes.fill(0x55);
            rig.run_ms(3000);
            let t = rig.track();
            assert!(t.paused && t.title.as_str() == "1" && (4..=5).contains(&t.at), "{t:?}");
            // Nothing plays now, and the owner hears why.
            rig.music.play();
            assert_eq!(rig.music.take_trouble().map(|t| t.what), Some(MusicFault::Records));
            rig.music.play_path("/Music/2.wav", false);
            assert_eq!(rig.music.take_trouble().map(|t| t.what), Some(MusicFault::Records));
            rig.run_ms(500);
            assert_eq!(rig.sound().len(), before);
            drop(loan);
            rig.run_ms(500);
            assert!(rig.track().paused && rig.sound().len() == before, "it waits for the owner");
            rig.music.play();
            rig.run_ms(2000);
            let at = at(rig, &songs[1]).expect("the same song") / RATE as usize;
            assert!((6..=7).contains(&at), "{at}");
            assert_eq!(rig.music.take_trouble(), None);
        });
    }
}

/// Keys that do not play still work, and count afterwards.
#[test]
fn another_place_can_be_chosen_meanwhile() {
    for (key, song, second) in [(PlayerKey::Next, 2, 0), (PlayerKey::Seek(30), 1, 30)] {
        play(|rig, songs| {
            rig.run_ms(1000);
            let loan = rig.deck.lend().unwrap();
            rig.run_ms(500);
            rig.music.player_key(key);
            rig.run_ms(300);
            assert_eq!(rig.track().title.as_str(), song.to_string());
            drop(loan);
            rig.run_ms(300);
            rig.music.play();
            rig.run_ms(1000);
            let at = at(rig, &songs[song]).expect("that song") / RATE as usize;
            assert!((second..=second + 1).contains(&at), "{at}");
        });
    }
}

/// Given back before the reader has seen that it was wanted, or before anybody took it; and asked for again at once.
#[test]
fn a_loan_can_be_dropped_at_any_time() {
    play(|rig, songs| {
        rig.run_ms(1000);
        drop(rig.deck.lend());
        rig.run_ms(1000);
        assert!(!rig.track().paused, "nothing had happened yet");
        let loan = rig.deck.lend();
        rig.run_ms(100);
        drop(loan);
        let mut again = rig.deck.lend().unwrap();
        assert_eq!(block_on(again.memory()).len(), STREAM);
        rig.run_ms(100);
        drop(again);
        rig.run_ms(100);
        rig.music.play();
        rig.run_ms(1000);
        assert!(at(rig, &songs[1]).is_some());
    });
}

/// The card goes while somebody records.
#[test]
fn the_card_may_go_meanwhile() {
    play(|rig, _| {
        rig.run_ms(1000);
        let loan = rig.deck.lend().unwrap();
        rig.run_ms(100);
        rig.reader.set_card(false);
        rig.run_ms(100);
        drop(loan);
        rig.run_ms(100);
        // Asked for without a card.
        let mut loan = rig.deck.lend().unwrap();
        rig.run_ms(100);
        assert_eq!(block_on(loan.memory()).len(), STREAM);
        drop(loan);
        rig.reader.set_card(true);
        rig.run_ms(500);
        let before = rig.sound().len();
        rig.music.play_path("/Music/0.wav", false);
        rig.run_ms(1000);
        assert!(rig.sound().len() > before && rig.music.take_trouble().is_none());
    });
}
