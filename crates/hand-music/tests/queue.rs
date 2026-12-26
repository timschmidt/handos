//! The queue from the screens' side against a list in a `Vec`, and against
//! what is really heard.

mod common;

use common::*;
use hand_apps::services::{Player, PlayerKey};
use hand_music::{List, Repeat, Scan};

const SONGS: usize = 24;
/// Each long enough that none ends by itself between two steps of a test.
const LONG: usize = 44_100 * 60;

/// What the songs named "s00" and so on consist of, over and over.
fn piece(i: usize) -> Vec<[i16; 2]> {
    noise(100 + i as u64, 200)
}

fn card() -> hand_fs::host::SparseDisk {
    let names: Vec<_> = (0..SONGS).map(|i| format!("/Music/s{i:02}.wav")).collect();
    let files: Vec<_> = (0..SONGS)
        .map(|i| wav(8000, &piece(i).iter().copied().cycle().take(LONG / 44_100 * 8000).collect::<Vec<_>>()))
        .collect();
    let list: Vec<_> = names.iter().zip(&files).map(|(n, f)| (&n[..], &f[..])).collect();
    card_with(&list)
}

fn name(i: usize) -> String {
    format!("s{i:02}")
}

/// Goes over the card and waits for the library.
fn scan(rig: &mut Rig<'_>) {
    assert_eq!(rig.music.count(List::Songs), None);
    rig.until(200_000, |r| r.music.counts().is_some() && r.music.scan() == Scan::Idle);
    rig.until(1000, |r| r.music.count(List::Songs) == Some(SONGS));
}

/// The queue as the screen would show it.
fn shown(rig: &mut Rig<'_>) -> Vec<String> {
    let n = usize::from(rig.track().of);
    (0..n)
        .map(|i| {
            rig.until(1000, |r| r.music.queued(i).is_some());
            rig.music.queued(i).unwrap().to_string()
        })
        .collect()
}

#[test]
fn against_a_simple_model() {
    let disk = card();
    for seed in 0..6 {
        let disk = shared(disk.clone());
        let card = std::rc::Rc::new(Card::default());
        with_rig(&disk, &card, |rig| {
            scan(rig);
            let mut r = Rng(seed);
            let (mut model, mut at): (Vec<usize>, usize) = ((5..SONGS).collect(), 0);
            let (mut repeat, mut paused, mut stopped) = (Repeat::Off, false, false);
            rig.music.play_list(List::Songs, 5, false);
            rig.run_ms(150);
            // From the row on, but the songs before it are in the queue too.
            model.splice(0..0, 0..5);
            at += 5;
            for turn in 0..120 {
                let after = at + 1 + r.below(model.len() - at);
                let what = r.below(12);
                match what {
                    0 | 1 => {
                        rig.music.player_key(PlayerKey::Next);
                        match repeat {
                            // It stops at the last song.
                            Repeat::Off if at + 1 == model.len() => (paused, stopped) = (true, true),
                            _ => {
                                at = (at + 1) % model.len();
                                paused &= !stopped;
                                stopped = false;
                            }
                        }
                    }
                    2 => {
                        // Within the first three seconds of a song.
                        rig.music.player_key(PlayerKey::Seek(0));
                        rig.music.player_key(PlayerKey::Previous);
                        if at > 0 || repeat != Repeat::Off {
                            at = at.checked_sub(1).unwrap_or(model.len() - 1);
                            paused &= !stopped;
                            stopped = false;
                        }
                    }
                    3 => {
                        at = r.below(model.len());
                        rig.music.play_queued(at);
                        (paused, stopped) = (false, false);
                    }
                    4 | 5 => {
                        rig.music.remove_queued(after);
                        if after < model.len() {
                            model.remove(after);
                        }
                    }
                    6 => {
                        rig.music.move_queued(after, true);
                        if after < model.len() && after > at + 1 {
                            model.swap(after, after - 1);
                        }
                    }
                    7 => {
                        rig.music.move_queued(after, false);
                        if after + 1 < model.len() {
                            model.swap(after, after + 1);
                        }
                    }
                    8 | 9 => {
                        let (song, next) = (r.below(SONGS), what == 8);
                        rig.music.add(List::Songs, song, next);
                        model.insert(if next { at + 1 } else { model.len() }, song);
                    }
                    10 => {
                        rig.music.player_key(PlayerKey::Toggle);
                        paused = !paused;
                        stopped = false;
                    }
                    _ => {
                        repeat = if repeat == Repeat::Off { Repeat::All } else { Repeat::Off };
                        rig.music.set_repeat(repeat);
                    }
                }
                rig.run_ms(50 + r.below(120) as u64);
                rig.until(500, |r| r.track().title.as_str() == name(model[at]) && r.track().paused == paused);
                assert_eq!(usize::from(rig.track().place), at + 1, "seed {seed}, turn {turn}");
                let wanted: Vec<_> = model.iter().map(|i| name(*i)).collect();
                assert_eq!(shown(rig), wanted, "seed {seed}, turn {turn}");
                if !paused {
                    rig.run_ms(400);
                    assert!(!rig.track().paused && rig.track().title.as_str() == name(model[at]));
                }
            }
            assert_eq!((rig.music.starved(), rig.music.take_trouble()), (0, None));
        });
    }
}

#[test]
fn shuffled_each_song_comes_once() {
    let names: Vec<_> = (0..40).map(|i| format!("/Music/t{i:02}.wav")).collect();
    // The length tells the songs apart when all is heard.
    let songs: Vec<_> = (0..40).map(|i| noise(i, 9000 + 100 * i as usize)).collect();
    let files: Vec<_> = songs.iter().map(|s| wav(44_100, s)).collect();
    let list: Vec<_> = names.iter().zip(&files).map(|(n, f)| (&n[..], &f[..])).collect();
    let disk = card_with(&list);
    let mut orders = Vec::new();
    for turn in 0..4 {
        let disk = shared(disk.clone());
        let card = Card::slow();
        // Another moment of the first press is another order.
        card.now.set(1_000_000 * turn);
        with_rig(&disk, &card, |rig| {
            assert_eq!(rig.music.count(List::Songs), None);
            rig.until(100_000, |r| r.music.counts().is_some());
            rig.run_ms(300 + 77 * turn);
            rig.music.shuffle_all();
            rig.run_ms(300);
            let order = shown(rig);
            rig.run_ms(14_000);
            assert!(rig.track().paused && rig.music.shuffled());
            let sound = rig.sound();
            let mut rest = &sound[..];
            for s in &order {
                let song = &songs[s[1..].parse::<usize>().unwrap()];
                assert!(rest.starts_with(song), "{s} is not next");
                rest = &rest[song.len()..];
            }
            assert!(rest.is_empty());
            let mut all = order.clone();
            all.sort();
            all.dedup();
            assert_eq!(all.len(), 40);
            orders.push(order);
        });
    }
    orders.sort();
    orders.dedup();
    assert!(orders.len() >= 3, "{} orders", orders.len());
}

#[test]
fn a_playlist_of_the_card() {
    let (a, b, c) = (noise(1, 5000), noise(2, 6000), noise(3, 7000));
    let list =
        b"#EXTM3U\r\n#EXTINF:1,A song\r\n..\\Music\\B\\b.wav\r\n/Music/A/a.wav\r\nnot there.wav\r\nE:\\Music\\c.wav";
    let files = [
        ("/Music/A/a.wav", &wav(44_100, &a)[..]),
        ("/Music/B/b.wav", &wav(44_100, &b)),
        ("/Music/c.wav", &wav(44_100, &c)),
        ("/Playlists/Evening.m3u8", list),
        ("/Playlists/Empty.m3u", b"#EXTM3U\n"),
    ];
    let disk = shared(card_with(&files));
    with_rig(&disk, &Card::slow(), |rig| {
        assert_eq!(rig.music.playlists(), 0);
        rig.run_ms(500);
        let names: Vec<_> = (0..rig.music.playlists()).map(|i| rig.music.playlist(i).unwrap().to_string()).collect();
        assert_eq!(names, ["Evening", "Empty"]);
        rig.music.play_playlist(0);
        rig.run_ms(1500);
        assert!(rig.sound() == [&b[..], &a, &c].concat());
        rig.music.play_playlist(1);
        rig.run_ms(200);
        assert_eq!(rig.music.take_trouble().map(|t| t.what), Some(hand_music::Complaint::Empty));
        assert_eq!(rig.track().of, 3);
    });
}

#[test]
fn a_timer_to_fall_asleep() {
    let song = noise(1, 8000 * 150);
    let disk = shared(card_with(&[("/a.wav", &wav(8000, &song))]));
    with_rig(&disk, &Card::slow(), |rig| {
        rig.music.play_path("/a.wav", true);
        rig.run_ms(500);
        rig.music.sleep_after(1);
        rig.run_ms(58_000);
        assert!(!rig.track().paused);
        rig.run_ms(3000);
        assert!(rig.track().paused, "{:?}", rig.track());
    });
}

/// From a list of files: by the place in the folder, unless the card has
/// changed since and another file is there.
#[test]
fn a_file_by_its_place() {
    let sound = noise(5, 44_100 * 5);
    let disk = shared(card_with(&[("/In/a.wav", &wav(44_100, &sound)), ("/In/b.wav", &wav(44_100, &sound))]));
    with_rig(&disk, &Card::slow(), |rig| {
        let mut e = hand_fs::DirEntry::new();
        let index = hand_fs::host::block_on(async {
            let mut at = rig.volume.open_dir("/In").await.unwrap();
            while rig.volume.read_dir(&mut at, &mut e).await.unwrap() && e.name() != "b.wav" {}
            e.index()
        });
        for (name, alone, of) in [("b.wav", true, 1), ("b", false, 2)] {
            assert!(rig.music.play_entry("/In", index, name, alone));
            rig.until(1000, |r| r.music.track().is_some_and(|t| t.of == of));
            assert_eq!(rig.track().title.as_str(), "b");
        }
        rig.music.play_entry("/In", index, "c.wav", true);
        rig.run_ms(300);
        assert_eq!(rig.music.take_trouble().map(|t| t.what), Some(hand_music::Complaint::Gone));
        assert_eq!(rig.track().title.as_str(), "b");
        assert!(!rig.music.play_entry(&"/long".repeat(60), 1, "a", true));
    });
}
