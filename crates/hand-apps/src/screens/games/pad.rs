//! Keys as the buttons of a game.

use hand_games::{Button, Input};
use hand_ui::tokens::motion;
use hand_ui::{Key, Switch, Ui};

/// The game button of a key: E S D F as the arrows that `alt` makes of them,
/// I J K L for the other hand, Enter for OK, W for one more.
#[must_use]
pub fn button(s: Switch) -> Option<Button> {
    Some(match s {
        Switch::Letter(b'e' | b'i') => Button::Up,
        Switch::Letter(b's' | b'j') => Button::Left,
        Switch::Letter(b'd' | b'k') => Button::Down,
        Switch::Letter(b'f' | b'l') => Button::Right,
        Switch::Enter => Button::Ok,
        Switch::Letter(b'w') => Button::Menu,
        _ => return None,
    })
}

/// Turns switches into a game's [`Input`]s, with [`Input::Long`] when OK is
/// held.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Pad {
    ok_since: Option<u64>,
    /// Buttons that are down, by [`Button::bit`].
    held: u8,
}

impl Pad {
    /// A switch went down or up at `now` (ms).
    pub fn switch(&mut self, s: Switch, down: bool, now: u64) -> Option<Input> {
        let b = button(s)?;
        if b == Button::Ok {
            self.ok_since = down.then_some(now);
        }
        if down {
            self.held |= b.bit();
            return Some(Input::Press(b));
        }
        self.held &= !b.bit();
        Some(Input::Release(b))
    }

    /// Time passed.
    pub fn poll(&mut self, now: u64) -> Option<Input> {
        self.ok_since.take_if(|t| now >= *t + motion::HOLD).map(|_| Input::Long(Button::Ok))
    }

    /// A key of the game is down.
    pub fn is_held(&self) -> bool {
        self.held != 0
    }
}

/// The button of the key press that this event is, for games without a clock.
/// It is taken.
pub fn pressed(ui: &mut Ui<'_>) -> Option<Button> {
    let b = match ui.press()?.key {
        Key::Up => Button::Up,
        Key::Down => Button::Down,
        Key::Left => Button::Left,
        Key::Right => Button::Right,
        Key::Enter => Button::Ok,
        Key::Char(c) => button(Switch::Letter(u8::try_from(c.to_ascii_lowercase()).ok()?))?,
        _ => return None,
    };
    ui.take();
    Some(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_ok_is_long_once() {
        let mut p = Pad::default();
        assert_eq!(p.switch(Switch::Letter(b'q'), true, 0), None);
        assert_eq!(p.switch(Switch::Letter(b's'), true, 0), Some(Input::Press(Button::Left)));
        assert!(p.is_held());
        assert_eq!(p.switch(Switch::Enter, true, 10), Some(Input::Press(Button::Ok)));
        assert_eq!(p.poll(9 + motion::HOLD), None);
        assert_eq!(p.poll(10 + motion::HOLD), Some(Input::Long(Button::Ok)));
        assert_eq!(p.poll(11 + motion::HOLD), None);
        assert_eq!(p.switch(Switch::Enter, false, 900), Some(Input::Release(Button::Ok)));
        p.switch(Switch::Letter(b's'), false, 950);
        assert!(!p.is_held());
        p.switch(Switch::Enter, true, 1000);
        p.switch(Switch::Enter, false, 1100);
        assert_eq!(p.poll(9000), None);
    }
}
