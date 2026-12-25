//! `18-alarm`: any key snoozes; Stop needs a tap or S.

use crate::screen::{Cx, Nav, Screen};
use crate::strings::clock;
use hand_ui::font::{HEAD, NUM84, SMALL, UI, UI_BOLD};
use hand_ui::{Ink, Input, Key, Rect, SCREEN, Str, Ui, icons, text};

#[derive(Default)]
pub struct Alarm;

const SNOOZE_MINUTES: u16 = 9;

impl Screen for Alarm {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let a = cx.sys.alarm().unwrap_or_default();
        let c = &mut ui.c;
        c.fill(SCREEN, Ink::Black);
        c.image(88, 26, &icons::BELL_64, Ink::White);
        c.text_centre(120, 104, &clock(a.at.minutes() as u16), &NUM84, Ink::White);
        c.text_centre(120, 180, &a.title, &HEAD, Ink::White);
        let sep = if a.note.is_empty() { "" } else { " · " };
        c.text_centre(120, 204, &text!("{}{sep}{}", s.short_date(&a.at), a.note) as &Str<80>, &UI, Ink::White);
        let (snooze, stop) = (Rect::new(8, 236, 108, 44), Rect::new(124, 236, 108, 44));
        c.round_frame(snooze, 6, 2, Ink::White);
        c.text_centre(62, 254, s.snooze, &UI_BOLD, Ink::White);
        c.round(stop, 6, Ink::White);
        c.text_centre(178, 254, s.stop, &UI_BOLD, Ink::Black);
        c.text_centre(120, 298, &a.more, &SMALL, Ink::White);

        if ui.touched(stop).clicked || ui.shortcut('s') {
            cx.sys.stop_alarm();
            return Nav::Back;
        }
        // The side key is one of the keys.
        let key = matches!(ui.input(), Some(Input::Key(p)) if p.key != Key::PowerMenu);
        if ui.touched(snooze).clicked || key {
            ui.take();
            cx.sys.snooze(SNOOZE_MINUTES);
            return Nav::Back;
        }
        Nav::Stay
    }

    fn is_alone(&self) -> bool {
        true
    }
}
