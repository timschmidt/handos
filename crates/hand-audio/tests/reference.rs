//! The lossy decoders against other people's: the first half second of files
//! from real encoders, as ffmpeg decodes it (libopus for Opus, its own
//! decoders for Vorbis and MP3), kept in `data/reference/` as FLAC. And
//! seeking, against decoding from the start.
//!
//! Made with `ffmpeg -c:a <decoder> -i <file> -t 0.5 -af
//! aresample=osf=s16:dither_method=none out.wav`; the files are the seeds in
//! `corpus/` without their first three bytes.

#[path = "../fuzz/src/lib.rs"]
mod bodies;

use bodies::drive::{Cfg, decode_file, seek_and_decode};
use hand_testkit::adversarial;

/// Lossy decoders may round differently: this is under one step in 16 bits.
const LIMIT_DB: f64 = -90.0;

fn seed(codec: &str, name: &str) -> Vec<u8> {
    let all = adversarial::seeds(codec);
    let found = all.iter().find(|(n, _)| n.strip_prefix("seed-").unwrap_or(n) == name);
    found.unwrap_or_else(|| panic!("no seed {name}")).1[3..].to_vec()
}

fn rms_db(a: &[i32], b: &[i32]) -> f64 {
    let sum: f64 = a.iter().zip(b).map(|(x, y)| f64::from(x - y).powi(2)).sum();
    10.0 * (sum / b.len() as f64 / 32768f64.powi(2)).log10()
}

#[test]
fn same_sound_as_other_decoders() {
    let mut n = 0;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/reference");
    for e in std::fs::read_dir(dir).unwrap() {
        let path = e.unwrap().path();
        let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
        let codec = name.split('_').next().unwrap();
        let want = decode_file(&std::fs::read(&path).unwrap(), &Cfg::device(72 * 1024), None).unwrap();
        let got = decode_file(&seed(codec, &name), &Cfg::device(72 * 1024), None).unwrap();
        assert_eq!((got.info.rate, got.info.channels), (want.info.rate, want.info.channels), "{name}");
        assert!(want.pcm.len() >= 4000 && got.pcm.len() >= want.pcm.len(), "{name}: {} samples", got.pcm.len());
        let loud = rms_db(&want.pcm, &vec![0; want.pcm.len()]);
        assert!(loud > -60.0, "{name}: the reference is silent");
        let db = rms_db(&got.pcm, &want.pcm);
        println!("{name}: {db:.1} dB, signal {loud:.1} dB");
        assert!(db < LIMIT_DB, "{name}: {db:.1} dB off");
        n += 1;
    }
    assert_eq!(n, 13);
}

#[test]
fn seeks_land_on_the_sample() {
    // Lossless: the same samples. Lossy with state that converges: close.
    for (codec, name, exact) in [
        ("wav", "", true),
        ("flac", "", true),
        ("mp3", "mp3_vbr_q6_44100_2.mp3", true),
        ("vorbis", "vorbis_q0_44100_2.ogg", true),
        ("opus", "opus_silk_mb_12k_mono.opus", false),
        ("opus", "opus_hybrid_fb_32k.opus", false),
    ] {
        let files = if name.is_empty() {
            adversarial::seeds(codec).into_iter().map(|(_, f)| f[3..].to_vec()).collect()
        } else {
            vec![seed(codec, name)]
        };
        let mut tried = 0;
        for file in files {
            let cfg = Cfg::device(72 * 1024);
            let Ok(all) = decode_file(&file, &cfg, None) else { continue };
            let ch = usize::from(all.info.channels);
            let frames = all.pcm.len() / ch;
            // The predictor of these two carries over from the past.
            if frames < 4000 || format!("{:?}", all.info.codec).starts_with("Ima") {
                continue;
            }
            let targets = [frames as u64 / 2, 1, frames as u64 / 3 + 7, 0];
            let got = seek_and_decode(&file, &cfg, None, &targets, 1000).unwrap();
            for (t, (landed, pcm)) in targets.iter().zip(got) {
                assert_eq!(landed, *t, "{codec} {name}");
                let want = &all.pcm[*t as usize * ch..][..pcm.len()];
                if exact {
                    assert!(pcm == want, "{codec} {name}: other samples after seeking to {t}");
                } else {
                    let db = rms_db(&pcm, want);
                    println!("{name} at {t}: {db:.1} dB");
                    assert!(db < -45.0, "{name}: {db:.1} dB after seeking to {t}");
                }
            }
            tried += 1;
        }
        assert!(tried > 0, "{codec}");
    }
}
