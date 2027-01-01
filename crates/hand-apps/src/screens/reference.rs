//! `r12` to `r14`: the reference for Rune and for the functions of HandOS.
//! It works without a network. Numbers of pages are good for one run only:
//! nothing keeps them.

use super::Id;
use super::parts::{restore_list, save_list};
use crate::screen::{Cx, Message, Nav, Resume, Screen};
use core::fmt::Write;
use hand_reference::{Entry, Id as Page, Kind, LineKind, Measure, Reference as Book, Style};
use hand_ui::font::{Font, HEAD, SMALL, SMALL_BOLD, TERM6, UI, UI_BOLD};
use hand_ui::tokens::layout::ROW;
use hand_ui::{
    BAR_TOP, Button, CONTENT, Edit, Gesture, Ink, Key, ListEvent, ListState, Menu, Mode, Rect, Row, Str, TEXT_ROOM, Ui,
    draw_row, draw_scrollbar, icons, text,
};

/// The chapter with which the part on the language begins. Those before it
/// are about apps.
const LANGUAGE: &str = "First steps";

/// What part `tab` lists.
fn listed(book: Book<'static>, tab: usize) -> impl Iterator<Item = Entry<'static>> {
    let language = book.named(LANGUAGE).map_or(0, |e| e.id.0);
    book.entries().filter(move |e| match (tab, e.kind) {
        (0, Kind::Chapter) => e.id.0 < language,
        (0, Kind::Module) => e.is_handos(),
        (1, Kind::Chapter) => e.id.0 >= language,
        (2, Kind::Module) => !e.is_handos(),
        _ => false,
    })
}

/// The second line: other words for it, or what is in it.
fn about(book: Book<'static>, e: &Entry<'static>) -> Str<64> {
    if !e.words.is_empty() {
        return e.words.into();
    }
    if !matches!(e.kind, Kind::Module | Kind::Type | Kind::Trait) {
        return e.args.into();
    }
    let mut s = Str::new();
    for (i, c) in book.children(e.id).take(6).enumerate() {
        _ = write!(s, "{}{}", if i > 0 { ", " } else { "" }, c.short());
    }
    s
}

fn row(book: Book<'static>, c: &mut hand_ui::Canvas<'_>, r: Rect, e: &Entry<'static>, on: bool) {
    let n = if e.kind == Kind::Chapter { 0 } else { book.children(e.id).count() };
    let count: Str<8> = if n > 0 { text!("{n}") } else { Str::new() };
    draw_row(c, r, &Row::new(e.name).second(&about(book, e)).corner(&count).bold(), on);
}

/// A module is a list first, all else a page.
fn open(e: &Entry<'static>) -> Nav {
    Nav::Go(if e.kind == Kind::Module { Id::RefModule } else { Id::RefPage }, e.id.0.into())
}

/// The three parts, and the search through all of them.
#[derive(Default)]
pub struct Reference {
    tab: usize,
    list: ListState,
    what: Str<48>,
    edit: Edit,
}

impl Reference {
    fn search(&mut self, cx: &mut Cx<'_>) {
        self.list = ListState::default();
        cx.sys.workshop(&mut |w| {
            w.asked = self.what;
            w.book().search(&self.what, &mut w.found);
        });
    }

    /// Opens the row in focus, if there is one.
    fn go(&self, cx: &mut Cx<'_>) -> Nav {
        let (i, book) = (self.list.sel(), cx.sys.reference());
        if self.what.trim().is_empty() {
            return listed(book, self.tab).nth(i).map_or(Nav::Stay, |e| open(&e));
        }
        let mut hit = None;
        cx.sys.workshop(&mut |w| hit = w.found.iter().nth(i));
        hit.and_then(|p| book.entry(p)).map_or(Nav::Stay, |e| open(&e))
    }

    fn look_for(&mut self, cx: &mut Cx<'_>, what: Str<48>) {
        self.what = what;
        self.edit = Edit::at_end(&self.what);
        self.search(cx);
    }
}

impl Screen for Reference {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, book) = (cx.s, cx.sys.reference());
        ui.title_back(s.reference);
        if book.is_empty() {
            ui.c.prose((8, CONTENT.y + 8), 224, 15, s.no_reference, &UI, Ink::Black, BAR_TOP - 3);
            return Nav::Stay;
        }
        // The field takes letters; the arrows are for the list.
        let step = i32::from(ui.key(Key::Down)) - i32::from(ui.key(Key::Up));
        let field = Rect::new(8, CONTENT.y + 6, 224, 26);
        if ui.autofocus().field(field, &mut self.edit, &mut self.what, s.search_pages) {
            self.search(cx);
        }
        let searching = !self.what.trim().is_empty();
        let mut area = Rect::new(0, CONTENT.y + 38, CONTENT.w, CONTENT.h - 38);
        let mut tab = self.tab;
        if !searching {
            let page = area;
            area.take_top(26);
            if ui.tabs(page.y, &s.reference_parts, &mut tab, area) {
                (self.tab, self.list) = (tab, ListState::default());
            }
        }
        let mut hits = [Page(0); hand_reference::MAX_HITS];
        let mut count = 0;
        if searching {
            cx.sys.workshop(&mut |w| {
                count = w.found.iter().len();
                hits.iter_mut().zip(w.found.iter()).for_each(|(a, b)| *a = b);
            });
        } else {
            count = listed(book, self.tab).count();
        }
        let entry = |i: usize| if searching { book.entry(*hits.get(i)?) } else { listed(book, tab).nth(i) };
        if step != 0 {
            self.list.select((self.list.sel() as i32 + step).clamp(0, count.max(1) as i32 - 1) as usize);
        }
        // The field has the focus, but Enter opens a row: show which, once
        // the arrows or a search say so.
        let sel = Some(self.list.sel()).filter(|i| ui.focus_shown() && (searching || *i > 0));
        let event = ui.list(area, ROW, count, &mut self.list, |c, r, i, on| {
            if let Some(e) = entry(i) {
                row(book, c, r, &e, on || sel == Some(i));
            }
        });
        if searching && count == 0 {
            ui.c.label(8, area.y + 10, 224, s.nothing_found, &UI, Ink::Black);
        }
        let mut bar = ui.bar();
        let go = bar.left(Button::new(s.open).enter());
        if bar.right(s.examples) {
            self.look_for(cx, s.example_word.into());
            return Nav::Stay;
        }
        if go || matches!(event, Some(ListEvent::Open(_))) { self.go(cx) } else { Nav::Stay }
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        if !cx.sys.reference().is_empty() {
            m.item(cx.s.open, 'O', 0).item(cx.s.examples, 'E', 1);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(0) => return self.go(cx),
            Message::Command(_) => self.look_for(cx, cx.s.example_word.into()),
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        save_list(&self.list, self.tab as u32, (!self.what.is_empty()).into())
    }

    fn restore(&mut self, cx: &mut Cx<'_>, r: &Resume) {
        if r.0[3] != 0 {
            let mut what = Str::new();
            cx.sys.workshop(&mut |w| what = w.asked);
            self.look_for(cx, what);
        }
        (self.tab, self.list) = (r.0[2] as usize, restore_list(r));
    }
}

/// The functions of a module. The first row is the page about the module.
#[derive(Default)]
pub struct RefModule {
    id: u32,
    list: ListState,
}

impl Screen for RefModule {
    fn open(&mut self, _: &mut Cx<'_>, id: u32) {
        self.id = id;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, book) = (cx.s, cx.sys.reference());
        let id = Page(self.id as u16);
        let name = book.entry(id).map_or("", |e| e.name);
        ui.title_back(name);
        let nth = |i: usize| match i.checked_sub(1) {
            None => book.entry(id),
            Some(i) => book.children(id).nth(i),
        };
        let count = book.children(id).count() + 1;
        let event = ui.autofocus().list(CONTENT, ROW, count, &mut self.list, |c, r, i, on| {
            let Some(e) = nth(i) else { return };
            if i == 0 {
                let head: Str<48> = text!("{} {name}", s.about_module);
                draw_row(c, r, &Row::new(&head).second(&about(book, &e)).bold(), on);
            } else {
                row(book, c, r, &e, on);
            }
        });
        let mut bar = ui.bar();
        if bar.left(s.open) || matches!(event, Some(ListEvent::Open(_))) {
            return Nav::Go(Id::RefPage, nth(self.list.sel()).map_or(0, |e| e.id.0.into()));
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

/// Columns and letters of a page.
#[derive(Clone, Copy)]
struct Letters {
    large: bool,
}

impl Letters {
    fn font(self, kind: LineKind, style: Style) -> &'static Font {
        let font: &'static Font = match (kind, style) {
            (LineKind::Heading, _) => &HEAD,
            (LineKind::Code | LineKind::Output | LineKind::Declaration, _) | (_, Style::Code) => &TERM6,
            (LineKind::See, _) => &SMALL,
            (_, Style::Bold) => &UI_BOLD,
            _ => &UI,
        };
        if self.large { font.larger() } else { font }
    }

    /// The left edge, and the way to the next row.
    fn place(self, kind: LineKind) -> (i32, i32) {
        let (x, lead) = match kind {
            LineKind::Heading => (8, 22),
            LineKind::Code => (14, 12),
            LineKind::Output => (50, 12),
            LineKind::Declaration => (8, 13),
            LineKind::Item => (18, 15),
            LineKind::See => (32, 13),
            LineKind::Text | LineKind::Note => (8, 15),
        };
        let more = if self.large && kind != LineKind::Heading { 4 } else { 0 };
        (x, lead + more)
    }
}

impl Measure for Letters {
    fn width(&self, kind: LineKind) -> i32 {
        // The bar at the right keeps its place, and so does the hook before
        // the rest of a long line of code.
        match kind {
            LineKind::Code if self.large => 26 * 8,
            LineKind::Code => 35 * 6,
            _ => 234 - self.place(kind).0,
        }
    }

    fn advance(&self, kind: LineKind, style: Style, c: char) -> i32 {
        self.font(kind, style).advance(c)
    }
}

/// Links of one page that a finger or the arrows can reach.
const LINKS: usize = 24;

/// One page. Argument: its number.
#[derive(Default)]
pub struct RefPage {
    id: u32,
    top: i32,
    /// The height of all, as last drawn.
    all: i32,
    /// The link that Enter opens, counted from the start of the page.
    link: Option<usize>,
    /// Where the links are now, and where they lead.
    links: [Option<(Rect, u16)>; LINKS],
}

impl RefPage {
    /// Goes through the page, and draws it if `ui` draws.
    fn page(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let s = cx.s;
        let letters = Letters { large: ui.c.is_large() };
        // How much deeper a line is.
        let deep = if letters.large { 4 } else { 0 };
        cx.sys.workshop(&mut |w| {
            let Ok(page) = w.book().page(Page(self.id as u16), &mut w.memory) else { return };
            let mut y = CONTENT.y + 8 - self.top;
            let mut last: Option<LineKind> = None;
            let mut links = 0;
            self.links = [None; LINKS];
            ui.c.clipped(CONTENT, |c| {
                for r in page.rows(letters) {
                    let (x, lead) = letters.place(r.kind);
                    // Space where one line ends and the next is of another
                    // kind, or is a paragraph of its own.
                    let close = matches!(r.kind, LineKind::Code | LineKind::Output);
                    if r.first && last.is_some_and(|l| l != r.kind || !close) {
                        y += 5;
                    }
                    if r.first && last != Some(r.kind) {
                        match r.kind {
                            LineKind::Output => _ = c.label(8, y + 2 + deep / 2, 40, s.prints, &SMALL_BOLD, Ink::Black),
                            LineKind::See => _ = c.label(8, y + deep / 4, 22, s.see, &SMALL_BOLD, Ink::Black),
                            _ => {}
                        }
                    }
                    last = Some(r.kind);
                    match r.kind {
                        LineKind::Code => c.fill(Rect::new(8, y - 1, 1, lead), Ink::Black),
                        LineKind::Item if r.first => c.fill(Rect::new(10, y + 3 + deep / 2, 3, 3), Ink::Black),
                        _ => {}
                    }
                    let mut at = x;
                    if r.kind == LineKind::Declaration && r.first {
                        // The name is bold: struck twice.
                        let line = r.spans().next().map_or("", |s| s.text);
                        let end = line.find('(').unwrap_or(line.len());
                        let font = letters.font(r.kind, Style::Code);
                        c.text(x + 1, y, line.get(..end).unwrap_or(""), font, Ink::Black);
                    }
                    if r.kind == LineKind::Code && !r.first {
                        c.polyline([(x + 1, y + 2), (x + 1, y + 6), (x + 4, y + 6)], 1, Ink::Black);
                        at += 6;
                    }
                    for span in r.spans() {
                        let font = letters.font(r.kind, span.look.style);
                        let code = letters.font(r.kind, Style::Code);
                        let end = c.text(at, y, span.text, font, Ink::Black);
                        if core::ptr::eq(font, code) && matches!(span.look.style, Style::Keyword | Style::Bold) {
                            c.text(at + 1, y, span.text, font, Ink::Black);
                        }
                        if let Some(to) = span.look.link {
                            c.dots(at, y + 11 + deep, end - at, Ink::Black);
                            if self.link == Some(links) {
                                c.invert(Rect::new(at - 1, y - 2, end - at + 2, 13 + deep));
                            }
                            if let Some(slot) = self.links.get_mut(links) {
                                *slot = Some((Rect::new(at, y - 3, end - at, lead), to.0));
                            }
                            links += 1;
                        }
                        at = end;
                    }
                    y += lead;
                }
            });
            self.all = y + self.top + 6 - CONTENT.y;
        });
    }

    fn scroll(&mut self, by: i32) {
        self.top = (self.top + by).clamp(0, (self.all - CONTENT.h).max(0));
    }

    /// Marks the next link or the one before, and brings it into sight.
    fn mark(&mut self, forward: bool) {
        let count = self.links.iter().flatten().count();
        if count == 0 {
            return;
        }
        let i = match (self.link, forward) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(i), true) => (i + 1) % count,
            (Some(i), false) => (i + count - 1) % count,
        };
        self.link = Some(i);
        if let Some((r, _)) = self.links[i]
            && !(CONTENT.y..CONTENT.bottom() - r.h).contains(&r.y)
        {
            self.scroll(r.y - CONTENT.y - CONTENT.h / 2);
        }
    }

    /// The first example becomes a project, or goes to the clipboard.
    fn take(&self, cx: &mut Cx<'_>, name: &str, attempt: bool) -> Nav {
        let mut source: Str<TEXT_ROOM> = Str::new();
        cx.sys.workshop(&mut |w| {
            if let Ok(page) = w.book().page(Page(self.id as u16), &mut w.memory)
                && let Some(e) = page.examples().next()
            {
                _ = write!(source, "{e}");
            }
        });
        if source.is_empty() {
            cx.toast(cx.s.no_example);
            return Nav::Stay;
        }
        if !attempt {
            cx.copy(&source);
            return Nav::Stay;
        }
        let short = name.rsplit("::").next().unwrap_or(name);
        match cx.sys.create_program(short, &source) {
            Some(id) => return Nav::Go(Id::Code, id),
            None => cx.toast(cx.s.store_full),
        }
        Nav::Stay
    }
}

impl Screen for RefPage {
    fn open(&mut self, _: &mut Cx<'_>, id: u32) {
        self.id = id;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, book) = (cx.s, cx.sys.reference());
        let name = book.entry(Page(self.id as u16)).map_or("", |e| e.name);
        ui.title_back(name);
        self.page(ui, cx);
        match ui.press().map(|p| p.key) {
            Some(Key::Down) => self.scroll(45),
            Some(Key::Up) => self.scroll(-45),
            Some(Key::PageDown | Key::Char(' ')) => self.scroll(CONTENT.h - 30),
            Some(Key::PageUp) => self.scroll(30 - CONTENT.h),
            Some(Key::Right) => self.mark(true),
            Some(Key::Left) => self.mark(false),
            _ => {}
        }
        let mut to = None;
        if let Some((_, dy)) = ui.pulled(CONTENT, Some(CONTENT.h - 30)) {
            self.scroll(-dy);
        }
        if let Some(Gesture::Tap(p)) = ui.gesture(CONTENT) {
            to = self.links.iter().flatten().find(|l| l.0.inset(-6).contains(p)).map(|l| l.1);
        }
        if self.all > CONTENT.h {
            ui.c.tell_part(CONTENT, 0, self.top, self.all);
            draw_scrollbar(&mut ui.c, CONTENT, self.top, CONTENT.h, self.all);
        }
        ui.set_mode(Mode::Keys);
        let marked = self.link.and_then(|l| self.links.get(l).copied().flatten());
        if marked.is_some() && ui.key(Key::Enter) {
            to = marked.map(|l| l.1);
        }
        if let Some(id) = to {
            return Nav::Go(Id::RefPage, id.into());
        }
        let mut bar = ui.bar();
        let attempt = bar.left(Button::new(s.attempt).enter());
        let copy = bar.left(s.copy);
        let forward = bar.right(Button::only(&icons::FORWARD, s.next));
        let back = bar.right(Button::only(&icons::BACK, s.previous));
        if attempt || copy {
            return self.take(cx, name, attempt);
        }
        let next = if forward { self.id.checked_add(1) } else { self.id.checked_sub(1) };
        match next.filter(|n| (forward || back) && (*n as usize) < book.len()) {
            Some(n) => Nav::Replace(Id::RefPage, n),
            None => Nav::Stay,
        }
    }

    fn save(&self) -> Resume {
        Resume([self.top as u32, 0, 0, 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.top = r.0[0] as i32;
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        cx.sys.reference().entry(Page(self.id as u16)).map_or(Str::new(), |e| e.name.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_part_lists_its_own() {
        let book = crate::workshop::shipped();
        assert!(listed(book, 0).any(|e| e.name == "ui"));
        assert_eq!(listed(book, 1).next().unwrap().name, LANGUAGE);
        assert!(listed(book, 1).all(|e| e.kind == Kind::Chapter));
        assert!(listed(book, 2).all(|e| e.name.starts_with("std")));
        let all = listed(book, 0).chain(listed(book, 1)).chain(listed(book, 2)).count();
        assert_eq!(all, book.entries().filter(|e| matches!(e.kind, Kind::Chapter | Kind::Module)).count());
        // A page without words says what is in it.
        assert!(!about(book, &book.named("std::vec").unwrap()).is_empty());
    }
}
