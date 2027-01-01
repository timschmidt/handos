//! The words of a song: beside it and in its tags, page after page, and from
//! files that are wrong in every way.

mod common;

use common::*;
use hand_apps::services::{Lyrics, Player, PlayerKey};

fn id3(frames: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut b = Vec::new();
    for (id, body) in frames {
        b.extend_from_slice(*id);
        b.extend_from_slice(&(body.len() as u32).to_be_bytes());
        b.extend_from_slice(&[0, 0]);
        b.extend_from_slice(body);
    }
    let n = b.len() as u32;
    let mut f = b"ID3\x03\0\0".to_vec();
    f.extend([(n >> 21) as u8 & 0x7F, (n >> 14) as u8 & 0x7F, (n >> 7) as u8 & 0x7F, n as u8 & 0x7F]);
    f.extend(b);
    for _ in 0..400 {
        f.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        f.resize(f.len() + 413, 0);
    }
    f
}

fn utf16(s: &str, big: bool) -> Vec<u8> {
    let mut b = if big { vec![0xFE, 0xFF] } else { vec![0xFF, 0xFE] };
    for u in s.encode_utf16() {
        b.extend(if big { u.to_be_bytes() } else { u.to_le_bytes() });
    }
    b
}

fn stamp(ms: u32) -> String {
    format!("[{:02}:{:02}.{:02}]", ms / 60_000, ms / 1000 % 60, ms / 10 % 100)
}

fn song() -> Vec<u8> {
    wav(8000, &noise(1, 8000 * 60))
}

/// Plays a file and waits for its words.
fn words(rig: &mut Rig<'_>, path: &str) -> Lyrics {
    rig.music.play_path(path, true);
    let title = path.rsplit_once('/').unwrap().1.rsplit_once('.').unwrap().0;
    rig.until(5000, |r| r.track().title.as_str() == title);
    found(rig)
}

fn found(rig: &mut Rig<'_>) -> Lyrics {
    rig.until(20_000, |r| r.music.lyrics() != Lyrics::Looking);
    rig.run_ms(150);
    rig.music.lyrics()
}

fn lines(rig: &Rig<'_>) -> Vec<(u32, String)> {
    (0..).map_while(|i| rig.music.lyric(i)).map(|(t, s)| (t, s.to_string())).collect()
}

fn texts(rig: &Rig<'_>) -> Vec<String> {
    lines(rig).into_iter().map(|l| l.1).collect()
}

#[test]
fn beside_the_song() {
    let text = "\u{feff}[ti:x]\r\n[offset:+500]\r\n[00:10.50]Eins\r\n[00:20.50]<00:20.50>Zwölf <00:21.00>drei\r\n\
                [00:30.50][00:02.50]Wieder\r\n";
    let files = [
        ("/A/Song.wav", &song()[..]),
        ("/A/Other.lrc", b"[00:01.00]no\n"),
        ("/A/song.LRC", text.as_bytes()),
        ("/A/Bare.wav", &song()),
        ("/B/Alone.wav", &song()),
    ];
    let disk = shared(card_with(&files));
    with_rig(&disk, &Card::slow(), |rig| {
        assert_eq!(rig.music.lyrics(), Lyrics::None, "nothing plays");
        let Lyrics::Timed { at, lines: 4, next: None, before: false } = words(rig, "/A/Song.wav") else {
            panic!("{:?}", rig.music.lyrics())
        };
        assert!(at < 2000);
        let all = [(2000, "Wieder"), (10_000, "Eins"), (20_000, "Zwölf drei"), (30_000, "Wieder")];
        assert_eq!(lines(rig), all.map(|(t, s)| (t, s.to_string())));
        // In the middle of it the page begins with the line that is heard.
        rig.music.player_key(PlayerKey::Seek(25));
        rig.run_ms(500);
        rig.music.turn_lyrics(25_000);
        let Lyrics::Timed { at, lines: 2, next: None, before: true } = found(rig) else { panic!() };
        assert!((25_000..26_500).contains(&at), "{at}");
        assert_eq!(texts(rig), ["Zwölf drei", "Wieder"]);
        for path in ["/A/Bare.wav", "/B/Alone.wav"] {
            assert_eq!(words(rig, path), Lyrics::None, "{path}");
        }
        // Another song has its own.
        words(rig, "/A/Song.wav");
        assert_eq!(texts(rig).len(), 4);
    });
}

#[test]
fn a_long_text_page_by_page() {
    let text: String = (0..400).map(|i| format!("{}line number {i} of a very long song\n", stamp(i * 2000))).collect();
    let plain: String = (0..100).map(|i| format!("plain line {i} with a few more words\r\n")).collect();
    let plain = plain + "\r\n\r\n";
    let files = [
        ("/A/Song.wav", &song()[..]),
        ("/A/Song.lrc", text.as_bytes()),
        ("/A/Plain.wav", &song()),
        ("/A/Plain.lrc", plain.as_bytes()),
    ];
    let disk = shared(card_with(&files));
    with_rig(&disk, &Card::slow(), |rig| {
        words(rig, "/A/Song.wav");
        let mut from = 0;
        loop {
            let Lyrics::Timed { next, before, .. } = found(rig) else { panic!() };
            let all = lines(rig);
            assert_eq!(before, from > 0);
            let first = from / 2000;
            for (i, l) in all.iter().enumerate() {
                let n = first + i as u32;
                assert_eq!(*l, (n * 2000, format!("line number {n} of a very long song")));
            }
            let end = first + all.len() as u32;
            assert_eq!(next, (end < 400).then_some(end * 2000));
            let Some(next) = next else { break };
            assert!(all.len() > 20);
            from = next;
            rig.music.turn_lyrics(from);
            rig.run_ms(300);
        }
        assert_eq!(words(rig, "/A/Plain.wav"), Lyrics::Plain { first: 0, lines: texts(rig).len(), of: 100 });
        assert_eq!(texts(rig)[1], "plain line 1 with a few more words");
        for from in [20, 99, 500, 0] {
            rig.music.turn_lyrics(from);
            rig.run_ms(300);
            let first = from.min(99);
            assert_eq!(rig.music.lyrics(), Lyrics::Plain { first, lines: texts(rig).len(), of: 100 });
            assert_eq!(texts(rig)[0], format!("plain line {first} with a few more words"));
        }
    });
}

#[test]
fn in_the_tags() {
    let text = "Première\nZweite Zeile\n\nТретья\n";
    let mut picture = b"\0image/jpeg\0\x03\0".to_vec();
    picture.resize(200_000, 0x55);
    let uslt = |encoding: u8, name: Vec<u8>, body: Vec<u8>| {
        let end = if encoding == 1 { &[0u8, 0][..] } else { &[0] };
        let f = [&[encoding, b'e', b'n', b'g'][..], &name, end, &body].concat();
        id3(&[(b"APIC", picture.clone()), (b"USLT", f)])
    };
    let sylt = |unit: u8, words: &[(u32, &str)]| {
        let mut s = vec![3, b'e', b'n', b'g', unit, 1, 0];
        for (ms, w) in words {
            s.extend(w.as_bytes());
            s.push(0);
            s.extend(ms.to_be_bytes());
        }
        id3(&[(b"USLT", b"\x03eng\0plain".to_vec()), (b"SYLT", s)])
    };
    let sung = [(1000, "One "), (1500, "and"), (5000, "\ntwo "), (5500, "fo"), (5700, "ur"), (6000, "\nthree")];
    // In FLAC a comment, here with times in it.
    let c = format!("LYRICS={}eins\n{}zwei\n", stamp(1000), stamp(3000));
    let mut comment = [0u32.to_le_bytes(), 1u32.to_le_bytes(), (c.len() as u32).to_le_bytes()].concat();
    comment.extend(c.as_bytes());
    let mut flac = b"fLaC\0\0\0\x22\x10\0\x10\0\0\0\0\0\0\0\x0A\xC4\x42\xF0\0\0\xFF\xFF".to_vec();
    flac.resize(8 + 34, 0);
    flac.push(0x84);
    flac.extend(&(comment.len() as u32).to_be_bytes()[1..]);
    flac.extend(comment);
    flac.resize(90_000, 0);
    let files = [
        ("/T/a.mp3", uslt(1, utf16("d", false), utf16(text, false))),
        ("/T/b.mp3", uslt(1, utf16("d", true), utf16(text, true))),
        ("/T/c.mp3", uslt(3, b"d".to_vec(), text.as_bytes().to_vec())),
        ("/T/d.mp3", sylt(2, &sung)),
        ("/T/e.mp3", sylt(1, &sung)),
        ("/T/f.flac", flac),
    ];
    let files: Vec<_> = files.iter().map(|(p, b)| (*p, &b[..])).collect();
    let disk = shared(card_with(&files));
    with_rig(&disk, &Card::slow(), |rig| {
        // The songs are mostly silence: what counts are the tags.
        rig.music.set_repeat(hand_music::Repeat::One);
        for path in ["/T/a.mp3", "/T/b.mp3", "/T/c.mp3"] {
            assert_eq!(words(rig, path), Lyrics::Plain { first: 0, lines: 4, of: 4 }, "{path}");
            assert_eq!(texts(rig), ["Première", "Zweite Zeile", "", "Третья"], "{path}");
        }
        // Words that belong together are one line.
        words(rig, "/T/d.mp3");
        let all = [(1000, "One"), (1500, "and"), (5000, "two four"), (6000, "three")];
        assert_eq!(lines(rig), all.map(|(t, s)| (t, s.to_string())));
        words(rig, "/T/e.mp3");
        assert_eq!(texts(rig), ["plain"], "times in pieces of MPEG sound are not used");
        words(rig, "/T/f.flac");
        assert_eq!(lines(rig), [(1000, "eins".to_string()), (3000, "zwei".to_string())]);
    });
}

/// The search goes on beside the music: nobody waits for a large folder.
#[test]
fn a_large_folder_does_not_stop_the_sound() {
    let sound = noise(7, 44_100 * 8);
    let mut files: Vec<_> = (0..1500).map(|i| (format!("/A/none {i:04}.wav"), vec![0; 10])).collect();
    files.push(("/A/Song.wav".into(), wav(44_100, &sound)));
    files.push(("/A/Song.lrc".into(), b"[00:01.00]here\n".to_vec()));
    let files: Vec<_> = files.iter().map(|(p, b)| (&p[..], &b[..])).collect();
    let disk = shared(card_with(&files));
    with_rig(&disk, &Card::slow(), |rig| {
        rig.music.play_path("/A/Song.wav", true);
        rig.until(5000, |r| r.track().artist.is_empty() && r.track().length > 0);
        rig.longest = 0;
        found(rig);
        assert_eq!(texts(rig), ["here"]);
        assert!(rig.longest < 60_000, "{}", rig.longest);
        rig.run_ms(9000);
        assert_eq!(rig.music.starved(), 0);
        assert!(rig.sound() == sound);
    });
}

/// Whatever the bytes are, there is an end, and lines in the order of time.
#[test]
fn wrong_bytes() {
    let mut r = Rng(0x1234);
    let parts: [&[u8]; 14] = [
        b"[",
        b"]",
        b"00:01.00",
        b"[99:59.99]",
        b"<",
        b">",
        b"\n",
        b"\r",
        b"[offset:-99999999]",
        b"\0",
        b"abc ",
        &[0xFF, 0xFE],
        &[0xE2, 0x82],
        b"[00:00.00][00:00.00]",
    ];
    let mut files = Vec::new();
    for i in 0..120 {
        let mut b = Vec::new();
        while b.len() < [40, 700, 12_000, 40_000][i % 4] {
            b.extend_from_slice(parts[r.below(14)]);
        }
        if i % 7 == 0 {
            b.retain(|c| *c != b'\n' && *c != b'\r');
        }
        let frame = [&[(i % 4) as u8, b'e', b'n', b'g', 2, 0][..], &b].concat();
        files.push((format!("/H/{i}.mp3"), id3(&[(if i % 5 == 0 { b"SYLT" } else { b"USLT" }, frame)])));
        if i % 2 == 0 {
            files.push((format!("/H/{i}.lrc"), b));
        }
    }
    let files: Vec<_> = files.iter().map(|(p, b)| (&p[..], &b[..])).collect();
    let disk = shared(card_with(&files));
    with_rig(&disk, &std::rc::Rc::new(Card::default()), |rig| {
        let mut some = 0;
        for i in 0..120 {
            words(rig, &format!("/H/{i}.mp3"));
            for _ in 0..4 {
                rig.music.turn_lyrics(r.next() as u32 % 7_000_000);
                rig.run_ms(200);
                let all = lines(rig);
                assert!(all.windows(2).all(|w| w[0].0 <= w[1].0), "{i}");
                some += usize::from(!all.is_empty());
            }
        }
        assert!(some > 100, "{some}");
    });
}
