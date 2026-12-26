//! A made-up PMTiles world with a road and a town in every tile.

use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use hand_map::format::{HEADER_LEN, Header, Kind, LatLon, features, zigzag};
use hand_map::geo::World;
use hand_map::names::Record;
use hand_map::pmtiles::{self, tile_id};
use hand_net::Error;
use hand_net::http::{Buffers, Client};
use hand_net::pick::{Memory, Picked, Wish, estimate, pick};

use crate::card::Sd;
use crate::net::{Net, Server, path, run, send_file};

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

/// A layer with one shape: 1 point or 2 line.
fn layer(tile: &mut Vec<u8>, name: &str, shape: u8, points: &[(i32, i32)], tags: [(&str, &str); 3]) {
    let (mut g, mut at) = (Vec::new(), (0, 0));
    for (i, p) in points.iter().enumerate() {
        match i {
            0 => g.push(9),
            1 => varint(&mut g, 2 | (points.len() as u64 - 1) << 3),
            _ => {}
        }
        varint(&mut g, zigzag(p.0 - at.0).into());
        varint(&mut g, zigzag(p.1 - at.1).into());
        at = *p;
    }
    let mut f = Vec::new();
    field(&mut f, 2, &[0, 0, 1, 1, 2, 2]);
    f.extend([3 << 3, shape]);
    field(&mut f, 4, &g);
    let mut l = Vec::new();
    field(&mut l, 1, name.as_bytes());
    field(&mut l, 2, &f);
    tags.iter().for_each(|t| field(&mut l, 3, t.0.as_bytes()));
    for t in tags {
        let mut v = Vec::new();
        field(&mut v, 1, t.1.as_bytes());
        field(&mut l, 4, &v);
    }
    l.extend([5 << 3, 0x80, 0x20]);
    field(tile, 3, &l);
}

fn directory(entries: &[[u64; 4]]) -> Vec<u8> {
    let mut out = Vec::new();
    varint(&mut out, entries.len() as u64);
    let mut last = 0;
    entries.iter().for_each(|e| varint(&mut out, e[0] - std::mem::replace(&mut last, e[0])));
    (1..4).for_each(|i| entries.iter().for_each(|e| varint(&mut out, e[i])));
    out
}

/// With a name and a comment in the header, which the format allows.
fn gzip(b: &[u8]) -> Vec<u8> {
    let builder = flate2::GzBuilder::new().filename("a file").comment("a word").extra(vec![1; 300]);
    let mut e = builder.write(Vec::new(), flate2::Compression::default());
    e.write_all(b).unwrap();
    e.finish().unwrap()
}

const LAST: u8 = 14;
/// Column and row at zoom 14 of the middle.
const AT: (u32, u32) = (8800, 5900);

fn town(z: u8, x: u32, y: u32) -> String {
    format!("Town {z} {x} {y}")
}

/// The file; `spoil` is the number of a tile whose packed bytes are damaged.
fn world(spoil: Option<u64>) -> Vec<u8> {
    let mut all = Vec::new();
    for z in 0..=LAST {
        let (cx, cy) = (AT.0 >> (LAST - z), AT.1 >> (LAST - z));
        for x in cx.saturating_sub(6)..=(cx + 6).min((1 << z) - 1) {
            for y in cy.saturating_sub(6)..=(cy + 6).min((1 << z) - 1) {
                let mut t = Vec::new();
                let road = [("kind", "major_road"), ("kind_detail", "primary"), ("name", "Long Road")];
                layer(&mut t, "roads", 2, &[(-64, 1000), (4160, 1000)], road);
                let name = town(z, x, y);
                layer(
                    &mut t,
                    "places",
                    1,
                    &[(1000, 3000)],
                    [("kind", "locality"), ("kind_detail", "town"), ("name", &name)],
                );
                all.push((tile_id(z, x, y), gzip(&t)));
            }
        }
    }
    all.sort();
    let (mut tiles, mut leaves, mut root) = (Vec::new(), Vec::new(), Vec::new());
    for (i, some) in all.chunks(40).enumerate() {
        let mut leaf = Vec::new();
        for (id, t) in some {
            leaf.push([*id, 1, t.len() as u64, tiles.len() as u64 + 1]);
            let at = tiles.len() + 330;
            tiles.extend(t);
            if spoil == Some(*id) {
                tiles[at..at + 8].fill(0xff);
            }
        }
        // One leaf leads to another.
        let mut packed = gzip(&directory(&leaf));
        if i == 3 {
            let inner = [some[0].0, 0, packed.len() as u64, leaves.len() as u64 + 1];
            leaves.extend(packed);
            packed = gzip(&directory(&[inner]));
        }
        root.push([some[0].0, 0, packed.len() as u64, leaves.len() as u64 + 1]);
        leaves.extend(packed);
    }
    let metadata = gzip(br#"{"name":"x","planetiler:osm:osmosisreplicationtime":"2026-12-01T00:00:00Z"}"#);
    let mut file = vec![0; pmtiles::HEADER_LEN];
    file[..8].copy_from_slice(b"PMTiles\x03");
    file[97..102].copy_from_slice(&[2, 2, 1, 0, LAST]);
    for (i, part) in [gzip(&directory(&root)), metadata, leaves, tiles].into_iter().enumerate() {
        let at = file.len() as u64;
        file[8 + 16 * i..][..8].copy_from_slice(&at.to_le_bytes());
        file[16 + 16 * i..][..8].copy_from_slice(&(part.len() as u64).to_le_bytes());
        file.extend(part);
    }
    file
}

/// From the middle of one tile of zoom 14 to that of another.
fn area(from: (u32, u32), to: (u32, u32)) -> (LatLon, LatLon) {
    let at = |v: u32| (v << 18) + (1 << 17);
    let p = |x, y| World { x: at(x), y: at(y) }.lat_lon();
    (p(from.0, to.1), p(to.0, from.1))
}

fn wish<'a>(url: &'a str) -> Wish<'a> {
    let (min, max) = area((AT.0 - 1, AT.1), (AT.0 + 1, AT.1 + 1));
    Wish { url, title: "Around the ridge\nand more", min, max, zooms: 5 }
}

/// Too large for a thread's stack.
static MEMORY: Mutex<Memory> = Mutex::new(Memory::new());

#[allow(clippy::await_holding_lock, reason = "each test has a thread of its own")]
async fn fetch(c: &mut Client<'_, Net, Net>, w: &Wish<'_>, card: &mut Sd) -> Result<Picked, Error> {
    let mut last = (0, 0);
    let mut memory = MEMORY.lock().unwrap_or_else(|e| e.into_inner());
    let progress = |n, all| {
        assert!(n >= last.0 && n <= all);
        last = (n, all);
    };
    // A tile that was stopped is made again.
    let asked = AtomicUsize::new(0);
    pick(c, w, card, &mut memory, progress, || asked.fetch_add(1, Relaxed) < 20).await
}

fn with<R>(f: impl AsyncFnOnce(&mut Client<'_, Net, Net>) -> R) -> R {
    let net = Net::new();
    let mut buffers = Box::new(Buffers::new());
    run(f(&mut Client::plain(&net, &net, &mut buffers)))
}

/// Kinds and names of a tile of the finished file.
fn read(file: &[u8], zoom: u8, x: u32, y: u32) -> Vec<(Kind, String)> {
    let h = Header::decode(file[..HEADER_LEN].try_into().unwrap()).unwrap();
    let l = h.levels.iter().flatten().find(|l| l.zoom == zoom).unwrap();
    let e = l.entry(x, y).unwrap() as usize;
    let (at, len) = h.tile(file[e..e + 8].try_into().unwrap()).unwrap();
    features(&file[at as usize..][..len]).map(|f| (f.kind, f.name.to_owned())).collect()
}

fn check(file: &[u8]) {
    let h = Header::decode(file[..HEADER_LEN].try_into().unwrap()).unwrap();
    let text = std::str::from_utf8(&file[h.text as usize..][..h.text_len.into()]).unwrap();
    assert_eq!(text, "Around the ridge\n© OpenStreetMap contributors, ODbL (openstreetmap.org/copyright)");
    assert_eq!(h.data_time, 1_796_083_200);
    let levels: Vec<_> = h.levels.iter().flatten().map(|l| (l.zoom, l.w, l.h)).collect();
    // At zoom 15 the area begins and ends in the middle of the tiles of 14.
    assert_eq!(&levels[3..], [(13, 2, 1), (15, 5, 3)]);
    let road = |name: &str| (Kind::Primary, name.to_owned());
    // Zoom 13 is taken as it is, zoom 15 is a quarter of a tile of zoom 14.
    let (x, y) = (AT.0 / 2, AT.1 / 2);
    assert_eq!(read(file, 13, x, y), [road("Long Road"), (Kind::Town, town(13, x, y))]);
    assert_eq!(read(file, 15, 2 * AT.0, 2 * AT.1 + 1), [(Kind::Town, town(14, AT.0, AT.1))]);
    assert_eq!(read(file, 15, 2 * AT.0, 2 * AT.1 + 2), [road("Long Road")]);
    let names: Vec<Record> = (0..h.name_count as usize)
        .map(|i| {
            let at = h.names as usize + 4 * i;
            let at = u32::from_le_bytes(file[at..at + 4].try_into().unwrap());
            Record::decode(&file[at as usize..]).unwrap()
        })
        .collect();
    assert!(names.is_sorted_by_key(|r| r.key));
    let first = names.iter().find(|r| r.key.starts_with("town")).unwrap();
    // That of the first column lies in the half that is outside.
    assert_eq!((first.name, first.kind), (&town(14, AT.0, AT.1)[..], Kind::Town));
    assert!(names.iter().any(|r| r.key == "road" && r.name == "Long Road"));
}

/// One download that nothing disturbs, and the file it gives.
fn undisturbed() -> &'static [u8] {
    static FILE: OnceLock<Vec<u8>> = OnceLock::new();
    FILE.get_or_init(|| {
        let world = world(None);
        let server = Server::http(move |r, out| send_file(r, out, &world, "\"1\""));
        let mut card = Sd::new();
        let done = with(async |c| fetch(c, &wish(&server.url("/w.pmtiles")), &mut card).await).unwrap();
        assert_eq!((done.damaged, done.unsearchable), (0, 0));
        // All over one connection, and one request for a tile of theirs.
        assert!(server.requests().len() < 60, "{}", server.requests().len());
        card.finished.unwrap()
    })
}

#[test]
fn an_area_becomes_a_map() {
    check(undisturbed());
}

#[test]
fn breaks_at_every_request() {
    let world = world(None);
    let n = Arc::new(AtomicUsize::new(0));
    let count = n.clone();
    let server = Server::http(move |r, out| {
        let mut b = Vec::new();
        send_file(r, &mut b, &world, "\"1\"")?;
        // Longer and longer until it breaks.
        if count.fetch_add(1, Relaxed) % 17 == 16 {
            b.truncate(b.len() / 2);
            return out.write_all(&b).map(|()| false);
        }
        out.write_all(&b).map(|()| true)
    });
    let wanted = undisturbed();
    with(async |c| {
        let url = server.url("/w.pmtiles");
        let mut card = Sd::new();
        let mut breaks = 0;
        while let Err(e) = fetch(c, &wish(&url), &mut card).await {
            assert_eq!(e, Error::Cut);
            card.power_cut();
            breaks += 1;
            assert!(breaks < 50, "no progress");
        }
        assert!(breaks > 1 && card.finished.unwrap() == wanted);
    });
}

#[test]
fn damage_and_other_files() {
    let undisturbed = undisturbed();
    let hurt = tile_id(14, AT.0, AT.1);
    let good = world(None);
    let mut raster = good.clone();
    raster[99] = 2;
    let mut brotli = good.clone();
    brotli[97] = 3;
    let mut short = good.clone();
    short.truncate(20_000);
    let mut root = good.clone();
    root[pmtiles::HEADER_LEN + 340..][..20].fill(0xff);
    let spoiled = world(Some(hurt));
    let n = AtomicUsize::new(0);
    let server = Server::http(move |r, out| match path(r) {
        "/hurt" => send_file(r, out, &spoiled, "\"1\""),
        "/raster" => send_file(r, out, &raster, "\"1\""),
        "/brotli" => send_file(r, out, &brotli, "\"1\""),
        "/short" => send_file(r, out, &short, "\"1\""),
        "/root" => send_file(r, out, &root, "\"1\""),
        "/tiny" => send_file(r, out, &good[..90], "\"1\""),
        // Replaced in the middle of it.
        "/new" => send_file(r, out, &good, if n.fetch_add(1, Relaxed) < 20 { "\"1\"" } else { "\"2\"" }),
        _ => send_file(r, out, &good, "\"1\""),
    });
    with(async |c| {
        let mut card = Sd::new();
        let done = fetch(c, &wish(&server.url("/hurt")), &mut card).await.unwrap();
        assert!(done.damaged > 0);
        let file = card.finished.take().unwrap();
        assert_eq!(read(&file, 15, 2 * AT.0, 2 * AT.1 + 1), []);
        assert_eq!(read(&file, 15, 2 * AT.0 + 2, 2 * AT.1 + 1), [(Kind::Town, town(14, AT.0 + 1, AT.1))]);
        for (path, e) in [
            ("/raster", Error::Unusable),
            ("/brotli", Error::Unusable),
            ("/tiny", Error::Unusable),
            ("/root", Error::Damaged),
            ("/new", Error::Changed),
        ] {
            assert_eq!(fetch(c, &wish(&server.url(path)), &mut card).await, Err(e), "{path}");
            assert!(card.finished.is_none());
        }
        assert!(fetch(c, &wish(&server.url("/short")), &mut card).await.is_err());

        let url = server.url("/good");
        // Too much, nothing, and the wrong way round.
        let (min, max) = area((0, 0), (16_000, 16_000));
        assert_eq!(fetch(c, &Wish { min, max, ..wish(&url) }, &mut card).await, Err(Error::TooLarge));
        let (min, max) = area((100, 100), (101, 101));
        assert_eq!(fetch(c, &Wish { min, max, ..wish(&url) }, &mut card).await, Err(Error::Unusable));
        let w = wish(&url);
        assert_eq!(fetch(c, &Wish { min: w.max, max: w.min, ..w }, &mut card).await, Err(Error::Unusable));
        let mut full = Sd { free: 5 << 20, ..Sd::new() };
        let Err(Error::Full(missing)) = fetch(c, &w, &mut full).await else { panic!() };
        // Enough for the map, but not many times its size.
        let asked = (1 << 20) + missing as usize;
        assert!((undisturbed.len()..(4 << 20)).contains(&asked), "{asked}");
        // Without the deepest zooms it is smaller, and the estimate knows.
        let few = Wish { zooms: 3, ..w };
        let picked = fetch(c, &few, &mut card).await.unwrap();
        let all = estimate(w.min, w.max, 5).unwrap();
        assert_eq!(estimate(w.min, w.max, 3).unwrap().0, picked.tiles);
        assert!(all.0 > picked.tiles && all.1 > estimate(w.min, w.max, 3).unwrap().1);
        let h = Header::decode(card.finished.take().unwrap().first_chunk().unwrap()).unwrap();
        assert_eq!(h.levels.iter().flatten().map(|l| l.zoom).collect::<Vec<_>>(), [6, 9, 11]);
        assert_eq!(estimate(w.max, w.min, 5), None);
        assert_eq!(estimate(LatLon { lat: 0, lon: 0 }, LatLon { lat: 400_000_000, lon: 400_000_000 }, 5), None);
        let osm = wish("https://tile.openstreetmap.org/planet.pmtiles");
        assert_eq!(fetch(c, &osm, &mut card).await, Err(Error::Forbidden));
    });
}

/// The file says itself how long its directory is. A lie must not cost the
/// whole day.
#[test]
fn a_directory_without_an_end() {
    let mut file = world(None);
    // PMTiles 3: the root's length is in the bytes from 16 on.
    file[16..24].copy_from_slice(&(1u64 << 40).to_le_bytes());
    let total = file.len() as u64 + (1 << 41);
    let server = Server::http(move |r, out| {
        let range = crate::net::header(r, "Range").unwrap();
        let (a, b) = range["bytes=".len()..].split_once('-').unwrap();
        let (a, b): (u64, u64) = (a.parse().unwrap(), b.parse().unwrap());
        let head = format!("HTTP/1.1 206 P\r\nContent-Range: bytes {a}-{b}/{total}\r\nContent-Length: {}", b - a + 1);
        write!(out, "{head}\r\n\r\n")?;
        if a == 0 {
            return out.write_all(&file[..=b as usize]).map(|()| true);
        }
        loop {
            out.write_all(&[7; 4096])?;
        }
    });
    with(async |c| {
        let url = server.url("/");
        let limit = std::time::Duration::from_secs(10);
        let got = tokio::time::timeout(limit, fetch(c, &wish(&url), &mut Sd::new())).await;
        assert_eq!(got.expect("it must end by itself").err(), Some(Error::Unusable));
    });
}

#[test]
fn random_damage() {
    let good = Arc::new(world(None));
    let mut s = 11u32;
    for _ in 0..400 {
        let mut bad = good.to_vec();
        for _ in 0..4 {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            // Mostly in the header and the directories.
            let at = (s >> 6) as usize % if s & 8 == 0 { pmtiles::HEADER_LEN } else { bad.len() };
            bad[at] = (s >> 24) as u8;
        }
        let server = Server::http(move |r, out| send_file(r, out, &bad, "\"1\""));
        let mut card = Sd::new();
        let done = with(async |c| fetch(c, &wish(&server.url("/")), &mut card).await);
        assert_eq!(done.is_ok(), card.finished.is_some());
    }
}
