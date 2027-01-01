//! `92-updates`: the page of the settings about updates, from the card and from
//! the network.

use super::settings::head;
use crate::screen::{Cx, Question};
use crate::services::{Action, Age, Feature, Fresh, LOOKS, Offer, Part, Pref, Request, Shows, UpdateState};
use crate::strings::size;
use hand_ui::font::{HEAD, SMALL, UI};
use hand_ui::tokens::layout::ROW;
use hand_ui::{BAR_TOP, Button, Ink, Rect, Row, SCREEN, Str, Ui, draw_progress, icons, text};

/// The ids of its questions.
pub const INSTALL: u32 = 2;
pub const BACK: u32 = 99;

fn line(cx: &Cx<'_>, state: &UpdateState) -> &'static str {
    let i = match state {
        UpdateState::NoKey => 0,
        UpdateState::Rest => 1,
        UpdateState::Looking => 2,
        UpdateState::Nothing => 3,
        UpdateState::Found(_) => 4,
        UpdateState::Installing(..) => 5,
        UpdateState::Failed(..) => 6,
        UpdateState::Restart(_) => 7,
        UpdateState::Done(_) => 8,
        UpdateState::AppsWait(_) => 9,
        UpdateState::Newest => 10,
        UpdateState::Unreached(_) => 11,
        UpdateState::Online(_) => 12,
        UpdateState::Loading(..) => 13,
    };
    cx.s.update_states[i]
}

/// `build` becomes the one that the owner is asked about.
pub fn view(ui: &mut Ui<'_>, cx: &mut Cx<'_>, build: &mut u32) {
    let s = cx.s;
    let state = cx.sys.update_state();
    head(ui, cx, line(cx, &state));
    // `then` comes below it.
    let say = |ui: &mut Ui<'_>, y: i32, words: &str, then: &str| {
        let below = if then.is_empty() { 0 } else { 8 + 16 * UI.lines(then, 224).count() as i32 };
        ui.c.prose((8, y), 224, 16, words, &UI, Ink::Black, BAR_TOP - 3 - below) + 8
    };
    let name = |v: &str| -> Str<64> { text!("{} {v}", s.home) };
    let from = if is_online(cx) { s.update_asks } else { s.update_where };
    let mut again = true;
    match state {
        UpdateState::NoKey => {
            let y = say(ui, 86, s.update_no_key, s.update_by_usb);
            say(ui, y, s.update_by_usb, "");
            // Nothing is offered that it cannot do.
            _ = ui.bar();
            return;
        }
        UpdateState::Nothing => rows(ui, cx, "", s.update_where),
        UpdateState::Rest | UpdateState::Looking | UpdateState::Newest => rows(ui, cx, "", from),
        UpdateState::Unreached(why) => rows(ui, cx, why, from),
        UpdateState::Online(f) => {
            fresh(ui, cx, &f);
            return;
        }
        UpdateState::Loading(f, done) => {
            ui.c.text(8, 84, &name(&f.version), &HEAD, Ink::Black);
            progress(ui, done);
            say(ui, 132, s.update_loads, "");
            if ui.bar().left(s.cancel) {
                cx.sys.request(Request::StopUpdate);
            }
            return;
        }
        UpdateState::Found(o) => {
            found(ui, cx, &o, build);
            return;
        }
        UpdateState::Installing(o, done) => {
            ui.c.text(8, 84, &name(&o.version), &HEAD, Ink::Black);
            progress(ui, done);
            say(ui, 132, s.update_going[usize::from(o.shows == Shows::Apps)], "");
            _ = ui.bar();
            return;
        }
        UpdateState::Failed(why, apps_wait) => {
            let y = say(ui, 86, why, if apps_wait { s.update_waits } else { "" });
            if apps_wait {
                say(ui, y, s.update_waits, "");
            }
        }
        UpdateState::Restart(v) => {
            ui.c.text(8, 84, &name(&v), &HEAD, Ink::Black);
            say(ui, 108, s.update_restart, "");
            if ui.bar().left(Button::new(s.restart).enter()) {
                cx.sys.act(Action::Restart);
            }
            again = false;
        }
        UpdateState::Done(v) => {
            ui.c.text(8, 84, &name(&v), &HEAD, Ink::Black);
            say(ui, 108, s.update_done, "");
        }
        UpdateState::AppsWait(v) => {
            ui.c.text(8, 84, &name(&v), &HEAD, Ink::Black);
            let y = say(ui, 108, s.update_waits, "");
            back(ui, cx, y);
        }
    }
    if again && ui.bar().left(look(cx, &state).enter()) {
        cx.sys.request(Request::LookForUpdate);
    }
}

fn progress(ui: &mut Ui<'_>, done: u16) {
    draw_progress(&mut ui.c, Rect::new(8, 110, 180, 11), done.into(), 1000);
    ui.c.label_right(232, 109, 42, &text!("{} %", done / 10) as &Str<8>, &UI, Ink::Black);
}

/// Whether the network can be asked as well.
fn is_online(cx: &Cx<'_>) -> bool {
    cx.sys.built(Feature::Pref(Pref::LookForUpdates))
}

fn look(cx: &Cx<'_>, state: &UpdateState) -> Button<'static> {
    let b = Button::new(cx.s.look_now);
    match state {
        UpdateState::Looking => b.disabled(cx.s.working),
        _ if !cx.sys.has(Part::Card) && !is_online(cx) => b.disabled(cx.s.free_of[1]),
        _ => b,
    }
}

/// What can be chosen, as far as it is there, and where a new version comes
/// `from`; and `why` it could not be asked there.
fn rows(ui: &mut Ui<'_>, cx: &mut Cx<'_>, why: &str, from: &str) {
    let s = cx.s;
    let mut y = 77;
    for (i, (p, yes)) in [(Pref::LookForUpdates, LOOKS), (Pref::EarlyVersions, 1)].into_iter().enumerate() {
        if !cx.sys.built(Feature::Pref(p)) {
            continue;
        }
        let on = cx.sys.pref(p) == yes;
        let r = Rect::new(0, y, SCREEN.w, ROW);
        if ui.row(r, &Row::new(s.updates[i].name).second(s.updates[i].note).toggle(on)).clicked {
            cx.sys.set_pref(p, if on { 0 } else { yes });
        }
        y += ROW;
    }
    y = back(ui, cx, y) + 9;
    if !why.is_empty() {
        y = ui.c.prose((8, y), 224, 16, why, &UI, Ink::Black, BAR_TOP - 52) + 4;
    }
    ui.c.prose((8, y), 224, 16, from, &UI, Ink::Black, BAR_TOP - 3);
}

/// The version before this one, if it is still there. Returns where it ends.
fn back(ui: &mut Ui<'_>, cx: &mut Cx<'_>, y: i32) -> i32 {
    let s = cx.s;
    if let Some(old) = cx.sys.old_version() {
        let name: Str<64> = text!("{} {}", s.updates[2].name, old.version);
        let r = Rect::new(0, y, SCREEN.w, ROW);
        if ui.row(r, &Row::new(&name).second(s.updates[2].note).chevron()).clicked {
            let rests = if old.apps_rest { s.update_apps_rest } else { "" };
            let body = text!("{} {}. {} {rests}", s.home, old.version, s.update_older);
            cx.ask(Question { id: BACK, head: s.go_back_ask, body, icon: Some(&icons::ALERT), yes: s.go_back });
        }
        return y + ROW;
    }
    y
}

/// The notes may be as long as `hand_update::NOTES_MAX`.
fn fresh(ui: &mut Ui<'_>, cx: &mut Cx<'_>, f: &Fresh) {
    let s = cx.s;
    ui.c.text(8, 84, &text!("{} {}", s.home, f.version) as &Str<64>, &HEAD, Ink::Black);
    let about: Str<64> = text!("{} · {}", s.update_ages[Age::Newer as usize], size(u64::from(f.kb) * 1000));
    ui.c.label(8, 105, 224, &about, &SMALL, Ink::Black);
    let notes = cx.sys.update_notes();
    // As large as they fit above the bar.
    let place = Rect::new(0, 120, SCREEN.w, 164);
    let is_short = UI.lines(notes, 224).count() <= 10;
    let (font, lead) = if is_short { (&UI, 16) } else { (&SMALL, 13) };
    ui.c.clipped(place, |c| c.paragraph(8, 122, 224, lead, notes, font, Ink::Black));
    let load = Button::new(s.load_update);
    let load = if cx.sys.has(Part::Card) { load.enter() } else { load.disabled(s.free_of[1]) };
    let mut bar = ui.bar();
    if bar.left(load) {
        cx.sys.request(Request::LoadUpdate);
    }
    if bar.right(s.look_now) {
        cx.sys.request(Request::LookForUpdate);
    }
}

fn found(ui: &mut Ui<'_>, cx: &mut Cx<'_>, o: &Offer, build: &mut u32) {
    let s = cx.s;
    ui.c.text(8, 84, &text!("{} {}", s.home, o.version) as &Str<64>, &HEAD, Ink::Black);
    let about: Str<64> = text!("{} · {}", s.update_ages[o.age as usize], size(u64::from(o.kb) * 1000));
    ui.c.label(8, 105, 224, &about, &SMALL, Ink::Black);
    let mut y = 122;
    let warnings = [(o.age == Age::Older, s.update_older), (o.apps_rest, s.update_apps_rest)];
    for (_, words) in warnings.into_iter().filter(|w| w.0) {
        ui.c.image(8, y, &icons::ALERT, Ink::Black);
        y = ui.c.prose((32, y), 200, 16, words, &UI, Ink::Black, 200).max(y + 18) + 6;
    }
    ui.c.prose((8, y), 224, 16, s.update_shows[o.shows as usize], &UI, Ink::Black, BAR_TOP - 3);
    let mut bar = ui.bar();
    if bar.left(Button::new(s.install_update).enter()) {
        *build = o.build;
        let head = if o.age == Age::Older { s.update_ask_older } else { s.update_ask };
        let body = text!("{} {}. {}", s.home, o.version, s.update_going[usize::from(o.shows == Shows::Apps)]);
        cx.ask(Question { id: INSTALL, head, body, icon: Some(&icons::ALERT), yes: s.install_update });
    }
    if bar.right(s.look_now) {
        cx.sys.request(Request::LookForUpdate);
    }
}
