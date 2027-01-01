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
    /// Program text: as [`Mode::Text`], and `mic` with a letter is a sign.
    Code,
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
    /// Alt with a character, in the terminal. As the next two, only an external
    /// keyboard has it.
    Alt(char),
    /// F1 to F12, in the terminal.
    Function(u8),
    /// The letter before the caret gets its next accent: `alt` with the space
    /// bar, in a text. A space where there is none.
    Accent,
    /// Deletes what stands behind the caret.
    Delete,
    /// In code: the sign that belongs to this letter, see `r07-signs`.
    Sign(char),
    Enter,
    Backspace,
    /// Back, also out of a text, where [`Key::Backspace`] deletes.
    Leave,
    Escape,
    Tab,
    Up,
    Down,
    Left,
    Right,
    /// The ends of the line, while `mic` twice moves the caret.
    LineStart,
    LineEnd,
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
    /// The screen reader says again what has the focus; twice within a moment,
    /// letter by letter. The only way to hear something hidden.
    Speak,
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
/// How long a tapped `mic` waits in code before the sheet of signs opens.
const SIGN_WAIT_MS: u64 = 250;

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
    /// `mic` was tapped in a text then: a second tap moves the caret, and in
    /// code a letter is a sign.
    mic_wait: Option<u64>,
    /// `mic` is down in code, and no letter was pressed with it.
    mic_down: bool,
    /// E S D F W R move the caret.
    caret: bool,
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
            mic_wait: None,
            mic_down: false,
            caret: false,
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

    /// `mic` was tapped twice: E S D F are arrows in the text, W and R go to
    /// the ends of the line.
    #[must_use]
    pub fn moves_caret(&self) -> bool {
        self.caret
    }

    /// The next letter is a sign of code.
    #[must_use]
    pub fn signs(&self, mode: Mode) -> bool {
        mode == Mode::Code && (self.mic_down || self.mic_wait.is_some())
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
            self.mic_wait.map(|t| t + SIGN_WAIT_MS),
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
        if self.mic_wait.is_some_and(|t| now >= t + SIGN_WAIT_MS) {
            self.mic_wait = None;
            if mode == Mode::Code {
                out.push(Key::Symbols.into());
            }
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
        let tapped = self.mic_wait.take().is_some();
        if self.caret {
            if let Some(p) = self.caret_key(s, mode) {
                if !matches!(p.key, Key::LineStart | Key::LineEnd) {
                    self.repeat = self.repeat_ms.map(|ms| (s, p, now + ms));
                }
                out.push(p);
                return out;
            }
            if s != Switch::Shift {
                self.caret = false;
                // Shift was for selecting, not for this key.
                self.shift = Modifier { tapped: None, state: Sticky::Off, ..self.shift };
                if s == Switch::Mic {
                    return out;
                }
            }
        }
        match s {
            // Before `mic` gets another meaning: the second tap.
            Switch::Mic if tapped && matches!(mode, Mode::Text | Mode::Code) => self.caret = true,
            Switch::Letter(c) if mode == Mode::Code && (tapped || self.mic_down) => {
                self.mic_down = false;
                // `sym` keeps its meaning even then.
                if self.sym_held || self.sym_wait.is_some() {
                    (self.sym_down, self.sym_wait) = (None, None);
                    out.push(Key::Command(char::from(c.to_ascii_uppercase())).into());
                } else {
                    out.push(Key::Sign(char::from(c)).into());
                }
            }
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
            Switch::Mic if mode == Mode::Code => self.mic_down = true,
            Switch::Mic | Switch::Side => self.hold = Some((s, now)),
            Switch::Dollar if self.alt.on() => {
                self.alt.spend();
                out.push(Key::Volume.into());
            }
            // Where nothing is typed, the hold must not type first.
            Switch::Dollar if !typing(mode) => self.hold = Some((s, now)),
            Switch::Space if self.sym_held || self.sym_wait.is_some() => {
                (self.sym_down, self.sym_wait) = (None, None);
                out.push(Key::Speak.into());
            }
            Switch::Backspace if self.sym_held || self.sym_wait.is_some() => {
                (self.sym_down, self.sym_wait) = (None, None);
                out.push(Key::Leave.into());
                // Held it goes Home, also where the key alone deletes: the way
                // out of a page that takes every other key.
                self.hold = Some((s, now));
            }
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
                if core::mem::take(&mut self.mic_down) || held && mode == Mode::Text {
                    self.mic_wait = Some(now);
                }
            }
            Switch::Side if held => out.push(Key::Lock.into()),
            Switch::Dollar if held => out.push(Key::Char('$').into()),
            _ => {}
        }
        out
    }

    /// What a key does while `mic` twice moves the caret, if anything.
    fn caret_key(&self, s: Switch, mode: Mode) -> Option<Press> {
        if !matches!(mode, Mode::Text | Mode::Code) || self.sym_held || self.sym_wait.is_some() || self.alt.on() {
            return None;
        }
        let key = match s {
            Switch::Letter(b'e') => Key::Up,
            Switch::Letter(b's') => Key::Left,
            Switch::Letter(b'd') => Key::Down,
            Switch::Letter(b'f') => Key::Right,
            Switch::Letter(b'w') => Key::LineStart,
            Switch::Letter(b'r') => Key::LineEnd,
            _ => return None,
        };
        // Shift is not spent: a selection takes more than one step.
        Some(Press { key, shift: self.shift.on(), repeat: false })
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
            // Not while `alt` is locked: then somebody types numbers.
            Switch::Space if alt && mode == Mode::Text && self.alt.state != Sticky::Locked => Key::Accent,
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
    matches!(mode, Mode::Text | Mode::Code | Mode::Number | Mode::Terminal)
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

    /// It can say a password aloud, so nothing but this may lead to it.
    #[test]
    fn sym_and_space_speak_everywhere() {
        use Mode::{Code, List, Number, Terminal, Text};
        for mode in [Mode::Keys, List, Text, Code, Number, Terminal] {
            let (mut k, mut t) = (Keyboard::new(), 0);
            assert_eq!(tap(&mut k, &mut t, mode, &[Switch::Sym, Switch::Space]), [Key::Speak], "{mode:?}");
            assert_eq!(tap(&mut k, &mut t, mode, &[Switch::Space]), [Key::Char(' ')], "{mode:?}");
            k.switch(Switch::Sym, true, 5000, mode);
            assert_eq!(k.switch(Switch::Space, true, 5010, mode).into_iter().next().unwrap().key, Key::Speak);
            k.switch(Switch::Space, false, 5020, mode);
            assert_eq!(k.switch(Switch::Sym, false, 5030, mode), Presses::default());
            assert_eq!(k.due(), None);
        }
    }

    #[test]
    fn alt_and_space_give_an_accent_in_a_text() {
        let (mut k, mut t) = (Keyboard::new(), 0);
        let keys = [L('u'), Switch::Alt, Switch::Space, Switch::Space];
        assert_eq!(tap(&mut k, &mut t, Mode::Text, &keys), [Key::Char('u'), Key::Accent, Key::Char(' ')]);
        k.switch(Switch::Alt, true, 9000, Mode::Text);
        for _ in 0..3 {
            assert_eq!(tap(&mut k, &mut t, Mode::Text, &[Switch::Space]), [Key::Accent]);
        }
        k.switch(Switch::Alt, false, 9100, Mode::Text);
        for mode in [Mode::List, Mode::Code, Mode::Number, Mode::Terminal, Mode::Keys] {
            assert_eq!(tap(&mut k, &mut t, mode, &[Switch::Alt, Switch::Space]), [Key::Char(' ')], "{mode:?}");
        }
        // Numbers with spaces between them.
        let keys = [Switch::Alt, Switch::Alt, L('w'), Switch::Space, L('e')];
        assert_eq!(tap(&mut k, &mut t, Mode::Text, &keys), [Key::Char('1'), Key::Char(' '), Key::Char('2')]);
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
    fn mic_and_a_letter_is_a_sign_in_code_only() {
        use Key::{Char, Sign, Symbols};
        let (mut k, mut t) = (Keyboard::new(), 0);
        let keys = [Switch::Mic, L('q'), L('q'), Switch::Dollar];
        assert_eq!(tap(&mut k, &mut t, Mode::Code, &keys), [Sign('q'), Char('q'), Char('$')]);
        assert_eq!(tap(&mut k, &mut t, Mode::Text, &keys), [Char('q'), Char('q'), Char('$')]);
        // Held down with it, and more than once.
        k.switch(Switch::Mic, true, 9000, Mode::Code);
        assert!(k.signs(Mode::Code) && !k.signs(Mode::Text));
        assert_eq!(k.switch(L('y'), true, 9100, Mode::Code).into_iter().next().unwrap().key, Sign('y'));
        k.switch(L('y'), false, 9150, Mode::Code);
        k.switch(Switch::Mic, false, 9200, Mode::Code);
        assert_eq!(k.due(), None);
        // Alone it opens the sheet, a quarter second later; `sym` twice too.
        t = 10_000;
        assert_eq!(tap(&mut k, &mut t, Mode::Code, &[Switch::Mic]), []);
        let due = k.due().unwrap();
        assert_eq!(due, t + 250);
        assert_eq!(k.poll(due, Mode::Code).into_iter().next().unwrap().key, Symbols);
        assert_eq!(k.due(), None);
        t += 1000;
        assert_eq!(tap(&mut k, &mut t, Mode::Code, &[Switch::Sym, Switch::Sym]), [Symbols]);
        // In other texts a lone tap does nothing.
        assert_eq!(tap(&mut k, &mut t, Mode::Text, &[Switch::Mic]), []);
        assert_eq!(k.poll(t + 1000, Mode::Text), Presses::default());
        // `alt` `mic` stays 0.
        assert_eq!(tap(&mut k, &mut t, Mode::Code, &[Switch::Alt, Switch::Mic]), [Char('0')]);
    }

    #[test]
    fn mic_twice_moves_the_caret() {
        use Key::{Char, Command, Down, Left, LineEnd, LineStart, Right, Up};
        for mode in [Mode::Text, Mode::Code] {
            let (mut k, mut t) = (Keyboard::new(), 0);
            let on = [Switch::Mic, Switch::Mic];
            assert_eq!(tap(&mut k, &mut t, mode, &on), []);
            assert!(k.moves_caret());
            let keys = ['e', 's', 'd', 'f', 'w', 'r'].map(L);
            assert_eq!(tap(&mut k, &mut t, mode, &keys), [Up, Left, Down, Right, LineStart, LineEnd]);
            // Another key ends it and does its own work.
            assert_eq!(tap(&mut k, &mut t, mode, &[L('a'), L('e')]), [Char('a'), Char('e')]);
            assert!(!k.moves_caret());
            // Shift selects until the end, and does not get into the text.
            tap(&mut k, &mut t, mode, &on);
            tap(&mut k, &mut t, mode, &[Switch::Shift]);
            for c in ['s', 's'] {
                t += 100;
                let p = k.switch(L(c), true, t, mode).into_iter().next().unwrap();
                assert!(p.shift && p.key == Left);
                k.switch(L(c), false, t + 20, mode);
            }
            assert_eq!(tap(&mut k, &mut t, mode, &[L('x')]), [Char('x')]);
            // `mic` once more ends it without anything else.
            tap(&mut k, &mut t, mode, &on);
            assert_eq!(tap(&mut k, &mut t, mode, &[Switch::Mic]), []);
            assert_eq!(k.poll(t + 1000, mode), Presses::default());
            assert!(!k.moves_caret());
            // The commands go on working, to copy what was selected.
            tap(&mut k, &mut t, mode, &on);
            assert_eq!(tap(&mut k, &mut t, mode, &[Switch::Sym, L('c')]), [Command('C')]);
            // A held key repeats, and outside of a text letters are letters.
            tap(&mut k, &mut t, mode, &on);
            k.switch(L('s'), true, t + 10, mode);
            assert_eq!(k.poll(t + 500, mode).into_iter().next().unwrap().key, Left);
            k.switch(L('s'), false, t + 510, mode);
            t += 600;
            assert_eq!(tap(&mut k, &mut t, Mode::List, &[L('s')]), [Char('s')]);
            assert!(!k.moves_caret());
        }
    }

    /// `sym` tapped or held with it, and in every mode.
    #[test]
    fn sym_and_backspace_leave_a_text() {
        use Switch::{Backspace, Mic, Sym};
        for mode in [Mode::Text, Mode::Code, Mode::Number, Mode::Terminal, Mode::List, Mode::Keys] {
            let (mut k, mut t) = (Keyboard::new(), 0);
            assert_eq!(tap(&mut k, &mut t, mode, &[Sym, Backspace]), [Key::Leave], "{mode:?}");
            k.switch(Sym, true, 5000, mode);
            assert_eq!(k.switch(Backspace, true, 5100, mode).into_iter().next().unwrap().key, Key::Leave);
            // Held, it does not go on to delete, but goes Home, once.
            assert!(k.poll(5200, mode).into_iter().next().is_none());
            assert_eq!(k.poll(5700, mode).into_iter().map(|p| p.key).collect::<Vec<_>>(), [Key::Home], "{mode:?}");
            assert!(k.poll(9000, mode).into_iter().next().is_none());
            k.switch(Backspace, false, 9100, mode);
            assert!(k.switch(Sym, false, 9200, mode).into_iter().next().is_none());
        }
        // Also while the caret is being moved.
        let (mut k, mut t) = (Keyboard::new(), 0);
        assert_eq!(tap(&mut k, &mut t, Mode::Text, &[Mic, Mic, Sym, Backspace]), [Key::Leave]);
        assert!(!k.moves_caret());
    }

    #[test]
    fn holding_mic_records() {
        let mut k = Keyboard::new();
        k.switch(Switch::Mic, true, 0, Mode::Text);
        assert_eq!(k.poll(500, Mode::Text).into_iter().next().unwrap().key, Key::Voice(true));
        assert_eq!(k.switch(Switch::Mic, false, 900, Mode::Text).into_iter().next().unwrap().key, Key::Voice(false));
    }
}
