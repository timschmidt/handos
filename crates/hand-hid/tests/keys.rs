//! From reports to what the screens get.

#[path = "damage/mod.rs"]
#[allow(dead_code)]
mod bodies;

use bodies::{MANY, PLAIN};
use hand_hid::{Board, Change, Layout, Map, Typist};
use hand_ui::{Key, Mode, Press, Switch};

struct Desk {
    map: Map,
    board: Board,
    typist: Typist,
    mode: Mode,
    now: u64,
}

impl Desk {
    fn new(map: &[u8], layout: Layout, mode: Mode) -> Self {
        let mut typist = Typist::new();
        typist.layout = layout;
        Self { map: Map::parse(map).unwrap(), board: Board::default(), typist, mode, now: 1000 }
    }

    fn report(&mut self, id: u8, data: &[u8]) -> Vec<Press> {
        self.board.report(&self.map, id, data);
        self.take()
    }

    fn take(&mut self) -> Vec<Press> {
        let mut out = Vec::new();
        while let Some(c) = self.board.take() {
            out.extend(self.typist.change(c, self.now, self.mode).presses.into_iter().flatten());
        }
        out
    }

    /// Presses a key of the plain keyboard with modifiers, and lets go.
    fn tap(&mut self, mods: u8, key: u8) -> Vec<Key> {
        let mut out = self.report(0, &[mods, 0, key, 0, 0, 0, 0, 0]);
        out.extend(self.report(0, &[0; 8]));
        out.into_iter().map(|p| p.key).collect()
    }

    fn line(&mut self, keys: &[(u8, u8)]) -> String {
        let keys: Vec<Key> = keys.iter().flat_map(|(m, k)| self.tap(*m, *k)).collect();
        keys.iter().map(|k| if let Key::Char(c) = k { *c } else { panic!("{k:?}") }).collect()
    }
}

#[test]
fn what_the_maps_say() {
    let plain = Map::parse(PLAIN).unwrap();
    assert_eq!(plain.reports().collect::<Vec<_>>(), [0]);
    let many = Map::parse(MANY).unwrap();
    assert_eq!(many.reports().collect::<Vec<_>>(), [1, 2], "neither the mouse nor the volume");
    // 255 in one byte is not -1.
    let keys = many.read(1, &[0x80, 0x73, 0, 0, 0, 0, 0]).unwrap();
    assert!(keys.has(0xe7) && keys.has(0x73) && !keys.has(4));
    let keys = many.read(2, &[0x10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x80]).unwrap();
    assert!(keys.has(4) && keys.has(0x67) && !keys.has(5));
    assert_eq!(many.read(3, &[1, 2, 3]), None);
    assert_eq!(many.read(1, &[0; 6]), None, "too short");
}

#[test]
fn keys_named_one_by_one() {
    let map = [
        0x05, 7, 0x15, 0, 0x25, 1, 0x75, 1, 0x95, 3, 0x09, 0xe1, 0x09, 0x04, 0x0b, 0x05, 0, 7, 0, 0x81, 2, 0x95, 5,
        0x81, 3,
    ];
    let map = Map::parse(&map).unwrap();
    let keys = map.read(0, &[0b110]).unwrap();
    assert!(keys.has(4) && keys.has(5) && !keys.has(0xe1));
}

#[test]
fn a_report_changes_only_what_it_changes() {
    let mut d = Desk::new(PLAIN, Layout::Us, Mode::Text);
    // Shift and the letter in one report; then a second letter, and the first goes.
    assert_eq!(d.report(0, &[2, 0, 4, 0, 0, 0, 0, 0]), [Press { key: Key::Char('A'), shift: true, repeat: false }]);
    assert_eq!(d.report(0, &[0, 0, 4, 5, 0, 0, 0, 0]), [Key::Char('b').into()]);
    assert_eq!(d.report(0, &[0, 0, 5, 0, 0, 0, 0, 0]), []);
    // Too many keys at once say nothing, and the others stay as they were.
    assert_eq!(d.report(0, &[0, 0, 1, 1, 1, 1, 1, 1]), []);
    assert_eq!(d.report(0, &[0, 0, 5, 6, 0, 0, 0, 0]), [Key::Char('c').into()]);
}

#[test]
fn two_reports_hold_keys_beside_each_other() {
    let mut d = Desk::new(MANY, Layout::Us, Mode::Text);
    assert_eq!(d.report(1, &[2, 0, 0, 0, 0, 0, 0]), []);
    let mut bits = [0; 13];
    bits[0] = 0x10;
    assert_eq!(d.report(2, &bits)[0].key, Key::Char('A'));
    assert_eq!(d.report(1, &[0; 7]), []);
    assert!(d.typist.due().is_none(), "Shift went, so it is another key by now");
}

#[test]
fn three_layouts() {
    // Z, Y, the keys beside P and L, the one below Escape, Shift with 2, 3 and 7.
    let keys = [(0, 0x1d), (0, 0x1c), (0, 0x2f), (0, 0x33), (0, 0x34), (2, 0x1f), (2, 0x20), (2, 0x24), (0, 0x64)];
    for (layout, want) in [(Layout::Us, "zy[;'@#&\\"), (Layout::Uk, "zy[;'\"£&\\"), (Layout::German, "yzüöä\"§/<")]
    {
        assert_eq!(Desk::new(PLAIN, layout, Mode::Text).line(&keys), want);
    }
    let alt_gr = |l, keys: &[u8]| {
        let keys: Vec<_> = keys.iter().map(|k| (0x40, *k)).collect();
        Desk::new(PLAIN, l, Mode::Text).line(&keys)
    };
    assert_eq!(alt_gr(Layout::German, &[0x14, 0x08, 0x24, 0x25, 0x26, 0x27, 0x2d, 0x30, 0x64]), "@€{[]}\\~|");
    assert_eq!(alt_gr(Layout::Uk, &[0x21, 0x04, 0x08]), "€áé");
    assert_eq!(alt_gr(Layout::German, &[0x04]), "", "nothing is there");
    // On an American one it is Alt.
    assert_eq!(Desk::new(PLAIN, Layout::Us, Mode::Terminal).tap(0x40, 0x04), [Key::Alt('a')]);
    // The numeric block, with the comma of the Germans.
    let block = [(0, 0x59), (0, 0x62), (0, 0x63), (0, 0x54), (0, 0x57)];
    assert_eq!(Desk::new(PLAIN, Layout::Us, Mode::Text).line(&block), "10./+");
    assert_eq!(Desk::new(PLAIN, Layout::German, Mode::Text).line(&block), "10,/+");
}

#[test]
fn every_character_of_ascii_can_be_typed() {
    for layout in Layout::ALL {
        let mut d = Desk::new(PLAIN, layout, Mode::Text);
        let mut all: Vec<char> = Vec::new();
        for key in 4..=0x67 {
            for mods in [0, 2, 0x40] {
                // Space gives an accent by itself.
                for k in d.tap(mods, key).into_iter().chain(d.tap(0, 0x2c)) {
                    all.extend(if let Key::Char(c) = k { Some(c) } else { None });
                }
            }
        }
        for c in ' '..='~' {
            assert!(all.contains(&c), "{layout:?}: {c}");
        }
    }
}

#[test]
fn accents_wait_for_their_letter() {
    let mut d = Desk::new(PLAIN, Layout::German, Mode::Text);
    let (acute, grave, roof) = ((0, 0x2e), (2, 0x2e), (0, 0x35));
    assert_eq!(d.line(&[acute, (0, 0x08), grave, (2, 0x04), roof, (0, 0x12)]), "éÀô");
    assert_eq!(d.line(&[acute, (0, 0x16)]), "´s");
    assert_eq!(d.line(&[roof, (0, 0x2c), roof, roof]), "^^");
    assert_eq!(d.line(&[(2, 0x35)]), "°");
}

#[test]
fn caps_lock_is_for_letters() {
    let mut d = Desk::new(PLAIN, Layout::German, Mode::Text);
    assert_eq!(d.tap(0, 0x39), []);
    assert_eq!(d.line(&[(0, 0x04), (2, 0x04), (0, 0x34), (0, 0x1e), (0, 0x2d)]), "AaÄ1ß");
    assert_eq!(d.tap(0, 0x39), []);
    assert_eq!(d.line(&[(0, 0x04)]), "a");
}

#[test]
fn commands_and_the_terminal() {
    let mut d = Desk::new(PLAIN, Layout::Us, Mode::Text);
    assert_eq!(d.tap(1, 0x06), [Key::Command('C')]);
    assert_eq!(d.tap(1, 0x1e), [], "Ctrl with a digit is nothing here");
    assert_eq!(d.tap(4, 0x06), [], "nor is Alt");
    assert_eq!(d.tap(0, 0x29), [Key::Leave]);
    assert_eq!(d.tap(0, 0x43), [Key::Menu]);
    assert_eq!(d.tap(0, 0x3e), []);
    assert_eq!((d.tap(0, 0x2b), d.tap(2, 0x2b)), (vec![Key::Down], vec![Key::Up]));
    d.mode = Mode::Terminal;
    assert_eq!(d.tap(1, 0x06), [Key::Ctrl('c')]);
    assert_eq!(d.tap(3, 0x19), [Key::Command('V')]);
    assert_eq!(d.tap(1, 0x2f), [Key::Ctrl('[')]);
    assert_eq!(d.tap(4, 0x05), [Key::Alt('b')]);
    assert_eq!(d.tap(0, 0x29), [Key::Escape]);
    assert_eq!((d.tap(0, 0x3a), d.tap(0, 0x45)), (vec![Key::Function(1)], vec![Key::Function(12)]));
    assert_eq!(d.tap(0, 0x4c), [Key::Delete]);
    // AltGr is Ctrl for nobody: this is how Germans type a backslash.
    d.typist.layout = Layout::German;
    assert_eq!(d.tap(0x40, 0x2d), [Key::Char('\\')]);
}

#[test]
fn the_windows_key_alone_goes_home() {
    let mut d = Desk::new(PLAIN, Layout::Us, Mode::Text);
    assert_eq!(d.report(0, &[8, 0, 0, 0, 0, 0, 0, 0]), []);
    assert_eq!(d.report(0, &[0; 8]), [Key::Home.into()]);
    assert_eq!(d.tap(8, 0x0f), [], "with a letter it is neither the letter nor Home");
}

#[test]
fn a_held_key_repeats_until_it_goes_or_the_keyboard_does() {
    let mut d = Desk::new(PLAIN, Layout::Us, Mode::Text);
    let down = [0, 0, 4, 0, 0, 0, 0, 0];
    d.report(0, &down);
    let due = d.typist.due().unwrap();
    assert_eq!(due, d.now + 400);
    assert_eq!(d.typist.poll(due - 1, Mode::Text), None);
    let again = Press { key: Key::Char('a'), shift: false, repeat: true };
    assert_eq!(d.typist.poll(due, Mode::Text), Some(again));
    // Late: one press, not all that were missed.
    assert_eq!(d.typist.poll(due + 5000, Mode::Text), Some(again));
    assert_eq!(d.typist.poll(due + 5001, Mode::Text), None);
    assert_eq!(d.typist.poll(due + 9000, Mode::Keys), None, "where nothing is typed it is a shortcut");
    // The connection drops.
    d.board.release();
    assert_eq!(d.board.take(), Some(Change { key: 4, down: false }));
    let up = d.typist.change(Change { key: 4, down: false }, d.now, Mode::Text);
    assert_eq!((up.switch, up.presses), (Some((Switch::Letter(b'a'), false)), [None; 2]));
    assert!(d.typist.due().is_none());
    // Enter is said once.
    d.report(0, &[0, 0, 0x28, 0, 0, 0, 0, 0]);
    assert!(d.typist.due().is_none());
}

#[test]
fn games_hear_the_keys_they_know() {
    let mut t = Typist::new();
    let mut go = |key, down| t.change(Change { key, down }, 0, Mode::Keys).switch;
    assert_eq!(go(0x50, true), Some((Switch::Letter(b's'), true)));
    assert_eq!(go(0xe1, true), None);
    assert_eq!(go(0x04, true), Some((Switch::Letter(b'a'), true)));
    assert_eq!(go(0x50, false), Some((Switch::Letter(b's'), false)));
    assert_eq!(go(0x04, false), Some((Switch::Letter(b'a'), false)));
    go(0x2c, true);
    go(0x28, true);
    assert_eq!([t.release(), t.release(), t.release()], [Some(Switch::Space), Some(Switch::Enter), None]);
}
