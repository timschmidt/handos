//! `r15` to `r24`: Rune apps in the system. Their way into the launcher, the
//! page of an app, one from somebody else, the app that runs, and how it
//! comes to an end.

use super::Id;
use super::launcher;
use super::rune::run;
use crate::screen::{Cx, Gone, Message, Nav, Question, Reply, Screen};
use crate::services::{Access, AppView, Arriving, Icon, Moment, Permission, RunState, Standing};
use crate::workshop::{draw_icon, draw_line, draw_zigzag};
use core::cell::Cell;
use hand_rune_abi::host::Phase;
use hand_rune_abi::msg::Trouble;
use hand_ui::font::{HEAD, SMALL, SMALL_BOLD, TERM6, UI};
use hand_ui::tokens::code::NO_ANSWER;
use hand_ui::tokens::layout::ROW;
use hand_ui::{
    BAR_TOP, Button, CONTENT, Dialog, Edit, Gesture, Image, Ink, Key, MENU_MAX, Menu, Mode, Point, Rect, Request, Row,
    Str, Ui, draw_keycap, draw_progress, icons, text,
};

/// Everything that a program can ask for.
fn asks(cx: &Cx<'_>, id: u32) -> usize {
    (0..).take_while(|i| cx.sys.access(id, *i).is_some()).count()
}

/// The words of a permission: what it is, and its limits.
fn words(cx: &Cx<'_>, a: &Access) -> (&'static str, Str<64>) {
    let (what, limit) = cx.s.may.get(a.what as usize).copied().unwrap_or_default();
    if a.is_any_host() {
        return (what, cx.s.each_host_asks.into());
    }
    (what, if a.host.is_empty() { limit.into() } else { text!("{limit} {}", a.host) })
}

/// `r15-add`.
#[derive(Default)]
pub struct AddApp {
    id: u32,
    name: Str<24>,
    edit: Edit,
}

impl AddApp {
    /// What was typed is kept, also on the way to the icon editor.
    fn store(&self, cx: &mut Cx<'_>, category: Option<u8>) {
        let Some(p) = cx.sys.program_by(self.id) else { return };
        let name = if self.name.trim().is_empty() { &p.name } else { self.name.trim() };
        cx.sys.dress_program(self.id, name, p.icon, category.unwrap_or(p.category));
    }
}

impl Screen for AddApp {
    fn open(&mut self, cx: &mut Cx<'_>, id: u32) {
        self.id = id;
        let p = cx.sys.program_by(id).unwrap_or_default();
        self.name = p.name;
        self.edit = Edit::at_end(&self.name);
        // Nobody chose a name yet: the page has one.
        if !p.in_launcher
            && super::rune::is_given(&p.name)
            && let Some(title) = cx.sys.title_of(id).filter(|t| *t != p.name)
        {
            self.name = title;
            self.edit.select_all(&self.name);
        }
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let p = cx.sys.program_by(self.id).unwrap_or_default();
        ui.title_back(s.add_app);
        ui.c.round(Rect::new(92, CONTENT.y + 9, 56, 62), 5, Ink::Black);
        launcher::draw_tile(&mut ui.c, 104, CONTENT.y + 15, &p, Ink::White);
        ui.c.label_centre(120, CONTENT.y + 55, 232, &self.name, &SMALL, Ink::White);
        ui.c.hline(0, CONTENT.y + 82, CONTENT.w);
        let y = CONTENT.y + 92;
        let label = |ui: &mut Ui<'_>, y: i32, s: &str| ui.c.label(8, y + 9, 62, s, &SMALL_BOLD, Ink::Black);
        label(ui, y, s.name);
        ui.autofocus().field(Rect::new(70, y, 162, 26), &mut self.edit, &mut self.name, "");
        label(ui, y + 34, s.icon);
        let mut nav = Nav::Stay;
        if ui.button(Rect::new(70, y + 34, 78, 26), s.choose) {
            nav = Nav::Go(Id::PickIcon, self.id);
        }
        if ui.button(Rect::new(154, y + 34, 78, 26), Button::new(s.draw).icon(&icons::EDIT)) {
            nav = Nav::Go(Id::IconEdit, self.id);
        }
        label(ui, y + 68, s.category_word);
        let category = s.categories.get(usize::from(p.category)).copied().unwrap_or("");
        if ui.wide_popup(74, y + 77, 158, category) {
            // All is no category of an app.
            super::parts::choose(cx, 1, &s.categories[1..], Some(usize::from(p.category).wrapping_sub(1)));
        }
        ui.c.dots(8, y + 98, 224, Ink::Black);
        label(ui, y + 98, s.asks_for);
        let count = asks(cx, self.id);
        if count == 0 {
            ui.c.label(74, y + 106, 158, s.asks_nothing, &UI, Ink::Black);
            ui.c.prose((74, y + 122), 158, 12, s.asks_nothing_why, &SMALL, Ink::Black, y + 160);
        }
        for i in 0..count.min(4) {
            let Some(a) = cx.sys.access(self.id, i) else { break };
            ui.c.label(74, y + 106 + 16 * i as i32, 158, words(cx, &a).0, &UI, Ink::Black);
        }
        if nav != Nav::Stay {
            self.store(cx, None);
            return nav;
        }
        let mut bar = ui.bar();
        let add = bar.left(Button::new(s.add).enter());
        if add {
            self.store(cx, None);
            cx.sys.set_in_launcher(self.id, true);
            cx.toast(s.is_in_launcher);
        }
        if add || bar.left(s.cancel) { Nav::Back } else { Nav::Stay }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if let Message::Chosen(i) = m {
            self.store(cx, Some(i as u8));
        }
        Nav::Stay
    }
}

/// Every picture of an app that HandOS has.
static PICTURES: [&Image; 27] = [
    &icons::APP_CALENDAR,
    &icons::APP_CONTACTS,
    &icons::APP_TASKS,
    &icons::APP_NOTES,
    &icons::APP_MESSAGES,
    &icons::APP_PHONE,
    &icons::APP_MAPS,
    &icons::APP_TERMINAL,
    &icons::APP_FILES,
    &icons::APP_SETTINGS,
    &icons::APP_MUSIC,
    &icons::APP_RECORDER,
    &icons::APP_READER,
    &icons::APP_PICTURES,
    &icons::APP_CALCULATOR,
    &icons::APP_CLOCK,
    &icons::APP_VAULT,
    &icons::APP_MESH,
    &icons::APP_GAMES,
    &icons::APP_MAIL,
    &icons::APP_SATELLITE,
    &icons::APP_SCOPE,
    &icons::APP_SYNC,
    &icons::APP_FIND,
    &icons::APP_APPS,
    &icons::APP_RUNE,
    &icons::APP_RUNEAPP,
];

/// Icons to choose from: those of HandOS.
#[derive(Default)]
pub struct PickIcon {
    id: u32,
    top: usize,
}

impl Screen for PickIcon {
    fn open(&mut self, _: &mut Cx<'_>, id: u32) {
        self.id = id;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        const EDGE: i32 = 48;
        const SHOWN: usize = 25;
        ui.title_back(cx.s.choose_icon);
        let count = PICTURES.len();
        let mut picked = None;
        for k in 0..SHOWN.min(count - self.top) {
            let r = Rect::new(k as i32 % 5 * EDGE, CONTENT.y + 6 + k as i32 / 5 * EDGE, EDGE, EDGE);
            if k == 0 {
                ui.autofocus();
            }
            let hit = ui.target_in(r, r);
            if hit.lit {
                ui.c.round(r.inset(2), 5, Ink::Black);
            }
            let ink = if hit.lit { Ink::White } else { Ink::Black };
            ui.c.image(r.x + 8, r.y + 8, PICTURES[self.top + k], ink);
            if hit.clicked {
                picked = Some(PICTURES[self.top + k]);
            }
        }
        let mut bar = ui.bar();
        if count > SHOWN && bar.left(cx.s.more) {
            self.top = if self.top + SHOWN < count { self.top + SHOWN } else { 0 };
        }
        let Some(im) = picked else { return Nav::Stay };
        let mut icon = [0; 128];
        for (y, row) in icon.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *row = im.row(0, y as i32).to_be_bytes();
        }
        let p = cx.sys.program_by(self.id).unwrap_or_default();
        cx.sys.dress_program(self.id, &p.name, Some(icon), p.category);
        Nav::Back
    }
}

const EMPTY: Icon = [0; 128];

/// `r16-icon-editor`: 32 by 32, seven times as large.
pub struct IconEdit {
    id: u32,
    icon: Icon,
    /// Before the last stroke.
    before: Icon,
    at: (i32, i32),
    /// What the finger draws, and where it was last.
    pen: Option<(bool, (i32, i32))>,
}

impl Default for IconEdit {
    fn default() -> Self {
        Self { id: 0, icon: EMPTY, before: EMPTY, at: (11, 15), pen: None }
    }
}

/// The edge of a cell, and the first one.
const CELL: i32 = 7;
const GRID: (i32, i32) = (8, CONTENT.y + 3);

impl IconEdit {
    fn is_black(&self, (x, y): (i32, i32)) -> bool {
        self.icon.get((y * 4 + x / 8) as usize).is_some_and(|b| b & 0x80 >> (x % 8) != 0)
    }

    fn set(&mut self, (x, y): (i32, i32), black: bool) {
        if !(0..32).contains(&x) || !(0..32).contains(&y) {
            return;
        }
        let bit = 0x80 >> (x % 8);
        if let Some(b) = self.icon.get_mut((y * 4 + x / 8) as usize) {
            *b = if black { *b | bit } else { *b & !bit };
        }
    }

    /// Every cell between two, so that a quick finger leaves no gaps.
    fn stroke(&mut self, from: (i32, i32), to: (i32, i32), black: bool) {
        let n = (to.0 - from.0).abs().max((to.1 - from.1).abs()).max(1);
        for i in 0..=n {
            self.set((from.0 + (to.0 - from.0) * i / n, from.1 + (to.1 - from.1) * i / n), black);
        }
    }

    fn turn(&mut self) {
        self.before = self.icon;
        self.set(self.at, !self.is_black(self.at));
    }

    fn store(&self, cx: &mut Cx<'_>) {
        if let Some(p) = cx.sys.program_by(self.id).filter(|p| p.icon.unwrap_or(EMPTY) != self.icon) {
            cx.sys.dress_program(self.id, &p.name, Some(self.icon), p.category);
        }
    }

    fn draw_grid(&self, ui: &mut Ui<'_>) {
        let (x0, y0) = GRID;
        for y in 0..32 {
            for x in 0..32 {
                if self.is_black((x, y)) {
                    ui.c.fill(Rect::new(x0 + x * CELL, y0 + y * CELL, CELL, CELL), Ink::Black);
                }
            }
        }
        // A point at each corner, and dotted lines at every eighth cell, both
        // in the other colour.
        for j in 0..=32 {
            for i in 0..=32 {
                let (x, y) = (x0 + i * CELL, y0 + j * CELL);
                let (down, along) = (i % 8 == 0 && j < 32, j % 8 == 0 && i < 32);
                for q in (0..CELL).step_by(2).filter(|q| *q > 0 || !(down && along)) {
                    if down {
                        ui.c.invert(Rect::new(x, y + q, 1, 1));
                    }
                    if along {
                        ui.c.invert(Rect::new(x + q, y, 1, 1));
                    }
                }
                if i % 8 != 0 && j % 8 != 0 {
                    ui.c.invert(Rect::new(x, y, 1, 1));
                }
            }
        }
        let (x, y) = (x0 + self.at.0 * CELL, y0 + self.at.1 * CELL);
        ui.c.frame(Rect::new(x - 2, y - 2, CELL + 5, CELL + 5), 1, Ink::White);
        ui.c.frame(Rect::new(x - 1, y - 1, CELL + 3, CELL + 3), 2, Ink::Black);
    }
}

impl Screen for IconEdit {
    fn open(&mut self, cx: &mut Cx<'_>, id: u32) {
        self.id = id;
        self.icon = cx.sys.program_by(id).and_then(|p| p.icon).unwrap_or(EMPTY);
        self.before = self.icon;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.icon);
        let (dx, dy) = match ui.press().map(|p| p.key) {
            Some(Key::Up | Key::Char('e')) => (0, -1),
            Some(Key::Down | Key::Char('d')) => (0, 1),
            Some(Key::Left | Key::Char('s')) => (-1, 0),
            Some(Key::Right | Key::Char('f')) => (1, 0),
            Some(Key::Char(' ')) => {
                self.turn();
                ui.take();
                (0, 0)
            }
            _ => (0, 0),
        };
        if (dx, dy) != (0, 0) {
            self.at = ((self.at.0 + dx).clamp(0, 31), (self.at.1 + dy).clamp(0, 31));
            ui.take();
        }
        let area = Rect::new(GRID.0, GRID.1, 32 * CELL, 32 * CELL);
        let cell = |p: Point| (((p.x - GRID.0) / CELL).clamp(0, 31), ((p.y - GRID.1) / CELL).clamp(0, 31));
        match ui.gesture(area) {
            Some(Gesture::Down(p)) => {
                self.at = cell(p);
                self.turn();
                self.pen = Some((self.is_black(self.at), self.at));
            }
            Some(Gesture::Drag { at, .. }) => {
                if let Some((black, from)) = self.pen {
                    self.stroke(from, cell(at), black);
                    self.at = cell(at);
                    self.pen = Some((black, self.at));
                }
                ui.take();
            }
            Some(Gesture::Tap(_) | Gesture::Hold(_) | Gesture::Lift(_) | Gesture::Drop { .. }) => ui.take(),
            _ => {}
        }
        if ui.drawing() {
            self.draw_grid(ui);
        }
        let y = GRID.1 + 32 * CELL + 2;
        draw_icon(&mut ui.c, 8, y + 1, &self.icon, Ink::Black);
        ui.c.round(Rect::new(46, y, 34, 34), 4, Ink::Black);
        draw_icon(&mut ui.c, 47, y + 1, &self.icon, Ink::White);
        draw_keycap(&mut ui.c, 92, y + 3, "E S D F", Ink::Black);
        ui.c.label(140, y + 7, 92, s.moves, &SMALL, Ink::Black);
        draw_keycap(&mut ui.c, 92, y + 19, s.space_key, Ink::Black);
        let x = 140.max(92 + SMALL_BOLD.width(s.space_key) + 12);
        ui.c.label(x, y + 23, 232 - x, s.turns_pixel, &SMALL, Ink::Black);
        let place: Str<8> = text!("{}, {}", self.at.0 + 1, self.at.1 + 1);
        ui.c.label_right(232, y + 7, 224, &place, &SMALL, Ink::Black);
        ui.set_mode(Mode::Keys);
        let mut bar = ui.bar();
        let done = bar.left(s.done);
        if bar.left(s.undo) {
            core::mem::swap(&mut self.icon, &mut self.before);
        }
        if bar.right(s.start_from) {
            self.store(cx);
            return Nav::Go(Id::PickIcon, self.id);
        }
        if done { Nav::Back } else { Nav::Stay }
    }

    fn leave(&mut self, cx: &mut Cx<'_>) {
        self.store(cx);
    }
}

/// Not a number that a screen with this in its menu uses for itself.
const CLEAR: u16 = 900;

/// Adds "Clear data" to the menu, if there is some.
pub(super) fn offer_clearing(cx: &Cx<'_>, m: &mut Menu, id: u32) {
    if cx.sys.needs(id).saved > 0 {
        m.item(cx.s.clear_data, 'D', CLEAR);
    }
}

/// Asks before the data goes, and lets it go.
pub(super) fn clearing(cx: &mut Cx<'_>, m: Message, id: u32) {
    let s = cx.s;
    match m {
        Message::Command(CLEAR) => {
            let size = crate::strings::size(cx.sys.needs(id).saved.into());
            let [lost, then] = s.clear_data_why;
            let body = text!("{lost} {size}. {then}");
            cx.ask(Question { id, head: s.clear_data_head, body, icon: Some(&icons::ALERT), yes: s.clear_word });
        }
        Message::Confirmed(which) if which == id => {
            cx.sys.clear_data(id);
            cx.toast(s.data_cleared);
        }
        _ => {}
    }
}

/// The line of its page's menu that writes an app to the card.
const SAVE: u16 = CLEAR - 1;

/// Switches that fit on the page of an app.
const SWITCHES: usize = 2;

/// `r23-app-page`.
#[derive(Default)]
pub struct AppPage {
    id: u32,
}

impl Screen for AppPage {
    fn open(&mut self, _: &mut Cx<'_>, id: u32) {
        self.id = id;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, today) = (cx.s, cx.sys.now().moment().day);
        let Some(p) = cx.sys.program_by(self.id) else { return Nav::Back };
        ui.title_back(&p.name);
        launcher::draw_tile(&mut ui.c, 8, 30, &p, Ink::Black);
        ui.c.text_fit(50, 32, 182, &p.name, &HEAD, Ink::Black);
        let came = cx.sys.came(self.id);
        // Whose it is now comes first; below it, where it is from.
        let made = match &came {
            Some(c) if c.taken.is_some() => s.yours_now,
            Some(c) if c.changed => s.changed_here,
            Some(_) => s.not_changed,
            None if p.foreign => s.made_elsewhere,
            None => s.made_here,
        };
        let lines = s.count(p.lines as usize, s.lines);
        let when = cx.when(today, p.changed);
        let sep = if when.is_empty() { "" } else { " · " };
        let sub: Str<64> = text!("{made} · {lines}{sep}{when}");
        ui.c.label(50, if came.is_some() { 58 } else { 52 }, 182, &sub, &SMALL, Ink::Black);
        if let Some(c) = &came {
            ui.c.label(50, 47, 182, &origin(cx, &c.from, &c.way, c.at), &SMALL, Ink::Black);
        }
        ui.c.hline(0, 70, CONTENT.w);
        let mut nav = Nav::Stay;
        let mut y = ui.section(72, s.it_may) - 1;
        let count = asks(cx, self.id);
        if count == 0 {
            ui.c.label(8, y + 12, 224, s.asks_nothing, &UI, Ink::Black);
            y += ROW;
        } else if count > SWITCHES {
            let on = (0..count).filter(|i| cx.sys.access(self.id, *i).is_some_and(|a| a.allowed == Some(true))).count();
            let sub: Str<32> = text!("{on} {} {count}", s.of);
            if ui
                .autofocus()
                .row(Rect::new(0, y, CONTENT.w, ROW), &Row::new(s.permissions).second(&sub).chevron())
                .clicked
            {
                nav = Nav::Go(Id::AppAccess, self.id);
            }
            y += ROW;
        } else {
            for i in 0..count {
                access_row(ui, cx, self.id, i, Rect::new(0, y, CONTENT.w, ROW), today);
                y += ROW;
            }
        }
        let y = ui.section(y + 1, s.it_uses);
        let n = cx.sys.needs(self.id);
        ui.c.label(8, y + 5, 224, s.memory, &UI, Ink::Black);
        draw_progress(&mut ui.c, Rect::new(84, y + 6, 76, 8), n.memory as i32, n.limit.max(1) as i32);
        let tenth = |kb: u32| (kb * 10 + 512) / 1024;
        let half = if tenth(n.limit) % 10 == 0 { Str::<4>::new() } else { text!(".{}", tenth(n.limit) % 10) };
        let (used, limit) = (tenth(n.memory), tenth(n.limit) / 10);
        let of: Str<24> = text!("{}.{} {} {limit}{half} MB", used / 10, used % 10, s.of);
        ui.c.label_right(232, y + 6, 70, &of, &SMALL, Ink::Black);
        ui.c.label(8, y + 23, 224, s.saved_data, &UI, Ink::Black);
        let saved = if n.saved == 0 { s.nothing_word.into() } else { crate::strings::size(n.saved.into()) };
        ui.c.label_right(232, y + 24, 224, &saved, &SMALL, Ink::Black);
        ui.c.dots(8, y + 38, 224, Ink::Black);
        let row = Rect::new(0, y + 39, CONTENT.w, ROW);
        if ui.row(row, &Row::new(s.in_the_launcher).toggle(p.in_launcher)).clicked {
            cx.sys.set_in_launcher(self.id, !p.in_launcher);
        }
        let versions = (0..).take_while(|i| cx.sys.version_of(self.id, *i).is_some()).count();
        let last = cx.sys.version_of(self.id, 0).map_or(Str::new(), |v| cx.when(today, v.0));
        let sub: Str<48> = match versions {
            0 => "".into(),
            n if last.is_empty() => text!("{n}"),
            n => text!("{n}, {} {last}", s.the_last_from),
        };
        let row = Rect::new(0, row.bottom(), CONTENT.w, ROW);
        if ui.row(row, &Row::new(s.versions).second(&sub).chevron().last()).clicked {
            nav = Nav::Go(Id::Versions, self.id);
        }
        let mut bar = ui.bar();
        if bar.left(s.edit) {
            nav = Nav::Go(Id::Code, self.id);
        }
        if cx.planned() {
            _ = bar.left(s.send_to);
        }
        if bar.right(s.remove) {
            cx.sys.trash_program(self.id);
            cx.toast_undo(s.program_deleted, Gone::Program(self.id));
            nav = Nav::Home;
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        // What is of others goes on as they gave it: they have the file.
        if cx.sys.program_by(self.id).is_some_and(|p| !p.foreign) {
            m.item(cx.s.save_to_card, 'S', SAVE).group();
        }
        offer_clearing(cx, m, self.id);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if m == Message::Command(SAVE) {
            // Before it ran nobody knows what it can ask for.
            let runs = cx.sys.program_by(self.id).is_some_and(|p| p.standing == Standing::Runs);
            if !runs {
                cx.toast(cx.s.run_it_first);
            } else if !cx.sys.save_app_file(self.id) {
                cx.toast(cx.s.no_card);
            }
        }
        clearing(cx, m, self.id);
        Nav::Stay
    }

    fn place(&self, cx: &mut Cx<'_>) -> Str<32> {
        cx.sys.program_by(self.id).map_or(Str::new(), |p| p.name.as_str().into())
    }
}

/// One permission with its switch.
fn access_row(ui: &mut Ui<'_>, cx: &mut Cx<'_>, id: u32, i: usize, r: Rect, today: i32) {
    let Some(a) = cx.sys.access(id, i) else { return };
    let (what, limit) = words(cx, &a);
    if a.is_any_host() {
        ui.autofocus().row(r, &Row::new(what).second(&limit));
        return;
    }
    let on = a.allowed == Some(true);
    let used = a.used.map(|day| crate::services::Moment { day, minute: 0 }).filter(crate::services::Moment::is_known);
    let sub: Str<96> = match used {
        Some(day) if on => text!("{limit} · {} {}", cx.s.used, cx.when(today, day)),
        _ if a.allowed.is_none() => text!("{limit} · {}", cx.s.not_asked_yet),
        _ => limit.as_str().into(),
    };
    if ui.autofocus().row(r, &Row::new(what).second(&sub).toggle(on)).clicked {
        cx.sys.set_access(id, i, !on);
    }
}

/// Whether an owner would read both names as the same.
fn same_name(a: &str, b: &str) -> bool {
    fn letters(s: &str) -> impl Iterator<Item = char> + '_ {
        s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase)
    }
    letters(a).eq(letters(b))
}

/// All permissions of an app that has many.
#[derive(Default)]
pub struct AppAccess {
    id: u32,
}

impl Screen for AppAccess {
    fn open(&mut self, _: &mut Cx<'_>, id: u32) {
        self.id = id;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let today = cx.sys.now().moment().day;
        ui.title_back(cx.s.permissions);
        for i in 0..asks(cx, self.id).min(8) {
            access_row(ui, cx, self.id, i, Rect::new(0, CONTENT.y + ROW * i as i32, CONTENT.w, ROW), today);
        }
        ui.bar();
        Nav::Stay
    }
}

/// Where an app came from: "From Sam Bright, by mesh, Tue", or "From the card"
/// if nobody is known.
fn origin(cx: &Cx<'_>, from: &str, way: &str, at: Moment) -> Str<80> {
    let when = cx.when(cx.sys.now().moment().day, at);
    let (comma, sep) = (if from.is_empty() { "" } else { ", " }, if when.is_empty() { "" } else { ", " });
    text!("{} {from}{comma}{way}{sep}{when}", cx.s.from_word)
}

/// The page of a file that has become no app: not yet, or not at all.
fn no_parcel(ui: &mut Ui<'_>, cx: &Cx<'_>) -> Nav {
    let s = cx.s;
    let why = match cx.sys.arriving() {
        Arriving::Nothing => return Nav::Back,
        Arriving::Reading => {
            ui.title_back(s.new_app);
            ui.c.label(8, CONTENT.y + 12, 224, s.reading, &UI, Ink::Black);
            return Nav::Stay;
        }
        Arriving::Refused(why) => why,
    };
    ui.title_back(s.new_app);
    ui.c.image(8, 33, &icons::ALERT, Ink::Black);
    ui.c.text_fit(32, 32, 200, s.not_taken, &HEAD, Ink::Black);
    ui.c.prose((8, 60), 224, 16, why, &UI, Ink::Black, BAR_TOP - 3);
    if ui.bar().left(Button::new(s.back).enter()) { Nav::Back } else { Nav::Stay }
}

/// `r24-received`: an app from someone else, before it ever ran.
#[derive(Default)]
pub struct Received;

impl Screen for Received {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let Some((from, p)) = cx.sys.parcel().and_then(|f| Some((f, cx.sys.program_by(f.id)?))) else {
            return no_parcel(ui, cx);
        };
        ui.title_back(s.new_app);
        launcher::draw_tile(&mut ui.c, 8, 30, &p, Ink::Black);
        ui.c.text_fit(50, 32, 182, &p.name, &HEAD, Ink::Black);
        // One that is replaced has the same name for a good reason.
        let old = from.former.map(|f| f.id);
        let twin = (0..cx.sys.programs())
            .filter_map(|i| cx.sys.program(i))
            .any(|o| o.id != p.id && Some(o.id) != old && same_name(&o.name, &p.name));
        let y = if twin { 47 } else { 52 };
        let mut whence = origin(cx, &from.from, &from.way, from.at);
        if from.file {
            whence = text!("{whence} · {}", crate::strings::size(from.bytes.into()));
        }
        ui.c.label(50, y, 182, &whence, &SMALL, Ink::Black);
        if twin {
            ui.c.label(50, 58, 182, s.same_name, &SMALL_BOLD, Ink::Black);
        }
        ui.c.hline(0, 70, CONTENT.w);
        let mut y = ui.section(72, s.it_can_ask);
        let count = asks(cx, p.id);
        if count == 0 {
            ui.c.label(32, y + 5, 200, s.asks_nothing, &UI, Ink::Black);
            y += ROW;
        }
        // The page has room for three; more are told as a number.
        let shown = if count > 3 { 2 } else { count };
        let (mut told, mut hosts, mut host, mut writes) = (None, 0, Str::<48>::new(), false);
        for i in 0..count {
            let Some(a) = cx.sys.access(p.id, i) else { break };
            match a.what {
                Permission::Http => (hosts, host) = (hosts + 1, a.host),
                Permission::Messages => writes = true,
                w if told.is_none() => told = s.may_tell.get(w as usize).copied().filter(|t| !t.is_empty()),
                _ => {}
            }
            if i < shown {
                let (what, limit) = words(cx, &a);
                let im = match a.what {
                    Permission::Http => &icons::SEND,
                    Permission::Gps => &icons::LOCATE,
                    Permission::Mic => &icons::RECORD,
                    Permission::Files => &icons::FILE,
                    _ => &icons::PERSON,
                };
                ui.c.image(8, y + 7, im, Ink::Black);
                ui.c.label(32, y + 5, 200, what, &UI, Ink::Black);
                ui.c.label(32, y + 19, 200, &limit, &SMALL, Ink::Black);
                y += ROW;
            }
        }
        if count > shown {
            ui.c.label(32, y + 5, 200, &text!("{} {}", count - shown, s.more_things) as &Str<32>, &UI, Ink::Black);
            y += ROW;
        }
        ui.c.dots(8, y, 224, Ink::Black);
        // What it adds up to: something of the owner's, and a way out.
        let sum: Str<128> = match told {
            _ if hosts == 0 && writes => s.goes_by_you.into(),
            _ if hosts == 0 => s.stays_here.into(),
            // It names several, or none yet.
            Some(t) if hosts > 1 || host.is_empty() => text!("{} {} {t}.", s.together, s.any_host),
            _ if hosts > 1 || host.is_empty() => text!("{} {}.", s.talks_to, s.any_host),
            Some(t) => text!("{} {host} {t}.", s.together),
            None => text!("{} {host}.", s.talks_only_to),
        };
        ui.c.prose((8, y + 9), 224, 15, &sum, &UI, Ink::Black, y + 43);
        ui.c.hline(0, y + 44, CONTENT.w);
        let [a, b] = s.nobody_checked;
        let lines = s.count(p.lines as usize, s.lines);
        ui.c.prose((8, y + 53), 224, 13, &text!("{a} {lines} {b}") as &Str<256>, &SMALL, Ink::Black, BAR_TOP - 3);
        let mut bar = ui.bar();
        let read = bar.left(Button::new(s.read_it).enter());
        let keep = bar.left(if from.former.is_some() { s.update } else { s.keep });
        let delete = bar.right(if from.file { s.cancel } else { s.delete });
        match () {
            () if read => Nav::Go(Id::Code, p.id),
            () if keep && let Some(f) = from.former => {
                let old = cx.sys.program_by(f.id).unwrap_or_default().name;
                let why = if f.proven { s.update_known } else { s.update_unknown };
                let body = text!("“{old}” {} {why}", s.goes_for_it);
                cx.ask(Question { id: p.id, head: s.update_head, body, icon: Some(&icons::ALERT), yes: s.update });
                Nav::Stay
            }
            () if keep || delete => {
                if !cx.sys.keep_parcel(keep) {
                    return Nav::Back;
                }
                if delete && from.file {
                    // Nothing of it is left, as nobody has taken it.
                } else if delete {
                    cx.toast_undo(s.program_deleted, Gone::Program(p.id));
                } else {
                    cx.toast(s.kept_in_rune);
                }
                Nav::Back
            }
            () => Nav::Stay,
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        // Another one may have come while the question was open.
        let asked = cx.sys.parcel().map(|p| p.id);
        if matches!(m, Message::Confirmed(id) if asked == Some(id)) {
            let done = cx.sys.keep_parcel(true);
            cx.toast(if done { cx.s.updated } else { cx.s.no_room_for_it });
            return if done { Nav::Back } else { Nav::Stay };
        }
        Nav::Stay
    }
}

mod command {
    /// The app's own lines come before.
    pub const EDIT: u16 = 1000;
    pub const ABOUT: u16 = 1001;
}

/// Tells a text from others without keeping it (FNV-1a).
fn sum(text: &str) -> u32 {
    text.bytes().fold(0x811C_9DC5, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193))
}

/// A running app. The title bar, the menu's last lines, and all ways out are
/// the system's. Argument: the program.
#[derive(Default)]
pub struct RuneApp {
    id: u32,
    menu: Menu,
    /// The menu that the owner saw last, by its ids and sums of its texts. The
    /// app may change its own while that is open.
    offered: Cell<[(u16, u32); MENU_MAX]>,
    phase: Phase,
    /// Something else was in front: the app does not know yet that it is back.
    covered: bool,
}

impl RuneApp {
    /// Where the state of the app leads.
    fn follow(&mut self, cx: &mut Cx<'_>) -> Nav {
        let (id, state) = cx.sys.progress();
        if id != self.id {
            return Nav::Back;
        }
        // While this one still waits for its start, another one is slow.
        if self.phase == Phase::Slow && state != RunState::Starting {
            return Nav::Go(Id::Busy, self.id);
        }
        match state {
            RunState::Refused => Nav::Replace(Id::Code, self.id),
            RunState::Failed => Nav::Replace(Id::Stopped, self.id),
            RunState::Ended | RunState::Nothing => Nav::Back,
            RunState::Starting | RunState::Slow | RunState::Open => Nav::Stay,
        }
    }

    /// Calls `f` with the app, and takes over what it left behind.
    fn stage(&mut self, cx: &mut Cx<'_>, f: &mut dyn FnMut(&mut hand_rune_abi::host::Session<'static>, &mut AppView)) {
        let mut toast = None;
        cx.sys.stage(&mut |session, view, _, _| {
            f(session, view);
            toast = session.take_toast();
            self.phase = session.phase();
        });
        if let Some(t) = toast {
            self.show_toast(cx, &t);
        }
    }

    /// Words of the app over its page. Those of somebody else's come with its
    /// name, as a toast is also what HandOS speaks with.
    fn show_toast(&self, cx: &mut Cx<'_>, t: &str) {
        match cx.sys.program_by(self.id) {
            Some(p) if !p.foreign => cx.toast(t),
            p => cx.toast(&text!("{}: {t}", p.unwrap_or_default().name) as &Str<160>),
        }
    }
}

impl Screen for RuneApp {
    fn open(&mut self, cx: &mut Cx<'_>, id: u32) {
        self.id = id;
        let (runs, state) = cx.sys.progress();
        if runs != id || !matches!(state, RunState::Starting | RunState::Slow | RunState::Open) {
            // From the app switcher, or after it was closed for another one.
            run(cx, id, false);
        }
        self.covered = true;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (mut toast, mut leave) = (None, false);
        let is_back = !ui.drawing() && core::mem::take(&mut self.covered);
        if is_back {
            cx.sys.cover_program(false);
        }
        // Whatever it is called, this line says that it is not HandOS.
        ui.made_by(launcher::maker(cx, self.id));
        cx.sys.stage(&mut |session, view, services, map| {
            if is_back {
                session.cover(false);
            }
            view.pass(ui, session, services, map);
            let mut m = Menu::new();
            view.menu(session, &mut m);
            self.menu = m;
            // Back belongs to the page first.
            let back = matches!(ui.press(), Some(p) if matches!(p.key, Key::Backspace | Key::Leave) && !p.repeat);
            if ui.withdraw(Request::Back) || back {
                ui.take();
                leave = !view.back(session);
            }
            // What a drawing pass asks for is lost.
            if !ui.drawing() {
                toast = session.take_toast();
            }
            self.phase = session.phase();
        });
        if let Some(t) = toast {
            self.show_toast(cx, &t);
        }
        if leave {
            cx.sys.close_program();
            return Nav::Back;
        }
        if ui.drawing() {
            return Nav::Stay;
        }
        // The app may have answered by now.
        self.stage(cx, &mut |_, _| {});
        self.follow(cx)
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        *m = self.menu;
        if !m.is_empty() {
            m.group();
        }
        m.item(cx.s.edit_this_app, 'E', command::EDIT).item(cx.s.about_access, 'I', command::ABOUT);
        let mut offered = [(0, 0); MENU_MAX];
        offered.iter_mut().zip(self.menu.lines()).for_each(|(o, (id, text))| *o = (id, sum(text)));
        self.offered.set(offered);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(command::EDIT) => return Nav::Go(Id::Code, self.id),
            Message::Command(command::ABOUT) => return Nav::Go(Id::AppPage, self.id),
            Message::Command(i) => {
                let seen = self.offered.get().into_iter().find(|o| o.0 == i && o.1 != 0);
                // Its text; if the menu has none like it now, it is gone.
                let Some(seen) = seen else { return Nav::Stay };
                let menu = self.menu;
                if let Some((_, text)) = menu.lines().find(|l| sum(l.1) == seen.1) {
                    self.stage(cx, &mut |session, view| view.command(session, i, text));
                }
            }
            Message::Notice(_) => {
                let is_back = core::mem::take(&mut self.covered);
                if is_back {
                    cx.sys.cover_program(false);
                }
                self.stage(cx, &mut |session, _| {
                    if is_back {
                        session.cover(false);
                    }
                });
                return self.follow(cx);
            }
            _ => {}
        }
        Nav::Stay
    }

    /// An app from someone else does not stay behind other screens: while it
    /// runs, the vault is closed.
    fn leave(&mut self, cx: &mut Cx<'_>) {
        self.covered = true;
        self.stage(cx, &mut |session, _| session.cover(true));
        cx.sys.cover_program(true);
        // Also one that waits for another to end, and would start behind the
        // lock screen.
        if cx.sys.stranger_runs() || cx.sys.program_by(self.id).is_some_and(|p| p.foreign) {
            cx.sys.close_program();
        }
    }
}

/// Sheet: `r18-no-answer`.
#[derive(Default)]
pub struct Busy {
    id: u32,
    /// It lies over the editor or the list of programs, not over the app.
    not_open: bool,
}

/// With the number of a program: it was started from the editor or the list,
/// and has no page yet.
pub const NOT_OPEN: u32 = 1 << 31;

impl Screen for Busy {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        (self.id, self.not_open) = (arg & !NOT_OPEN, arg & NOT_OPEN != 0);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let mut line = 0;
        cx.sys.stage(&mut |session, _, _, _| line = session.slow_line());
        let name = cx.sys.program_by(self.id).unwrap_or_default().name;
        let [who, long] = s.is_busy;
        let who: Str<64> = if line > 0 { text!("{who} {line}") } else { s.it.into() };
        let body: Str<160> = text!("{who} {long} {NO_ANSWER} {} {}", s.seconds, s.saved_is_kept);
        let head: Str<48> = text!("{name} {}", s.no_answer);
        let d = Dialog { head: &head, body: &body, icon: Some(&icons::ALERT), y: Some(134), ..Dialog::default() };
        let all = [s.edit.into(), s.stop.into(), Button::new(s.wait).enter()];
        // From the editor, Stop leads back to it.
        let first = usize::from(self.not_open);
        let used = ui.dialog(&d, &all[first..], |_, _| {});
        match used.map(|i| i + first) {
            Some(2) => cx.sys.stage(&mut |session, _, _, _| session.go_on()),
            Some(i) => {
                cx.sys.close_program();
                return match i {
                    0 => Nav::Replace(Id::Code, self.id),
                    _ if self.not_open => Nav::Back,
                    _ => Nav::Home,
                };
            }
            None if ui.key(Key::Backspace) => cx.sys.stage(&mut |session, _, _, _| session.go_on()),
            None => return Nav::Stay,
        }
        Nav::Back
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        // It answers again, or has ended: the question goes away, and what lies
        // below hears of it.
        let mut slow = true;
        if matches!(m, Message::Notice(_)) {
            cx.sys.stage(&mut |session, _, _, _| slow = session.phase() == Phase::Slow);
        }
        if slow { Nav::Stay } else { Nav::Reply(Reply::Done) }
    }

    fn is_sheet(&self) -> bool {
        true
    }
}

/// `r19-stopped`.
#[derive(Default)]
pub struct Stopped {
    id: u32,
}

impl Screen for Stopped {
    fn open(&mut self, _: &mut Cx<'_>, id: u32) {
        self.id = id;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let p = cx.sys.program_by(self.id).unwrap_or_default();
        ui.title(&text!("{} {}", p.name, s.stopped) as &Str<48>);
        launcher::draw_tile(&mut ui.c, 10, 34, &p, Ink::Black);
        let report = cx.sys.report();
        let f = report.and_then(|r| r.failure).unwrap_or_default();
        // Before anything was compiled it cannot be the program's doing: there
        // is no Rune, or not the right one.
        let absent = f.trouble == Trouble::Defect && report.is_some_and(|r| r.compiled.is_none());
        let why = match f.trouble {
            _ if absent => s.why_stopped[6],
            Trouble::Memory => s.why_stopped[1],
            Trouble::Endless => s.why_stopped[2],
            Trouble::Deep => s.why_stopped[3],
            Trouble::Stopped => s.why_stopped[4],
            Trouble::Defect => s.why_stopped[5],
            _ => s.why_stopped[0],
        };
        let known = f.line > 0;
        let who: Str<24> = if known { text!("{} {}", s.line, f.line) } else { s.it.into() };
        ui.c.prose((52, 36), 180, 16, &text!("{who} {why} {}", s.saved_is_kept) as &Str<200>, &UI, Ink::Black, 95);
        ui.c.hline(0, 96, CONTENT.w);
        let mut y = 104;
        if known {
            let head: Str<48> = text!("{}, {} {}", p.name, s.line_small, f.line);
            ui.c.label(8, y, 224, &head, &SMALL_BOLD, Ink::Black);
            for (i, code) in f.code.iter().enumerate().filter(|c| f.line as usize + c.0 > 1) {
                let y = 122 + i as i32 * 15;
                ui.c.label_right(24, y + 2, 16, &text!("{}", f.line as usize + i - 1) as &Str<8>, &SMALL, Ink::Black);
                draw_line(&mut ui.c, 32, y, code, &TERM6, Ink::Black);
            }
            // As far as the line can be seen.
            let (from, length) = (f.column as i32, (f.length as i32).min(34 - f.column as i32));
            draw_zigzag(&mut ui.c, 32 + from * 6, 147, length.max(0) * 6, Ink::Black);
            ui.c.dots_down(27, 118, 48, Ink::Black);
            y = 178;
        }
        ui.c.label(8, y, 224, if absent { s.the_reason } else { s.rune_says }, &SMALL_BOLD, Ink::Black);
        let y = ui.c.prose((8, y + 16), 224, 14, &f.text, &TERM6, Ink::Black, BAR_TOP - 24);
        if !f.trace.is_empty() && y + 20 < BAR_TOP {
            ui.c.label(8, y + 8, 224, f.trace.lines().next().unwrap_or(""), &SMALL, Ink::Black);
        }
        // Without ever a page, a new program may not know its old data.
        let mut paged = false;
        cx.sys.stage(&mut |session, _, _, _| paged = session.page().is_some());
        if !paged && !absent && cx.sys.needs(self.id).saved > 0 {
            ui.c.label(8, BAR_TOP - 16, 224, s.maybe_its_data, &SMALL, Ink::Black);
        }
        let mut bar = ui.bar();
        let edit = bar.left(Button::new(s.edit).enter());
        let again = bar.left(s.reopen);
        if bar.right(s.home_word) {
            return Nav::Home;
        }
        if edit {
            cx.sys.edit_program(self.id);
            cx.sys.workshop(&mut |w| {
                if known {
                    w.ed.go_line(f.line as usize - 1, f.column as usize);
                }
            });
            return Nav::Replace(Id::Code, self.id);
        }
        if again {
            let script = cx.sys.report().and_then(|r| r.compiled).is_some_and(|c| c.script);
            if !cx.sys.run_program(self.id, false) {
                cx.toast(s.cannot_run);
                return Nav::Stay;
            }
            // Both can wait until it has started.
            return Nav::Replace(if script { Id::Output } else { Id::RuneApp }, self.id);
        }
        Nav::Stay
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        offer_clearing(cx, m, self.id);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        clearing(cx, m, self.id);
        Nav::Stay
    }
}
