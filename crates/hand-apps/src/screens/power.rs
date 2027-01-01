//! `12-battery`: what the gauge says, and what the estimate assumes.

use super::parts::{restore_list, save_list};
use super::{Id, launcher};
use crate::screen::{Cx, Message, Nav, Question, Resume, Screen};
use crate::services::{Action, Feature, Flag};
use crate::usage::{Front, Use};
use hand_ui::font::{NUM56, SMALL, SMALL_BOLD, UI_BOLD};
use hand_ui::tokens::layout::ROW;
use hand_ui::{BAR_TOP, CONTENT, Canvas, Fill, Ink, ListState, Rect, Row, Str, Ui, draw_row, icons, text};

#[derive(Default)]
pub struct Power;

/// The charge over time: a line over a shaded area.
fn chart(c: &mut Canvas<'_>, r: Rect, values: &[u8]) {
    c.frame(r, 1, Ink::Black);
    for (i, s) in ["100", "50", "0"].iter().enumerate() {
        c.label_right(r.x - 4, r.y + i as i32 * (r.h - 8) / 2, r.x - 4 - 8, s, &SMALL, Ink::Black);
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
        // As wide as it may be beside the number.
        let font = if UI_BOLD.width(&head) > 100 { &SMALL_BOLD } else { &UI_BOLD };
        c.text(134, 40, &head, font, Ink::Black);
        c.label(134, 56, 98, note, &SMALL, Ink::Black);
        let sign = if b.milliamps < 0 { "−" } else { "+" };
        let (v, cv) = (b.millivolts / 1000, b.millivolts % 1000 / 10);
        let amps = b.milliamps.unsigned_abs();
        if known {
            c.label(134, 72, 98, &text!("{v}.{cv:02} V   {sign}{amps} mA") as &Str<32>, &SMALL, Ink::Black);
        }
        c.hline(0, 92, 240);
        let mut values = [0; 49];
        let n = cx.sys.history(&mut values).min(values.len());
        // The device keeps no history yet, and an empty chart promises one.
        let below = if n == 0 { 93 } else { 211 };
        if n > 0 {
            c.label(8, 100, 224, s.last_48_hours, &SMALL_BOLD, Ink::Black);
            chart(c, Rect::new(30, 116, 200, 76), &values[..n]);
            if cx.sys.knows_time() {
                c.label(30, 196, 202, s.weekday((now.weekday + 5) % 7), &SMALL, Ink::Black);
                c.label_centre(130, 196, 216, s.weekday((now.weekday + 6) % 7), &SMALL, Ink::Black);
            }
            c.label_right(230, 196, 222, s.now_word, &SMALL, Ink::Black);
        }

        let saver = cx.sys.flag(Flag::Saver);
        let row = Row::new(s.saver).second(s.saver_note).toggle(saver);
        if cx.sys.built(Feature::Flag(Flag::Saver)) && ui.autofocus().row(Rect::new(0, below, 240, 33), &row).clicked {
            cx.sys.set_flag(Flag::Saver, !saver);
        }
        let row = Row::new(s.storage_mode).second(s.storage_note).chevron().last();
        if cx.sys.built(Feature::Act(Action::StorageMode)) && ui.row(Rect::new(0, below + 33, 240, 33), &row).clicked {
            cx.ask(Question {
                id: 0,
                head: s.storage_mode.trim_end_matches('…'),
                body: s.storage_ask.into(),
                icon: Some(&icons::ALERT),
                yes: s.storage_yes,
            });
        }
        if ui.bar().left(s.use_by_app) { Nav::Go(Id::PowerUse, 0) } else { Nav::Stay }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if m == Message::Confirmed(0) {
            cx.sys.act(Action::StorageMode);
        }
        Nav::Stay
    }
}

/// `12b-use-by-app`: the hungriest first.
#[derive(Default)]
pub struct PowerUse {
    list: ListState,
}

impl Screen for PowerUse {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, all) = (cx.s, cx.usage);
        ui.title_back(s.use_by_app);
        // Shorter visits say nothing.
        let shown = all.iter().filter(|u| u.ms >= 60_000).count();
        if shown == 0 {
            ui.empty(&icons::APP_SETTINGS, s.no_use, s.no_use_why, None);
            return Nav::Stay;
        }
        let sum = |of: fn(&Use) -> u64| all.iter().map(of).sum::<u64>();
        let (ms, ma_ms) = (sum(|u| u.ms), sum(|u| u.ma_ms));
        let minutes = |ms: u64| s.duration((ms / 60_000).min(u32::MAX.into()) as u32);
        let y = ui.section(CONTENT.y, &text!("{} {}", minutes(ms), s.without_usb) as &Str<48>);
        let area = Rect::new(0, y, CONTENT.w, 7 * ROW);
        ui.autofocus().list(area, ROW, shown, &mut self.list, |c, r, i, on| {
            let Some(u) = all.iter().filter(|u| u.ms >= 60_000).nth(i) else { return };
            let name = match u.who {
                Front::App(app) => launcher::name(cx, app),
                Front::Home => s.home.into(),
                Front::Locked => s.locked_word.into(),
                Front::Others => Str::new(),
            };
            // A program may be deleted by now.
            let name = if name.is_empty() { s.others } else { &name };
            // Without a gauge only the time is known.
            let (second, share): (Str<48>, Str<8>) = match (u.ma_ms * 100 + ma_ms / 2).checked_div(ma_ms) {
                None => (minutes(u.ms).as_str().into(), Str::new()),
                Some(share) => (text!("{} · {} mAh", minutes(u.ms), u.mah()), text!("{share} %")),
            };
            draw_row(c, r, &Row::new(name).second(&second).corner(&share).bold(), on);
        });
        ui.c.hline(0, BAR_TOP, CONTENT.w);
        ui.c.label(8, BAR_TOP + 13, 224, s.use_note, &SMALL, Ink::Black);
        Nav::Stay
    }

    fn save(&self) -> Resume {
        save_list(&self.list, 0, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.list = restore_list(r);
    }
}
