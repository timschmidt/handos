//! Bricks and Salvo on the screen: between the title bar, which the app
//! draws, and the command bar, which is drawn here.
//!
//! Each game is one function that is called for every event and for every
//! picture, like any screen of [`hand_ui`]. The app draws the title, calls it,
//! and does what the returned [`Ask`] says. It also runs the steps
//! ([`crate::StepClock`]) and draws 30 times a second while the game moves.
//!
//! **Keys.** A game needs to know when a key is let go, which a
//! [`hand_ui::Press`] does not tell. So the app gives every [`Switch`] that
//! goes down or up to a [`Pad`] and the result to the game. The same key also
//! arrives here as a press; it is dropped, so that it does not count twice.
//!
//! **E-paper.** A pixel needs two or three pictures to turn black. Therefore
//! what moves fast is large or drawn as a streak, areas are plain black or
//! white, and patterns are used only where nothing moves: a pattern that
//! scrolls would turn every pixel around in every picture and be seen as grey.

mod bricks;
mod salvo;

pub use bricks::bricks;
pub use salvo::salvo;

use crate::{Button, Input};
use core::fmt::Write;
use hand_ui::font::{UI, UI_BOLD};
use hand_ui::tokens::{layout, motion};
use hand_ui::{CONTENT, Ink, Key, Rect, Str, Switch, Ui};

/// What a game's screen asks of the app.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ask {
    NewGame,
    /// Stop the clock, or let it run again.
    Pause,
    Scores,
}

/// The game button of a key: E S D F as the arrows that `alt` makes of them,
/// I J K L for the other hand, Enter or Space for OK, W for the weapons.
#[must_use]
pub fn button(s: Switch) -> Option<Button> {
    Some(match s {
        Switch::Letter(b'e' | b'i') => Button::Up,
        Switch::Letter(b's' | b'j') => Button::Left,
        Switch::Letter(b'd' | b'k') => Button::Down,
        Switch::Letter(b'f' | b'l') => Button::Right,
        Switch::Enter | Switch::Space => Button::Ok,
        Switch::Letter(b'w') => Button::Menu,
        _ => return None,
    })
}

/// Turns switches into the games' [`Input`]s, with [`Input::Long`] when OK is
/// held.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Pad {
    ok_since: Option<u64>,
}

impl Pad {
    /// A switch went down or up at `now` (ms).
    pub fn switch(&mut self, s: Switch, down: bool, now: u64) -> Option<Input> {
        let b = button(s)?;
        if b == Button::Ok {
            self.ok_since = down.then_some(now);
        }
        Some(if down { Input::Press(b) } else { Input::Release(b) })
    }

    /// Time passed; call it with every picture.
    pub fn poll(&mut self, now: u64) -> Option<Input> {
        let since = self.ok_since?;
        if now < since + motion::HOLD {
            return None;
        }
        self.ok_since = None;
        Some(Input::Long(Button::Ok))
    }
}

/// Drops a key press that the game already got from the [`Pad`].
fn drop_game_keys(ui: &mut Ui<'_>) {
    let mine = match ui.press().map(|p| p.key) {
        Some(Key::Char(c)) => {
            u8::try_from(c.to_ascii_lowercase()).is_ok_and(|c| c == b' ' || button(Switch::Letter(c)).is_some())
        }
        Some(Key::Up | Key::Down | Key::Left | Key::Right | Key::Enter) => true,
        _ => false,
    };
    if mine {
        ui.take();
    }
}

/// A number as people write it: 12,804.
fn grouped(n: u32) -> Str<16> {
    let mut out = Str::new();
    let mut unit = 1_000_000_000;
    while unit > 1 && n < unit {
        unit /= 1000;
    }
    let _ = write!(out, "{}", n / unit);
    while unit > 1 {
        let rest = n % unit;
        unit /= 1000;
        let _ = write!(out, ",{:03}", rest / unit);
    }
    out
}

/// A box in the middle of the game with a headline and up to two lines.
fn notice(ui: &mut Ui<'_>, middle: i32, head: &str, lines: [&str; 2]) {
    let n = lines.iter().filter(|l| !l.is_empty()).count() as i32;
    let w = lines.iter().map(|l| UI.width(l)).max().unwrap_or(0).max(UI_BOLD.width(head)) + 28;
    let h = 26 + 16 * n;
    let r = Rect::new((CONTENT.w - w) / 2, middle - h / 2, w, h);
    ui.c.round(r.inset(-2), layout::RADIUS + 1, Ink::White);
    ui.c.card(r, layout::RADIUS, layout::RULE, Ink::Black, Ink::White);
    ui.c.text_centre(CONTENT.w / 2, r.y + 9, head, &UI_BOLD, Ink::Black);
    for (i, l) in lines.iter().enumerate() {
        ui.c.text_centre(CONTENT.w / 2, r.y + 25 + 16 * i as i32, l, &UI, Ink::Black);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_grouped() {
        let all = [
            (0, "0"),
            (999, "999"),
            (1000, "1,000"),
            (12_804, "12,804"),
            (1_000_007, "1,000,007"),
            (u32::MAX, "4,294,967,295"),
        ];
        for (n, want) in all {
            assert_eq!(grouped(n), want);
        }
    }

    #[test]
    fn a_held_ok_is_long_once() {
        let mut p = Pad::default();
        assert_eq!(p.switch(Switch::Letter(b'q'), true, 0), None);
        assert_eq!(p.switch(Switch::Letter(b's'), true, 0), Some(Input::Press(Button::Left)));
        assert_eq!(p.switch(Switch::Enter, true, 10), Some(Input::Press(Button::Ok)));
        assert_eq!(p.poll(9 + motion::HOLD), None);
        assert_eq!(p.poll(10 + motion::HOLD), Some(Input::Long(Button::Ok)));
        assert_eq!(p.poll(11 + motion::HOLD), None);
        assert_eq!(p.switch(Switch::Enter, false, 900), Some(Input::Release(Button::Ok)));
        p.switch(Switch::Space, true, 1000);
        p.switch(Switch::Space, false, 1100);
        assert_eq!(p.poll(9000), None);
    }
}
