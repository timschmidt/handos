//! `81-pin`: opens the device, the vault and private notes, and sets a new
//! PIN.

use super::Id;
use super::parts::{Face, pad_key, pad_place};
use crate::screen::{Cx, Nav, Screen};
use crate::services::{ERASE_AFTER, Lock, Pref, Tries};
use hand_ui::font::{HEAD, SMALL};
use hand_ui::{Button, Ink, Key, Mode, Rect, Str, TextBuf, Ui, icons, text};

/// Arguments of [`Id::Pin`].
pub mod what {
    pub const DEVICE: u32 = 0;
    pub const VAULT: u32 = 1;
    pub const NOTES: u32 = 2;
    /// Choose a new one.
    pub const NEW: u32 = 3;
    /// Ask before the security page opens.
    pub const SECURITY: u32 = 4;
}

const LONGEST: usize = 8;
const SHORTEST: usize = 4;

#[derive(Default)]
pub struct Pin {
    what: u32,
    typed: Str<LONGEST>,
    /// A new PIN is typed twice: nobody sees it, and a slip would lock its
    /// owner out.
    first: Str<LONGEST>,
}

impl Drop for Pin {
    fn drop(&mut self) {
        self.typed.wipe();
        self.first.wipe();
    }
}

impl Pin {
    fn accept(&mut self, cx: &mut Cx<'_>) -> Nav {
        let lock = match self.what {
            what::VAULT => Lock::Vault,
            what::NOTES => Lock::Notes,
            _ => Lock::Device,
        };
        if self.typed.len() < SHORTEST {
            cx.toast(cx.s.pin_too_short);
            return Nav::Stay;
        }
        if self.what == what::NEW {
            if self.first.is_empty() {
                self.first = self.typed;
                self.typed.wipe();
                return Nav::Stay;
            }
            if self.first == self.typed {
                cx.sys.set_pin(&self.typed);
                cx.toast(cx.s.pin_stored);
                return Nav::Back;
            }
            cx.toast(cx.s.pin_differs);
            self.first.wipe();
            self.typed.wipe();
            return Nav::Stay;
        }
        let right = cx.sys.try_pin(lock, &self.typed);
        self.typed.wipe();
        match right {
            true if self.what == what::SECURITY => Nav::Replace(Id::SettingsPage, super::settings::SECURITY),
            true => Nav::Back,
            false => Nav::Stay,
        }
    }

    fn leave(&self) -> Nav {
        // Behind the PIN of the device lies the lock screen, not the app.
        if self.what == what::DEVICE { Nav::Replace(Id::Lock, 0) } else { Nav::Back }
    }
}

impl Screen for Pin {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.what = arg;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let new = self.what == what::NEW;
        ui.set_mode(Mode::Number);
        ui.c.image(112, 16, &icons::LOCK, Ink::Black);
        ui.c.text_centre(120, 42, if new { s.new_pin } else { s.enter_pin }, &HEAD, Ink::Black);
        let count = self.typed.len().max(6) as i32;
        let x = 120 - (count * 20 - 6) / 2;
        for i in 0..count {
            let r = Rect::new(x + i * 20, 70, 14, 14);
            if i < self.typed.len() as i32 {
                ui.c.disc(r, Ink::Black);
            } else {
                ui.c.ring(r, 1, Ink::Black);
            }
        }
        let Tries { wrong, wait } = if new { Tries::default() } else { cx.sys.tries() };
        let mut line: Str<64> = Str::new();
        if !self.first.is_empty() {
            line.push_str(s.pin_again);
        } else if wait > 0 {
            line = text!("{} {}", s.try_again_in, crate::strings::span(wait));
            ui.wake_at(ui.now + 1000);
        } else if wrong > 0 {
            line.push_str(s.wrong_pin);
        }
        // A number of tries counts down only where something happens at zero.
        if wrong > 0 && wrong < ERASE_AFTER && cx.sys.pref(Pref::EraseVault) != 0 {
            line.push_str(" · ");
            line.push_str(&s.count((ERASE_AFTER - wrong) as usize, s.tries_left));
        }
        ui.c.text_centre(120, 96, &line, &SMALL, Ink::Black);

        let mut key = match ui.press().map(|p| p.key) {
            Some(Key::Char(c)) if c.is_ascii_digit() => Some(c),
            Some(Key::Backspace) => Some('<'),
            _ => None,
        };
        if key.is_some() {
            ui.take();
        }
        for (i, c) in "123456789x0<".chars().enumerate() {
            let face = match c {
                'x' => Face::Word(s.cancel),
                '<' => Face::Icon(&icons::ERASE),
                _ => Face::Digit("1234567890".get(if c == '0' { 9..10 } else { i..i + 1 }).unwrap_or("")),
            };
            if pad_key(ui, pad_place(i, 114), &face) {
                key = Some(c);
            }
        }
        let word = if new && self.first.is_empty() {
            s.next
        } else if new {
            s.done
        } else {
            s.unlock_word
        };
        let mut unlock = Button::new(word).enter();
        if wait > 0 {
            unlock = unlock.disabled(&line);
        }
        let enter = ui.autofocus().button(Rect::new(12, 290, 216, 24), unlock);
        match key {
            Some('x') => return self.leave(),
            Some('<') if self.typed.is_empty() => return self.leave(),
            Some('<') => _ = self.typed.splice(self.typed.len() - 1..self.typed.len(), ""),
            Some(c) => self.typed.push(c),
            None if enter => return self.accept(cx),
            None => {}
        }
        Nav::Stay
    }

    fn is_alone(&self) -> bool {
        self.what == what::DEVICE
    }
}
