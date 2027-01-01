//! Position, maps and tracks. There is no map here, only blank paper: the
//! simulator has a real one.

use super::Fake;
use crate::services::*;

pub struct Nav {
    pub fix: Fix,
    pub trip: Option<Trip>,
    /// The last key of a track, and the area that was asked for.
    pub key: Option<TripKey>,
    pub wish: Option<AreaWish>,
    pub server: hand_ui::Str<128>,
    /// Does the connection to it resist quantum computers?
    pub quantum: Option<bool>,
    place: (World, u8),
    /// Of all maps together; `None`: they never end.
    pub edges: Option<(World, World)>,
    pub(crate) areas: [Option<MapArea>; 4],
    places: [Option<Pin>; 6],
    gone: Option<Pin>,
    tracks: [Option<TrackFile>; 3],
    shown: Option<TrackShown>,
    /// It is a file with places in it.
    from_file: bool,
    pub saving: Saving,
    /// What the area would be that is framed.
    pub plan: AreaPlan,
}

/// Number, degrees up, degrees from north, signal.
const SKY: [(u8, u8, u16, u8); 9] = [
    (5, 32, 20, 42),
    (12, 61, 75, 38),
    (15, 15, 130, 31),
    (18, 46, 200, 35),
    (24, 35, 290, 40),
    (29, 10, 45, 28),
    (68, 7, 250, 22),
    (71, 9, 330, 18),
    (75, 6, 160, 12),
];

impl Nav {
    pub fn new() -> Self {
        let at = LatLon { lat: 510_041_200, lon: -9_912_700 };
        // Outside of the packet's picture of the map.
        let far = |dx: i32, dy: i32, name: &str| {
            let (x, y) = World::new(at).pixel(14);
            Some(Pin { at: World::from_pixel(x + dx, y + dy, 14), name: name.into() })
        };
        let walk = |name: &str, d, bytes| {
            let at = Moment { day: day_number(2026, 12, d), minute: 641 };
            Some(TrackFile { name: name.into(), at, bytes })
        };
        let area = |name: &str, bytes, day| MapArea { name: name.into(), bytes, day, ..MapArea::default() };
        Self {
            fix: Fix { at, accuracy: 4, height: Some(212), speed: 41, course: Some(38), satellites: 6, took: 38 },
            trip: None,
            key: None,
            wish: None,
            server: "http://192.168.1.20:8000/".into(),
            quantum: None,
            place: (World::new(at), 14),
            edges: None,
            areas: [
                Some(area("Ferrow and the lake", 8_400_000, Some(day_number(2026, 12, 12)))),
                Some(area("North coast", 61_000_000, Some(day_number(2026, 11, 3)))),
                Some(MapArea { loading: Some(62), ..area("Ridge walk", 0, None) }),
                Some(MapArea { built_in: Some((0, 5)), ..area("World overview", 0, None) }),
            ],
            places: [
                far(210, -260, "Bench with a view"),
                far(-330, 40, "Where the car is"),
                far(20, 900, "Harbour steps"),
                None,
                None,
                None,
            ],
            gone: None,
            tracks: [
                walk("2026-12-24 10.41", 24, 182_000),
                walk("2026-12-19 14.05", 19, 96_000),
                walk("Ridge walk", 6, 1_240_000),
            ],
            shown: None,
            from_file: false,
            saving: Saving::Done,
            plan: AreaPlan { name: "Ferrow and the lake".into(), bytes: 8_400_000, ..AreaPlan::default() },
        }
    }
}

impl Maps for Fake {
    fn draw_map(&self, _: &MapView, _: &mut dyn FnMut(i32, i32, &[u32; MAP_WORDS])) {}
    fn map_place(&self) -> (World, u8) {
        self.nav.place
    }
    fn set_map_place(&mut self, at: World, zoom: u8) {
        self.nav.place = (at, zoom);
    }
    fn map_credit(&self) -> hand_ui::Str<64> {
        "© OpenStreetMap contributors".into()
    }
    fn fix(&self) -> Option<Fix> {
        self.gps.then_some(self.nav.fix)
    }
    fn satellite(&self, i: usize) -> Option<Satellite> {
        let (number, up, around, signal) = *SKY.get(i).filter(|_| self.gps)?;
        Some(Satellite { number, up, around, signal, used: signal >= 25 })
    }
    fn restart_gps(&mut self) {}
    fn pin(&self, i: usize) -> Option<Pin> {
        // As far from us as in the packet's picture.
        let (dx, dy, name) = *[(58, -64, "Sam"), (-68, -26, "Priya")].get(i)?;
        let (x, y) = World::new(self.nav.fix.at).pixel(14);
        Some(Pin { at: World::from_pixel(x + dx, y + dy, 14), name: name.into() })
    }
    fn place(&self, id: u32) -> Option<Pin> {
        let (dx, dy, name) = *[(140, -120, "Ridge Road"), (0, 330, "Harbour")].get(id as usize)?;
        let (x, y) = World::new(self.nav.fix.at).pixel(14);
        Some(Pin { at: World::from_pixel(x + dx, y + dy, 14), name: name.into() })
    }
    fn named_from(&self, id: u32) -> Option<u8> {
        (id == 1).then_some(11)
    }
    fn map_edges(&self) -> Option<(World, World)> {
        self.nav.edges
    }
    fn area(&self, i: usize) -> Option<MapArea> {
        self.nav.areas.iter().filter(|_| self.card).flatten().nth(i).copied()
    }
    fn area_place(&self, _: usize) -> Option<(World, u8)> {
        Some((World::new(self.nav.fix.at), 12))
    }
    fn update_area(&mut self, i: usize) -> bool {
        if let Some(a) = self.nav.areas.iter_mut().flatten().nth(i).filter(|a| a.built_in.is_none()) {
            a.loading = Some(0);
            return true;
        }
        false
    }
    fn delete_area(&mut self, i: usize) {
        let at = self.nav.areas.iter().enumerate().filter(|a| a.1.is_some()).nth(i).map(|a| a.0);
        if let Some(a) = at {
            self.nav.areas[a] = None;
        }
    }
    fn map_server(&self) -> MapServer {
        MapServer { address: self.nav.server, trouble: "", quantum: self.nav.quantum }
    }
    fn set_map_server(&mut self, address: &str) -> Result<(), &'static str> {
        self.nav.server = address.into();
        Ok(())
    }
    fn map_source(&self, i: usize) -> Option<MapSource> {
        let here = i == 0 && !self.nav.server.is_empty();
        here.then(|| MapSource { name: "Home map server".into(), offline: true, whole: false })
    }
    fn plan_area(&self, _: &AreaWish) -> AreaPlan {
        self.nav.plan
    }
    fn fetch_area(&mut self, w: &AreaWish) {
        self.nav.wish = Some(*w);
    }
    fn trip(&self) -> Option<Trip> {
        self.nav.trip
    }
    fn trip_key(&mut self, k: TripKey) {
        self.nav.key = Some(k);
        match k {
            TripKey::Start => self.nav.trip = Some(Trip::default()),
            TripKey::Finish => self.nav.trip = None,
            TripKey::Pause | TripKey::GoOn => {
                if let Some(t) = &mut self.nav.trip {
                    t.paused = k == TripKey::Pause;
                }
            }
            TripKey::Mark => {}
        }
    }
    fn trip_point(&self, i: usize) -> Option<World> {
        let shape = [(-95, 84), (-79, 56), (-43, 48), (-7, 38), (-1, 20), (0, 0)];
        let (dx, dy) = *shape.get(i).filter(|_| self.nav.trip.is_some())?;
        let (x, y) = World::new(self.nav.fix.at).pixel(14);
        Some(World::from_pixel(x + dx, y + dy, 14))
    }
    fn my_place(&self, i: usize) -> Option<Pin> {
        self.nav.places.get(i).copied().flatten()
    }
    fn keep_place(&mut self, i: Option<usize>, p: &Pin) -> Result<(), PlaceFault> {
        if !self.card {
            return Err(PlaceFault::NoCard);
        }
        if i.is_none() {
            if self.nav.places.iter().all(Option::is_some) {
                return Err(PlaceFault::Full);
            }
            self.nav.places.rotate_right(1);
        }
        self.nav.places[i.unwrap_or(0)] = Some(*p);
        Ok(())
    }
    fn trash_place(&mut self, i: usize) -> bool {
        let all = &mut self.nav.places;
        self.nav.gone = all[i].take();
        all[i..].rotate_left(1);
        true
    }
    fn restore_place(&mut self) -> bool {
        self.nav.gone.take().is_some_and(|p| self.keep_place(None, &p).is_ok())
    }
    fn look_for_tracks(&mut self) {}
    fn track_list(&self) -> Listing {
        if self.card { Listing::Ready } else { Listing::NoCard }
    }
    fn track_file(&self, i: usize) -> Option<TrackFile> {
        self.nav.tracks.get(i).filter(|_| self.card).copied().flatten()
    }
    fn trash_track(&mut self, i: usize) -> Option<u32> {
        self.nav.tracks[i] = None;
        self.nav.tracks[i..].rotate_left(1);
        Some(0)
    }
    fn track_saving(&self) -> Saving {
        self.nav.saving
    }
    fn open_track(&mut self, i: usize) {
        self.nav.from_file = false;
        self.nav.shown = self.track_file(i).map(|t| {
            let (x, y) = World::new(self.nav.fix.at).pixel(14);
            let at = |dx, dy| World::from_pixel(x + dx, y + dy, 14);
            let trip = Trip { paused: false, seconds: 3130, metres: 3420, climb: 148 };
            TrackShown { name: t.name, ready: Some(true), trip, places: 0, from: at(-95, -10), to: at(12, 94) }
        });
    }
    fn open_track_file(&mut self, _: usize) -> bool {
        self.open_track(0);
        if let Some(t) = &mut self.nav.shown {
            (t.name, t.places) = ("ridge walk".into(), 3);
        }
        self.nav.from_file = true;
        true
    }
    fn shown_place(&self, i: usize) -> Option<Pin> {
        let places = [(-79, 66, "Ridge hut"), (0, -10, "Spring"), (12, 94, "Ford")];
        let (dx, dy, name) = *places.get(i).filter(|_| self.nav.from_file)?;
        let (x, y) = World::new(self.nav.fix.at).pixel(14);
        Some(Pin { at: World::from_pixel(x + dx, y + dy, 14), name: name.into() })
    }
    fn track_shown(&self) -> Option<TrackShown> {
        self.nav.shown
    }
    fn shown_point(&self, i: usize) -> Option<World> {
        let shape = [(-95, 94), (-79, 66), (-43, 58), (-7, 48), (-1, 30), (0, -10), (12, 4)];
        let (dx, dy) = *shape.get(i)?;
        let (x, y) = World::new(self.nav.fix.at).pixel(14);
        Some(World::from_pixel(x + dx, y + dy, 14))
    }
}
