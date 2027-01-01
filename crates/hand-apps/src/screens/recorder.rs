//! `71-recorder` while it records, `71b-recordings` otherwise.

use super::Id;
use super::parts::{Chosen, over, restore_list, save_list};
use crate::screen::{Cx, Message, Nav, Resume, Screen};
use crate::services::{Moment, MusicFault, Part, Recording};
use crate::strings::span;
use hand_ui::font::{NUM84, SMALL, SMALL_BOLD, UI};
use hand_ui::tokens::layout::ROW;
use hand_ui::{
    BAR_TOP, Button, CONTENT, Ink, Key, ListEvent, ListState, Menu, Rect, Row, Str, Ui, draw_row, icons, text,
};

/// Plays a recording of the list, where it can be paused and wound.
fn play_take(cx: &mut Cx<'_>, i: usize) -> Nav {
    play(cx, |cx| cx.sys.play_take(i))
}

/// The same with what `begin` begins to play.
pub(super) fn play(cx: &mut Cx<'_>, begin: impl FnOnce(&mut Cx<'_>) -> bool) -> Nav {
    if !cx.sys.has(Part::Music) {
        cx.toast(if cx.sys.has(Part::Audio) { cx.s.no_player } else { cx.s.no_sound });
        return Nav::Stay;
    }
    if begin(cx) {
        return Nav::Go(Id::Music, 0);
    }
    cx.toast(cx.s.music_faults[MusicFault::Gone as usize]);
    Nav::Stay
}

/// Begins to record. False if there is no card for it.
pub(super) fn record(cx: &mut Cx<'_>) -> bool {
    let card = cx.sys.has(Part::Card);
    if card {
        if cx.sys.track().is_some_and(|t| !t.paused) {
            cx.toast(cx.s.music_paused);
        }
        cx.sys.record();
    } else {
        cx.toast(cx.s.no_card);
    }
    card
}

#[derive(Default)]
pub struct Recorder {
    list: ListState,
    chosen: Chosen<(Str<48>, Moment)>,
}

/// By which a recording is known again.
fn name(cx: &Cx<'_>, i: usize) -> Option<(Str<48>, Moment)> {
    cx.sys.take(i).map(|t| (t.name, t.at))
}

fn left(cx: &Cx<'_>) -> Str<48> {
    let s = cx.s;
    let Some(h) = cx.sys.hours_left() else { return Str::new() };
    if h < 48 {
        text!("{} {h} {}", s.left_on_card, s.hours)
    } else {
        text!("{} {} {}", s.left_on_card, h / 24, s.days_word)
    }
}

fn running(ui: &mut Ui<'_>, cx: &mut Cx<'_>, r: &Recording) {
    let s = cx.s;
    let time: Str<8> = if r.seconds < 6000 {
        text!("{:02}:{:02}", r.seconds / 60, r.seconds % 60)
    } else {
        crate::strings::clock((r.seconds / 60) as u16)
    };
    ui.c.text_centre(120, 44, &time, &NUM84, Ink::Black);
    ui.c.label_centre(120, 116, 232, &text!("{} · {}", r.name, r.format) as &Str<80>, &SMALL, Ink::Black);
    for (i, h) in r.levels.iter().enumerate() {
        let h = i32::from(*h).min(50);
        ui.c.fill(Rect::new(8 + i as i32 * 4, 166 - h / 2, 2, h), Ink::Black);
    }
    ui.c.dots(8, 166, 224, Ink::Black);
    ui.c.label(8, 200, 224, &left(cx), &SMALL, Ink::Black);
    // The last three marks.
    for (row, i) in (r.marks.saturating_sub(3)..r.marks).enumerate() {
        let Some((at, words)) = cx.sys.mark(i) else { break };
        let y = 214 + row as i32 * 24;
        ui.c.dots(8, y, 224, Ink::Black);
        ui.c.image(8, y + 4, &icons::STAR, Ink::Black);
        ui.c.label(30, y + 8, 202, &text!("{:02}:{:02}", at / 60, at % 60) as &Str<8>, &SMALL_BOLD, Ink::Black);
        ui.c.label(72, y + 8, 160, &words, &UI, Ink::Black);
    }
    if !r.paused {
        ui.wake_at(ui.now + 200);
    }
    let mark = ui.key(Key::Char(' '));
    let mut bar = ui.bar();
    if bar.left(Button::new(s.stop).icon(&icons::STOP).on(true)) {
        cx.sys.stop_recording();
    }
    let (icon, name) = if r.paused { (&icons::RECORD, s.go_on) } else { (&icons::PAUSE, s.pause) };
    if bar.left(Button::only(icon, name)) {
        cx.sys.pause_recording(!r.paused);
    }
    if bar.right(Button::new(s.mark).icon(&icons::STAR)) || mark {
        cx.sys.add_mark();
    }
}

impl Screen for Recorder {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        cx.sys.look_for_takes();
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let (s, today) = (cx.s, cx.sys.now().moment().day);
        ui.title(s.recorder);
        if let Some(r) = cx.sys.recording() {
            running(ui, cx, &r);
            return Nav::Stay;
        }
        let area = Rect::new(0, CONTENT.y, CONTENT.w, 7 * ROW);
        let count = cx.sys.takes();
        if !cx.sys.has(Part::Card) {
            ui.empty(&icons::CARD_64, s.no_card, s.no_takes_card, None);
        } else if count == 0 {
            ui.empty(&icons::APP_RECORDER, s.no_takes, "", None);
        }
        if let Some(i) = self.chosen.find(self.list.sel(), count, |i| name(cx, i)) {
            self.list.follow(i);
        }
        let event = ui.autofocus().list(area, ROW, count, &mut self.list, |c, r, i, on| {
            let Some(t) = cx.sys.take(i) else { return };
            let long = span(t.seconds);
            let sub: Str<80> = match (t.note.is_empty(), t.marks) {
                (false, _) => text!("{long} · {} {}", s.in_note, t.note),
                (true, 0) => long.as_str().into(),
                (true, n) => text!("{long} · {}", s.count(n.into(), s.marks)),
            };
            draw_row(c, r, &Row::new(&t.name).second(&sub).corner(&cx.when(today, t.at)).bold(), on);
        });
        self.chosen.note(name(cx, self.list.sel()));
        ui.c.label(8, BAR_TOP - 16, 224, &left(cx), &SMALL, Ink::Black);
        let mut bar = ui.bar();
        if bar.left(Button::new(s.record).icon(&icons::RECORD)) {
            record(cx);
        }
        let play =
            bar.left(over(s, count, Button::only(&icons::PLAY, s.play))) || matches!(event, Some(ListEvent::Open(_)));
        if cx.planned() {
            _ = bar.right(Button::new(s.send).icon(&icons::SHARE));
        }
        if play { play_take(cx, self.list.sel()) } else { Nav::Stay }
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        if cx.sys.recording().is_some() {
            return;
        }
        m.item(cx.s.record, 'N', 2);
        if cx.sys.takes() > 0 {
            m.group().item(cx.s.play, 'P', 0).item(cx.s.delete, 'T', 1);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let i = self.list.sel();
        match m {
            Message::Command(0) => return play_take(cx, i),
            Message::Command(1) if cx.sys.take(i).is_some() => {
                let id = cx.sys.trash_take(i);
                cx.toast_file(cx.s.take_deleted, id);
            }
            Message::Command(2) => _ = record(cx),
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
