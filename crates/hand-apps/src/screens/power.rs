//! `12-battery`: what the gauge says, and what the estimate assumes.

use super::parts::{restore_list, save_list};
use super::{Id, launcher};
use crate::screen::{Cx, Message, Nav, Question, Resume, Screen};
use crate::services::{Action, Feature, Flag, Hour, Load, Part, Radio, Was};
use crate::usage::{Front, Use};
use hand_ui::font::{NUM56, SMALL, SMALL_BOLD, UI_BOLD};
use hand_ui::tokens::layout::ROW;
use hand_ui::{BAR_TOP, CONTENT, Canvas, Fill, Ink, ListEvent, ListState, Rect, Row, Str, Ui, draw_row, icons, text};

/// Hours of the chart on the first page.
const TWO_DAYS: usize = 48;

#[derive(Default)]
pub struct Power;

/// The charge over time, the oldest first: a line over a shaded area. Where
/// nobody knows it there is nothing.
fn chart(c: &mut Canvas<'_>, r: Rect, n: usize, value: impl Fn(usize) -> Option<u8>) {
    c.frame(r, 1, Ink::Black);
    for (i, s) in ["100", "50", "0"].iter().enumerate() {
        c.label_right(r.x - 4, r.y + i as i32 * (r.h - 8) / 2, r.x - 4 - 8, s, &SMALL, Ink::Black);
    }
    c.dots(r.x, r.y + r.h / 2, r.w, Ink::Black);
    let steps = (n as i32 - 1).max(1);
    // Halves go down for x and never occur for y.
    let half = |a: i32, b: i32| (2 * a + b - 1) / (2 * b);
    let at = |i: usize| {
        let v = value(i)?.min(100);
        let x = r.x + 1 + half(i as i32 * (r.w - 3), steps);
        Some((x, r.bottom() - 2 - half((r.h - 4) * i32::from(v), 100)))
    };
    // First the area, or it would lie over the end of the line.
    for line in [false, true] {
        for i in 0..n {
            let Some((xa, ya)) = at(i) else { continue };
            let before = i.checked_sub(1).and_then(at);
            let Some((xb, yb)) = (i + 1 < n).then(|| at(i + 1)).flatten() else {
                if line && before.is_none() {
                    // An hour alone.
                    c.fill(Rect::new(xa, ya, 2, 2), Ink::Black);
                }
                continue;
            };
            if line {
                c.line((xa, ya), (xb, yb), 2, Ink::Black);
                continue;
            }
            for x in xa..xb {
                let y = ya + ((yb - ya) * (x - xa)).div_euclid((xb - xa).max(1));
                c.pattern(Rect::new(x, y, 1, r.bottom() - 1 - y), Fill::P25);
            }
        }
    }
}

/// Whether there is anything to draw: two hours that somebody has measured.
fn has_history(cx: &Cx<'_>, hours: usize) -> bool {
    (0..hours).filter(|i| cx.sys.hour(*i).is_some()).take(2).count() == 2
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
        let lately: Str<32> = text!("{} {} {}", s.as_in_the_last, b.measured, s.hours);
        let (head, note) = match (b.charging, cx.sys.on_usb()) {
            (true, _) => (s.charging.into(), s.on_usb),
            (false, true) => (s.on_usb.into(), s.not_charging),
            _ if b.hours_left == 0 => (s.not_measured.into(), if b.is_known() { s.not_measured_why } else { "" }),
            (false, false) => (s.duration(u32::from(b.hours_left) * 60), &*lately),
        };
        // As wide as it may be beside the number.
        let font = if UI_BOLD.width(&head) > 100 { &SMALL_BOLD } else { &UI_BOLD };
        c.label(134, 40, 98, &head, font, Ink::Black);
        c.label(134, 56, 102, note, &SMALL, Ink::Black);
        let sign = if b.milliamps < 0 { "−" } else { "+" };
        let (v, cv) = (b.millivolts / 1000, b.millivolts % 1000 / 10);
        let amps = b.milliamps.unsigned_abs();
        if known {
            c.label(134, 72, 98, &text!("{v}.{cv:02} V   {sign}{amps} mA") as &Str<32>, &SMALL, Ink::Black);
        }
        c.hline(0, 92, 240);
        // An empty chart would promise one.
        let charted = has_history(cx, TWO_DAYS + 1);
        let below = if charted { 211 } else { 93 };
        if charted {
            c.label(8, 100, 224, s.last_48_hours, &SMALL_BOLD, Ink::Black);
            let value = |i: usize| cx.sys.hour(TWO_DAYS - i).map(|h| h.percent);
            chart(c, Rect::new(30, 116, 200, 76), TWO_DAYS + 1, value);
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
        let mut bar = ui.bar();
        if bar.left(s.use_by_app) {
            return Nav::Go(Id::PowerUse, 0);
        }
        if bar.left(s.in_use) {
            return Nav::Go(Id::PowerLoads, 0);
        }
        if bar.right(s.history) { Nav::Go(Id::PowerPast, 0) } else { Nav::Stay }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if m == Message::Confirmed(0) {
            cx.sys.act(Action::StorageMode);
        }
        Nav::Stay
    }
}

/// `12d-in-use`: what is on, and who needs it. A radio's row opens its page.
#[derive(Default)]
pub struct PowerLoads {
    list: ListState,
}

impl Screen for PowerLoads {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.in_use);
        let all = || Load::ALL.into_iter().filter_map(|l| Some((l, cx.sys.holding(l)?)));
        let count = all().count();
        let event = ui.autofocus().list(CONTENT, ROW, count, &mut self.list, |c, r, i, on| {
            let Some((l, h)) = all().nth(i) else { return };
            let row = Row::new(s.loads[l as usize]).second(&h.by).corner(if h.on { s.on } else { s.off }).bold();
            draw_row(c, r, &row, on);
        });
        let opened = match event {
            Some(ListEvent::Open(i)) => all().nth(i).and_then(|l| l.0.radio()),
            _ => None,
        };
        match opened.and_then(|r| super::radios::page_of(cx, r)) {
            Some(page) => Nav::Go(page, 0),
            None => Nav::Stay,
        }
    }

    fn save(&self) -> Resume {
        save_list(&self.list, 0, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.list = restore_list(r);
    }
}

/// `12c-battery-history`: the charge, and below it what was on.
#[derive(Default)]
pub struct PowerPast {
    tab: usize,
}

/// Where the hours lie, in both halves of the page: 168 dots for a week of 168
/// hours.
const HOURS_X: i32 = 61;
const HOURS_W: i32 = Hour::MOST as i32;

impl Screen for PowerPast {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, now) = (cx.s, cx.sys.now());
        ui.title_back(s.history);
        ui.autofocus().tabs(CONTENT.y, &s.history_tabs, &mut self.tab, CONTENT);
        let hours = if self.tab == 0 { TWO_DAYS } else { Hour::MOST };
        if !has_history(cx, hours) {
            ui.empty(&icons::APP_SETTINGS, s.no_history, s.no_history_why, None);
            return Nav::Stay;
        }
        let c = &mut ui.c;
        let points = (hours + 1).min(Hour::MOST);
        let value = |i: usize| cx.sys.hour(points - 1 - i).map(|h| h.percent);
        chart(c, Rect::new(HOURS_X - 1, 58, HOURS_W + 2, 76), points, value);
        let at = |hour: usize| HOURS_X + hour as i32 * HOURS_W / hours as i32;
        let days = hours / 24;
        if cx.sys.knows_time() {
            let wide = |c: &Canvas<'_>, t: &str, room| c.face_for(&SMALL, t, room).width(t);
            let end = HOURS_X + HOURS_W + 1 - wide(c, s.now_word, 48);
            for d in 0..days.min(6) {
                let day = s.weekday(((usize::from(now.weekday) + 7 - (days - d)) % 7) as u8);
                // The last days of a week have no room beside "Now".
                if at(d * 24) + wide(c, day, at(24) - at(0)) <= end {
                    c.label(at(d * 24), 138, at(24) - at(0), day, &SMALL, Ink::Black);
                }
            }
        }
        c.label_right(HOURS_X + HOURS_W + 1, 138, 48, s.now_word, &SMALL, Ink::Black);
        let radio = |r| cx.sys.radio(r).on.is_some();
        let there = |w: Was| match w {
            Was::Used | Was::Usb => true,
            Was::Wifi => radio(Radio::Wifi),
            Was::Bluetooth => radio(Radio::Bluetooth),
            Was::Mesh => radio(Radio::Mesh),
            Was::Cellular => radio(Radio::Cellular),
            Was::Gps => radio(Radio::Gps),
            Was::Sound => cx.sys.has(Part::Audio),
        };
        let mut y = 158;
        for w in Was::ALL.into_iter().filter(|w| there(*w)) {
            c.label(8, y, HOURS_X - 12, s.was_on[w as usize], &SMALL, Ink::Black);
            c.dots(HOURS_X, y + 9, HOURS_W, Ink::Black);
            for i in 0..hours {
                if cx.sys.hour(hours - 1 - i).is_some_and(|h| h.was(w)) {
                    c.fill(Rect::new(at(i), y, at(i + 1) - at(i), 9), Ink::Black);
                }
            }
            y += 15;
        }
        c.hline(0, BAR_TOP, CONTENT.w);
        for (i, line) in s.history_note.iter().enumerate() {
            c.label(8, BAR_TOP + 6 + 13 * i as i32, 224, line, &SMALL, Ink::Black);
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        Resume([self.tab as u32, 0, 0, 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.tab = r.0[0].min(1) as usize;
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
