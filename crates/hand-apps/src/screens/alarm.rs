//! `18-alarm`: any key snoozes; Stop needs a tap or S.

use crate::screen::{Cx, Nav, Screen};
use hand_ui::font::{HEAD, NUM84, SMALL, UI, UI_BOLD};
use hand_ui::{Ink, Input, Key, Rect, SCREEN, Str, Ui, icons, text};

#[derive(Default)]
pub struct Alarm;

const SNOOZE_MINUTES: u16 = 9;
/// Whoever was typing or touching when it came has not seen it yet: what
/// comes so soon does nothing, or a letter of theirs would end it.
const UNSEEN_MS: u64 = 1000;

impl Screen for Alarm {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let rings = cx.sys.alarm();
        let a = rings.unwrap_or_default();
        ui.c.fill(SCREEN, Ink::Black);
        ui.system_line(false);
        let c = &mut ui.c;
        c.image(88, 26, &icons::BELL_64, Ink::White);
        // The timer rings without a clock too.
        let known = cx.sys.knows_time() && rings.is_some();
        let time = if known { cx.figures(a.at.minutes() as u16) } else { s.no_time.into() };
        c.text_centre(120, 104, &time, &NUM84, Ink::White);
        if HEAD.width(&a.title) > 224 {
            c.text_fit(8, 180, 224, &a.title, &HEAD, Ink::White);
        } else {
            c.text_centre(120, 180, &a.title, &HEAD, Ink::White);
        }
        let date = if known { s.short_date(&a.at) } else { Str::new() };
        let sep = if a.note.is_empty() || !known { "" } else { " · " };
        let low = 2 * i32::from(c.is_large());
        c.label_centre(120, 204 + low, 232, &text!("{date}{sep}{}", a.note) as &Str<80>, &UI, Ink::White);
        let (snooze, stop) = (Rect::new(8, 236, 108, 44), Rect::new(124, 236, 108, 44));
        c.round_frame(snooze, 6, 2, Ink::White);
        c.label_centre(62, 254, 100, s.snooze, &UI_BOLD, Ink::White);
        c.round(stop, 6, Ink::White);
        c.label_centre(178, 254, 100, s.stop, &UI_BOLD, Ink::Black);
        c.label_centre(120, 298, 232, &a.more, &SMALL, Ink::White);

        // The side key is not typed by chance.
        let side = matches!(ui.press(), Some(p) if p.key == Key::Lock);
        if ui.now < cx.opened + UNSEEN_MS && !side {
            return Nav::Stay;
        }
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
