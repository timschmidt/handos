//! Small texts on the card that other programs or people may have written: playlists, what the trash knows about its
//! things, and the marks of a recording.
use crate::Target;
use disk::{at, on, owners, put, settle, state, with};
use hand_apps::services::{Files, Player, Recorder};
use hand_fs::host::SparseDisk;
use hand_fs::{FsKind, OpenMode};
use hand_system::Work;
use hand_system::dictaphone::{Dictaphone, Takes};
use hand_system::listing::NextList;
use std::cell::RefCell;
use std::rc::Rc;

#[path = "../../hand-system/tests/disk/mod.rs"]
mod disk;
#[path = "../../hand-music/tests/common/mod.rs"]
mod music;

pub fn targets() -> Vec<Target> {
    vec![
        Target {
            name: "card-playlist",
            samples: playlists,
            most: 8 << 10,
            words: &[
                b"#EXTM3U\r\n",
                b"#EXTINF:1,",
                b"\xef\xbb\xbf",
                b"../",
                b"..\\",
                b"E:\\",
                b"/",
                b"\r\n",
                b"\n/Music/a.wav\n",
                b"\xe4",
            ],
            run: playlist,
        },
        Target {
            name: "card-trash",
            samples: notes,
            most: 2 << 10,
            words: &[b"HandOS trash 1\n", b"/", b"/..", b"/.handos/", b"\n", b"2026-12-24 10:41", b"\0", b":"],
            run: trash,
        },
        Target {
            name: "card-marks",
            samples: || vec![b"0:07\n1:30\n12:00:01\n".into(), b"0:07".into(), b"1:00\n".repeat(99)],
            most: 2 << 10,
            words: &[b"\n", b":", b"0:00\n"],
            run: marks,
        },
    ]
}

fn playlists() -> Vec<Vec<u8>> {
    vec![
        b"#EXTM3U\r\n#EXTINF:1,A song\r\n..\\Music\\b.wav\r\n/Music/a.wav\r\nnot there.wav\r\nE:\\Music\\b.wav".into(),
        b"\xef\xbb\xbf../Music/a.wav\n../Music/./a.wav\n../../../Music/b.wav\n".into(),
        b"../Music/M\xe4rz.wav\n".into(),
        [b"../Music/a.wav\n".repeat(200), vec![b'x'; 3000], b"\n../Music/b.wav\n".into()].concat(),
    ]
}

/// The songs that a playlist names are played, and nothing else; it never stands still.
fn playlist(data: &[u8]) {
    thread_local! {
        static SONGS: SparseDisk = {
            let of = |i| music::wav(8000, &music::noise(i, 400));
            music::card_with(&[("/Music/a.wav", &of(1)), ("/Music/b.wav", &of(2)), ("/Music/M\u{e4}rz.wav", &of(3))])
        };
    }
    let mut disk = SONGS.with(Clone::clone);
    music::add_files(&mut disk, &[("/Playlists/a.m3u", data)]);
    music::with_rig(&Rc::new(RefCell::new(disk)), &Rc::new(music::Card::default()), |rig| {
        rig.until(1000, |r| r.music.playlists() == 1);
        rig.music.play_playlist(0);
        rig.run_ms(300);
        let track = rig.music.track();
        // No line is shorter than that of `a.wav`, and each gives one song at most.
        assert!(track.is_none_or(|t| usize::from(t.of) <= data.len() / 5 + 1));
    });
}

// -- The trash

const THING: &[u8] = b"a thing";

fn notes() -> Vec<Vec<u8>> {
    [
        "HandOS trash 1\n/Walks/Pier.txt\n2026-12-24 10:41\n",
        "HandOS trash 1\n/Gone/too/Pier.txt\n2026-12-01 00:00\n",
        "HandOS trash 1\n/keep.txt\n",
        "HandOS trash 1\n/Pier.txt\n2020-01-01 23:59\n",
    ]
    .map(Into::into)
    .into()
}

/// Whatever the text beside it says, the thing comes back whole, to a place for the owner's files, and over nothing.
fn trash(data: &[u8]) {
    thread_local! {
        static CARD: SparseDisk = disk::card((FsKind::Fat16, 2, 8));
    }
    let base = CARD.with(Clone::clone);
    let ((), d) = on(&base, None, async |v| {
        for f in ["/.handos", "/.handos/trash", "/.handos/trash/12"] {
            v.create_dir(f).await.expect("room");
        }
        put(v, "/.handos/trash/12/Pier.txt", THING).await;
        put(v, "/.handos/trash/12.was", data).await;
    });
    let before = owners(&state(&d.inner));
    let (back, after) = with(&d.inner, None, at(disk::TODAY), async |f, v| {
        let Some(thing) = f.trash().get(0) else { return false };
        assert!(f.restore_file(thing.id));
        settle(f, v, at(disk::TODAY)).await;
        true
    });
    let all = state(&after.inner);
    let now = owners(&all);
    // What was there is as it was.
    assert!(before.iter().all(|(k, v)| now.get(k) == Some(v)));
    let new: Vec<_> = now.iter().filter(|(k, v)| v.is_some() && !before.contains_key(*k)).collect();
    if back {
        assert!(new.len() == 1 && new[0].1.as_deref() == Some(THING), "{new:?}");
    } else {
        // It was too old, and is gone for good; only a time that can be read says so.
        assert!(new.is_empty());
        assert!(!all.values().flatten().any(|b| b == THING) && data.windows(5).any(|w| w[4] == b'-'), "lost");
    }
}

// -- Recordings

fn marks(data: &[u8]) {
    thread_local! {
        static CARD: SparseDisk = {
            let ((), d) = on(&disk::card((FsKind::Fat16, 2, 8)), None, async |v| {
                v.create_dir("/Recordings").await.expect("room");
                put(v, "/Recordings/REC-20261224-104100.wav", &music::wav(8000, &music::noise(1, 16_000))).await;
            });
            d.inner.freeze()
        };
    }
    on(&CARD.with(Clone::clone), None, async |v| {
        let mut f = v.open("/Recordings/REC-20261224-104100.marks.txt", OpenMode::CreateNew).await.expect("room");
        _ = v.write(&mut f, data).await;
        v.close(f).await.expect("room");
        let (mut takes, mut slots, mut next) = (Box::new(Takes::new()), disk::slots(), NextList::new());
        next.set_slots(&mut slots);
        let mut d = Dictaphone::new(&mut takes, "Recording");
        d.set_card(true);
        d.look_for_takes();
        for _ in 0..1000 {
            if d.step(v, &mut next).await == Work::Idle {
                break;
            }
        }
        let t = d.take(0).expect("the recording");
        assert!(t.seconds == 2 && usize::from(t.marks) <= data.len(), "{t:?}");
    });
}
