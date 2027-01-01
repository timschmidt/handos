//! Draws an app's page with the widgets of HandOS, and turns what the owner
//! does into events for the program.
//!
//! Focus, scrolling, typing and sliders work here without the program, at
//! the speed of the interface. The program hears of it afterwards.
//!
//! [`AppView::draw`] and [`AppView::input`] do everything for a window or a
//! test. Inside a screen of the shell, [`AppView::pass`] is one pass over the
//! page and what lies on it.

use crate::calls::{Permission, Permissions};
use crate::host::{Asked, Origin, Phase, Services, Session};
use crate::icons;
use crate::msg::Act;
use crate::page::{HAS_BACK, List, MENU_MAX, Map, PARTS_MAX, Page, Part, Stroke, Strokes, Style, Texts, WANTS_KEYS};
use hand_ui::font::{Font, HEAD, NUM26, SMALL, SMALL_BOLD, UI, UI_BOLD};
use hand_ui::tokens::layout::{MARGIN, ROW, ROW_COMPACT};
use hand_ui::{
    Button, CONTENT, Canvas, Dialog, Dir, Done, Edit, Fill, Gesture, Image, Ink, Input, Key, ListEvent, ListState,
    Menu, MenuEvent, Mode, Place as MenuPlace, Point, Rect, Request, Row, Status, Str, Surface, TextTools, Ui, UiState,
    draw_progress, draw_row, icons as pictures, popup_in, text,
};

/// The picture of an icon number, in the order of [`icons::NAMES`].
#[must_use]
pub fn picture(number: u8) -> Option<&'static Image> {
    static ALL: [&Image; icons::NAMES.len()] = {
        use pictures::*;
        [
            &BACK, &FORWARD, &UP, &DOWN, &MENU, &MORE, &ADD, &REMOVE, &CLOSE, &CHECK, &FIND, &SEND, &TRASH, &EDIT,
            &SHARE, &LOCATE, &LAYERS, &DOWNLOAD, &PLAY, &PAUSE, &PREV, &NEXT, &RECORD, &STOP, &CALL, &KEYBOARD, &LOCK,
            &STAR, &FOLDER, &FILE, &PERSON, &PIN, &ALERT, &ERASE, &REPEAT,
        ]
    };
    ALL.get(usize::from(number)).copied()
}

/// Draws maps: the app that owns the map files does it.
pub trait MapPainter {
    /// Draws the map without its pins into `r`. Gives where on the screen a
    /// place is.
    fn paint(&mut self, c: &mut Canvas<'_>, r: Rect, map: &Map<'_>);
}

/// Without maps: a frame and the pins' names.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoMap;

impl MapPainter for NoMap {
    fn paint(&mut self, c: &mut Canvas<'_>, r: Rect, map: &Map<'_>) {
        c.pattern(r, Fill::P12);
        let mut y = r.y + 8;
        for (_, name) in map.pins() {
            if y + 20 > r.bottom() {
                break;
            }
            c.card(Rect::new(r.x + 8, y, UI.width(name).min(r.w - 40) + 28, 18), 3, 1, Ink::Black, Ink::White);
            c.image(r.x + 10, y + 1, &pictures::PIN, Ink::Black);
            c.text_fit(r.x + 28, y + 5, r.w - 40, name, &UI, Ink::Black);
            y += 22;
        }
    }
}

/// The longest text in a field.
pub const FIELD_MAX: usize = 512;
type Typed = Str<FIELD_MAX>;

/// The field in use.
#[derive(Clone, Copy, Debug)]
struct Active {
    part: u16,
    edit: Edit,
    text: Typed,
    /// The event that told the program; `None` while it is not told yet.
    told: Option<u32>,
}

/// What lies over the page.
#[derive(Clone, Copy, Debug, Default)]
enum Over {
    #[default]
    None,
    Menu,
    /// The menu of a held row: the part, the row, and the mark of its text.
    Row(u16, u16, u32),
    /// The values of a part, or of the pop-up in the bar.
    Values(Option<u16>, ListState),
}

/// What a pass over a page found out.
#[derive(Clone, Copy, Debug)]
enum Did {
    Act(Act<'static>),
    Key(Str<12>),
    Typed,
    Over(Over),
}

/// What the list and the scrolling of a page remember.
#[derive(Clone, Copy, Debug, Default)]
struct Memory {
    place: u32,
    list: ListState,
    scroll: i32,
}

/// The parts of a page that can have the focus, in their order: the number of
/// each, and its name, or 0.
#[derive(Clone, Copy, Debug)]
struct Targets {
    all: [(u16, u32); PARTS_MAX],
    count: usize,
    /// How many come before them: the tabs count as one.
    first: usize,
}

impl Default for Targets {
    fn default() -> Self {
        Self { all: [(0, 0); PARTS_MAX], count: 0, first: 0 }
    }
}

impl Targets {
    fn new(page: &Page<'_>) -> Self {
        let mut t = Self { first: usize::from(!page.tabs.is_empty()), ..Self::default() };
        for (i, _) in page.parts.enumerate().filter(|(_, p)| targets(p) > 0) {
            if let Some(slot) = t.all.get_mut(t.count) {
                *slot = (i as u16, page.name_of(i).unwrap_or(0));
                t.count += 1;
            }
        }
        t
    }

    fn list(&self) -> &[(u16, u32)] {
        self.all.get(..self.count).unwrap_or(&[])
    }

    /// Where the target `t` of an older page is in this list.
    fn find(&self, t: (u16, u32)) -> Option<usize> {
        let of = |f: &dyn Fn(&(u16, u32)) -> bool| self.list().iter().position(|n| t.1 != 0 && f(n));
        // Two fields may be for the same place in the state.
        of(&|n| *n == t).or_else(|| of(&|n| n.1 == t.1))
    }

    /// The number that part `part` of an older page has now.
    fn part(&self, old: &Self, part: u16) -> Option<u16> {
        let t = old.list().iter().find(|t| t.0 == part)?;
        Some(self.list().get(self.find(*t)?)?.0)
    }
}

/// Tells rows apart (FNV-1a).
fn mark(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193))
}

/// The view of the app in front. No allocation; about 3.5 KB.
#[derive(Clone, Copy, Debug, Default)]
pub struct AppView {
    /// As in the launcher. Of an app from someone else the title always shows
    /// it first, so that such an app cannot pass for the system.
    name: Str<24>,
    ui: UiState,
    over_ui: UiState,
    /// The latest page is first.
    memory: [Memory; 8],
    shape: u32,
    /// The number of the page for which the rest is.
    number: u32,
    targets: Targets,
    active: Option<Active>,
    /// A slider's part and value, and the event that told the program.
    slider: Option<(u16, i32, u32)>,
    over: Over,
    /// The question for which `answer` is, and what is typed there.
    question: u32,
    answer: (Edit, Typed),
    toast: Option<(Str<96>, u64)>,
}

/// Bytes of words fit on three lines of a text of this width.
const WIDE: i32 = CONTENT.w - 2 * MARGIN;
const LEAD: i32 = 16;

fn is_figure(s: &str) -> bool {
    s.chars().all(|c| NUM26.has(c)) && NUM26.width(s) <= WIDE
}

/// The face of a text, how far its lines are apart, and the room around it.
fn look(style: Style, text: &str, large: bool) -> (&'static Font, i32, i32) {
    let more = if large { 4 } else { 0 };
    let (font, lead, around) = match style {
        Style::Big if is_figure(text) => return (&NUM26, 32, 8),
        // It is large already.
        Style::Big => return (&HEAD, 22, 8),
        Style::Bold => (&UI_BOLD, LEAD + more, 8),
        Style::Small => (&SMALL, 14 + more / 2, 6),
        Style::Plain => (&UI, LEAD + more, 8),
    };
    (if large { font.larger() } else { font }, lead, around)
}

/// The height of a part, or `None` if it takes what is left.
fn height(p: &Part<'_>, large: bool) -> Option<i32> {
    Some(match p {
        Part::Text { style, text } => {
            let (font, lead, around) = look(*style, text, large);
            let lines = if core::ptr::eq(font, &NUM26) { 1 } else { font.lines(text, WIDE).count().max(1) };
            lead * lines as i32 + around
        }
        Part::Line => 9,
        Part::Progress(_) => 24,
        // One line high also with large text: more of them stay in sight.
        Part::Field { .. } | Part::Number { .. } | Part::Switch { .. } | Part::Pick { .. } => ROW,
        Part::Slider { .. } => 44,
        Part::Canvas { .. } => CONTENT.h,
        Part::List(_) | Part::Map(_) => return None,
    })
}

/// How often a part takes the focus.
fn targets(p: &Part<'_>) -> usize {
    match p {
        Part::Field { .. }
        | Part::Number { .. }
        | Part::Switch { .. }
        | Part::Pick { .. }
        | Part::Slider { .. }
        | Part::Map(_) => 1,
        Part::List(l) => usize::from(!l.rows.is_empty()),
        _ => 0,
    }
}

/// The least height of a list or a map: below that, the page scrolls.
const FLEX_MIN: i32 = 3 * ROW;

/// Where the parts are, before scrolling, and the height of all.
struct Layout {
    flex: i32,
    all: i32,
    large: bool,
}

impl Layout {
    fn new(page: &Page<'_>, room: i32, large: bool) -> Self {
        let (mut fixed, mut flexible) = (0, 0);
        for p in page.parts {
            match height(&p, large) {
                Some(h) => fixed += h,
                None => flexible += 1,
            }
        }
        // Space above the first part, unless it reaches the edges itself.
        fixed += top_gap(page);
        let flex = if flexible == 0 { 0 } else { ((room - fixed) / flexible).max(FLEX_MIN) };
        Self { flex, all: fixed + flexible * flex, large }
    }

    fn height(&self, p: &Part<'_>) -> i32 {
        height(p, self.large).unwrap_or(self.flex)
    }
}

fn top_gap(page: &Page<'_>) -> i32 {
    match page.parts.clone().next() {
        Some(Part::Text { .. } | Part::Progress(_)) => 6,
        _ => 0,
    }
}

/// The program's name for a key that nothing took.
fn key_name(k: Key) -> Option<Str<12>> {
    Some(match k {
        Key::Char(' ') => "space".into(),
        Key::Char(c) => text!("{c}"),
        Key::Enter => "enter".into(),
        Key::Backspace => "backspace".into(),
        Key::Up => "up".into(),
        Key::Down => "down".into(),
        Key::Left => "left".into(),
        Key::Right => "right".into(),
        Key::PageUp => "page-up".into(),
        Key::PageDown => "page-down".into(),
        _ => return None,
    })
}

/// Draws the steps of a drawing whose left top corner is at `at`.
pub fn draw_strokes(c: &mut Canvas<'_>, at: Point, strokes: Strokes<'_>) {
    let mut ink = Ink::Black;
    let [ox, oy] = [at.x, at.y];
    let rect = |a: [i16; 4]| Rect::new(ox + i32::from(a[0]), oy + i32::from(a[1]), a[2].into(), a[3].into());
    let round = |[x, y, r]: [i16; 3]| {
        let r = i32::from(r).max(0);
        Rect::new(ox + i32::from(x) - r, oy + i32::from(y) - r, 2 * r + 1, 2 * r + 1)
    };
    for s in strokes {
        match s {
            Stroke::Rect(a) => c.fill(rect(a), ink),
            Stroke::Frame(a) => c.frame(rect(a), 1, ink),
            Stroke::Fill(a, 0) => c.fill(rect(a), Ink::White),
            Stroke::Fill(a, 1) => c.pattern(rect(a), Fill::P12),
            Stroke::Fill(a, 2) => c.pattern(rect(a), Fill::P25),
            Stroke::Fill(a, 3) => c.pattern(rect(a), Fill::P50),
            Stroke::Fill(a, _) => c.fill(rect(a), Ink::Black),
            Stroke::Line([x, y, x2, y2]) => {
                c.line((ox + i32::from(x), oy + i32::from(y)), (ox + i32::from(x2), oy + i32::from(y2)), 1, ink);
            }
            Stroke::Disc(a) => c.disc(round(a), ink),
            Stroke::Ring(a) => c.ring(round(a), 1, ink),
            Stroke::Dot([x, y]) => c.fill(Rect::new(ox + i32::from(x), oy + i32::from(y), 1, 1), ink),
            Stroke::Text([x, y], t) => _ = c.text(ox + i32::from(x), oy + i32::from(y), t, &UI, ink),
            Stroke::Icon([x, y], n) => {
                if let Some(im) = picture(n) {
                    c.image(ox + i32::from(x), oy + i32::from(y), im, ink);
                }
            }
            Stroke::White => ink = Ink::White,
            Stroke::Black => ink = Ink::Black,
        }
    }
}

/// Ids of menu lines: from 0 on those of the page, then its buttons, and those
/// for the row in focus, with their number and twelve bits that tell the row.
const BUTTON_LINE: u16 = 100;
const ROW_LINE: u16 = 0x8000;

fn row_line(row: &str) -> u16 {
    ROW_LINE | (mark(row) & 0xFFF) as u16
}

/// Letters that HandOS has for itself: copy, cut, paste, undo and select all in
/// every text, and its own two lines in the menu of an app.
const TAKEN: &str = "CXVZAEI";

/// Finds a letter for each line: the first in it that no line before has.
struct Letters(Str<28>);

impl Letters {
    fn next(&mut self, text: &str) -> char {
        let free = |c: &char| c.is_ascii_uppercase() && !self.0.contains(*c);
        let own = text.chars().map(|c| c.to_ascii_uppercase()).find(free);
        let letter = own.or_else(|| ('A'..='Z').find(free)).unwrap_or('?');
        self.0.push(letter);
        letter
    }
}

/// The menu of a row that is held.
fn row_menu(texts: Texts<'_>, m: &mut Menu) {
    let mut letters = Letters(TAKEN.into());
    for (i, t) in texts.take(MENU_MAX).enumerate() {
        m.item(t, letters.next(t), i as u16);
    }
}

impl AppView {
    #[must_use]
    pub fn new(name: &str) -> Self {
        Self { name: name.into(), ..Self::default() }
    }

    /// Something lies over the page and takes all input.
    #[must_use]
    pub fn is_covered(&self, s: &Session<'_>) -> bool {
        !matches!(self.over, Over::None) || s.question().is_some()
    }

    /// The lines of the app's own menu, six at most: those for the row in
    /// focus, the buttons of the page, and what the app has for the menu only.
    /// Buttons give way to the others, as they can be touched, and the first
    /// one of them goes first: Enter presses it. [`AppView::command`] takes the
    /// id.
    pub fn menu(&self, s: &Session<'_>, m: &mut Menu) {
        let Some((p, _)) = s.page() else { return };
        let row = self.row_in_focus(&p);
        let rows = row.map_or(0, |r| r.3.len());
        // Some apps have a line for a button already.
        let buttons = || p.buttons.enumerate().filter(|(_, b)| !p.menu.clone().any(|t| t == *b));
        let room = MENU_MAX.saturating_sub(rows + p.menu.len());
        let without = buttons().count().saturating_sub(room);

        // Those of the page come first here, so that their letters stay when
        // the focus moves.
        let mut letters = Letters(TAKEN.into());
        let mut some = |texts: Texts<'_>| {
            let mut all = Str::<8>::new();
            texts.for_each(|t| all.push(letters.next(t)));
            all
        };
        let (of_buttons, of_page) = (some(p.buttons), some(p.menu));
        if let Some((_, _, text, texts)) = row {
            for (i, t) in texts.take(MENU_MAX).enumerate() {
                m.item(t, letters.next(t), row_line(text) | ((i as u16) << 12));
            }
            m.group();
        }
        let letter = |of: &Str<8>, i: usize| of.chars().nth(i).unwrap_or('?');
        for (i, t) in buttons().skip(without) {
            m.item(t, letter(&of_buttons, i), BUTTON_LINE + i as u16);
        }
        for (i, t) in p.menu.enumerate().take(MENU_MAX.saturating_sub(rows)) {
            m.item(t, letter(&of_page, i), i as u16);
        }
    }

    /// The owner has chosen a line of the menu. The page may be another one by
    /// now: `label` is what they saw, and if no such line is there any more, or
    /// another row has the focus, nothing happens.
    pub fn command(&mut self, s: &mut Session<'_>, id: u16, label: &str) {
        if let Some(act) = self.meant(s, id, Some(label)) {
            self.tell(s);
            s.event(act);
        }
    }

    /// What a line does. Without a label it is the one with this number.
    fn meant<'a>(&self, s: &Session<'_>, id: u16, label: Option<&str>) -> Option<Act<'a>> {
        let (p, _) = s.page()?;
        // As long as a menu keeps them.
        let short = |t: &str| Str::<28>::from(t);
        let find = |mut texts: Texts<'_>, number: u16| match label {
            Some(l) => texts.position(|t| short(t) == short(l)).map(|i| i as u8),
            None => Some(number as u8),
        };
        if id >= ROW_LINE {
            let (part, row, text, texts) = self.row_in_focus(&p)?;
            let same = id & 0x8FFF == row_line(text);
            return find(texts, (id >> 12) & 7).filter(|_| same).map(|i| Act::RowMenu(part, row, i));
        }
        match id.checked_sub(BUTTON_LINE) {
            Some(i) => find(p.buttons, i).map(Act::Button),
            None => find(p.menu, id).map(Act::Menu),
        }
    }

    /// The list with a menu that has the focus: its part, the row
    /// and its text, the menu.
    /// Not after a touch, when no focus is shown; there one holds the row.
    fn row_in_focus<'p>(&self, page: &Page<'p>) -> Option<(u16, u16, &'p str, Texts<'p>)> {
        if self.ui.by_touch() {
            return None;
        }
        let mut n = usize::from(!page.tabs.is_empty());
        let focus = self.focus(n + page.parts.map(|p| targets(&p)).sum::<usize>())?;
        for (i, p) in page.parts.enumerate() {
            n += targets(&p);
            if n > focus {
                return match p {
                    Part::List(l) if !l.menu.is_empty() => {
                        let row = self.memory[0].list.sel().min(l.rows.len().saturating_sub(1));
                        Some((i as u16, row as u16, l.rows.clone().nth(row)?.text, l.menu))
                    }
                    _ => None,
                };
            }
        }
        None
    }

    /// Back, by key or by the title. False if the app has no page to go back
    /// to, and closes.
    pub fn back(&mut self, s: &mut Session<'_>) -> bool {
        let deep = s.page().is_some_and(|(p, _)| p.head.flags & HAS_BACK != 0);
        if deep {
            self.tell(s);
            s.event(Act::Back);
        }
        deep
    }

    fn memory(&mut self) -> &mut Memory {
        &mut self.memory[0]
    }

    /// The program sent another page: what belongs to the old one goes, and
    /// what is still there, though perhaps in another place, is kept.
    fn follow(&mut self, page: &Page<'_>, number: u32) {
        let h = &page.head;
        if self.memory[0].place != h.place {
            let i = self.memory.iter().position(|m| m.place == h.place).unwrap_or(self.memory.len() - 1);
            self.memory[..=i].rotate_right(1);
            if self.memory[0].place != h.place {
                self.memory[0] = Memory { place: h.place, ..Memory::default() };
            }
            self.ui.unfocus();
            (self.active, self.slider, self.over) = (None, None, Over::None);
            self.targets = Targets::new(page);
        } else if self.shape != h.shape {
            let (old, new) = (self.targets, Targets::new(page));
            let now = |part: u16| new.part(&old, part);
            self.active = self.active.and_then(|a| Some(Active { part: now(a.part)?, ..a }));
            self.slider = self.slider.and_then(|(part, v, told)| Some((now(part)?, v, told)));
            self.over = match self.over {
                Over::Values(Some(part), st) => now(part).map_or(Over::None, |p| Over::Values(Some(p), st)),
                // Their lines are known by number only.
                _ => Over::None,
            };
        }
        // An empty list takes no focus, so it moves without another shape.
        if self.shape != h.shape || self.number != number {
            let new = Targets::new(page);
            self.move_focus(&new);
            self.targets = new;
        }
        (self.shape, self.number) = (h.shape, number);
        // The row may be another one now.
        if let Over::Row(part, row, was) = self.over {
            let now = match page.parts.clone().nth(part.into()) {
                Some(Part::List(mut l)) => l.rows.nth(row.into()).map(|r| mark(r.text)),
                _ => None,
            };
            if now != Some(was) {
                self.over = Over::None;
            }
        }
        // Counting goes round after four thousand million.
        let knows = |n: u32| h.seen.wrapping_sub(n) < u32::MAX / 2;
        if let Some(a) = &mut self.active
            && a.told.is_some_and(knows)
            && let Some(Part::Field { text, .. } | Part::Number { text, .. }) = page.parts.clone().nth(a.part.into())
            && !same_number(text, &a.text)
            && *text != *a.text
        {
            a.text = text.into();
            a.edit = Edit::at_end(text);
        }
        if self.slider.is_some_and(|(_, _, told)| knows(told)) {
            self.slider = None;
        }
    }

    /// Parts came or went before the one with the focus.
    fn move_focus(&mut self, new: &Targets) {
        let old = self.targets;
        // Behind the parts come the buttons of the bar.
        let (end, new_end) = (old.first + old.count, new.first + new.count);
        let Some(was) = self.focus(end + crate::page::BUTTONS_MAX + 1) else { return };
        let now = match was.checked_sub(old.first).and_then(|i| old.list().get(i)) {
            // If it has gone, the next one has its number.
            Some(t) => new.find(*t).map_or(was, |i| new.first + i),
            None if was < old.first => was,
            None => was - end + new_end,
        };
        if now != was {
            // The kind of the last event has to stay the same.
            let input = if self.ui.by_touch() { Input::Touch(Gesture::Cancel) } else { Input::Key(Key::Menu.into()) };
            self.ui.unfocus();
            let status = Status::default();
            let mut ui = Ui::event(&mut self.ui, &status, input, 0);
            (0..=now).for_each(|_| _ = ui.focusable(Rect::default()));
            ui.focus_here();
        }
    }

    /// Sends what was typed and not told yet.
    fn tell(&mut self, s: &mut Session<'_>) {
        if self.active.is_none_or(|a| a.told.is_some()) {
            return;
        }
        // It could not be sent before, and the page may be another one now.
        if let Some((page, number)) = s.page() {
            self.follow(&page, number);
        }
        if let Some(a) = &mut self.active {
            a.told = s.event(Act::Text(a.part, &a.text));
        }
    }

    /// One pass inside a screen of the shell: the page, and over it a question
    /// or a choice. The app's menu, Back, and the sentences for a moment are
    /// for the shell: see [`AppView::menu`], [`AppView::back`] and
    /// [`Session::take_toast`].
    pub fn pass(
        &mut self,
        ui: &mut Ui<'_>,
        s: &mut Session<'_>,
        services: &mut dyn Services,
        map: &mut dyn MapPainter,
    ) {
        let covered = self.is_covered(s);
        if ui.drawing() || !covered {
            let mut st = self.state_for(s);
            st.covered = covered;
            ui.nested(&mut st, |ui| self.page_or_name(ui, s, map));
            self.ui = st;
        }
        if covered {
            let mut st = self.state_over(s);
            ui.nested(&mut st, |ui| self.over(ui, s, services));
            self.over_ui = st;
        }
    }

    /// The focus on the page. If there is a new page, it begins anew.
    fn state_for(&mut self, s: &Session<'_>) -> UiState {
        if let Some((page, number)) = s.page() {
            self.follow(&page, number);
        }
        self.ui
    }

    /// The focus on what lies over it. A new question begins anew.
    fn state_over(&mut self, s: &Session<'_>) -> UiState {
        if let Some((page, number)) = s.page() {
            self.follow(&page, number);
        }
        if let Some(q) = s.question()
            && self.question != q.number
        {
            self.question = q.number;
            self.over_ui.unfocus();
            self.answer = Default::default();
            if let Asked::Input { text, .. } = &q.what {
                self.answer = (Edit::at_end(text), text.as_str().into());
            }
        }
        self.over_ui
    }

    fn page_or_name(&mut self, ui: &mut Ui<'_>, s: &mut Session<'_>, map: &mut dyn MapPainter) {
        if !self.page(ui, s, map) {
            let name: Str<40> =
                if s.phase() == Phase::Starting { text!("{} · Starting…", self.name) } else { "".into() };
            ui.title(&name);
        }
    }

    /// One pass over the page, for an event or for drawing. Gives false if
    /// there is no page yet.
    fn page(&mut self, ui: &mut Ui<'_>, s: &mut Session<'_>, map: &mut dyn MapPainter) -> bool {
        self.tell(s);
        // With a question open, it waits for the owner.
        let working = s.is_working() && s.question().is_none();
        let foreign = s.origin() != Some(Origin::Own);
        let Some((page, number)) = s.page() else { return false };
        self.follow(&page, number);
        // The name comes first in any case.
        let after = page.head.title.strip_prefix(&*self.name).filter(|_| !self.name.is_empty());
        let named = after.is_some_and(|r| !r.starts_with(char::is_alphabetic));
        let mut title: Str<64> = if foreign && !named { text!("{}: ", self.name) } else { Str::new() };
        title.push_str(page.head.title);
        if working {
            title.push_str(" · Working…");
        }
        let did = self.body(ui, &page, &title, map);
        match did {
            Some(Did::Typed) => self.tell(s),
            Some(Did::Act(act)) => {
                let told = s.event(act);
                if let (Act::Slider(part, v), Some(n)) = (act, told) {
                    self.slider = Some((part, v, n));
                }
            }
            Some(Did::Key(k)) => _ = s.event(Act::Key(&k)),
            Some(Did::Over(o)) => {
                self.over = o;
                self.over_ui = UiState::new(self.ui.by_touch());
            }
            None => {}
        }
        if ui.drawing() {
            s.shown();
        }
        true
    }

    fn body(&mut self, ui: &mut Ui<'_>, page: &Page<'_>, title: &str, map: &mut dyn MapPainter) -> Option<Did> {
        let mut did = None;
        // This line belongs to the system: a page begins below it, and nothing
        // that a page draws gets out of its area.
        if page.head.flags & HAS_BACK != 0 {
            ui.title_back(title)
        } else {
            ui.title(title)
        }

        let mut area = CONTENT;
        let mut first = 0;
        if !page.tabs.is_empty() {
            let mut labels = [""; crate::page::TABS_MAX];
            page.tabs.zip(&mut labels).for_each(|(t, l)| *l = t);
            let mut on = page.tab.into();
            let bar = area.take_top(26);
            // A sideways movement changes the tab, except on a drawing.
            let still = page.parts.clone().any(|p| matches!(p, Part::Canvas { drags: true, .. } | Part::Map(_)));
            if ui.tabs(bar.y, &labels[..page.tabs.len()], &mut on, if still { Rect::default() } else { area }) {
                did = Some(Did::Act(Act::Tab(on as u8)));
            }
            first = 1;
        }

        let layout = Layout::new(page, area.h, ui.c.is_large());
        let most = (layout.all - area.h).max(0);
        self.memory().scroll = self.memory().scroll.clamp(0, most);
        // A finger outside of the body is not for a part that is hidden there.
        let outside = matches!(ui.input(), Some(Input::Touch(_))) && ui.gesture(area).is_none();
        let scroll = self.memory().scroll;
        let mut y = area.y - scroll + top_gap(page);
        let arrow = matches!(ui.press(), Some(p) if matches!(p.key, Key::Up | Key::Down | Key::PageUp | Key::PageDown));

        ui.clipped(area, |ui| {
            for (i, part) in page.parts.enumerate() {
                let h = layout.height(&part);
                let r = Rect::new(0, y, CONTENT.w, h);
                y += h;
                if outside {
                    (0..targets(&part)).for_each(|_| _ = ui.focusable(r));
                    continue;
                }
                if targets(&part) > 0 {
                    ui.autofocus();
                }
                let one = self.part(ui, r, i as u16, &part, map);
                did = did.or(one);
            }
        });
        if most > 0 {
            if ui.drawing() {
                ui.c.tell_part(area, 0, scroll, layout.all);
                hand_ui::draw_scrollbar(&mut ui.c, area, scroll, area.h, layout.all);
            }
            if let Some((_, dy)) = ui.pulled(area, Some(area.h - ROW)) {
                self.memory().scroll = (scroll - dy).clamp(0, most);
            }
        }

        let bare = page.buttons.is_empty() && page.choice.is_empty();
        if !bare || page.parts.clone().all(|p| !matches!(p, Part::Canvas { .. })) {
            let mut bar = ui.bar();
            for (i, b) in page.buttons.enumerate() {
                let b = Button::new(b);
                if bar.left(if i == 0 { b.enter() } else { b }) {
                    did = Some(Did::Act(Act::Button(i as u8)));
                }
            }
            if !page.choice.is_empty() && bar.pop(page.shown) {
                let at = page.choice.clone().position(|v| v == page.shown).unwrap_or(0);
                did = Some(Did::Over(Over::Values(None, ListState::at(at))));
            }
        }

        if did.is_none() && page.head.flags & WANTS_KEYS != 0 {
            if let Some(name) = ui.press().and_then(|p| key_name(p.key)) {
                ui.take();
                did = Some(Did::Key(name));
            }
        } else if arrow && most > 0 && did.is_none() {
            self.scroll_to_focus(ui, page, &layout, area, first, most);
        }
        did
    }

    /// After a step with an arrow key: brings what will have the focus into
    /// sight, or moves the page if nothing lies that way.
    fn scroll_to_focus(
        &mut self,
        ui: &mut Ui<'_>,
        page: &Page<'_>,
        layout: &Layout,
        area: Rect,
        first: usize,
        most: i32,
    ) {
        let Some(key) = ui.press().map(|p| p.key) else { return };
        let old = self.memory().scroll;
        let focus = self.focus(first + page.parts.map(|p| targets(&p)).sum::<usize>());
        let down = matches!(key, Key::Down | Key::PageDown);
        // The next part in that direction that can have the focus.
        let (mut y, mut n) = (top_gap(page), first);
        let mut to = None;
        for p in page.parts {
            let h = layout.height(&p);
            if targets(&p) > 0 {
                let ahead = match focus {
                    Some(f) if down => n == f + 1,
                    Some(f) => n + 1 == f,
                    None => to.is_none(),
                };
                if ahead {
                    to = Some((y, h));
                }
                n += 1;
            }
            y += h;
        }
        let new = match to {
            Some((y, h)) => old.max(y + h - area.h).min(y),
            None if down => old + 2 * ROW,
            None => old - 2 * ROW,
        };
        self.memory().scroll = new.clamp(0, most);
        if to.is_none() && self.memory().scroll != old {
            ui.take();
        }
    }

    /// The number of the target with the focus, among the first `n`.
    fn focus(&self, n: usize) -> Option<usize> {
        let (mut st, status) = (self.ui, Status::default());
        let mut ui = Ui::event(&mut st, &status, Input::Key(Key::Menu.into()), 0);
        (0..n).find(|_| ui.focusable(Rect::default()))
    }

    fn part(&mut self, ui: &mut Ui<'_>, r: Rect, i: u16, p: &Part<'_>, map: &mut dyn MapPainter) -> Option<Did> {
        let label = |ui: &mut Ui<'_>, label: &str| ui.c.label(MARGIN, r.y + 12, 84, label, &SMALL_BOLD, Ink::Black);
        match *p {
            Part::Text { style, text } => {
                let (font, lead, _) = look(style, text, ui.c.is_large());
                ui.c.paragraph(MARGIN, r.y + 5, WIDE, lead, text, font, Ink::Black);
            }
            Part::Line => ui.c.hline(MARGIN, r.y + 4, WIDE),
            Part::Progress(n) => draw_progress(&mut ui.c, Rect::new(MARGIN, r.y + 6, WIDE, 12), n.into(), 1000),
            Part::Field { label: l, text } => {
                label(ui, l);
                return self.field(ui, Rect::new(96, r.y + 3, 136, 27), i, text, Mode::Text);
            }
            Part::Number { label: l, text, .. } => {
                label(ui, l);
                return self.field(ui, Rect::new(96, r.y + 3, 136, 27), i, text, Mode::Number);
            }
            Part::Switch { label, on } => {
                if ui.row(r, &Row::new(label).toggle(on)).clicked {
                    return Some(Did::Act(Act::Switch(i, !on)));
                }
            }
            Part::Slider { label, from, to, value } => {
                let value = self.slider.filter(|s| s.0 == i).map_or(value, |s| s.1);
                ui.c.label(MARGIN, r.y + 6, 140, label, &SMALL_BOLD, Ink::Black);
                ui.c.label_right(CONTENT.w - MARGIN, r.y + 6, 80, &text!("{value}") as &Str<12>, &UI, Ink::Black);
                let mut v = value.saturating_sub(from);
                if ui.slider(MARGIN, r.y + 22, WIDE, &mut v, to.saturating_sub(from)) {
                    return Some(Did::Act(Act::Slider(i, from.saturating_add(v))));
                }
            }
            Part::Pick { label: l, chosen, values } => {
                label(ui, l);
                let shown = chosen.and_then(|c| values.get(c.into())).unwrap_or("Choose");
                let hit = ui.target_in(Rect::new(92, r.y + 4, 140, 25), r);
                let font = ui.c.face_for(&UI, shown, 124);
                if hit.lit {
                    ui.c.round(Rect::new(92, r.y + 5, font.width(shown).min(124) + 20, 23), 4, Ink::Black);
                }
                popup_in(&mut ui.c, 97, r.y + 12, shown, font, if hit.lit { Ink::White } else { Ink::Black });
                ui.c.dots(MARGIN, r.bottom() - 1, WIDE, Ink::Black);
                if hit.clicked {
                    return Some(Did::Over(Over::Values(Some(i), ListState::at(chosen.unwrap_or(0).into()))));
                }
            }
            Part::List(list) => return self.list(ui, r, i, &list),
            Part::Map(m) => {
                let focused = ui.focusable(r);
                if ui.drawing() {
                    ui.clipped(r, |ui| map.paint(&mut ui.c, r, &m));
                    if focused && ui.focus_shown() {
                        ui.c.frame(r, 2, Ink::Black);
                    }
                }
            }
            Part::Canvas { taps, drags, strokes } => {
                if ui.drawing() {
                    ui.clipped(r, |ui| draw_strokes(&mut ui.c, Point::new(r.x, r.y), strokes));
                }
                let at = |p: Point| ((p.x - r.x) as i16, (p.y - r.y) as i16);
                match ui.gesture(r) {
                    Some(Gesture::Tap(p)) if taps => {
                        ui.take();
                        return Some(Did::Act(Act::Tap(i, at(p).0, at(p).1)));
                    }
                    Some(Gesture::Drag { at: p, .. }) if drags => {
                        ui.take();
                        return Some(Did::Act(Act::Drag(i, at(p).0, at(p).1)));
                    }
                    _ => {}
                }
            }
        }
        None
    }

    fn field(&mut self, ui: &mut Ui<'_>, r: Rect, i: u16, text: &str, mode: Mode) -> Option<Did> {
        let mine = self.active.filter(|a| a.part == i);
        let mut a =
            mine.unwrap_or_else(|| Active { part: i, edit: Edit::at_end(text), text: text.into(), told: Some(0) });
        let before = ui.input().is_some();
        let changed = if mode == Mode::Number {
            ui.number_field(r, &mut a.edit, &mut a.text, "")
        } else {
            ui.field(r, &mut a.edit, &mut a.text, "")
        };
        if changed {
            a.told = None;
        }
        // Another field that was only drawn must not take its place.
        if changed || mine.is_some() || (before && ui.input().is_none()) {
            self.active = Some(a);
        }
        changed.then_some(Did::Typed)
    }

    fn list(&mut self, ui: &mut Ui<'_>, r: Rect, i: u16, list: &List<'_>) -> Option<Did> {
        if list.rows.is_empty() {
            let mut y = r.y + (r.h / 2 - 24).max(8);
            let (font, lead, _) = look(Style::Plain, "", ui.c.is_large());
            for line in font.lines(list.empty, WIDE) {
                ui.c.text_centre(CONTENT.w / 2, y, line, font, Ink::Black);
                y += lead + 2;
            }
            return None;
        }
        let state = &mut self.memory[0].list;
        let tick = |i: u16, row: usize| Some(Did::Act(Act::Tick(i, row as u16)));
        if list.ticks {
            // The box itself ticks; the rest of the row opens it.
            let boxes = Rect::new(r.x, r.y, 34, r.h);
            if let Some(Gesture::Tap(p)) = ui.gesture(boxes)
                && let Some(row) = state.under(p.y - r.y).filter(|n| *n < list.rows.len())
            {
                ui.take();
                state.select(row);
                _ = ui.focusable(r);
                return tick(i, row);
            }
            if matches!(ui.press(), Some(p) if p.key == Key::Char(' ')) {
                ui.take();
                _ = ui.focusable(r);
                return tick(i, state.sel());
            }
        }
        // Letters go to the next row that begins with them.
        if let Some(Key::Char(c)) = ui.press().map(|p| p.key)
            && c.is_alphanumeric()
        {
            let begins = |row: &crate::page::Row<'_>| row.text.chars().next().is_some_and(|f| lower(f) == lower(c));
            let after = list.rows.enumerate().find(|(n, row)| *n > state.sel() && begins(row));
            if let Some((n, _)) = after.or_else(|| list.rows.enumerate().find(|(_, row)| begins(row))) {
                ui.take();
                state.select(n);
            }
        }
        let menu = |n: usize| {
            let text = list.rows.clone().nth(n).map_or("", |r| r.text);
            Some(Did::Over(Over::Row(i, n as u16, mark(text))))
        };
        // Rows are read one after the other, so remember where drawing is.
        let mut next = (0, list.rows);
        let event = ui.list(r, ROW, list.rows.len(), state, |c, r, n, on| {
            if n < next.0 {
                next = (0, list.rows);
            }
            let row = next.1.nth(n - next.0);
            next.0 = n + 1;
            let Some(row) = row else { return };
            let mut out = Row::new(row.text).second(row.sub).value(row.value);
            if let Some(on) = row.ticked {
                out = out.check(on);
            }
            if row.bold {
                out = out.bold();
            }
            if let Some(im) = row.icon.checked_sub(1).and_then(picture) {
                out = out.icon(im);
            }
            draw_row(c, r, &out, on);
        });
        // The hold is the program's own.
        ui.withdraw(Request::RowMenu);
        match event? {
            ListEvent::Hold(n) if !list.menu.is_empty() => menu(n),
            ListEvent::Open(n) | ListEvent::Hold(n) if list.opens => Some(Did::Act(Act::Open(i, n as u16))),
            // A list only for ticking: the whole row is the box.
            ListEvent::Open(n) if list.ticks => tick(i, n),
            // Without a finger there is no holding: Enter opens the menu.
            ListEvent::Open(n) if !list.menu.is_empty() => menu(n),
            _ => None,
        }
    }

    /// Opens the app's menu over the page, for whoever has no shell.
    pub fn open_menu(&mut self, s: &Session<'_>) {
        let mut m = Menu::new();
        self.menu(s, &mut m);
        if !m.is_empty() {
            self.over = Over::Menu;
            self.over_ui = UiState::new(self.ui.by_touch());
        }
    }

    /// One pass over what lies on the page: a question, a menu, a choice.
    fn over(&mut self, ui: &mut Ui<'_>, s: &mut Session<'_>, services: &mut dyn Services) {
        if let Some(q) = s.question().copied() {
            // An app may ask without end. The title above it still leads away.
            if matches!(ui.gesture(Rect::new(0, 0, hand_ui::SCREEN.w, CONTENT.y)), Some(Gesture::Hold(_))) {
                ui.take();
                ui.request(Request::Switcher);
            }
            self.ask(ui, s, services, &q.what);
            return;
        }
        let Some((page, _)) = s.page() else { return };
        let mut closed = false;
        let mut act = None;
        let mut picked = None;
        let mut menu = Menu::new();
        if matches!(self.over, Over::Menu) {
            self.menu(s, &mut menu);
        }
        match &mut self.over {
            // It has just closed, because the page changed.
            Over::None => {
                if ui.input().is_some() {
                    ui.take();
                }
            }
            Over::Menu => match ui.menu(&menu, 0) {
                Some(MenuEvent::Pick(id)) => picked = Some(id),
                Some(MenuEvent::Close) => closed = true,
                None => {}
            },
            Over::Row(part, row, _) => {
                let mut m = Menu::new();
                if let Some(Part::List(l)) = page.parts.clone().nth((*part).into()) {
                    row_menu(l.menu, &mut m);
                }
                m.place = MenuPlace::Corner;
                match ui.menu(&m, 0) {
                    Some(MenuEvent::Pick(id)) => act = Some(Act::RowMenu(*part, *row, id as u8)),
                    Some(MenuEvent::Close) => closed = true,
                    None => {}
                }
            }
            Over::Values(part, st) => {
                let (values, present) = match part.and_then(|p| page.parts.clone().nth(p.into())) {
                    Some(Part::Pick { values, chosen, .. }) => (values, chosen.map(usize::from)),
                    _ => (page.choice, page.choice.clone().position(|v| v == page.shown)),
                };
                match pick(ui, values, present, st) {
                    Some(Some(n)) => act = Some(part.map_or(Act::Choice(n), |p| Act::Pick(p, n))),
                    Some(None) => closed = true,
                    None => {}
                }
            }
        }
        if let Some(act) = act.or_else(|| self.meant(s, picked?, None)) {
            self.tell(s);
            s.event(act);
            closed = true;
        }
        if closed {
            self.over = Over::None;
        }
    }

    fn ask(&mut self, ui: &mut Ui<'_>, s: &mut Session<'_>, services: &mut dyn Services, what: &Asked) {
        let no = Button::new("Cancel");
        let used = match what {
            Asked::Confirm { text, verb } => {
                // The app asks, not HandOS.
                let d = Dialog { head: &self.name, body: text, by_app: true, ..Dialog::default() };
                ui.dialog(&d, &[no.enter(), Button::new(verb)], |_, _| {})
            }
            Asked::Permit { permission, what } => {
                let foreign = s.origin() != Some(Origin::Own);
                let body = question_text(*permission, what, s.uses(), foreign);
                let head: Str<32> = text!("{} asks", self.name);
                let icon = if *permission == Permission::Gps { &pictures::LOCATE } else { &pictures::LOCK };
                let d = Dialog { head: &head, body: &body, icon: Some(icon), ..Dialog::default() };
                ui.dialog(&d, &[Button::new("Not now").enter(), Button::new("Allow")], |_, _| {})
            }
            Asked::Input { label, .. } => {
                // So that nobody takes it for a question of HandOS.
                let own = s.origin() == Some(Origin::Own);
                let head: Str<88> = if own { label.as_str().into() } else { text!("{}: {label}", self.name) };
                let d = Dialog { head: &head, room: 38, y: Some(60), by_app: true, ..Dialog::default() };
                let (edit, text) = &mut self.answer;
                let mut entered = false;
                let used = ui.dialog(&d, &[no, Button::new("OK").enter()], |ui, r| {
                    ui.autofocus().field(Rect::new(r.x + 12, r.y + 4, r.w - 24, 28), edit, text, "");
                    entered = ui.key(Key::Enter);
                });
                if entered { Some(1) } else { used }
            }
        };
        let input = matches!(what, Asked::Input { .. });
        // In a field Backspace deletes.
        let escape = ui.key(Key::Leave) || !input && ui.key(Key::Backspace);
        match used {
            Some(1) if input => s.enter(Some(&self.answer.1)),
            Some(1) => s.agree(services, true),
            Some(_) if input => s.enter(None),
            Some(_) => s.agree(services, false),
            None if escape && input => s.enter(None),
            None if escape => s.agree(services, false),
            None => {}
        }
    }

    // -- for a window or a test: everything in one call ----------------------

    /// Handles a key or a touch. What is left over is for the system: Back,
    /// the menu, the quick panel.
    pub fn input(
        &mut self,
        input: Input,
        s: &mut Session<'_>,
        services: &mut dyn Services,
        status: &Status,
        tools: &mut TextTools,
        now: u64,
    ) -> Done {
        if self.is_covered(s) {
            let mut st = self.state_over(s);
            let mut ui = Ui::event(&mut st, status, input, now).with_tools(tools);
            self.over(&mut ui, s, services);
            let done = ui.finish();
            self.over_ui = st;
            return done;
        }
        let mut st = self.state_for(s);
        let mut ui = Ui::event(&mut st, status, input, now).with_tools(tools);
        self.page(&mut ui, s, &mut NoMap);
        let mut done = ui.finish();
        self.ui = st;
        // The menu and Back belong to the page if it has one.
        if done.request == Some(Request::Menu) || matches!(done.unused, Some(Input::Key(p)) if p.key == Key::Menu) {
            self.open_menu(s);
            done.request = None;
        }
        let back = matches!(done.unused, Some(Input::Key(p)) if matches!(p.key, Key::Backspace | Key::Leave));
        if (back || done.request == Some(Request::Back)) && self.back(s) {
            (done.request, done.unused) = (None, None);
        } else if back {
            done.request = Some(Request::Back);
        }
        done
    }

    /// What the keyboard should produce now.
    #[must_use]
    pub fn mode(&self, s: &Session<'_>) -> Mode {
        if self.is_covered(s) { self.over_ui.mode() } else { self.ui.mode() }
    }

    /// Draws the page and what lies on it. Gives when to draw again.
    pub fn draw(
        &mut self,
        surface: &mut dyn Surface,
        s: &mut Session<'_>,
        services: &mut dyn Services,
        status: &Status,
        map: &mut dyn MapPainter,
        now: u64,
    ) -> Option<u64> {
        if let Some(t) = s.take_toast() {
            self.toast = Some((t.as_str().into(), now + hand_ui::tokens::motion::TOAST));
        }
        let covered = self.is_covered(s);
        let mut st = self.state_for(s);
        st.covered = covered;
        let mut ui = Ui::draw(&mut st, status, surface, now);
        ui.c.fill(hand_ui::SCREEN, Ink::White);
        self.page_or_name(&mut ui, s, map);
        let mut wake = ui.finish().wake;
        self.ui = st;
        if covered {
            let mut st = self.state_over(s);
            let mut ui = Ui::draw(&mut st, status, surface, now);
            self.over(&mut ui, s, services);
            wake = [wake, ui.finish().wake].into_iter().flatten().min();
            self.over_ui = st;
        }
        if let Some((t, until)) = &self.toast {
            if now < *until {
                hand_ui::draw_toast(&mut Canvas::new(surface), t, None);
                wake = Some(wake.map_or(*until, |w| w.min(*until)));
            } else {
                self.toast = None;
            }
        }
        wake
    }
}

fn lower(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// "1." and "1.0" while a number is being typed.
fn same_number(a: &str, b: &str) -> bool {
    matches!((a.parse::<f64>(), b.parse::<f64>()), (Ok(a), Ok(b)) if a == b)
}

/// The question for a permission, in the owner's words.
#[must_use]
pub fn permission_text(p: Permission, what: &str) -> Str<160> {
    use Permission::*;
    let words = match p {
        CalendarRead => "read your calendar",
        CalendarChange => "change your calendar",
        ContactsRead => "read your contacts",
        ContactsChange => "change your contacts",
        TasksRead => "read your tasks",
        TasksChange => "change your tasks",
        NotesRead => "read your notes",
        NotesChange => "change your notes",
        Private => "also see private records",
        Gps => return "May it know where you are? It can read GPS while it is open.".into(),
        Http => return text!("May it send data to {what} and receive some?"),
        Mic => "record sound",
        Clip => "read what you copied",
        Wake => "run by itself at set times",
        Files => return "May it ask you for files and folders of the card? It gets only what you choose.".into(),
        Messages => return "May it write messages? Only you can send them.".into(),
    };
    text!("May it {words}?")
}

/// The whole question, with what the owner should know for the answer.
fn question_text(p: Permission, what: &str, uses: Permissions, foreign: bool) -> Str<240> {
    use Permission::*;
    let mut body: Str<240> = Str::from(&*permission_text(p, what));
    if p == Gps && !uses.has(Http) {
        body.push_str(" It does not ask for the network.");
    }
    if foreign {
        body.push_str(" This app is from someone else.");
        body.push_str(match p {
            CalendarRead | CalendarChange => " Private events stay hidden.",
            ContactsRead | ContactsChange => " Private contacts stay hidden.",
            TasksRead | TasksChange => " Private tasks stay hidden.",
            NotesRead | NotesChange => " Private notes stay hidden.",
            _ => "",
        });
    }
    body
}

/// A list of values in the lower right corner; the present one is ticked, as in
/// the menus of HandOS. `Some(None)` closes it.
fn pick(ui: &mut Ui<'_>, values: Texts<'_>, present: Option<usize>, st: &mut ListState) -> Option<Option<u16>> {
    let high = ui.c.row_height(ROW_COMPACT, CONTENT.h);
    let rows = (values.len() as i32).clamp(1, 9 * ROW_COMPACT / high);
    let widest = values.map(|v| ui.c.face(&UI).width(v)).max().unwrap_or(0);
    let (w, h) = ((widest + 40).clamp(120, 220), rows * high);
    let r = Rect::new(CONTENT.right() - w - 8, hand_ui::BAR_TOP - h - 6, w, h);
    ui.c.fade(CONTENT);
    ui.c.round(r.inset(-4), 6, Ink::White);
    ui.c.card(r.inset(-2), 4, 2, Ink::Black, Ink::White);
    let event = ui.autofocus().list(r, ROW_COMPACT, values.len(), st, |c, r, i, on| {
        let tick = (Some(i) == present).then_some(&pictures::TICK);
        draw_row(c, r, &Row::new(values.get(i).unwrap_or("")).mark(tick).last(), on);
    });
    ui.withdraw(Request::RowMenu);
    if let Some(ListEvent::Open(i) | ListEvent::Hold(i)) = event {
        return Some(Some(i as u16));
    }
    let away = matches!(ui.input(), Some(Input::Touch(Gesture::Tap(_))));
    let down = matches!(ui.gesture(CONTENT), Some(Gesture::Drop { swipe: Some(Dir::Down), .. }));
    if away || down || ui.key(Key::Backspace) || ui.key(Key::Menu) {
        ui.take();
        return Some(None);
    }
    None
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    /// What people measure gets the large signs, if they have them and it fits.
    #[test]
    fn figures() {
        for s in ["12", "-3.5", "12:45", "5 °C", "80 %", "1 000"] {
            assert!(is_figure(s), "{s}");
        }
        for s in ["日", "12345678901234567890123456"] {
            assert!(!is_figure(s), "{s}");
        }
    }

    /// Nothing of a question is cut off, in the text and on the screen.
    #[test]
    fn questions_fit() {
        let host = "w".repeat(64);
        for p in Permission::ALL {
            let what = if p == Permission::Http { &host[..] } else { "" };
            let own = question_text(p, what, Permissions::default(), false);
            let foreign = question_text(p, what, Permissions::default(), true);
            assert!(!own.contains("someone else"));
            assert!(foreign.starts_with(&*own) && foreign.contains(" This app is from someone else."), "{foreign}");
            assert!(foreign.ends_with('.') && foreign.contains(what), "{foreign}");
            let record = p.name().ends_with("-read") || p.name().ends_with("-change");
            assert_eq!(foreign.contains(" Private "), record, "{foreign}");
            // 240 high at least, less the head and the buttons.
            assert!(UI.lines(&foreign, 288 - 48).count() <= 10 && UI.lines(&foreign, 216 - 48).count() <= 10);
        }
    }
}
