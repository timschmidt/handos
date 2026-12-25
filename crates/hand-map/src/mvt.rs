//! Mapbox vector tiles (version 2) with the layers of the Protomaps basemap,
//! as a source of map features.
//!
//! Written from the public descriptions of both (mapbox/vector-tile-spec and
//! docs.protomaps.com/basemaps/layers). Tiles use the same 4096 units as
//! ours, so a feature needs no projection.

use crate::format::{EXTENT, Kind, Shape, unzigzag};

/// One field of a protocol buffer.
enum Field<'a> {
    Number(u64),
    Bytes(&'a [u8]),
}

/// Reads fields; stops at the first damage.
#[derive(Clone, Copy)]
struct Fields<'a>(&'a [u8]);

fn varint(b: &mut &[u8]) -> Option<u64> {
    let mut v = 0;
    for shift in (0..64).step_by(7) {
        let (&first, rest) = b.split_first()?;
        *b = rest;
        v |= u64::from(first & 0x7f) << shift;
        if first < 0x80 {
            return Some(v);
        }
    }
    None
}

impl<'a> Iterator for Fields<'a> {
    type Item = (u64, Field<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        let key = varint(&mut self.0)?;
        let mut take = |n: usize| {
            let (a, rest) = self.0.split_at_checked(n)?;
            self.0 = rest;
            Some(a)
        };
        let field = match key & 7 {
            0 => Field::Number(varint(&mut self.0)?),
            1 => Field::Bytes(take(8)?),
            2 => {
                let n = varint(&mut self.0)?;
                let (a, rest) = self.0.split_at_checked(usize::try_from(n).ok()?)?;
                self.0 = rest;
                Field::Bytes(a)
            }
            5 => Field::Bytes(take(4)?),
            _ => return None,
        };
        Some((key >> 3, field))
    }
}

/// The attributes that are read. Older basemaps put `pmap:` before some.
const KEYS: [&str; 8] = ["kind", "kind_detail", "name", "ref", "is_link", "population", "service", "is_tunnel"];
const KIND: usize = 0;
const DETAIL: usize = 1;
const NAME: usize = 2;
const REF: usize = 3;
const LINK: usize = 4;
const PEOPLE: usize = 5;
const SERVICE: usize = 6;
const TUNNEL: usize = 7;

#[derive(Clone, Copy)]
pub struct Layer<'a> {
    body: &'a [u8],
    pub name: &'a str,
    extent: i32,
    /// Index in the layer's own list for each of [`KEYS`].
    keys: [Option<u32>; KEYS.len()],
}

/// The layers of an unpacked tile.
pub fn layers(tile: &[u8]) -> impl Iterator<Item = Layer<'_>> {
    Fields(tile).filter_map(|f| match f {
        (3, Field::Bytes(body)) => Some(Layer::new(body)),
        _ => None,
    })
}

/// An attribute's value.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Value<'a> {
    None,
    Text(&'a str),
    Number(u64),
}

/// A feature in our terms.
#[derive(Clone, Copy)]
pub struct Feature<'a> {
    pub kind: Kind,
    pub name: &'a str,
    /// Road number.
    pub number: &'a str,
    pub people: u32,
    /// The first zoom at which it is wanted; 0 leaves that to its kind.
    pub from: u8,
    geometry: &'a [u8],
    extent: i32,
}

impl<'a> Layer<'a> {
    fn new(body: &'a [u8]) -> Self {
        let mut l = Self { body, name: "", extent: EXTENT, keys: [None; KEYS.len()] };
        let mut n = 0;
        for f in Fields(body) {
            match f {
                (1, Field::Bytes(b)) => l.name = core::str::from_utf8(b).unwrap_or(""),
                (3, Field::Bytes(b)) => {
                    let b = b.strip_prefix(b"pmap:").unwrap_or(b);
                    if let Some(k) = KEYS.iter().position(|k| k.as_bytes() == b) {
                        l.keys[k] = Some(n);
                    }
                    n += 1;
                }
                (5, Field::Number(v)) => l.extent = v.clamp(1, 1 << 20) as i32,
                _ => {}
            }
        }
        l
    }

    /// How many values [`Layer::find_values`] needs room for.
    pub fn values(&self) -> usize {
        Fields(self.body).filter(|f| f.0 == 4).count()
    }

    /// Note where each value is, so that features can be read quickly. Values
    /// for which `room` is too short are taken as missing.
    pub fn find_values<'r>(&self, room: &'r mut [u32]) -> &'r [u32] {
        let mut n = 0;
        let mut f = Fields(self.body);
        loop {
            let at = self.body.len() - f.0.len();
            match f.next() {
                Some((4, _)) if n < room.len() => {
                    room[n] = at as u32;
                    n += 1;
                }
                Some(_) => {}
                None => return &room[..n],
            }
        }
    }

    fn value(&self, index: &[u32], n: u32) -> Value<'a> {
        let bytes = index.get(n as usize).and_then(|&at| Fields(self.body.get(at as usize..)?).next());
        let Some((4, Field::Bytes(b))) = bytes else { return Value::None };
        match Fields(b).next() {
            Some((1, Field::Bytes(b))) => core::str::from_utf8(b).map_or(Value::None, Value::Text),
            // Some writers store whole numbers as doubles.
            Some((3, Field::Bytes(b))) => {
                b.try_into().map_or(Value::None, |b| Value::Number(f64::from_le_bytes(b) as u64))
            }
            Some((4 | 5 | 7, Field::Number(v))) => Value::Number(v),
            Some((6, Field::Number(v))) => Value::Number(v >> 1),
            _ => Value::None,
        }
    }

    /// The features that a map shows; `index` is from [`Layer::find_values`].
    pub fn features(&self, index: &'a [u32]) -> impl Iterator<Item = Feature<'a>> + use<'a> {
        let layer = *self;
        Fields(self.body).filter_map(move |f| match f {
            (2, Field::Bytes(b)) => layer.feature(b, index),
            _ => None,
        })
    }

    /// Where each feature is, for [`Layer::feature_at`].
    pub fn places(&self) -> impl Iterator<Item = u32> + use<'a> {
        let body = self.body;
        let mut f = Fields(body);
        core::iter::from_fn(move || {
            loop {
                let at = body.len() - f.0.len();
                if f.next()?.0 == 2 {
                    return Some(at as u32);
                }
            }
        })
    }

    /// One feature, if a map shows it.
    pub fn feature_at(&self, place: u32, index: &[u32]) -> Option<Feature<'a>> {
        match Fields(self.body.get(place as usize..)?).next()? {
            (2, Field::Bytes(b)) => self.feature(b, index),
            _ => None,
        }
    }

    fn feature(&self, b: &'a [u8], index: &[u32]) -> Option<Feature<'a>> {
        let (mut tags, mut shape, mut geometry) = (&[][..], 0, &[][..]);
        for f in Fields(b) {
            match f {
                (2, Field::Bytes(b)) => tags = b,
                (3, Field::Number(v)) => shape = v,
                (4, Field::Bytes(b)) => geometry = b,
                _ => {}
            }
        }
        let mut v = [Value::None; KEYS.len()];
        while let (Some(key), Some(value)) = (varint(&mut tags), varint(&mut tags)) {
            if let Some(k) = self.keys.iter().position(|&k| k.is_some_and(|k| u64::from(k) == key)) {
                v[k] = self.value(index, value as u32);
            }
        }
        let shape = match shape {
            1 => Shape::Point,
            2 => Shape::Line,
            3 => Shape::Area,
            _ => return None,
        };
        let text = |k: usize| if let Value::Text(s) = v[k] { s } else { "" };
        let on = |k: usize| matches!(v[k], Value::Number(1..) | Value::Text("yes" | "true"));
        let (kind, from) = match (self.name, shape) {
            // Waters carry their names as points beside the areas.
            ("water" | "physical_point", Shape::Point) => match text(KIND) {
                "swimming_pool" | "fountain" | "other" => return None,
                _ => (Kind::Lake, 0),
            },
            ("water", Shape::Area) => match text(KIND) {
                "swimming_pool" | "fountain" | "ditch" | "drain" => return None,
                _ => (Kind::Water, 0),
            },
            (layer, _) => kind(layer, text(KIND), text(DETAIL), on(LINK), on(TUNNEL), text(SERVICE))?,
        };
        if kind.shape() != shape {
            // Also the middles of buildings and parks, which come as points.
            return None;
        }
        let people = if let Value::Number(n) = v[PEOPLE] { n.min(u32::MAX.into()) as u32 } else { 0 };
        Some(Feature { kind, name: text(NAME), number: text(REF), people, from, geometry, extent: self.extent })
    }
}

/// Our kind for the attributes of a feature, and its first zoom.
fn kind(layer: &str, kind: &str, detail: &str, link: bool, tunnel: bool, service: &str) -> Option<(Kind, u8)> {
    use Kind::*;
    let plain = |k| Some((k, 0));
    // Basemaps before version 4 say it here.
    let (detail, link) = detail.strip_suffix("_link").map_or((detail, link), |d| (d, true));
    match layer {
        // Lines; areas and points are dealt with before.
        "water" | "physical_line" if !tunnel => match (kind, detail) {
            ("river", _) | ("water" | "other", "river") => plain(River),
            ("canal", _) | ("water" | "other", "canal") => Some((River, 13)),
            ("stream", _) | ("water" | "other", "stream") => plain(Stream),
            _ => None,
        },
        "landuse" | "landcover" | "natural" => match kind {
            "wood" | "forest" | "scrub" => plain(Wood),
            "park" | "garden" | "nature_reserve" | "national_park" | "golf_course" | "pitch" | "grass" | "meadow"
            | "cemetery" | "recreation_ground" | "grassland" | "village_green" | "allotments" => plain(Park),
            _ => None,
        },
        "buildings" if kind != "address" && kind != "building_part" => plain(Building),
        "boundaries" if matches!(kind, "country" | "region") || matches!(detail, "2" | "4") => plain(Border),
        "transit" | "roads" => match (kind, detail) {
            ("rail", "disused" | "abandoned" | "construction" | "turntable" | "miniature") => None,
            ("rail", _) if !tunnel => Some((Rail, if service.is_empty() { 0 } else { 15 })),
            ("highway", _) | (_, "trunk") if link => Some((Secondary, 13)),
            ("highway", _) | (_, "trunk") => plain(Motorway),
            (_, "primary") if link => Some((Secondary, 13)),
            (_, "primary") => plain(Primary),
            (_, "secondary" | "tertiary") if link => plain(Street),
            (_, "secondary" | "tertiary") => plain(Secondary),
            (_, "service") => plain(Service),
            (_, "track") => plain(Track),
            ("path", "sidewalk" | "crossing" | "corridor") => None,
            (_, "pedestrian" | "living_street") => plain(Street),
            ("path", _) => plain(Path),
            ("minor_road", _) => plain(Street),
            ("major_road", _) => plain(Primary),
            ("medium_road", _) => plain(Secondary),
            _ => None,
        },
        "places" => match (kind, detail) {
            ("locality" | "city" | "town" | "village" | "hamlet", "city") => plain(City),
            ("locality" | "city" | "town" | "village" | "hamlet", "town") => plain(Town),
            ("locality", "village") => plain(Village),
            ("city" | "town", _) => plain(Town),
            ("locality" | "village" | "hamlet", _) => Some((Village, 13)),
            ("macrohood" | "neighbourhood", _) => plain(Suburb),
            _ => None,
        },
        "pois" => plain(match kind {
            "peak" | "volcano" => Peak,
            "station" | "train_station" | "halt" => Station,
            "restaurant" | "cafe" | "fast_food" | "pub" | "bar" => Food,
            "hospital" | "clinic" | "pharmacy" | "doctors" => Health,
            "drinking_water" => Fountain,
            "toilets" => Toilet,
            "hotel" | "hostel" | "motel" | "guest_house" | "camp_site" | "alpine_hut" | "wilderness_hut" => Lodging,
            "supermarket" | "convenience" | "bakery" | "books" | "butcher" | "greengrocer" | "grocery" | "shop"
            | "mall" | "marketplace" | "clothes" | "electronics" | "beauty" | "hairdresser" => Shop,
            "park" | "forest" | "nature_reserve" | "national_park" | "cemetery" | "golf_course" | "garden" => Green,
            "library" | "school" | "university" | "college" | "townhall" | "police" | "post_office" | "theatre"
            | "place_of_worship" | "museum" | "attraction" | "viewpoint" | "landmark" => Place,
            _ => return None,
        }),
        _ => None,
    }
}

impl Feature<'_> {
    /// Call `f(part, x, y)` for every point, in our tile units. Rings do not
    /// repeat their first point.
    pub fn points(&self, mut f: impl FnMut(usize, i32, i32)) {
        let mut g = self.geometry;
        let (mut x, mut y, mut part) = (0i32, 0i32, 0usize);
        let unit = |v: i32| (i64::from(v) * i64::from(EXTENT) / i64::from(self.extent)) as i32;
        let mut started = false;
        while let Some(command) = varint(&mut g) {
            let (what, times) = (command & 7, command >> 3);
            if what == 7 {
                continue;
            }
            for _ in 0..times {
                let (Some(dx), Some(dy)) = (varint(&mut g), varint(&mut g)) else { return };
                x = x.wrapping_add(unzigzag(dx as u32));
                y = y.wrapping_add(unzigzag(dy as u32));
                // Every point of a multipoint is a move, and a part.
                if what == 1 && core::mem::replace(&mut started, true) {
                    part += 1;
                }
                f(part, unit(x), unit(y));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(out: &mut Vec<u8>, mut v: u64) {
        while v > 127 {
            out.push(v as u8 | 128);
            v >>= 7;
        }
        out.push(v as u8);
    }
    fn bytes(out: &mut Vec<u8>, field: u64, b: &[u8]) {
        put(out, field << 3 | 2);
        put(out, b.len() as u64);
        out.extend(b);
    }
    fn packed(v: &[u64]) -> Vec<u8> {
        let mut out = Vec::new();
        v.iter().for_each(|&v| put(&mut out, v));
        out
    }

    /// A layer "roads" with a street of three points and an unknown thing.
    fn sample() -> Vec<u8> {
        let mut layer = Vec::new();
        let zig = |v: i32| u64::from((v << 1 ^ v >> 31) as u32);
        let mut street = Vec::new();
        bytes(&mut street, 2, &packed(&[1, 1, 0, 0, 2, 2, 3, 3]));
        street.extend([3 << 3, 2]);
        // The example of the specification: move to 2,2; lines to 2,10 and 10,10; move to 1,1; line to 3,5.
        let g = [9, 4, 4, 18, 0, 16, 16, 0, 9, zig(-9), zig(-9), 10, zig(2), zig(4)];
        bytes(&mut street, 4, &packed(&g));
        let mut odd = Vec::new();
        bytes(&mut odd, 2, &packed(&[0, 1, 77, 3, 1, 99]));
        odd.extend([3 << 3, 2]);
        bytes(&mut layer, 2, &street);
        bytes(&mut layer, 2, &odd);
        for k in ["pmap:kind", "name", "population", "kind_detail"] {
            bytes(&mut layer, 3, k.as_bytes());
        }
        for v in ["minor_road", "Mill Lane"] {
            let mut b = Vec::new();
            bytes(&mut b, 1, v.as_bytes());
            bytes(&mut layer, 4, &b);
        }
        bytes(&mut layer, 4, &[5 << 3, 200, 1]);
        bytes(&mut layer, 4, &{
            let mut b = Vec::new();
            bytes(&mut b, 1, b"residential");
            b
        });
        layer.extend([5 << 3, 0x80, 0x20]);
        bytes(&mut layer, 1, b"roads");
        let mut tile = Vec::new();
        bytes(&mut tile, 3, &layer);
        tile
    }

    #[test]
    fn reads_a_layer() {
        let tile = sample();
        let l = layers(&tile).next().unwrap();
        assert_eq!((l.name, l.values()), ("roads", 4));
        let mut room = [0; 8];
        let index = l.find_values(&mut room);
        let all: Vec<Feature> = l.features(index).collect();
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].kind, all[0].name, all[0].people), (Kind::Street, "Mill Lane", 200));
        let mut p = Vec::new();
        all[0].points(|part, x, y| p.push((part, x, y)));
        assert_eq!(p, [(0, 2, 2), (0, 2, 10), (0, 10, 10), (1, 1, 1), (1, 3, 5)]);
        // Without room for the values nothing is known, and nothing breaks.
        assert_eq!(l.features(&[]).count(), 0);
    }

    #[test]
    fn kinds() {
        let k = |l, k, d| kind(l, k, d, false, false, "").map(|k| k.0);
        assert_eq!(k("roads", "major_road", "secondary"), Some(Kind::Secondary));
        assert_eq!(k("roads", "highway", "motorway"), Some(Kind::Motorway));
        assert_eq!(k("roads", "path", "footway"), Some(Kind::Path));
        assert_eq!(k("roads", "path", "sidewalk"), None);
        assert_eq!(k("roads", "path", "pedestrian"), Some(Kind::Street));
        assert_eq!(k("roads", "major_road", "trunk_link"), Some(Kind::Secondary));
        assert_eq!(k("places", "locality", "locality"), Some(Kind::Village));
        assert_eq!(k("water", "river", ""), Some(Kind::River));
        assert_eq!(k("water", "water", "stream"), Some(Kind::Stream));
        assert_eq!(k("places", "locality", "city"), Some(Kind::City));
        assert_eq!(k("earth", "earth", ""), None);
        assert_eq!(kind("roads", "highway", "motorway", true, false, ""), Some((Kind::Secondary, 13)));
    }

    #[test]
    fn damaged_tiles_never_panic() {
        let good = sample();
        let mut s = 1u32;
        for _ in 0..20_000 {
            let mut t = good.clone();
            for _ in 0..3 {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = (s >> 8) as usize % t.len();
                t[at] = s as u8;
            }
            t.truncate(t.len() - (s >> 20) as usize % 4);
            for l in layers(&t) {
                let mut room = [0; 4];
                let index = l.find_values(&mut room);
                l.features(index).for_each(|f| f.points(|_, _, _| {}));
            }
        }
    }
}
