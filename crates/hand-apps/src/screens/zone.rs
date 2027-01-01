//! `89b` and `89c`: the time zone, by a list with a search. The same page asks
//! for it once, when the clock is first right and nobody has chosen.

use super::mesh::distance;
use super::parts::{restore_list, save_list};
use crate::screen::{Cx, Nav, Resume, Screen};
use crate::services::Pref;
use crate::zones::{Hit, Hits, NEAR, NONE, Place, is_open, near, places};
use hand_ui::font::UI;
use hand_ui::tokens::layout::ROW;
use hand_ui::{
    BAR_TOP, Button, CONTENT, Edit, Ink, Key, ListEvent, ListState, Rect, Row, Str, Ui, draw_row, icons, text,
};

/// The argument with which the page asks by itself.
pub const FIRST_TIME: u32 = 1;

/// The argument with which it adds a city to the world clock instead.
pub const CITY: u32 = 2;

/// See the [module's](self) description.
#[derive(Default)]
pub struct Zone {
    asks: bool,
    /// See [`CITY`].
    city: bool,
    list: ListState,
    what: Str<32>,
    edit: Edit,
    hits: Hits,
    /// Each with its distance in metres.
    near: [Option<(&'static Place, u32)>; NEAR],
}

impl Zone {
    fn look(&mut self) {
        self.hits = Hits::of(&self.what);
        self.list = ListState::default();
    }

    fn is_searching(&self) -> bool {
        !self.what.trim().is_empty()
    }

    fn near(&self) -> impl Iterator<Item = &'static Place> {
        self.near.iter().flatten().map(|n| n.0)
    }

    fn count(&self) -> usize {
        if self.is_searching() { self.hits.len() } else { self.near().count() + places().len() }
    }

    fn get(&self, i: usize) -> Option<Hit> {
        if self.is_searching() {
            return self.hits.get(i);
        }
        let n = self.near().count();
        let place = if i < n { self.near().nth(i) } else { places().get(i - n) };
        place.map(|place| Hit { place, big: None })
    }

    /// The nearest places come first, and the list begins there; without a
    /// position it begins at the present one.
    fn begin(&mut self, cx: &Cx<'_>) {
        self.near = cx.sys.fix().map_or([None; NEAR], |f| near(&f));
        let now = cx.sys.pref(Pref::Zone);
        let at = places().iter().position(|p| p.pref() == now);
        self.list = ListState::at(at.filter(|_| self.near[0].is_none()).unwrap_or(0));
    }
}

fn has_city(cx: &Cx<'_>, p: &Place) -> bool {
    (0..).map_while(|i| cx.sys.city(i)).any(|c| c.zone == p.pref())
}

impl Screen for Zone {
    fn open(&mut self, cx: &mut Cx<'_>, arg: u32) {
        (self.asks, self.city) = (arg == FIRST_TIME, arg == CITY);
        if self.city {
            return;
        }
        self.begin(cx);
        // Whoever has seen this page is not asked again.
        if is_open(cx.sys.pref(Pref::Zone)) {
            cx.sys.set_pref(Pref::Zone, NONE);
        }
    }

    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        ui.title_back(if self.city { s.add_city } else { s.zone });
        let mut area = CONTENT;
        if self.asks {
            let y = ui.c.prose((8, area.y + 8), 224, 16, s.zone_ask, &UI, Ink::Black, 100);
            area.take_top(y - area.y);
        }
        // The field takes letters; the arrows are for the list.
        let step = i32::from(ui.key(Key::Down)) - i32::from(ui.key(Key::Up));
        let field = Rect::new(8, area.y + 6, 224, 26);
        area.take_top(38);
        if ui.autofocus().field(field, &mut self.edit, &mut self.what, s.zone_search) {
            self.look();
        }
        let (count, searching) = (self.count(), self.is_searching());
        if step != 0 {
            self.list.select((self.list.sel() as i32 + step).clamp(0, count.max(1) as i32 - 1) as usize);
        }
        let now = cx.sys.pref(Pref::Zone);
        let near: &[_] = if searching { &[] } else { &self.near };
        // The field has the focus, but Enter takes a row: show which.
        let sel = ui.focus_shown().then_some(self.list.sel());
        let mut list = self.list;
        let event = ui.list(area, ROW, count, &mut list, |c, r, i, on| {
            let Some(Hit { place: p, big }) = self.get(i) else { return };
            let mut country: Str<64> = p.country().into();
            if country.is_empty() {
                country = s.zone_world.into();
            }
            if let Some((_, metres)) = near.iter().flatten().nth(i) {
                country = text!("{country} · {}", distance(cx, *metres));
            }
            // The clock will say the name of the zone, so this line does too.
            let mut name = p.city();
            if let Some(big) = big {
                country = text!("{name} · {country}");
                name = big.into();
            }
            let there = if self.city { has_city(cx, p) } else { p.pref() == now };
            let (mark, hours) = (there.then_some(&icons::CHECK), p.hours(s.summer));
            draw_row(c, r, &Row::new(&name).second(&country).corner(&hours).mark(mark), on || sel == Some(i));
        });
        self.list = list;
        if count == 0 {
            ui.c.label(8, area.y + 10, 224, s.nothing_found, &UI, Ink::Black);
            ui.c.prose((8, area.y + 30), 224, 16, s.zone_tip, &UI, Ink::Black, BAR_TOP - 3);
        }
        let mut bar = ui.bar();
        let choose = Button::new(if self.city { s.add } else { s.zone_use }).enter();
        let go = bar.left(if count == 0 { choose.disabled(s.nothing_found) } else { choose });
        if self.asks && bar.right(s.later) {
            return Nav::Back;
        }
        if (go || matches!(event, Some(ListEvent::Open(_))))
            && let Some(Hit { place: p, .. }) = self.get(self.list.sel())
        {
            if self.city {
                if has_city(cx, p) {
                    cx.toast(s.city_there);
                    return Nav::Stay;
                }
                if !cx.sys.add_city(p.pref()) {
                    cx.toast(s.too_many_cities);
                }
                return Nav::Back;
            }
            cx.sys.set_pref(Pref::Zone, p.pref());
            return Nav::Back;
        }
        Nav::Stay
    }

    fn save(&self) -> Resume {
        save_list(&self.list, self.asks.into(), 0)
    }

    fn restore(&mut self, _: &mut Cx<'_>, r: &Resume) {
        (self.asks, self.list) = (r.0[2] != 0, restore_list(r));
    }
}
