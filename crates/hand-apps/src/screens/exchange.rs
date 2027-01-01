//! `62h-import` and `62j-export`: records from a file of the card, and into one.

use super::Id;
use super::backup::progress;
use super::parts::choose;
use super::pin::what;
use super::vault::closed;
use crate::screen::{Cx, Message, Nav, Resume, Screen};
use crate::services::{ExchangeState, Feature, Handed, Intake, Lock, Part, Recipe, Record, SHORTEST_PASSWORD};
use hand_ui::font::{HEAD, SMALL, UI, UI_BOLD};
use hand_ui::{BAR_TOP, Button, Edit, Ink, Menu, Rect, SCREEN, Str, Ui, icons, text};

/// Below the name of what it is about.
const RULE: i32 = 84;

/// Why it did not work.
fn refused(ui: &mut Ui<'_>, why: &str) {
    ui.c.image(8, 40, &icons::ALERT, Ink::Black);
    ui.c.prose((32, 40), 200, 16, why, &UI, Ink::Black, BAR_TOP);
}

/// "212 events, 3 tasks"
fn what_it_has(cx: &Cx<'_>, x: &Intake) -> Str<96> {
    let mut all = Str::new();
    let kinds = x.counts.iter().zip(cx.s.change_counts);
    for (n, forms) in kinds.chain([(&x.sealed, cx.s.entry_counts)]).filter(|c| *c.0 > 0) {
        all.push_str(if all.is_empty() { "" } else { ", " });
        all.push_str(&cx.s.count(usize::from(*n), forms));
    }
    all
}

/// The password of a vault's file. It is seen while it is typed, as nobody
/// could find it out again.
#[derive(Default)]
struct Password {
    text: Str<96>,
    edit: Edit,
}

impl Password {
    fn field(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>, y: i32) {
        ui.c.label(8, y, 224, cx.s.vault_password, &SMALL, Ink::Black);
        ui.autofocus().secret_field(Rect::new(8, y + 14, 224, 26), &mut self.edit, &mut self.text, "");
    }

    fn forget(&mut self) {
        self.text.wipe();
        self.edit = Edit::default();
    }

    /// A button for it, which works once it is long enough.
    fn button(&self, cx: &Cx<'_>, name: &'static str) -> Button<'static> {
        let b = Button::new(name).enter();
        if self.text.len() < SHORTEST_PASSWORD { b.disabled(cx.s.vault_short) } else { b }
    }
}

/// What a file would bring, before anything of it is stored.
#[derive(Default)]
pub struct TakeIn {
    password: Password,
}

impl TakeIn {
    fn found(ui: &mut Ui<'_>, cx: &Cx<'_>, x: &Intake, done: bool) {
        let s = cx.s;
        ui.c.text_fit(8, 32, 224, if done { s.import_done } else { &x.name }, &HEAD, Ink::Black);
        ui.c.prose((8, 54), 224, 13, &what_it_has(cx, x), &SMALL, Ink::Black, RULE);
        ui.c.hline(0, RULE, SCREEN.w);
        let mut y = RULE + 10;
        for (n, name) in [x.new, x.newer, x.same, x.kept, x.left, x.locked].into_iter().zip(s.import_rows) {
            if n > 0 {
                ui.c.label(8, y, 176, name, &UI, Ink::Black);
                ui.c.label_right(232, y, 60, &text!("{n}") as &Str<8>, &UI_BOLD, Ink::Black);
                y += 20;
            }
        }
        y += 6;
        if !done {
            let words = if x.brings() { s.import_why } else { s.import_nothing };
            let bottom = if x.cut > 0 { y } else { BAR_TOP };
            y = ui.c.prose((8, y), 224, 13, words, &SMALL, Ink::Black, bottom);
        }
        if x.cut > 0 {
            ui.c.prose((8, y + 4), 224, 13, s.import_cut, &SMALL, Ink::Black, BAR_TOP);
        }
    }
}

impl Screen for TakeIn {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.import_title);
        let state = cx.sys.exchange_state();
        let (mut takes, mut ends, mut asks) = (false, false, false);
        match &state {
            ExchangeState::Looking(n) => {
                progress(ui, 44, *n, s.import_looking);
                // If the password was wrong, the field is there again.
                ui.refocus();
            }
            ExchangeState::Storing(n) => progress(ui, 44, *n, s.import_storing),
            ExchangeState::Found(x) => {
                Self::found(ui, cx, x, false);
                (takes, ends) = (x.brings(), !x.brings());
            }
            ExchangeState::Stored(x) => {
                Self::found(ui, cx, x, true);
                ends = true;
            }
            ExchangeState::Sealed(name, wrong) => {
                ui.c.text_fit(8, 32, 224, name, &HEAD, Ink::Black);
                ui.c.hline(0, RULE, SCREEN.w);
                let words = if *wrong { s.vault_wrong } else { s.vault_in };
                let y = ui.c.prose((8, RULE + 10), 224, 16, words, &UI, Ink::Black, BAR_TOP - 52);
                self.password.field(ui, cx, y + 10);
                asks = true;
            }
            ExchangeState::Failed(why) => {
                refused(ui, why);
                ends = true;
            }
            // Somebody has locked the device meanwhile.
            _ => {
                ui.c.prose((8, 40), 224, 16, s.import_ended, &UI, Ink::Black, BAR_TOP);
                ends = true;
            }
        }
        let mut bar = ui.bar();
        if asks && bar.left(self.password.button(cx, s.vault_open)) {
            cx.sys.unseal(&self.password.text);
            self.password.forget();
        }
        if takes && bar.left(Button::new(s.import_it).enter()) {
            cx.sys.take_in();
        }
        if ends && bar.left(Button::new(s.done).enter()) {
            return Nav::Back;
        }
        Nav::Stay
    }

    fn leave(&mut self, cx: &mut Cx<'_>) {
        self.password.forget();
        cx.sys.end_exchange();
    }
}

/// `63d-vault-export`: the whole vault in one sealed file.
#[derive(Default)]
pub struct VaultOut {
    password: Password,
}

impl Screen for VaultOut {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.export_title);
        let (mut asks, mut ends) = (false, false);
        match cx.sys.exchange_state() {
            ExchangeState::Writing(n) => progress(ui, 44, n, s.vault_making),
            ExchangeState::Written(h) => {
                written(ui, cx, &h, s.entry_counts);
                ends = true;
            }
            ExchangeState::Failed(why) => {
                refused(ui, why);
                ends = true;
            }
            // It closes while the page is there.
            _ if !cx.sys.is_open(Lock::Vault) => {
                let opens = closed(ui, cx);
                _ = ui.bar();
                return if opens { Nav::Go(Id::Pin, what::VAULT) } else { Nav::Stay };
            }
            _ => {
                let count: usize = (0..3).map(|tab| cx.sys.secrets(tab)).sum();
                ui.c.text(8, 32, s.vault, &HEAD, Ink::Black);
                ui.c.label(8, 54, 224, &s.count(count, s.entry_counts), &SMALL, Ink::Black);
                ui.c.hline(0, RULE, SCREEN.w);
                let y = ui.c.paragraph(8, RULE + 10, 224, 16, s.vault_out, &UI, Ink::Black);
                self.password.field(ui, cx, y + 8);
                ui.c.prose((8, y + 56), 224, 16, s.vault_out_why, &UI, Ink::Black, BAR_TOP);
                asks = true;
            }
        }
        let mut bar = ui.bar();
        let go = self.password.button(cx, s.export_it);
        let go = if cx.sys.has(Part::Card) { go } else { go.disabled(s.no_card) };
        if asks && bar.left(go) {
            cx.sys.hand_out_vault(&self.password.text);
            self.password.forget();
        }
        if asks && bar.right(s.vault_suggest) {
            let mut made = cx.sys.make_password(&WORDS);
            self.password = Password { text: made.as_str().into(), edit: Edit::default() };
            made.wipe();
        }
        if ends && bar.left(Button::new(s.done).enter()) {
            return Nav::Back;
        }
        Nav::Stay
    }

    fn leave(&mut self, cx: &mut Cx<'_>) {
        self.password.forget();
        cx.sys.end_exchange();
    }
}

/// Six words: 66 bits, and short enough to be written down.
const WORDS: Recipe = Recipe { words: true, length: 6, capitals: false, digits: false, signs: false };

/// What was written, and where it is.
fn written(ui: &mut Ui<'_>, cx: &Cx<'_>, h: &Handed, forms: [&'static str; 2]) {
    ui.c.text(8, 32, cx.s.export_done, &HEAD, Ink::Black);
    ui.c.label(8, 54, 224, &cx.s.count(h.count.into(), forms), &SMALL, Ink::Black);
    ui.c.hline(0, RULE, SCREEN.w);
    let y = ui.c.prose((8, RULE + 10), 224, 16, &h.path, &UI, Ink::Black, 200);
    if h.left > 0 {
        ui.c.prose((8, y + 8), 224, 16, &so_many(h.left, cx.s.export_left), &UI, Ink::Black, BAR_TOP);
    }
}

/// "3 private ones are not in it."
fn so_many(n: u16, [one, more]: [&str; 2]) -> Str<96> {
    if n == 1 { one.into() } else { text!("{n}{more}") }
}

/// The page for one kind of records, from its app.
pub fn hand_out(what: Record) -> Nav {
    Nav::Go(Id::HandOut, what as u32)
}

/// A firmware that has no room for it goes without all of these pages.
pub fn works(cx: &Cx<'_>) -> bool {
    cx.sys.built(Feature::App(Id::TakeIn))
}

/// The same item in the menus of four apps.
pub fn menu(cx: &Cx<'_>, m: &mut Menu, command: u16) {
    if !works(cx) {
        return;
    }
    m.group().item(cx.s.export, 'E', command);
}

/// Argument: the kind, as the place in [`KINDS`].
#[derive(Default)]
pub struct HandOut {
    what: usize,
    /// Tasks as a table.
    table: bool,
}

const KINDS: [Record; 4] = [Record::Event, Record::Contact, Record::Task, Record::Note];
const FORMS: [&str; 2] = [".ics", ".csv"];

impl Screen for HandOut {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.what = (arg as usize).min(KINDS.len() - 1);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, kind) = (cx.s, KINDS[self.what]);
        ui.title_back(s.export_title);
        let (mut asks, mut ends) = (false, false);
        let (count, private) = match cx.sys.exchange_state() {
            ExchangeState::Writing(n) => {
                progress(ui, 44, n, s.export_writing);
                (0, 0)
            }
            ExchangeState::Written(h) => {
                written(ui, cx, &h, s.change_counts[self.what]);
                ends = true;
                (0, 0)
            }
            ExchangeState::Failed(why) => {
                refused(ui, why);
                ends = true;
                (0, 0)
            }
            _ => {
                asks = true;
                cx.sys.to_hand_out(kind)
            }
        };
        if asks {
            ui.c.text(8, 32, s.export_names[self.what], &HEAD, Ink::Black);
            ui.c.label(8, 54, 224, &s.count(usize::from(count), s.change_counts[self.what]), &SMALL, Ink::Black);
            ui.c.hline(0, RULE, SCREEN.w);
            let why = if self.table { s.export_table } else { s.export_why[self.what] };
            let y = ui.c.prose((8, RULE + 10), 224, 16, why, &UI, Ink::Black, 190);
            let y = ui.c.prose(
                (8, y + 8),
                224,
                16,
                s.export_open,
                &UI,
                Ink::Black,
                if private > 0 { 244 } else { BAR_TOP },
            );
            if private > 0 {
                let words = so_many(private, s.export_private);
                ui.c.prose((8, y + 8), 224, 16, &words, &UI, Ink::Black, BAR_TOP);
            }
        }
        let mut bar = ui.bar();
        let go = Button::new(s.export_it).enter();
        let go = match (cx.sys.has(Part::Card), count) {
            (false, _) => go.disabled(s.no_card),
            (_, 0) => go.disabled(s.export_none),
            _ => go,
        };
        if asks && bar.left(go) {
            cx.sys.hand_out(kind, self.table);
        }
        if asks && kind == Record::Task && bar.pop(FORMS[usize::from(self.table)]) {
            choose(cx, 0, FORMS, Some(usize::from(self.table)));
        }
        if ends && bar.left(Button::new(s.done).enter()) {
            return Nav::Back;
        }
        Nav::Stay
    }

    fn message(&mut self, _: &mut Cx<'_>, m: Message) -> Nav {
        if let Message::Chosen(i) = m {
            self.table = i == 1;
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        Resume([self.table.into(), 0, 0, 0, 0, 0])
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.table = r.0[0] != 0;
    }

    fn leave(&mut self, cx: &mut Cx<'_>) {
        cx.sys.end_exchange();
    }
}
