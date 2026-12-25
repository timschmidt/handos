//! The keyboard of the T-Deck Pro: from key switches to characters and
//! commands.
//!
//! The rules are those of `design/README.md` under Keys. `shift`, `alt` and
//! `sym` stick: tap one, then the other key; holding both together works too.
//! What a key means depends on what has the focus, which the caller states as
//! a [`Mode`].

use crate::tokens::motion;

/// A key as it is printed. Both shift keys are one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Switch {
    /// `'a'..='z'`.
    Letter(u8),
    Space,
    Enter,
    Backspace,
    /// The `$` key, with volume as its second meaning.
    Dollar,
    Shift,
    Alt,
    Sym,
    Mic,
    /// The side key marked BOOT.
    Side,
}

/// What has the focus.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Mode {
    /// A button, a map, nothing: letters are shortcuts.
    #[default]
    Keys,
    /// A list: letters look up.
    List,
    Text,
    /// A field for digits: they need no `alt`.
    Number,
    /// `mic` is Ctrl, everything else is typed.
    Terminal,
}

/// What a key press means.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Key {
    Char(char),
    /// Ctrl with a letter, in the terminal.
    Ctrl(char),
    Enter,
    Backspace,
    Escape,
    Tab,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    /// The menu command with this letter.
    Command(char),
    Menu,
    /// Open the symbol sheet.
    Symbols,
    QuickPanel,
    /// Go to the launcher.
    Home,
    Volume,
    /// Silent on or off.
    Silent,
    /// Record while held: true when it starts, false when it ends.
    Voice(bool),
    /// Lock and sleep, or wake.
    Lock,
    PowerMenu,
}

/// A key press on its way to the screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Press {
    pub key: Key,
    /// Shift was on: select while moving, send with Enter.
    pub shift: bool,
    /// Repeated because the key is still down.
    pub repeat: bool,
}

impl From<Key> for Press {
    fn from(key: Key) -> Self {
        Self { key, shift: false, repeat: false }
    }
}

/// A sticky modifier.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Sticky {
    #[default]
    Off,
    /// For the next key.
    Once,
    Locked,
}

#[derive(Clone, Copy, Debug, Default)]
struct Modifier {
    state: Sticky,
    down: bool,
    /// Another key was pressed while it was down.
    used: bool,
    tapped: Option<u64>,
}

impl Modifier {
    fn on(&self) -> bool {
        self.down || self.state != Sticky::Off
    }

    fn press(&mut self) {
        self.down = true;
        self.used = false;
    }

    fn release(&mut self, now: u64) {
        if !core::mem::take(&mut self.down) || self.used {
            return;
        }
        let double = self.tapped.is_some_and(|t| now.saturating_sub(t) <= DOUBLE_MS);
        self.tapped = Some(now);
        self.state = match self.state {
            Sticky::Off => Sticky::Once,
            Sticky::Once if double => Sticky::Locked,
            _ => Sticky::Off,
        };
    }

    /// Another key took the modifier into account.
    fn spend(&mut self) {
        self.used |= self.down;
        if self.state == Sticky::Once {
            self.state = Sticky::Off;
        }
    }
}

/// Two taps within this time count as a double tap.
const DOUBLE_MS: u64 = 350;
/// How long a tapped `sym` waits for a letter before the menu opens.
const SYM_WAIT_MS: u64 = 250;
pub const REPEAT_AFTER_MS: u64 = 400;
/// Two display frames.
const REPEAT_EVERY_MS: u64 = 66;
const POWER_MENU_MS: u64 = 2000;

/// What each letter key prints with `alt`, from `a` to `z`.
const ALT: &[u8; 26] = b"*!9526/:-;'\".,+@#34(_?18)7";

/// What is printed above the letter `c` (`'a'..='z'`).
fn alt_of(c: u8) -> char {
    char::from(ALT.get(usize::from(c.wrapping_sub(b'a'))).copied().unwrap_or(b'?'))
}

/// Up to two key presses that came out of one event.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Presses([Option<Press>; 2]);

impl Presses {
    fn push(&mut self, p: Press) {
        if let Some(slot) = self.0.iter_mut().find(|s| s.is_none()) {
            *slot = Some(p);
        }
    }
}

impl IntoIterator for Presses {
    type Item = Press;
    type IntoIter = core::iter::Flatten<core::array::IntoIter<Option<Press>, 2>>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter().flatten()
    }
}

/// The keyboard's state. Feed it every switch with [`Keyboard::switch`] and
/// call [`Keyboard::poll`] at the time [`Keyboard::due`] names.
#[derive(Clone, Copy, Debug)]
pub struct Keyboard {
    shift: Modifier,
    alt: Modifier,
    ctrl: Modifier,
    /// `sym` went down then, and nothing has used it yet.
    sym_down: Option<u64>,
    sym_held: bool,
    /// `sym` was tapped then and waits for a letter.
    sym_wait: Option<u64>,
    repeat: Option<(Switch, Press, u64)>,
    /// A key whose hold means something else, and since when it is down.
    hold: Option<(Switch, u64)>,
    voice: bool,
    /// Time that makes a press a hold, ms.
    pub hold_ms: u64,
    /// When a held key starts to repeat; `None` for never.
    pub repeat_ms: Option<u64>,
}

impl Default for Keyboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Keyboard {
    #[must_use]
    pub const fn new() -> Self {
        const M: Modifier = Modifier { state: Sticky::Off, down: false, used: false, tapped: None };
        Self {
            shift: M,
            alt: M,
            ctrl: M,
            sym_down: None,
            sym_held: false,
            sym_wait: None,
            repeat: None,
            hold: None,
            voice: false,
            hold_ms: motion::HOLD,
            repeat_ms: Some(REPEAT_AFTER_MS),
        }
    }

    /// Forgets every key that is down: for wake-up, or after lost events.
    pub fn reset(&mut self) {
        *self = Self { hold_ms: self.hold_ms, repeat_ms: self.repeat_ms, ..Self::new() };
    }

    #[must_use]
    pub fn shift(&self) -> Sticky {
        self.shift.state
    }

    /// `Locked` means that E S D F are arrows, unless a text has the focus.
    #[must_use]
    pub fn alt(&self) -> Sticky {
        self.alt.state
    }

    #[must_use]
    pub fn ctrl(&self) -> Sticky {
        self.ctrl.state
    }

    /// `sym` is down, or was tapped and waits for a letter.
    #[must_use]
    pub fn sym(&self) -> bool {
        self.sym_down.is_some() || self.sym_wait.is_some()
    }

    /// Ctrl, tapped on the terminal's strip.
    pub fn tap_ctrl(&mut self, now: u64) {
        self.ctrl.press();
        self.ctrl.release(now);
    }

    /// When [`Keyboard::poll`] has something to do, if ever.
    #[must_use]
    pub fn due(&self) -> Option<u64> {
        let hold = self.hold.map(|(s, t)| t + if s == Switch::Side { POWER_MENU_MS } else { self.hold_ms });
        [
            self.repeat.map(|r| r.2),
            hold,
            self.sym_down.map(|t| t + self.hold_ms),
            self.sym_wait.map(|t| t + SYM_WAIT_MS),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Time passed: holds, repeats, and the menu after a lone `sym`.
    pub fn poll(&mut self, now: u64, mode: Mode) -> Presses {
        let mut out = Presses::default();
        if self.sym_wait.is_some_and(|t| now >= t + SYM_WAIT_MS) {
            self.sym_wait = None;
            out.push(Key::Menu.into());
        }
        if self.sym_down.is_some_and(|t| now >= t + self.hold_ms) {
            self.sym_down = None;
            out.push(Key::QuickPanel.into());
        }
        if let Some((s, t)) = self.hold {
            if s == Switch::Side && now >= t + POWER_MENU_MS {
                self.hold = None;
                out.push(Key::PowerMenu.into());
            } else if s != Switch::Side && now >= t + self.hold_ms {
                self.hold = None;
                match s {
                    Switch::Backspace => out.push(Key::Home.into()),
                    Switch::Dollar => out.push(Key::Silent.into()),
                    Switch::Mic => {
                        self.voice = true;
                        out.push(Key::Voice(true).into());
                    }
                    _ => {}
                }
            }
        }
        if let Some((_, p, at)) = &mut self.repeat
            && now >= *at
        {
            // Backspace only repeats while there is text to delete.
            if p.key != Key::Backspace || typing(mode) {
                out.push(Press { repeat: true, ..*p });
            }
            *at = now + REPEAT_EVERY_MS;
        }
        out
    }

    /// A key went down or up.
    pub fn switch(&mut self, s: Switch, down: bool, now: u64, mode: Mode) -> Presses {
        if down { self.down(s, now, mode) } else { self.up(s, now, mode) }
    }

    fn down(&mut self, s: Switch, now: u64, mode: Mode) -> Presses {
        let mut out = Presses::default();
        self.repeat = None;
        match s {
            Switch::Shift => self.shift.press(),
            Switch::Alt => self.alt.press(),
            Switch::Sym => {
                self.sym_down = Some(now);
                self.sym_held = true;
            }
            Switch::Mic if mode == Mode::Terminal => {
                if self.alt.on() {
                    self.alt.spend();
                    out.push(Key::Escape.into());
                } else {
                    self.ctrl.press();
                }
            }
            Switch::Mic if self.alt.on() || mode == Mode::Number => {
                self.alt.spend();
                out.push(Key::Char('0').into());
            }
            Switch::Mic | Switch::Side => self.hold = Some((s, now)),
            Switch::Dollar if self.alt.on() => {
                self.alt.spend();
                out.push(Key::Volume.into());
            }
            // Where nothing is typed, the hold must not type first.
            Switch::Dollar if !typing(mode) => self.hold = Some((s, now)),
            Switch::Letter(_) if self.sym_held || self.sym_wait.is_some() => {
                (self.sym_down, self.sym_wait) = (None, None);
                if let Switch::Letter(c) = s {
                    out.push(Key::Command(char::from(c.to_ascii_uppercase())).into());
                }
            }
            _ => {
                if self.sym_wait.take().is_some() {
                    out.push(Key::Menu.into());
                }
                self.sym_down = None;
                if s == Switch::Backspace && !typing(mode) {
                    self.hold = Some((s, now));
                }
                let press = self.meaning(s, mode);
                if matches!(
                    press.key,
                    Key::Up | Key::Down | Key::Left | Key::Right | Key::PageUp | Key::PageDown | Key::Backspace
                ) {
                    self.repeat = self.repeat_ms.map(|ms| (s, press, now + ms));
                }
                out.push(press);
            }
        }
        out
    }

    fn up(&mut self, s: Switch, now: u64, mode: Mode) -> Presses {
        let mut out = Presses::default();
        if self.repeat.is_some_and(|r| r.0 == s) {
            self.repeat = None;
        }
        let held = self.hold.take_if(|h| h.0 == s).is_some();
        match s {
            Switch::Shift => self.shift.release(now),
            Switch::Alt => self.alt.release(now),
            Switch::Sym => {
                self.sym_held = false;
                if self.sym_down.take().is_some() {
                    if self.sym_wait.take().is_none() {
                        self.sym_wait = Some(now);
                    } else if typing(mode) {
                        out.push(Key::Symbols.into());
                    } else {
                        out.push(Key::Menu.into());
                    }
                }
            }
            Switch::Mic => {
                self.ctrl.release(now);
                if core::mem::take(&mut self.voice) {
                    out.push(Key::Voice(false).into());
                }
            }
            Switch::Side if held => out.push(Key::Lock.into()),
            Switch::Dollar if held => out.push(Key::Char('$').into()),
            _ => {}
        }
        out
    }

    /// A key that is not a modifier, with the modifiers that are on.
    fn meaning(&mut self, s: Switch, mode: Mode) -> Press {
        let (shift, alt) = (self.shift.on(), self.alt.on());
        let arrows = self.alt.state == Sticky::Locked && !self.alt.down && !typing(mode);
        // Holding `alt` in a list turns pages.
        let pages = self.alt.down && mode == Mode::List;
        let key = match s {
            Switch::Letter(b'e') if arrows => Key::Up,
            Switch::Letter(b's') if arrows => Key::Left,
            Switch::Letter(b'd') if arrows => Key::Down,
            Switch::Letter(b'f') if arrows => Key::Right,
            Switch::Letter(b'e') if pages => Key::PageUp,
            Switch::Letter(b'd') if pages => Key::PageDown,
            Switch::Letter(c) if self.ctrl.on() => Key::Ctrl(char::from(c)),
            Switch::Letter(c) if alt || (mode == Mode::Number && alt_of(c).is_ascii_digit()) => Key::Char(alt_of(c)),
            Switch::Letter(c) if shift => Key::Char(char::from(c.to_ascii_uppercase())),
            Switch::Letter(c) => Key::Char(char::from(c)),
            Switch::Space => Key::Char(' '),
            Switch::Dollar => Key::Char('$'),
            Switch::Enter => Key::Enter,
            _ => Key::Backspace,
        };
        self.shift.spend();
        self.alt.spend();
        self.ctrl.spend();
        Press { key, shift, repeat: false }
    }
}

/// Whether keys type in this mode.
#[must_use]
pub const fn typing(mode: Mode) -> bool {
    matches!(mode, Mode::Text | Mode::Number | Mode::Terminal)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::{string::String, vec::Vec};

    const L: fn(char) -> Switch = |c| Switch::Letter(c as u8);

    /// Presses and releases `keys` one after the other, 100 ms apart.
    fn tap(k: &mut Keyboard, now: &mut u64, mode: Mode, keys: &[Switch]) -> Vec<Key> {
        let mut out = Vec::new();
        for s in keys {
            for down in [true, false] {
                *now += 50;
                out.extend(k.poll(*now, mode).into_iter().map(|p| p.key));
                out.extend(k.switch(*s, down, *now, mode).into_iter().map(|p| p.key));
            }
        }
        out
    }

    /// The second characters, read from the packet's own key map.
    #[test]
    fn alt_characters_match_the_packet() {
        let src =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../design/tools/sheets.py")).unwrap();
        let map = &src[src.find("KEYS = ").unwrap()..src.find("def save").unwrap()];
        let mut n = 0;
        for zip in map.split("zip(\"").skip(1) {
            let (letters, rest) = zip.split_once("\", \"").unwrap();
            let marks = rest.replace("\\\"", "\"");
            for (l, m) in letters.chars().zip(marks.chars()) {
                assert_eq!(alt_of(l.to_ascii_lowercase() as u8), m, "{l}");
                n += 1;
            }
        }
        assert_eq!(n, 26);
    }

    #[test]
    fn modifiers_stick_for_one_key_or_until_tapped_again() {
        let (mut k, mut t) = (Keyboard::new(), 0);
        use Switch::{Alt, Shift};
        let keys = [Shift, L('a'), L('b'), Alt, L('w'), L('w'), Shift, Shift, L('x'), L('y'), Shift, L('z')];
        let got: String = tap(&mut k, &mut t, Mode::Text, &keys)
            .iter()
            .map(|k| if let Key::Char(c) = k { *c } else { '~' })
            .collect();
        assert_eq!(got, "Ab1wXYz");
        // A tap that is changed for another one much later only cancels.
        tap(&mut k, &mut t, Mode::Text, &[Shift]);
        t += 1000;
        assert_eq!(tap(&mut k, &mut t, Mode::Text, &[Shift, L('q')]), [Key::Char('q')]);
    }

    #[test]
    fn held_modifiers_apply_and_do_not_stick() {
        let mut k = Keyboard::new();
        k.switch(Switch::Shift, true, 0, Mode::Text);
        assert_eq!(
            k.switch(L('a'), true, 10, Mode::Text),
            Presses([Some(Press { key: Key::Char('A'), shift: true, repeat: false }), None])
        );
        k.switch(L('a'), false, 20, Mode::Text);
        k.switch(Switch::Shift, false, 30, Mode::Text);
        assert_eq!(k.shift(), Sticky::Off);
    }

    #[test]
    fn alt_twice_gives_arrows() {
        let (mut k, mut t) = (Keyboard::new(), 0);
        let keys = [Switch::Alt, Switch::Alt, L('e'), L('s'), L('d'), L('f'), L('w'), Switch::Alt, L('e')];
        use Key::{Char, Down, Left, Right, Up};
        assert_eq!(tap(&mut k, &mut t, Mode::List, &keys), [Up, Left, Down, Right, Char('1'), Char('e')]);
        // In a text they type what is printed.
        let typed = tap(&mut k, &mut t, Mode::Text, &keys);
        assert_eq!(typed, [Char('2'), Char('4'), Char('5'), Char('6'), Char('1'), Char('e')]);
        // Number fields need no alt, and letters without a digit still type.
        assert_eq!(
            tap(&mut k, &mut t, Mode::Number, &[L('e'), Switch::Mic, L('b')]),
            [Char('2'), Char('0'), Char('b')]
        );
    }

    #[test]
    fn sym_is_menu_command_symbols_or_quick_panel() {
        let (mut k, mut t) = (Keyboard::new(), 0);
        assert_eq!(tap(&mut k, &mut t, Mode::Text, &[Switch::Sym, L('n')]), [Key::Command('N')]);
        assert_eq!(tap(&mut k, &mut t, Mode::Text, &[Switch::Sym, Switch::Sym]), [Key::Symbols]);
        assert!(!k.sym());
        tap(&mut k, &mut t, Mode::Text, &[Switch::Sym]);
        assert!(k.sym());
        let due = k.due().unwrap();
        assert!(k.poll(due - 1, Mode::Text).into_iter().next().is_none());
        assert_eq!(k.poll(due, Mode::Text).into_iter().next().unwrap().key, Key::Menu);
        k.switch(Switch::Sym, true, 5000, Mode::List);
        assert_eq!(k.poll(5500, Mode::List).into_iter().next().unwrap().key, Key::QuickPanel);
        assert_eq!(k.switch(Switch::Sym, false, 5600, Mode::List), Presses::default());
        // Held together with a letter.
        k.switch(Switch::Sym, true, 6000, Mode::List);
        assert_eq!(k.switch(L('x'), true, 6100, Mode::List).into_iter().next().unwrap().key, Key::Command('X'));
        k.switch(Switch::Sym, false, 6200, Mode::List);
        assert_eq!(k.due(), None);
    }

    #[test]
    fn backspace_repeats_in_text_and_goes_home_elsewhere() {
        let mut k = Keyboard::new();
        k.switch(Switch::Backspace, true, 0, Mode::Text);
        assert!(k.poll(REPEAT_AFTER_MS, Mode::Text).into_iter().next().unwrap().repeat);
        k.switch(Switch::Backspace, false, 600, Mode::Text);
        assert_eq!(k.due(), None);
        k.switch(Switch::Backspace, true, 1000, Mode::List);
        let all: Vec<Key> = (1000..1600).flat_map(|t| k.poll(t, Mode::List)).map(|p| p.key).collect();
        assert_eq!(all, [Key::Home]);
    }

    #[test]
    fn terminal_keys() {
        let (mut k, mut t) = (Keyboard::new(), 0);
        let keys = [Switch::Mic, L('c'), L('c'), Switch::Alt, Switch::Mic, Switch::Dollar, Switch::Side];
        use Key::{Char, Ctrl, Escape, Lock};
        assert_eq!(tap(&mut k, &mut t, Mode::Terminal, &keys), [Ctrl('c'), Char('c'), Escape, Char('$'), Lock]);
        assert_eq!(tap(&mut k, &mut t, Mode::Keys, &[Switch::Alt, Switch::Dollar]), [Key::Volume]);
    }

    #[test]
    fn holding_mic_records() {
        let mut k = Keyboard::new();
        k.switch(Switch::Mic, true, 0, Mode::Text);
        assert_eq!(k.poll(500, Mode::Text).into_iter().next().unwrap().key, Key::Voice(true));
        assert_eq!(k.switch(Switch::Mic, false, 900, Mode::Text).into_iter().next().unwrap().key, Key::Voice(false));
    }
}
