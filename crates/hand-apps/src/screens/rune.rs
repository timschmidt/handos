//! `r01-projects` and `r02-new-project`: the programs, and what a new one
//! starts from. Also the saved versions, and how a start is followed up.

use super::Id;
use super::launcher::LookUp;
use super::parts::{restore_list, save_list};
use super::rune_app::NOT_OPEN;
use crate::screen::{Cx, Gone, Message, Nav, Notice, Reply, Resume, Screen};
use crate::services::{Moment, RunState, Standing};
use hand_samples::SAMPLES;
use hand_ui::font::{SMALL, SMALL_BOLD, UI_BOLD};
use hand_ui::tokens::layout::ROW;
use hand_ui::{
    BAR_TOP, Button, CONTENT, Canvas, Edit, Ink, Key, ListEvent, ListState, Menu, Rect, Row, Str, Ui, draw_radio,
    draw_row, icons, text,
};

/// Name, what it is good for, and the text.
struct Template {
    text: &'static str,
    /// The name of a project that got none.
    name: &'static str,
}

/// In the order of `Strings::templates`.
static TEMPLATES: [Template; 6] = [
    Template { text: include_str!("../../../../design/rune/habits.rn"), name: "Habits" },
    Template { text: include_str!("../../../../design/rune/tip.rn"), name: "Tip" },
    Template { text: include_str!("../../../../design/rune/dice.rn"), name: "Dice" },
    Template { text: include_str!("../../../../design/rune/tea.rn"), name: "Tea" },
    Template { text: include_str!("../../../../design/rune/places.rn"), name: "Places" },
    Template { text: include_str!("../../assets/rune/empty.rn"), name: "App" },
];

/// Nobody typed this name: it came with a template.
pub fn is_given(name: &str) -> bool {
    TEMPLATES.iter().any(|t| t.name == name)
}

/// Starts a program and says where that leads.
pub fn run(cx: &mut Cx<'_>, id: u32, edited: bool) -> Nav {
    if !cx.sys.run_program(id, edited) {
        cx.toast(cx.s.cannot_run);
        return Nav::Stay;
    }
    follow(cx, id).unwrap_or(Nav::Stay)
}

/// Where a start of `id` led to, or that it takes long; `None` while the
/// compiler works.
pub fn follow(cx: &mut Cx<'_>, id: u32) -> Option<Nav> {
    let (started, state) = cx.sys.progress();
    if started != id {
        return None;
    }
    let script = cx.sys.report().and_then(|r| r.compiled).is_some_and(|c| c.script);
    Some(match state {
        RunState::Nothing | RunState::Starting => return None,
        RunState::Slow => Nav::Go(Id::Busy, id | NOT_OPEN),
        _ if script => Nav::Go(Id::Output, id),
        RunState::Refused => Nav::Go(Id::Code, id),
        RunState::Open => Nav::Go(Id::RuneApp, id),
        RunState::Failed => Nav::Go(Id::Stopped, id),
        RunState::Ended => Nav::Stay,
    })
}

mod command {
    pub const RUN: u16 = 0;
    pub const DUPLICATE: u16 = 1;
    pub const RENAME: u16 = 2;
    pub const VERSIONS: u16 = 3;
    pub const ADD: u16 = 4;
    pub const CONSOLE: u16 = 5;
    pub const SEND: u16 = 6;
    pub const DELETE: u16 = 7;
    pub const NEW: u16 = 8;
    pub const REFERENCE: u16 = 9;
    pub const SAMPLES: u16 = 10;
}

#[derive(Default)]
pub struct Projects {
    list: ListState,
    look_up: LookUp,
    /// The program that was started from here, until something comes of it.
    started: u32,
}

impl Projects {
    fn at(&self, cx: &Cx<'_>) -> u32 {
        cx.sys.program(self.list.sel()).map_or(0, |p| p.id)
    }

    fn start(&mut self, cx: &mut Cx<'_>) -> Nav {
        let id = self.at(cx);
        self.started = id;
        run(cx, id, true)
    }
}

impl Screen for Projects {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, today) = (cx.s, cx.sys.now().moment().day);
        ui.title(s.rune);
        let count = cx.sys.programs();
        if count == 0 {
            ui.empty(&icons::APP_RUNE, s.no_programs, s.no_programs_why, None);
        }
        let mut nav = Nav::Stay;
        let event = ui.autofocus().list(CONTENT, ROW, count, &mut self.list, |c, r, i, on| {
            let Some(p) = cx.sys.program(i) else { return };
            let lines = s.count(p.lines as usize, s.lines);
            let sub: Str<48> = match p.standing {
                // First of all whose it is.
                Standing::New if p.foreign => text!("{} · {}", s.made_elsewhere, s.theirs[0]),
                Standing::Changed if p.foreign => text!("{} · {}", s.made_elsewhere, s.theirs[1]),
                Standing::Wrong(line) if p.foreign => text!("{} · {} {line}", s.made_elsewhere, s.theirs[2]),
                Standing::Runs if p.foreign => text!("{} · {lines}", s.made_elsewhere),
                Standing::Wrong(line) => text!("{} {line}", s.error_in_line),
                Standing::Changed => s.changed_since.into(),
                Standing::New => s.not_run_yet.into(),
                Standing::Runs if p.script => s.script_prints.into(),
                Standing::Runs if p.in_launcher => text!("{} · {lines}", s.in_the_launcher),
                Standing::Runs => text!("{} · {lines}", s.runs),
            };
            draw_row(c, r, &Row::new(&p.name).second(&sub).corner(&cx.when(today, p.changed)).bold(), on);
            if matches!(p.standing, Standing::Wrong(_)) {
                c.image(216, r.y + 15, &icons::ALERT, if on { Ink::White } else { Ink::Black });
            }
        });
        match event {
            Some(ListEvent::Open(_)) => nav = Nav::Go(Id::Code, self.at(cx)),
            Some(ListEvent::Hold(_)) | None => {}
        }
        if let Some(c) = ui.typed() {
            let name = |i| cx.sys.program(i).map_or(Str::new(), |p| p.name);
            if let Some(i) = self.look_up.letter(c, ui.now, count, name) {
                self.list.select(i);
            }
        }
        ui.set_mode(hand_ui::Mode::List);
        let new = ui.key(Key::Command('N'));
        let reference = ui.key(Key::Command('L'));
        let mut bar = ui.bar();
        let run = count > 0 && bar.left(Button::new(s.run).icon(&icons::PLAY));
        let new = bar.left(s.new) || new;
        if bar.right(s.reference) || reference {
            nav = Nav::Go(Id::Reference, 0);
        } else if new {
            nav = Nav::Go(Id::NewProject, 0);
        } else if run {
            nav = self.start(cx);
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        if self.at(cx) == 0 {
            // Otherwise a menu has no room for what has a button already.
            m.item(s.new, 'N', command::NEW).item(s.samples, 'S', command::SAMPLES).item(
                s.reference,
                'L',
                command::REFERENCE,
            );
            return;
        }
        m.item(s.run, 'R', command::RUN)
            .item(s.duplicate, 'D', command::DUPLICATE)
            .item(s.rename, 'E', command::RENAME)
            .group()
            .item(s.versions, 'H', command::VERSIONS)
            .item(s.add_to_launcher, 'P', command::ADD)
            .item(s.console, 'K', command::CONSOLE)
            .group();
        if cx.planned() {
            m.item(s.send, 'S', command::SEND);
        }
        m.item(s.delete, 'T', command::DELETE);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let id = self.at(cx);
        match m {
            Message::Command(command::RUN) => return self.start(cx),
            Message::Command(command::DUPLICATE) => match cx.sys.duplicate_program(id) {
                Some(_) => self.list.select(0),
                None => cx.toast(cx.s.store_full),
            },
            Message::Command(command::NEW) => return Nav::Go(Id::NewProject, 0),
            Message::Command(command::REFERENCE) => return Nav::Go(Id::Reference, 0),
            Message::Command(command::SAMPLES) => return Nav::Go(Id::Samples, 0),
            Message::Command(command::RENAME) => return Nav::Go(Id::RenameProject, id),
            Message::Command(command::VERSIONS) => return Nav::Go(Id::Versions, id),
            Message::Command(command::ADD) => return Nav::Go(Id::AddApp, id),
            Message::Command(command::CONSOLE) => return Nav::Go(Id::Console, id),
            Message::Command(command::DELETE) => {
                cx.sys.trash_program(id);
                cx.toast_undo(cx.s.program_deleted, Gone::Program(id));
            }
            Message::Notice(Notice::Changed) | Message::Reply(Reply::Done) if self.started != 0 => {
                if let Some(nav) = follow(cx, self.started) {
                    // After the question it goes on.
                    if !matches!(nav, Nav::Go(Id::Busy, _)) {
                        self.started = 0;
                    }
                    return nav;
                }
            }
            _ => {}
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

#[derive(Default)]
pub struct NewProject {
    name: Str<24>,
    edit: Edit,
    /// Somebody typed a name: it no longer follows the template.
    named: bool,
    on: usize,
}

impl NewProject {
    fn choose(&mut self, i: usize) {
        self.on = i.min(TEMPLATES.len() - 1);
        if !self.named {
            self.name = TEMPLATES[self.on].name.into();
            // The first letter replaces it.
            self.edit.select_all(&self.name);
        }
    }

    fn create(&self, cx: &mut Cx<'_>) -> Nav {
        let t = &TEMPLATES[self.on];
        let name = if self.name.trim().is_empty() { t.name } else { self.name.trim() };
        match cx.sys.create_program(name, t.text) {
            Some(id) => {
                // The page has the name of the app, not that of the template.
                // What means something else in a text of Rune stays out.
                let (old, new): (Str<48>, Str<48>) = (text!("ui::page(\"{}\"", t.name), text!("ui::page(\"{}\"", name));
                if name != t.name && !name.contains(['"', '\\']) && cx.sys.edit_program(id) {
                    cx.sys.workshop(&mut |w| {
                        // A template has room for it.
                        _ = w.ed.replace_all(&old, &new, hand_edit::Find { case: true, word: false });
                        w.ed.go_line(0, 0);
                        w.changed(false);
                    });
                }
                Nav::Replace(Id::Code, id)
            }
            None => {
                cx.toast(cx.s.store_full);
                Nav::Stay
            }
        }
    }
}

impl Screen for NewProject {
    fn open(&mut self, _: &mut Cx<'_>, _: u32) {
        self.choose(0);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.new_project);
        // The field keeps the focus; up and down choose what it is made from.
        let step = i32::from(ui.key(Key::Down)) - i32::from(ui.key(Key::Up));
        if step != 0 {
            self.choose((self.on as i32 + step).max(0) as usize);
        }
        ui.c.label(8, CONTENT.y + 14, 224, s.name, &SMALL_BOLD, Ink::Black);
        if ui.autofocus().field(Rect::new(50, CONTENT.y + 6, 182, 26), &mut self.edit, &mut self.name, "") {
            self.named = !self.name.is_empty();
        }
        for (i, ((name, what), t)) in s.templates.iter().zip(&TEMPLATES).enumerate() {
            let r = Rect::new(0, CONTENT.y + 38 + i as i32 * 37, CONTENT.w, 37);
            if ui.touched(r).clicked {
                self.choose(i);
            }
            draw_radio(&mut ui.c, 8, r.y + 12, i == self.on, Ink::Black);
            tiny(&mut ui.c, 30, r.y + 4, i);
            ui.c.label(62, r.y + 8, 170, name, &UI_BOLD, Ink::Black);
            ui.c.label(62, r.y + 23, 170, what, &SMALL, Ink::Black);
            let lines = s.count(t.text.lines().count(), s.lines);
            ui.c.label_right(232, r.y + 9, 224, &lines, &SMALL, Ink::Black);
            ui.c.dots(8, r.y, 224, Ink::Black);
        }
        let mut bar = ui.bar();
        let create = bar.left(Button::new(s.create).enter());
        let samples = bar.left(s.samples);
        // It can be read in the editor; without a change it costs nothing.
        let read = bar.right(s.read_it);
        match () {
            () if create || read => self.create(cx),
            () if samples => Nav::Replace(Id::Samples, 0),
            () => Nav::Stay,
        }
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        m.item(cx.s.samples, 'S', command::SAMPLES);
    }

    fn message(&mut self, _: &mut Cx<'_>, m: Message) -> Nav {
        if m == Message::Command(command::SAMPLES) { Nav::Replace(Id::Samples, 0) } else { Nav::Stay }
    }
}

/// `r02b-samples`: whole apps to begin with, or only to use.
#[derive(Default)]
pub struct Samples {
    list: ListState,
}

impl Screen for Samples {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        const TILE: i32 = 42;
        let s = cx.s;
        ui.title_back(s.samples);
        let area = Rect::new(0, CONTENT.y, CONTENT.w, TILE * SAMPLES.len() as i32);
        let mut event = ui.autofocus().list(area, TILE, SAMPLES.len(), &mut self.list, |c, r, i, on| {
            let Some(app) = SAMPLES.get(i) else { return };
            let (name, ink) = (app.says("name"), if on { Ink::White } else { Ink::Black });
            if on {
                c.fill(r, Ink::Black);
            }
            crate::workshop::draw_icon(c, 8, r.y + 5, app.icon, ink);
            c.label(50, r.y + 9, 130, name, &UI_BOLD, ink);
            let have = (0..cx.sys.programs()).filter_map(|i| cx.sys.program(i)).any(|p| !p.foreign && p.name == name);
            if have {
                c.label_right(232, r.y + 9, 48, s.sample_yours, &SMALL, ink);
            }
            c.label(50, r.y + 25, 182, s.sample_about.get(i).copied().unwrap_or(""), &SMALL, ink);
            if !on {
                c.dots(8, r.bottom() - 1, 224, Ink::Black);
            }
        });
        ui.c.prose((8, area.bottom() + 10), 224, 13, s.samples_note, &SMALL, Ink::Black, BAR_TOP);
        if ui.bar().left(s.sample_add) {
            event = Some(ListEvent::Open(self.list.sel()));
        }
        if let Some(ListEvent::Open(i)) = event {
            let id = cx.sys.take_sample(i);
            match id.and_then(|id| cx.sys.program_by(id)) {
                Some(p) => {
                    let [a, b] = s.sample_added;
                    cx.toast(&(text!("{a}{}{b}", p.name) as Str<48>));
                }
                None => cx.toast(s.sample_not_now),
            }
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

/// A page in miniature, so that a template is known by its shape.
fn tiny(c: &mut Canvas<'_>, x: i32, y: i32, kind: usize) {
    const INK: Ink = Ink::Black;
    let r = |dx, dy, w, h| Rect::new(x + dx, y + dy, w, h);
    c.frame(r(0, 0, 23, 29), 1, INK);
    c.fill(r(0, 0, 23, 3), INK);
    match kind {
        0 => {
            for i in 0..4 {
                c.frame(r(3, 6 + i * 5, 4, 4), 1, INK);
                c.fill(r(9, 8 + i * 5, 10 - i % 2 * 3, 1), INK);
            }
        }
        1 => {
            c.frame(r(3, 6, 17, 5), 1, INK);
            c.frame(r(3, 12, 17, 5), 1, INK);
            c.fill(r(6, 20, 11, 5), INK);
        }
        2 => {
            c.frame(r(5, 8, 13, 13), 1, INK);
            for (dx, dy) in [(7, 10), (13, 10), (10, 13), (7, 16), (13, 16)] {
                c.fill(r(dx, dy, 3, 3), INK);
            }
        }
        3 => {
            c.ring(r(4, 7, 15, 15), 1, INK);
            c.polyline([(x + 11, y + 10), (x + 11, y + 14), (x + 14, y + 16)], 1, INK);
            c.fill(r(3, 24, 9, 2), INK);
        }
        4 => {
            c.polyline([(x + 1, y + 20), (x + 8, y + 14), (x + 14, y + 19), (x + 21, y + 9)], 1, INK);
            c.line((x + 6, y + 4), (x + 9, y + 27), 1, INK);
            c.disc(r(11, 8, 6, 6), INK);
            c.fill(r(13, 13, 2, 4), INK);
        }
        _ => c.fill(r(3, 7, 12, 1), INK),
    }
}

/// Another name for a project.
#[derive(Default)]
pub struct RenameProject {
    id: u32,
    name: Str<24>,
    edit: Edit,
}

impl Screen for RenameProject {
    fn open(&mut self, cx: &mut Cx<'_>, id: u32) {
        self.id = id;
        self.name = cx.sys.program_by(id).unwrap_or_default().name;
        self.edit = Edit::at_end(&self.name);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.rename);
        ui.c.label(8, CONTENT.y + 14, 224, s.name, &SMALL_BOLD, Ink::Black);
        ui.autofocus().field(Rect::new(50, CONTENT.y + 6, 182, 26), &mut self.edit, &mut self.name, "");
        let mut bar = ui.bar();
        let done = bar.left(Button::new(s.done).enter());
        if done && !self.name.trim().is_empty() {
            let p = cx.sys.program_by(self.id).unwrap_or_default();
            cx.sys.dress_program(self.id, self.name.trim(), p.icon, p.category);
        }
        if done || bar.left(s.cancel) { Nav::Back } else { Nav::Stay }
    }
}

/// The saved versions of a project.
#[derive(Default)]
pub struct Versions {
    id: u32,
    list: ListState,
}

impl Versions {
    fn line(cx: &Cx<'_>, today: i32, (at, lines): (Moment, u32)) -> (Str<24>, Str<24>) {
        let when = match () {
            () if !at.is_known() => cx.s.no_date.into(),
            // That is a time already.
            () if at.day == today => cx.when(today, at).as_str().into(),
            () => text!("{} {}", cx.when(today, at), cx.clock(at.minute)),
        };
        (when, cx.s.count(lines as usize, cx.s.lines).as_str().into())
    }
}

impl Screen for Versions {
    fn open(&mut self, _: &mut Cx<'_>, id: u32) {
        self.id = id;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, today) = (cx.s, cx.sys.now().moment().day);
        ui.title_back(s.versions);
        let count = (0..).take_while(|i| cx.sys.version_of(self.id, *i).is_some()).count();
        if count == 0 {
            ui.empty(&icons::APP_RUNE, s.no_versions, s.no_versions_why, None);
        }
        let event = ui.autofocus().list(CONTENT, ROW, count, &mut self.list, |c, r, i, on| {
            let Some(v) = cx.sys.version_of(self.id, i) else { return };
            let (when, lines) = Self::line(cx, today, v);
            draw_row(c, r, &Row::new(&when).value(&lines), on);
        });
        let mut bar = ui.bar();
        let back = bar.left(s.bring_back) && count > 0;
        if back || matches!(event, Some(ListEvent::Open(_))) {
            cx.sys.restore_version(self.id, self.list.sel());
            cx.toast(s.version_is_back);
            return Nav::Replace(Id::Code, self.id);
        }
        Nav::Stay
    }
}
