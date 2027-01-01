//! Against the numbers that the standard and its textbooks print, and read back
//! by a reader that shares nothing with the writer but the standard.

use super::*;
use std::string::String;
use std::vec::Vec;

/// The examples of the standard's own tables.
#[test]
fn published_numbers() {
    // 1-M with "HELLO WORLD": sixteen words and their ten checks.
    let data = [32, 91, 11, 120, 209, 114, 220, 77, 67, 64, 236, 17, 236, 17, 236, 17];
    let want = [196, 35, 39, 119, 235, 215, 231, 226, 93, 23];
    assert_eq!(checks(data.into_iter(), &divisor(10)[..10])[..10], want);
    // Annex C: M with mask 5 is 100000011001110.
    assert_eq!(format_bits(Level::M, 5), 0b100_0000_1100_1110);
    assert_eq!(format_bits(Level::L, 0), 0b111_0111_1100_0100);
    // Annex D: version 7 is 000111110010010100.
    assert_eq!(version_bits(7), 0b00_0111_1100_1001_0100);
    // Table 1 and table 7: all words, and bytes that fit.
    for (version, words, l, m) in [
        (1, 26, 17, 14),
        (2, 44, 32, 26),
        (6, 172, 134, 106),
        (7, 196, 154, 122),
        (10, 346, 271, 213),
        (20, 1085, 858, 666),
    ] {
        for (level, most) in [(Level::L, l), (Level::M, m)] {
            let f = Form { version, level };
            assert_eq!(f.words(), words);
            assert!(f.fits(most) && !f.fits(most + 1), "{version} {level:?}");
        }
    }
    assert_eq!(MAX_BYTES, 858);
    // Table E.1.
    for (version, want) in [
        (1, [0; 5]),
        (2, [6, 18, 0, 0, 0]),
        (7, [6, 22, 38, 0, 0]),
        (14, [6, 26, 46, 66, 0]),
        (16, [6, 26, 50, 74, 0]),
        (19, [6, 30, 58, 86, 0]),
        (20, [6, 34, 62, 90, 0]),
    ] {
        assert_eq!(Form { version, level: Level::L }.small_squares(), want);
    }
}

/// Reads a code the way a phone does once it has the squares; every check word
/// must be right.
fn read(code: &Code) -> (u8, u8, Vec<u8>) {
    let side = code.side();
    let version = (side - 17) / 4;
    let at = |x: usize, y: usize| code.is_black(x, y);
    // Both copies of the format, from the same place on.
    let first: Vec<(usize, usize)> =
        [0, 1, 2, 3, 4, 5, 7, 8].map(|y| (8, y)).into_iter().chain([7, 5, 4, 3, 2, 1, 0].map(|x| (x, 8))).collect();
    let second: Vec<_> = (0..8).map(|i| (side - 1 - i, 8)).chain((0..7).map(|i| (8, side - 7 + i))).collect();
    let number = |p: &[(usize, usize)]| p.iter().enumerate().fold(0u32, |n, (i, p)| n | u32::from(at(p.0, p.1)) << i);
    let format = number(&first);
    assert_eq!(format, number(&second));
    assert!(at(8, side - 8));
    let format = (format ^ 0b101_0100_0001_0010) >> 10;
    let (level, mask) = ((format >> 3) as u8, format & 7);
    // What is not data.
    let centres: Vec<usize> = {
        let n = if version == 1 { 0 } else { version / 7 + 2 };
        let first = side - 7;
        let step = if n > 2 { (first - 6).div_ceil(n - 1).next_multiple_of(2) } else { 0 };
        (0..n).map(|i| if i == 0 { 6 } else { first - (n - 1 - i) * step }).collect()
    };
    let taken = |x: usize, y: usize| {
        let corner = (x < 9 && y < 9) || (x >= side - 8 && y < 9) || (x < 9 && y >= side - 8);
        let last = centres.last().copied().unwrap_or(0);
        let small = centres.iter().any(|cy| {
            centres.iter().any(|cx| {
                !matches!((*cx, *cy), (6, 6))
                    && (*cx, *cy) != (6, last)
                    && (*cx, *cy) != (last, 6)
                    && x.abs_diff(*cx) <= 2
                    && y.abs_diff(*cy) <= 2
            })
        });
        let about = version >= 7 && ((x < 6 && y >= side - 11) || (y < 6 && x >= side - 11));
        corner || x == 6 || y == 6 || small || about
    };
    let hides = |x: usize, y: usize| match mask {
        0 => (y + x).is_multiple_of(2),
        1 => y.is_multiple_of(2),
        2 => x.is_multiple_of(3),
        3 => (y + x).is_multiple_of(3),
        4 => (y / 2 + x / 3).is_multiple_of(2),
        5 => (y * x) % 2 + (y * x) % 3 == 0,
        6 => ((y * x) % 2 + (y * x) % 3).is_multiple_of(2),
        _ => ((y + x) % 2 + (y * x) % 3).is_multiple_of(2),
    };
    let mut bits = Vec::new();
    let (mut right, mut up) = (side as i32 - 1, true);
    while right > 0 {
        if right == 6 {
            right -= 1;
        }
        for n in 0..side {
            let y = if up { side - 1 - n } else { n };
            for x in [right as usize, right as usize - 1] {
                if !taken(x, y) {
                    bits.push(at(x, y) ^ hides(x, y));
                }
            }
        }
        (right, up) = (right - 2, !up);
    }
    let words: Vec<u8> =
        bits.as_chunks::<8>().0.iter().map(|b| b.iter().fold(0, |n, b| n << 1 | u8::from(*b))).collect();
    // The writer's table says how they are mixed; the checks prove it right.
    let form = Form { version: version as u8, level: if level == 1 { Level::L } else { Level::M } };
    let (check, blocks) = form.blocks();
    let data = words.len() - check * blocks;
    let mut out: Vec<u8> = Vec::new();
    for b in 0..blocks {
        let long = data / blocks + usize::from(b >= blocks - data % blocks);
        let word = |i: usize| if i < data / blocks { words[i * blocks + b] } else { words[data - blocks + b] };
        let mut block: Vec<u8> = (0..long).map(word).collect();
        out.extend(&block);
        block.extend((0..check).map(|i| words[data + i * blocks + b]));
        // As a polynomial it is zero at the first powers of two.
        let mut root = 1;
        for _ in 0..check {
            assert_eq!(block.iter().fold(0, |n, w| times(n, root) ^ w), 0);
            root = times(root, 2);
        }
    }
    assert_eq!(out[0] >> 4, 0b0100);
    let nibbles = |i: usize| -> u8 { out[i] << 4 | out[i + 1] >> 4 };
    let (len, from) =
        if version < 10 { (nibbles(0).into(), 1) } else { (usize::from(nibbles(0)) << 8 | usize::from(nibbles(1)), 2) };
    (level, mask as u8, (from..from + len).map(nibbles).collect())
}

#[test]
fn what_is_written_is_read() {
    let (mut work, mut room) = ([0; WORK], [0xa5; ROOM]);
    let (mut masks, mut levels, mut last) = ([0; 8], [0; 4], 0);
    for n in 0..=MAX_BYTES {
        let text: Vec<u8> = (0..n).map(|i| (i * 7 + n * 13) as u8 ^ (i >> 3) as u8).collect();
        let code = encode(&text, &mut work, &mut room).unwrap();
        let (level, mask, got) = read(&code);
        assert_eq!(got, text, "{n}");
        assert!(code.side() >= last && code.side() % 4 == 1);
        last = code.side();
        masks[usize::from(mask)] += 1;
        levels[usize::from(level)] += 1;
    }
    assert!(last == MAX_SIDE && masks.iter().all(|n| *n > 0), "{masks:?}");
    assert!(levels[0] > 40 && levels[1] > 600 && levels[2..] == [0, 0], "{levels:?}");
    assert!(encode(&[b'a'; MAX_BYTES + 1], &mut work, &mut room).is_none());
    assert!(encode(b"a", &mut work[1..], &mut room).is_none());
    assert!(encode(b"a", &mut work, &mut room[1..]).is_none());
    let code = encode(b"again", &mut work, &mut room).unwrap();
    assert!(!code.is_black(code.side(), 0) && !code.is_black(usize::MAX, usize::MAX));
    assert!(Code::again(&room).is_some_and(|c| read(&c).2 == b"again"));
    assert!(Code::again(&room[1..]).is_none() && Code::again(&[]).is_none());
}

/// ZXing 2.2.1 has read this one from a picture, and one of each length beside
/// it. Nothing may change by accident that only another program would notice.
#[test]
fn one_that_another_program_has_read() {
    let (mut work, mut room) = ([0; WORK], [0xa5; ROOM]);
    let code = encode("HandOS, Grüße".as_bytes(), &mut work, &mut room).unwrap();
    let row = |y| (0..code.side()).map(|x| if code.is_black(x, y) { '#' } else { '.' }).collect::<String>();
    let got: Vec<String> = (0..code.side()).map(row).collect();
    assert_eq!(got, READ, "{}", got.join("\n"));
}

const READ: [&str; 21] = [
    "#######...#.#.#######",
    "#.....#.###.#.#.....#",
    "#.###.#...###.#.###.#",
    "#.###.#.##.##.#.###.#",
    "#.###.#..#....#.###.#",
    "#.....#.#..##.#.....#",
    "#######.#.#.#.#######",
    ".........#.#.........",
    "#####.###..#.#.#.#.#.",
    "##..##..##.##..##.#.#",
    "..#.#.#.#......#.###.",
    "#####..#####.#.#.##..",
    ".#....#.##..#...#...#",
    "........###.##.###...",
    "#######.####.###...#.",
    "#.....#.....##..#####",
    "#.###.#.##.#.###...##",
    "#.###.#.####.....##..",
    "#.###.#.#.....#...#..",
    "#.....#.#.##.##.###..",
    "#######.###.#...#.##.",
];
