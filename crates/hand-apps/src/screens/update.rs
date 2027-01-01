//! `92-updates`: the page of the settings about updates from the card.

use super::settings::head;
use crate::screen::{Cx, Question};
use crate::services::{Action, Age, Feature, Info, Offer, Part, Pref, Request, Shows, UpdateState};
use crate::strings::size;
use hand_ui::font::{HEAD, SMALL, UI};
use hand_ui::tokens::layout::ROW;
use hand_ui::{BAR_TOP, Button, Ink, Rect, Row, SCREEN, Str, Ui, draw_progress, icons, text};

/// The id of its question.
pub const INSTALL: u32 = 2;

fn line(cx: &Cx<'_>, state: &UpdateState) -> Str<48> {
    let i = match state {
        UpdateState::Rest if !cx.sys.info(Info::UpdateState).is_empty() => return cx.sys.info(Info::UpdateState),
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
    };
    cx.s.update_states[i].into()
}

/// `build` becomes the one that the owner is asked about.
pub fn view(ui: &mut Ui<'_>, cx: &mut Cx<'_>, build: &mut u32) {
    let s = cx.s;
    let state = cx.sys.update_state();
    head(ui, cx, &line(cx, &state));
    // `then` comes below it.
    let say = |ui: &mut Ui<'_>, y: i32, words: &str, then: &str| {
        let below = if then.is_empty() { 0 } else { 8 + 16 * UI.lines(then, 224).count() as i32 };
        ui.c.prose((8, y), 224, 16, words, &UI, Ink::Black, BAR_TOP - 3 - below) + 8
    };
    let name = |v: &str| -> Str<64> { text!("{} {v}", s.home) };
    let mut again = true;
    match state {
        UpdateState::NoKey => {
            let y = say(ui, 86, s.update_no_key, s.update_by_usb);
            say(ui, y, s.update_by_usb, "");
            // Nothing is offered that it cannot do.
            _ = ui.bar();
            return;
        }
        UpdateState::Rest | UpdateState::Looking | UpdateState::Nothing => rows(ui, cx),
        UpdateState::Found(o) => {
            found(ui, cx, &o, build);
            return;
        }
        UpdateState::Installing(o, done) => {
            ui.c.text(8, 84, &name(&o.version), &HEAD, Ink::Black);
            draw_progress(&mut ui.c, Rect::new(8, 110, 180, 11), done.into(), 1000);
            ui.c.label_right(232, 109, 224, &text!("{} %", done / 10) as &Str<8>, &UI, Ink::Black);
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
            say(ui, 108, s.update_waits, "");
        }
    }
    if again && ui.bar().left(look(cx, &state).enter()) {
        cx.sys.request(Request::LookForUpdate);
    }
}

fn look(cx: &Cx<'_>, state: &UpdateState) -> Button<'static> {
    let b = Button::new(cx.s.look_now);
    match state {
        UpdateState::Looking => b.disabled(cx.s.working),
        _ if !cx.sys.has(Part::Card) => b.disabled(cx.s.free_of[1]),
        _ => b,
    }
}

/// What can be chosen, as far as it is there, and where the file goes.
fn rows(ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
    let s = cx.s;
    let mut y = 77;
    for (i, p) in [Pref::LookForUpdates, Pref::EarlyVersions].into_iter().enumerate() {
        if !cx.sys.built(Feature::Pref(p)) {
            continue;
        }
        let on = cx.sys.pref(p) != 0;
        let r = Rect::new(0, y, SCREEN.w, ROW);
        if ui.row(r, &Row::new(s.updates[i].name).second(s.updates[i].note).toggle(on)).clicked {
            cx.sys.set_pref(p, i32::from(!on));
        }
        y += ROW;
    }
    let old = cx.sys.info(Info::OldVersion);
    if !old.is_empty() {
        let name: Str<48> = text!("{} {old}", s.updates[2].name);
        let r = Rect::new(0, y, SCREEN.w, ROW);
        if ui.row(r, &Row::new(&name).second(s.updates[2].note).chevron()).clicked {
            cx.sys.request(Request::OldVersion);
        }
        y += ROW;
    }
    ui.c.prose((8, y + 9), 224, 16, s.update_where, &UI, Ink::Black, BAR_TOP - 3);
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
