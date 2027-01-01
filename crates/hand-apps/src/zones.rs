//! The time zones as the owner sees them: places with a country, to choose
//! from. The rules are those that events have, [`hand_pim::zone`]; the choice
//! is kept as [`Pref::Zone`](crate::services::Pref::Zone).
mod table;

use crate::services::Fix;
use core::fmt::Write;
use hand_map::format::LatLon;
use hand_map::geo::distance_mm;
use hand_map::names::fold;
use hand_pim::zone::{Summer, Zone, ZoneRule, all};
use hand_ui::Str;
use table::{CITIES, CITY_PLACES, COMMON, COUNTRIES, PLACES};

/// Nobody has asked the owner for the zone yet. Up to 5 the first versions
/// have kept another list there, which nothing ever used.
const NOT_ASKED: core::ops::RangeInclusive<i32> = 0..=5;
/// The owner was asked, and has not chosen: the clock shows UTC.
pub const NONE: i32 = 999;
/// From here on, a zone's number among those of `hand-pim`, which never
/// change.
const FIRST: i32 = 1000;

/// A city that stands for its zone.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    /// A number of `hand-pim`.
    zone: u16,
    /// The line in the list of countries.
    country: u8,
    /// Hundredths of a degree; `i16::MIN` lies nowhere.
    lat: i16,
    lon: i16,
}

impl Place {
    /// Where the owner's choice is, if it is one of these.
    #[must_use]
    pub fn chosen(pref: i32) -> Option<&'static Self> {
        PLACES.iter().find(|p| p.pref() == pref)
    }

    /// What to keep when the owner chooses this one.
    #[must_use]
    pub fn pref(&self) -> i32 {
        FIRST + i32::from(self.zone)
    }

    #[must_use]
    pub fn city(&self) -> Str<24> {
        city(zone(self.pref()))
    }

    /// Empty for UTC.
    #[must_use]
    pub fn country(&self) -> &'static str {
        COUNTRIES.lines().nth(self.country.into()).unwrap_or("")
    }

    /// The rule, with the winter's hours as the standard ones: in Ireland the
    /// law has it the other way round.
    fn clock(&self) -> ZoneRule {
        let r = zone(self.pref()).rule(&ZoneRule::UTC);
        match r.summer {
            Some(Summer { offset, start, end }) if offset < r.standard => {
                ZoneRule { standard: offset, summer: Some(Summer { offset: r.standard, start: end, end: start }) }
            }
            _ => r,
        }
    }

    /// "UTC+1, summer +2", with the word for summer.
    #[must_use]
    pub fn hours(&self, summer: &str) -> Str<32> {
        let r = self.clock();
        let mut out = Str::from("UTC");
        hours(&mut out, r.standard);
        if let Some(s) = r.summer {
            _ = write!(out, ", {summer} ");
            hours(&mut out, s.offset);
        }
        out
    }

    fn at(&self) -> Option<LatLon> {
        let one = |v: i16| i32::from(v) * 100_000;
        (self.lat != i16::MIN).then(|| LatLon { lat: one(self.lat), lon: one(self.lon) })
    }
}

fn hours(out: &mut Str<32>, minutes: i16) {
    if minutes == 0 && out.len() == 3 {
        return;
    }
    let (h, m) = (minutes.unsigned_abs() / 60, minutes.unsigned_abs() % 60);
    _ = write!(out, "{}{h}", if minutes < 0 { '−' } else { '+' });
    if m != 0 {
        _ = write!(out, ":{m:02}");
    }
}

/// The owner's zone. Without one it is UTC.
#[must_use]
pub fn zone(pref: i32) -> Zone {
    match u16::try_from(pref.saturating_sub(FIRST)) {
        Ok(n) if usize::from(n) < all().count() => Zone::Named(n),
        _ => Zone::Utc,
    }
}

/// Whether the owner has still to be asked for it.
#[must_use]
pub fn is_open(pref: i32) -> bool {
    NOT_ASKED.contains(&pref)
}

/// What to keep for a zone such as "Europe/Oslo".
#[must_use]
pub fn by_name(name: &str) -> Option<i32> {
    all().find(|z| z.1 == name).map(|z| FIRST + i32::from(z.0))
}

/// "Oslo", "Buenos Aires"
#[must_use]
pub fn city(z: Zone) -> Str<24> {
    let name = z.name().unwrap_or("");
    let mut out = Str::new();
    name.rsplit('/').next().unwrap_or("").chars().for_each(|c| out.push(if c == '_' { ' ' } else { c }));
    out
}

/// Which places a search has found: those whose own name begins with it, then
/// big cities that have no zone, then the rest, of which the usual zones of a
/// large country come first.
#[derive(Clone, Copy, Debug, Default)]
pub struct Hits {
    city: Set,
    /// By their lines in `CITIES`.
    big: Set,
    other: Set,
}

/// A line of the list.
#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub place: &'static Place,
    /// The city that was looked for, if it goes by the clocks of another.
    pub big: Option<&'static str>,
}

type Set = [u32; 14];
const _: () = assert!(PLACES.len() <= 14 * 32 && CITY_PLACES.len() <= 14 * 32);

fn has(s: &Set, i: usize) -> bool {
    s.get(i / 32).is_some_and(|w| w >> (i % 32) & 1 != 0)
}

fn put(s: &mut Set, i: usize) {
    if let Some(w) = s.get_mut(i / 32) {
        *w |= 1 << (i % 32);
    }
}

/// The places of a set, in their order.
fn members(s: &Set) -> impl Iterator<Item = usize> {
    s.iter().enumerate().flat_map(|(i, w)| (0..32).filter(move |b| w >> b & 1 != 0).map(move |b| i * 32 + b))
}

/// A name as it is compared: a space, then small letters without accents.
fn plain(s: &str) -> Str<96> {
    let mut out = Str::from(" ");
    s.chars().for_each(|c| fold(if matches!(c, '_' | '/') { ' ' } else { c }, |c| out.push(c)));
    out
}

impl Hits {
    /// Looks for a city, a country, or a part of the world.
    #[must_use]
    pub fn of(what: &str) -> Self {
        let mut hits = Self::default();
        let what = plain(what.trim());
        let what = what.trim_end();
        if what.is_empty() {
            return hits;
        }
        // First the countries, since they lie in one long text.
        let mut countries = [0_u32; 8];
        for (i, _) in COUNTRIES.lines().enumerate().filter(|c| plain(c.1).contains(what)) {
            countries[i / 32 % 8] |= 1 << (i % 32);
        }
        for (i, p) in PLACES.iter().enumerate() {
            let c = usize::from(p.country);
            let name = zone(p.pref()).name().unwrap_or("");
            if plain(&p.city()).starts_with(what) {
                put(&mut hits.city, i);
            } else if countries[c / 32] >> (c % 32) & 1 != 0 || plain(name).contains(what) {
                put(&mut hits.other, i);
            }
        }
        // A second word is as good as the first: "francisco".
        for (i, _) in CITIES.lines().enumerate().filter(|c| plain(c.1).contains(what)) {
            put(&mut hits.big, i);
        }
        hits
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.city.iter().chain(&self.big).chain(&self.other).map(|w| w.count_ones() as usize).sum()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[must_use]
    pub fn get(&self, i: usize) -> Option<Hit> {
        let own = |i: usize| Some(Hit { place: PLACES.get(i)?, big: None });
        let big = |i: usize| {
            let place = PLACES.get(usize::from(*CITY_PLACES.get(i)?))?;
            Some(Hit { place, big: CITIES.lines().nth(i) })
        };
        let usual = || COMMON.iter().map(|i| usize::from(*i));
        let first = usual().filter(|i| has(&self.other, *i));
        let rest = members(&self.other).filter(|i| !usual().any(|u| u == *i));
        let all = members(&self.city).map(own).chain(members(&self.big).map(big)).chain(first.chain(rest).map(own));
        all.flatten().nth(i)
    }
}

/// How many [`near`] finds at most.
pub const NEAR: usize = 5;

/// The nearest places whose clocks differ, and how many metres away. Borders are not known, so the
/// first may be in the wrong country: the owner chooses.
#[must_use]
pub fn near(fix: &Fix) -> [Option<(&'static Place, u32)>; NEAR] {
    let mut best: [Option<(u64, &'static Place)>; NEAR] = [None; NEAR];
    for p in PLACES {
        let Some(at) = p.at() else { continue };
        let far = distance_mm(fix.at, at);
        // Of the same hours only the nearest.
        let same = best.iter().position(|b| b.is_some_and(|b| b.1.clock() == p.clock()));
        if let Some(b) = best.get_mut(same.unwrap_or(NEAR - 1))
            && b.is_none_or(|b| far < b.0)
        {
            *b = Some((far, p));
            best.sort_unstable_by_key(|b| b.map_or(u64::MAX, |b| b.0));
        }
    }
    best.map(|b| b.map(|(mm, p)| (p, (mm / 1000) as u32)))
}

/// All places, by their names.
#[must_use]
pub fn places() -> &'static [Place] {
    PLACES
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    fn found(what: &str) -> impl Iterator<Item = Str<24>> {
        let h = Hits::of(what);
        (0..h.len()).filter_map(move |i| h.get(i)).map(|h| h.big.map_or_else(|| h.place.city(), Into::into))
    }

    fn only(what: &str, city: &str) -> bool {
        found(what).eq([city])
    }

    #[test]
    fn cities_countries_and_parts_of_the_world_are_found() {
        assert!(only("oslo", "Oslo") && only("new y", "New York") && only("  NORWAY ", "Oslo"));
        assert!(only("réunion", "Reunion"));
        assert!(found("uk").any(|c| &*c == "London"));
        assert_eq!(found("united states").count(), 29);
        assert!(found("europe").count() > 50);
        // Its own name comes before those of the others.
        assert!(found("mexico").next().is_some_and(|c| &*c == "Mexico City"));
        assert!(found("mexico").count() > 5);
        assert_eq!((found("").count(), found("atlantis").count()), (0, 0));
        assert!(Hits::of("a").len() > 100 && Hits::of("a").get(PLACES.len()).is_none());
    }

    #[test]
    fn the_usual_zones_of_a_large_country_come_first() {
        let first = |what: &str, want: &[&str]| {
            let got: Vec<_> = found(what).take(want.len()).collect();
            assert_eq!(got.iter().map(|c| &**c).collect::<Vec<_>>(), want, "{what}");
        };
        first("united states", &["New York", "Chicago", "Denver", "Los Angeles", "Phoenix", "Anchorage", "Honolulu"]);
        first("canada", &["Toronto", "Vancouver"]);
        first("russia", &["Moscow"]);
        first("brazil", &["Sao Paulo"]);
        first("australia", &["Sydney", "Melbourne"]);
        first("spain", &["Madrid"]);
        // None is lost by it, and none comes twice.
        let h = Hits::of("united states");
        let mut all: Vec<_> = (0..29).map(|i| h.get(i).unwrap().place.pref()).collect();
        all.sort_unstable();
        all.dedup();
        assert_eq!((all.len(), h.get(29).is_none()), (29, true));
    }

    #[test]
    fn a_big_city_leads_to_its_zone() {
        for (what, city, zone) in [
            ("boston", "Boston", "America/New_York"),
            ("San Franc", "San Francisco", "America/Los_Angeles"),
            ("mumbai", "Mumbai", "Asia/Kolkata"),
            ("münch", "", ""),
            ("beijing", "Beijing", "Asia/Shanghai"),
            ("cape town", "Cape Town", "Africa/Johannesburg"),
            ("saint peter", "Saint Petersburg", "Europe/Moscow"),
        ] {
            let hits = Hits::of(what);
            let Some(h) = hits.get(0) else {
                assert!(city.is_empty(), "{what}");
                continue;
            };
            assert_eq!((h.big, h.place.pref()), (Some(city), by_name(zone).unwrap()), "{what}");
        }
        assert_eq!(CITIES.lines().count(), CITY_PLACES.len());
        // Of two with one name, the second line says which.
        assert_eq!(found("san jose").count(), 2);
    }

    #[test]
    fn every_place_has_a_name_a_country_and_hours() {
        for p in PLACES {
            assert!(p.city().len() < 24 && !p.city().is_empty());
            assert_eq!(p.country().is_empty(), &*p.city() == "UTC");
            assert_eq!(Place::chosen(p.pref()).map(Place::pref), Some(p.pref()));
        }
        let hours = |name| Place::chosen(by_name(name).unwrap()).unwrap().hours("summer");
        assert_eq!(&*hours("Europe/Oslo"), "UTC+1, summer +2");
        assert_eq!(&*hours("Europe/Dublin"), "UTC, summer +1");
        assert_eq!(&*hours("Asia/Kolkata"), "UTC+5:30");
        assert_eq!(&*hours("America/St_Johns"), "UTC−3:30, summer −2:30");
        assert_eq!(&*hours("Atlantic/Azores"), "UTC−1, summer +0");
        assert_eq!(&*hours("UTC"), "UTC");
    }

    #[test]
    fn what_was_kept_before_is_no_choice() {
        assert!((0..6).all(is_open) && !is_open(NONE));
        for pref in [i32::MIN, -1, 0, 5, NONE, 999_999, i32::MAX] {
            assert_eq!(zone(pref), Zone::Utc);
        }
        assert_eq!(zone(by_name("Asia/Tokyo").unwrap()).name(), Some("Asia/Tokyo"));
    }

    #[test]
    fn the_nearest_places_differ_in_their_hours() {
        let near = |lat, lon| {
            let at = LatLon { lat: lat * 10_000_000, lon: lon * 10_000_000 };
            near(&Fix { at, ..Fix::default() }).map(|p| p.map(|p| p.0.city()))
        };
        assert_eq!(near(60, 10)[0].as_deref(), Some("Oslo"));
        // In Seattle, Vancouver is nearest, but has other hours since 2026.
        assert!(near(47, -122).iter().flatten().any(|c| &**c == "Los Angeles"), "{:?}", near(47, -122));
        let london = near(51, -1);
        assert!(!london.iter().flatten().any(|c| &**c == "Dublin" || &**c == "Faroe"), "{london:?}");
        assert_eq!(near(-37, 175)[0].as_deref(), Some("Auckland"));
        // Across the date line.
        assert_eq!(near(-17, -179)[0].as_deref(), Some("Fiji"));
    }
}
