//! From keys that go down and up to what the built-in keyboard would say:
//! [`Press`]es, by what has the focus.
//!
//! | Key | In the terminal | Elsewhere |
//! |---|---|---|
//! | Ctrl with a letter | that control character | the menu command with this letter |
//! | Ctrl, Shift and a letter | the menu command | the same as without Shift |
//! | Alt with a character | Escape in front of it | nothing |
//! | Esc | Escape | back |
//! | F1 to F12 | what they send | F10 the menu, the others nothing |
//! | Tab | Tab | the next field, with Shift the last one |
//! | Menu | the menu | the menu |
//! | Windows or Command, alone | Home | Home |
//!
//! Nothing here can lock the device, switch it off, record, or make the screen
//! reader speak.

use crate::board::Change;
use crate::layout::{Dead, Layout, Sign};
use hand_ui::keys::typing;
use hand_ui::{Key, Mode, Press, Switch};

/// While a key is down: two display frames.
const EVERY_MS: u64 = 66;

const CTRL: [u8; 2] = [0xe0, 0xe4];
const SHIFT: [u8; 2] = [0xe1, 0xe5];
const ALT: u8 = 0xe2;
const RIGHT_ALT: u8 = 0xe6;
const GUI: [u8; 2] = [0xe3, 0xe7];

/// What came out of one [`Change`]: the switch of the built-in keyboard that
/// this key stands for, which games and the like want to know of, and up to two
/// presses, one after the other.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Strokes {
    pub switch: Option<(Switch, bool)>,
    pub presses: [Option<Press>; 2],
}

/// The state of one external keyboard, whichever it is.
#[derive(Clone, Copy, Debug)]
pub struct Typist {
    pub layout: Layout,
    /// When a held key starts to repeat; `None` for never.
    pub repeat_ms: Option<u64>,
    /// The modifiers that are down, as in a report.
    mods: u8,
    caps: bool,
    dead: Option<Dead>,
    /// The key, what it said, when it says it again.
    repeat: Option<(u8, Press, u64)>,
    /// A Windows key is down, and no other key came since.
    gui_alone: bool,
    /// Keys that were told as a switch, to tell their end the same way even if
    /// Shift or the layout has changed meanwhile.
    switches: [Option<(u8, Switch)>; 8],
}

impl Default for Typist {
    fn default() -> Self {
        Self::new()
    }
}

impl Typist {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            layout: Layout::Us,
            repeat_ms: Some(hand_ui::keys::REPEAT_AFTER_MS),
            mods: 0,
            caps: false,
            dead: None,
            repeat: None,
            gui_alone: false,
            switches: [None; 8],
        }
    }

    /// The keyboard is gone: nothing is held any more. Takes one switch that
    /// was down with each call, until there is none.
    pub fn release(&mut self) -> Option<Switch> {
        (self.mods, self.caps, self.dead, self.repeat, self.gui_alone) = (0, false, None, None, false);
        self.switches.iter_mut().find_map(Option::take).map(|s| s.1)
    }

    /// Ends the repeat only: what has the focus is another thing now.
    pub fn calm(&mut self) {
        self.repeat = None;
    }

    /// When [`poll`](Self::poll) has something to do, if ever.
    #[must_use]
    pub fn due(&self) -> Option<u64> {
        self.repeat.map(|r| r.2)
    }

    /// Time passed: the key that is held says the same again.
    pub fn poll(&mut self, now: u64, mode: Mode) -> Option<Press> {
        let (_, press, at) = self.repeat.as_mut().filter(|r| now >= r.2)?;
        *at = now.saturating_add(EVERY_MS);
        // As on the built-in keyboard: held down to delete, it must not go on
        // to close the page.
        (!matches!(press.key, Key::Backspace | Key::Char(_)) || typing(mode)).then_some(*press)
    }

    fn has(&self, key: u8) -> bool {
        self.mods >> (key & 7) & 1 != 0
    }

    /// A key went down or up.
    pub fn change(&mut self, c: Change, now: u64, mode: Mode) -> Strokes {
        let mut out = Strokes::default();
        if c.key >= 0xe0 {
            self.modifier(c, &mut out);
            return out;
        }
        if !c.down {
            self.repeat.take_if(|r| r.0 == c.key);
            let place = self.switches.iter_mut().find(|s| s.is_some_and(|s| s.0 == c.key));
            out.switch = place.and_then(Option::take).map(|s| (s.1, false));
            return out;
        }
        self.gui_alone = false;
        self.repeat = None;
        let shift = SHIFT.iter().any(|k| self.has(*k));
        let presses = self.meaning(c.key, shift, mode);
        out.presses = presses.map(|k| k.map(|key| Press { key, shift, repeat: false }));
        out.switch = switch_of(c.key, presses).map(|s| (s, true));
        // Each key that was told as down is told as up again: what does not
        // fit is not told at all.
        if let Some((s, _)) = out.switch {
            match self.switches.iter_mut().find(|s| s.is_none()) {
                Some(place) => *place = Some((c.key, s)),
                None => out.switch = None,
            }
        }
        let last = out.presses[1].or(out.presses[0]).filter(|p| repeats(p.key));
        self.repeat = last.zip(self.repeat_ms).map(|(p, ms)| {
            let again = Press { repeat: true, ..p };
            (c.key, again, now.saturating_add(ms))
        });
        out
    }

    fn modifier(&mut self, c: Change, out: &mut Strokes) {
        let bit = 1 << (c.key & 7);
        self.mods = if c.down { self.mods | bit } else { self.mods & !bit };
        self.repeat = None;
        if GUI.contains(&c.key) {
            if c.down {
                self.gui_alone = true;
            } else if core::mem::take(&mut self.gui_alone) {
                out.presses[0] = Some(Key::Home.into());
            }
        } else {
            self.gui_alone = false;
        }
    }

    fn meaning(&mut self, key: u8, shift: bool, mode: Mode) -> [Option<Key>; 2] {
        let terminal = mode == Mode::Terminal;
        let ctrl = CTRL.iter().any(|k| self.has(*k));
        let alt_gr = self.layout.has_alt_gr() && self.has(RIGHT_ALT);
        let alt = self.has(ALT) || (!self.layout.has_alt_gr() && self.has(RIGHT_ALT));
        // Together with the Windows key it is a wish that nobody here knows.
        if GUI.iter().any(|k| self.has(*k)) {
            return [None; 2];
        }
        let one = |k: Key| [Some(k), None];
        match key {
            0x28 | 0x58 => return one(Key::Enter),
            0x29 => return one(if terminal { Key::Escape } else { Key::Leave }),
            0x2a => return one(Key::Backspace),
            0x2b if terminal => return one(Key::Tab),
            // In program text it is neither a place to go nor a sign.
            0x2b if mode == Mode::Code => return [None; 2],
            0x2b => return one(if shift { Key::Up } else { Key::Down }),
            0x39 => {
                self.caps = !self.caps;
                return [None; 2];
            }
            0x43 if !terminal => return one(Key::Menu),
            0x3a..=0x45 if terminal => return one(Key::Function(key - 0x39)),
            0x4a => return one(Key::LineStart),
            0x4b => return one(Key::PageUp),
            0x4c => return one(Key::Delete),
            0x4d => return one(Key::LineEnd),
            0x4e => return one(Key::PageDown),
            0x4f => return one(Key::Right),
            0x50 => return one(Key::Left),
            0x51 => return one(Key::Down),
            0x52 => return one(Key::Up),
            0x65 => return one(Key::Menu),
            _ => {}
        }
        let Some(sign) = self.layout.sign(key, shift, alt_gr, self.caps) else { return [None; 2] };
        if ctrl {
            self.dead = None;
            let c = match sign {
                Sign::Char(c) => c,
                Sign::Dead(d) => d.alone(),
            };
            return match c {
                'a'..='z' | 'A'..='Z' if !terminal || shift => one(Key::Command(c.to_ascii_uppercase())),
                _ if terminal && c.is_ascii() => one(Key::Ctrl(c.to_ascii_lowercase())),
                _ => [None; 2],
            };
        }
        if alt {
            self.dead = None;
            return match sign {
                Sign::Char(c) if terminal => one(Key::Alt(c)),
                _ => [None; 2],
            };
        }
        match (self.dead.take(), sign) {
            (None, Sign::Char(c)) => one(Key::Char(c)),
            (None, Sign::Dead(d)) => {
                self.dead = Some(d);
                [None; 2]
            }
            (Some(d), Sign::Char(' ')) => one(Key::Char(d.alone())),
            (Some(d), Sign::Dead(e)) if d == e => one(Key::Char(d.alone())),
            (Some(d), Sign::Dead(e)) => {
                self.dead = Some(e);
                one(Key::Char(d.alone()))
            }
            (Some(d), Sign::Char(c)) => match d.on(c) {
                Some(c) => one(Key::Char(c)),
                None => [Some(Key::Char(d.alone())), Some(Key::Char(c))],
            },
        }
    }
}

/// Those of which more is wanted. Enter and Escape are not: what they answer
/// may have changed since.
fn repeats(k: Key) -> bool {
    matches!(
        k,
        Key::Char(_)
            | Key::Backspace
            | Key::Delete
            | Key::Up
            | Key::Down
            | Key::Left
            | Key::Right
            | Key::PageUp
            | Key::PageDown
    )
}

/// Of the built-in keyboard: the arrows are what `alt` makes of E S D F.
fn switch_of(key: u8, presses: [Option<Key>; 2]) -> Option<Switch> {
    Some(match (key, presses[0]?) {
        (_, Key::Up) => Switch::Letter(b'e'),
        (_, Key::Left) => Switch::Letter(b's'),
        (_, Key::Down) => Switch::Letter(b'd'),
        (_, Key::Right) => Switch::Letter(b'f'),
        (_, Key::Enter) => Switch::Enter,
        (_, Key::Backspace) => Switch::Backspace,
        (_, Key::Char(' ')) => Switch::Space,
        (_, Key::Char(c)) if c.is_ascii_alphabetic() => Switch::Letter(c.to_ascii_lowercase() as u8),
        _ => return None,
    })
}
