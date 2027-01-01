//! `88f-backup`: the backups on the card, and going back to one of them.

use super::Id;
use super::parts::{restore_list, save_list};
use super::pin::what;
use crate::screen::{Cx, Message, Nav, Notice, Question, Resume, Screen};
use crate::services::{BackupFit, BackupRow, BackupState, DateTime, Part, Pref};
use hand_ui::font::{HEAD, SMALL, UI};
use hand_ui::tokens::layout::ROW;
use hand_ui::{
    BAR_TOP, Button, CONTENT, Ink, ListEvent, ListState, Rect, Row, SCREEN, Str, Ui, draw_progress, draw_row, icons,
    text,
};

/// Rows of the list, between the switch and what is said below it.
const ROWS: i32 = 4;

/// "Thu 24 Dec, 03:10", or that nobody knows.
fn made(cx: &Cx<'_>, row: &BackupRow) -> Str<40> {
    if !row.at.is_known() {
        return cx.s.backup_no_date.into();
    }
    let day = cx.s.short_date(&DateTime::at(row.at));
    text!("{day}, {}", cx.clock(row.at.minute))
}

/// What is being done, and how far it is.
pub fn progress(ui: &mut Ui<'_>, y: i32, done: u16, words: &str) {
    draw_progress(&mut ui.c, Rect::new(8, y + 1, 180, 11), done.into(), 1000);
    ui.c.label_right(232, y, 40, &text!("{} %", done / 10) as &Str<8>, &UI, Ink::Black);
    ui.c.prose((8, y + 22), 224, 16, words, &UI, Ink::Black, y + 100);
}

#[derive(Default)]
pub struct Backup {
    list: ListState,
}

impl Backup {
    fn rows(&mut self, ui: &mut Ui<'_>, cx: &Cx<'_>, top: i32) -> Nav {
        let s = cx.s;
        let count = (0..).take_while(|i| cx.sys.backup(*i).is_some()).count();
        let area = Rect::new(0, top, CONTENT.w, ROWS * ROW);
        let event = ui.autofocus().list(area, ROW, count, &mut self.list, |c, r, i, on| {
            let Some(b) = cx.sys.backup(i) else { return };
            let corner = match b.fit {
                BackupFit::Good if b.own == Some(false) => s.backup_other,
                fit => s.backup_fits[fit as usize],
            };
            let kind = if b.fit == BackupFit::Good { s.backup_kinds[b.kind as usize] } else { "" };
            draw_row(c, r, &Row::new(&made(cx, &b)).second(kind).corner(corner).bold().chevron(), on);
        });
        match event {
            Some(ListEvent::Open(i)) => Nav::Go(Id::BackupOpened, i as u32),
            _ => Nav::Stay,
        }
    }
}

impl Screen for Backup {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        cx.sys.look_for_backups();
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.backup);
        let on = cx.sys.pref(Pref::NightBackup) != 0;
        let r = Rect::new(0, CONTENT.y, SCREEN.w, ROW);
        if ui.row(r, &Row::new(s.backup_night.name).second(s.backup_night.note).toggle(on)).clicked {
            cx.sys.set_pref(Pref::NightBackup, i32::from(!on));
        }
        let top = CONTENT.y + ROW;
        let state = cx.sys.backup_state();
        let card = cx.sys.has(Part::Card);
        let mut nav = Nav::Stay;
        let mut busy = true;
        match state {
            BackupState::Making(n) => progress(ui, top + 12, n, s.backup_making),
            BackupState::Checking(n) => progress(ui, top + 12, n, s.backup_checking),
            BackupState::Preparing(n) => progress(ui, top + 12, n, s.backup_preparing),
            BackupState::Restarting => {
                _ = ui.c.prose((8, top + 12), 224, 16, s.backup_restarting, &UI, Ink::Black, top + ROWS * ROW)
            }
            BackupState::Looking => ui.c.label_centre(120, top + 58, 224, s.working, &UI, Ink::Black),
            BackupState::Failed(why) => {
                busy = false;
                ui.c.image(8, top + 12, &icons::ALERT, Ink::Black);
                ui.c.prose((32, top + 12), 200, 16, why, &UI, Ink::Black, top + ROWS * ROW);
            }
            BackupState::Rest | BackupState::Checked => {
                busy = false;
                if cx.sys.backup(0).is_some() {
                    nav = self.rows(ui, cx, top);
                } else {
                    let (head, body) = if card {
                        (s.backup_none, s.backup_none_why)
                    } else {
                        (s.backup_no_card, s.backup_no_card_why)
                    };
                    ui.c.text_centre(120, top + 34, head, &HEAD, Ink::Black);
                    ui.c.prose((20, top + 58), 200, 16, body, &UI, Ink::Black, top + ROWS * ROW);
                }
            }
        }
        let y = top + ROWS * ROW;
        ui.c.hline(0, y, SCREEN.w);
        let y = ui.c.prose((8, y + 7), 224, 13, s.backup_sealed, &SMALL, Ink::Black, y + 7);
        let code = if cx.sys.has_recovery() { s.backup_has_code } else { s.backup_no_code };
        ui.c.prose((8, y + 4), 224, 13, code, &SMALL, Ink::Black, BAR_TOP);
        let mut bar = ui.bar();
        let now = Button::new(s.back_up_now);
        let now = match (busy, card) {
            (true, _) => now.disabled(s.working),
            (_, false) => now.disabled(s.free_of[1]),
            _ => now,
        };
        if bar.left(now) {
            cx.sys.back_up();
        }
        if matches!(state, BackupState::Failed(_)) && bar.right(s.back) {
            cx.sys.end_backup();
        }
        nav
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        // After a backup, or with another card, the list is another one.
        if m == Message::Notice(Notice::Changed) || matches!(m, Message::Notice(Notice::Card(_))) {
            cx.sys.look_for_backups();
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

/// The id of its question.
const GO_BACK: u32 = 0;

/// One of them. Argument: its place in the list.
#[derive(Default)]
pub struct BackupOpened {
    i: usize,
    /// It is being read for the question, which comes by itself once.
    reads: bool,
    /// What the owner wrote now would be lost: nothing else can be opened.
    alone: bool,
}

impl BackupOpened {
    /// Asks once all of it was read and found good.
    fn was_read(&mut self, cx: &mut Cx<'_>) {
        if self.reads
            && cx.sys.backup_state() == BackupState::Checked
            && let Some(b) = cx.sys.backup(self.i)
        {
            self.reads = false;
            Self::ask(cx, &b);
        }
    }

    fn ask(cx: &mut Cx<'_>, b: &BackupRow) {
        let s = cx.s;
        let body = text!(
            "{}{}{}",
            s.backup_ask[0],
            made(cx, b),
            if b.own.is_none() { s.backup_ask_spare } else { s.backup_ask[1] }
        );
        cx.ask(Question { id: GO_BACK, head: s.backup_ask_head, body, icon: Some(&icons::ALERT), yes: s.restore_it });
    }
}

impl Screen for BackupOpened {
    fn open(&mut self, _: &mut Cx<'_>, arg: u32) {
        self.i = arg as usize;
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.backup);
        let Some(b) = cx.sys.backup(self.i) else {
            ui.empty(&icons::REPEAT, s.backup_none, "", None);
            _ = ui.bar();
            return Nav::Stay;
        };
        ui.c.text(8, 32, &made(cx, &b), &HEAD, Ink::Black);
        let good = b.fit == BackupFit::Good;
        if good {
            let about: Str<64> = text!("{} · {} {}", s.backup_kinds[b.kind as usize], s.home, b.version);
            ui.c.label(8, 52, 224, &about, &SMALL, Ink::Black);
            let mut all: Str<96> = Str::new();
            for (n, forms) in b.counts.iter().zip(s.change_counts) {
                all.push_str(if all.is_empty() { "" } else { ", " });
                all.push_str(&s.count(usize::from(*n), forms));
            }
            let y = ui.c.prose((8, 68), 224, 13, &all, &SMALL, Ink::Black, 94);
            ui.c.label(8, y, 224, s.backup_private, &SMALL, Ink::Black);
        }
        ui.c.hline(0, 112, SCREEN.w);
        let words = match b.fit {
            BackupFit::Damaged => s.backup_damaged,
            BackupFit::Newer => s.backup_newer,
            BackupFit::Good => match b.own {
                Some(true) => s.backup_own,
                Some(false) if b.by_code => s.backup_by_code,
                Some(false) => s.backup_closed,
                None => s.backup_unsure,
            },
        };
        let state = cx.sys.backup_state();
        self.alone = matches!(state, BackupState::Preparing(_) | BackupState::Restarting);
        match state {
            BackupState::Rest => {
                ui.c.prose((8, 122), 224, 16, words, &UI, Ink::Black, BAR_TOP);
                let mut bar = ui.bar();
                if good && bar.left(Button::new(s.backup_restore).enter()) {
                    self.reads = true;
                    cx.sys.check_backup(self.i);
                }
                if good && b.own != Some(true) && b.by_code && bar.right(s.backup_with_code) {
                    self.reads = true;
                    return Nav::Go(Id::Recover, what::BACKUP + self.i as u32);
                }
            }
            BackupState::Checked => {
                ui.c.prose((8, 122), 224, 16, words, &UI, Ink::Black, BAR_TOP);
                if ui.bar().left(Button::new(s.backup_restore).enter()) {
                    Self::ask(cx, &b);
                }
            }
            state => {
                match state {
                    BackupState::Checking(n) => progress(ui, 122, n, s.backup_checking),
                    BackupState::Preparing(n) => progress(ui, 122, n, s.backup_preparing),
                    BackupState::Making(n) => progress(ui, 122, n, s.backup_making),
                    BackupState::Restarting => {
                        _ = ui.c.prose((8, 122), 224, 16, s.backup_restarting, &UI, Ink::Black, BAR_TOP);
                    }
                    BackupState::Failed(why) => {
                        ui.c.image(8, 122, &icons::ALERT, Ink::Black);
                        ui.c.prose((32, 122), 200, 16, why, &UI, Ink::Black, BAR_TOP);
                    }
                    _ => ui.c.label_centre(120, 150, 224, s.working, &UI, Ink::Black),
                }
                let mut bar = ui.bar();
                if matches!(state, BackupState::Failed(_)) && bar.left(Button::new(s.back).enter()) {
                    cx.sys.end_backup();
                }
            }
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Notice(Notice::Changed) => self.was_read(cx),
            // The places in the list are those of the card before.
            Message::Notice(Notice::Card(_)) => return Nav::Back,
            Message::Confirmed(GO_BACK) => cx.sys.restore_backup(),
            _ => {}
        }
        Nav::Stay
    }

    fn is_alone(&self) -> bool {
        self.alone
    }

    fn save(&self) -> Resume {
        Resume([self.reads.into(), 0, 0, 0, 0, 0])
    }

    fn restore(&mut self, cx: &mut Cx<'_>, r: &Resume) {
        self.reads = r.0[0] != 0;
        // While the page with the recovery code was still there.
        self.was_read(cx);
    }

    fn leave(&mut self, cx: &mut Cx<'_>) {
        cx.sys.end_backup();
    }
}
