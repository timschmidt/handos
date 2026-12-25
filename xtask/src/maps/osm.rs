//! Reading an `.osm.pbf` extract: which features to keep, and their shapes.
use anyhow::Context;
use hand_map::format::{Kind, LatLon, Shape};
use osmpbf::{BlobDecode, BlobReader, Element, ElementReader, RelMemberType};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// A feature in geographic coordinates. A point has one part with one
/// position; an area's parts are closed rings without a repeated last point.
pub struct Item {
    pub kind: Kind,
    pub name: String,
    pub parts: Vec<Vec<LatLon>>,
}

pub struct Extract {
    pub items: Vec<Item>,
    /// Seconds since 1970, 0 if the file does not say.
    pub data_time: u32,
    /// Relations whose rings could not be closed (cut by the extract's edge).
    pub broken: usize,
}

/// What a set of tags means to the map: an area or line kind, a point kind.
/// Something can be both, for example a named park.
#[derive(Default, Clone, Copy, PartialEq, Debug)]
struct Class {
    line: Option<Kind>,
    area: Option<Kind>,
    point: Option<Kind>,
}

fn classify<'a>(tags: impl Iterator<Item = (&'a str, &'a str)>) -> (Class, Option<&'a str>) {
    let (mut c, mut name) = (Class::default(), None);
    let (mut tunnel, mut notable) = (false, false);
    for (k, v) in tags {
        match (k, v) {
            ("name", v) => name = Some(v),
            ("tunnel", v) => tunnel = v != "no",
            ("highway", v) => {
                c.line = c.line.or(match v {
                    "motorway" | "trunk" | "motorway_link" | "trunk_link" => Some(Kind::Motorway),
                    "primary" | "primary_link" => Some(Kind::Primary),
                    "secondary" | "secondary_link" | "tertiary" | "tertiary_link" => Some(Kind::Secondary),
                    "residential" | "unclassified" | "living_street" | "road" | "pedestrian" => Some(Kind::Street),
                    "service" => Some(Kind::Service),
                    "track" => Some(Kind::Track),
                    "path" | "footway" | "cycleway" | "bridleway" | "steps" => Some(Kind::Path),
                    _ => None,
                })
            }
            ("railway", "rail" | "light_rail" | "subway" | "tram" | "narrow_gauge") => c.line = Some(Kind::Rail),
            ("railway", "station" | "halt") => c.point = Some(Kind::Station),
            ("waterway", "river" | "canal" | "stream") => c.line = c.line.or(Some(Kind::Stream)),
            ("natural", "coastline") => c.line = Some(Kind::Coast),
            ("waterway", "riverbank") | ("natural", "water") | ("landuse", "reservoir" | "basin") => {
                c.area = Some(Kind::Water)
            }
            ("natural", "wood" | "scrub") | ("landuse", "forest") => c.area = c.area.or(Some(Kind::Wood)),
            ("leisure", "park" | "garden" | "nature_reserve" | "golf_course" | "pitch")
            | ("landuse", "grass" | "meadow" | "cemetery" | "recreation_ground") => {
                c.area = c.area.or(Some(Kind::Park));
                notable |= k == "leisure" && v != "pitch" && v != "garden";
            }
            ("building", v) if v != "no" => c.area = c.area.or(Some(Kind::Building)),
            ("natural", "peak" | "volcano") => c.point = Some(Kind::Peak),
            ("place", "city") => c.point = Some(Kind::City),
            ("place", "town") => c.point = Some(Kind::Town),
            ("place", "village" | "hamlet") => c.point = Some(Kind::Village),
            ("place", "suburb" | "neighbourhood" | "quarter") => c.point = Some(Kind::Suburb),
            ("amenity", "restaurant" | "cafe" | "fast_food" | "pub" | "bar") => c.point = Some(Kind::Food),
            ("amenity", "hospital" | "clinic" | "pharmacy" | "doctors") => c.point = Some(Kind::Health),
            ("amenity", "drinking_water") => c.point = Some(Kind::Fountain),
            ("amenity", "toilets") => c.point = Some(Kind::Toilet),
            (
                "tourism",
                "hotel" | "hostel" | "motel" | "guest_house" | "camp_site" | "alpine_hut" | "wilderness_hut",
            ) => c.point = Some(Kind::Lodging),
            ("shop", v) if v != "no" && v != "vacant" => c.point = c.point.or(Some(Kind::Shop)),
            (
                "amenity",
                "library" | "school" | "university" | "townhall" | "police" | "post_office" | "theatre"
                | "place_of_worship" | "marketplace",
            )
            | ("tourism", "museum" | "attraction" | "viewpoint") => notable = true,
            _ => {}
        }
    }
    if tunnel {
        c.line = c.line.filter(|k| *k != Kind::Stream && *k != Kind::Rail);
    }
    if name.is_some() && (notable || c.area == Some(Kind::Water)) {
        c.point = c.point.or(Some(Kind::Place));
    }
    // Unnamed shops and restaurants say nothing on a map.
    if name.is_none()
        && matches!(
            c.point,
            Some(Kind::Shop | Kind::Food | Kind::Lodging | Kind::City | Kind::Town | Kind::Village | Kind::Suburb)
        )
    {
        c.point = None;
    }
    (c, name)
}

struct Way {
    class: Class,
    name: String,
    refs: Vec<i64>,
}

/// Join ways end to end into closed rings. Returns the rings and whether
/// every way was used.
fn rings(ways: &[&[i64]]) -> (Vec<Vec<i64>>, bool) {
    let mut left: Vec<Vec<i64>> = ways.iter().filter(|w| w.len() > 1).map(|w| w.to_vec()).collect();
    let (mut done, mut whole) = (Vec::new(), true);
    while let Some(mut ring) = left.pop() {
        while ring.first() != ring.last() {
            let end = *ring.last().unwrap();
            let Some(i) = left.iter().position(|w| w[0] == end || *w.last().unwrap() == end) else { break };
            let mut next = left.swap_remove(i);
            if next[0] != end {
                next.reverse();
            }
            ring.extend(&next[1..]);
        }
        if ring.first() == ring.last() && ring.len() > 3 {
            ring.pop();
            done.push(ring);
        } else {
            whole = false;
        }
    }
    (done, whole)
}

/// A point to hang a name on: the middle of the longest horizontal stretch
/// inside the area at half its height. Unlike the centroid it is always
/// inside.
fn label_point(parts: &[Vec<LatLon>]) -> Option<LatLon> {
    let lats = parts.iter().flatten().map(|p| i64::from(p.lat));
    let lat = (lats.clone().min()? + lats.max()?) / 2;
    let mut cuts = Vec::new();
    for ring in parts {
        for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            let (a, b) = if a.lat <= b.lat { (a, b) } else { (b, a) };
            if i64::from(a.lat) <= lat && lat < i64::from(b.lat) {
                let t = (lat - i64::from(a.lat)) as f64 / (i64::from(b.lat) - i64::from(a.lat)) as f64;
                cuts.push(a.lon + ((f64::from(b.lon) - f64::from(a.lon)) * t) as i32);
            }
        }
    }
    cuts.sort_unstable();
    let widest = cuts.as_chunks::<2>().0.iter().max_by_key(|c| i64::from(c[1]) - i64::from(c[0]))?;
    Some(LatLon { lat: lat as i32, lon: ((i64::from(widest[0]) + i64::from(widest[1])) / 2) as i32 })
}

pub fn read(path: &Path) -> anyhow::Result<Extract> {
    let open = || ElementReader::from_path(path).with_context(|| path.display().to_string());
    let mut data_time = 0;
    for blob in BlobReader::from_path(path)? {
        if let BlobDecode::OsmHeader(h) = blob?.decode()? {
            data_time = h.osmosis_replication_timestamp().and_then(|t| t.try_into().ok()).unwrap_or(0);
            break;
        }
    }

    // Relations come last in the file but decide which ways are needed, and
    // ways which nodes: three passes, each keeping only what the next needs.
    let mut relations = Vec::new();
    open()?.for_each(|e| {
        if let Element::Relation(r) = e {
            let (class, name) = classify(r.tags());
            if class.area.is_some() && r.tags().any(|t| t == ("type", "multipolygon")) {
                let members: Vec<i64> =
                    r.members().filter(|m| m.member_type == RelMemberType::Way).map(|m| m.member_id).collect();
                relations.push((class, name.unwrap_or("").to_owned(), members));
            }
        }
    })?;
    let member: HashSet<i64> = relations.iter().flat_map(|r| &r.2).copied().collect();

    let mut ways = HashMap::new();
    open()?.for_each(|e| {
        if let Element::Way(w) = e {
            let (class, name) = classify(w.tags());
            if class != Class::default() || member.contains(&w.id()) {
                ways.insert(w.id(), Way { class, name: name.unwrap_or("").to_owned(), refs: w.refs().collect() });
            }
        }
    })?;
    let needed: HashSet<i64> = ways.values().flat_map(|w| &w.refs).copied().collect();

    let mut items = Vec::new();
    let mut nodes = HashMap::with_capacity(needed.len());
    {
        let mut node = |id: i64, at: LatLon, class: Class, name: Option<&str>| {
            if needed.contains(&id) {
                nodes.insert(id, at);
            }
            if let Some(kind) = class.point {
                items.push(Item { kind, name: name.unwrap_or("").to_owned(), parts: vec![vec![at]] });
            }
        };
        open()?.for_each(|e| match e {
            Element::Node(n) => {
                let (c, name) = classify(n.tags());
                node(n.id(), LatLon { lat: n.decimicro_lat(), lon: n.decimicro_lon() }, c, name);
            }
            Element::DenseNode(n) => {
                let (c, name) = classify(n.tags());
                node(n.id(), LatLon { lat: n.decimicro_lat(), lon: n.decimicro_lon() }, c, name);
            }
            _ => {}
        })?;
    }

    let place = |refs: &[i64]| -> Vec<LatLon> { refs.iter().filter_map(|r| nodes.get(r).copied()).collect() };
    let mut area = |class: Class, name: &str, parts: Vec<Vec<LatLon>>| {
        if let (Some(kind), Some(at)) = (class.point, label_point(&parts)) {
            items.push(Item { kind, name: name.to_owned(), parts: vec![vec![at]] });
        }
        if let Some(kind) = class.area {
            items.push(Item { kind, name: String::new(), parts });
        }
    };
    let mut broken = 0;
    for (class, name, members) in &relations {
        let refs: Vec<&[i64]> = members.iter().filter_map(|m| ways.get(m)).map(|w| w.refs.as_slice()).collect();
        let (rings, whole) = rings(&refs);
        broken += usize::from(!whole || refs.len() < members.len());
        area(*class, name, rings.iter().map(|r| place(r)).filter(|r| r.len() > 2).collect());
    }
    let mut ids: Vec<&i64> = ways.keys().collect();
    ids.sort_unstable(); // The same extract always gives the same file.
    for id in &ids {
        let w = &ways[id];
        let closed = w.refs.len() > 3 && w.refs.first() == w.refs.last();
        if closed && (w.class.area.is_some() || w.class.point.is_some()) {
            let ring = place(&w.refs[1..]);
            if ring.len() > 2 {
                area(w.class, &w.name, vec![ring]);
            }
        }
    }
    for id in ids {
        let w = &ways[id];
        if let Some(kind) = w.class.line {
            let line = place(&w.refs);
            if line.len() > 1 {
                debug_assert_eq!(kind.shape(), Shape::Line);
                items.push(Item { kind, name: w.name.clone(), parts: vec![line] });
            }
        }
    }
    Ok(Extract { items, data_time, broken })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes() {
        let c = |t: &[(&'static str, &'static str)]| classify(t.iter().copied()).0;
        assert_eq!(c(&[("highway", "trunk")]).line, Some(Kind::Motorway));
        assert_eq!(
            c(&[("leisure", "park"), ("name", "A")]),
            Class { line: None, area: Some(Kind::Park), point: Some(Kind::Place) }
        );
        assert_eq!(c(&[("leisure", "park")]).point, None);
        assert_eq!(c(&[("waterway", "stream"), ("tunnel", "culvert")]), Class::default());
        assert_eq!(c(&[("highway", "primary"), ("tunnel", "yes")]).line, Some(Kind::Primary));
        assert_eq!(c(&[("shop", "bakery")]), Class::default());
        assert_eq!(c(&[("building", "no")]), Class::default());
    }

    #[test]
    fn rings_join_in_any_order_and_direction() {
        let (r, whole) = rings(&[&[1, 2, 3], &[5, 4, 3], &[5, 1], &[7, 8, 9, 7]]);
        assert!(whole);
        let mut n: Vec<usize> = r.iter().map(Vec::len).collect();
        n.sort();
        assert_eq!(n, [3, 5]);
        assert!(!rings(&[&[1, 2, 3]]).1);
    }

    #[test]
    fn label_is_inside_a_horseshoe() {
        let p = |lon, lat| LatLon { lat, lon };
        // Open to the north; its centroid lies in the gap.
        let u = vec![p(0, 0), p(100, 0), p(100, 100), p(80, 100), p(80, 20), p(20, 20), p(20, 100), p(0, 100)];
        let at = label_point(&[u]).unwrap();
        assert!(at.lat == 50 && (at.lon == 10 || at.lon == 90));
    }
}
