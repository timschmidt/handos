//! Keys to bytes, as xterm sends them.
//!
//! The keyboard of the T-Deck Pro has letters, and on `alt` the digits and
//! `# ( ) _ - + @ * / : ; ' " ? ! , .`. What a shell needs beyond that comes
//! from the strip and the symbol sheet, or from here:
//!
//! - **Ctrl with a digit** makes the control characters whose own symbol is
//!   missing, as xterm has always done: Ctrl-2 is NUL, 3 is Escape, 4 is
//!   Ctrl-`\`, 5 is Ctrl-`]`, 6 is Ctrl-`^`, 7 is Ctrl-`_`, 8 is Delete.
//! - **Function keys** are digits after an `Fn` key on screen, see
//!   [`Key::function`]: 1 to 9, 0 for F10, - for F11, + for F12.

use crate::term::{KeyModes, Terminal};

/// A key, after the keyboard's own layers were applied.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Right,
    Left,
    Home,
    End,
    Insert,
    Delete,
    PageUp,
    PageDown,
    /// 1 to 12.
    F(u8),
    /// A key of the numeric block: `0` to `9`, `.`, `,`, `+`, `-`, `*`, `/` or `=`.
    Keypad(char),
    KeypadEnter,
}

impl Key {
    /// The function key for a digit, `-` or `+`.
    pub fn function(ch: char) -> Option<Key> {
        match ch {
            '1'..='9' => Some(Key::F(ch as u8 - b'0')),
            '0' => Some(Key::F(10)),
            '-' => Some(Key::F(11)),
            '+' | '=' => Some(Key::F(12)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

impl Mods {
    pub const NONE: Mods = Mods { shift: false, alt: false, ctrl: false };
    pub const CTRL: Mods = Mods { ctrl: true, ..Mods::NONE };
    pub const ALT: Mods = Mods { alt: true, ..Mods::NONE };
    pub const SHIFT: Mods = Mods { shift: true, ..Mods::NONE };

    fn number(self) -> u8 {
        1 + self.shift as u8 + 2 * self.alt as u8 + 4 * self.ctrl as u8
    }
}

/// The bytes of one key. Empty if the key has none.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Bytes {
    buf: [u8; 8],
    len: u8,
}

impl Bytes {
    pub fn as_slice(&self) -> &[u8] {
        &self.buf[..self.len as usize]
    }

    fn add(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.buf[self.len as usize] = b;
            self.len += 1;
        }
    }
}

/// The bytes that `key` sends in these modes.
pub fn encode(key: Key, mods: Mods, modes: KeyModes) -> Bytes {
    let mut out = Bytes::default();
    let escape = |out: &mut Bytes| {
        if mods.alt {
            out.add(b"\x1b");
        }
    };
    // CSI or SS3 with a final letter; with modifiers always CSI.
    let letter = |out: &mut Bytes, last: u8, ss3: bool| match mods.number() {
        1 => out.add(&[0x1b, if ss3 { b'O' } else { b'[' }, last]),
        n => out.add(&[0x1b, b'[', b'1', b';', b'0' + n, last]),
    };
    let tilde = |out: &mut Bytes, number: u8| {
        out.add(b"\x1b[");
        if number >= 10 {
            out.add(&[b'0' + number / 10]);
        }
        out.add(&[b'0' + number % 10]);
        if mods.number() > 1 {
            out.add(&[b';', b'0' + mods.number()]);
        }
        out.add(b"~");
    };
    match key {
        Key::Char(ch) => {
            escape(&mut out);
            match control(ch).filter(|_| mods.ctrl) {
                Some(c) => out.add(&[c]),
                None => out.add(ch.encode_utf8(&mut [0; 4]).as_bytes()),
            }
        }
        Key::KeypadEnter if modes.app_keypad => letter(&mut out, b'M', true),
        Key::Enter | Key::KeypadEnter => {
            escape(&mut out);
            out.add(if modes.newline { b"\r\n" } else { b"\r" });
        }
        Key::Tab if mods.shift => {
            escape(&mut out);
            out.add(b"\x1b[Z");
        }
        Key::Tab => {
            escape(&mut out);
            out.add(b"\t");
        }
        Key::Backspace => {
            escape(&mut out);
            out.add(if mods.ctrl { b"\x08" } else { b"\x7f" });
        }
        Key::Escape => {
            escape(&mut out);
            out.add(b"\x1b");
        }
        Key::Up => letter(&mut out, b'A', modes.app_cursor),
        Key::Down => letter(&mut out, b'B', modes.app_cursor),
        Key::Right => letter(&mut out, b'C', modes.app_cursor),
        Key::Left => letter(&mut out, b'D', modes.app_cursor),
        Key::Home => letter(&mut out, b'H', modes.app_cursor),
        Key::End => letter(&mut out, b'F', modes.app_cursor),
        Key::Insert => tilde(&mut out, 2),
        Key::Delete => tilde(&mut out, 3),
        Key::PageUp => tilde(&mut out, 5),
        Key::PageDown => tilde(&mut out, 6),
        Key::F(n @ 1..=4) => letter(&mut out, b'O' + n, true),
        Key::F(5) => tilde(&mut out, 15),
        Key::F(n @ 6..=10) => tilde(&mut out, 11 + n),
        Key::F(n @ 11..=12) => tilde(&mut out, 12 + n),
        Key::F(_) => {}
        Key::Keypad(ch) => {
            let code = match ch {
                '0'..='9' => b'p' + (ch as u8 - b'0'),
                '*'..='/' => b'j' + (ch as u8 - b'*'),
                '=' => b'X',
                _ => return out,
            };
            if modes.app_keypad {
                letter(&mut out, code, true);
            } else {
                escape(&mut out);
                out.add(&[ch as u8]);
            }
        }
    }
    out
}

/// The control character for Ctrl with a character.
fn control(ch: char) -> Option<u8> {
    Some(match ch {
        'a'..='z' | 'A'..='Z' | '@' | '[' | '\\' | ']' | '^' | '_' => ch as u8 & 0x1f,
        ' ' | '2' | '`' => 0,
        '3'..='7' => ch as u8 - b'3' + 0x1b,
        '/' | '-' => 0x1f,
        '8' | '?' => 0x7f,
        _ => return None,
    })
}

impl Terminal<'_> {
    /// The bytes that a key sends now.
    pub fn key(&self, key: Key, mods: Mods) -> Bytes {
        encode(key, mods, self.key_modes())
    }

    /// Hand pasted text to `send` in pieces, as the program expects it.
    ///
    /// Line ends become Enter. Control characters are dropped: with them, text
    /// from a web page could end the paste and type commands.
    pub fn paste(&self, text: &str, mut send: impl FnMut(&[u8])) {
        let bracketed = self.key_modes().bracketed_paste;
        if bracketed {
            send(b"\x1b[200~");
        }
        let mut rest = text;
        while let Some(at) = rest.find(|c: char| c.is_control() && c != '\t') {
            if at > 0 {
                send(&rest.as_bytes()[..at]);
            }
            let tail = &rest[at..];
            let skip = if tail.starts_with("\r\n") { 2 } else { tail.chars().next().map_or(1, char::len_utf8) };
            if tail.starts_with(['\r', '\n']) {
                send(b"\r");
            }
            rest = &tail[skip..];
        }
        if !rest.is_empty() {
            send(rest.as_bytes());
        }
        if bracketed {
            send(b"\x1b[201~");
        }
    }

    /// What to send when the terminal gains or loses the focus.
    pub fn focus(&self, on: bool) -> &'static [u8] {
        match (self.key_modes().focus_reports, on) {
            (false, _) => b"",
            (true, true) => b"\x1b[I",
            (true, false) => b"\x1b[O",
        }
    }
}
