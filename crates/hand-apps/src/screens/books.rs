//! `72b-books` and `72-reader`.

use super::Id;
use super::parts::{restore_list, save_list};
use crate::screen::{Cx, Nav, Resume, Screen};
use hand_ui::font::{READ, READ_BOLD, SMALL, UI_BOLD};
use hand_ui::{
    BAR_TOP, Button, CONTENT, Dir, Gesture, Ink, Key, ListEvent, ListState, Rect, Str, Ui, draw_progress, icons, text,
};

#[derive(Default)]
pub struct Books {
    list: ListState,
}

impl Screen for Books {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.reader);
        let count = cx.sys.books();
        let event = ui.autofocus().list(CONTENT, 40, count, &mut self.list, |c, r, i, on| {
            let Some(b) = cx.sys.book(i) else { return };
            c.fill(r, Ink::White);
            c.text_fit(8, r.y + 10, 150, &b.title, &UI_BOLD, Ink::Black);
            c.text_fit(8, r.y + 25, 150, &b.author, &SMALL, Ink::Black);
            let read: Str<8> = b.read.map_or(s.new_book.into(), |p| text!("{p} %"));
            c.text_right(232, r.y + 10, &read, &SMALL, Ink::Black);
            if let Some(p) = b.read {
                draw_progress(c, Rect::new(168, r.y + 25, 64, 6), p.into(), 100);
            }
            if on {
                c.invert(r);
            } else {
                c.dots(8, r.bottom() - 1, 224, Ink::Black);
            }
        });
        let mut bar = ui.bar();
        let read = bar.left(s.read) || matches!(event, Some(ListEvent::Open(_)));
        if bar.left(Button::only(&icons::FIND)) | bar.pop(s.last_read) {
            cx.toast(s.not_yet);
        }
        if read && count > 0 {
            return Nav::Go(Id::Page, self.list.sel() as u32);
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

/// A page is a page: no scrolling. Argument: the book's place in the list.
#[derive(Default)]
pub struct Page {
    title: Str<64>,
}

impl Screen for Page {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.title = cx.sys.book(arg as usize).map_or(Str::new(), |b| b.title);
        cx.sys.open_book(arg as usize);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(&self.title);
        let mut by = match ui.press().map(|p| p.key) {
            Some(Key::Char(' ') | Key::Right | Key::Down | Key::PageDown | Key::Enter) => 1,
            Some(Key::Left | Key::Up | Key::PageUp) => -1,
            _ => 0,
        };
        let page = Rect::new(0, CONTENT.y, CONTENT.w, CONTENT.h + 34);
        match ui.gesture(page) {
            // The left third goes back, as the thumb of that hand expects.
            Some(Gesture::Tap(p)) => by = if p.x < 80 { -1 } else { 1 },
            Some(Gesture::Drop { swipe: Some(Dir::Left | Dir::Up), .. }) => by = 1,
            Some(Gesture::Drop { swipe: Some(Dir::Right | Dir::Down), .. }) => by = -1,
            _ => {}
        }
        if by != 0 {
            ui.take();
            if !cx.sys.turn(by) {
                cx.toast(if by < 0 { s.first_page } else { s.last_page });
            }
        }
        for l in (0..).map_while(|i| cx.sys.book_line(i)) {
            let font = if l.bold { &READ_BOLD } else { &READ };
            let (x, y) = (i32::from(l.x), CONTENT.y + i32::from(l.y));
            if l.centred {
                ui.c.text_centre(120, y, &l.text, font, Ink::Black);
            } else {
                ui.c.text(x, y, &l.text, font, Ink::Black);
            }
        }
        let p = cx.sys.book_place();
        ui.c.hline(0, BAR_TOP, CONTENT.w);
        draw_progress(&mut ui.c, Rect::new(8, BAR_TOP + 9, 224, 6), p.page as i32, p.pages as i32);
        let at: Str<32> = text!("{} {} {} {}", s.page, p.page, s.of, p.pages);
        ui.c.text(8, BAR_TOP + 21, &at, &SMALL, Ink::Black);
        if let Some(m) = p.minutes {
            ui.c.text_right(232, BAR_TOP + 21, &text!("{m} {}", s.left_in_chapter) as &Str<48>, &SMALL, Ink::Black);
        }
        Nav::Stay
    }

    fn place(&self, _: &mut Cx<'_>) -> Str<32> {
        self.title.as_str().into()
    }
}
