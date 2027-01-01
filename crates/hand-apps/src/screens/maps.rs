//! `40-map` to `44-map-areas`, and `19-no-card`.

use super::Id;
use super::mesh::compass;
use super::mesh::distance;
use super::messages::writable;
use super::parts::{choose, over};
use super::rename::{NEW_PLACE, What};
use crate::screen::{Cx, Message, Nav, Question, Resume, Screen};
use crate::services::MapPainter;
use crate::services::{
    AreaWish, Feature, Fix, LatLon, MapArea, MapView, Part, Pin, Pref, Radio, Satellite, Trip, TripKey, World,
};
use crate::strings::size;
use hand_map::geo::{Mgrs, Utm, distance_mm, scale_bar};
use hand_ui::font::{NUM26, SMALL, SMALL_BOLD, TERM6, UI, UI_BOLD};
use hand_ui::{
    BAR_TOP, Button, CONTENT, Canvas, Edit, Gesture, Ink, Input, Key, ListEvent, ListState, Menu, Point, Rect, Row,
    Str, Ui, draw_progress, draw_row, icons, text,
};

/// Zoom levels that a map can be drawn at; stored tiles are enlarged beyond
/// their own.
const ZOOMS: core::ops::RangeInclusive<u8> = 2..=18;
/// Further out, the owner's places have no names on the map.
const NAMES_FROM: u8 = 11;
/// Pixels that an arrow key moves the map by.
const STEP: i32 = 48;

/// A map's window on the world, and how fingers and keys move it.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Window {
    at: World,
    zoom: u8,
    /// The zoom when two fingers came down.
    pinch: Option<u8>,
}

impl Window {
    fn open(cx: &Cx<'_>) -> Self {
        let (at, zoom) = cx.sys.map_place();
        Self { at, zoom, pinch: None }
    }

    /// As near as shows all between two corners.
    pub(super) fn around(a: World, b: World, area: Rect) -> Self {
        let middle = World { x: a.x / 2 + b.x / 2, y: a.y / 2 + b.y / 2 };
        let fits = |z: &u8| {
            (b.x.saturating_sub(a.x) >> (24 - z)) < area.w as u32 - 24
                && (b.y.saturating_sub(a.y) >> (24 - z)) < area.h as u32 - 24
        };
        Self { at: middle, zoom: ZOOMS.rev().find(fits).unwrap_or(2), pinch: None }
    }

    fn view(&self, area: Rect) -> MapView {
        let (x, y) = self.at.pixel(self.zoom);
        MapView { zoom: self.zoom, x: x - area.w / 2, y: y - area.h / 2, w: area.w, h: area.h, large: false }
    }

    fn shift(&mut self, dx: i32, dy: i32) {
        let (x, y) = self.at.pixel(self.zoom);
        self.at = World::from_pixel(x - dx, y - dy, self.zoom);
    }

    /// After a move from `old`: beyond the edge of the maps at most a quarter
    /// of the screen can be seen. Who was further out can only come back.
    fn stay(&mut self, old: World, area: Rect, edges: (World, World)) {
        let (a, b) = edges;
        let one = |at: u32, old: u32, from: u32, long: u32, side: i32| {
            // All around the world there is no edge.
            if long > 0xff00_0000 {
                return at;
            }
            let middle = from.wrapping_add(long / 2);
            let off = |v: u32| i64::from(v.wrapping_sub(middle).cast_signed());
            let room = (i64::from(long / 2) - (i64::from(side / 4) << (24 - self.zoom.min(24)))).max(0);
            let to = off(at).clamp(off(old).min(-room), off(old).max(room));
            middle.wrapping_add(to as i32 as u32)
        };
        self.at.x = one(self.at.x, old.x, a.x, b.x.wrapping_sub(a.x), area.w);
        self.at.y = one(self.at.y, old.y, a.y, b.y.saturating_sub(a.y), area.h);
    }

    fn set_zoom(&mut self, z: i32) {
        self.zoom = z.clamp((*ZOOMS.start()).into(), (*ZOOMS.end()).into()) as u8;
    }

    /// Fingers and keys. True if the owner moved the map.
    pub(super) fn input(&mut self, ui: &mut Ui<'_>, area: Rect) -> bool {
        if let Some((dx, dy)) = ui.pulled(area, None) {
            self.shift(dx, dy);
            return true;
        }
        // It has no place, so it is no gesture in the area.
        if let Some(Input::Touch(Gesture::PinchEnd)) = ui.input() {
            self.pinch = None;
        }
        if let Some(Gesture::Pinch { dx, dy, scale, .. }) = ui.gesture(area) {
            ui.take();
            if !ui.is_calm() {
                self.shift(dx, dy);
            }
            // The fingers go twice as far apart for one level more.
            let from = i32::from(*self.pinch.get_or_insert(self.zoom));
            let steps = [(724, 2), (362, 1), (182, 0), (91, -1)];
            self.set_zoom(from + steps.iter().find(|s| scale >= s.0).map_or(-2, |s| s.1));
            return true;
        }
        let mut moved = false;
        for (k, dx, dy) in [(Key::Left, STEP, 0), (Key::Right, -STEP, 0), (Key::Up, 0, STEP), (Key::Down, 0, -STEP)] {
            if ui.key(k) {
                self.shift(dx, dy);
                moved = true;
            }
        }
        // Plus and minus stand on O and I.
        for (letter, sign, by) in [('o', '+', 1), ('i', '-', -1)] {
            if ui.key(Key::Char(letter)) || ui.key(Key::Char(sign)) {
                self.set_zoom(i32::from(self.zoom) + by);
            }
        }
        moved
    }

    /// Where a place is on the screen.
    pub(super) fn point(&self, area: Rect, p: World) -> (i32, i32) {
        let ((x, y), v) = (p.pixel(self.zoom), self.view(area));
        // The short way around the world.
        let round = 256i32 << self.zoom;
        let dx = (x - v.x + round / 2).rem_euclid(round) - round / 2;
        (area.x + dx, area.y + y - v.y)
    }

    pub(super) fn draw(&self, ui: &mut Ui<'_>, cx: &Cx<'_>, area: Rect) {
        if !ui.drawing() {
            return;
        }
        ui.clipped(area, |ui| {
            let c = &mut ui.c;
            let view = MapView { large: c.is_large(), ..self.view(area) };
            cx.sys.draw_map(&view, &mut |x, y, bits| c.bitmap(area.x + x, area.y + y, 8, bits));
        });
    }

    /// A line through these points.
    pub(super) fn draw_way(&self, ui: &mut Ui<'_>, area: Rect, point: impl Fn(usize) -> Option<World>) {
        if !ui.drawing() {
            return;
        }
        let near = Rect::new(area.x - 4, area.y - 4, area.w + 8, area.h + 8);
        ui.clipped(area, |ui| {
            for (t, ink) in [(5, Ink::White), (3, Ink::Black)] {
                let mut last: Option<(i32, i32)> = None;
                for p in (0..).map_while(&point) {
                    let p = self.point(area, p);
                    let Some(q) = last else {
                        last = Some(p);
                        continue;
                    };
                    if (p.0 - q.0).abs() + (p.1 - q.1).abs() < 3 {
                        continue;
                    }
                    let (x, y) = (p.0.min(q.0), p.1.min(q.1));
                    let around = Rect::new(x, y, (p.0 - q.0).abs() + 1, (p.1 - q.1).abs() + 1);
                    if !near.intersect(&around).is_empty() {
                        ui.c.line(q, p, t, ink);
                    }
                    last = Some(p);
                }
            }
        });
    }

    /// The track, and where we are.
    fn draw_us(&self, ui: &mut Ui<'_>, cx: &Cx<'_>, area: Rect) {
        self.draw_way(ui, area, |i| cx.sys.trip_point(i));
        if !ui.drawing() {
            return;
        }
        ui.clipped(area, |ui| {
            if let Some(f) = cx.sys.fix() {
                let (x, y) = self.point(area, World::new(f.at));
                draw_me(&mut ui.c, x, y, f.course);
            }
        });
    }
}

/// Draws the maps of programs in Rune, as this app would.
pub struct ForRune<'a, M: ?Sized>(pub &'a M);

impl<M: crate::services::Maps + ?Sized> MapPainter for ForRune<'_, M> {
    fn paint(&mut self, c: &mut Canvas<'_>, r: Rect, map: &hand_rune_abi::page::Map<'_>) {
        let sys = self.0;
        let world = |p: hand_rune_abi::page::Place| World::new(LatLon { lat: p.lat, lon: p.lon });
        // Where the program says, where we are, at its last pin, or where the
        // map was left.
        let (left, zoom) = sys.map_place();
        let here = sys.fix().map(|f| World::new(f.at));
        let at = map.middle.map(world).or(here).or_else(|| map.pins().last().map(|p| world(p.0))).unwrap_or(left);
        let mut w = Window { at, zoom, pinch: None };
        if map.zoom > 0 {
            w.set_zoom(map.zoom.into());
        }
        let view = MapView { large: c.is_large(), ..w.view(r) };
        sys.draw_map(&view, &mut |x, y, bits| c.bitmap(r.x + x, r.y + y, 8, bits));
        for (t, ink) in [(5, Ink::White), (3, Ink::Black)] {
            let mut last = None;
            for p in map.track().map(|p| w.point(r, world(p))) {
                if let Some(q) = last {
                    c.line(q, p, t, ink);
                }
                last = Some(p);
            }
        }
        for (p, name) in map.pins() {
            let (x, y) = w.point(r, world(p));
            draw_pin(c, x, y, name);
        }
        if let Some(f) = sys.fix() {
            let (x, y) = w.point(r, World::new(f.at));
            draw_me(c, x, y, f.course);
        }
        draw_credit(c, r, &sys.map_credit());
    }
}

/// Who made the map, in its right lower corner.
fn draw_credit(c: &mut Canvas<'_>, r: Rect, credit: &str) {
    let credit = credit.split([',', '(']).next().unwrap_or("").trim_end();
    let w = SMALL.width(credit) + 8;
    c.fill(Rect::new(r.right() - w, r.bottom() - 13, w, 13), Ink::White);
    c.label_right(r.right() - 4, r.bottom() - 10, r.right() - 4 - 8, credit, &SMALL, Ink::Black);
}

/// A dot, with a tip in the direction of movement.
fn draw_me(c: &mut Canvas<'_>, x: i32, y: i32, course: Option<u16>) {
    if let Some(deg) = course {
        let a = f32::from(deg).to_radians();
        let at =
            |r: f32, a: f32| (x + libm::roundf(r * libm::sinf(a)) as i32, y - libm::roundf(r * libm::cosf(a)) as i32);
        for (r, ink) in [(24.0, Ink::White), (21.0, Ink::Black)] {
            let (tip, l, r) = (at(r, a), at(r * 0.52, a + 1.0), at(r * 0.52, a - 1.0));
            c.quad([tip, l, r, r], ink);
        }
    }
    c.disc(Rect::new(x - 9, y - 9, 19, 19), Ink::White);
    c.ring(Rect::new(x - 9, y - 9, 19, 19), 1, Ink::Black);
    c.disc(Rect::new(x - 6, y - 6, 13, 13), Ink::Black);
}

pub(super) fn draw_pin(c: &mut Canvas<'_>, x: i32, y: i32, name: &str) {
    c.image(x - 8, y - 16, &icons::PIN, Ink::Black);
    let face = c.face(&SMALL_BOLD);
    let (name, _) = face.fit(name, 100);
    let w = face.width(name) + 6;
    c.card(Rect::new(x - w / 2, y + 1, w, 2 * face.cap - 1), 3, 1, Ink::Black, Ink::White);
    c.text_centre(x, y + 4, name, face, Ink::Black);
}

/// "200 m" over a line of that length.
fn draw_scale(c: &mut Canvas<'_>, w: &Window) {
    let (metres, px) = scale_bar(w.at.lat_lon().lat, w.zoom, 70);
    let (x, y, px) = (8, BAR_TOP - 24, px as i32);
    let s: Str<12> = if metres < 1000 { text!("{metres} m") } else { text!("{} km", metres / 1000) };
    c.fill(Rect::new(x - 3, y - 12, px.max(SMALL.width(&s)) + 8, 17), Ink::White);
    c.label(x, y - 9, 232 - x, &s, &SMALL, Ink::Black);
    c.fill(Rect::new(x, y + 2, px, 2), Ink::Black);
    c.fill(Rect::new(x, y - 1, 1, 4), Ink::Black);
    c.fill(Rect::new(x + px - 1, y - 1, 1, 4), Ink::Black);
}

/// "4.1", in the owner's unit; the unit's place in `Strings::speeds`.
fn speed(cx: &Cx<'_>, tenths: u16) -> (Str<8>, usize) {
    let miles = cx.sys.pref(Pref::Units) != 0;
    let v = if miles { (u32::from(tenths) * 621 + 500) / 1000 } else { tenths.into() };
    (text!("{}.{}", v / 10, v % 10), miles.into())
}

/// "51.00412, -0.99127", or how the owner wants it: "30U 712345 5651234",
/// "30U XB 12345 51234". Near the poles there is no such grid.
pub(super) fn position(cx: &Cx<'_>, at: LatLon) -> Str<32> {
    match (cx.sys.pref(Pref::Coordinates), Utm::new(at), Mgrs::new(at, 5)) {
        (1, Some(u), Some(m)) => {
            // The band tells more than north or south.
            return text!("{} {:06} {:07}", m.as_str().get(..3).unwrap_or(""), u.easting / 100, u.northing / 100);
        }
        (2, _, Some(m)) => return text!("{m}"),
        _ => {}
    }
    let one = |v: i32| -> Str<16> {
        // A metre is enough.
        let v = (i64::from(v) + if v < 0 { -50 } else { 50 }) / 100;
        text!("{}{}.{:05}", if v < 0 { "-" } else { "" }, v.abs() / 100_000, v.abs() % 100_000)
    };
    text!("{}, {}", one(at.lat), one(at.lon))
}

/// Turns the receiver on if it is off, and says what is missing. True if
/// there is a position.
fn find_us(cx: &mut Cx<'_>) -> bool {
    if cx.sys.radio(Radio::Gps).on != Some(true) {
        cx.sys.set_radio(Radio::Gps, true);
    }
    let on = cx.sys.radio(Radio::Gps).on == Some(true);
    let found = cx.sys.fix().is_some();
    if !found {
        cx.toast(if on { cx.s.gps_searches } else { cx.s.gps_off });
    }
    found
}

/// Argument: 0, or a place from [`Finder`](crate::services::Finder) and one.
#[derive(Default)]
pub struct Maps {
    w: Window,
    /// The map moves with us until it is moved by hand.
    follow: bool,
    found: Option<Pin>,
    /// The zoom from which the map has its name already.
    named_from: Option<u8>,
}

const PLACES: u16 = 100;
/// The rows with the kinds of coordinates.
const GRIDS: u16 = 200;
/// The question before the map comes from the network.
const ONLINE: u32 = 0;

impl Maps {
    fn locate(&mut self, cx: &mut Cx<'_>) {
        self.follow = true;
        if find_us(cx) {
            self.w.zoom = self.w.zoom.max(14);
        }
    }

    fn track(cx: &mut Cx<'_>) -> Nav {
        if cx.sys.trip().is_none() {
            // It begins with the first position.
            _ = find_us(cx);
            cx.sys.trip_key(TripKey::Start);
        }
        Nav::Go(Id::Track, 0)
    }

    fn has_maps(cx: &Cx<'_>) -> bool {
        cx.sys.has(Part::Card) && (cx.sys.area(0).is_some() || Self::is_online(cx))
    }

    fn is_online(cx: &Cx<'_>) -> bool {
        Self::can_online(cx) && cx.sys.pref(Pref::OnlineMap) != 0
    }

    fn can_online(cx: &Cx<'_>) -> bool {
        cx.sys.built(Feature::Pref(Pref::OnlineMap))
    }

    /// Switches it off at once, and on after a question: somebody else learns
    /// then where the owner looks.
    fn switch_online(cx: &mut Cx<'_>) {
        let s = cx.s;
        if Self::is_online(cx) {
            cx.sys.set_pref(Pref::OnlineMap, 0);
            return cx.toast(s.online_map_off);
        }
        let (head, body) = (s.online_map_head, s.online_map_ask.into());
        cx.ask(Question { id: ONLINE, head, body, icon: None, yes: s.online_map_yes });
    }

    /// What there is instead of a map: all maps are on the card, but the
    /// position needs none.
    fn nothing(ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let card = cx.sys.has(Part::Card);
        let (head, why) = if card { (s.no_maps, s.no_maps_why) } else { (s.no_card, s.no_card_why) };
        let mut nav = Nav::Stay;
        if ui.autofocus().empty(&icons::CARD_64, head, why, Some(s.my_position)) {
            _ = find_us(cx);
            nav = Nav::Go(Id::Gps, 0);
        }
        if let Some(f) = cx.sys.fix() {
            ui.c.label_centre(120, 262, 232, &position(cx, f.at), &TERM6, Ink::Black);
        }
        let mut bar = ui.bar();
        if card && bar.left(Button::only(&icons::LAYERS, cx.s.saved_areas)) {
            nav = Nav::Go(Id::MapAreas, 0);
        }
        if card && Self::can_online(cx) && bar.left(s.online) {
            Self::switch_online(cx);
        }
        if bar.right(s.storage) { Nav::Go(Id::SettingsPage, 6) } else { nav }
    }
}

impl Screen for Maps {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        self.w = Window::open(cx);
        self.found = arg.checked_sub(1).and_then(|i| cx.sys.place(i));
        self.named_from = arg.checked_sub(1).and_then(|i| cx.sys.named_from(i));
        if let Some(p) = self.found {
            (self.w.at, self.w.zoom) = (p.at, 15);
            cx.sys.set_map_place(p.at, 15);
        }
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title(s.maps);
        if !Self::has_maps(cx) {
            return Self::nothing(ui, cx);
        }
        let area = CONTENT;
        if let Some(Gesture::Hold(p)) = ui.gesture(area) {
            // The place under the finger goes to the middle, and gets a name.
            ui.take();
            self.w.shift(area.x + area.w / 2 - p.x, area.y + area.h / 2 - p.y);
            self.follow = false;
            cx.sys.set_map_place(self.w.at, self.w.zoom);
            return What::Place(NEW_PLACE).ask();
        }
        let old = self.w.at;
        if self.w.input(ui, area) {
            self.follow = false;
            if let Some(edges) = cx.sys.map_edges() {
                self.w.stay(old, area, edges);
            }
        }
        if let Some(f) = cx.sys.fix().filter(|_| self.follow) {
            self.w.at = World::new(f.at);
        }
        self.w.draw(ui, cx, area);
        self.w.draw_us(ui, cx, area);
        if ui.drawing() {
            ui.clipped(area, |ui| {
                for p in (0..).map_while(|i| cx.sys.pin(i)) {
                    let (x, y) = self.w.point(area, p.at);
                    draw_pin(&mut ui.c, x, y, &p.name);
                }
                if let Some(p) = self.found {
                    let (x, y) = self.w.point(area, p.at);
                    if self.named_from.is_some_and(|z| self.w.zoom >= z) {
                        // Over the name, which stands on the place itself.
                        ui.c.image(x - 8, y - 23, &icons::PIN, Ink::Black);
                    } else {
                        draw_pin(&mut ui.c, x, y, &p.name);
                    }
                }
                let seen = Rect::new(area.x - 60, area.y - 16, area.w + 120, area.h + 32);
                for p in (0..).map_while(|i| cx.sys.my_place(i)) {
                    let (x, y) = self.w.point(area, p.at);
                    if !seen.contains(Point::new(x, y)) {
                    } else if self.w.zoom >= NAMES_FROM {
                        draw_pin(&mut ui.c, x, y, &p.name);
                    } else {
                        ui.c.image(x - 8, y - 16, &icons::PIN, Ink::Black);
                    }
                }
            });
            draw_scale(&mut ui.c, &self.w);
            let trouble = cx.sys.map_trouble();
            if !trouble.is_empty() {
                let w = SMALL.width(trouble) + 8;
                ui.c.fill(Rect::new(0, CONTENT.y, w, 15), Ink::White);
                ui.c.text(4, CONTENT.y + 3, trouble, &SMALL, Ink::Black);
            }
            // Licence and address are on the page of saved areas.
            draw_credit(&mut ui.c, CONTENT, &cx.sys.map_credit());
        }
        let zoom = [(&icons::ADD, cx.s.zoom_in, 1), (&icons::REMOVE, cx.s.zoom_out, -1)];
        for (i, (im, name, by)) in zoom.into_iter().enumerate() {
            if ui.button(Rect::new(206, CONTENT.y + 8 + 32 * i as i32, 28, 28), Button::only(im, name)) {
                self.w.set_zoom(i32::from(self.w.zoom) + by);
            }
        }
        let mut bar = ui.bar();
        if bar.left(Button::only(&icons::LOCATE, cx.s.my_position)) {
            self.locate(cx);
        }
        let mut nav = Nav::Stay;
        if bar.left(Button::only(&icons::FIND, cx.s.find)) {
            nav = Nav::Go(Id::Find, 0);
        }
        if bar.left(Button::only(&icons::LAYERS, cx.s.saved_areas)) {
            nav = Nav::Go(Id::MapAreas, 0);
        }
        // While one is recorded, the button says so and leads back to it.
        let word: Str<16> = match cx.sys.trip() {
            Some(t) => distance(cx, t.metres).as_str().into(),
            None => s.track.into(),
        };
        if bar.right(Button::new(&word).icon(&icons::RECORD)) {
            nav = Self::track(cx);
        }
        if !ui.drawing() {
            cx.sys.set_map_place(self.w.at, self.w.zoom);
        }
        nav
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        let s = cx.s;
        if !Self::has_maps(cx) {
            if cx.sys.has(Part::Card) {
                m.item(s.saved_areas, 'A', 2);
                if Self::can_online(cx) {
                    m.item(s.online_map[usize::from(Self::is_online(cx))], 'I', 7);
                }
            }
            m.item(s.my_places, 'L', 5).item(s.gps, 'G', 4);
            return;
        }
        m.item(s.position, 'P', 0).item(s.track, 'T', 1).group();
        m.item(s.save_place, 'N', 6).item(s.my_places, 'L', 5).group();
        m.item(s.saved_areas, 'A', 2).item(s.save_area, 'S', 3).item(s.gps, 'G', 4);
        if Self::can_online(cx) {
            m.item(s.online_map[usize::from(Self::is_online(cx))], 'I', 7);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Command(0) => self.locate(cx),
            Message::Command(1) => return Self::track(cx),
            Message::Command(2) => return Nav::Go(Id::MapAreas, 0),
            Message::Command(3) => return Nav::Go(Id::MapSave, 0),
            Message::Command(4) => return Nav::Go(Id::Gps, 0),
            Message::Command(5) => return Nav::Go(Id::MapPlaces, 0),
            Message::Command(6) => return What::Place(NEW_PLACE).ask(),
            Message::Command(7) => Self::switch_online(cx),
            Message::Confirmed(ONLINE) => cx.sys.set_pref(Pref::OnlineMap, 1),
            _ => {}
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        let mut r = Resume::default();
        (r.0[0], r.0[1], r.0[2]) = (self.follow.into(), self.w.at.x, self.w.at.y);
        r
    }

    fn restore(&mut self, cx: &mut Cx<'_>, r: &Resume) {
        // A place that was found is still named, but the map stays where it
        // was moved to.
        self.w = Window::open(cx);
        // Unless another page has shown it something.
        self.follow = r.0[0] != 0 && (self.w.at.x, self.w.at.y) == (r.0[1], r.0[2]);
    }
}

/// The four numbers of a track, below its map. `now` is in tenths of a
/// kilometre per hour, and `word` says which speed that is.
pub(super) fn draw_numbers(ui: &mut Ui<'_>, cx: &Cx<'_>, t: &Trip, now: u16, word: &str) {
    let s = cx.s;
    let c = &mut ui.c;
    c.fill(Rect::new(0, 168, 240, BAR_TOP - 168), Ink::White);
    c.fill(Rect::new(0, 168, 240, 2), Ink::Black);
    c.fill(Rect::new(120, 170, 1, 116), Ink::Black);
    c.hline(0, 228, 240);
    let miles = cx.sys.pref(Pref::Units) != 0;
    let far = if miles { u64::from(t.metres) * 100_000 / 160_934 } else { u64::from(t.metres / 10) };
    let far: Str<16> =
        if far < 10_000 { text!("{}.{:02}", far / 100, far % 100) } else { text!("{}.{}", far / 100, far / 10 % 10) };
    let minutes = t.seconds / 60;
    let (fast, unit) = speed(cx, now);
    let climb: Str<16> = text!("{}", if miles { t.climb * 3281 / 1000 } else { t.climb });
    let all: [(Str<16>, &str); 4] = [
        (far, if miles { "mi" } else { "km" }),
        (text!("{}:{:02}", minutes / 60, minutes % 60), "h"),
        (fast.as_str().into(), s.speeds[unit]),
        (climb, if miles { "ft" } else { "m" }),
    ];
    for (i, ((value, unit), name)) in all.iter().zip([s.trip[0], s.trip[1], word, s.trip[3]]).enumerate() {
        let (x, y) = ((i as i32 % 2) * 121 + 10, 176 + (i as i32 / 2) * 58);
        c.label(x, y, 232 - x, name, &SMALL_BOLD, Ink::Black);
        let end = c.text(x, y + 18, value, &NUM26, Ink::Black);
        c.label(end + 4, y + 29, 232 - (end + 4), unit, &SMALL, Ink::Black);
    }
}

/// `43-track`.
#[derive(Default)]
pub struct Track(Window);

const FINISH: u32 = 0;

impl Screen for Track {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        self.0 = Window::open(cx);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.track);
        let Some(t) = cx.sys.trip() else { return Nav::Back };
        let map = Rect::new(0, CONTENT.y, CONTENT.w, 146);
        _ = self.0.input(ui, map);
        let fix = cx.sys.fix();
        if let Some(f) = fix {
            self.0.at = World::new(f.at);
        }
        self.0.draw(ui, cx, map);
        self.0.draw_us(ui, cx, map);
        draw_numbers(ui, cx, &t, fix.map_or(0, |f| f.speed), s.trip[2]);
        let mut bar = ui.bar();
        let (word, icon, key) =
            if t.paused { (s.go_on, &icons::PLAY, TripKey::GoOn) } else { (s.pause, &icons::PAUSE, TripKey::Pause) };
        if bar.left(Button::new(word).icon(icon)) {
            cx.sys.trip_key(key);
        }
        if bar.left(Button::new(s.mark).icon(&icons::PIN)) {
            if fix.is_some() && !t.paused {
                cx.sys.trip_key(TripKey::Mark);
                cx.toast(s.marked);
            } else {
                cx.toast(s.not_marked);
            }
        }
        if bar.right(s.finish) {
            let body = if cx.sys.has(Part::Card) { s.finish_ask } else { s.finish_no_card };
            cx.ask(Question { id: FINISH, head: s.finish_head, body: body.into(), icon: None, yes: s.finish });
        }
        Nav::Stay
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if m == Message::Confirmed(FINISH) {
            cx.sys.trip_key(TripKey::Finish);
            // The list says when it is written.
            return Nav::Replace(Id::MapPlaces, 1);
        }
        Nav::Stay
    }
}

/// `41-map-download`. The frame stands still; the map moves below it.
pub struct MapSave {
    w: Window,
    detail: i32,
    source: usize,
}

impl Default for MapSave {
    fn default() -> Self {
        Self { w: Window::default(), detail: 3, source: 0 }
    }
}

const FRAME: Rect = Rect::new(34, 42, 172, 104);

impl MapSave {
    fn wish(&self) -> AreaWish {
        let v = self.w.view(MAP);
        let at = |x: i32, y: i32| World::from_pixel(v.x + x - MAP.x, v.y + y - MAP.y, self.w.zoom);
        AreaWish {
            from: at(FRAME.x, FRAME.y),
            to: at(FRAME.right(), FRAME.bottom()),
            detail: self.detail as u8,
            source: self.source,
        }
    }
}

const MAP: Rect = Rect::new(0, CONTENT.y, 240, 140);

/// The area that is chosen; what lies around it is grey.
fn draw_frame(c: &mut Canvas<'_>) {
    let (l, t, r, b) = (FRAME.x, FRAME.y, FRAME.right(), FRAME.bottom());
    for around in [
        Rect::new(0, MAP.y, 240, t - MAP.y),
        Rect::new(0, b, 240, MAP.bottom() - b),
        Rect::new(0, t, l, FRAME.h),
        Rect::new(r, t, 240 - r, FRAME.h),
    ] {
        c.fade(around);
    }
    c.frame(FRAME, 2, Ink::Black);
    for (x, y) in [(l, t), (r, t), (l, b), (r, b)] {
        c.fill(Rect::new(x - 4, y - 4, 9, 9), Ink::Black);
        c.fill(Rect::new(x - 2, y - 2, 5, 5), Ink::White);
    }
}

impl Screen for MapSave {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        self.w = Window::open(cx);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.save_area);
        _ = self.w.input(ui, MAP);
        self.w.draw(ui, cx, MAP);
        let source = cx.sys.map_source(self.source);
        let whole = source.is_some_and(|m| m.whole);
        let c = &mut ui.c;
        // Of a map that is ready there is nothing to choose.
        if !whole {
            draw_frame(c);
        }
        c.fill(Rect::new(0, 162, 240, BAR_TOP - 162), Ink::White);
        c.fill(Rect::new(0, 162, 240, 2), Ink::Black);
        let wish = self.wish();
        let plan = cx.sys.plan_area(&wish);
        // Kilometres along the middle of the frame.
        let (a, z) = (wish.from, wish.to);
        let mid = World { x: a.x, y: a.y / 2 + z.y / 2 };
        let km = |p: World, q: World| -> Str<12> {
            let tenths = (distance_mm(p.lat_lon(), q.lat_lon()) + 50_000) / 100_000;
            if tenths < 95 { text!("{}.{}", tenths / 10, tenths % 10) } else { text!("{}", (tenths + 5) / 10) }
        };
        let (wide, high) = (km(mid, World { x: z.x, ..mid }), km(a, World { x: a.x, ..z }));
        let c = &mut ui.c;
        let detail = s.map_details[self.detail.clamp(0, 4) as usize];
        let mut sub: Str<48> = if whole { s.map_whole.into() } else { text!("{wide} × {high} km, {detail}") };
        let mut left = 232;
        if source.is_some() && !plan.too_large {
            let about = if plan.rough { s.map_about } else { "" };
            let bytes: Str<24> = text!("{about} {}", size(plan.bytes));
            left = c.label_right(232, 172, 224, bytes.trim(), &UI_BOLD, Ink::Black);
        }
        c.label(8, 172, left - 16, &plan.name, &UI_BOLD, Ink::Black);
        if let Some(card) = cx.sys.card_space() {
            let free: Str<32> = text!("{} {} {}", s.card_free[0], size(u64::from(card.free) * 1000), s.card_free[1]);
            let mut free = free.as_str();
            // Of a large area the numbers matter most.
            let fits = |sub: &str, free: &str| SMALL.width(sub) + SMALL.width(free) <= 224 - 12;
            if !fits(&sub, free) {
                free = free.trim_start_matches(s.card_free[0]).trim_start();
                if !fits(&sub, free) && !whole {
                    sub = text!("{wide} × {high} km");
                }
            }
            c.label_ends((8, 232), 189, [&sub, free], [&SMALL; 2], Ink::Black);
        } else {
            c.label(8, 189, 224, &sub, &SMALL, Ink::Black);
        }
        c.dots(8, 204, 224, Ink::Black);
        c.label(8, 213, 224, s.detail, &UI, Ink::Black);
        if whole {
            // Its maker has decided that.
            c.label(70, 213, 162, "–", &UI, Ink::Black);
        } else {
            _ = ui.slider(70, 210, 162, &mut self.detail, 4);
        }
        ui.c.dots(8, 232, 224, Ink::Black);
        ui.c.label(8, 241, 224, s.from, &UI, Ink::Black);
        let server = cx.sys.map_server();
        let why = if server.address.is_empty() { s.no_source } else { server.trouble };
        let name = source.map_or(why.into(), |m| m.name);
        if ui.wide_popup(70, 241, 162, &name) {
            let mut m = Menu::new();
            // The menu has room for so many and the server's own row.
            for (i, source) in (0..7).map_while(|i| Some((i, cx.sys.map_source(i)?))) {
                m.choice(&source.name, i as u16, i == self.source);
            }
            m.group().choice(s.map_server_row, SERVER, false);
            cx.choose(m);
        }
        let offline = source.is_some_and(|m| m.offline);
        if source.is_some() {
            ui.c.label(81, 257, 151, if offline { s.offline_ok } else { s.offline_no }, &SMALL, Ink::Black);
        }
        ui.c.dots(8, 270, 224, Ink::Black);
        ui.c.label(8, 274, 224, s.credit_odbl, &SMALL, Ink::Black);
        let mut bar = ui.bar();
        let mut save = Button::new(s.save).icon(&icons::DOWNLOAD).enter().width(78);
        if !offline {
            save = save.disabled(if source.is_some() { s.offline_no } else { why });
        } else if plan.too_large {
            save = save.disabled(s.map_too_large);
        }
        if bar.left(save) {
            cx.sys.fetch_area(&wish);
            return Nav::Replace(Id::MapAreas, 0);
        }
        if bar.left(s.cancel) {
            return Nav::Back;
        }
        if bar.right(s.areas) {
            return Nav::Replace(Id::MapAreas, 0);
        }
        Nav::Stay
    }

    fn message(&mut self, _: &mut Cx<'_>, m: Message) -> Nav {
        match m {
            Message::Chosen(SERVER) => return Nav::Go(Id::MapServer, 0),
            Message::Chosen(i) => self.source = i.into(),
            _ => {}
        }
        Nav::Stay
    }
}

/// The last row of the menu with the sources.
const SERVER: u16 = 100;

/// `41b-map-server`.
#[derive(Default)]
pub struct MapServer {
    address: Str<128>,
    edit: Edit,
    /// Why this address cannot be used.
    wrong: &'static str,
}

impl MapServer {
    fn set(&mut self, cx: &mut Cx<'_>) -> bool {
        self.wrong = cx.sys.set_map_server(&self.address).err().unwrap_or("");
        self.wrong.is_empty()
    }
}

impl Screen for MapServer {
    fn open(&mut self, cx: &mut Cx<'_>, _: u32) {
        self.address = cx.sys.map_server().address;
        self.edit = Edit::at_end(&self.address);
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.map_server);
        if ui.autofocus().field(Rect::new(8, 34, 224, 26), &mut self.edit, &mut self.address, s.map_server_hint) {
            self.wrong = "";
        }
        let server = cx.sys.map_server();
        let state: Str<48> = if !self.wrong.is_empty() {
            self.wrong.into()
        } else if server.address != self.address || server.address.is_empty() {
            Str::new()
        } else if !server.trouble.is_empty() {
            server.trouble.into()
        } else {
            let n = (0..).map_while(|i| cx.sys.map_source(i)).count();
            text!("{n} {}", s.map_server_files[usize::from(n != 1)])
        };
        ui.c.label(8, 70, 224, &state, &SMALL_BOLD, Ink::Black);
        let mut y = 88;
        if let (Some(safe), false) = (server.quantum, state.is_empty()) {
            ui.c.label(8, 84, 224, s.map_server_quantum[usize::from(safe)], &SMALL, Ink::Black);
            y += 14;
        }
        ui.c.dots(8, y, 224, Ink::Black);
        let y = ui.c.prose((8, y + 10), 224, 13, s.map_server_note, &SMALL, Ink::Black, 200);
        ui.c.prose((8, y + 9), 224, 13, s.map_server_osm, &SMALL, Ink::Black, BAR_TOP - 3);
        let mut bar = ui.bar();
        if bar.left(Button::new(s.done).enter()) && self.set(cx) {
            return Nav::Back;
        }
        if bar.left(s.cancel) {
            return Nav::Back;
        }
        Nav::Stay
    }
}

/// `44-map-areas`.
#[derive(Default)]
pub struct MapAreas {
    list: ListState,
}

fn draw_area(c: &mut Canvas<'_>, r: Rect, cx: &Cx<'_>, a: &MapArea, on: bool) {
    let s = cx.s;
    let sub: Str<48> = match (a.loading, a.built_in) {
        (Some(_), _) if !a.trouble.is_empty() => a.trouble.into(),
        (Some(p), _) => text!("{} {p} %", s.downloading),
        (_, Some((from, to))) => text!("{} {from} {} {to}", s.built_in, s.up_to),
        _ => match a.day {
            Some(d) => {
                let year = crate::services::DateTime::at(crate::services::Moment { day: d, minute: 0 }).year;
                text!("{} · {} {year}", size(a.bytes), s.day_month(d))
            }
            None => text!("{} · {}", size(a.bytes), s.no_date),
        },
    };
    draw_row(c, r, &Row::new(&a.name).second(&sub).bold(), on);
    let ink = if on { Ink::White } else { Ink::Black };
    match a.loading {
        // A longer reason needs the room.
        Some(p) if !on && a.trouble.is_empty() => {
            let y = c.two_lines(r, (6, 20)).1;
            draw_progress(c, Rect::new(142, y, 88, 8), p.into(), 100);
        }
        Some(_) => {}
        None => {
            let im = if a.built_in.is_some() { &icons::LOCK } else { &icons::CHECK };
            c.image(216, r.y + 11, im, ink);
        }
    }
}

impl Screen for MapAreas {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.saved_areas);
        let count = (0..).map_while(|i| cx.sys.area(i)).count();
        let area = Rect::new(0, CONTENT.y, 240, 160);
        let event = ui.autofocus().list(area, 40, count, &mut self.list, |c, r, i, on| {
            if let Some(a) = cx.sys.area(i) {
                draw_area(c, r, cx, &a, on);
            }
        });
        let y = CONTENT.y + 172;
        if let Some(card) = cx.sys.card_space() {
            let maps: u64 = (0..count).filter_map(|i| cx.sys.area(i)).map(|a| a.bytes).sum();
            let (all, free) = (u64::from(card.all) * 1000, u64::from(card.free) * 1000);
            ui.c.label(8, y, 224, s.card_word, &SMALL_BOLD, Ink::Black);
            draw_progress(&mut ui.c, Rect::new(44, y, 188, 9), (card.all - card.free) as i32, card.all as i32);
            let [m, other, f] = s.card_use;
            let rest = all.saturating_sub(free + maps);
            let line: Str<64> = text!("{m} {} · {other} {} · {f} {}", size(maps), size(rest), size(free));
            ui.c.label(8, y + 18, 224, &line, &SMALL, Ink::Black);
        }
        for (i, line) in s.credit_long.iter().enumerate() {
            ui.c.label(8, y + 44 + 13 * i as i32, 224, line, &SMALL, Ink::Black);
        }
        let chosen = cx.sys.area(self.list.sel());
        let mut bar = ui.bar();
        if bar.left(over(s, count, s.update)) && chosen.is_some() {
            if cx.sys.map_server().address.is_empty() {
                return Nav::Go(Id::MapServer, 0);
            }
            if !cx.sys.update_area(self.list.sel()) {
                let why = cx.sys.map_server().trouble;
                cx.toast(if why.is_empty() { s.map_not_there } else { why });
            }
        }
        if bar.left(over(s, count, Button::only(&icons::TRASH, s.delete)))
            && let Some(a) = chosen
        {
            if a.built_in.is_some() {
                cx.toast(s.system_file);
            } else {
                let body = s.delete_area_ask.into();
                cx.ask(Question { id: self.list.sel() as u32, head: s.delete_area, body, icon: None, yes: s.delete });
            }
        }
        if bar.right(s.new_area) {
            return Nav::Go(Id::MapSave, 0);
        }
        if let (Some(ListEvent::Open(i)), true) = (event, chosen.is_some()) {
            // Shows it.
            if let Some(p) = cx.sys.area_place(i) {
                cx.sys.set_map_place(p.0, p.1);
                return Nav::Back;
            }
        }
        Nav::Stay
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        if cx.sys.area(0).is_some() {
            m.item(cx.s.map_looks[usize::from(cx.sys.pref(Pref::TrailMap) != 0)], 'W', 0);
        }
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        if m == Message::Command(0) {
            let to = i32::from(cx.sys.pref(Pref::TrailMap) == 0);
            cx.sys.set_pref(Pref::TrailMap, to);
            // There it is to be seen.
            return Nav::Back;
        }
        if let Message::Confirmed(i) = m {
            cx.sys.delete_area(i as usize);
        }
        Nav::Stay
    }
}

/// `42-gps`.
#[derive(Default)]
pub struct Gps {
    /// The conversation that the position should go to.
    chat: u32,
}

/// The plot of the sky: its middle and radius.
const SKY: (i32, i32, i32) = (74, 104, 62);
const SHOWN: usize = 9;

fn draw_sky(c: &mut Canvas<'_>, cx: &Cx<'_>, all: &[Option<Satellite>; SHOWN]) {
    let (cx0, cy, r) = SKY;
    let round = |k: i32| Rect::new(cx0 - k, cy - k, 2 * k + 1, 2 * k + 1);
    for k in [62, 41, 20] {
        c.ring(round(k), 1, Ink::Black);
    }
    c.dots(cx0 - r, cy, 2 * r, Ink::Black);
    c.dots_down(cx0, cy - r, 2 * r, Ink::Black);
    for (i, (x, y)) in [(0, -r), (r, 0), (0, r), (-r, 0)].into_iter().enumerate() {
        c.fill(Rect::new(cx0 + x - 5, cy + y - 5, 11, 11), Ink::White);
        c.label_centre(cx0 + x + 1, cy + y - 3, 60, cx.s.compass[2 * i], &SMALL_BOLD, Ink::Black);
    }
    for s in all.iter().flatten() {
        let a = f32::from(s.around).to_radians();
        let far = f32::from(90 - s.up.min(90)) * 62.0 / 90.0;
        let x = cx0 + libm::roundf(far * libm::sinf(a)) as i32;
        let y = cy - libm::roundf(far * libm::cosf(a)) as i32;
        let at = Rect::new(x - 5, y - 5, 11, 11);
        c.disc(at, if s.used { Ink::Black } else { Ink::White });
        c.ring(at, 1, Ink::Black);
    }
}

fn draw_fix(c: &mut Canvas<'_>, cx: &Cx<'_>, f: Option<Fix>) {
    let s = cx.s;
    let off = cx.sys.radio(Radio::Gps).on == Some(false);
    let values: [Str<24>; 5] = match f {
        None => [if off { s.off } else { s.no_fix }.into(), "–".into(), "–".into(), "–".into(), "–".into()],
        Some(f) => {
            let (fast, unit) = speed(cx, f.speed);
            [
                text!("{}, {} {}", if f.height.is_some() { "3D" } else { "2D" }, f.satellites, s.gps_used),
                text!("{} m", f.accuracy),
                f.height.map_or("–".into(), |h| text!("{h} m")),
                text!("{fast} {}", s.speeds[unit]),
                f.course.map_or("–".into(), |d| text!("{d}° {}", s.compass[compass(d)])),
            ]
        }
    };
    for (i, (name, value)) in s.gps_rows.iter().zip(&values).enumerate() {
        let y = 34 + 28 * i as i32;
        // The large ones fill their part of the column.
        let low = i32::from(c.is_large());
        c.label(150, y - low, 82, name, &SMALL_BOLD, Ink::Black);
        c.label(150, y + 12 + low, 82, value, &UI, Ink::Black);
    }
}

impl Screen for Gps {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(s.gps);
        let fix = cx.sys.fix();
        if ui.drawing() {
            let c = &mut ui.c;
            let all = core::array::from_fn(|i| cx.sys.satellite(i));
            draw_sky(c, cx, &all);
            draw_fix(c, cx, fix);
            c.hline(0, 178, 240);
            for (i, sat) in all.iter().enumerate() {
                let Some(sat) = sat else { continue };
                let (x, h) = (14 + 24 * i as i32, i32::from(sat.signal.min(50)));
                let bar = Rect::new(x, 240 - h, 14, h);
                if sat.used {
                    c.fill(bar, Ink::Black);
                } else {
                    c.pattern(bar, hand_ui::Fill::P50);
                }
                c.label_centre(x + 7, 244, 60, &text!("{}", sat.number) as &Str<4>, &SMALL, Ink::Black);
            }
            c.label(8, 184, 224, s.signal_unit, &SMALL_BOLD, Ink::Black);
            c.fill(Rect::new(8, 240, 224, 1), Ink::Black);
            if let Some(f) = fix {
                c.text(8, 264, &position(cx, f.at), &TERM6, Ink::Black);
                c.label_right(232, 266, 224, &text!("{} {} s", s.from_sky, f.took) as &Str<32>, &SMALL, Ink::Black);
            }
        }
        let mut bar = ui.bar();
        let copy = bar.left(s.copy);
        let send = cx.sys.built(Feature::App(Id::Messages)) && bar.left(s.send);
        if cx.sys.radio(Radio::Gps).on == Some(false) {
            if bar.right(s.switch_on) {
                cx.sys.set_radio(Radio::Gps, true);
            }
        } else if bar.right(s.restart) {
            cx.sys.restart_gps();
            cx.toast(s.restart_gps);
        }
        if (copy || send) && fix.is_none() {
            _ = find_us(cx);
        } else if let (Some(f), true) = (fix, copy) {
            ui.copy(&position(cx, f.at));
        } else if send {
            let mut names = [Str::<32>::new(); 6];
            let n = names.iter_mut().zip(writable(cx)).map(|(to, c)| *to = c.name).count();
            if n == 0 {
                cx.toast(s.nobody_to_send);
            } else {
                choose(cx, PLACES, &names[..n], None);
            }
        }
        Nav::Stay
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        m.item(cx.s.coordinates, 'D', 0);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let s = cx.s;
        match m {
            Message::Command(_) => {
                let now = usize::try_from(cx.sys.pref(Pref::Coordinates)).ok();
                choose(cx, GRIDS, s.coordinate_kinds, now);
            }
            Message::Chosen(i) if i >= GRIDS => cx.sys.set_pref(Pref::Coordinates, i32::from(i - GRIDS)),
            Message::Chosen(i) => {
                let Some(c) = writable(cx).nth(usize::from(i.saturating_sub(PLACES))) else { return Nav::Stay };
                self.chat = c.id;
                let (head, body) = (s.position_head, s.position_ask.into());
                cx.ask(Question { id: 0, head, body, icon: Some(&icons::LOCATE), yes: s.send });
            }
            Message::Confirmed(_) => {
                cx.sys.send_position(self.chat);
                return Nav::Go(Id::Conversation, self.chat);
            }
            _ => {}
        }
        Nav::Stay
    }
}
