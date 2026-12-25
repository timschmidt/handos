//! `50-terminal`: 40 columns by 21 rows, with a strip for the keys that a
//! shell needs and the keyboard lacks.

use crate::screen::{Cx, Nav, Screen};
use hand_ui::font::TERM6;
use hand_ui::{CONTENT, Dir, Gesture, Ink, Input, Key, Mode, Rect, Str, StripKey, Ui};

#[derive(Default)]
pub struct Terminal;

const COLUMNS: usize = 40;
const ROWS: usize = 21;

impl Screen for Terminal {
    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        cx.sys.name()
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        ui.title(&cx.sys.name());
        ui.set_mode(Mode::Terminal);
        // Keys that belong to the shell are left alone.
        if let Some(Input::Key(p)) = ui.input()
            && !matches!(
                p.key,
                Key::Menu | Key::Command(_) | Key::Symbols | Key::QuickPanel | Key::Volume | Key::PowerMenu
            )
        {
            ui.take();
            cx.sys.type_key(p.key);
        }
        let y = CONTENT.y + 3;
        for i in 0..ROWS {
            let line = cx.sys.line(i);
            let end = line.char_indices().nth(COLUMNS).map_or(line.len(), |(i, _)| i);
            ui.c.text(0, y + 12 * i as i32, &line[..end], &TERM6, Ink::Black);
        }
        let (column, row) = cx.sys.cursor();
        ui.c.fill(Rect::new(6 * column as i32, y + 12 * row as i32, 6, 12), Ink::Black);

        match ui.key_strip(cx.ctrl) {
            Some(StripKey::Ctrl) => cx.tap_ctrl(),
            Some(StripKey::Press(k)) => cx.sys.type_key(k),
            None => {}
        }
        // There is no arrow back in the title, so a movement to the right is.
        if let Some(Gesture::Drop { swipe: Some(Dir::Right), .. }) = ui.gesture(CONTENT) {
            ui.take();
            return Nav::Back;
        }
        Nav::Stay
    }
}
