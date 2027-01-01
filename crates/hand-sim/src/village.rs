//! A map of a place that does not exist: Ferrow and its lake, after the
//! drawing in the design packet. The simulator shows it when it is given no
//! map, and the tests compare pictures of it.

use hand_map::format::{HEADER_LEN, Header, Kind, LatLon, Level, Shape, write_varint, zigzag};
use hand_map::geo::World;
use hand_map::names::{Record, fold};

/// Where the simulated receiver stands, on Station Road.
pub const HERE: LatLon = LatLon { lat: 510_041_200, lon: -9_912_700 };
/// Christmas Eve 2026.
const DATA_TIME: u32 = 20_811 * 86_400;
/// The drawing's point for [`HERE`], and metres to its pixel.
const AT: (f64, f64) = (128.0, 158.0);
const METRES: f64 = 3.85;

type P = (f64, f64);

struct Item(Kind, &'static str, &'static [&'static [P]]);

const ITEMS: &[Item] = &[
    Item(Kind::Wood, "", &[&[(150., 30.), (232., 18.), (330., 40.), (330., 118.), (214., 112.), (168., 92.)]]),
    Item(
        Kind::Water,
        "",
        &[&[
            (-90., 330.),
            (-60., 210.),
            (-10., 188.),
            (30., 200.),
            (52., 232.),
            (40., 262.),
            (70., 300.),
            (60., 360.),
            (-60., 400.),
        ]],
    ),
    Item(
        Kind::Building,
        "",
        &[
            &[(70., 60.), (84., 60.), (84., 70.), (70., 70.)],
            &[(92., 58.), (108., 58.), (108., 68.), (92., 68.)],
            &[(60., 92.), (72., 92.), (72., 104.), (60., 104.)],
            &[(112., 88.), (124., 88.), (124., 100.), (112., 100.)],
            &[(98., 132.), (114., 132.), (114., 142.), (98., 142.)],
            &[(150., 132.), (162., 132.), (162., 144.), (150., 144.)],
            &[(204., 136.), (218., 136.), (218., 146.), (204., 146.)],
            &[(146., 172.), (160., 172.), (160., 182.), (146., 182.)],
            &[(150., 212.), (164., 212.), (164., 224.), (150., 224.)],
        ],
    ),
    Item(
        Kind::Path,
        "",
        &[&[(134., 60.), (200., 74.), (262., 52.), (330., 70.)], &[(200., 74.), (214., 112.), (210., 156.)]],
    ),
    Item(Kind::Street, "Ridge Road", &[&[(54., 110.), (134., 116.), (240., 122.), (330., 96.)]]),
    Item(
        Kind::Street,
        "Church Lane",
        &[&[(50., 40.), (54., 110.), (44., 176.)], &[(134., 60.), (50., 46.), (-40., 60.)]],
    ),
    Item(
        Kind::Street,
        "Mill Lane",
        &[&[(140., 240.), (226., 236.), (320., 260.)], &[(88., 170.), (92., 210.), (138., 232.)]],
    ),
    Item(Kind::Secondary, "Hill Street", &[&[(132., -40.), (134., 60.), (130., 160.), (140., 240.), (128., 380.)]]),
    Item(Kind::Primary, "Station Road", &[&[(-60., 170.), (30., 176.), (130., 160.), (240., 154.), (330., 160.)]]),
    Item(Kind::Village, "Ferrow", &[&[(92., 76.)]]),
    Item(Kind::Peak, "Old Mast", &[&[(280., 200.)]]),
    // The second point is how much room the name has.
    Item(Kind::Lake, "Lake Orrin", &[&[(0., 290.), (100., 190.)]]),
    Item(Kind::Green, "Hallow Wood", &[&[(250., 66.), (400., 130.)]]),
    Item(Kind::Food, "The Oar", &[&[(30., 196.)]]),
    Item(Kind::Fountain, "", &[&[(150., 110.)]]),
    Item(Kind::Fountain, "", &[&[(20., 120.)]]),
    Item(Kind::Place, "Harbour", &[&[(20., 206.)]]),
];

/// A point of the drawing in tiles of a zoom level.
fn tile((x, y): P, zoom: u8) -> P {
    let here = World::new(HERE);
    // Pixels at zoom 24 are 9.6 mm / 256 at the equator; here less.
    let pixel = 40_075_016.7 / 2f64.powi(32) * (f64::from(HERE.lat) / 1e7).to_radians().cos();
    let at =
        |v: f64, to: f64, here: u32| (f64::from(here) + (v - to) * METRES / pixel) / 2f64.powi(32 - i32::from(zoom));
    (at(x, AT.0, here.x), at(y, AT.1, here.y))
}

/// The part of a ring or line on the inner side of one edge.
fn cut(p: &[P], ring: bool, inside: impl Fn(P) -> f64) -> Vec<Vec<P>> {
    let (mut out, mut now) = (Vec::new(), Vec::new());
    let n = p.len();
    for i in 0..n {
        let (a, b) = (p[i], p[(i + 1) % n]);
        let (da, db) = (inside(a), inside(b));
        if da >= 0. {
            now.push(a);
        }
        if (ring || i + 1 < n) && (da >= 0.) != (db >= 0.) {
            let t = da / (da - db);
            now.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
            if db < 0. && !ring {
                out.push(std::mem::take(&mut now));
            }
        }
    }
    out.push(now);
    out.retain(|p| p.len() > 1);
    out
}

/// One tile's features.
fn draw_tile(zoom: u8, x: u32, y: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let number = |v: u32, out: &mut Vec<u8>| {
        let mut buf = [0; 5];
        let n = write_varint(v, &mut buf);
        out.extend(&buf[..n]);
    };
    for Item(kind, name, parts) in ITEMS {
        let mut body = Vec::new();
        let mut last = (0i32, 0i32);
        for part in *parts {
            let local = |p: P| {
                let p = tile(p, zoom);
                ((p.0 - f64::from(x)) * 4096., (p.1 - f64::from(y)) * 4096.)
            };
            let mut all = vec![part.iter().map(|p| local(*p)).collect::<Vec<P>>()];
            if kind.shape() == Shape::Point {
                let inside = |v: f64| (0. ..4096.).contains(&v);
                all.retain(|p| inside(p[0].0) && inside(p[0].1));
                if let [p] = &mut all[..]
                    && let Some(room) = part.get(1)
                {
                    let k = METRES * (tile((1., 0.), zoom).0 - tile((0., 0.), zoom).0) * 4096. / METRES;
                    p[1] = (p[0].0 + room.0 * k, p[0].1 + room.1 * k);
                }
            } else {
                const B: f64 = 96.;
                let ring = kind.shape() == Shape::Area;
                let edges: [fn(P) -> f64; 4] = [|p| p.0 + B, |p| 4096. + B - p.0, |p| p.1 + B, |p| 4096. + B - p.1];
                for edge in edges {
                    all = all.iter().flat_map(|p| cut(p, ring, edge)).collect();
                }
            }
            for p in all {
                number(p.len() as u32, &mut body);
                for (px, py) in p {
                    let at = (px.round() as i32, py.round() as i32);
                    number(zigzag(at.0 - last.0), &mut body);
                    number(zigzag(at.1 - last.1), &mut body);
                    last = at;
                }
            }
        }
        if !body.is_empty() {
            out.extend([*kind as u8, name.len() as u8]);
            out.extend(name.as_bytes());
            number(body.len() as u32, &mut out);
            out.extend(body);
        }
    }
    out
}

/// The whole file.
#[must_use]
pub fn build() -> Vec<u8> {
    build_as("Ferrow and the lake\n© OpenStreetMap contributors")
}

/// The same with another title, and in a second line where it comes from.
#[must_use]
pub fn build_as(text: &str) -> Vec<u8> {
    let (a, b) = ((-90., -60.), (340., 400.));
    let ground = |p: P| {
        let (x, y) = tile(p, 22);
        World::from_pixel((x * 256.) as i32, (y * 256.) as i32, 22).lat_lon()
    };
    let (nw, se) = (ground(a), ground(b));
    let mut header = Header {
        min: LatLon { lat: se.lat, lon: nw.lon },
        max: LatLon { lat: nw.lat, lon: se.lon },
        data_time: DATA_TIME,
        text: HEADER_LEN as u32,
        text_len: text.len() as u16,
        ..Header::default()
    };
    let mut records = Vec::new();
    let mut words: Vec<(String, u32)> = Vec::new();
    for Item(kind, name, parts) in ITEMS.iter().filter(|i| !i.1.is_empty()) {
        let mut key = String::new();
        name.chars().for_each(|c| fold(c, |c| key.push(c)));
        for (i, _) in key.char_indices().filter(|(i, _)| *i == 0 || key.as_bytes()[i - 1] == b' ') {
            words.push((key[i..].to_string(), (records.len() + i) as u32));
        }
        let middle = parts[0][if kind.shape() == Shape::Line { parts[0].len() / 2 } else { 0 }];
        let r = Record { key: &key, name, at: ground(middle), kind: *kind };
        records.extend(format!("{key}\n{name}\n").bytes());
        records.extend(r.tail());
    }
    words.sort();
    let (mut directories, mut tiles) = (Vec::new(), Vec::new());
    for (slot, zoom) in header.levels.iter_mut().zip([10, 12, 14]) {
        let ((x0, y0), (x1, y1)) = (tile(a, zoom), tile(b, zoom));
        let (x0, y0) = (x0 as u32, y0 as u32);
        let (w, h) = ((x1 as u32 - x0 + 1) as u16, (y1 as u32 - y0 + 1) as u16);
        let directory = (HEADER_LEN + text.len() + directories.len()) as u32;
        *slot = Some(Level { zoom, x0, y0, w, h, directory });
        for y in 0..u32::from(h) {
            for x in 0..u32::from(w) {
                directories.extend((tiles.len() as u32).to_le_bytes());
                let t = draw_tile(zoom, x0 + x, y0 + y);
                header.largest = header.largest.max(t.len() as u32);
                tiles.extend(t);
            }
        }
        directories.extend((tiles.len() as u32).to_le_bytes());
    }
    header.names = (HEADER_LEN + text.len() + directories.len()) as u32;
    header.name_count = words.len() as u32;
    let base = header.names + 4 * header.name_count;
    header.tiles = base + records.len() as u32;
    let mut out = header.encode().expect("a small map").to_vec();
    out.extend(text.bytes());
    out.extend(directories);
    words.iter().for_each(|w| out.extend((base + w.1).to_le_bytes()));
    out.extend(records);
    out.extend(tiles);
    out
}
