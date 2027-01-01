//! `65-sensors`: the numbers, and how they moved lately.

use crate::screen::{Cx, Nav, Screen};
use crate::services::{CHART, Part, Sense};
use hand_ui::font::{NUM26, SMALL, SMALL_BOLD};
use hand_ui::{CONTENT, Canvas, Ink, Rect, Str, Ui, text};

const SENSES: [Sense; 4] = [Sense::Motion, Sense::Steps, Sense::Light, Sense::Radio];

#[derive(Default)]
pub struct Sensors {
    tab: usize,
}

/// Line `k` of a chart: the first is thick, the second thin, the third
/// dotted.
fn draw_line(c: &mut Canvas<'_>, r: Rect, k: usize, values: &[i8; CHART]) {
    let mut last = None;
    for (i, v) in values.iter().enumerate() {
        let part = i32::from(*v) + 128;
        // Rounded half up, as the packet does.
        let y = r.bottom() - 2 - (2 * (r.h - 3) * part + 256) / 512;
        if k < 2 || i % 3 == 0 {
            let from = if k == 2 { y } else { last.unwrap_or(y) };
            let (a, b) = (from.min(y), from.max(y));
            c.fill(Rect::new(r.x + i as i32, a, 1, b - a + if k == 0 { 2 } else { 1 }), Ink::Black);
        }
        last = Some(y);
    }
}

/// "0.12", "−97"
fn number(sense: Sense, v: i32) -> Str<16> {
    let (sign, n) = (if v < 0 { "−" } else { "" }, v.unsigned_abs());
    if sense == Sense::Motion { text!("{sign}{}.{:02}", n / 100, n % 100) } else { text!("{sign}{n}") }
}

impl Screen for Sensors {
    /// Argument: the tab.
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.tab = arg as usize;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.sensors);
        ui.autofocus().tabs(CONTENT.y, &s.sensor_tabs, &mut self.tab, CONTENT);
        let sense = SENSES.get(self.tab).copied().unwrap_or_default();
        let now = cx.sys.reading(sense);
        for (i, v) in now.iter().enumerate() {
            let Some(v) = v else { continue };
            let x = 8 + i as i32 * 78;
            ui.c.label(x, 58, 232 - x, s.sensor_lines[self.tab.min(3)][i], &SMALL_BOLD, Ink::Black);
            ui.c.text(x, 72, &number(sense, *v), &NUM26, Ink::Black);
        }
        let mut note: Str<64> = s.sensor_notes.get(self.tab).copied().unwrap_or("").into();
        if let (Sense::Motion, [_, Some(y), Some(z)]) = (sense, now) {
            let tilt = libm::atan2f(y.unsigned_abs() as f32, z.unsigned_abs() as f32).to_degrees();
            let side = s.tilted[if y < 0 { 1 } else { 2 }];
            note.push_str(&text!(" · {} {}{side}", s.tilted[0], libm::roundf(tilt) as i32) as &Str<40>);
        }
        ui.c.label(8, 106, 224, &note, &SMALL, Ink::Black);
        let r = Rect::new(8, 122, 224, 142);
        ui.c.frame(r, 1, Ink::Black);
        ui.c.dots(8, r.y + r.h / 2, 224, Ink::Black);
        if ui.drawing() {
            let (mut values, mut lines) = ([0; CHART], 0);
            for k in 0..3 {
                if cx.sys.chart(sense, k, &mut values) {
                    draw_line(&mut ui.c, r, k, &values);
                    lines += 1;
                }
            }
            let moves = matches!(sense, Sense::Motion | Sense::Steps);
            if moves && !cx.sys.has(Part::Motion) {
                for (i, line) in s.no_motion.iter().enumerate() {
                    ui.c.label_centre(120, r.y + r.h / 2 - 32 + 14 * i as i32, 232, line, &SMALL, Ink::Black);
                }
            } else if lines == 0 && now == [None; 3] {
                ui.c.label_centre(120, r.y + r.h / 2 - 16, 232, s.not_measured, &SMALL, Ink::Black);
            }
        }
        ui.c.label(8, 270, 224, s.chart_from.get(self.tab).copied().unwrap_or(""), &SMALL, Ink::Black);
        ui.c.label_right(232, 270, 224, s.now_word, &SMALL, Ink::Black);
        let held = cx.sys.sensors_held();
        if !held {
            ui.wake_at(ui.now + if sense == Sense::Motion { 200 } else { 1000 });
        }
        let mut bar = ui.bar();
        if bar.left(hand_ui::Button::new(s.hold).on(held)) {
            cx.sys.hold_sensors(!held);
        }
        if cx.planned() {
            _ = bar.left(s.level) | bar.right(s.test);
        }
        Nav::Stay
    }
}
