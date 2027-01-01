//! `64` and `64b` to `64j`: the computers that sync, pairing one, and what one
//! asks for. See the section on the sync in the packet's README.

use super::Id;
use super::pin::what;
use crate::screen::{Cx, Message, Nav, Notice, Question, Screen};
use crate::services::{Asked, Change, Changes, Computer, Drawer, Incoming, Lock, Outgoing, Pairing, Receiving, Wants};
use crate::strings::{Strings, size};
use hand_ui::font::{LARGE, NUM56, SMALL, SMALL_BOLD, TERM6, UI, UI_BOLD};
use hand_ui::tokens::layout::{ROW, RULE};
use hand_ui::{
    BAR_TOP, Button, CONTENT, Dialog, Gesture, Ink, Input, Key, ListEvent, ListState, Rect, Row, Str, Ui, draw_check,
    draw_progress, draw_row, icons, text,
};

/// As many as a device takes.
const MOST: usize = 4;

/// What is pressed or touched so soon after a question has come was meant for
/// what was there before, ms.
pub(crate) const FIRST_MOMENT: u64 = 1000;

/// Lets no key and no touch through that began before the owner could read
/// what it would answer.
#[derive(Clone, Copy, Default)]
pub(crate) struct Late {
    from: u64,
    /// The finger came down after that.
    down: bool,
}

impl Late {
    pub fn new(now: u64) -> Self {
        Self::after(now + FIRST_MOMENT)
    }

    pub fn after(from: u64) -> Self {
        Self { from, down: false }
    }

    /// The same for fingers alone.
    pub fn hold_back_touch(&mut self, ui: &mut Ui<'_>) {
        if matches!(ui.input(), Some(Input::Touch(_))) {
            self.hold_back(ui);
        }
    }

    /// Call it before any widget.
    pub fn hold_back(&mut self, ui: &mut Ui<'_>) {
        let early = ui.now < self.from;
        let stop = match ui.input() {
            None => return,
            Some(Input::Key(p)) => early || p.repeat,
            Some(Input::Touch(Gesture::Down(_))) => {
                self.down = !early;
                early
            }
            Some(Input::Touch(_)) => !self.down,
        };
        if stop {
            ui.take();
        }
    }
}

/// While the private notes are locked: how to go on.
fn locked(ui: &mut Ui<'_>, cx: &Cx<'_>) -> Nav {
    let s = cx.s;
    if ui.autofocus().empty(&icons::APP_VAULT, s.computers_locked, s.computers_locked_why, Some(s.unlock_word)) {
        return Nav::Go(Id::Pin, what::NOTES);
    }
    Nav::Stay
}

/// Files that are coming, and how far they are.
fn draw_receiving(ui: &mut Ui<'_>, s: &Strings, r: &Receiving, y: i32) {
    ui.c.hline(0, y, CONTENT.w);
    let far: Str<32> = text!("{} {} {}", size(r.done), s.of_word, size(r.all));
    let [a, b] = if r.out { s.giving } else { s.receiving };
    let what: Str<64> = text!("{a}{}{b}", r.name);
    ui.c.label_ends((8, 232), y + 8, [&what, &far], [&SMALL_BOLD, &SMALL], Ink::Black);
    let part = r.done.saturating_mul(1000).checked_div(r.all).unwrap_or(1000);
    draw_progress(&mut ui.c, Rect::new(8, y + 24, 224, 8), part.min(1000) as i32, 1000);
}

#[derive(Default)]
pub struct Computers {
    list: ListState,
    /// Which one the open question is about.
    asked: [u8; 16],
}

impl Computers {
    fn ask(&mut self, cx: &mut Cx<'_>) {
        let Some(c) = cx.sys.computer(self.list.sel()) else { return };
        self.asked = c.id;
        let [a, b] = cx.s.remove_computer_ask;
        let body = text!("{a}{}{b}", c.name);
        cx.ask(Question { id: 0, head: cx.s.remove_computer, body, icon: Some(&icons::ALERT), yes: cx.s.remove_it });
    }
}

impl Screen for Computers {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.computers);
        let receiving = cx.sys.receiving();
        if !cx.sys.is_open(Lock::Notes) {
            // It can be stopped all the same.
            if let Some(r) = &receiving {
                draw_receiving(ui, s, r, CONTENT.y);
            }
            let mut bar = ui.bar();
            if receiving.is_some() && bar.left(s.stop) {
                cx.sys.stop_files();
            }
            return if receiving.is_some() { Nav::Stay } else { locked(ui, cx) };
        }
        let mut all = [None; MOST];
        all.iter_mut().zip(0..).for_each(|(c, i)| *c = cx.sys.computer(i));
        let count = all.iter().flatten().count();
        let (today, guest) = (cx.sys.now().moment().day, cx.sys.syncing());
        let mut open = None;
        if count == 0 {
            ui.empty(&icons::APP_SYNC, s.no_computers, s.no_computers_why, None);
        } else {
            let area = Rect::new(0, CONTENT.y, CONTENT.w, MOST as i32 * ROW);
            open = ui.autofocus().list(area, ROW, count, &mut self.list, |c, r, i, on| {
                let Some(Some(Computer { name, paired, last, .. })) = all.get(i) else { return };
                let second: Str<48> = if guest == Some(*name) {
                    s.syncing_now.into()
                } else if last.is_known() {
                    text!("{} {}", s.last_sync, cx.when(today, *last))
                } else {
                    s.no_sync_yet.into()
                };
                let since: Str<24> =
                    if paired.is_known() { text!("{} {}", s.paired_on, s.day_month(paired.day)) } else { Str::new() };
                draw_row(c, r, &Row::new(name).second(&second).corner(&since), on);
            });
            if let Some(r) = &receiving {
                draw_receiving(ui, s, r, 236);
            } else {
                ui.c.prose((8, 238), 224, 13, s.sync_begins, &SMALL, Ink::Black, BAR_TOP - 3);
            }
        }
        let mut bar = ui.bar();
        if receiving.is_some() && bar.left(s.stop) {
            cx.sys.stop_files();
        }
        let mut pair = Button::new(s.pair_dots);
        if count == 0 {
            pair = pair.enter();
        } else if count == MOST {
            pair = pair.disabled(s.four_computers);
        }
        if bar.left(pair) {
            return Nav::Go(Id::Pair, 0);
        }
        if count > 0 && bar.left(Button::only(&icons::TRASH, cx.s.delete)) || matches!(open, Some(ListEvent::Open(_))) {
            self.ask(cx);
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if matches!(m, Message::Confirmed(_)) {
            let done = cx.sys.remove_computer(&self.asked);
            cx.toast(if done { cx.s.computer_removed } else { cx.s.store_bad });
        }
        Nav::Stay
    }
}

/// The page with the code. The shell tells the system when it is in front.
#[derive(Default)]
pub struct Pair;

impl Screen for Pair {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.pair);
        let page = cx.sys.pairing();
        match page {
            Pairing::Code(code) => {
                ui.c.label(8, 34, 224, s.pair_steps[0], &UI, Ink::Black);
                ui.c.label(8, 54, 224, s.pair_command, &TERM6, Ink::Black);
                ui.c.label(8, 80, 224, s.pair_steps[1], &UI, Ink::Black);
                let (a, b) = code.split_at(code.len() / 2);
                // For the eyes only: whoever hears it could pair as well.
                ui.c.quiet_text(113 - NUM56.width(a), 116, a, &NUM56, Ink::Black);
                ui.c.quiet_text(127, 116, b, &NUM56, Ink::Black);
                ui.c.tell_hidden(Rect::new(20, 116, 200, 40), &code, true);
                ui.c.prose((8, 200), 224, 13, s.pair_note, &SMALL, Ink::Black, BAR_TOP - 3);
            }
            Pairing::Trying => _ = ui.c.label(8, 34, 224, s.pair_trying, &UI, Ink::Black),
            Pairing::Used => {
                ui.c.image(8, 34, &icons::ALERT, Ink::Black);
                ui.c.label(32, 38, 200, s.code_used, &UI_BOLD, Ink::Black);
                ui.c.prose((8, 64), 224, 16, s.code_used_why, &UI, Ink::Black, BAR_TOP - 3);
            }
            Pairing::Off if !cx.sys.is_open(Lock::Notes) => {
                _ = ui.bar();
                return locked(ui, cx);
            }
            Pairing::Off | Pairing::Done => {}
        }
        let used = page == Pairing::Used;
        let mut bar = ui.bar();
        if bar.left(if used { Button::new(s.close).enter() } else { Button::new(s.cancel) }) {
            return Nav::Back;
        }
        if used && bar.left(s.new_code) {
            cx.sys.new_code();
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let over = m == Message::Notice(Notice::Changed) && cx.sys.pairing() == Pairing::Done;
        if over { Nav::Back } else { Nav::Stay }
    }
}

/// Sheet: whether a computer may read, and whether it may write.
#[derive(Default)]
pub struct ComputerAsks {
    number: u32,
    private: bool,
    late: Late,
}

impl ComputerAsks {
    /// Each question starts anew, also if it took another's place.
    fn begin(&mut self, a: &Asked, now: u64) {
        if self.number != a.number {
            *self = Self { number: a.number, private: false, late: Late::new(now) };
        }
    }
}

/// "12", and nothing that would not fit: no device has so many.
fn figure(n: u32) -> Str<8> {
    match n {
        0 => "–".into(),
        1..10_000 => text!("{n}"),
        _ => "9999+".into(),
    }
}

const RIGHT: [i32; 3] = [102, 154, 204];

/// Which kinds change, and how many entries of each will be public.
fn of_kinds(c: &Changes, s: &Strings) -> Str<96> {
    let mut out: Str<96> = Str::new();
    for (k, forms) in c.kinds.iter().zip(s.change_counts).filter(|k| k.0.made_public > 0) {
        out.push_str(if out.is_empty() { "" } else { ", " });
        out.push_str(&s.count(k.made_public.min(9_999) as usize, forms));
    }
    out
}

/// A line that must not be missed, and why; returns where the next begins.
fn warn(ui: &mut Ui<'_>, x: i32, y: i32, head: &str, why: &str) -> i32 {
    ui.c.image(x + 12, y + 5, &icons::ALERT, Ink::Black);
    let up = i32::from(ui.c.is_large());
    ui.c.label(x + 36, y + 2 - up, WHY, head, &UI_BOLD, Ink::Black);
    let lines = lines_of(why);
    // Large letters stand closer, as the room is what it is.
    let large = ui.c.face(&SMALL);
    let font = if large.lines(why, WHY).count() as i32 <= lines { large } else { &SMALL };
    ui.c.paragraph(x + 36, y + 16 + up, WHY, 13, why, font, Ink::Black);
    y + 19 + 13 * lines
}

/// Width of the reason below a warning.
const WHY: i32 = 170;

fn lines_of(why: &str) -> i32 {
    SMALL.lines(why, WHY).count() as i32
}

/// " wants to put 3 files (12 MB) into “Music” on the card."
fn files_for(f: &Incoming, s: &Strings) -> Str<128> {
    let [wants, into, there] = s.send_wants;
    let what: Str<64> = text!("{wants}{} ({})", s.count(f.files as usize, s.file_count), size(f.bytes));
    match f.folder.as_str() {
        "" => text!("{what}{}", s.send_to_root),
        folder => text!("{what}{into}{folder}{there}"),
    }
}

/// " wants to read 3 files (12 MB) in “Music” on the card."
fn files_out(f: &Outgoing, s: &Strings) -> Str<128> {
    let [wants, from, there] = s.fetch_wants;
    let what: Str<64> = text!("{wants}{} ({})", s.count(f.files as usize, s.file_count), size(f.bytes));
    match f.folder.as_str() {
        "" => text!("{what}{}", s.fetch_from_root),
        folder => text!("{what}{from}{folder}{there}"),
    }
}

/// A question about files, and what stands below it on a line of its own.
struct AboutFiles<'s> {
    head: &'static str,
    wants: Str<128>,
    warning: Option<(Str<24>, &'s str)>,
}

fn about_files<'s>(wants: &Wants, s: &'s Strings) -> Option<AboutFiles<'s>> {
    let own = |drawer: Drawer, names: bool| match (drawer, names) {
        (Drawer::Other, _) => None,
        (Drawer::Recordings, false) => Some((s.own_recordings.into(), s.own_recordings_why)),
        (Drawer::Recordings, true) => Some((s.own_recordings.into(), s.own_recordings_names)),
        (Drawer::Tracks, false) => Some((s.own_tracks.into(), s.own_tracks_why)),
        (Drawer::Tracks, true) => Some((s.own_tracks.into(), s.own_tracks_names)),
    };
    Some(match wants {
        Wants::ToSend(f) => {
            let [one, many] = s.replaces;
            let count = match f.replaces {
                0 => None,
                1 => Some(one.into()),
                n => Some(text!("{many} {}", s.count(n.min(9_999) as usize, s.file_count))),
            };
            AboutFiles { head: s.send_files, wants: files_for(f, s), warning: count.map(|c| (c, s.replaces_why)) }
        }
        Wants::ToFetch(f) => AboutFiles { head: s.fetch_files, wants: files_out(f, s), warning: own(f.drawer, false) },
        Wants::ToList { folder, drawer } => {
            let [a, b] = s.list_wants;
            let wants = if folder.is_empty() { s.list_root.into() } else { text!("{a}{folder}{b}") };
            AboutFiles { head: s.list_files, wants, warning: own(*drawer, true) }
        }
        _ => return None,
    })
}

fn changes_there(c: &Changes) -> impl Iterator<Item = (usize, &Change)> {
    c.kinds.iter().enumerate().filter(|(_, k)| k.new | k.changed | k.deleted != 0)
}

/// From one line of the table to the next: with large letters more, unless
/// the two warnings below need the room.
fn lead(c: &Changes, large: bool) -> i32 {
    if large && !(c.made_public() > 0 && c.loses_old()) { 18 } else { 14 }
}

/// What is about to change: a table, the warnings, and the other way.
fn draw_changes(ui: &mut Ui<'_>, s: &Strings, c: &Changes, x: i32, mut y: i32) {
    if c.any_here() {
        for (right, head) in RIGHT.into_iter().zip(s.change_heads) {
            ui.c.label_right(x + right, y + 4, 48, head, &SMALL_BOLD, Ink::Black);
        }
        y += 18;
        let lead = lead(c, ui.c.is_large());
        let font = if lead > 14 { &LARGE } else { &UI };
        for (i, k) in changes_there(c) {
            ui.c.text(x + 12, y, s.change_kinds[i], font, Ink::Black);
            for (right, n) in RIGHT.into_iter().zip([k.new, k.changed, k.deleted]) {
                ui.c.text_right(x + right, y, &figure(n), font, Ink::Black);
            }
            y += lead;
        }
        y += 4;
    }
    if c.made_public() > 0 {
        y = warn(ui, x, y, s.made_public, &of_kinds(c, s));
    }
    if c.loses_old() {
        y = warn(ui, x, y, s.old_lost, s.old_lost_why);
    }
    let sent: Str<40> = match c.sent {
        0 => s.nothing_goes.into(),
        1 => s.goes_there[0].into(),
        n => text!("{} {}", figure(n), s.goes_there[1]),
    };
    ui.c.label(x + 12, y, 232 - (x + 12), &sent, &SMALL, Ink::Black);
}

fn room_for(c: &Changes, s: &Strings, large: bool) -> i32 {
    let table = if c.any_here() { 22 + lead(c, large) * changes_there(c).count() as i32 } else { 0 };
    let public = if c.made_public() > 0 { 19 + 13 * lines_of(&of_kinds(c, s)) } else { 0 };
    table + public + if c.loses_old() { 32 } else { 0 } + 14
}

impl Screen for ComputerAsks {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        if let Some(a) = cx.sys.asked() {
            self.begin(&a, cx.now);
        }
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        // The computer has gone away, or two minutes are over.
        let Some(a) = cx.sys.asked() else { return Nav::Back };
        self.begin(&a, cx.now);
        self.late.hold_back(ui);
        let of = |wants: &str| -> Str<192> {
            let [before, after] = s.asks_paired;
            match a.paired.is_known() {
                true => text!("“{}”{before}{}{after}{wants}", a.name, s.day_month(a.paired.day)),
                false => text!("“{}”{wants}", a.name),
            }
        };
        let no = Button::new(s.no).enter();
        let used = if let Some(f) = about_files(&a.wants, s) {
            let room = f.warning.as_ref().map_or(0, |w| 19 + 13 * lines_of(w.1));
            let d = Dialog { head: f.head, body: &of(&f.wants), room, ..Dialog::default() };
            ui.dialog(&d, &[no, Button::new(s.allow_it)], |ui, r| {
                if let Some((head, why)) = &f.warning {
                    warn(ui, r.x, r.y, head, why);
                }
            })
        } else if let Wants::ToChange { restore, changes: c } = &a.wants {
            let head = if *restore { s.restore_backup } else { s.change_entries };
            let body = of(if c.any_here() { s.sync_changes } else { s.sync_changes_nothing });
            let yes = match (c.any_here(), *restore) {
                (false, _) => s.go_on,
                (_, true) => s.restore_it,
                (_, false) => s.change_it,
            };
            let d = Dialog { head, body: &body, room: room_for(c, s, ui.c.is_large()), ..Dialog::default() };
            ui.dialog(&d, &[no, Button::new(yes)], |ui, r| draw_changes(ui, s, c, r.x, r.y))
        } else {
            let restore = a.wants == Wants::ToRestore;
            let (head, body, yes) = match restore {
                true => (s.restore_backup, of(s.restore_reads), s.go_on),
                false => (s.sync, of(s.sync_reads), s.allow_it),
            };
            let d = Dialog { head, body: &body, icon: restore.then_some(&icons::ALERT), room: 40, ..Dialog::default() };
            ui.dialog(&d, &[no, Button::new(yes)], |ui, r| {
                let row = Rect::new(r.x + 4, r.y, r.w - 8, 36);
                let hit = ui.target(row);
                if hit.clicked || hit.focused && ui.key(Key::Char(' ')) {
                    self.private = !self.private;
                }
                draw_check(&mut ui.c, r.x + 12, r.y + 10, self.private, Ink::Black);
                ui.c.label(r.x + 36, r.y + 6, 232 - (r.x + 36), s.private_too, &UI_BOLD, Ink::Black);
                ui.c.label(r.x + 36, r.y + 21, 232 - (r.x + 36), s.private_too_note, &SMALL, Ink::Black);
                if hit.focused && ui.focus_shown() {
                    ui.c.round_frame(row, 5, RULE, Ink::Black);
                }
            })
        };
        let yes = match used {
            Some(i) => i == 1,
            None if ui.key(Key::Backspace) => false,
            None => return Nav::Stay,
        };
        cx.sys.answer_computer(a.number, yes, self.private);
        if yes && matches!(a.wants, Wants::ToSend(_) | Wants::ToFetch(_)) {
            cx.toast(s.files_begin);
        }
        Nav::Back
    }

    fn message(&mut self, cx: &mut Cx<'_>, _: Message) -> Nav {
        if cx.sys.asked().is_none() { Nav::Back } else { Nav::Stay }
    }

    fn is_sheet(&self) -> bool {
        true
    }
}
