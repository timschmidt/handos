//! Reading an `.osm.pbf` extract: which features to keep, and their shapes.
//!
//! The file is read three times: relations, which come last but decide which
//! ways are needed; nodes; ways. Features go out as they are found, so memory
//! holds the positions of the nodes and what the caller keeps.
use super::nodes::Nodes;
use anyhow::{Context, bail, ensure};
use hand_map::format::{Kind, LatLon, Shape};
use osmpbf::{Blob, BlobDecode, BlobReader, Element, PrimitiveBlock, RelMemberType};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// A feature in geographic coordinates. A point has one part with one
/// position; an area's parts are closed rings without a repeated last point.
#[derive(Clone, Debug)]
pub struct Item {
    pub kind: Kind,
    pub name: String,
    /// Road number, if it has one.
    pub number: String,
    /// The first zoom at which it is wanted; 0 leaves that to its kind.
    pub from: u8,
    pub size: Size,
    pub parts: Vec<Vec<LatLon>>,
}

/// What decides between names of the same kind.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Size {
    #[default]
    None,
    People(u32),
    /// Width and height in 1e-7 degrees that an area offers for its name.
    Room(i32, i32),
}

impl Item {
    pub fn new(kind: Kind, name: &str, parts: Vec<Vec<LatLon>>) -> Self {
        Self { kind, name: name.to_owned(), number: String::new(), from: 0, size: Size::None, parts }
    }
}

/// What the extract says about itself, and what could not be used.
#[derive(Default)]
pub struct Summary {
    /// Seconds since 1970, 0 if the file does not say.
    pub data_time: u32,
    /// West, south, east, north.
    pub bbox: Option<[f64; 4]>,
    /// Relations whose rings could not be closed (cut by the extract's edge).
    pub broken: usize,
    /// Coastline ways: land on the left, water on the right.
    pub coast: Vec<Vec<LatLon>>,
    /// Memory for the positions of the nodes.
    pub node_bytes: usize,
}

/// What a set of tags means to the map: an area or line kind, a point kind.
/// Something can be both, for example a named park.
#[derive(Default, Clone, Copy, PartialEq, Debug)]
struct Class<'a> {
    line: Option<Kind>,
    area: Option<Kind>,
    point: Option<Kind>,
    name: &'a str,
    number: &'a str,
    from: u8,
    people: u32,
}

impl Class<'_> {
    fn is_empty(&self) -> bool {
        self.line.is_none() && self.area.is_none() && self.point.is_none()
    }

    fn without_text(&self) -> Class<'static> {
        let Class { line, area, point, from, people, .. } = *self;
        Class { line, area, point, from, people, name: "", number: "" }
    }
}

fn classify<'a>(tags: impl Iterator<Item = (&'a str, &'a str)>) -> Class<'a> {
    let mut c = Class::default();
    let (mut tunnel, mut notable, mut natural, mut square) = (false, false, false, false);
    for (k, v) in tags {
        match (k, v) {
            ("name", v) => c.name = v,
            // "US 50;MD 2": the first is the most important.
            ("ref", v) => c.number = v.split(';').next().unwrap_or(v).trim(),
            ("tunnel", v) => tunnel = v != "no",
            ("area", "yes") => square = true,
            // Beside a street that is drawn anyway.
            ("footway", "sidewalk" | "crossing" | "traffic_island" | "access_aisle") => c.from = u8::MAX,
            ("service", "yard" | "siding" | "spur" | "crossover") => c.from = c.from.max(15),
            ("population", v) => c.people = v.parse().unwrap_or(0),
            ("highway", v) => {
                c.line = c.line.or(match v {
                    "motorway" | "trunk" => Some(Kind::Motorway),
                    "primary" => Some(Kind::Primary),
                    "secondary" | "tertiary" | "motorway_link" | "trunk_link" | "primary_link" => Some(Kind::Secondary),
                    "residential" | "unclassified" | "living_street" | "road" | "pedestrian" | "secondary_link"
                    | "tertiary_link" => Some(Kind::Street),
                    "service" => Some(Kind::Service),
                    "track" => Some(Kind::Track),
                    "path" | "footway" | "cycleway" | "bridleway" | "steps" => Some(Kind::Path),
                    _ => None,
                });
                if v == "tertiary" || v.ends_with("_link") {
                    c.from = c.from.max(if v == "tertiary" { 11 } else { 13 });
                }
            }
            ("railway", "rail" | "light_rail" | "subway" | "tram" | "narrow_gauge") => c.line = Some(Kind::Rail),
            ("railway", "station" | "halt") => c.point = Some(Kind::Station),
            ("waterway", "river") => c.line = c.line.or(Some(Kind::River)),
            ("waterway", "canal") => {
                c.line = c.line.or(Some(Kind::River));
                c.from = c.from.max(13);
            }
            ("waterway", "stream") => c.line = c.line.or(Some(Kind::Stream)),
            ("natural", "coastline") => c.line = Some(Kind::Coast),
            ("waterway", "riverbank") | ("natural", "water") | ("landuse", "reservoir" | "basin") => {
                c.area = Some(Kind::Water)
            }
            ("natural", "wood" | "scrub") | ("landuse", "forest") => {
                c.area = c.area.or(Some(Kind::Wood));
                natural = true;
            }
            ("leisure", "park" | "garden" | "nature_reserve" | "golf_course" | "pitch")
            | ("landuse", "grass" | "meadow" | "cemetery" | "recreation_ground") => {
                c.area = c.area.or(Some(Kind::Park));
                natural |= !matches!(v, "pitch" | "garden" | "grass" | "meadow");
            }
            ("building", v) if v != "no" => c.area = c.area.or(Some(Kind::Building)),
            ("natural", "peak" | "volcano") => c.point = Some(Kind::Peak),
            ("place", "city") => c.point = Some(Kind::City),
            ("place", "town") => c.point = Some(Kind::Town),
            ("place", "village") => c.point = Some(Kind::Village),
            ("place", "hamlet") => {
                c.point = Some(Kind::Village);
                c.from = c.from.max(13);
            }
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
        c.line = c.line.filter(|k| !matches!(k, Kind::Stream | Kind::River | Kind::Rail));
    }
    if square {
        // The edge of a square is not a street.
        c.line = None;
    }
    if c.name.is_empty() {
        // Without a name these say nothing on a map.
        c.point =
            c.point.filter(|k| matches!(k, Kind::Peak | Kind::Station | Kind::Fountain | Kind::Toilet | Kind::Health));
    } else if notable {
        c.point = c.point.or(Some(Kind::Place));
    } else if c.area == Some(Kind::Water) {
        c.point = c.point.or(Some(Kind::Lake));
    } else if natural {
        c.point = c.point.or(Some(Kind::Green));
    }
    if c.from == u8::MAX { Class::default() } else { c }
}

/// Join ways end to end into closed rings, by position. Returns the rings
/// and whether every way was used.
fn rings(ways: &[&[LatLon]]) -> (Vec<Vec<LatLon>>, bool) {
    let mut left: Vec<Option<Vec<LatLon>>> = ways.iter().filter(|w| w.len() > 1).map(|w| Some(w.to_vec())).collect();
    let mut ends: HashMap<LatLon, Vec<usize>> = HashMap::new();
    for (i, w) in left.iter().enumerate() {
        let w = w.as_ref().expect("not taken yet");
        ends.entry(w[0]).or_default().push(i);
        ends.entry(w[w.len() - 1]).or_default().push(i);
    }
    let (mut done, mut whole) = (Vec::new(), true);
    for i in 0..left.len() {
        let Some(mut ring) = left[i].take() else { continue };
        while ring.first() != ring.last() {
            let end = ring[ring.len() - 1];
            let Some(mut next) = ends[&end].iter().find_map(|&j| left[j].take()) else { break };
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

/// A point to hang a name on, and the room there: the middle of the widest
/// horizontal stretch inside the area, at one of several heights. Unlike the
/// centroid it is always inside.
fn label_point(parts: &[Vec<LatLon>]) -> Option<(LatLon, Size)> {
    let lats = parts.iter().flatten().map(|p| i64::from(p.lat));
    let (low, high) = (lats.clone().min()?, lats.max()?);
    let mut best: Option<(i64, LatLon)> = None;
    // The middle first, so that it wins in a rectangle.
    for k in [8, 7, 9, 6, 10, 5, 11, 4, 12] {
        let lat = low + (high - low) * k / 16;
        let mut cuts = Vec::new();
        for ring in parts {
            for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
                let (a, b) = if a.lat <= b.lat { (a, b) } else { (b, a) };
                if i64::from(a.lat) <= lat && lat < i64::from(b.lat) {
                    let t = (lat - i64::from(a.lat)) as f64 / (i64::from(b.lat) - i64::from(a.lat)) as f64;
                    cuts.push(i64::from(a.lon) + ((f64::from(b.lon) - f64::from(a.lon)) * t) as i64);
                }
            }
        }
        cuts.sort_unstable();
        for c in cuts.as_chunks::<2>().0 {
            let w = c[1] - c[0];
            if best.is_none_or(|b| w > b.0 + b.0 / 20) {
                best = Some((w, LatLon { lat: lat as i32, lon: ((c[0] + c[1]) / 2) as i32 }));
            }
        }
    }
    let (w, at) = best?;
    let clip = |v: i64| v.min(i32::MAX.into()) as i32;
    Some((at, Size::Room(clip(w), clip(high - low))))
}

/// Features of an area: its fill, and a name or symbol in it.
fn area(c: &Class, parts: Vec<Vec<LatLon>>, out: &mut impl FnMut(Item)) {
    if let Some(kind) = c.point
        && let Some((at, room)) = label_point(&parts)
    {
        let size = if matches!(kind, Kind::Lake | Kind::Green) { room } else { Size::People(c.people) };
        out(Item { size, from: c.from, ..Item::new(kind, c.name, vec![vec![at]]) });
    }
    if let Some(kind) = c.area {
        out(Item::new(kind, "", parts));
    }
}

/// Run `work` on the blocks that `wanted` names, in parallel, and hand the
/// results over in the order of the file.
fn blocks<T: Send>(
    path: &Path,
    wanted: impl Fn(usize) -> bool,
    work: impl Fn(&PrimitiveBlock) -> T + Sync,
    mut take: impl FnMut(T) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let mut reader = BlobReader::from_path(path).with_context(|| path.display().to_string())?;
    let mut n = 0;
    loop {
        let mut batch: Vec<Blob> = Vec::new();
        while batch.len() < 4 * rayon::current_num_threads() {
            let Some(blob) = reader.next() else { break };
            let blob = blob.with_context(|| format!("{} is damaged or cut short", path.display()))?;
            if blob.get_type() == osmpbf::BlobType::OsmData {
                if wanted(n) {
                    batch.push(blob);
                }
                n += 1;
            }
        }
        if batch.is_empty() {
            return Ok(());
        }
        let done: Vec<anyhow::Result<T>> = batch.par_iter().map(|b| Ok(work(&b.to_primitiveblock()?))).collect();
        done.into_iter().try_for_each(|t| take(t?))?;
    }
}

struct Relation {
    class: Class<'static>,
    name: String,
    members: Vec<i64>,
}

/// Read an extract. `keep` turns a feature into what the caller wants of it,
/// on many threads; `take` gets the results in the order of the file.
pub fn read<T: Send>(
    path: &Path,
    keep: impl Fn(Vec<Item>) -> T + Sync,
    mut take: impl FnMut(T) -> anyhow::Result<()>,
) -> anyhow::Result<Summary> {
    let mut out = Summary::default();
    for blob in BlobReader::from_path(path).with_context(|| path.display().to_string())? {
        if let BlobDecode::OsmHeader(h) = blob?.decode()? {
            out.data_time = h.osmosis_replication_timestamp().and_then(|t| t.try_into().ok()).unwrap_or(0);
            out.bbox = h.bbox().map(|b| [b.left, b.bottom, b.right, b.top]);
            if let Some(f) =
                h.required_features().iter().find(|f| !matches!(f.as_str(), "OsmSchema-V0.6" | "DenseNodes"))
            {
                bail!("the extract needs a reader that knows \"{f}\"");
            }
            break;
        }
    }

    // What each block holds, so that later passes unpack only what they need.
    let mut holds = Vec::new();
    let mut relations: Vec<Relation> = Vec::new();
    // Ways that are part of a national or state border.
    let mut border = HashSet::new();
    blocks(
        path,
        |_| true,
        |b| {
            let (mut nodes, mut ways, mut found, mut lines) = (false, false, Vec::new(), Vec::new());
            for g in b.groups() {
                nodes |= g.dense_nodes().next().is_some() || g.nodes().next().is_some();
                ways |= g.ways().next().is_some();
                for r in g.relations() {
                    let members = || {
                        r.members()
                            .filter(|m| m.member_type == RelMemberType::Way)
                            .map(|m| m.member_id)
                            .collect::<Vec<_>>()
                    };
                    let tag = |k| r.tags().find(|t| t.0 == k).map_or("", |t| t.1);
                    let c = classify(r.tags());
                    if c.area.is_some() && tag("type") == "multipolygon" {
                        found.push(Relation { class: c.without_text(), name: c.name.to_owned(), members: members() });
                    }
                    if tag("boundary") == "administrative" && matches!(tag("admin_level"), "2" | "4") {
                        lines.extend(members());
                    }
                }
            }
            (nodes, ways, found, lines)
        },
        |(nodes, ways, found, lines)| {
            holds.push((nodes, ways));
            relations.extend(found);
            border.extend(lines);
            Ok(())
        },
    )?;

    let mut nodes = Nodes::default();
    blocks(
        path,
        |n| holds[n].0,
        |b| {
            let (mut all, mut items) = (Vec::new(), Vec::new());
            let mut node = |id: i64, at: LatLon, c: Class| {
                all.push((id, at));
                if let Some(kind) = c.point {
                    let size = Size::People(c.people);
                    items.push(Item { size, from: c.from, ..Item::new(kind, c.name, vec![vec![at]]) });
                }
            };
            for e in b.elements() {
                match e {
                    Element::Node(n) => {
                        node(n.id(), LatLon { lat: n.decimicro_lat(), lon: n.decimicro_lon() }, classify(n.tags()))
                    }
                    Element::DenseNode(n) => {
                        node(n.id(), LatLon { lat: n.decimicro_lat(), lon: n.decimicro_lon() }, classify(n.tags()))
                    }
                    _ => {}
                }
            }
            (Nodes::pack(&all), keep(items))
        },
        |(pack, kept)| {
            let ordered = pack.is_some_and(|p| nodes.append(p));
            ensure!(ordered, "the extract is not sorted; run `osmium sort` on it first");
            take(kept)
        },
    )?;
    out.node_bytes = nodes.bytes();

    let member: HashSet<i64> = relations.iter().flat_map(|r| &r.members).copied().collect();
    let mut shapes: HashMap<i64, Vec<LatLon>> = HashMap::with_capacity(member.len());
    blocks(
        path,
        |n| holds[n].1,
        |b| {
            let (mut items, mut members, mut coast) = (Vec::new(), Vec::new(), Vec::new());
            for w in b.groups().flat_map(|g| g.ways()) {
                let c = classify(w.tags());
                let (is_member, is_border) = (member.contains(&w.id()), border.contains(&w.id()));
                if c.is_empty() && !is_member && !is_border {
                    continue;
                }
                let line: Vec<LatLon> = w.refs().filter_map(|r| nodes.find(r)).collect();
                if line.len() < 2 {
                    continue;
                }
                if line.len() > 3 && line.first() == line.last() && (c.area.is_some() || c.point.is_some()) {
                    area(&c, vec![line[1..].to_vec()], &mut |i| items.push(i));
                }
                match c.line {
                    Some(Kind::Coast) => coast.push(line.clone()),
                    Some(kind) => {
                        debug_assert_eq!(kind.shape(), Shape::Line);
                        let number = c.number.to_owned();
                        items.push(Item { number, from: c.from, ..Item::new(kind, c.name, vec![line.clone()]) });
                    }
                    None if is_border => items.push(Item::new(Kind::Border, "", vec![line.clone()])),
                    None => {}
                }
                if is_member {
                    members.push((w.id(), line));
                }
            }
            (keep(items), members, coast)
        },
        |(kept, members, coast)| {
            shapes.extend(members);
            out.coast.extend(coast);
            take(kept)
        },
    )?;
    drop(nodes);

    for some in relations.chunks(4096) {
        let done: Vec<(T, bool)> = some
            .par_iter()
            .map(|r| {
                let lines: Vec<&[LatLon]> = r.members.iter().filter_map(|m| shapes.get(m)).map(Vec::as_slice).collect();
                let (rings, whole) = rings(&lines);
                let class = Class { name: &r.name, ..r.class };
                let mut items = Vec::new();
                area(&class, rings, &mut |i| items.push(i));
                (keep(items), whole && lines.len() == r.members.len())
            })
            .collect();
        for (kept, whole) in done {
            out.broken += usize::from(!whole);
            take(kept)?;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes() {
        let c = |t: &[(&'static str, &'static str)]| classify(t.iter().copied());
        assert_eq!(c(&[("highway", "trunk"), ("ref", "US 50;MD 2")]).line, Some(Kind::Motorway));
        assert_eq!(c(&[("highway", "trunk"), ("ref", "US 50;MD 2")]).number, "US 50");
        let park = c(&[("leisure", "park"), ("name", "A")]);
        assert_eq!((park.line, park.area, park.point), (None, Some(Kind::Park), Some(Kind::Green)));
        assert_eq!(c(&[("leisure", "park")]).point, None);
        assert_eq!(c(&[("natural", "water"), ("name", "A")]).point, Some(Kind::Lake));
        assert!(c(&[("waterway", "stream"), ("tunnel", "culvert")]).is_empty());
        assert_eq!(c(&[("highway", "primary"), ("tunnel", "yes")]).line, Some(Kind::Primary));
        assert!(c(&[("shop", "bakery")]).is_empty());
        assert!(c(&[("building", "no")]).is_empty());
        assert!(c(&[("highway", "footway"), ("footway", "sidewalk")]).is_empty());
        assert!(c(&[("highway", "pedestrian"), ("area", "yes")]).is_empty());
    }

    #[test]
    fn rings_join_in_any_order_and_direction() {
        let p = |v: &[i32]| -> Vec<LatLon> { v.iter().map(|&i| LatLon { lat: i, lon: i * i }).collect() };
        let ways = [p(&[1, 2, 3]), p(&[5, 4, 3]), p(&[5, 1]), p(&[7, 8, 9, 7])];
        let (r, whole) = rings(&ways.iter().map(Vec::as_slice).collect::<Vec<_>>());
        assert!(whole);
        let mut n: Vec<usize> = r.iter().map(Vec::len).collect();
        n.sort();
        assert_eq!(n, [3, 5]);
        assert!(!rings(&[&p(&[1, 2, 3])]).1);
    }

    #[test]
    fn label_is_inside_a_horseshoe() {
        let p = |lon, lat| LatLon { lat, lon };
        // Open to the north; its centroid lies in the gap. The base is widest.
        let u = vec![p(0, 0), p(100, 0), p(100, 100), p(80, 100), p(80, 30), p(20, 30), p(20, 100), p(0, 100)];
        let (at, room) = label_point(&[u]).unwrap();
        assert_eq!((at.lon, room), (50, Size::Room(100, 100)));
        assert!((0..30).contains(&at.lat));
    }
}
