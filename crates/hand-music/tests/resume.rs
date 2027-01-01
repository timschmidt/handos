//! After a restart the music is where it was: also after the power went in
//! the middle of a write, and after somebody changed the card elsewhere.

mod common;

use common::*;
use hand_apps::services::{Again, Player, PlayerKey};
use hand_fs::host::{SparseDisk, block_on};

const RATE: u32 = 16_000;

fn card() -> (SparseDisk, Vec<Vec<[i16; 2]>>) {
    let songs: Vec<_> = (0..5).map(|i| noise(i, RATE as usize * 100)).collect();
    let names: Vec<_> = (0..5).map(|i| format!("/Music/{i}.wav")).collect();
    let files: Vec<_> = songs.iter().map(|s| wav(RATE, s)).collect();
    let list: Vec<_> = names.iter().zip(&files).map(|(n, f)| (&n[..], &f[..])).collect();
    (card_with(&list), songs)
}

#[test]
fn it_goes_on_where_it_was() {
    let (disk, songs) = card();
    let disk = shared(disk);
    with_rig(&disk, &Card::slow(), |rig| {
        rig.music.play_path("/Music/1.wav", false);
        rig.run_ms(300);
        rig.music.player_key(PlayerKey::Next);
        rig.run_ms(300);
        rig.music.player_key(PlayerKey::Seek(40));
        rig.music.player_key(PlayerKey::Repeat);
        rig.run_ms(2000);
        hand_fs::host::block_on(rig.reader.keep(&mut rig.volume));
    });
    with_rig(&disk, &Card::slow(), |rig| {
        rig.run_ms(300);
        let t = rig.track();
        assert_eq!((t.title.as_str(), t.place, t.of, t.length), ("2", 3, 5, 100));
        assert!(t.paused && t.again == Again::All && (41..=42).contains(&t.at), "{}", t.at);
        assert!(rig.sound().is_empty());
        assert_eq!(rig.music.take_trouble(), None);
        rig.music.player_key(PlayerKey::Toggle);
        rig.run_ms(1000);
        let sound = rig.sound();
        let part = &sound[2000..2100];
        let at = songs[2].windows(100).position(|w| w == part).expect("the third song") / RATE as usize;
        assert!((41..=42).contains(&at));
        rig.until(1000, |r| r.music.queued(4).is_some());
        assert_eq!(rig.music.queued(0).as_deref(), Some("0"));
    });
}

/// The power goes after each number of sectors that a session writes.
#[test]
fn the_power_goes_in_any_write() {
    let (disk, _) = card();
    let first = shared(disk);
    with_rig(&first, &Card::slow(), |rig| {
        rig.music.play_path("/Music/1.wav", false);
        rig.run_ms(500);
        hand_fs::host::block_on(rig.reader.keep(&mut rig.volume));
    });
    let first = std::rc::Rc::unwrap_or_clone(first).into_inner().freeze();
    let session = |disk: &std::rc::Rc<std::cell::RefCell<SparseDisk>>, card: &std::rc::Rc<Card>| {
        with_rig(disk, card, |rig| {
            rig.run_ms(200);
            rig.music.play_queued(3);
            rig.run_ms(500);
            rig.music.move_queued(4, true);
            rig.music.remove_queued(4);
            rig.run_ms(500);
            hand_fs::host::block_on(rig.reader.keep(&mut rig.volume));
        });
    };
    let card = Card::slow();
    session(&shared(first.clone()), &card);
    let all = card.writes.get();
    println!("{all} sectors are written");
    assert!((5..200).contains(&all));
    let (mut old, mut new, mut none) = (0, 0, 0);
    for cut in 0..=all {
        let disk = shared(first.clone());
        let card = Card::slow();
        card.writes_left.set(Some(cut));
        session(&disk, &card);
        with_rig(&disk, &Card::slow(), |rig| {
            rig.run_ms(300);
            let t = rig.track();
            match (t.title.as_str(), t.of) {
                ("1", _) => old += 1,
                ("3", _) => new += 1,
                ("", _) => none += 1,
                other => panic!("after {cut} sectors: {other:?}"),
            }
            // Whatever is left, it plays, and the next session is as good.
            if !t.title.is_empty() {
                rig.music.play();
                rig.run_ms(500);
                assert!(!rig.track().paused && !rig.sound().is_empty(), "after {cut} sectors");
            }
            rig.music.play_path("/Music/0.wav", false);
            rig.run_ms(400);
            assert_eq!(rig.track().title.as_str(), "0");
        });
    }
    println!("old place: {old}, new place: {new}, none: {none}");
    assert!(old > 0 && new > 0);
    assert_eq!(none, 0);
}

#[test]
fn another_file_is_in_its_place() {
    let (disk, _) = card();
    let disk = shared(disk);
    with_rig(&disk, &Card::slow(), |rig| {
        rig.music.play_path("/Music/1.wav", false);
        rig.run_ms(500);
        hand_fs::host::block_on(rig.reader.keep(&mut rig.volume));
    });
    // On the PC the song is deleted, and another takes its place.
    {
        let mut d = disk.borrow_mut();
        let mut cache = vec![hand_fs::CacheSlot::EMPTY; 8];
        let opts = hand_fs::MountOptions { read_only: false, write_prefix: None, partition: None };
        hand_fs::host::block_on(async {
            let mut v = hand_fs::Volume::mount(&mut *d, &mut cache, opts).await.unwrap();
            v.remove("/Music/1.wav").await.unwrap();
        });
        add_files(&mut d, &[("/Music/x.wav", &wav(RATE, &noise(77, 50_000)))]);
    }
    with_rig(&disk, &Card::slow(), |rig| {
        rig.run_ms(500);
        assert!(rig.track().title.is_empty() && rig.music.take_trouble().is_none());
        rig.music.play();
        rig.run_ms(500);
        assert!(rig.sound().is_empty());
    });
}

#[test]
fn a_card_that_takes_no_writes() {
    let (disk, songs) = card();
    let disk = shared(disk);
    let card = Card::slow();
    with_opts(&disk, &card, true, |rig| {
        rig.music.play_path("/Music/1.wav", false);
        rig.run_ms(3000);
        assert!(rig.sound() == songs[1][..rig.sound().len()]);
        rig.music.set_scan(true);
        rig.run_ms(500);
        assert_eq!(rig.music.scan(), hand_music::Scan::Failed);
        assert_eq!((card.writes.get(), rig.music.take_trouble()), (0, None));
    });
}

#[test]
fn the_card_is_taken_out_and_put_back() {
    let (disk, songs) = card();
    let disk = shared(disk);
    with_rig(&disk, &Card::slow(), |rig| {
        rig.music.play_path("/Music/1.wav", false);
        rig.run_ms(2000);
        rig.reader.set_card(false);
        let before = rig.heard[1].1.len();
        rig.run_ms(500);
        assert!(rig.heard[1].1[before + 1000..].iter().all(|f| *f == [0; 2]));
        assert!(rig.track().title.is_empty());
        rig.reader.set_card(true);
        rig.run_ms(500);
        // Without a proper farewell it is the place of the last save.
        assert_eq!((rig.track().title.as_str(), rig.track().paused), ("1", true));
        rig.music.play();
        rig.run_ms(1000);
        let end = rig.sound();
        let part = &end[end.len() - 300..][..100];
        assert!(songs[1].windows(100).any(|w| w == part));
    });
}

/// Makes the clusters of `path` lead back to its beginning after its first 400 KB.
fn bend(disk: &mut SparseDisk, path: &str) {
    let (first, second) = {
        let mut cache = vec![hand_fs::CacheSlot::EMPTY; 8];
        let mut vol =
            block_on(hand_fs::Volume::mount(&mut *disk, &mut cache, hand_fs::MountOptions::default())).unwrap();
        let f = block_on(vol.open(path, hand_fs::OpenMode::Read)).unwrap();
        (f.first_cluster(), f.first_cluster() + 100)
    };
    let boot = disk.sector(0);
    let reserved = u32::from(u16::from_le_bytes([boot[14], boot[15]]));
    let fat = u32::from_le_bytes([boot[36], boot[37], boot[38], boot[39]]);
    for table in 0..2 {
        let (lba, at) = (reserved + table * fat + second / 128, second as usize % 128 * 4);
        let mut s = disk.sector(lba);
        assert_eq!(s[at..at + 4], (second + 1).to_le_bytes());
        s[at..at + 4].copy_from_slice(&(first + 10).to_le_bytes());
        disk.set_sector(lba, &s);
    }
}

#[test]
fn a_song_that_is_a_circle_is_not_begun_at_each_start() {
    let (disk, _) = card();
    let disk = shared(disk);
    with_rig(&disk, &Card::slow(), |rig| {
        rig.music.play_path("/Music/1.wav", false);
        rig.run_ms(300);
        rig.music.player_key(PlayerKey::Seek(80));
        rig.run_ms(2000);
        block_on(rig.reader.keep(&mut rig.volume));
    });
    bend(&mut disk.borrow_mut(), "/Music/1.wav");
    let mut troubles = Vec::new();
    for start in 0..3 {
        let card = Card::slow();
        with_rig(&disk, &card, |rig| {
            rig.run_ms(5000);
            let t = rig.track();
            let trouble = rig.music.take_trouble();
            println!("{start}: {t:?} {trouble:?} {} reads, a step {} us", card.reads.get(), rig.longest);
            assert!(rig.longest < 100_000 && card.reads.get() < 1500);
            troubles.push(trouble);
            if start == 2 {
                // The others play.
                rig.music.play_path("/Music/2.wav", true);
                rig.run_ms(1000);
                assert!(!rig.sound().is_empty() && rig.track().title.as_str() == "2");
            }
        });
    }
    // Said once, although nobody has touched anything.
    assert!(troubles[0].is_some() && troubles[1..].iter().all(Option::is_none), "{troubles:?}");
}

/// A card with `n` songs, of which one is long enough to stay in.
fn many(n: u32) -> SparseDisk {
    let (short, long) = (wav(RATE, &noise(1, 40)), wav(RATE, &noise(2, RATE as usize * 60)));
    let names: Vec<_> = (0..n).map(|i| format!("/Music/{i:04}.wav")).collect();
    let list: Vec<_> =
        names.iter().map(|n| (&n[..], if n.contains("0005") { &long[..] } else { &short[..] })).collect();
    card_with(&list)
}

/// The list was emptied before it was written anew, in several steps if it is
/// a long one: the power gone in between left the song alone.
#[test]
fn a_long_queue_outlasts_a_cut_in_any_write() {
    const SONGS: u32 = 1100;
    let first = shared(many(SONGS));
    with_rig(&first, &Card::slow(), |rig| {
        rig.music.play_path("/Music/0005.wav", false);
        rig.until(20_000, |r| r.track().of == SONGS as u16);
        rig.run_ms(500);
        block_on(rig.reader.keep(&mut rig.volume));
    });
    let first = std::rc::Rc::unwrap_or_clone(first).into_inner().freeze();
    let session = |disk: &std::rc::Rc<std::cell::RefCell<SparseDisk>>, card: &std::rc::Rc<Card>| {
        with_rig(disk, card, |rig| {
            rig.run_ms(200);
            rig.music.remove_queued(700);
            rig.run_ms(300);
            block_on(rig.reader.keep(&mut rig.volume));
        });
    };
    let card = Card::slow();
    session(&shared(first.clone()), &card);
    let all = card.writes.get();
    let (mut old, mut new) = (0, 0);
    for cut in 0..=all {
        let disk = shared(first.clone());
        let card = Card::slow();
        card.writes_left.set(Some(cut));
        session(&disk, &card);
        with_rig(&disk, &Card::slow(), |rig| {
            rig.run_ms(300);
            let t = rig.track();
            assert_eq!((t.title.as_str(), t.place), ("0005", 6), "after {cut} of {all} sectors: {t:?}");
            match u32::from(t.of) {
                SONGS => old += 1,
                n if n == SONGS - 1 => new += 1,
                n => panic!("after {cut} of {all} sectors: {n} songs"),
            }
        });
    }
    println!("{all} sectors, the old queue {old} times, the new one {new}");
    assert!(old > 0 && new > 0);
}

/// A song of the queue is deleted, and a new file takes its place in the
/// folder. That one is none of the queue's, also after a restart.
#[test]
fn a_new_file_is_not_played_for_a_deleted_one() {
    let (disk, songs) = card();
    let disk = shared(disk);
    let other = noise(77, 50_000);
    let change = || {
        let mut d = disk.borrow_mut();
        let mut cache = vec![hand_fs::CacheSlot::EMPTY; 8];
        let opts = hand_fs::MountOptions { read_only: false, write_prefix: None, partition: None };
        block_on(async {
            let mut v = hand_fs::Volume::mount(&mut *d, &mut cache, opts).await.unwrap();
            v.remove("/Music/2.wav").await.unwrap();
        });
        add_files(&mut d, &[("/Music/x.wav", &wav(RATE, &other))]);
    };
    with_rig(&disk, &Card::slow(), |rig| {
        rig.music.play_path("/Music/1.wav", false);
        rig.run_ms(500);
        block_on(rig.reader.keep(&mut rig.volume));
    });
    change();
    for _ in 0..2 {
        with_rig(&disk, &Card::slow(), |rig| {
            rig.run_ms(500);
            assert_eq!((rig.track().title.as_str(), rig.track().of), ("1", 5));
            rig.music.play();
            rig.run_ms(200);
            rig.music.player_key(PlayerKey::Next);
            rig.run_ms(1000);
            assert_eq!(rig.track().title.as_str(), "3", "{:?}", rig.music.take_trouble());
            assert!(rig.music.take_trouble().is_some());
            let sound = rig.sound();
            let part = &sound[sound.len() - 300..][..100];
            assert!(songs[3].windows(100).any(|w| w == part));
            rig.music.play_queued(1);
            rig.run_ms(500);
            block_on(rig.reader.keep(&mut rig.volume));
        });
    }
}
