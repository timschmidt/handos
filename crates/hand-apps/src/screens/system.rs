//! App switcher `80`, power menu `82`, first start `11`, and `14-crash`.

use super::Id;
use super::launcher;
use super::parts::choose;
use crate::screen::{Cx, Message, Nav, Question, Resume, Screen};
use crate::services::{Action, Damage, Feature, LockStyle, MODEL_4G, MODEL_AUDIO, Part, Pref, Request};
use crate::strings::Strings;
use crate::zones::Place;
use hand_ui::font::{HEAD, SMALL, SMALL_BOLD, TERM6, UI, UI_BOLD};
use hand_ui::tokens::layout::{ROW, TITLE_BAR};
use hand_ui::{BAR_TOP, Button, Dialog, Edit, Ink, Key, Rect, Row, SCREEN, Str, Ui, draw_option, icons, text};

/// The last six apps. The one that is open is not listed: Enter goes to the
/// one before it.
#[derive(Default)]
pub struct Switcher;

impl Screen for Switcher {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        const ROW: i32 = 40;
        let shown = || cx.recent.iter().enumerate().filter(|(_, r)| Some(r.app) != cx.app);
        let last = shown().count() as i32 * ROW;
        let h = last + ROW;
        let page = Rect::new(0, TITLE_BAR, SCREEN.w, SCREEN.h - TITLE_BAR);
        ui.c.fade(page);
        ui.c.fill(Rect::new(0, TITLE_BAR, SCREEN.w, h), Ink::White);
        let mut nav = Nav::Stay;
        for (k, (i, r)) in shown().enumerate() {
            let y = TITLE_BAR + k as i32 * ROW;
            if k == 0 {
                ui.autofocus();
            }
            let hit = ui.target_in(Rect::new(0, y, SCREEN.w, ROW), Rect::new(0, y, SCREEN.w, ROW));
            let ink = if hit.lit { Ink::White } else { Ink::Black };
            if hit.lit {
                ui.c.fill(Rect::new(0, y, SCREEN.w, ROW), Ink::Black);
            }
            launcher::draw_icon(&mut ui.c, cx, r.app, 8, y + 4, ink);
            let two = !r.place.is_empty();
            let name = launcher::name(cx, r.app);
            let (first, second) = ui.c.two_lines(Rect::new(0, y, SCREEN.w, ROW), (9, 24));
            ui.c.label(50, if two { first } else { y + 15 }, 182, &name, &UI_BOLD, ink);
            ui.c.label(50, second, 182, &r.place, &SMALL, ink);
            if k > 0 {
                ui.c.dots(8, y + ROW - 1, 224, Ink::Black);
            }
            if hit.clicked {
                nav = Nav::Switch(i);
            }
        }
        // The way out by finger: the key for it is `⌫`, held.
        let home = Rect::new(0, TITLE_BAR + last, SCREEN.w, ROW);
        if last == 0 {
            ui.autofocus();
        }
        let hit = ui.target_in(home, home);
        let ink = if hit.lit { Ink::White } else { Ink::Black };
        if hit.lit {
            ui.c.fill(home, Ink::Black);
        }
        ui.c.image(8, home.y + 4, &icons::APP_APPS, ink);
        ui.c.label(50, home.y + 15, 182, cx.s.home_word, &UI_BOLD, ink);
        if hit.clicked {
            return Nav::Home;
        }
        ui.c.fill(Rect::new(0, TITLE_BAR + h, SCREEN.w, 2), Ink::Black);
        if nav == Nav::Stay && (ui.key(Key::Backspace) || ui.touched(SCREEN).clicked) {
            return Nav::Back;
        }
        nav
    }

    fn is_sheet(&self) -> bool {
        true
    }
}

/// Holding the side key. A list, so that a slip does nothing. Installing needs
/// a computer, so it is offered only while USB is plugged in.
#[derive(Default)]
pub struct PowerMenu;

impl Screen for PowerMenu {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let on_usb = cx.sys.on_usb();
        let mut picked = None;
        // Without a deeper sleep the first one only locks.
        let first = if cx.sys.built(Feature::Act(Action::Sleep)) { s.power_choices[0] } else { s.only_lock };
        let there = [true, true, cx.sys.built(Feature::Act(Action::SwitchOff)), on_usb];
        let last = there.iter().rposition(|t| *t).unwrap_or(0);
        let rows = there.iter().filter(|t| **t).count() as i32;
        let d = Dialog { head: s.power, room: rows * 36, ..Dialog::default() };
        let cancel = ui.dialog(&d, &[Button::new(s.cancel).enter()], |ui, r| {
            let pictures = [&icons::LOCK, &icons::REPEAT, &icons::CLOSE, &icons::REPEAT];
            let choices = s.power_choices.iter().zip(pictures).enumerate().filter(|(i, _)| there[*i]);
            for ((i, ((a, b), im)), row) in choices.zip(0..) {
                let (a, b) = match i {
                    0 => first,
                    // It could not notice the plug being pulled.
                    2 if on_usb => (*a, s.unplug_first),
                    _ => (*a, *b),
                };
                let y = r.y - 5 + row * 36;
                let row = Rect::new(r.x + 3, y - 1, r.w - 6, 36);
                let hit = ui.target_in(row, row);
                let ink = if hit.lit { Ink::White } else { Ink::Black };
                if hit.lit {
                    ui.c.fill(row, Ink::Black);
                }
                ui.c.image(r.x + 14, y + 10, im, ink);
                ui.c.label(r.x + 40, y + 6, 232 - (r.x + 40), a, &UI_BOLD, ink);
                ui.c.label(r.x + 40, y + 21, 232 - (r.x + 40), b, &SMALL, ink);
                if i < last {
                    ui.c.dots(r.x + 12, y + 35, r.w - 24, Ink::Black);
                }
                if hit.clicked {
                    picked = Some(i);
                }
            }
        });
        match picked {
            Some(0) => {
                if cx.sys.built(Feature::Act(Action::Sleep)) {
                    cx.sys.act(Action::Sleep);
                }
                cx.lock();
            }
            Some(1) => cx.sys.act(Action::Restart),
            Some(2) => {
                if !on_usb {
                    let (head, body) = (s.ask_off, s.off_note.into());
                    cx.ask(Question { head, body, yes: s.switch_off, ..Question::default() });
                }
                return Nav::Stay;
            }
            Some(_) => cx.sys.act(Action::Install),
            None if cancel.is_some() || ui.key(Key::Backspace) => {}
            None => return Nav::Stay,
        }
        Nav::Back
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Confirmed(_) => {
                cx.sys.act(Action::SwitchOff);
                Nav::Back
            }
            _ => Nav::Stay,
        }
    }

    fn is_sheet(&self) -> bool {
        true
    }
}

const ZONE: usize = 1;
const REGION: usize = 2;
const NAME: usize = 3;
const MODEL: usize = 4;
pub(super) const PIN: usize = 5;

/// Six steps, or four without a radio that sends. All of them can be skipped but the radio region: without it
/// LoRa stays silent.
#[derive(Default)]
pub struct Setup {
    step: usize,
    /// The answers about units, the region and the model. The last two start
    /// without one: nobody shall transmit, or drive the pins of a modem, by
    /// pressing Next too often.
    picked: [Option<usize>; 3],
    /// The framed one of the present step.
    at: usize,
    name: Str<32>,
    pin: Str<8>,
    edit: Edit,
}

impl Drop for Setup {
    fn drop(&mut self) {
        self.pin.wipe();
    }
}

impl Setup {
    /// Where the answer of a step that shows its choices is, and these.
    fn choices(step: usize, s: &'static Strings) -> Option<(usize, &'static [(&'static str, &'static str)])> {
        match step {
            0 => Some((0, &s.setup_units)),
            REGION => Some((1, &s.setup_regions)),
            MODEL => Some((2, &s.setup_models)),
            _ => None,
        }
    }

    /// The region and the name are for a radio that sends: without one nobody
    /// is asked for them.
    fn is_asked(step: usize, cx: &Cx<'_>) -> bool {
        !matches!(step, REGION | NAME) || cx.sys.built(Feature::Pref(Pref::Region))
    }

    fn picked(&self, s: &'static Strings) -> Option<Option<usize>> {
        self.picked.get(Self::choices(self.step, s)?.0).copied()
    }

    /// What is framed when a step begins. Enter twice without reading must not
    /// say that there is a converter.
    fn first(&self, s: &'static Strings) -> usize {
        let last = if self.step == MODEL { s.setup_models.len() - 1 } else { 0 };
        self.picked(s).flatten().unwrap_or(last)
    }

    fn store(&mut self, cx: &mut Cx<'_>) {
        let picked = self.picked(cx.s).flatten().unwrap_or(0) as i32;
        match self.step {
            0 => {
                cx.sys.set_pref(Pref::Hours24, i32::from(picked < 2));
                cx.sys.set_pref(Pref::WeekStart, i32::from(picked >= 2));
                cx.sys.set_pref(Pref::Units, [0, 1, 2, 0].get(picked as usize).copied().unwrap_or(0));
            }
            // Its own page has stored it.
            ZONE => {}
            REGION => cx.sys.set_pref(Pref::Region, picked),
            NAME => cx.sys.set_mesh_name(&self.name),
            // In the order of the setting, but for the first there.
            MODEL => {
                cx.sys.set_pref(Pref::Model, [MODEL_AUDIO, MODEL_4G, 0].get(picked as usize).copied().unwrap_or(0))
            }
            _ if self.pin.len() >= 4 => cx.sys.set_code("", LockStyle::Pin, &self.pin, true),
            _ => {}
        }
    }
}

impl Screen for Setup {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.step = arg as usize;
        self.picked = [Some(0), None, None];
        self.name = cx.sys.mesh_name();
        self.edit = Edit::at_end(&self.name);
        self.at = self.first(cx.s);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let (head, body) = s.setup.get(self.step).copied().unwrap_or_default();
        ui.c.image(8, 10, &icons::HAND_32, Ink::Black);
        ui.c.text(48, 14, head, &HEAD, Ink::Black);
        let count = |to: usize| (0..=to).filter(|i| Self::is_asked(*i, cx)).count();
        let place: Str<24> = text!("{} {} {} {}", s.step, count(self.step), s.of, count(PIN));
        ui.c.label(48, 34, 184, &place, &SMALL, Ink::Black);
        ui.c.fill(Rect::new(0, 50, SCREEN.w, 2), Ink::Black);
        let y = ui.c.prose((8, 62), 224, 16, body, &UI, Ink::Black, if self.step == 0 { 200 } else { 110 });
        let mut nav = Nav::Stay;
        if let Some((i, options)) = Self::choices(self.step, s)
            && let Some(picked) = self.picked.get_mut(i)
        {
            // Enter picks the framed one; when it is picked, Enter goes on.
            if ui.key(Key::Up) {
                self.at = self.at.saturating_sub(1);
            } else if ui.key(Key::Down) {
                self.at = (self.at + 1).min(options.len() - 1);
            }
            if *picked != Some(self.at) && (ui.key(Key::Enter) || ui.key(Key::Char(' '))) {
                *picked = Some(self.at);
            }
            for (i, (a, b)) in options.iter().enumerate() {
                let r = Rect::new(6, y.max(108) + 4 + i as i32 * 38, 228, 36);
                if ui.touched(r).clicked {
                    (*picked, self.at) = (Some(i), i);
                }
                let framed = self.at == i && ui.focus_shown();
                draw_option(&mut ui.c, r, a, b, *picked == Some(i), framed);
            }
        } else if self.step == ZONE {
            let place = Place::chosen(cx.sys.pref(Pref::Zone));
            let (city, hours) = place.map_or((s.not_set.into(), Str::new()), |p| (p.city(), p.hours(s.summer)));
            let row = Row::new(&city).second(place.map_or(s.zone_none, Place::country)).corner(&hours).bold();
            if place.is_none() {
                // Then Enter goes there, and not on.
                ui.autofocus();
            }
            if ui.row(Rect::new(0, y + 6, SCREEN.w, ROW), &row).clicked {
                nav = Nav::Go(Id::Zone, 0);
            }
        } else if self.step == NAME {
            ui.autofocus().field(Rect::new(8, y + 6, 224, 26), &mut self.edit, &mut self.name, "");
        } else {
            ui.autofocus().secret_number_field(Rect::new(8, y + 6, 224, 26), &mut self.edit, &mut self.pin, "");
        }

        let mut bar = ui.bar();
        let back = self.step > 0 && bar.left(s.back);
        // Where there is nothing to go back to.
        let language = s.language[0].options();
        let now = cx.sys.pref(Pref::Language) as usize;
        if self.step == 0 && bar.left(language.get(now).copied().unwrap_or("")) {
            choose(cx, 0, language, Some(now));
        }
        let mut next = Button::new(if self.step == PIN { s.done } else { s.next }).width(64);
        if self.picked(s).is_none_or(|p| p.is_some()) {
            next = next.enter();
        } else {
            next = next.disabled(head);
        }
        let next = bar.right(next);
        let skip = self.step != REGION && bar.right(s.skip);
        if next && self.step == PIN && self.pin.len() < 4 {
            // Its owner would believe that the device has one. Without goes by Skip.
            cx.toast(s.pin_too_short);
            return Nav::Stay;
        }
        if next {
            self.store(cx);
        }
        if back {
            self.step = (0..self.step).rev().find(|i| Self::is_asked(*i, cx)).unwrap_or(0);
        } else if next || skip {
            if self.step == PIN {
                if next && self.pin.len() >= 4 {
                    return Nav::Replace(Id::Recovery, super::pin::FIRST);
                }
                return Nav::Replace(Id::Launcher, 0);
            }
            self.step = (self.step + 1..PIN).find(|i| Self::is_asked(*i, cx)).unwrap_or(PIN);
        } else {
            return nav;
        }
        self.at = self.first(s);
        self.edit = Edit::at_end(if self.step == NAME { &self.name } else { &self.pin });
        ui.refocus();
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if let Message::Chosen(v) = m {
            cx.sys.set_pref(Pref::Language, v.into());
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        Resume([self.step as u32, 0, 0, 0, 0, 0])
    }

    /// Back from the page of the time zone.
    fn restore(&mut self, cx: &mut Cx<'_>, r: &Resume) {
        self.step = r.0[0] as usize;
        self.at = self.first(cx.s);
    }

    fn is_alone(&self) -> bool {
        true
    }
}

/// One app stopped; the system did not.
#[derive(Default)]
pub struct Crash;

impl Screen for Crash {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let Some(info) = cx.sys.crash() else { return Nav::Home };
        let app = launcher::name(cx, info.app);
        let of_app = info.damage != Damage::NoStore;
        let mut body: Str<160> = s.no_store_why.into();
        if of_app {
            ui.title(&text!("{app} {}", s.stopped) as &Str<48>);
            launcher::draw_icon(&mut ui.c, cx, info.app, 10, 34, Ink::Black);
            let [before, after] = if info.damage == Damage::Restarted { s.restarted } else { s.crashed };
            let sep = if info.saved.is_empty() { "" } else { " " };
            body = text!("{before}{app}{after}{sep}{}", info.saved);
        } else {
            ui.title(s.no_store);
            ui.c.image(10, 34, &icons::APP_FILES, Ink::Black);
        }
        ui.c.prose((52, 36), 180, 16, &body, &UI, Ink::Black, 95);
        ui.c.hline(0, 96, SCREEN.w);
        ui.c.label(8, 104, 224, s.for_report, &SMALL_BOLD, Ink::Black);
        let large = ui.c.is_large();
        let (lead, low) = if large { (16, 4) } else { (14, 0) };
        for (i, line) in info.lines.iter().enumerate() {
            ui.c.label(8, 122 + i as i32 * lead, 224, line, &TERM6, Ink::Black);
        }
        ui.c.prose((8, 218 + low), 224, 13, s.report_note, &SMALL, Ink::Black, BAR_TOP - 3);
        let mut bar = ui.bar();
        if of_app && bar.left(Button::new(s.reopen).enter()) {
            return launcher::screen(info.app).map_or(Nav::Home, |(id, arg)| Nav::Replace(id, arg));
        }
        let home = Button::new(s.home_word);
        if bar.left(if of_app { home } else { home.enter() }) {
            return Nav::Home;
        }
        if cx.sys.built(Feature::Request(Request::SaveCrash)) {
            let save = Button::new(s.save_to_card);
            let save = if cx.sys.has(Part::Card) { save } else { save.disabled(s.free_of[1]) };
            // Whether it worked is said once it is written.
            if bar.right(save) {
                cx.sys.request(Request::SaveCrash);
            }
        }
        Nav::Stay
    }
}
