//! Tiles of our own from vector tiles, and the name index.

use hand_map::format::{BUFFER, EXTENT, Kind, LatLon, MAX_TILE, features, zigzag};
use hand_map::make::{Names, Part, Point, Work, tile, tiles};
use hand_map::names::{Record, lower_bound};

type Pt = (i32, i32);

fn varint(out: &mut Vec<u8>, mut v: u64) {
    while v > 127 {
        out.push(v as u8 | 128);
        v >>= 7;
    }
    out.push(v as u8);
}

fn field(out: &mut Vec<u8>, n: u64, b: &[u8]) {
    varint(out, n << 3 | 2);
    varint(out, b.len() as u64);
    out.extend(b);
}

/// Shape (1 point, 2 line, 3 area), parts, kind, detail, name.
type Shape<'a> = (u64, Vec<Vec<Pt>>, &'a str, &'a str, String);

fn layer(tile: &mut Vec<u8>, name: &str, shapes: &[Shape<'_>]) {
    let mut l = Vec::new();
    field(&mut l, 1, name.as_bytes());
    let mut values: Vec<&str> = Vec::new();
    for (shape, parts, kind, detail, name) in shapes {
        let mut tags = Vec::new();
        for (k, v) in [*kind, detail, name].into_iter().enumerate().filter(|(_, v)| !v.is_empty()) {
            let at = values.iter().rposition(|o| *o == v).unwrap_or_else(|| {
                values.push(v);
                values.len() - 1
            });
            varint(&mut tags, k as u64);
            varint(&mut tags, at as u64);
        }
        let (mut g, mut at) = (Vec::new(), (0, 0));
        for part in parts {
            for (i, p) in part.iter().enumerate() {
                match i {
                    0 => varint(&mut g, 1 | 1 << 3),
                    1 => varint(&mut g, 2 | (part.len() as u64 - 1) << 3),
                    _ => {}
                }
                varint(&mut g, zigzag(p.0 - at.0).into());
                varint(&mut g, zigzag(p.1 - at.1).into());
                at = *p;
            }
            if *shape == 3 {
                varint(&mut g, 7 | 1 << 3);
            }
        }
        let mut f = Vec::new();
        field(&mut f, 2, &tags);
        varint(&mut f, 3 << 3);
        varint(&mut f, *shape);
        field(&mut f, 4, &g);
        field(&mut l, 2, &f);
    }
    ["kind", "kind_detail", "name"].iter().for_each(|k| field(&mut l, 3, k.as_bytes()));
    for v in values {
        let mut b = Vec::new();
        field(&mut b, 1, v.as_bytes());
        field(&mut l, 4, &b);
    }
    l.extend([5 << 3, 0x80, 0x20]);
    field(tile, 3, &l);
}

fn make_with(list: usize, source: &[u8], zoom: u8, part: Part) -> (Vec<u8>, bool) {
    let (mut list, mut points) = (vec![0; list], vec![Point::default(); 1024]);
    let mut out = vec![0; MAX_TILE];
    let made = tile(source, zoom, part, &mut Work { list: &mut list, points: &mut points, stop: &|| false }, &mut out);
    out.truncate(made.len);
    (out, made.thinned)
}

fn make(source: &[u8], zoom: u8, part: Part) -> Vec<u8> {
    let (out, thinned) = make_with(1 << 16, source, zoom, part);
    assert!(!thinned);
    out
}

type Read = (Kind, String, Vec<Vec<Pt>>);

fn read(tile: &[u8]) -> Vec<Read> {
    let mut all = features(tile);
    let out = all
        .by_ref()
        .map(|f| {
            let mut parts: Vec<Vec<Pt>> = Vec::new();
            f.points(|n, x, y| {
                parts.resize_with(n + 1, Vec::new);
                parts[n].push((x, y));
            });
            (f.kind, f.name.to_owned(), parts)
        })
        .collect();
    assert_eq!(all.left(), 0, "a damaged tile");
    out
}

fn line(kind: &'static str, detail: &'static str, name: &str, points: &[Pt]) -> Shape<'static> {
    (2, vec![points.to_vec()], kind, detail, name.into())
}

#[test]
fn cut_simplified_and_in_order() {
    let mut t = Vec::new();
    let roads = [
        line("major_road", "primary", "Quay", &[(-500, 1000), (1000, 1001), (2000, 1000), (5000, 1000)]),
        line("minor_road", "residential", "Mill Lane", &[(100, 100), (100, 900)]),
        line("minor_road", "residential", "Mill Lane", &[(100, 900), (500, 900)]),
        // Leaves the tile and comes back.
        line("minor_road", "residential", "Loop", &[(4000, 2000), (4600, 2000), (4600, 2400), (4000, 2400)]),
        line("minor_road", "residential", "Far", &[(4300, 0), (4300, 4000)]),
    ];
    layer(&mut t, "roads", &roads);
    let ring = |a: i32, b: i32| vec![(a, a), (b, a), (b, b), (a, b)];
    let turned = |a, b| ring(a, b).into_iter().rev().collect();
    let lake = vec![ring(1000, 2000), turned(1200, 1400), ring(3000, 3005), turned(3001, 3004)];
    let water = [
        (3, lake, "lake", "", String::new()),
        (3, vec![ring(-1000, 9000)], "ocean", "", String::new()),
        (1, vec![vec![(1500, 1500)]], "lake", "", "Lake Orrin".into()),
        (1, vec![vec![(4100, 1500)]], "lake", "", "Next".into()),
    ];
    layer(&mut t, "water", &water);
    let (lo, hi) = (-BUFFER, EXTENT + BUFFER);
    let expected: Vec<Read> = vec![
        (Kind::Water, "".into(), vec![ring(1000, 2000), turned(1200, 1400)]),
        (Kind::Water, "".into(), vec![ring(lo, hi)]),
        (Kind::Street, "Mill Lane".into(), vec![vec![(100, 100), (100, 900)], vec![(100, 900), (500, 900)]]),
        (Kind::Street, "Loop".into(), vec![vec![(4000, 2000), (hi, 2000)], vec![(hi, 2400), (4000, 2400)]]),
        (Kind::Primary, "Quay".into(), vec![vec![(lo, 1000), (hi, 1000)]]),
        (Kind::Lake, "Lake Orrin".into(), vec![vec![(1500, 1500)]]),
    ];
    let mut got = read(&make(&t, 15, Part::default()));
    // Where a ring starts does not matter.
    for (e, g) in expected.iter().zip(&mut got).filter(|(e, _)| e.0 == Kind::Water) {
        for (e, g) in e.2.iter().zip(&mut g.2) {
            let at = g.iter().position(|p| *p == e[0]).unwrap();
            g.rotate_left(at);
        }
    }
    assert_eq!(got, expected);
    // Streets come at zoom 13 and have no names there; nothing of it at 6.
    let got = read(&make(&t, 13, Part::default()));
    assert!(got.iter().any(|f| f.0 == Kind::Street && f.1.is_empty()));
    let kinds: Vec<Kind> = read(&make(&t, 6, Part::default())).iter().map(|f| f.0).collect();
    assert_eq!(kinds, [Kind::Water, Kind::Water, Kind::Lake]);
}

#[test]
fn an_enlarged_part() {
    let mut t = Vec::new();
    layer(&mut t, "roads", &[line("major_road", "primary", "Quay", &[(1000, 1024), (4160, 1024)])]);
    let town = |x, name: &str| (1, vec![vec![(x, 3000)]], "locality", "town", name.into());
    layer(&mut t, "places", &[town(3000, "Ferrow"), town(100, "Other")]);
    let part = |x, y| read(&make(&t, 15, Part { deeper: 1, x, y }));
    assert_eq!(part(0, 0), [(Kind::Primary, "Quay".into(), vec![vec![(2000, 2048), (4192, 2048)]])]);
    assert_eq!(part(1, 0), [(Kind::Primary, "Quay".into(), vec![vec![(-96, 2048), (4192, 2048)]])]);
    assert_eq!(part(1, 1), [(Kind::Town, "Ferrow".into(), vec![vec![(6000 - 4096, 6000 - 4096)]])]);
    // From far away nothing overflows.
    make(&t, 15, Part { deeper: 15, x: 32_767, y: 12 });
    make(&t, 15, Part { deeper: 255, x: u32::MAX, y: 0 });
}

fn random(s: &mut u32, n: i32) -> i32 {
    *s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    (*s >> 8) as i32 % n
}

/// Much more than fits into a tile.
fn city(s: &mut u32) -> Vec<u8> {
    let mut t = Vec::new();
    let roads: Vec<_> = (0..1500)
        .map(|i| {
            let (mut x, mut y) = (random(s, 4300) - 100, random(s, 4300) - 100);
            let points: Vec<Pt> = (0..12)
                .map(|_| {
                    (x, y) = (x + random(s, 120) - 60, y + random(s, 120) - 30);
                    (x, y)
                })
                .collect();
            line("minor_road", "residential", &format!("Street {}", i / 3), &points)
        })
        .collect();
    layer(&mut t, "roads", &roads);
    layer(&mut t, "roads", &[line("highway", "motorway", "", &[(0, 0), (4000, 4000)])]);
    let houses: Vec<_> = (0..9000)
        .map(|_| {
            let (x, y, w, h) = (random(s, 4000), random(s, 4000), 10 + random(s, 40), 10 + random(s, 40));
            let ring = vec![(x, y), (x + w, y + 3), (x + w - 2, y + h), (x, y + h)];
            (3, vec![ring], "building", "", String::new())
        })
        .collect();
    layer(&mut t, "buildings", &houses);
    t
}

#[test]
fn a_full_tile_keeps_what_matters() {
    let source = city(&mut 5);
    let (out, thinned) = make_with(1 << 16, &source, 15, Part::default());
    assert!(thinned && out.len() > MAX_TILE / 2, "{}", out.len());
    let all = read(&out);
    assert!(all.windows(2).all(|w| w[0].0 <= w[1].0));
    assert_eq!(all.last().unwrap().0, Kind::Motorway);
    let streets = all.iter().filter(|f| f.0 == Kind::Street).count();
    assert!(streets > 400, "{streets}");
    // Without room for the list some is missing, but what is there is whole.
    for list in [0, 1, 100, 2000] {
        let (out, thinned) = make_with(list, &source, 15, Part::default());
        read(&out);
        assert!(thinned || out.is_empty());
    }
}

#[test]
fn a_coast_with_more_points_than_memory() {
    let mut s = 3;
    let mut ring: Vec<Pt> = (0..20_000).map(|i| (i % 4000, i / 8 + random(&mut s, 9))).collect();
    ring.sort_by_key(|p| p.0);
    ring.extend([(4000, 4090), (0, 4090)]);
    let mut t = Vec::new();
    layer(&mut t, "water", &[(3, vec![ring], "ocean", "", String::new())]);
    let all = read(&make(&t, 11, Part::default()));
    assert!(all.len() == 1 && all[0].2[0].len() > 100);
}

#[test]
fn damaged_sources_never_panic() {
    let mut s = 9;
    let mut small = Vec::new();
    let square = vec![(100, 100), (3000, 100), (3000, 3000), (100, 3000)];
    layer(&mut small, "water", &[(3, vec![square], "lake", "", String::new())]);
    layer(&mut small, "roads", &[line("minor_road", "", "A", &[(0, 0), (900, 40), (4000, 4000)])]);
    layer(&mut small, "places", &[(1, vec![vec![(5, 5)]], "locality", "town", "T".into())]);
    for i in 0..30_000 {
        let mut t = small.clone();
        for _ in 0..1 + i % 4 {
            let at = random(&mut s, t.len() as i32) as usize;
            t[at] = random(&mut s, 256) as u8;
        }
        let part = Part { deeper: (i % 5) as u8, x: 0, y: (i % 2) as u32 };
        let (mut list, mut points) = ([0; 40], [Point::default(); 16]);
        let mut out = [0; 4096];
        let work = &mut Work { list: &mut list, points: &mut points, stop: &|| false };
        // The buffer is shorter than it should be; then the result is cut.
        let n = tile(&t, [6, 9, 13, 15][i % 4], part, work, &mut out).len;
        read(&out[..n]);
        assert_eq!(tile(&t, 15, part, work, &mut out[..7]).len.min(1), 0);
    }
}

#[test]
fn names() {
    let (mut records, mut words, mut seen) = (vec![0; 4000], vec![0; 200], vec![0; 200]);
    let mut n = Names::new(&mut records, &mut words, &mut seen);
    let at = |lat, lon| LatLon { lat, lon };
    n.add(Kind::Street, at(100, 100), "Old Ridge Road");
    n.add(Kind::Street, at(900, 900), "Old Ridge Road");
    n.add(Kind::Street, at(900_000, 900), "Old Ridge Road");
    n.add(Kind::Town, at(5, 5), "Ridge");
    n.add(Kind::Place, at(5, 5), "Café  «Ümit»\u{7}");
    n.add(Kind::Place, at(6, 6), "•");
    let long = "é".repeat(80);
    n.add(Kind::Place, at(7, 7), &long);
    assert_eq!(n.left_out, 0);
    let (records, words) = n.finish();
    let all: Vec<Record> = words.iter().map(|w| Record::decode(&records[*w as usize..]).unwrap()).collect();
    let keys: Vec<_> = all.iter().map(|r| r.key).collect();
    let e = "e".repeat(32);
    let ridge = "ridge road";
    let old = "old ridge road";
    assert_eq!(keys, ["cafe umit", &e, old, old, "ridge", ridge, ridge, "road", "road", "umit"]);
    assert_eq!((all[0].name, all[1].name), ("Café  «Ümit»", &long[..64]));
    let first = lower_bound(words.len() as u32, |i| Ok::<_, ()>(all[i as usize].key < "ridge")).unwrap();
    assert_eq!((all[first as usize].kind, all[first as usize].at), (Kind::Town, at(5, 5)));
}

/// Whoever needs the memory does not wait for the rest of the tile.
#[test]
fn a_tile_is_stopped_between_two_features() {
    let roads: Vec<_> = (0..500).map(|i| line("minor_road", "residential", "", &[(0, i * 8), (4096, i * 8)])).collect();
    let mut t = Vec::new();
    layer(&mut t, "roads", &roads);
    let (mut list, mut points, mut out) = (vec![0; 2000], vec![Point::default(); 1024], vec![0; MAX_TILE]);
    let mut asked = |most: usize| {
        let n = std::cell::Cell::new(0);
        let stop = || n.replace(n.get() + 1) == most;
        let work = &mut Work { list: &mut list, points: &mut points, stop: &stop };
        (tile(&t, 15, Part::default(), work, &mut out), n.get())
    };
    let (whole, n) = asked(usize::MAX);
    assert!(whole.len > 0 && !whole.stopped && n >= 1000, "{whole:?} {n}");
    for most in [0, 1, 250, 499, 500, 700, n - 1] {
        let (made, n) = asked(most);
        assert_eq!((made.len, made.stopped, n), (0, true, most + 1));
    }
}

#[test]
fn names_are_sorted_piece_by_piece() {
    let mut s = 5;
    for count in [0, 1, 2, 3, 7, 40, 1000] {
        let (mut records, mut words, mut seen) = (vec![0; 60_000], vec![0; 4000], vec![0; 4000]);
        let mut n = Names::new(&mut records, &mut words, &mut seen);
        for _ in 0..count {
            let kind = [Kind::Town, Kind::Street, Kind::Place][random(&mut s, 3) as usize];
            let at = LatLon { lat: random(&mut s, 9) * 1_000_000, lon: 5 };
            n.add(kind, at, &format!("Way {}", random(&mut s, 60)));
        }
        let mut steps = 0;
        while n.sort_some() {
            steps += 1;
        }
        let (records, words) = n.finish();
        assert!(steps >= words.len() / 32 && steps <= words.len() / 16, "{steps} {}", words.len());
        let key = |w: &u32| {
            let r = Record::decode(&records[*w as usize..]).unwrap();
            (r.key, r.kind < Kind::City, r.kind, r.name, r.at)
        };
        assert!(words.is_sorted_by_key(key), "{count}");
        let mut each = words.to_vec();
        each.sort_unstable();
        each.dedup();
        assert_eq!(each.len(), words.len());
    }
}

#[test]
fn names_from_tiles_and_a_full_memory() {
    // Zoom 15, tile 17000/11000, and the same street in the next tile.
    let mut t = Vec::new();
    layer(&mut t, "roads", &[line("minor_road", "residential", "Mill Lane", &[(0, 0), (2048, 2048), (4096, 2048)])]);
    let t = make(&t, 15, Part::default());
    let (mut records, mut words, mut seen) = ([0; 300], [0; 9], [0; 9]);
    let mut n = Names::new(&mut records, &mut words, &mut seen);
    n.take(&t, 15, 17_000, 11_000, |k| k == Kind::Town);
    n.take(&t, 15, 17_000, 11_000, |k| k == Kind::Street);
    {
        let (records, words) = n.finish();
        let r = Record::decode(&records[words[0] as usize..]).unwrap();
        // The middle of the tile: 17000.5 / 2^15 of the way round.
        assert_eq!((words.len(), r.name), (2, "Mill Lane"));
        assert!((f64::from(r.at.lon) - (17_000.5 / 32_768.0 * 3.6e9 - 1.8e9)).abs() < 2.0);
        let y = std::f64::consts::PI * (1.0 - 2.0 * 11_000.5 / 32_768.0);
        assert!((f64::from(r.at.lat) - y.sinh().atan().to_degrees() * 1e7).abs() < 2.0);
        let ((x0, x1), (y0, y1)) = tiles(15, r.at, r.at);
        assert_eq!((x0, x1, y0, y1), (17_000, 17_000, 11_000, 11_000));
    }
    for i in 0..50 {
        n.add(Kind::Place, LatLon::default(), &format!("Place number {i}"));
    }
    assert!(n.left_out > 40);
    let (records, words) = n.finish();
    assert!(words.iter().all(|w| Record::decode(&records[*w as usize..]).is_some()));
    // No memory at all.
    let mut none = Names::new(&mut [], &mut [], &mut []);
    none.add(Kind::Place, LatLon::default(), "x");
    assert_eq!((none.left_out, none.finish().1.len()), (1, 0));
}
