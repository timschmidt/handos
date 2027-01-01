//! Songs put into the playlists of the card, from a list and while they play.

mod common;

use common::*;
use hand_apps::services::Player;
use hand_fs::FsKind;
use hand_fs::host::{SparseDisk, blank, block_on};
use hand_music::{Complaint, List, Scan};
use std::cell::RefCell;
use std::rc::Rc;

const EVENING: &str = "/Playlists/Evening.m3u8";

/// Songs in folders of several depths, and a playlist without an end of line.
fn card(kind: FsKind) -> SparseDisk {
    let song = |i| wav(8000, &noise(i, 8000 * 20));
    let files = [
        ("/Top.wav", &song(1)[..]),
        ("/Music/Ann/First/a.wav", &song(2)),
        ("/Music/Ann/Second/b.wav", &song(3)),
        ("/Music/#1 Hits/c.wav", &song(4)),
        ("/Music/Old.m3u", b"Ann/First/a.wav\r\n"),
        (EVENING, b"#EXTM3U\n../Top.wav"),
    ];
    let sectors = if kind == FsKind::Fat16 { 65_536 } else { 600_000 };
    let mut disk = blank(kind, 8, sectors);
    add_files(&mut disk, &files);
    disk.freeze()
}

fn text(rig: &mut Rig<'_>, path: &str) -> Option<String> {
    block_on(async {
        let mut f = rig.volume.open(path, hand_fs::OpenMode::Read).await.ok()?;
        let mut b = vec![0; f.size() as usize];
        let n = rig.volume.read(&mut f, &mut b).await.unwrap();
        assert_eq!(n, b.len());
        Some(String::from_utf8(b).unwrap())
    })
}

/// The card as the device mounts it: everywhere can be written.
fn on<R>(disk: &Rc<RefCell<SparseDisk>>, card: &Rc<Card>, f: impl FnOnce(&mut Rig<'_>) -> R) -> R {
    with_rig(disk, card, |rig| {
        rig.volume.set_write_prefix(None);
        f(rig)
    })
}

/// Waits for what the player says.
#[track_caller]
fn said(rig: &mut Rig<'_>) -> (Complaint, String) {
    let mut t = None;
    rig.until(20_000, |r| {
        t = r.music.take_trouble();
        t.is_some()
    });
    t.map(|t| (t.what, t.name.to_string())).unwrap()
}

/// Until it is known how long the song is.
#[track_caller]
fn play(rig: &mut Rig<'_>, path: &str, title: &str) {
    rig.music.play_path(path, true);
    rig.until(3000, |r| r.track().title.as_str() == title && r.track().length > 0);
}

/// The place of a playlist.
fn list(rig: &mut Rig<'_>, name: &str) -> Option<usize> {
    _ = rig.music.playlists();
    rig.run_ms(1000);
    (0..rig.music.playlists()).find(|i| rig.music.playlist(*i).as_deref() == Some(name))
}

fn songs(rig: &mut Rig<'_>, playlist: &str) -> Vec<String> {
    let i = list(rig, playlist).expect(playlist);
    rig.music.play_playlist(i);
    rig.run_ms(1000);
    (0..usize::from(rig.track().of))
        .map(|i| {
            rig.until(1000, |r| r.music.queued(i).is_some());
            rig.music.queued(i).unwrap().to_string()
        })
        .collect()
}

#[test]
fn from_a_list_and_while_it_plays() {
    for kind in [FsKind::Fat16, FsKind::Fat32, FsKind::ExFat] {
        let disk = shared(card(kind));
        on(&disk, &Card::slow(), |rig| {
            let evening = list(rig, "Evening").unwrap();
            rig.until(200_000, |r| r.music.counts().is_some() && r.music.scan() == Scan::Idle);
            rig.until(1000, |r| r.music.count(List::Songs) == Some(4));
            // Sorted by title: a, b, c, Top.
            for row in [1, 2, 3] {
                rig.music.pick(Some((List::Songs, row)));
                rig.music.add_to_playlist(Some(evening));
                assert_eq!(said(rig), (Complaint::Added, "Evening".into()), "{kind:?}");
            }
            let want = "#EXTM3U\n../Top.wav\n#EXTINF:20,b\n../Music/Ann/Second/b.wav\n\
                        #EXTINF:20,c\n../Music/#1 Hits/c.wav\n#EXTINF:20,Top\n../Top.wav\n";
            assert_eq!(text(rig, EVENING).as_deref(), Some(want), "{kind:?}");

            // What plays, into a list in another folder. The song is the one
            // of the moment when it was chosen.
            play(rig, "/Music/Ann/First/a.wav", "a");
            rig.music.pick(None);
            rig.run_ms(100);
            play(rig, "/Top.wav", "Top");
            let old = list(rig, "Old");
            rig.music.add_to_playlist(old);
            assert_eq!(said(rig), (Complaint::Added, "Old".into()));
            let want = "Ann/First/a.wav\r\n#EXTINF:20,a\nAnn/First/a.wav\n";
            assert_eq!(text(rig, "/Music/Old.m3u").as_deref(), Some(want));

            // Two new lists; the second song is none of the library's folders.
            for name in ["Playlist 1", "Playlist 2"] {
                rig.music.pick(None);
                rig.music.add_to_playlist(None);
                assert_eq!(said(rig), (Complaint::Added, name.into()));
                let have = text(rig, &format!("/Playlists/{name}.m3u8"));
                assert_eq!(have.as_deref(), Some("#EXTM3U\n#EXTINF:20,Top\n../Top.wav\n"));
            }
            assert_eq!(songs(rig, "Evening"), ["Top", "b", "c", "Top"], "{kind:?}");
            assert_eq!(songs(rig, "Playlist 2"), ["Top"]);
        });
    }
}

/// The card has no folder for playlists yet.
#[test]
fn the_first_playlist_of_a_card() {
    let disk = shared(card_with(&[("/In/a.wav", &wav(8000, &noise(1, 80_000)))]));
    on(&disk, &Card::slow(), |rig| {
        play(rig, "/In/a.wav", "a");
        rig.music.pick(None);
        rig.music.add_to_playlist(None);
        assert_eq!(said(rig), (Complaint::Added, "Playlist 1".into()));
        assert_eq!(songs(rig, "Playlist 1"), ["a"]);
    });
}

#[test]
fn what_cannot_be_added() {
    let disk = shared(card(FsKind::Fat32));
    on(&disk, &Card::slow(), |rig| {
        let evening = list(rig, "Evening");
        // Nothing plays.
        rig.music.pick(None);
        rig.music.add_to_playlist(evening);
        assert_eq!(said(rig).0, Complaint::Gone);
        // The song is deleted before the list is chosen, and the list after.
        play(rig, "/Music/Ann/First/a.wav", "a");
        rig.music.pick(None);
        rig.run_ms(100);
        block_on(rig.volume.remove("/Music/Ann/First/a.wav")).unwrap();
        rig.music.add_to_playlist(evening);
        assert_eq!(said(rig).0, Complaint::Gone);
        assert_eq!(text(rig, EVENING).as_deref(), Some("#EXTM3U\n../Top.wav"));
        play(rig, "/Top.wav", "Top");
        block_on(rig.volume.remove(EVENING)).unwrap();
        rig.music.pick(None);
        rig.music.add_to_playlist(evening);
        assert_eq!(said(rig).0, Complaint::Gone);
        assert_eq!(text(rig, EVENING), None, "a list that was deleted does not come back");
    });
    with_opts(&disk, &Card::slow(), true, |rig| {
        play(rig, "/Top.wav", "Top");
        rig.music.pick(None);
        rig.music.add_to_playlist(None);
        assert_eq!(said(rig).0, Complaint::NotWritten);
    });
}

/// A list of some sectors, or a new one, and the power cut after each sector
/// that is written: the list is the old one or the new one.
#[test]
fn a_cut_leaves_the_old_list_or_the_new_one() {
    for kind in [FsKind::Fat16, FsKind::Fat32, FsKind::ExFat] {
        // So long that the new lines go over the end of a cluster.
        let long = "#EXTM3U\n".to_string() + &"../Top.wav\n".repeat(371);
        assert!(long.len() < 4096 && long.len() > 4070);
        let mut first = card(kind);
        add_files(&mut first, &[("/Playlists/Long.m3u8", long.as_bytes())]);
        let first = first.freeze();
        for name in ["Long", "Playlist 1"] {
            let session = |disk: &Rc<RefCell<SparseDisk>>, card: &Rc<Card>| {
                on(disk, card, |rig| {
                    let to = list(rig, name);
                    play(rig, "/Top.wav", "Top");
                    rig.music.pick(None);
                    rig.run_ms(300);
                    let before = card.writes.get();
                    rig.music.add_to_playlist(to);
                    (said(rig).0, before)
                })
            };
            // No library is made: only these writes are looked at.
            let card = Card::slow();
            let (how, from) = session(&shared(first.clone()), &card);
            assert_eq!(how, Complaint::Added);
            let (mut old, mut new) = (0, 0);
            let added = "#EXTINF:20,Top\n../Top.wav\n";
            let to = card.writes.get();
            for cut in from..=to {
                let disk = shared(first.clone());
                let card = Card::slow();
                card.writes_left.set(Some(cut));
                session(&disk, &card);
                with_rig(&disk, &Card::slow(), |rig| {
                    let have = text(rig, &format!("/Playlists/{name}.m3u8"));
                    let was = (name == "Long").then_some(&long[..]);
                    if have.as_deref() == was || was.is_none() && have.as_deref() == Some("") {
                        old += 1;
                    } else {
                        let want = was.unwrap_or("#EXTM3U\n").to_string() + added;
                        assert!(have == Some(want), "{kind:?} {name}: {cut} of {from}..{to}");
                        new += 1;
                    }
                });
            }
            println!("{kind:?} {name}: {from}..{to}, old {old}, new {new}");
            assert!(old > 0 && new > 0, "{kind:?} {name}: old {old}, new {new}");
        }
    }
}
