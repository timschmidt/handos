//! A card with ten thousand songs: how long it takes to go over it, what that
//! asks of the card, and that nobody hears it.

mod common;

use common::*;
use hand_apps::services::{Player, Shelf};
use hand_music::{List, Scan};

const ARTISTS: usize = 500;
const ALBUMS: usize = 2;
const SONGS: usize = 10;

fn frame(id: &str, text: &str) -> Vec<u8> {
    let mut v = id.as_bytes().to_vec();
    v.extend((text.len() as u32 + 1).to_be_bytes());
    v.extend([0, 0, 3]);
    v.extend(text.as_bytes());
    v
}

/// A small file with tags and the head of an MP3 frame.
fn song(artist: usize, album: usize, n: usize) -> Vec<u8> {
    let frames = [
        frame("TIT2", &title(artist, album, n)),
        frame("TPE1", &format!("Artist {artist:03}")),
        frame("TALB", &format!("Album {artist:03}-{album}")),
        frame("TRCK", &format!("{}", n + 1)),
        frame("TCON", ["Rock", "Jazz", "Folk"][artist % 3]),
    ]
    .concat();
    let mut v = b"ID3\x04\0\0".to_vec();
    let n = frames.len();
    v.extend([(n >> 21) as u8 & 127, (n >> 14) as u8 & 127, (n >> 7) as u8 & 127, n as u8 & 127]);
    v.extend(frames);
    v.extend([0xFF, 0xFB, 0x90, 0]);
    v.resize(4000, 0);
    v
}

fn title(artist: usize, album: usize, n: usize) -> String {
    format!("Song {:05}", (artist * ALBUMS + album) * SONGS + n)
}

fn big_card(artists: usize, extra: &[(&str, &[u8])]) -> hand_fs::host::SparseDisk {
    let mut files = Vec::new();
    for a in 0..artists {
        for b in 0..ALBUMS {
            for n in 0..SONGS {
                files.push((format!("/Music/Artist {a:03}/Album {b}/{:02} Song.mp3", n + 1), song(a, b, n)));
            }
        }
    }
    let mut list: Vec<_> = files.iter().map(|(n, f)| (&n[..], &f[..])).collect();
    list.extend(extra);
    card_with(&list)
}

fn looked(rig: &Rig<'_>) -> bool {
    rig.music.counts().is_some() && rig.music.scan() == Scan::Idle
}

#[test]
fn ten_thousand_songs() {
    let play = noise(3, 44_100 * 60);
    let disk = shared(big_card(ARTISTS, &[("/z.wav", &wav(44_100, &play))]));
    let card = Card::slow();
    let all = (ARTISTS * ALBUMS * SONGS + 1) as u32;
    with_rig(&disk, &card, |rig| {
        // Music plays from the first minute of it.
        rig.music.play_path("/z.wav", true);
        rig.run_ms(500);
        let (from, wrote, pc) = (rig.now(), card.writes.get(), std::time::Instant::now());
        let read = card.reads.get();
        assert_eq!(rig.music.count(List::Artists), None);
        rig.run_ms(20_000);
        assert!(matches!(rig.music.scan(), Scan::Looking(n) if n > 50), "{:?}", rig.music.scan());
        // It can be stopped, and goes on where it was.
        rig.music.set_scan(false);
        rig.run_ms(500);
        assert_eq!(rig.music.scan(), Scan::Stopped);
        let reads = card.reads.get();
        rig.run_ms(5000);
        assert!(card.reads.get() - reads < 3000);
        rig.music.set_scan(true);
        rig.until(3_600_000, |r| looked(r));
        let s = (rig.now() - from) / 1_000_000;
        println!(
            "{all} songs in {s} s of the card's time, {} MB read, {} MB written, {:.1} s here",
            (card.reads.get() - read) / 2048,
            (card.writes.get() - wrote) / 2048,
            pc.elapsed().as_secs_f32()
        );
        assert!(rig.sound() == play);
        assert_eq!((rig.music.starved(), rig.music.take_trouble()), (0, None));
        println!("the longest step: {} ms", rig.longest / 1000);
        // Others need the card too. All but a few steps take less than 20 ms;
        // the longest goes along the clusters of the library, which on this
        // card are small and therefore many.
        assert!(rig.longest < 50_000, "{}", rig.longest);
        assert_eq!(rig.music.counts().map(|c| (c[0], c[1])), Some((all, ARTISTS as u32 + 1)));

        // Any row of a list is there soon.
        let mut r = Rng(5);
        let (mut most, mut sum) = (0, 0);
        for i in 0..100 {
            let list = [List::Songs, List::Artists, List::Albums][i % 3];
            let from = rig.now();
            rig.until(2000, |r| r.music.count(list).is_some());
            let row = r.below(rig.music.count(list).unwrap() - 1);
            rig.until(2000, |r| r.music.line(list, row).is_some());
            let ms = (rig.now() - from) / 1000;
            (most, sum) = (most.max(ms), sum + ms);
        }
        println!("a row anywhere in a list: {} ms on average, {most} ms at most", sum / 100);
        assert!(most < 400);
        let l = rig.music.line(List::Songs, 0);
        assert_eq!(l, None);
        rig.until(1000, |r| r.music.line(List::Songs, 4321).is_some());
        let l = rig.music.line(List::Songs, 4321).unwrap();
        assert_eq!((l.title.as_str(), l.second.as_str(), l.opens), ("Song 04321", "Artist 216", None));

        // Down from an artist to a song.
        rig.until(1000, |r| r.music.line(List::Artists, 216).is_some());
        let artist = rig.music.line(List::Artists, 216).unwrap();
        assert_eq!((artist.title.as_str(), artist.count), ("Artist 216", 20));
        let albums = artist.opens.unwrap();
        rig.until(1000, |r| r.music.line(albums, 1).is_some());
        let album = rig.music.line(albums, 1).unwrap();
        assert_eq!((album.title.as_str(), album.count), ("Album 216-1", 10));
        let songs = album.opens.unwrap();
        rig.until(1000, |r| r.music.line(songs, 9).is_some());
        assert_eq!(rig.music.line(songs, 9).unwrap().title.as_str(), "Song 04339");

        // All songs from one of them on: more than the queue takes.
        rig.music.play_list(List::Songs, 9000, false);
        rig.until(4000, |r| r.music.queued(0).is_some() && r.track().of == 4096);
        let first = usize::from(rig.track().place);
        assert!(first > 100, "{first}");
    });
    // The next time nothing has changed.
    let card = Card::slow();
    with_rig(&disk, &card, |rig| {
        rig.until(1000, |r| r.music.counts().is_some());
        let (from, wrote) = (rig.now(), card.writes.get());
        assert_eq!(rig.music.count(List::Artists), None);
        rig.until(5000, |r| r.music.scan() != Scan::Idle);
        rig.until(600_000, |r| looked(r));
        println!("nothing new: {} s, {} sectors written", (rig.now() - from) / 1_000_000, card.writes.get() - wrote);
        assert_eq!(rig.music.counts().map(|c| c[0]), Some(all));
    });
}

#[test]
fn what_is_new_is_found() {
    let disk = shared(big_card(3, &[]));
    with_rig(&disk, &Card::slow(), |rig| {
        assert_eq!(rig.music.shelf(Shelf::Albums), None);
        rig.until(60_000, |r| looked(r));
        assert_eq!(rig.music.shelf(Shelf::Albums), Some(6));
        rig.until(1000, |r| r.music.shelf_row(Shelf::Albums, 5).is_some());
        let a = rig.music.shelf_row(Shelf::Albums, 5).unwrap();
        assert_eq!((a.title.as_str(), a.second.as_str(), a.count), ("Album 002-1", "Artist 002", 10));
        // The songs of it know what they belong to, as does what is above.
        let songs = a.opens.unwrap();
        rig.until(1000, |r| r.music.shelf(songs) == Some(10));
        assert_eq!(rig.music.shelf_name(songs).as_str(), "Album 002-1");
        rig.until(1000, |r| r.music.shelf_row(Shelf::Artists, 1).is_some());
        let albums = rig.music.shelf_row(Shelf::Artists, 1).unwrap().opens.unwrap();
        rig.until(1000, |r| r.music.shelf_row(albums, 1).is_some());
        assert_eq!(rig.music.shelf_name(albums).as_str(), "Artist 001");
        assert_eq!(rig.music.shelf_name(songs).as_str(), "Album 002-1");
        rig.until(1000, |r| r.music.shelf(Shelf::Albums) == Some(6));
        rig.music.play_shelf(Shelf::Albums, 1, false);
        // These files hold no sound, so that each is passed over at once: which
        // of them is seen here is a matter of milliseconds.
        rig.until(1000, |r| r.track().album.as_str() == "Album 000-1");
        assert_eq!(rig.track().artist.as_str(), "Artist 000");
        assert!(rig.track().title.starts_with("Song 0001"), "{:?}", rig.track());
    });
    add_files(&mut disk.borrow_mut(), &[("/Music/New/n.mp3", &song(7, 0, 0))]);
    with_rig(&disk, &Card::slow(), |rig| {
        rig.until(300, |r| r.music.shelf(Shelf::Albums) == Some(6));
        rig.until(60_000, |r| looked(r) && r.music.counts().is_some_and(|c| c[2] == 7));
        assert_eq!(rig.music.counts().map(|c| c[0]), Some(61));
    });
}

/// The power goes at many places while the library is made: afterwards there is
/// the old one or none, and it can be made anew.
#[test]
fn the_power_goes_while_it_looks() {
    let first = big_card(3, &[]);
    let card = Card::slow();
    let session = |disk: &std::rc::Rc<std::cell::RefCell<_>>, card: &std::rc::Rc<Card>| {
        with_rig(disk, card, |rig| {
            let _ = rig.music.count(List::Artists);
            rig.run_ms(100);
            rig.until(60_000, |r| looked(r) || r.music.scan() == Scan::Failed);
        });
    };
    session(&shared(first.clone()), &card);
    let all = card.writes.get();
    println!("{all} sectors are written");
    for cut in (0..all).step_by(all as usize / 60 + 1) {
        let disk = shared(first.clone());
        let card = Card::slow();
        card.writes_left.set(Some(cut));
        session(&disk, &card);
        with_rig(&disk, &Card::slow(), |rig| {
            rig.run_ms(200);
            assert!(rig.music.counts().is_none_or(|c| c[0] == 60), "after {cut} sectors");
            let _ = rig.music.count(List::Artists);
            rig.run_ms(200);
            rig.until(60_000, |r| looked(r));
            assert_eq!(rig.music.counts().map(|c| c[0]), Some(60), "after {cut} sectors");
        });
    }
}
