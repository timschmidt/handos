//! `72b-books`, `72-reader`, and the contents of a book.

use super::Id;
use super::parts::{Finder, FinderEvent, choose, over, restore_list, save_list};
use super::pictures::ASKED;
use crate::screen::{Cx, Gone, Message, Nav, Resume, Screen};
use crate::services::{BookState, Hunt, Listing};
use hand_ui::font::{SMALL, UI, UI_BOLD};
use hand_ui::{
    BAR_TOP, Button, CONTENT, Dir, Gesture, Ink, Key, ListEvent, ListState, Menu, Rect, Row, Str, Ui, draw_progress,
    draw_row, icons, text,
};

#[derive(Default)]
pub struct Books {
    list: ListState,
}

const AGAIN: u16 = 0;
const WHOLE_CARD: u16 = 1;

impl Screen for Books {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        cx.sys.find_books(None);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.reader);
        let count = cx.sys.books();
        let event = ui.autofocus().list(CONTENT, 40, count, &mut self.list, |c, r, i, on| {
            c.fill(r, Ink::White);
            let Some(b) = cx.sys.book(i) else {
                // Still being read: a row all the same.
                c.label(8, r.y + 10, 224, "…", &UI_BOLD, Ink::Black);
                if !on {
                    c.dots(8, r.bottom() - 1, 224, Ink::Black);
                }
                return;
            };
            let (first, second) = c.two_lines(r, (10, 25));
            let read: Str<8> = b.read.map_or(s.new_book.into(), |p| text!("{p} %"));
            let left = c.label_right(232, first, 64, &read, &SMALL, Ink::Black);
            let room = if c.is_large() { left - 16 } else { 150 };
            c.label(8, first, room, &b.title, &UI_BOLD, Ink::Black);
            c.label(8, second, 150, &b.author, &SMALL, Ink::Black);
            if let Some(p) = b.read {
                draw_progress(c, Rect::new(168, second, 64, 6), p.into(), 100);
            }
            if on {
                c.invert(r);
            } else {
                c.dots(8, r.bottom() - 1, 224, Ink::Black);
            }
        });
        if let Listing::Looking(n) = cx.sys.book_list() {
            ui.empty(&icons::APP_READER, s.looking_for_books, &s.count(n.into(), s.books_found), None);
        } else if count == 0 {
            let card = cx.sys.book_list() != Listing::NoCard;
            let (head, lines) = if card { (s.no_books, s.no_books_why) } else { (s.no_card, s.no_books_card) };
            ui.empty(if card { &icons::APP_READER } else { &icons::CARD_64 }, head, lines, None);
        }
        let mut bar = ui.bar();
        let read = bar.left(over(s, count, s.read)) || matches!(event, Some(ListEvent::Open(_)));
        let by_title = cx.sys.books_by_title();
        if bar.pop(if by_title { s.by_title } else { s.last_read }) {
            choose(cx, 0, [s.last_read, s.by_title], Some(by_title.into()));
        }
        // A row that is still being read cannot be opened yet.
        match cx.sys.book(self.list.sel()).filter(|_| read) {
            Some(b) => Nav::Go(Id::Page, b.key),
            None => Nav::Stay,
        }
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        m.item(cx.s.books_again, 'R', AGAIN).item(cx.s.books_whole_card, 'W', WHOLE_CARD);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(c) => cx.sys.find_books(Some(c == WHOLE_CARD)),
            Message::Chosen(by_title) => cx.sys.sort_books(by_title != 0),
            _ => return Nav::Stay,
        }
        self.list = ListState::new();
        Nav::Stay
    }

    fn save(&self) -> Resume {
        save_list(&self.list, 0, 0)
    }

    fn restore(&mut self, cx: &mut Cx<'_>, r: &Resume) {
        // The one that was read just now is on top.
        if cx.sys.books_by_title() {
            self.list = restore_list(r);
        }
    }
}

/// A page is a page: no scrolling. Argument: the book's key, or
/// [`ASKED`] for one that was opened as a file.
#[derive(Default)]
pub struct Page {
    title: Str<64>,
    finder: Option<Finder>,
    /// Somebody waits for what the search says.
    asked: bool,
}

impl Page {
    fn find(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let Some(f) = &mut self.finder else { return };
        match f.view(ui, cx.s) {
            Some(FinderEvent::Next) => {
                cx.sys.find_in_book(&f.what);
                self.asked = true;
            }
            Some(FinderEvent::Close) => {
                (self.finder, self.asked) = (None, false);
                cx.sys.find_in_book("");
                ui.refocus();
            }
            None => {}
        }
        if self.asked {
            match cx.sys.hunt() {
                Hunt::Looking => return,
                Hunt::Nowhere => cx.toast(cx.s.nothing_found),
                Hunt::Idle | Hunt::Found => {}
            }
            self.asked = false;
        }
    }
}

impl Screen for Page {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        if arg == ASKED {
            cx.sys.reopen_book_file();
            self.title = cx.sys.book_title();
            return;
        }
        cx.sys.open_book(arg);
        self.title = cx.sys.book_title();
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        // An EPUB says its title only when it is open.
        let title = cx.sys.book_title();
        if !title.is_empty() {
            self.title = title;
        }
        ui.title(&self.title);
        match cx.sys.book_state() {
            BookState::Ready => {}
            BookState::Opening(percent) => {
                ui.empty(&icons::APP_READER, s.opening_book, s.opening_book_why, None);
                draw_progress(&mut ui.c, Rect::new(40, 200, 160, 9), percent.into(), 100);
                return Nav::Stay;
            }
            BookState::Failed => {
                ui.empty(&icons::ALERT, s.bad_book, s.bad_book_why, None);
                return Nav::Stay;
            }
        }
        // Letters, Enter and the arrows to the sides belong to the search.
        let finding = self.finder.is_some();
        let mut by = match ui.press().map(|p| p.key) {
            Some(Key::Down | Key::PageDown) if finding => 1,
            Some(Key::Up | Key::PageUp) if finding => -1,
            _ if finding => 0,
            Some(Key::Char(' ') | Key::Right | Key::Down | Key::PageDown | Key::Enter) => 1,
            Some(Key::Left | Key::Up | Key::PageUp) => -1,
            _ => 0,
        };
        let page = Rect::new(0, CONTENT.y, CONTENT.w, CONTENT.h + if finding { 0 } else { 34 });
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
        let (faces, large) = (cx.sys.book_faces(), ui.c.is_large());
        for l in (0..).map_while(|i| cx.sys.book_line(i)) {
            let font = faces.of(l.bold, large);
            let (x, y) = (i32::from(l.x), CONTENT.y + i32::from(l.y));
            let x = if l.centred { 120 - font.width(&l.text) / 2 } else { x };
            let ink = if l.found { Ink::White } else { Ink::Black };
            if l.found {
                ui.c.fill(Rect::new(x - 1, y - 3, font.width(&l.text) + 2, faces.of(false, large).cap + 8), Ink::Black);
            }
            ui.c.text(x, y, &l.text, font, ink);
        }
        if finding {
            self.find(ui, cx);
            return Nav::Stay;
        }
        let p = cx.sys.book_place();
        ui.c.hline(0, BAR_TOP, CONTENT.w);
        if p.pages == 0 {
            return Nav::Stay;
        }
        ui.c.tell_page(CONTENT, p.page as i32, p.pages as i32);
        draw_progress(&mut ui.c, Rect::new(8, BAR_TOP + 9, 224, 6), p.page as i32, p.pages as i32);
        let at: Str<32> = text!("{} {} {} {}", s.page, p.page, s.of, p.pages);
        let left: Str<48> = p.minutes.map_or(Str::new(), |m| text!("{m} {}", s.left_in_chapter));
        ui.c.label_ends((8, 232), BAR_TOP + 21, [&at, &left], [&SMALL; 2], Ink::Black);
        Nav::Stay
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        if cx.sys.book_state() != BookState::Ready {
            return;
        }
        let s = cx.s;
        m.item(s.contents, 'C', 0).item(s.bookmarks, 'B', 1).item(s.add_bookmark, 'M', 2);
        m.group().item(s.find_in_book, 'F', 3);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(2) => {
                let done = cx.sys.add_bookmark();
                cx.toast(if done { cx.s.bookmarked } else { cx.s.many_bookmarks });
            }
            Message::Command(3) => self.finder = Some(Finder::default()),
            Message::Command(tab) => return Nav::Go(Id::Contents, tab.into()),
            _ => {}
        }
        Nav::Stay
    }

    fn leave(&mut self, cx: &mut Cx<'_>) {
        cx.sys.close_book();
    }

    fn place(&self, _: &mut Cx<'_>) -> Str<32> {
        self.title.as_str().into()
    }
}

/// Where one can go in the open book. Argument: 0 for its chapters, 1 for the
/// bookmarks.
#[derive(Default)]
pub struct Contents {
    marks: bool,
    list: ListState,
}

impl Contents {
    fn go(&self, cx: &mut Cx<'_>) -> Nav {
        let to = self.list.sel();
        if self.marks && cx.sys.bookmark(to).is_some() {
            cx.sys.go_to_bookmark(to);
        } else if !self.marks && to < cx.sys.chapters() {
            cx.sys.go_to_chapter(to);
        } else {
            return Nav::Stay;
        }
        Nav::Back
    }

    fn delete(&self, cx: &mut Cx<'_>) {
        let i = self.list.sel();
        if cx.sys.bookmark(i).is_some() {
            cx.sys.drop_bookmark(i);
            cx.toast_undo(cx.s.bookmark_gone, Gone::Bookmark);
        }
    }
}

impl Screen for Contents {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.marks = arg != 0;
        cx.sys.stay_in_book();
    }

    fn leave(&mut self, cx: &mut Cx<'_>) {
        cx.sys.close_book();
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, marks) = (cx.s, self.marks);
        ui.title_back(if marks { s.bookmarks } else { s.contents });
        let count = if marks { (0..).take_while(|i| cx.sys.bookmark(*i).is_some()).count() } else { cx.sys.chapters() };
        let event = ui.autofocus().list(CONTENT, 33, count, &mut self.list, |c, r, i, on| {
            if marks {
                let Some((words, percent)) = cx.sys.bookmark(i) else { return };
                draw_row(c, r, &Row::new(&words).value(&text!("{percent} %") as &Str<8>), on);
            } else {
                let Some((name, deep)) = cx.sys.chapter(i) else { return };
                draw_row(c, r, &Row::new(""), on);
                let x = 8 + 12 * i32::from(deep.min(4));
                let (font, ink) = (if deep == 0 { &UI_BOLD } else { &UI }, if on { Ink::White } else { Ink::Black });
                c.label(x, r.y + (r.h - 9) / 2 - 1, 232 - x, &name, font, ink);
            }
        });
        if count == 0 {
            let (head, why) = if marks { (s.no_bookmarks, s.no_bookmarks_why) } else { (s.no_contents, "") };
            ui.empty(&icons::APP_READER, head, why, None);
        }
        let mut bar = ui.bar();
        let go = bar.left(over(s, count, s.open)) || matches!(event, Some(ListEvent::Open(_)));
        if marks && bar.left(over(s, count, Button::only(&icons::TRASH, s.delete))) {
            self.delete(cx);
        }
        let tabs = [s.contents, s.bookmarks];
        if bar.pop(tabs[usize::from(marks)]) {
            choose(cx, 0, tabs, Some(marks.into()));
        }
        if go { self.go(cx) } else { Nav::Stay }
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        m.item(cx.s.open, 'O', 0);
        if self.marks && cx.sys.bookmark(self.list.sel()).is_some() {
            m.group().item(cx.s.delete, 'T', 1);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Chosen(tab) => (self.marks, self.list) = (tab != 0, ListState::new()),
            Message::Command(0) => return self.go(cx),
            Message::Command(_) => self.delete(cx),
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        save_list(&self.list, self.marks.into(), 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        (self.list, self.marks) = (restore_list(r), r.0[2] != 0);
    }
}
