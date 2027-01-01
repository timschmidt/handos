//! What lies beside Rune in flash, as `tools/rune_image.py` puts it there.
use hand_books::zip::crc32;
use hand_system::pieces::Pieces;

const FILES: [(&str, &[u8]); 5] = [
    ("read", include_bytes!("../../hand-ui/assets/read.hfnt")),
    ("read-bold", include_bytes!("../../hand-ui/assets/read-bold.hfnt")),
    ("read-large", include_bytes!("../../hand-ui/assets/read-large.hfnt")),
    ("read-large-bold", include_bytes!("../../hand-ui/assets/read-large-bold.hfnt")),
    ("lexicon", include_bytes!("../../hand-speech/src/lexicon.bin")),
];

/// An image with nothing but these, and where each of them lies.
fn image(version: u32, files: &[(&str, &[u8])]) -> (Vec<u8>, Vec<usize>) {
    let mut head = [0u32; 13];
    (head[0], head[1]) = (hand_rune_abi::image::MAGIC, version);
    (head[11], head[12]) = (52, files.len() as u32);
    let mut out: Vec<u8> = head.iter().flat_map(|w| w.to_le_bytes()).collect();
    let mut at = 52 + 28 * files.len();
    let mut places = vec![];
    for (name, data) in files {
        let mut line = name.as_bytes().to_vec();
        line.resize(16, 0);
        line.extend([at as u32, data.len() as u32, crc32(0, data)].map(u32::to_le_bytes).concat());
        out.extend(line);
        places.push(at);
        at += data.len();
    }
    files.iter().for_each(|f| out.extend(f.1));
    (out, places)
}

fn open(image: &[u8]) -> [bool; 2] {
    let p = Pieces::open(Box::leak(image.into()));
    [p.faces.is_some(), p.lexicon.is_some()]
}

#[test]
fn all_of_it_is_found_and_works() {
    let (good, _) = image(hand_rune_abi::VERSION, &FILES);
    let p = Pieces::open(Box::leak(good.into()));
    assert!(p.lexicon.unwrap().len() > 1000);
    let (faces, ours) = (p.faces.unwrap(), Pieces::built_in().faces.unwrap());
    assert_eq!(faces.of(true, true).width("Ferry"), ours.of(true, true).width("Ferry"));
}

/// Everybody else keeps what is good.
#[test]
fn a_damaged_piece_is_left_out_alone() {
    let (good, places) = image(hand_rune_abi::VERSION, &FILES);
    for (i, at) in places.iter().enumerate() {
        for k in [0, FILES[i].1.len() / 2, FILES[i].1.len() - 1] {
            let mut bad = good.clone();
            bad[at + k] ^= 4;
            assert_eq!(open(&bad), [i > 3, i != 4], "{}", FILES[i].0);
        }
    }
}

#[test]
fn an_image_without_them_or_half_written_has_less() {
    assert_eq!(open(&[]), [false; 2]);
    assert_eq!(open(&[0xff; 5000]), [false; 2]);
    let (old, _) = image(3 << 16 | 3, &FILES);
    assert_eq!(open(&old), [false; 2]);
    let (other, _) = image(4 << 16 | 4, &FILES);
    assert_eq!(open(&other), [false; 2]);
    let (good, places) = image(hand_rune_abi::VERSION, &FILES);
    for n in (0..good.len()).step_by(977) {
        let whole = |i: usize| places[i] + FILES[i].1.len() <= n;
        assert_eq!(open(&good[..n]), [whole(3), whole(4)], "{n}");
    }
}
