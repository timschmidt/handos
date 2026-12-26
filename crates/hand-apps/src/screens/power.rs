//! `12-battery`: what the gauge says, and what the estimate assumes.

use crate::screen::{Cx, Message, Nav, Question, Screen};
use crate::services::{Action, Feature, Flag};
use hand_ui::font::{NUM56, SMALL, SMALL_BOLD, UI_BOLD};
use hand_ui::{Canvas, Fill, Ink, Rect, Row, Str, Ui, icons, text};

#[derive(Default)]
pub struct Power;

/// The charge over time: a line over a shaded area.
fn chart(c: &mut Canvas<'_>, r: Rect, values: &[u8]) {
    c.frame(r, 1, Ink::Black);
    for (i, s) in ["100", "50", "0"].iter().enumerate() {
        c.text_right(r.x - 4, r.y + i as i32 * (r.h - 8) / 2, s, &SMALL, Ink::Black);
    }
    c.dots(r.x, r.y + r.h / 2, r.w, Ink::Black);
    let steps = (values.len() as i32 - 1).max(1);
    // Halves go down for x and never occur for y.
    let half = |a: i32, b: i32| (2 * a + b - 1) / (2 * b);
    let at = |i: usize| {
        let v = values.get(i).copied().unwrap_or(0).min(100);
        let x = r.x + 1 + half(i as i32 * (r.w - 3), steps);
        (x, r.bottom() - 2 - half((r.h - 4) * i32::from(v), 100))
    };
    for i in 1..values.len() {
        let ((xa, ya), (xb, yb)) = (at(i - 1), at(i));
        for x in xa..xb {
            let y = ya + ((yb - ya) * (x - xa)).div_euclid((xb - xa).max(1));
            c.pattern(Rect::new(x, y, 1, r.bottom() - 1 - y), Fill::P25);
        }
    }
    c.polyline((0..values.len()).map(at), 2, Ink::Black);
}

impl Screen for Power {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, b, now) = (cx.s, cx.sys.battery(), cx.sys.now());
        ui.title_back(s.power);
        let c = &mut ui.c;
        let known = b.is_known();
        if known {
            c.text(10, 36, &text!("{}%", b.percent) as &Str<8>, &NUM56, Ink::Black);
        }
        // On USB nothing is taken from the battery, and nobody can say how
        // long it would last.
        let (head, note) = match (b.charging, cx.sys.on_usb()) {
            (true, _) => (s.charging.into(), s.on_usb),
            (false, true) => (s.on_usb.into(), s.not_charging),
            _ if b.hours_left == 0 => (s.not_measured.into(), ""),
            (false, false) => (s.duration(u32::from(b.hours_left) * 60), s.at_todays_use),
        };
        c.text(134, 40, &head, &UI_BOLD, Ink::Black);
        c.text(134, 56, note, &SMALL, Ink::Black);
        let sign = if b.milliamps < 0 { "−" } else { "+" };
        let (v, cv) = (b.millivolts / 1000, b.millivolts % 1000 / 10);
        let amps = b.milliamps.unsigned_abs();
        if known {
            c.text(134, 72, &text!("{v}.{cv:02} V   {sign}{amps} mA") as &Str<32>, &SMALL, Ink::Black);
        }
        c.hline(0, 92, 240);
        c.text(8, 100, s.last_48_hours, &SMALL_BOLD, Ink::Black);
        let mut values = [0; 49];
        let n = cx.sys.history(&mut values).min(values.len());
        chart(c, Rect::new(30, 116, 200, 76), &values[..n]);
        if n == 0 {
            c.text_centre(130, 142, s.not_measured, &SMALL, Ink::Black);
        } else if cx.sys.knows_time() {
            c.text(30, 196, s.weekday((now.weekday + 5) % 7), &SMALL, Ink::Black);
            c.text_centre(130, 196, s.weekday((now.weekday + 6) % 7), &SMALL, Ink::Black);
        }
        c.text_right(230, 196, s.now_word, &SMALL, Ink::Black);

        let saver = cx.sys.flag(Flag::Saver);
        let row = Row::new(s.saver).second(s.saver_note).toggle(saver);
        if cx.sys.built(Feature::Flag(Flag::Saver)) && ui.autofocus().row(Rect::new(0, 211, 240, 33), &row).clicked {
            cx.sys.set_flag(Flag::Saver, !saver);
        }
        let row = Row::new(s.storage_mode).second(s.storage_note).chevron().last();
        if cx.sys.built(Feature::Act(Action::StorageMode)) && ui.row(Rect::new(0, 244, 240, 33), &row).clicked {
            cx.ask(Question {
                id: 0,
                head: s.storage_mode.trim_end_matches('…'),
                body: s.storage_ask.into(),
                icon: Some(&icons::ALERT),
                yes: s.storage_yes,
            });
        }
        let mut bar = ui.bar();
        if cx.planned() {
            _ = bar.left(s.use_by_app);
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if m == Message::Confirmed(0) {
            cx.sys.act(Action::StorageMode);
        }
        Nav::Stay
    }
}
