//! Every codec against ffmpeg: the same file through the whole way to the
//! converter, and through ffmpeg.

mod common;

use common::*;
use hand_testkit::tools::tool;
use std::path::Path;

fn ffmpeg(dir: &Path, args: &[&str]) {
    let o = tool("ffmpeg").current_dir(dir).args(["-v", "error", "-y"]).args(args).output().expect("start ffmpeg");
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

/// `file` as ffmpeg decodes it, at `rate`.
fn reference(dir: &Path, file: &str, rate: u32) -> Vec<[i16; 2]> {
    let rate = rate.to_string();
    // Its own Opus decoder is another one than the reference of the format, and
    // it makes stereo from mono quieter than it was.
    let decoder: &[&str] = if file.ends_with("opus") { &["-c:a", "libopus"] } else { &[] };
    let mono: &[&str] = if file.starts_with("mono") { &["-af", "pan=stereo|c0=c0|c1=c0"] } else { &[] };
    let out = ["-f", "s16le", "-ac", "2", "-ar", &rate, "-dither_method", "none", "ref.raw"];
    ffmpeg(dir, &[decoder, &["-i", file], mono, &out].concat());
    let b = std::fs::read(dir.join("ref.raw")).unwrap();
    let frame = |f: &[u8; 4]| [i16::from_le_bytes([f[0], f[1]]), i16::from_le_bytes([f[2], f[3]])];
    b.as_chunks().0.iter().map(frame).collect()
}

/// Distance of two sounds: of the loudness of `b`, in dB, and at most.
fn distance(a: &[[i16; 2]], b: &[[i16; 2]]) -> (f64, i32) {
    let (mut power, mut error, mut most) = (0., 0., 0);
    for (x, y) in a.iter().flatten().zip(b.iter().flatten()) {
        let d = i32::from(*x) - i32::from(*y);
        power += f64::from(*y).powi(2);
        error += f64::from(d).powi(2);
        most = most.max(d.abs());
    }
    (10. * (error.max(1e-9) / power.max(1e-9)).log10(), most)
}

/// Plays these files after each other; what was heard, and at which rate.
fn play(files: &[(&str, Vec<u8>)], ms: u64) -> (Vec<[i16; 2]>, u32) {
    let list: Vec<_> = files.iter().map(|(n, f)| (*n, &f[..])).collect();
    let disk = shared(card_with(&list));
    with_rig(&disk, &Card::slow(), |rig| {
        rig.music.play_path(files[0].0, false);
        rig.run_ms(ms);
        assert_eq!((rig.music.take_trouble(), rig.music.starved()), (None, 0), "{}", files[0].0);
        assert!(rig.track().paused, "{} is not over", files[0].0);
        (rig.sound(), rig.rate)
    })
}

/// The best match of the two near their beginning.
fn align(a: &[[i16; 2]], b: &[[i16; 2]], most: usize) -> (usize, usize) {
    let score = |i: usize, j: usize| distance(&a[i..][..4000], &b[j..][..4000]).0;
    let left = (0..most).map(|k| (k, 0));
    let right = (0..most).map(|k| (0, k));
    left.chain(right).min_by(|x, y| score(x.0, x.1).total_cmp(&score(y.0, y.1))).unwrap()
}

#[test]
#[cfg_attr(not(feature = "tools"), ignore = "needs ffmpeg: --features tools")]
fn every_codec_like_ffmpeg() {
    let dir = hand_testkit::Scratch::new("codecs");
    // Name, rate of the file, what the encoder is told, and how near it must be.
    // Of 24 bits ours are rounded to 16 and those of ffmpeg cut off.
    let table: &[(&str, u32, &[&str], f64)] = &[
        ("s16.flac", 44_100, &["-c:a", "flac"], -200.),
        ("s24.flac", 48_000, &["-c:a", "flac", "-sample_fmt", "s32"], -75.),
        ("s24.wav", 44_100, &["-c:a", "pcm_s24le"], -75.),
        ("f32.wav", 44_100, &["-c:a", "pcm_f32le"], -75.),
        ("u8.wav", 44_100, &["-c:a", "pcm_u8"], -200.),
        ("mulaw.wav", 32_000, &["-c:a", "pcm_mulaw"], -200.),
        ("adpcm.wav", 44_100, &["-c:a", "adpcm_ima_wav"], -200.),
        ("cbr128.mp3", 44_100, &["-c:a", "libmp3lame", "-b:a", "128k"], -70.),
        ("cbr320.mp3", 48_000, &["-c:a", "libmp3lame", "-b:a", "320k"], -70.),
        ("vbr.mp3", 32_000, &["-c:a", "libmp3lame", "-q:a", "2"], -70.),
        ("mono.mp3", 44_100, &["-c:a", "libmp3lame", "-ac", "1"], -70.),
        ("q5.ogg", 44_100, &["-c:a", "libvorbis", "-q:a", "5"], -70.),
        ("q9.ogg", 48_000, &["-c:a", "libvorbis", "-q:a", "9"], -70.),
        ("music.opus", 48_000, &["-c:a", "libopus", "-b:a", "128k"], -40.),
        ("speech.opus", 48_000, &["-c:a", "libopus", "-b:a", "24k", "-application", "voip"], -35.),
        // Not a rate of the converter: also through the resampler.
        ("low.mp3", 22_050, &["-c:a", "libmp3lame", "-b:a", "64k"], -50.),
        ("low.ogg", 24_000, &["-c:a", "libvorbis"], -50.),
        ("high.flac", 96_000, &["-c:a", "flac"], -50.),
    ];
    let mut bad = Vec::new();
    for &(name, rate, args, near) in table {
        let song = chord(3, rate, rate as usize * 4);
        std::fs::write(dir.join("in.wav"), wav(rate, &song)).unwrap();
        ffmpeg(&dir, &[&["-i", "in.wav"][..], args, &[name]].concat());
        let file = std::fs::read(dir.join(name)).unwrap();
        let (sound, out) = play(&[(&format!("/{name}"), file)], 5000);
        let wanted = reference(&dir, name, out);
        let wanted = trim(&wanted);
        let (i, j) = align(&sound, wanted, 40);
        let (db, most) = distance(&sound[i..], &wanted[j..]);
        let less = sound.len() as i64 - wanted.len() as i64;
        println!("{name:12} at {out}: {db:6.1} dB, at most {most}, moved {i}/{j}, {less:+} frames");
        if db > near || less.abs() > 40 {
            bad.push(name);
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// A piece of music cut in two, each half a file: together they must be the
/// whole again.
#[test]
#[cfg_attr(not(feature = "tools"), ignore = "needs ffmpeg: --features tools")]
fn an_album_without_gaps() {
    let dir = hand_testkit::Scratch::new("gapless");
    let song = chord(5, 44_100, 44_100 * 6);
    let cut = 130_001;
    for (name, part) in [("1.wav", &song[..cut]), ("2.wav", &song[cut..])] {
        std::fs::write(dir.join(name), wav(44_100, part)).unwrap();
    }
    // How much worse than the rest the sound may be around the cut: the
    // encoders saw silence there.
    let table: &[(&str, &[&str], f64)] = &[
        ("flac", &["-c:a", "flac"], -200.),
        ("mp3", &["-c:a", "libmp3lame", "-b:a", "256k"], -15.),
        ("ogg", &["-c:a", "libvorbis", "-q:a", "8"], -15.),
        ("opus", &["-c:a", "libopus", "-b:a", "192k"], -15.),
    ];
    for &(kind, args, near) in table {
        let mut files = Vec::new();
        for i in ["1", "2"] {
            let name = format!("{i}.{kind}");
            ffmpeg(&dir, &[&["-i", &format!("{i}.wav")][..], args, &[&name]].concat());
            files.push((name.clone(), std::fs::read(dir.join(&name)).unwrap()));
        }
        let names: Vec<_> = files.iter().map(|f| format!("/{}", f.0)).collect();
        let list: Vec<_> = names.iter().zip(&files).map(|(n, f)| (&n[..], f.1.clone())).collect();
        let (sound, out) = play(&list, 8000);
        let (whole, cut) = if out == 44_100 {
            (song.clone(), cut)
        } else {
            (chord(5, out, out as usize * 6), (cut as u64 * u64::from(out) / 44_100) as usize)
        };
        let less = sound.len() as i64 - whole.len() as i64;
        let (i, j) = align(&sound, &whole, 40);
        let around = |v: &[[i16; 2]], from: usize| v[from + cut - 1000..][..2000].to_vec();
        let (db, _) = distance(&around(&sound, i), &around(&whole, j));
        println!("{kind}: {less:+} frames, {db:.1} dB around the cut");
        assert!(less.abs() <= 40 && db < near, "{kind}");
    }
}

/// How long the card may be silent with other codecs than WAV.
#[test]
#[cfg_attr(not(feature = "tools"), ignore = "needs ffmpeg: --features tools")]
fn the_card_falls_silent() {
    let dir = hand_testkit::Scratch::new("silent");
    // Music at its worst, for FLAC: noise.
    let mut song = chord(5, 44_100, 44_100 * 40);
    for (s, n) in song.iter_mut().zip(noise(1, 44_100 * 40)) {
        *s = [s[0] + n[0] / 8, s[1] + n[1] / 8];
    }
    std::fs::write(dir.join("in.wav"), wav(44_100, &song)).unwrap();
    for (name, args, least) in [
        ("a.flac", &["-c:a", "flac"][..], 1650),
        ("a.mp3", &["-c:a", "libmp3lame", "-b:a", "320k"], 3800),
        ("a.ogg", &["-c:a", "libvorbis", "-q:a", "6"], 5600),
        ("a.opus", &["-c:a", "libopus", "-b:a", "128k"], 8000),
    ] {
        ffmpeg(&dir, &[&["-i", "in.wav"][..], args, &[name]].concat());
        let file = std::fs::read(dir.join(name)).unwrap();
        let path = format!("/{name}");
        let disk = shared(card_with(&[(&path, &file)]));
        let (mut good, mut bad) = (0, 15_000);
        while bad - good > 50 {
            let ms = (good + bad) / 2;
            let card = Card::slow();
            let starved = with_rig(&disk, &card, |rig| {
                rig.music.play_path(&path, true);
                rig.run_ms(5000);
                card.stall.set(Some((rig.now(), ms * 1000)));
                rig.run_ms(ms + 2000);
                rig.music.starved()
            });
            *(if starved == 0 { &mut good } else { &mut bad }) = ms;
        }
        println!("{name}, {} KB/s: the card may be silent for {good} ms", file.len() / 40_000);
        assert!(good >= least, "{name}: {good}");
    }
}
