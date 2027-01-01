//! `r03` to `r11`: the editor for Rune, the errors, what a program printed,
//! and the console.

use super::Id;
use super::launcher::{self, LookUp};
use super::rune::{follow, run};
use super::rune_app::{clearing, offer_clearing};
use crate::screen::{Cx, Message, Nav, Notice, Question, Reply, Resume, Screen};
use crate::services::{RunState, Standing};
use crate::workshop::{Flaw, Keyed, Look, Workshop, draw_line, draw_zigzag};
use hand_edit::{Find, symbol};
use hand_ui::font::{SMALL, SMALL_BOLD, TERM5, TERM6, TERM8, UI, UI_BOLD};
use hand_ui::tokens::code as size;
use hand_ui::tokens::layout::ROW_COMPACT;
use hand_ui::{
    BAR_TOP, Button, CONTENT, CodeKey, Edit, Gesture, Ink, Key, ListEvent, ListState, Maker, Menu, Mode, Rect, Row,
    Sign, Signs, Str, TEXT_ROOM, Told, Ui, draw_keycap, draw_row, icons, text,
};

/// Where the first letter of the text is.
const AT: (i32, i32) = (1, CONTENT.y + 3);
const NORMAL: Look = Look { font: &TERM6, lead: size::LINE, caret: true };
const LARGE: Look = Look { font: &TERM8, lead: 16, caret: true };

/// How the text looks upright.
fn upright(ui: &Ui<'_>) -> Look {
    if ui.c.is_large() { LARGE } else { NORMAL }
}

/// The rows of `look` in the room of `n` normal ones.
fn rows(look: Look, n: i32) -> usize {
    (n * size::LINE / look.lead) as usize
}

/// The letters in a row of `look`.
fn columns(look: Look) -> usize {
    (size::COLUMNS * 6 / look.font.advance('m')) as usize - usize::from(look.lead != size::LINE)
}

/// Held sideways: smaller letters, and numbers beside the lines.
const WIDE: Look = Look { font: &TERM5, lead: 10, caret: true };
/// Where its text begins, and its columns and rows.
const WIDE_AT: (i32, i32) = (20, 18);
const WIDE_SIZE: (usize, usize) = (60, 21);
const WIDE_LARGE: Look = Look { font: &TERM6, lead: 12, caret: true };
const WIDE_LARGE_AT: (i32, i32) = (25, 18);
const WIDE_LARGE_SIZE: (usize, usize) = (49, 18);
/// Rows that the panel with an error leaves.
const ROWS_ABOVE: i32 = 18;

mod command {
    pub const RUN: u16 = 0;
    pub const OUTPUT: u16 = 1;
    pub const NEXT_ERROR: u16 = 2;
    pub const FIND: u16 = 3;
    pub const GO_TO: u16 = 4;
    pub const LOOK_UP: u16 = 5;
    pub const TIDY: u16 = 6;
    pub const SIDEWAYS: u16 = 7;
    /// Only for an app from someone else.
    pub const ADOPT: u16 = 8;
    pub const ADD: u16 = 9;
}

/// Finding and replacing, above the command bar.
#[derive(Default)]
struct Finder {
    what: Str<48>,
    with: Str<48>,
    edits: [Edit; 2],
}

/// `r03-editor`, and r04 to r08 with it.
#[derive(Default)]
pub struct Code {
    id: u32,
    name: Str<24>,
    foreign: bool,
    signs: Option<Signs>,
    finder: Option<Finder>,
    /// The bar for finding came or went: the keys go elsewhere now.
    moved: bool,
    wide: bool,
    /// Rows of a drag that were not scrolled yet, in pixels.
    rest: i32,
    /// It was started from here, and nothing came of it yet.
    started: bool,
    /// The names that are offered, as drawn last: x, y, and how many.
    names_at: Option<(i32, i32, usize)>,
}

/// Runs `f` with the editor, if there is one.
fn with<R>(cx: &mut Cx<'_>, f: impl FnOnce(&mut Workshop<'static>) -> R) -> Option<R> {
    let (mut f, mut out) = (Some(f), None);
    cx.sys.workshop(&mut |w| {
        if let Some(f) = f.take() {
            out = Some(f(w));
        }
    });
    out
}

/// The errors of the last run go to the editor, and the caret to the first.
fn take_flaws(cx: &mut Cx<'_>) {
    let mut flaws = [Flaw::default(); crate::workshop::FLAWS];
    let mut n = 0;
    if let Some(r) = cx.sys.report() {
        for (slot, f) in flaws.iter_mut().zip(r.flaws()) {
            *slot = *f;
            n += 1;
        }
    }
    with(cx, |w| {
        w.set_flaws(flaws.into_iter().take(n));
        w.go_to_flaw(0);
    });
}

/// Copy, cut and the like; false for other keys.
fn text_command(ui: &mut Ui<'_>, w: &mut Workshop<'_>, full: &'static str, nothing: [&'static str; 3]) -> bool {
    let Some(Key::Command(c)) = ui.press().map(|p| p.key) else { return false };
    let range = w.ed.selection();
    match c {
        'C' | 'X' if range.is_empty() => ui.say(nothing[0]),
        'C' | 'X' => {
            let mut buf = [0; TEXT_ROOM];
            match w.ed.text().copy(range, &mut buf) {
                Some(s) => {
                    ui.copy(s);
                    if c == 'X' {
                        w.ed.delete();
                        w.changed(false);
                    }
                }
                None => ui.say(full),
            }
        }
        'V' => {
            if w.ed.insert(ui.clip()).is_err() {
                ui.say(full);
            }
            w.changed(false);
        }
        'A' => w.ed.select_all(),
        'Z' => {
            if !w.ed.undo() {
                ui.say(nothing[1]);
            }
            w.changed(false);
        }
        'Y' => {
            if !w.ed.redo() {
                ui.say(nothing[2]);
            }
            w.changed(false);
        }
        _ => return false,
    }
    ui.take();
    true
}

impl Code {
    fn start(&mut self, cx: &mut Cx<'_>) -> Nav {
        // To take an app and to start it are two decisions.
        if self.waits(cx) {
            cx.toast(cx.s.keep_it_first);
            return Nav::Stay;
        }
        self.started = true;
        match run(cx, self.id, true) {
            Nav::Stay => self.outcome(cx),
            nav => self.arrive(cx, nav),
        }
    }

    /// It has arrived, and the owner has not decided on it yet.
    fn waits(&self, cx: &Cx<'_>) -> bool {
        self.foreign && cx.sys.parcel().is_some_and(|p| p.id == self.id)
    }

    fn outcome(&mut self, cx: &mut Cx<'_>) -> Nav {
        if !self.started {
            return Nav::Stay;
        }
        match follow(cx, self.id) {
            Some(nav) => self.arrive(cx, nav),
            None => Nav::Stay,
        }
    }

    /// Errors are shown here, all else on its own screen.
    fn arrive(&mut self, cx: &mut Cx<'_>, nav: Nav) -> Nav {
        // The question lies over this screen, which goes on waiting.
        self.started = matches!(nav, Nav::Go(Id::Busy, _));
        if let Nav::Go(Id::Code, _) = nav {
            take_flaws(cx);
            return Nav::Stay;
        }
        nav
    }

    /// A key, or the sign that a key of the strip or the sheet stands for.
    fn key(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let s = cx.s;
        if self.waits(cx) {
            // What is kept has to be what came, so it can only be read. Then
            // Backspace leads back, as wherever there is nothing to type.
            let types = |k| matches!(k, Key::Char(_) | Key::Sign(_) | Key::Enter | Key::Command('X' | 'V' | 'Y' | 'Z'));
            match ui.press().map(|p| p.key) {
                Some(Key::Backspace) => return,
                Some(k) if types(k) => {
                    cx.toast(s.keep_it_first);
                    return ui.take();
                }
                _ => {}
            }
        }
        with(cx, |w| {
            if text_command(ui, w, s.text_full, [s.nothing_selected, s.nothing_to_undo, s.nothing_to_redo]) {
                return;
            }
            let Some(p) = ui.press() else { return };
            match w.key(p) {
                Keyed::No => return,
                Keyed::Yes => {}
                Keyed::Full => ui.say(s.text_full),
            }
            ui.take();
        });
    }

    /// Fingers on the text.
    fn point(&mut self, ui: &mut Ui<'_>, w: &mut Workshop<'_>, area: Rect, at: (i32, i32), look: Look) {
        let letter = look.font.advance('m');
        let place = |w: &Workshop<'_>, p: hand_ui::Point| {
            let col = (p.x - at.0 + letter / 2).max(0) / letter;
            w.view.at(&w.ed, col as usize, ((p.y - at.1).max(0) / look.lead) as usize)
        };
        match ui.gesture(area) {
            Some(Gesture::Tap(p)) => {
                w.close_names();
                w.ed.go_to(place(w, p), false);
            }
            Some(Gesture::Hold(p)) => {
                let word = w.ed.word_at(place(w, p));
                w.ed.select(word);
                w.close_names();
            }
            Some(Gesture::Lift(_)) => ui.text_menu(),
            Some(Gesture::Drag { at, held: true, .. }) => w.ed.go_to(place(w, at), true),
            Some(Gesture::Drag { .. }) => {
                if let Some((_, dy)) = ui.pulled(area, None) {
                    self.rest -= dy;
                    w.view.scroll(&w.ed, (self.rest / look.lead) as isize);
                    self.rest %= look.lead;
                }
            }
            Some(Gesture::Drop { .. }) => {
                self.rest = 0;
                if let Some((_, dy)) = ui.pulled(area, Some(area.h / look.lead - 1)) {
                    w.view.scroll(&w.ed, -dy as isize);
                }
                if !w.ed.selection().is_empty() {
                    ui.text_menu();
                }
            }
            _ => return,
        }
        ui.take();
    }

    /// The names that fit what is typed, below the line or above it.
    fn offer(&mut self, ui: &mut Ui<'_>, w: &mut Workshop<'_>, caret: (i32, i32), words: [&str; 2]) {
        let large = ui.c.is_large();
        let (font, wide) = (upright(ui).font, upright(ui).font.advance('m'));
        // Three names, and a word on the one that is marked.
        let [w_all, line_h, foot] = if large { [228, 20, 42] } else { [190, size::SUGGESTION, 36] };
        self.names_at = None;
        if !w.offers() {
            return;
        }
        let marked = w.marked();
        let count = w.names.choices().len();
        let first = marked.unwrap_or(0).saturating_sub(2).min(count.saturating_sub(3));
        let shown = (count - first).min(3) as i32;
        let h = shown * line_h + foot;
        let under = upright(ui).lead + 2;
        let top = if caret.1 + under + h < BAR_TOP { caret.1 + under } else { caret.1 - 4 - h };
        // The names stand below the word that they would replace.
        let word = w.names.word();
        let typed = w.ed.text().parts(word).map(|p| p.chars().count()).iter().sum::<usize>() as i32;
        let r = Rect::new((caret.0 - wide * typed - 23).clamp(2, 240 - w_all - 6), top, w_all, h);
        self.names_at = Some((r.x, r.y + 3, first));
        ui.c.fill(Rect::new(r.x + 2, r.y + 2, w_all, h), Ink::Black);
        ui.c.card(r, 4, 2, Ink::Black, Ink::White);
        let mut help = None;
        for k in 0..shown {
            let i = first + k as usize;
            let Some(c) = w.names.choices().get(i).copied() else { break };
            let line = Rect::new(r.x + 3, r.y + 3 + k * line_h, w_all - 6, line_h);
            let ink = if marked == Some(i) {
                ui.c.fill(line, Ink::Black);
                ui.c.tell(line, Told::Focus);
                help = c.entry();
                Ink::White
            } else {
                Ink::Black
            };
            let mut buf = [0; hand_edit::complete::NAME_MAX];
            let table = w.table();
            let name = c.name(&w.ed, table, &mut buf);
            let args = c.entry().and_then(|e| table.get(e)).map_or("", |e| e.args);
            let end = ui.c.text(r.x + 8, line.y + 3, name, font, ink);
            ui.c.quiet_text(r.x + 9, line.y + 3, name, font, ink);
            ui.c.text_fit(end + 1, line.y + 3, r.x + w_all - 6 - end, args, font, ink);
        }
        let y = r.y + shown * line_h + 4;
        ui.c.dots(r.x + 6, y, w_all - 12, Ink::Black);
        if let Some(i) = help {
            ui.c.label(r.x + 8, y + 4, w_all - 16, w.help(i), &SMALL, Ink::Black);
        }
        if marked.is_some() {
            draw_keycap(&mut ui.c, r.x + 8, y + foot - 22, "⏎", Ink::Black);
            ui.c.label(r.x + 28, y + foot - 18, 90, words[0], &SMALL, Ink::Black);
            ui.c.label_right(r.x + w_all - 8, y + foot - 18, 100, words[1], &SMALL, Ink::Black);
        }
    }

    /// A finger on the names: a tap takes one, elsewhere it closes them.
    fn point_at_names(&mut self, ui: &mut Ui<'_>, w: &mut Workshop<'_>) {
        let Some((x, y, first)) = self.names_at.filter(|_| w.offers()) else { return };
        let area = Rect::new(x, y, 190, 3 * size::SUGGESTION);
        if let Some(Gesture::Tap(p) | Gesture::Drop { at: p, .. }) = ui.gesture(area) {
            w.take_name(first + ((p.y - y) / size::SUGGESTION) as usize);
            ui.take();
        } else if ui.gesture(area).is_some() {
            ui.take();
        }
    }

    fn view_wide(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        ui.set_mode(Mode::Code);
        if ui.touched(Rect::new(0, 0, 320, 20)).clicked {
            ui.request(hand_ui::Request::Menu);
        }
        self.key(ui, cx);
        let (s, name, foreign) = (cx.s, self.name, self.foreign);
        let now = u16::try_from(cx.sys.now().minutes()).unwrap_or(0);
        let time = if cx.sys.knows_time() { cx.figures(now) } else { s.no_time.into() };
        let large = ui.c.is_large();
        let (look, at, size) =
            if large { (WIDE_LARGE, WIDE_LARGE_AT, WIDE_LARGE_SIZE) } else { (WIDE, WIDE_AT, WIDE_SIZE) };
        with(cx, |w| {
            w.resize(size.0, size.1);
            self.point(ui, w, Rect::new(0, 14, 320, 226), at, look);
            if ui.drawing() {
                w.draw(&mut ui.c, at, look);
                w.tell(&mut ui.c, Rect::new(0, 14, 320, 226));
                ui.c.fill(Rect::new(0, 0, 320, 14), Ink::Black);
                let end = ui.c.label(4, 3, 120, &name, &SMALL_BOLD, Ink::White);
                let (line, col) = w.place();
                let mut right: Str<64> = text!("{line}:{col}   {}   {time}", s.turns_back);
                if foreign {
                    ui.c.label(end, 3, 230 - end, &text!(" · {}", s.is_elsewhere) as &Str<40>, &SMALL, Ink::White);
                    right = text!("{line}:{col}   {time}");
                }
                ui.c.label_right(316, 3, 312 - end, &right, &SMALL, Ink::White);
                for row in 0..size.1 {
                    // The number stands beside the first row of its line.
                    let Some(b) = w.view.bytes(row) else { break };
                    let line = w.ed.text().line_of(b.start);
                    if w.ed.text().start(line) == b.start {
                        let n: Str<8> = text!("{}", line + 1);
                        let font = ui.c.face_for(&TERM5, &n, at.0 - 4);
                        let x = at.0 - 5 - font.width(&n);
                        ui.c.quiet_text(x, at.1 + row as i32 * look.lead, &n, font, Ink::Black);
                    }
                }
                ui.c.dots_down(at.0 - 3, 15, 225, Ink::Black);
            }
            if ui.drawing() && !w.work() {
                ui.wake_at(ui.now + 1);
            }
        });
    }

    fn find_bar(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let s = cx.s;
        let Some(f) = &mut self.finder else { return };
        let y = BAR_TOP - 64;
        ui.c.fill(Rect::new(0, y, CONTENT.w, 64), Ink::White);
        ui.c.fill(Rect::new(0, y, CONTENT.w, 2), Ink::Black);
        let [a, b] = &mut f.edits;
        ui.autofocus().field(Rect::new(8, y + 5, 224, 26), a, &mut f.what, s.find_what);
        ui.field(Rect::new(8, y + 34, 224, 26), b, &mut f.with, s.replace_with);
        // With shift it goes back, as in most editors.
        let back = matches!(ui.press().map(|p| (p.key, p.shift)), Some((Key::Enter, true)));
        if back {
            ui.take();
        }
        let mut bar = ui.bar();
        let next = bar.left(Button::new(s.next).enter());
        let replace = bar.left(s.replace);
        let all = bar.left(s.all);
        let close = bar.right(Button::only(&icons::CLOSE, s.close)) || ui.key(Key::Menu);
        if next || back || replace || all {
            let (what, new) = (f.what, f.with);
            let found = with(cx, |w| {
                let how = Find::default();
                let done = match () {
                    () if back => Ok(usize::from(w.ed.find_previous(&what, how))),
                    () if all => w.ed.replace_all(&what, &new, how),
                    () if replace => w.ed.replace_next(&what, &new, how).map(usize::from),
                    () => Ok(usize::from(w.ed.find_next(&what, how))),
                };
                w.changed(false);
                done
            });
            match found {
                Some(Ok(0)) => cx.toast(s.nothing_found),
                Some(Ok(n)) if all => cx.toast(&text!("{} {}", n, s.replaced) as &Str<32>),
                Some(Err(_)) => cx.toast(s.text_full),
                _ => {}
            }
        }
        if close {
            self.finder = None;
            ui.refocus();
        }
    }
}

impl Screen for Code {
    fn open(&mut self, cx: &mut Cx<'_>, id: u32) {
        self.id = id;
        let p = cx.sys.program_by(id).unwrap_or_default();
        (self.name, self.foreign) = (p.name, p.foreign);
        if !cx.sys.edit_program(id) {
            cx.toast(cx.s.no_desk);
        }
        // A version that was brought back has not the errors of the text that
        // ran last.
        let refused = cx.sys.progress() == (id, RunState::Refused) && matches!(p.standing, Standing::Wrong(_));
        if refused && with(cx, |w| w.flaws().is_empty()) == Some(true) {
            take_flaws(cx);
        }
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        if self.wide {
            self.view_wide(ui, cx);
            return Nav::Stay;
        }
        if core::mem::take(&mut self.moved) {
            ui.refocus();
        }
        // The sheet of signs lies above all else and takes the event first.
        let mut typed = None;
        if !ui.drawing()
            && let Some(st) = &mut self.signs
        {
            match ui.signs(st, symbol) {
                Some(Sign::Letter(c)) => typed = Some(c),
                Some(Sign::Close) => self.signs = None,
                Some(Sign::Strip) | None => {}
            }
            if typed.is_some() {
                self.signs = None;
            }
        }
        if self.signs.is_some() {
            ui.sign("{ }");
        } else {
            ui.set_mode(Mode::Code);
        }
        if self.started {
            ui.title_back(&text!("{} · {}", self.name, s.working) as &Str<40>);
        } else {
            ui.title_back(&self.name);
        }
        let mut nav = Nav::Stay;
        if self.finder.is_some() {
            self.find_bar(ui, cx);
        } else {
            match ui.code_strip(&icons::PLAY, s.run) {
                Some(CodeKey::Last) => nav = self.start(cx),
                Some(CodeKey::Pair(_) | CodeKey::Close(_)) if self.waits(cx) => cx.toast(s.keep_it_first),
                Some(CodeKey::Pair(k) | CodeKey::Close(k)) => {
                    self.signs = None;
                    if with(cx, |w| w.sign(k)) == Some(Keyed::Full) {
                        cx.toast(s.text_full);
                    }
                }
                None => {}
            }
            if ui.key(Key::Symbols) && !self.waits(cx) {
                self.signs = Some(Signs::default());
            }
            self.key(ui, cx);
        }
        let (finding, foreign) = (self.finder.is_some(), self.foreign);
        let covered = self.signs.is_some();
        let look = upright(ui);
        with(cx, |w| {
            if let Some(c) = typed {
                w.key(Key::Sign(c).into());
            }
            let flaw = w.flaw_here().map(|(i, f)| (i, *f)).filter(|_| !finding);
            let room = match () {
                () if finding => 16,
                () if flaw.is_some() => ROWS_ABOVE,
                () => size::ROWS,
            };
            w.resize(columns(look), rows(look, room));
            self.point_at_names(ui, w);
            let bottom = BAR_TOP - if flaw.is_some() { 36 } else { 20 };
            self.point(ui, w, Rect::new(0, CONTENT.y, CONTENT.w, bottom - CONTENT.y), AT, look);
            let more = ui.touched(Rect::new(192, bottom, 48, 36)).clicked && flaw.is_some();
            if more {
                w.next_flaw();
            }
            if ui.drawing() {
                let caret = w.draw(&mut ui.c, AT, look);
                w.tell(&mut ui.c, Rect::new(0, CONTENT.y, CONTENT.w, bottom - CONTENT.y));
                if let Some((i, f)) = &flaw {
                    draw_flaw(ui, bottom, f, *i, w.flaws().len(), [s.line, s.of, s.next_error]);
                } else if !finding {
                    ui.c.fill(Rect::new(0, bottom, CONTENT.w, 20), Ink::White);
                    ui.c.hline(0, bottom, CONTENT.w);
                    let (line, col) = w.place();
                    let mut left =
                        ui.c.label(4, bottom + 7, 228, &text!("{line}:{col}") as &Str<16>, &SMALL, Ink::Black);
                    if foreign {
                        let whose: Str<40> = text!(" · {}", s.is_elsewhere);
                        left = ui.c.label(left, bottom + 7, 232 - left, &whose, &SMALL, Ink::Black);
                    }
                    if !w.offers() {
                        w.draw_call(&mut ui.c, 235, bottom + 4, 235 - left - 8, &TERM6);
                    }
                }
                if !covered {
                    self.offer(ui, w, caret, [s.takes_it, s.read_more]);
                }
            }
            if ui.drawing() && !w.work() {
                ui.wake_at(ui.now + 1);
            }
        });
        if ui.drawing()
            && let Some(st) = &mut self.signs
        {
            ui.signs(st, symbol);
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        m.item(s.run, 'R', command::RUN).item(s.output, 'O', command::OUTPUT);
        // It ran, so there is no next error; and it is worth keeping.
        let p = cx.sys.program_by(self.id).unwrap_or_default();
        if p.standing == Standing::Runs && !p.script && !p.in_launcher && !p.foreign {
            m.item(s.add_to_launcher, 'P', command::ADD).group();
        } else {
            m.item(s.next_error, 'E', command::NEXT_ERROR).group();
        }
        m.item(s.find_replace, 'F', command::FIND).item(s.go_to_function, 'G', command::GO_TO);
        m.item(s.look_up_word, 'L', command::LOOK_UP).group();
        // One's own programs need no such line, and eight are the most.
        if self.waits(cx) {
            // It is not even kept yet.
        } else if self.foreign {
            m.item(s.make_it_mine, 'M', command::ADOPT);
        } else {
            m.item(s.tidy, 'T', command::TIDY);
        }
        m.item(s.sideways, 'W', command::SIDEWAYS);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let s = cx.s;
        match m {
            Message::Command(command::RUN) => return self.start(cx),
            Message::Command(command::OUTPUT) => return Nav::Go(Id::Output, self.id),
            Message::Command(command::ADD) => return Nav::Go(Id::AddApp, self.id),
            Message::Command(command::NEXT_ERROR) => {
                if with(cx, Workshop::next_flaw) == Some(false) {
                    cx.toast(s.no_errors);
                }
            }
            // Once more: back to the text, at the place that was found.
            Message::Command(command::FIND) if self.finder.is_some() => (self.finder, self.moved) = (None, true),
            Message::Command(command::FIND) => {
                let mut f = Finder::default();
                with(cx, |w| {
                    let mut buf = [0; 48];
                    f.what = w.ed.text().copy(w.ed.selection(), &mut buf).unwrap_or("").into();
                    w.close_names();
                });
                // The first letter replaces it.
                f.edits[0].select_all(&f.what);
                (self.finder, self.moved) = (Some(f), true);
            }
            Message::Command(command::GO_TO) => return Nav::Go(Id::GoTo, self.id),
            Message::Command(command::LOOK_UP) => {
                let found = with(cx, |w| if w.look_up() { w.found.best() } else { None }).flatten();
                match found {
                    Some(id) => return Nav::Go(Id::RefPage, u32::from(id.0)),
                    None => cx.toast(s.no_page_for_it),
                }
            }
            Message::Command(command::TIDY) => {
                if with(cx, |w| {
                    let done = w.ed.tidy();
                    w.changed(false);
                    done.is_err()
                }) == Some(true)
                {
                    cx.toast(s.text_full);
                }
            }
            Message::Command(command::SIDEWAYS) => self.wide = !self.wide,
            Message::Command(command::ADOPT) => {
                let (body, icon) = (s.mine_why.into(), Some(&icons::ALERT));
                cx.ask(Question { id: self.id, head: s.mine_head, body, icon, yes: s.mine_yes });
            }
            Message::Confirmed(id) if id == self.id && self.foreign => {
                cx.sys.adopt_program(self.id);
                self.foreign = false;
                cx.toast(s.is_mine_now);
            }
            Message::Notice(Notice::Changed) | Message::Reply(Reply::Done) => return self.outcome(cx),
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        Resume([u32::from(self.wide), 0, 0, 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.wide = r.0[0] != 0;
    }

    fn place(&self, _: &mut Cx<'_>) -> Str<32> {
        self.name.as_str().into()
    }

    fn is_sideways(&self) -> bool {
        self.wide
    }
}

/// Rune's words, without the marks that it puts around code.
fn plain(s: &str) -> Str<96> {
    let mut out = Str::new();
    for c in s.chars() {
        out.push(if c == '`' { '"' } else { c });
    }
    out
}

fn draw_flaw(ui: &mut Ui<'_>, y: i32, f: &Flaw, i: usize, all: usize, [line, of, next]: [&str; 3]) {
    ui.c.fill(Rect::new(0, y, CONTENT.w, 36), Ink::White);
    ui.c.fill(Rect::new(0, y, CONTENT.w, 2), Ink::Black);
    ui.c.image(6, y + 11, &icons::ALERT, Ink::Black);
    let head: Str<32> = text!("{line} {}, {} {of} {all}", f.line + 1, i + 1);
    ui.c.label(28, y + 8, 166, &head, &SMALL_BOLD, Ink::Black);
    ui.c.label(28, y + 21, 166, &plain(&f.text), &UI, Ink::Black);
    ui.button(Rect::new(200, y + 6, 37, 26), Button::only(&icons::DOWN, next));
}

/// Functions and other names of the program that is open.
#[derive(Default)]
pub struct GoTo {
    id: u32,
    list: ListState,
    look_up: LookUp,
    /// Digits that were typed: the number of a line.
    number: Str<5>,
}

impl Screen for GoTo {
    fn open(&mut self, cx: &mut Cx<'_>, id: u32) {
        self.id = id;
        cx.sys.edit_program(id);
        // It opens where the caret is.
        let here = with(cx, |w| {
            let line = w.ed.place().0 as u32;
            w.items().iter().rposition(|i| i.line <= line)
        });
        self.list = ListState::at(here.flatten().unwrap_or(0));
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let count = with(cx, |w| w.items().len()).unwrap_or(0);
        if count == 0 {
            ui.empty(&icons::APP_RUNE, s.no_functions, "", None);
        }
        let mut line = None;
        if let Some(Key::Char(c @ '0'..='9')) = ui.press().map(|p| p.key) {
            self.number.push(c);
            ui.take();
        } else if !self.number.is_empty() {
            if ui.key(Key::Backspace) {
                // The digits without the last one.
                let digits = self.number.clone();
                self.number = text!("{}", &digits[..digits.len() - 1]);
            } else if ui.key(Key::Enter) {
                line = self.number.parse::<usize>().ok().map(|n| n.saturating_sub(1));
            }
        }
        if self.number.is_empty() {
            ui.title_back(s.go_to);
        } else {
            ui.title_back(&text!("{} {}", s.line, self.number) as &Str<24>);
        }
        let (list, look_up) = (&mut self.list, &mut self.look_up);
        with(cx, |w| {
            let event = ui.autofocus().list(CONTENT, ROW_COMPACT, count, list, |c, r, i, on| {
                let Some((name, _, line)) = w.item(i) else { return };
                draw_row(c, r, &Row::new(&name).value(&text!("{}", line + 1) as &Str<8>).last(), on);
            });
            if let Some(ListEvent::Open(i)) = event {
                line = w.item(i).map(|i| i.2);
            }
            if let Some(c) = ui.typed()
                && let Some(i) = {
                    let names = core::cell::RefCell::new(&mut *w);
                    look_up.letter(c, ui.now, count, |i| names.borrow_mut().item(i).map_or(Str::new(), |i| i.0))
                }
            {
                list.select(i);
            }
            if let Some(line) = line {
                w.ed.go_line(line, 0);
                w.close_names();
            }
        });
        ui.set_mode(Mode::List);
        ui.bar();
        ui.c.label(8, BAR_TOP + 12, 224, s.go_to_number, &SMALL, Ink::Black);
        if line.is_some() { Nav::Back } else { Nav::Stay }
    }
}

const ERRORS: usize = 0;
const OUTPUT: usize = 1;
const CONSOLE: usize = 2;

/// Three tabs: errors, output, console.
#[derive(Default)]
pub struct Output {
    id: u32,
    tab: usize,
    name: Str<24>,
    list: ListState,
    line: Str<96>,
    edit: Edit,
    /// How far back the arrow up went in the console.
    back: usize,
    started: bool,
}

/// The same, opened on the console.
#[derive(Default)]
pub struct Console(Output);

impl Output {
    fn start(&mut self, cx: &mut Cx<'_>) -> Nav {
        self.started = true;
        let nav = run(cx, self.id, true);
        self.arrive(nav)
    }

    fn arrive(&mut self, nav: Nav) -> Nav {
        match nav {
            Nav::Go(Id::Output, _) => (self.started, self.tab) = (false, OUTPUT),
            Nav::Go(Id::Code, _) => (self.started, self.tab) = (false, ERRORS),
            Nav::Stay | Nav::Go(Id::Busy, _) => return nav,
            nav => {
                self.started = false;
                return nav;
            }
        }
        self.list = ListState::default();
        Nav::Stay
    }

    /// A script has no page on which its toasts would show. They come here,
    /// and stay with the output: one of them may say why it went no further.
    fn hear(&self, cx: &mut Cx<'_>) {
        if cx.sys.progress().0 != self.id {
            return;
        }
        let mut toast = None;
        cx.sys.stage(&mut |session, _, services, _| {
            toast = session.take_toast();
            if let Some(t) = &toast {
                services.printed(0, t);
            }
        });
        if let Some(t) = toast {
            cx.toast(&t);
        }
    }

    fn count(cx: &Cx<'_>, id: u32) -> usize {
        if cx.sys.progress().0 == id { cx.sys.report().map_or(0, |r| r.flaws().len()) } else { 0 }
    }

    fn errors(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        const HIGH: i32 = 44;
        let s = cx.s;
        let count = Self::count(cx, self.id);
        let area = Rect::new(0, CONTENT.y + 26, CONTENT.w, CONTENT.h - 26);
        if count == 0 {
            ui.empty(&icons::APP_RUNE, s.no_errors, s.no_errors_why, None);
        }
        let mut flaws = [Flaw::default(); crate::workshop::FLAWS];
        if let Some(r) = cx.sys.report() {
            flaws.iter_mut().zip(r.flaws()).for_each(|(a, b)| *a = *b);
        }
        let list = &mut self.list;
        let event = with(cx, |w| {
            ui.autofocus().list(area, HIGH, count, list, |c, r, i, on| {
                let Some(f) = flaws.get(i) else { return };
                let ink = if on { Ink::White } else { Ink::Black };
                if on {
                    c.fill(r, Ink::Black);
                }
                let y = r.y;
                c.label(8, y + 8, 224, &plain(&f.text), &UI_BOLD, ink);
                c.label_right(20, y + 27, 18, &text!("{}", f.line + 1) as &Str<8>, &SMALL, ink);
                let (line, mut buf) = (f.line as usize, [0; 160]);
                let t = w.ed.text();
                let end = t.floor(t.end(line).min(t.start(line) + 160));
                let code = t.copy(t.start(line)..end, &mut buf).unwrap_or("");
                let pad = code.len() - code.trim_start().len();
                // 35 letters fit, from the first that is not a space.
                let shown = code.get(pad..).unwrap_or("");
                let cut = shown.char_indices().nth(35).map_or(shown.len(), |c| c.0);
                let font = c.face_for(&TERM6, &shown[..cut], 210);
                let (wide, up) = (font.advance('m'), (font.cap - TERM6.cap) / 2);
                draw_line(c, 26, y + 25 - up, &shown[..cut], font, ink);
                let at = f.column as i32 - pad as i32;
                if (0..35).contains(&at) {
                    draw_zigzag(c, 26 + at * wide, y + 35 + up, (f.length as i32).min(35 - at) * wide, ink);
                }
                c.dots(8, r.bottom() - 1, 224, Ink::Black);
            })
        });
        if count > 0 {
            let y = area.y + HIGH * (count as i32).min(area.h / HIGH);
            if y + 60 < BAR_TOP {
                ui.c.prose((8, y + 14), 224, 13, s.nothing_ran, &SMALL, Ink::Black, BAR_TOP - 3);
            }
        }
        let mut bar = ui.bar();
        let go = count > 0 && bar.left(Button::new(s.go_to_line).enter());
        let again = bar.left(Button::new(s.run).icon(&icons::PLAY));
        let copy = count > 0 && bar.right(s.copy);
        if copy && let Some(f) = flaws.get(self.list.sel()) {
            cx.copy(&text!("{} {}: {}", s.line, f.line + 1, f.text) as &Str<128>);
        }
        if go || matches!(event, Some(Some(ListEvent::Open(_)))) {
            let i = self.list.sel();
            if with(cx, |w| w.go_to_flaw(i)) == Some(false) {
                with(cx, |w| w.ed.go_line(flaws[i].line as usize, flaws[i].column as usize));
            }
            return Nav::Back;
        }
        if again { self.start(cx) } else { Nav::Stay }
    }

    fn printed(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>, area: Rect) -> Nav {
        let s = cx.s;
        let count = if cx.sys.progress().0 == self.id { cx.sys.report().map_or(0, |r| r.lines()) } else { 0 };
        let line = |cx: &Cx<'_>, i: usize| cx.sys.report().and_then(|r| r.line(i)).copied().unwrap_or_default();
        let high = if ui.c.is_large() { 18 } else { 16 };
        let event = ui.autofocus().list(area, high, count, &mut self.list, |c, r, i, on| {
            let p = line(cx, i);
            let ink = if on { Ink::White } else { Ink::Black };
            if on {
                c.fill(r, Ink::Black);
            }
            if p.line > 0 {
                c.label_right(22, r.y + 4, 20, &text!("{}", p.line) as &Str<8>, &SMALL, ink);
            }
            c.label(30, r.y + (r.h - 12) / 2, 206, &p.text, &TERM6, ink);
        });
        if count == 0 {
            ui.c.label(8, area.y + 8, 224, s.nothing_printed, &SMALL, Ink::Black);
        }
        let at = line(cx, self.list.sel());
        let mut bar = ui.bar();
        let again = bar.left(Button::new(s.run).icon(&icons::PLAY));
        if bar.left(s.copy) {
            cx.copy(&at.text);
        }
        if bar.right(s.clear) {
            cx.sys.clear_output();
        }
        if matches!(event, Some(ListEvent::Open(_))) && at.line > 0 {
            with(cx, |w| w.ed.go_line(at.line as usize - 1, 0));
            return Nav::Go(Id::Code, self.id);
        }
        if again { self.start(cx) } else { Nav::Stay }
    }

    /// The program above what it printed, with the line of the marked output.
    fn beside(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> i32 {
        const ROWS: i32 = 12;
        let (look, n) = (upright(ui), rows(upright(ui), ROWS));
        let i = self.list.sel();
        let line = cx.sys.report().and_then(|r| r.line(i)).map_or(0, |p| p.line);
        with(cx, |w| {
            w.resize(columns(look), n);
            if line > 0 && w.ed.place().0 + 1 != line as usize {
                w.ed.go_line(line as usize - 1, 0);
            }
            if ui.drawing() {
                w.draw(&mut ui.c, AT, Look { caret: false, ..look });
                for row in (0..n).filter(|_| line > 0) {
                    let Some(b) = w.view.bytes(row) else { break };
                    if w.ed.text().line_of(b.start) + 1 == line as usize {
                        ui.c.invert(Rect::new(0, AT.1 + row as i32 * look.lead, CONTENT.w, look.lead));
                    }
                }
            }
        });
        AT.1 + ROWS * size::LINE + 3
    }

    fn console(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
        let s = cx.s;
        ui.set_mode(Mode::Code);
        let mut enter = false;
        match ui.code_strip(&icons::PLAY, s.run) {
            Some(CodeKey::Last) => enter = true,
            Some(CodeKey::Pair(k)) => {
                self.edit.insert(&mut self.line, k);
                if k.len() == 2 {
                    self.edit.set(self.edit.caret() - 1, false);
                }
            }
            Some(CodeKey::Close(k)) => _ = self.edit.insert(&mut self.line, k),
            None => {}
        }
        if let Some(p) = ui.press() {
            use hand_ui::edit::Move as To;
            let mut used = true;
            let line = self.line;
            match p.key {
                Key::Enter => enter = true,
                Key::Char('$') => _ = self.edit.insert(&mut self.line, "="),
                Key::Char(c) => _ = self.edit.insert(&mut self.line, c.encode_utf8(&mut [0; 4])),
                Key::Sign(c) => _ = symbol(c).filter(|s| *s != "\n").map(|s| self.edit.insert(&mut self.line, s)),
                Key::Backspace if !self.line.is_empty() => _ = self.edit.backspace(&mut self.line),
                Key::Delete => _ = self.edit.delete(&mut self.line),
                Key::Left => self.edit.go(&line, To::Left, p.shift),
                Key::Right => self.edit.go(&line, To::Right, p.shift),
                Key::LineStart => self.edit.set(0, p.shift),
                Key::LineEnd => self.edit.set(line.len(), p.shift),
                Key::Up | Key::Down => {
                    let talks = cx.sys.report().map_or(&[][..], |r| r.talks());
                    self.back =
                        if p.key == Key::Up { (self.back + 1).min(talks.len()) } else { self.back.saturating_sub(1) };
                    let old = talks.len().checked_sub(self.back).and_then(|i| talks.get(i));
                    self.line = old.map_or(Str::new(), |t| t.line);
                    self.edit = Edit::at_end(&self.line);
                }
                _ => used = false,
            }
            if used {
                ui.take();
            }
        }
        if enter && !self.line.trim().is_empty() {
            if cx.sys.work_out(self.id, self.line.trim()) {
                self.line.clear();
                (self.edit, self.back) = (Edit::default(), 0);
            } else {
                cx.toast(s.cannot_run);
            }
        }
        if !ui.drawing() {
            return;
        }
        // The last lines that fit.
        let top = CONTENT.y + 33;
        let Look { font, lead, .. } = upright(ui);
        let wide = font.advance('m');
        // Letters in a line that was typed, in an error and in what is typed.
        let [most, most_wrong, typed] = if ui.c.is_large() { [27, 25, 27] } else { [37, 33, 36] };
        let talks = cx.sys.report().map_or(&[][..], |r| r.talks());
        let high = |t: &crate::bench::Talk| {
            let answer = if t.wrong { pieces(&t.answer, most_wrong).count() } else { 1 };
            (pieces(&t.line, most).count() + answer) as i32 * lead + 5
        };
        let mut from = talks.len();
        let mut all = 0;
        while from > 0 && all + high(&talks[from - 1]) <= BAR_TOP - 24 - top {
            from -= 1;
            all += high(&talks[from]);
        }
        let mut y = top;
        for t in &talks[from..] {
            ui.c.text(4, y, ">", font, Ink::Black);
            for (i, p) in pieces(&t.line, most).enumerate() {
                draw_line(&mut ui.c, if i == 0 { 16 } else { 16 + 2 * wide }, y, p, font, Ink::Black);
                y += lead;
            }
            if t.wrong {
                ui.c.image(14, y, &icons::ALERT, Ink::Black);
                for p in pieces(&t.answer, most_wrong) {
                    ui.c.text(36, y + 1, p, font, Ink::Black);
                    y += lead;
                }
            } else {
                ui.c.text_fit(16, y, 220, &t.answer, font, Ink::Black);
                y += lead;
            }
            y += 5;
            ui.c.dots(4, y - 3, 232, Ink::Black);
        }
        ui.c.hline(0, BAR_TOP - 24, CONTENT.w);
        let up = (font.cap - TERM6.cap) / 2;
        ui.c.text(4, BAR_TOP - 17 - up, ">", font, Ink::Black);
        // A long line shows its end.
        let before = self.line.get(..self.edit.caret()).unwrap_or("").chars().count();
        let hidden = before.saturating_sub(typed);
        let start = self.line.char_indices().nth(hidden).map_or(self.line.len(), |c| c.0);
        draw_line(&mut ui.c, 16, BAR_TOP - 17 - up, &self.line[start..], font, Ink::Black);
        ui.c.fill(Rect::new(16 + (before - hidden) as i32 * wide, BAR_TOP - 18 - up, 2, lead + 1), Ink::Black);
    }
}

/// A line in pieces of at most `most` letters, broken where code may be. The
/// ones after the first are two letters shorter, for their indent.
fn pieces(s: &str, most: usize) -> impl Iterator<Item = &str> {
    let mut rest = Some(s);
    let mut room = most;
    core::iter::from_fn(move || {
        let s = rest.take()?;
        let Some(end) = s.char_indices().nth(room).map(|c| c.0) else { return Some(s) };
        room = most - 2;
        let whole = s.get(..end)?;
        let after = |c: char, shift: usize| whole.rfind(c).filter(|i| *i > 0).map(|i| i + shift);
        let cut = [after(' ', 0), after('(', 1), after('.', 0)].into_iter().flatten().max().unwrap_or(end);
        rest = Some(s.get(cut..)?.trim_start());
        s.get(..cut)
    })
}

impl Screen for Output {
    fn open(&mut self, cx: &mut Cx<'_>, id: u32) {
        self.id = id;
        self.name = cx.sys.program_by(id).unwrap_or_default().name;
        cx.sys.edit_program(id);
        self.tab = if Self::count(cx, id) > 0 { ERRORS } else { OUTPUT };
        self.hear(cx);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        // What somebody else's program prints is not from HandOS.
        if let theirs @ Maker::Other(_) = launcher::maker(cx, self.id) {
            ui.made_by(theirs);
        }
        ui.title_back(&self.name);
        let y = if self.tab == OUTPUT { self.beside(ui, cx) } else { CONTENT.y };
        let count = Self::count(cx, self.id);
        let first: Str<16> = if count > 0 { text!("{} {count}", s.errors) } else { s.errors.into() };
        let mut tab = self.tab;
        // In the console the arrows belong to its line.
        let page = if tab == CONSOLE { Rect::default() } else { CONTENT };
        if ui.tabs(y, &[&first, s.output, s.console], &mut tab, page) {
            (self.tab, self.list) = (tab, ListState::default());
            ui.refocus();
            return Nav::Stay;
        }
        if self.tab == OUTPUT {
            ui.c.hline(0, y, CONTENT.w);
        }
        match self.tab {
            ERRORS => self.errors(ui, cx),
            OUTPUT => self.printed(ui, cx, Rect::new(0, y + 26, CONTENT.w, BAR_TOP - y - 26)),
            _ => {
                self.console(ui, cx);
                Nav::Stay
            }
        }
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        m.item(cx.s.run, 'R', 0).item(cx.s.console, 'K', 1).item(cx.s.clear, 'L', 2);
        // Without what it has saved, `start` runs again.
        offer_clearing(cx, m, self.id);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if matches!(m, Message::Notice(Notice::Changed)) {
            self.hear(cx);
        }
        clearing(cx, m, self.id);
        match m {
            Message::Command(0) => return self.start(cx),
            Message::Command(1) => (self.tab, self.list) = (CONSOLE, ListState::default()),
            Message::Command(2) => cx.sys.clear_output(),
            Message::Notice(Notice::Changed) | Message::Reply(Reply::Done) if self.started => {
                if let Some(nav) = follow(cx, self.id) {
                    return self.arrive(nav);
                }
            }
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        Resume([self.tab as u32, 0, 0, 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.tab = r.0[0] as usize;
    }

    fn place(&self, _: &mut Cx<'_>) -> Str<32> {
        self.name.as_str().into()
    }
}

impl Screen for Console {
    fn open(&mut self, cx: &mut Cx<'_>, id: u32) {
        self.0.open(cx, id);
        self.0.tab = CONSOLE;
    }
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        self.0.view(ui, cx)
    }
    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        self.0.menu(cx, m);
    }
    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        self.0.message(cx, m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lines_break_where_code_may() {
        let mut p = pieces("s.habits.iter().filter(|h| h.days > 5).count()", 37);
        assert_eq!(p.next(), Some("s.habits.iter().filter(|h| h.days >"));
        assert_eq!((p.next(), p.next()), (Some("5).count()"), None));
        assert_eq!(pieces("größe", 3).last(), Some("e"));
        assert_eq!(pieces("", 3).count(), 1);
    }
}
