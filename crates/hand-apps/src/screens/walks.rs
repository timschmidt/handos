//! `44b-map-places`, `44c-map-tracks` and `44d-map-track`: what the owner has
//! kept, all of it on the card.

use super::Id;
use super::maps::{Window, draw_numbers, draw_pin, position};
use super::mesh::{compass, distance};
use super::parts::{Chosen, over};
use super::pictures::ASKED;
use super::rename::{self, What};
use crate::screen::{Cx, Gone, Message, Nav, Resume, Screen};
use crate::services::{DateTime, Fix, Listing, Moment, Pin, Saving, World};
use crate::strings::size;
use hand_map::geo::{bearing, distance_mm};
use hand_ui::font::{SMALL_BOLD, UI};
use hand_ui::{Button, CONTENT, Ink, ListEvent, ListState, Menu, Rect, Row, Str, Ui, icons, text};

/// Argument: 0 for the places, 1 for the tracks.
#[derive(Default)]
pub struct MapPlaces {
    tab: usize,
    lists: [ListState; 2],
    /// Of the tracks.
    chosen: Chosen<(Str<48>, Moment)>,
}

/// By which a track is known again.
fn name(cx: &Cx<'_>, i: usize) -> Option<(Str<48>, Moment)> {
    cx.sys.track_file(i).map(|t| (t.name, t.at))
}

const ROW: i32 = 36;
const NEW: u16 = 0;
const RENAME: u16 = 1;
const DELETE: u16 = 2;

/// "2.4 km NE"
fn way_to(cx: &Cx<'_>, f: &Fix, p: &Pin) -> Str<32> {
    let to = p.at.lat_lon();
    let metres = (distance_mm(f.at, to) / 1000) as u32;
    text!("{} {}", distance(cx, metres), cx.s.compass[compass(bearing(f.at, to) / 100)])
}

impl MapPlaces {
    fn count(&self, cx: &Cx<'_>) -> usize {
        if self.tab == 0 {
            (0..).take_while(|i| cx.sys.my_place(*i).is_some()).count()
        } else {
            (0..).take_while(|i| cx.sys.track_file(*i).is_some()).count()
        }
    }

    /// Here, or in the middle of the map.
    fn new_place(cx: &mut Cx<'_>) -> Nav {
        if let Some(f) = cx.sys.fix() {
            let zoom = cx.sys.map_place().1;
            cx.sys.set_map_place(World::new(f.at), zoom);
        }
        What::Place(rename::NEW_PLACE).ask()
    }

    fn delete(&mut self, cx: &mut Cx<'_>) {
        let i = self.lists[self.tab].sel();
        if self.count(cx) == 0 {
            return;
        }
        if self.tab == 1 {
            let id = cx.sys.trash_track(i);
            cx.toast_file(cx.s.track_deleted, id);
        } else if cx.sys.trash_place(i) {
            cx.toast_undo(cx.s.place_deleted, Gone::Place);
        } else {
            cx.toast(cx.s.places_foreign);
        }
    }

    fn nothing(&self, ui: &mut Ui<'_>, cx: &Cx<'_>) {
        let s = cx.s;
        let (head, why) = match (self.tab, cx.sys.track_list()) {
            (_, Listing::NoCard) => (s.no_card, s.no_card_walks),
            (0, _) => (s.no_places, s.no_places_why),
            (_, Listing::Looking(_)) => (s.reading, ""),
            _ => (s.no_tracks, s.no_tracks_why),
        };
        ui.empty(&icons::APP_MAPS, head, why, None);
    }
}

impl Screen for MapPlaces {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.tab = (arg as usize).min(1);
        cx.sys.look_for_tracks();
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.my_places);
        cx.sys.look_for_tracks();
        let saving = match cx.sys.track_saving() {
            Saving::Done => "",
            Saving::Writing => s.track_writing,
            Saving::NoCard => s.track_waits,
            Saving::Failed => s.track_failed,
        };
        let top = CONTENT.y + 26;
        let below = if saving.is_empty() { 0 } else { 20 };
        let area = Rect::new(0, top, CONTENT.w, CONTENT.bottom() - top - below);
        let count = self.count(cx);
        let mut event = None;
        if count == 0 {
            self.nothing(ui, cx);
        } else {
            let (fix, tab) = (cx.sys.fix(), self.tab);
            if tab == 1
                && let Some(i) = self.chosen.find(self.lists[1].sel(), count, |i| name(cx, i))
            {
                self.lists[1].follow(i);
            }
            event = ui.autofocus().list(area, ROW, count, &mut self.lists[tab], |c, r, i, on| {
                if tab == 0 {
                    let Some(p) = cx.sys.my_place(i) else { return };
                    let sub = fix.map_or_else(|| position(cx, p.at.lat_lon()), |f| way_to(cx, &f, &p));
                    hand_ui::draw_row(c, r, &Row::new(&p.name).second(&sub).icon(&icons::PIN), on);
                } else if let Some(t) = cx.sys.track_file(i) {
                    let year = DateTime::at(t.at).year;
                    let sub: Str<48> = text!("{} {year} · {}", s.day_month(t.at.day), size(t.bytes));
                    hand_ui::draw_row(c, r, &Row::new(&t.name).second(&sub).chevron(), on);
                }
            });
            self.chosen.note(name(cx, self.lists[1].sel()));
        }
        if ui.tabs(CONTENT.y, &s.place_tabs, &mut self.tab, area) {
            return Nav::Stay;
        }
        if !saving.is_empty() {
            ui.c.hline(0, area.bottom(), CONTENT.w);
            ui.c.label(8, area.bottom() + 6, 224, saving, &SMALL_BOLD, Ink::Black);
        }
        let mut bar = ui.bar();
        if self.tab == 0 && bar.left(s.new) {
            return Self::new_place(cx);
        }
        if bar.left(over(s, count, Button::only(&icons::TRASH, s.delete))) {
            self.delete(cx);
        }
        match event {
            Some(ListEvent::Open(i)) if self.tab == 1 => Nav::Go(Id::TrackShow, i as u32),
            Some(ListEvent::Open(i)) => {
                if let Some(p) = cx.sys.my_place(i) {
                    cx.sys.set_map_place(p.at, 15);
                }
                Nav::Back
            }
            _ => Nav::Stay,
        }
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let (s, any) = (cx.s, self.count(cx) > 0);
        if self.tab == 0 {
            m.item(s.save_place, 'N', NEW);
            if any {
                m.item(s.rename, 'E', RENAME);
            }
        }
        if any {
            m.item(s.delete, 'T', DELETE);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(NEW) => return Self::new_place(cx),
            Message::Command(RENAME) => return What::Place(self.lists[0].sel()).ask(),
            Message::Command(DELETE) => self.delete(cx),
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        super::parts::save_list(&self.lists[self.tab], self.tab as u32, 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        self.tab = (r.0[2] as usize).min(1);
        self.lists[self.tab] = super::parts::restore_list(r);
    }
}

/// A finished track. Argument: its place in the list, or [`ASKED`] for a file
/// that was opened in Files.
#[derive(Default)]
pub struct TrackShow {
    at: usize,
    chosen: Chosen<(Str<48>, Moment)>,
    w: Window,
    from_file: bool,
    /// The window has the whole track in it.
    fitted: bool,
}

const MAP: Rect = Rect::new(0, CONTENT.y, CONTENT.w, 146);

impl TrackShow {
    fn delete(&mut self, cx: &mut Cx<'_>) -> Nav {
        // The list may be another one by now.
        let count = (0..).take_while(|i| cx.sys.track_file(*i).is_some()).count();
        let at = self.chosen.find(self.at, count, |i| name(cx, i));
        let id = at.and_then(|i| cx.sys.trash_track(i));
        cx.toast_file(cx.s.track_deleted, id);
        if id.is_some() { Nav::Back } else { Nav::Stay }
    }
}

impl Screen for TrackShow {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.from_file = arg == ASKED;
        if self.from_file {
            return;
        }
        self.at = arg as usize;
        self.chosen.note(name(cx, self.at));
        cx.sys.open_track(self.at);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let Some(t) = cx.sys.track_shown() else { return Nav::Back };
        ui.title_back(s.track);
        match t.ready {
            Some(true) => {
                if !self.fitted {
                    (self.w, self.fitted) = (Window::around(t.from, t.to, MAP), true);
                }
                _ = self.w.input(ui, MAP);
                self.w.draw(ui, cx, MAP);
                self.w.draw_way(ui, MAP, |i| cx.sys.shown_point(i));
                let mut named = 0;
                while let Some(p) = cx.sys.shown_place(named) {
                    let (x, y) = self.w.point(MAP, p.at);
                    ui.clipped(MAP, |ui| draw_pin(&mut ui.c, x, y, &p.name));
                    named += 1;
                }
                // The day and the time, or what the owner has called it.
                ui.c.fill(Rect::new(0, MAP.y, SMALL_BOLD.width(&t.name) + 14, 17), Ink::White);
                ui.c.label(8, MAP.y + 5, 224, &t.name, &SMALL_BOLD, Ink::Black);
                // On the whole, with the pauses left out.
                let speed = (u64::from(t.trip.metres) * 36).checked_div(t.trip.seconds.into()).unwrap_or(0);
                draw_numbers(ui, cx, &t.trip, u16::try_from(speed).unwrap_or(u16::MAX), s.average);
                if t.places > 0 {
                    let [places, of] = s.track_places;
                    let all = usize::from(t.places);
                    let some: Str<16> = if named < all { text!("{named}{of}") } else { Str::new() };
                    let line: Str<32> = text!("{some}{all}{places}");
                    let w = SMALL_BOLD.width(&line) + 8;
                    ui.c.fill(Rect::new(CONTENT.w - w, MAP.y, w, 17), Ink::White);
                    ui.c.text_right(CONTENT.w - 4, MAP.y + 5, &line, &SMALL_BOLD, Ink::Black);
                }
            }
            state => {
                let why = if state.is_none() { s.reading } else { s.track_unreadable };
                ui.c.label_centre(120, 140, 232, why, &UI, Ink::Black);
            }
        }
        // One from Files is deleted there.
        let deletes = !self.from_file && ui.bar().left(Button::only(&icons::TRASH, s.delete));
        if deletes { self.delete(cx) } else { Nav::Stay }
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        if !self.from_file {
            m.item(cx.s.delete, 'T', DELETE);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if m == Message::Command(DELETE) { self.delete(cx) } else { Nav::Stay }
    }
}
