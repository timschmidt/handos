//! The owner's places, and the track that is being recorded, on a memory card.
use crate::card::{Card, all};
use crate::chip::Chip;
use crate::unit::{self, NOW, System, settle, time};
use crate::{Dice, Medium as _, Truth};
use hand_apps::services::{Fix, Maps as _, Pin, TripKey};
use hand_fs::host::{blank, block_on};
use hand_fs::{CacheSlot, FsKind, MountOptions, Volume};
use hand_map::format::LatLon;
use hand_map::geo::World;
use hand_map::gpx::{Event, Reader};
use hand_system::Work;
use std::collections::{BTreeMap, HashMap};

/// The places with their names, and the points of each track.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ways {
    places: Vec<(String, LatLon)>,
    tracks: BTreeMap<String, Vec<LatLon>>,
}

pub struct Walks {
    /// A device that knows nothing of this card. What it stores itself is cut elsewhere.
    chip: Chip,
    /// What came of each thing that was done with the power on, by the dice before it.
    plan: HashMap<u64, Ways>,
}

fn steps(sys: &mut System<'_>, vol: &mut Volume<'_, Card>) {
    let n = (0..10_000).take_while(|_| block_on(sys.card_step(vol)) != Work::Idle).count();
    assert!(n < 10_000, "never idle");
}

fn read(m: &Card) -> Result<Ways, String> {
    let files =
        m.mounted(async |vol| all(vol, |p| p.starts_with("/.handos")).await).map_err(|e| format!("{e:?}"))??;
    let mut w = Ways::default();
    for (name, data) in files {
        let Some(data) = data else { continue };
        let (mut places, mut points) = (Vec::new(), Vec::new());
        Reader::new().push(&data, |e| match e {
            Event::Waypoint(p) => places.push((p.name.to_owned(), p.at)),
            Event::TrackPoint(p) => points.push(p.at),
            _ => {}
        });
        if name == "/Maps/Places.gpx" {
            if !data.ends_with(b"</gpx>\n") {
                return Err("the places have no end".into());
            }
            w.places = places;
        } else {
            w.tracks.insert(name, points);
        }
    }
    Ok(w)
}

impl Walks {
    /// Does one thing, and everything on the card that follows from it. False without power.
    fn step(
        &mut self,
        (sys, vol, m): (&mut System<'_>, &mut Volume<'_, Card>, &Card),
        before: u64,
        truth: &mut Truth<Ways>,
    ) -> bool {
        steps(sys, vol);
        if m.is_off() {
            truth.maybe.extend(self.plan.get(&before).cloned());
            return false;
        }
        assert!(sys.card_failed().is_none(), "the card fails");
        truth.sure = read(&m.copy()).expect("the power is there");
        self.plan.insert(before, truth.sure.clone());
        true
    }

    fn places(
        &mut self,
        sys: &mut System<'_>,
        vol: &mut Volume<'_, Card>,
        m: &Card,
        d: &mut Dice,
        t: &mut Truth<Ways>,
    ) {
        for _ in 0..3 {
            let (before, n) = (d.0, t.sure.places.len());
            // The dice fall in any case.
            let at = d.below(n);
            let some = (n > 0).then_some(at);
            match (d.below(4), some) {
                (0, Some(i)) => assert!(sys.trash_place(i)),
                (1, Some(i)) if n > 60 => assert!(sys.trash_place(i)),
                (which, some) => {
                    let name = format!("Place {} {}", d.below(1000), "– with a long name".repeat(d.below(2)));
                    let at = LatLon { lat: 470_000_000 + d.below(9_000_000) as i32, lon: d.below(9_000_000) as i32 };
                    let p = Pin { at: World::new(at), name: name.as_str().into() };
                    sys.keep_place(some.filter(|_| which == 1), &p).expect("room for a place");
                }
            }
            if !self.step((sys, vol, m), before, t) {
                return;
            }
        }
    }

    fn track(&mut self, sys: &mut System<'_>, vol: &mut Volume<'_, Card>, m: &Card, d: &mut Dice, t: &mut Truth<Ways>) {
        let mut ms = d.below(5_000) as u64 * 60_000;
        time(sys, ms);
        sys.trip_key(TripKey::Start);
        let (mut at, rounds) = (LatLon { lat: 470_000_000, lon: 80_000_000 }, 2 + d.below(4));
        for round in 0..=rounds {
            let before = d.0;
            for _ in 0..d.below(12) {
                // So crooked that each point is needed.
                (at.lat, at.lon) = (at.lat + 2000 + d.below(20_000) as i32, at.lon - 9000 + d.below(18_000) as i32);
                ms += 800;
                let fix = Fix { at, accuracy: 3, height: Some(400 + d.below(90) as i32), ..Fix::default() };
                sys.map.set_fix(Some(fix), (NOW + ms as i64 / 1000) as u32);
            }
            if round == rounds {
                sys.trip_key(TripKey::Finish);
            } else if d.below(4) == 0 {
                sys.trip_key(TripKey::Pause);
                sys.trip_key(TripKey::GoOn);
            }
            ms += 10_000;
            time(sys, ms);
            if !self.step((sys, vol, m), before, t) {
                return;
            }
        }
    }
}

impl crate::Store for Walks {
    type Medium = Card;
    type State = Ways;

    fn begin(dice: &mut Dice) -> (Self, Card, Ways) {
        let (chip, card) = (unit::chip(), Card::new(blank(FsKind::Fat32, 8, 260 << 11)));
        unit::with(&chip, |sys| settle(sys, 10_000));
        let (mut s, mut truth) = (Self { chip, plan: HashMap::new() }, Truth::new(Ways::default()));
        for _ in 0..6 {
            s.work(&card, dice, &mut truth);
        }
        (s, card, truth.sure)
    }

    fn work(&mut self, m: &Card, dice: &mut Dice, truth: &mut Truth<Ways>) {
        if truth.sure.tracks.len() > 5 {
            let name = truth.sure.tracks.keys().nth(dice.below(5)).expect("one of them").clone();
            let mut next = truth.sure.clone();
            next.tracks.remove(&name);
            let gone = m.mounted(async |vol| {
                vol.remove(&name).await?;
                vol.flush().await
            });
            if truth.one(next, gone.and_then(|r| r)).is_none() {
                return;
            }
        }
        let mut slots = vec![CacheSlot::EMPTY; 4];
        let Ok(mut vol) = block_on(Volume::mount(m.clone(), &mut slots, MountOptions::default())) else { return };
        unit::with(&self.chip.copy(), |sys| {
            sys.set_card(true);
            steps(sys, &mut vol);
            if m.is_off() {
                return;
            }
            if dice.below(2) == 0 {
                self.places(sys, &mut vol, m, dice, truth);
            } else {
                self.track(sys, &mut vol, m, dice, truth);
            }
        });
    }

    fn read(&mut self, m: &Card) -> Result<Ways, String> {
        if m.is_off() { Err("no power".into()) } else { read(m) }
    }

    /// Of what is added to a track, the first points may be there.
    fn fits(&self, now: &Ways, truth: &Truth<Ways>) -> bool {
        let sure = &truth.sure;
        let track = |next: &Ways, name: &String, now: &Vec<LatLon>| {
            let (old, next) = (sure.tracks.get(name), next.tracks.get(name));
            old == Some(now) && next.is_some()
                || next.is_some_and(|n| n.starts_with(now) && now.starts_with(old.map_or(&[], |o| o)))
        };
        now == sure
            || truth.maybe.iter().any(|next| {
                (now.places == next.places || now.places == sure.places)
                    && now.tracks.iter().all(|(name, t)| track(next, name, t))
                    && next.tracks.keys().all(|n| now.tracks.contains_key(n) || !sure.tracks.contains_key(n))
            })
    }
}
