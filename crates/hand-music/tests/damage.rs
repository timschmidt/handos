//! Files with damage of every kind: a song is played as far as it goes or
//! passed over, and what follows it plays.

mod common;

use common::*;
use hand_apps::services::{Player, PlayerKey};
use hand_music::List;
use std::path::Path;

/// Bytes changed, a piece lost, a piece twice, zeros, the end missing.
fn damage(r: &mut Rng, file: &[u8]) -> Vec<u8> {
    let mut v = file.to_vec();
    // Often near the beginning, where the headers are.
    let at = |r: &mut Rng, n: usize| if r.below(2) == 0 { r.below(n.min(300)) } else { r.below(n) };
    for _ in 0..1 + r.below(6) {
        if v.len() < 2 {
            break;
        }
        let i = at(r, v.len());
        let n = 1 + r.below(200.min(v.len() - i));
        match r.below(7) {
            0 | 1 => v[i] = r.next() as u8,
            2 => v[i] = [0, 255, 127, 128][r.below(4)],
            3 => v[i..i + n].fill(0),
            4 => drop(v.drain(i..i + n)),
            5 => {
                let part = v[i..i + n].to_vec();
                v.splice(i..i, part);
            }
            _ => v.truncate(i.max(1)),
        }
    }
    v
}

/// Files of real encoders, from the tests of the decoders.
fn encoded() -> Vec<(String, Vec<u8>)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../hand-audio/tests/corpus");
    let mut all = Vec::new();
    for (kind, end) in [("wav", "wav"), ("mp3", "mp3"), ("flac", "flac"), ("vorbis", "ogg"), ("opus", "opus")] {
        for e in std::fs::read_dir(dir.join(kind)).unwrap().flatten() {
            if e.file_name().to_string_lossy().starts_with("seed-") {
                // The first three bytes are for those tests.
                all.push((end.to_string(), std::fs::read(e.path()).unwrap()[3..].to_vec()));
            }
        }
    }
    all.sort();
    all
}

#[test]
fn a_damaged_song_and_a_good_one() {
    let good = noise(1, 20_000);
    let tail = &good[good.len() - 5000..];
    let good = wav(44_100, &good);
    let mut r = Rng(1);
    let files = encoded();
    assert!(files.len() > 30);
    for turn in 0..400 {
        let (end, file) = &files[turn % files.len()];
        let bad = damage(&mut r, file);
        // One in four has a name that lies.
        let end = if r.below(4) == 0 { ["mp3", "ogg", "flac", "wav"][r.below(4)] } else { end };
        let name = format!("/1.{end}");
        let disk = shared(card_with(&[(&name, &bad), ("/2.wav", &good)]));
        with_rig(&disk, &std::rc::Rc::new(Card::default()), |rig| {
            rig.music.play_file(&name, false);
            rig.run_ms(100);
            // Not into the good one, whose end is waited for.
            let seek = r.below(3) == 0 && rig.track().title.as_str() == "1" && !rig.track().paused;
            if seek {
                rig.music.player_key(PlayerKey::Seek(r.below(4) as u32));
            }
            // The longest of the files are some seconds. A damaged length may
            // promise more, but not make anybody wait for it.
            let end = rig.now() + 60_000_000;
            while !(rig.track().paused && rig.sound().ends_with(tail)) {
                assert!(rig.now() < end, "turn {turn}: {name} {seek} {:?} {:?}", rig.track(), rig.music.take_trouble());
                rig.run_ms(20);
            }
            assert_eq!(rig.track().of, 2, "turn {turn}");
            assert!(rig.steps < 40_000, "turn {turn}: {} steps", rig.steps);
        });
    }
}

#[test]
fn damage_in_what_the_music_keeps() {
    let songs: Vec<_> = (0..12).map(|i| wav(16_000, &noise(i, 30_000))).collect();
    let names: Vec<_> = (0..12).map(|i| format!("/Music/{i:02}.wav")).collect();
    let mut list: Vec<_> = names.iter().zip(&songs).map(|(n, f)| (&n[..], &f[..])).collect();
    list.push(("/Playlists/a.m3u", b"../Music/01.wav\n../Music/02.wav\n"));
    let disk = shared(card_with(&list));
    with_rig(&disk, &Card::slow(), |rig| {
        assert_eq!(rig.music.count(List::Songs), None);
        rig.until(60_000, |r| r.music.counts().is_some());
        rig.music.play_list(List::Songs, 3, false);
        rig.run_ms(500);
        hand_fs::host::block_on(rig.reader.keep(&mut rig.volume));
    });
    let first = std::rc::Rc::unwrap_or_clone(disk).into_inner().freeze();
    // The files as they are, to be damaged one or more at a time.
    let mut kept = Vec::new();
    {
        let mut d = first.clone();
        let mut cache = vec![hand_fs::CacheSlot::EMPTY; 8];
        let opts = hand_fs::MountOptions { read_only: true, write_prefix: None, partition: None };
        hand_fs::host::block_on(async {
            let mut v = hand_fs::Volume::mount(&mut d, &mut cache, opts).await.unwrap();
            let mut folders = vec!["/.handos".to_string(), "/Playlists".into()];
            while let Some(f) = folders.pop() {
                let mut at = v.open_dir(&f).await.unwrap();
                let mut e = hand_fs::DirEntry::new();
                while v.read_dir(&mut at, &mut e).await.unwrap() {
                    let path = format!("{f}/{}", e.name());
                    if e.name().starts_with('.') {
                        continue;
                    }
                    if e.is_dir() {
                        folders.push(path);
                        continue;
                    }
                    let mut file = v.open_entry(&e).unwrap();
                    let mut b = vec![0; file.size() as usize];
                    v.read_exact_or_eof(&mut file, &mut b).await.unwrap();
                    kept.push((path, b));
                }
            }
        });
    }
    println!("{:?}", kept.iter().map(|k| (&k.0[..], k.1.len())).collect::<Vec<_>>());
    assert!(kept.len() >= 4);
    let mut r = Rng(9);
    for turn in 0..300 {
        let mut d = first.clone();
        for _ in 0..1 + r.below(3) {
            let (path, b) = &kept[r.below(kept.len())];
            add_files(&mut d, &[(path, &damage(&mut r, b))]);
        }
        let disk = shared(d);
        with_rig(&disk, &std::rc::Rc::new(Card::default()), |rig| {
            rig.run_ms(100);
            rig.music.play();
            rig.run_ms(300);
            for i in 0..12 {
                for list in [List::Songs, List::Albums, List::Artists, List::Genres] {
                    let _ = (rig.music.count(list), rig.music.line(list, i));
                    rig.run_ms(10);
                }
                let _ = rig.music.queued(i);
            }
            rig.music.play_playlist(0);
            rig.run_ms(100);
            rig.music.play_list(List::Songs, r.below(12), false);
            rig.run_ms(100);
            // Afterwards everything is well again.
            rig.music.set_scan(true);
            rig.run_ms(50);
            rig.until(60_000, |r| r.music.scan() == hand_music::Scan::Idle);
            rig.music.play_file("/Music/05.wav", true);
            rig.until(500, |r| r.track().title.as_str() == "05" && !r.track().paused);
            rig.until(500, |r| !r.sound().is_empty());
            assert!(rig.steps < 40_000, "turn {turn}: {} steps", rig.steps);
        });
    }
}
