//! `93b-licences` and `93c-licence`: what the firmware is made of, and the
//! texts that must come with it.

use super::Id;
use super::parts::{restore_list, save_list};
use crate::screen::{Cx, Nav, Resume, Screen};
use hand_about::{PARTS, Page, page};
use hand_ui::font::{Font, LARGE, SMALL, UI};
use hand_ui::tokens::layout::ROW;
use hand_ui::{
    BAR_TOP, CONTENT, Dir, Gesture, Ink, Key, ListEvent, ListState, Rect, Row, Str, Ui, draw_progress, draw_row, text,
};

#[derive(Default)]
pub struct Licences {
    list: ListState,
}

impl Screen for Licences {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        ui.title_back(cx.s.licences);
        let area = Rect::new(0, CONTENT.y, CONTENT.w, 9 * ROW);
        let event = ui.autofocus().list(area, ROW, PARTS.len(), &mut self.list, |c, r, i, on| {
            let Some(p) = PARTS.get(i) else { return };
            draw_row(c, r, &Row::new(p.name).second(p.licence).corner(p.version).bold(), on);
        });
        if let Some(ListEvent::Open(i)) = event {
            return Nav::Go(Id::Licence, i as u32);
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        save_list(&self.list, 0, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.list = restore_list(r);
    }
}

/// The letters of a licence, and from one line to the next.
fn letters(large: bool) -> (&'static Font, i32) {
    if large { (&LARGE, 20) } else { (&UI, 16) }
}

#[derive(Default)]
pub struct Licence {
    part: u32,
    at: usize,
    /// The page `at`. Finding it measures the whole text.
    page: Option<Page>,
    /// It was found for large letters.
    large: bool,
}

impl Screen for Licence {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.part = arg;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let Some(part) = PARTS.get(self.part as usize) else { return Nav::Back };
        ui.title_back(part.name);
        let (font, lead) = letters(ui.c.is_large());
        let lines = ((BAR_TOP - CONTENT.y - 8) / lead) as usize;
        if ui.c.is_large() != self.large {
            (self.large, self.at, self.page) = (ui.c.is_large(), 0, None);
        }
        // As in a book.
        let mut by = match ui.press().map(|p| p.key) {
            Some(Key::Char(' ') | Key::Right | Key::Down | Key::PageDown | Key::Enter) => 1,
            Some(Key::Left | Key::Up | Key::PageUp) => -1,
            _ => 0,
        };
        match ui.gesture(Rect::new(0, CONTENT.y, CONTENT.w, CONTENT.h + 34)) {
            Some(Gesture::Tap(p)) => by = if p.x < 80 { -1 } else { 1 },
            Some(Gesture::Drop { swipe: Some(Dir::Left | Dir::Up), .. }) => by = 1,
            Some(Gesture::Drop { swipe: Some(Dir::Right | Dir::Down), .. }) => by = -1,
            _ => {}
        }
        if by != 0 {
            ui.take();
        }
        let mut end = false;
        let there = cx.sys.licence(self.part as usize, &mut |t| {
            let find = |n| page(t, n, lines, |s| font.break_line(s, 224));
            let mut p = *self.page.get_or_insert_with(|| find(self.at));
            match self.at.checked_add_signed(by).filter(|n| *n < p.count) {
                _ if by == 0 => {}
                Some(n) => {
                    p = find(n);
                    (self.at, self.page) = (n, Some(p));
                }
                None => end = true,
            }
            let shown = t.get(p.start..p.end).unwrap_or("");
            for (line, y) in font.lines(shown, 224).take(lines).zip((CONTENT.y + 8..).step_by(lead as usize)) {
                ui.c.text(8, y, line, font, Ink::Black);
            }
        });
        let Some(p) = self.page.filter(|_| there) else {
            // A book is being unpacked in the same memory.
            ui.c.label(8, CONTENT.y + 8, 224, cx.s.one_moment, &UI, Ink::Black);
            ui.wake_at(ui.now + 1000);
            return Nav::Stay;
        };
        if end {
            cx.toast(if by < 0 { cx.s.first_page } else { cx.s.last_page });
        }
        ui.c.hline(0, BAR_TOP, CONTENT.w);
        ui.c.tell_page(CONTENT, self.at as i32 + 1, p.count as i32);
        draw_progress(&mut ui.c, Rect::new(8, BAR_TOP + 9, 224, 6), self.at as i32 + 1, p.count as i32);
        let place: Str<32> = text!("{} {} {} {}", cx.s.page, self.at + 1, cx.s.of, p.count);
        ui.c.label_ends((8, 232), BAR_TOP + 21, [&place, part.licence], [&SMALL; 2], Ink::Black);
        Nav::Stay
    }

    fn place(&self, _: &mut Cx<'_>) -> Str<32> {
        PARTS.get(self.part as usize).map_or(Str::new(), |p| p.name.into())
    }

    fn save(&self) -> Resume {
        Resume([self.at as u32, 0, 0, 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        (self.at, self.page) = (r.0[0] as usize, None);
    }
}
