//! Maps, position and tracks through the real services, on a made-up village.

use hand_apps::Id;
use hand_apps::services::{Finder, Maps, Trip};
use hand_map::gpx::{Event, Reader};
use hand_sim::flash::Flash;
use hand_sim::machine::{Real, STORE, Sim, start, walk};
use hand_sim::{pixels, save_png, script, village};
use hand_ui::Point;
use std::path::{Path, PathBuf};

fn boot(maps: Vec<Vec<u8>>) -> Sim<Real> {
    let mut s = Sim::new(start(Flash::new(STORE), maps).unwrap());
    s.started();
    s
}

fn play(s: &mut Sim<Real>, script: &str) {
    script::run(s, script, 1).unwrap();
}

fn picture(s: &mut Sim<Real>) -> Vec<bool> {
    pixels(s.stage.frame()).collect()
}

/// To replace the pictures after a wanted change, delete them and run this
/// once; then look at them.
fn compare(s: &mut Sim<Real>, name: &str) {
    let path = PathBuf::from(format!("{}/tests/golden/{name}.png", env!("CARGO_MANIFEST_DIR")));
    if !path.exists() {
        save_png(s.stage.frame(), 1, &path).unwrap();
        panic!("{} was missing and is new", path.display());
    }
    let got = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.png"));
    save_png(s.stage.frame(), 1, &got).unwrap();
    assert!(
        std::fs::read(&path).unwrap() == std::fs::read(&got).unwrap(),
        "{} is not {}",
        got.display(),
        path.display()
    );
    std::fs::remove_file(got).unwrap();
}

#[test]
fn the_screens_look_as_they_did() {
    let mut s = boot(vec![village::build()]);
    play(&mut s, "open maps; wait 300");
    compare(&mut s, "40-map");
    play(&mut s, "type o; open mapsave; wait 300");
    compare(&mut s, "41-map-download");
    s.stage.sys.rest.gps = true;
    play(&mut s, "open maps; tap 210 303");
    s.wait(120_000);
    assert_eq!(s.stage.shell.screen(), Id::Track);
    compare(&mut s, "43-track");
}

/// Under the finger the map only moves: no seam, no jump, nothing drawn anew
/// in another way.
#[test]
fn a_dragged_map_is_the_same_map() {
    let mut s = boot(vec![village::build()]);
    play(&mut s, "open maps; type o; wait 500");
    let before = picture(&mut s);
    s.stage.swipe(Point::new(150, 180), Point::new(113, 119));
    s.wait(500);
    let after = picture(&mut s);
    let mut inked = 0;
    // Away from what lies over the map.
    for y in 22 + 61..250 {
        for x in 37..195 {
            let (a, b) = (before[y * 240 + x], after[(y - 61) * 240 + x - 37]);
            assert_eq!(a, b, "{x} {y}");
            inked += u32::from(!a);
        }
    }
    assert!(inked > 500, "{inked}: nothing on the map");
}

#[test]
fn a_place_is_found_and_shown() {
    let mut s = boot(vec![village::build()]);
    play(&mut s, "open find; type old m; wait 300");
    let mut found = Vec::new();
    s.stage.sys.find("old m", &mut |h| found.push(h));
    assert_eq!(found.iter().map(|h| h.title.as_str()).collect::<Vec<_>>(), ["Old Mast"]);
    play(&mut s, "key enter; wait 300");
    assert_eq!(s.stage.shell.screen(), Id::Maps);
    // 152 pixels east and 42 south of us in the drawing, of 3.85 m.
    let (at, zoom) = s.stage.sys.map_place();
    let far = hand_map::geo::distance_mm(village::HERE, at.lat_lon()) as f64 / 1000.;
    assert!((far - 152f64.hypot(42.) * 3.85).abs() < 6., "{far}");
    assert_eq!(zoom, 15);
}

#[test]
fn a_walk_is_counted_and_becomes_a_file() {
    let mut s = boot(vec![village::build()]);
    s.stage.sys.rest.gps = true;
    play(&mut s, "open maps; tap 210 303");
    // Meanwhile the device locks itself.
    s.wait(600_000);
    let t = s.stage.sys.trip().unwrap();
    // Ten minutes at 4.1 km/h are 683 m.
    assert!((670..=690).contains(&t.metres), "{t:?}");
    assert!((595..=601).contains(&t.seconds), "{t:?}");
    play(&mut s, "press space; open track; tap 110 303; tap 30 303; wait 60000");
    let paused = s.stage.sys.trip().unwrap();
    assert!(paused.paused && paused.metres - t.metres < 10, "{t:?} {paused:?}");
    play(&mut s, "open track; tap 30 303; wait 30000; tap 205 303; key right; key enter");
    assert_eq!(s.stage.sys.trip(), None::<Trip>);
    s.wait(10_000);
    let (mut points, mut stretches, mut marks) = (Vec::new(), 0, Vec::new());
    Reader::new().push(s.helpers.gpx.as_bytes(), |e| match e {
        Event::SegmentStart => stretches += 1,
        Event::TrackPoint(p) => {
            points.push((p.at, p.time.unwrap()));
            marks.extend((!p.name.is_empty()).then(|| p.name.to_string()));
        }
        _ => {}
    });
    assert!(s.helpers.gpx.ends_with("</gpx>\n"));
    assert_eq!((stretches, marks), (2, vec!["1".to_string()]));
    // A straight road needs few points, and each lies where we were.
    assert!((4..20).contains(&points.len()), "{}", points.len());
    for (at, time) in points {
        assert!(hand_map::geo::distance_mm(at, walk(time.into()).at) < 100);
    }
}

#[test]
fn damaged_maps_do_no_harm() {
    let good = village::build();
    let mut seed = 5u32;
    let mut random = |n: usize| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as usize % n
    };
    for i in 0..60 {
        let mut bad = good.clone();
        if i % 3 == 0 {
            bad.truncate(160 + random(good.len() - 160));
        }
        for _ in 0..random(40) {
            // The header has a checksum of its own.
            let at = 160 + random(bad.len() - 160);
            bad[at] = random(256) as u8;
        }
        let mut s = boot(vec![bad]);
        play(&mut s, "open maps; type oo; wait 200; open find; type mill; wait 200; type l; wait 100; open mapareas");
    }
    // Not a map at all: it is not in the list, and the screen says so.
    let mut s = boot(vec![b"hello".to_vec(), Vec::new()]);
    play(&mut s, "open maps");
    assert_eq!(s.stage.sys.area(0), None);
}
