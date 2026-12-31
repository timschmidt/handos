//! What a hostile keyboard may send, for the test beside this and for the
//! target `hid` of `cargo xtask soak`.

use hand_hid::{Board, Layout, Map, Typist};
use hand_ui::{Key, Mode};

/// The keyboard of HID 1.11, appendix E.6: a byte of modifiers, one that is
/// reserved, five lamps to the keyboard, and six keys.
pub const PLAIN: &[u8] = &[
    0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x05, 0x07, 0x19, 0xe0, 0x29, 0xe7, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95,
    0x08, 0x81, 0x02, 0x95, 0x01, 0x75, 0x08, 0x81, 0x01, 0x95, 0x05, 0x75, 0x01, 0x05, 0x08, 0x19, 0x01, 0x29, 0x05,
    0x91, 0x02, 0x95, 0x01, 0x75, 0x03, 0x91, 0x01, 0x95, 0x06, 0x75, 0x08, 0x15, 0x00, 0x25, 0x65, 0x05, 0x07, 0x19,
    0x00, 0x29, 0x65, 0x81, 0x00, 0xc0,
];

/// Three devices in one: report 1 has modifiers and keys by number up to 255,
/// 2 a bit for each of 104 keys, 3 is a mouse and 4 has volume.
pub const MANY: &[u8] = &[
    0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x85, 0x01, 0x05, 0x07, 0x19, 0xe0, 0x29, 0xe7, 0x15, 0x00, 0x25, 0x01, 0x75,
    0x01, 0x95, 0x08, 0x81, 0x02, 0x75, 0x08, 0x95, 0x06, 0x26, 0xff, 0x00, 0x19, 0x00, 0x2a, 0xff, 0x00, 0x81, 0x00,
    0xc0, 0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x85, 0x02, 0x05, 0x07, 0x19, 0x00, 0x29, 0x67, 0x15, 0x00, 0x25, 0x01,
    0x75, 0x01, 0x95, 0x68, 0x81, 0x02, 0xc0, 0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x85, 0x03, 0x09, 0x01, 0xa1, 0x00,
    0x05, 0x09, 0x19, 0x01, 0x29, 0x05, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x05, 0x81, 0x02, 0x75, 0x03, 0x95,
    0x01, 0x81, 0x01, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x15, 0x81, 0x25, 0x7f, 0x75, 0x08, 0x95, 0x02, 0x81, 0x06,
    0xc0, 0xc0, 0x05, 0x0c, 0x09, 0x01, 0xa1, 0x01, 0x85, 0x04, 0x19, 0x00, 0x2a, 0x3c, 0x02, 0x15, 0x00, 0x26, 0x3c,
    0x02, 0x75, 0x10, 0x95, 0x01, 0x81, 0x00, 0xc0,
];

/// A length of the map, the map, and then reports: number, length, bytes.
pub fn samples() -> Vec<Vec<u8>> {
    let with = |map: &[u8], reports: &[(u8, &[u8])]| {
        let mut out = (map.len() as u16).to_le_bytes().to_vec();
        out.extend_from_slice(map);
        for (id, r) in reports {
            out.extend_from_slice(&[*id, r.len() as u8]);
            out.extend_from_slice(r);
        }
        out
    };
    vec![
        with(PLAIN, &[(0, &[2, 0, 4, 5, 0, 0, 0, 0]), (0, &[0, 0, 5, 0, 0, 0, 0, 0]), (0, &[0; 8])]),
        with(PLAIN, &[(0, &[0, 0, 1, 1, 1, 1, 1, 1]), (0, &[1, 0, 6]), (0, &[0x40, 0, 0x14, 0x35, 0x2e, 0, 0, 0])]),
        with(MANY, &[(1, &[0, 4, 0, 0, 0, 0, 0]), (2, &[0x10; 13]), (3, &[1, 2, 3]), (4, &[0xe9, 0]), (1, &[0; 7])]),
    ]
}

pub fn keyboard(data: &[u8]) {
    let Some((len, rest)) = data.split_first_chunk() else { return };
    let (map, mut rest) = rest.split_at(usize::from(u16::from_le_bytes(*len)).min(rest.len()));
    let Ok(map) = Map::parse(map) else { return };
    assert!((1..=4).contains(&map.reports().count()));
    let (mut board, mut now) = (Board::default(), 0);
    let mut typists = [Typist::new(); 3];
    typists.iter_mut().zip(Layout::ALL).for_each(|(t, l)| t.layout = l);
    let modes = [Mode::Terminal, Mode::Text, Mode::Keys, Mode::Code, Mode::List, Mode::Number];
    let mut take = |board: &mut Board, now: u64| {
        let mut n = 0;
        while let Some(c) = board.take() {
            n += 1;
            assert!(n <= 512, "each key goes up and down once at most");
            for (i, t) in typists.iter_mut().enumerate() {
                let mode = modes[(now as usize + i) % modes.len()];
                let out = t.change(c, now, mode);
                for p in out.presses.into_iter().flatten().chain(t.poll(now + 400, mode)) {
                    let bad = matches!(
                        p.key,
                        Key::Lock | Key::PowerMenu | Key::Voice(_) | Key::Speak | Key::Silent | Key::QuickPanel
                    );
                    assert!(!bad, "{p:?}");
                    assert!(!matches!(p.key, Key::Char(c) if c < ' '), "{p:?}");
                }
            }
        }
    };
    while let Some(([id, len], more)) = rest.split_first_chunk() {
        let (report, more) = more.split_at(usize::from(*len).min(more.len()));
        rest = more;
        now += 100;
        board.report(&map, *id, report);
        take(&mut board, now);
    }
    // Whatever it did, once it is gone nothing is held.
    board.release();
    take(&mut board, now);
    assert_eq!(board.take(), None);
    for t in &mut typists {
        assert_eq!(t.due(), None);
        assert_eq!(t.release(), None, "a key that went up was not told");
    }
}
