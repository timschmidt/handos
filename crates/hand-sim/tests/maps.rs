//! Maps, position and tracks through the real services, on a made-up village.

use hand_apps::Id;
use hand_apps::services::{Files, Finder, LatLon, Listing, Maps, PlaceFault, Pref, Saving, Settings as _, Trash, Trip};
use hand_fs::FsKind;
use hand_fs::host::{blank, block_on};
use hand_fs::{CacheSlot, DirEntry, MountOptions, Volume};
use hand_map::gpx::{Event, Reader};
use hand_sim::card::{Card, put};
use hand_sim::machine::{Disk, Real, Sim, start, walk};
use hand_sim::{pixels, save_png, script, village};
use hand_ui::{Key, Point};
use std::path::{Path, PathBuf};

fn boot(maps: Vec<Vec<u8>>) -> Sim<Real> {
    let mut s = Sim::new(start(Disk::new(), maps).unwrap());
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

/// Most springs and taps have no name, so no list of names has them.
#[test]
fn what_is_near_is_found_by_its_kind() {
    let mut s = boot(vec![village::build()]);
    s.stage.sys.rest.gps = true;
    let hits = |s: &mut Sim<Real>, what: &str| {
        play(s, &format!("open find; type {what}; wait 300"));
        let mut all = Vec::new();
        s.stage.sys.find(what, &mut |h| all.push((h.title.to_string(), h.detail.to_string())));
        all
    };
    let taps = hits(&mut s, "drinking");
    assert_eq!(taps.iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), ["Drinking water"; 2]);
    play(&mut s, "key enter; wait 300");
    assert_eq!(s.stage.shell.screen(), Id::Maps);
    // The nearer one, 22 pixels to the east and 48 up, of 3.85 m.
    let far = hand_map::geo::distance_mm(village::HERE, s.stage.sys.map_place().0.lat_lon()) as f64 / 1000.;
    assert!((far - 22f64.hypot(48.) * 3.85).abs() < 6., "{far}");
    // What has a name keeps it.
    assert_eq!(hits(&mut s, "pub")[0].0, "The Oar");
    assert_eq!(hits(&mut s, "toilet"), []);
    // Two letters are not enough to know what is meant.
    assert_eq!(hits(&mut s, "dr"), []);
}

/// Without GPS the rows say how far it is from the middle of the map, so that
/// two places of one name can be told apart.
#[test]
fn a_place_says_where_it_is_from_the_map() {
    let mut s = boot(vec![village::build()]);
    play(&mut s, "open maps; wait 300");
    let middle = s.stage.sys.map_place().0.lat_lon();
    play(&mut s, "open find; type old m; wait 300");
    let mut found = Vec::new();
    s.stage.sys.find("old m", &mut |h| found.push(h.detail.to_string()));
    play(&mut s, "key enter; wait 300");
    let far = hand_map::geo::distance_mm(middle, s.stage.sys.map_place().0.lat_lon()) / 1000;
    let [row] = &found[..] else { panic!("{found:?}") };
    let (metres, rest) = row.split_once(" m ").unwrap();
    assert!(metres.parse::<u64>().unwrap().abs_diff(u64::from(far)) < 8, "{row}, {far} m");
    assert!(rest.ends_with(" of the map's middle"), "{row}");
}

/// The same place in the three ways that people write it.
#[test]
fn a_position_is_written_as_its_owner_wants() {
    let mut s = boot(vec![village::build()]);
    s.stage.sys.rest.gps = true;
    play(&mut s, "open gps; wait 300");
    // The pretended receiver walks on.
    let written = |s: &Sim<Real>| {
        let at = s.stage.sys.fix().unwrap().at;
        let (utm, grid) = (hand_map::geo::Utm::new(at).unwrap(), hand_map::geo::Mgrs::new(at, 5).unwrap().to_string());
        (at, [format!("{} {:06} {:07}", &grid[..3], utm.easting / 100, utm.northing / 100), grid])
    };
    for i in 0..2 {
        assert!(written(&s).1.iter().all(|w| !s.stage.says(w)));
        play(&mut s, "key menu; type d; wait 200");
        play(&mut s, &"key down; ".repeat(i + 1));
        play(&mut s, "key enter; wait 200");
        let now = written(&s).1;
        assert!(s.stage.says(&now[i]), "{now:?}");
        // The other way to write it is not there, and back to degrees.
        assert!(!s.stage.says(&now[1 - i]));
        play(&mut s, "key menu; type d; wait 200");
        play(&mut s, &"key up; ".repeat(i + 1));
        play(&mut s, "key enter; wait 200");
    }
    let (at, [_, grid]) = written(&s);
    // And back: what somebody reads out to us is a place on the map.
    let typed = grid.to_lowercase();
    play(&mut s, &format!("open find; type {typed}; wait 300; key enter; wait 300"));
    assert_eq!(s.stage.shell.screen(), Id::Maps);
    let off = hand_map::geo::distance_mm(at, s.stage.sys.map_place().0.lat_lon());
    assert!(off < 1500, "{off} mm");
}

const WAYPOINT: &str = r#"<wpt lat="51.0052" lon="-0.9890"><name>Ridge hut</name></wpt>"#;

/// A file from somebody else, in a folder of its own, is shown where it is.
#[test]
fn a_gpx_file_opens_from_files() {
    let track = |points: &str| format!("<trk><name>Round</name><trkseg>{points}</trkseg></trk>");
    let way = r#"<trkpt lat="51.0041" lon="-0.9912"/><trkpt lat="51.0068" lon="-0.9912"/>"#;
    let many = WAYPOINT.repeat(20);
    for (body, named, metres, says) in [
        (format!("{WAYPOINT}{}", track(way)), 1, 300, "1 places"),
        (many, 16, 0, "16 of 20 places"),
        // Half a file, and none at all.
        ("<trk><trkseg><trkpt lat=".to_string(), 0, 0, "This track cannot be read"),
        ("\0\u{1}<<<>>".to_string(), 0, 0, "This track cannot be read"),
    ] {
        let mut s = boot(vec![village::build()]);
        assert!(s.helpers.lay("/From Sam/round.gpx", format!("<gpx>{body}</gpx>").as_bytes()));
        play(&mut s, "open files; wait 500");
        for name in ["From Sam", "round.gpx"] {
            let i = (0..s.stage.sys.files()).find(|i| s.stage.sys.file(*i).unwrap().name == name).unwrap();
            s.stage.keys(&vec![Key::Down; i]);
            s.stage.keys(&[Key::Enter]);
            s.wait(500);
        }
        assert_eq!(s.stage.shell.screen(), Id::TrackShow);
        let shown = s.stage.sys.track_shown().unwrap();
        assert_eq!(&*shown.name, "round");
        assert!(shown.trip.metres.abs_diff(metres) < 5, "{}", shown.trip.metres);
        assert_eq!((0..).map_while(|i| s.stage.sys.shown_place(i)).count(), named);
        assert!(s.stage.says(says), "{says}");
        // It is not in the list of tracks, so this page has no way to delete one of those.
        play(&mut s, "key menu; type t; wait 300");
        assert!(s.helpers.contents("/From Sam/round.gpx").is_some());
    }
}

/// For walks the same map has other lines, and the choice stays.
#[test]
fn a_map_for_walks_shows_paths_first() {
    let mut s = boot(vec![village::build()]);
    play(&mut s, "open maps; wait 500");
    let streets = picture(&mut s);
    play(&mut s, "tap 91 303; wait 300; key menu; type w; wait 500");
    let walks = picture(&mut s);
    // Away from a friend's pin, which comes and goes.
    let lower = |p: &[bool]| p[118 * 240..].to_vec();
    play(&mut s, "open launcher; open maps; wait 500");
    assert!(lower(&picture(&mut s)) == lower(&walks) && lower(&walks) != lower(&streets));
    play(&mut s, "tap 91 303; wait 300; key menu; type w; wait 500");
    assert!(lower(&picture(&mut s)) == lower(&streets));
}

/// The map writes the name of a village itself; a peak keeps its frame, as the
/// map may have no room for its name.
#[test]
fn a_found_village_is_named_once() {
    // Below the place, where the frame stands.
    let framed = |find: &str| {
        let mut s = boot(vec![village::build()]);
        play(&mut s, &format!("open find; type {find}; wait 300; key enter; wait 500"));
        assert_eq!(s.stage.shell.screen(), Id::Maps);
        let with = picture(&mut s);
        play(&mut s, "open launcher; open maps; wait 500");
        let without = picture(&mut s);
        let differs = |y: usize| (90..150).any(|x| with[y * 240 + x] != without[y * 240 + x]);
        let middle = 22 + (320 - 22 - 34) / 2;
        assert!((middle - 23..middle).any(differs), "no pin for {find}");
        (middle + 1..middle + 14).any(differs)
    };
    assert!(!framed("ferrow"));
    assert!(framed("old mast"));
}

/// The names on the map itself are larger in large text, and small again after.
#[test]
fn names_on_a_map_grow_with_the_text() {
    let mut s = boot(vec![village::build()]);
    play(&mut s, "open maps; wait 500");
    let small = picture(&mut s);
    s.stage.sys.set_pref(Pref::RowSize, 1);
    play(&mut s, "wait 500; open launcher; open maps; wait 500");
    let large = picture(&mut s);
    // Ink where the name of the village stands.
    let ink = |p: &[bool]| (112..134).flat_map(|y| (80..118).map(move |x| !p[y * 240 + x])).filter(|b| *b).count();
    assert!(ink(&large) > ink(&small) + 10, "{} {}", ink(&large), ink(&small));
    s.stage.sys.set_pref(Pref::RowSize, 0);
    play(&mut s, "wait 500; open launcher; open maps; wait 500");
    // Meanwhile somebody else has appeared on it, further up.
    assert!(picture(&mut s)[135 * 240..] == small[135 * 240..]);
}

fn eject(s: &mut Sim<Real>) -> Card {
    s.helpers.eject(&mut s.stage.sys).unwrap()
}

fn insert(s: &mut Sim<Real>, card: Card) {
    s.helpers.insert(&mut s.stage.sys, Some(card)).unwrap();
    s.wait(1000);
}

/// All files of a folder with their contents, and the card again.
fn files(card: Card, folder: &str) -> (Vec<(String, String)>, Card) {
    let mut cache = vec![CacheSlot::EMPTY; 8];
    block_on(async {
        let mut v = Volume::mount(card, &mut cache, MountOptions::default()).await.unwrap();
        let (mut all, mut e) = (Vec::new(), DirEntry::new());
        if let Ok(mut at) = v.open_dir(folder).await {
            while v.read_dir(&mut at, &mut e).await.unwrap() {
                let mut bytes = vec![0; e.size() as usize];
                let mut f = v.open_entry(&e).unwrap();
                v.read_exact_or_eof(&mut f, &mut bytes).await.unwrap();
                all.push((e.name().to_string(), String::from_utf8(bytes).unwrap()));
            }
        }
        all.sort();
        (all, v.unmount().await.0)
    })
}

struct Read {
    points: Vec<(LatLon, u32)>,
    stretches: usize,
    marks: Vec<String>,
}

fn read(gpx: &str) -> Read {
    assert!(gpx.starts_with("<?xml") && gpx.ends_with("</gpx>\n"), "{gpx}");
    for tag in ["gpx", "trk", "trkseg", "trkpt"] {
        let begun = gpx.matches(&format!("<{tag}>")).count() + gpx.matches(&format!("<{tag} ")).count();
        assert_eq!(begun, gpx.matches(&format!("</{tag}>")).count(), "{tag}");
    }
    let mut r = Read { points: Vec::new(), stretches: 0, marks: Vec::new() };
    Reader::new().push(gpx.as_bytes(), |e| match e {
        Event::SegmentStart => r.stretches += 1,
        Event::TrackPoint(p) => {
            r.points.push((p.at, p.time.unwrap()));
            r.marks.extend((!p.name.is_empty()).then(|| p.name.to_string()));
        }
        _ => {}
    });
    r
}

#[test]
fn a_walk_is_counted_and_becomes_a_file() {
    let mut s = boot(vec![village::build()]);
    insert(&mut s, Card::empty());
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
    play(&mut s, "open track; tap 30 303; wait 30000");
    // It is not in the list before it is finished.
    s.stage.sys.look_for_tracks();
    s.wait(1000);
    assert_eq!((s.stage.sys.track_list(), s.stage.sys.track_file(0)), (Listing::Ready, None));
    play(&mut s, "tap 205 303; key right; key enter");
    assert_eq!((s.stage.sys.trip(), s.stage.shell.screen()), (None::<Trip>, Id::MapPlaces));
    s.wait(1000);
    // The page says that it is there only when it is.
    assert_eq!(s.stage.sys.track_saving(), Saving::Done);
    let row = s.stage.sys.track_file(0).unwrap();
    // Read again, it comes to the same.
    play(&mut s, "key enter; wait 1000");
    let shown = s.stage.sys.track_shown().unwrap();
    assert_eq!((s.stage.shell.screen(), shown.ready, shown.name), (Id::TrackShow, Some(true), row.name));
    assert!((680..=740).contains(&shown.trip.metres) && (600..=640).contains(&shown.trip.seconds), "{shown:?}");
    let (all, _) = files(eject(&mut s), "/Tracks");
    assert_eq!(all.iter().map(|f| f.0.clone()).collect::<Vec<_>>(), [format!("{}.gpx", row.name.as_str())]);
    let r = read(&all[0].1);
    assert_eq!((r.stretches, r.marks), (2, vec!["1".to_string()]));
    // A straight road needs few points, and each lies where we were.
    assert!((4..20).contains(&r.points.len()), "{}", r.points.len());
    for (at, time) in r.points {
        assert!(hand_map::geo::distance_mm(at, walk(time.into()).at) < 100);
    }
}

/// A long book is being made ready to read. The track goes to the card all the
/// same, or a flat battery would cost more of it than ten seconds.
#[test]
fn a_track_does_not_wait_for_a_book() {
    let mut s = boot(vec![village::build()]);
    let mut card = Card::empty();
    let text = "It was the best of times, it was the worst of times.\n\n".repeat(400_000);
    put(&mut card, "/Books/Long.txt", text.as_bytes()).unwrap();
    insert(&mut s, card);
    s.stage.sys.rest.gps = true;
    play(&mut s, "open books; wait 500; open maps; tap 210 303; wait 500");
    // The beginning is written at once. This comes after it.
    play(&mut s, "open track; tap 110 303; open books; key enter");
    s.wait(12_000);
    let name = s.helpers.names("/Tracks").pop().unwrap();
    // It is still being made: the last of its files has no header yet.
    let book = s.helpers.names("/.handos/cache/books").into_iter().find(|n| n.ends_with(".txt")).unwrap();
    let book = s.helpers.contents(&format!("/.handos/cache/books/{book}")).unwrap();
    assert!(book.len() < text.len(), "{}", book.len());
    let track = s.helpers.contents(&format!("/Tracks/{name}")).unwrap();
    assert_eq!(read(core::str::from_utf8(&track).unwrap()).marks.len(), 1);
}

/// The card leaves in the middle of a track: its file is complete as far as it
/// goes, and the track goes on in another one.
#[test]
fn a_track_survives_its_card() {
    let mut s = boot(vec![village::build()]);
    insert(&mut s, Card::empty());
    s.stage.sys.rest.gps = true;
    play(&mut s, "open maps; tap 210 303");
    for _ in 0..10 {
        // Marks make points of a straight road.
        play(&mut s, "press space; open track; tap 110 303");
        s.wait(20_000);
    }
    let (first, card) = files(eject(&mut s), "/Tracks");
    assert_eq!((first.len(), read(&first[0].1).marks.len()), (1, 10));
    // Finished without a card, it waits for one, and says so.
    play(&mut s, "press space; open track; tap 110 303; wait 5000; tap 205 303; key right; key enter; wait 20000");
    assert_eq!(s.stage.sys.track_saving(), Saving::NoCard);
    insert(&mut s, card);
    s.wait(1000);
    assert_eq!(s.stage.sys.track_saving(), Saving::Done);
    let (all, _) = files(eject(&mut s), "/Tracks");
    assert_eq!((all.len(), all.contains(&first[0])), (2, true));
    let second = all.iter().find(|f| **f != first[0]).unwrap();
    assert_eq!(read(&second.1).marks, ["11"]);
}

/// A full card keeps what is there; the page says that it is tried again, and
/// it works once there is room.
#[test]
fn a_track_waits_for_room() {
    let mut s = boot(vec![village::build()]);
    let mut card = Card::Memory(blank(FsKind::Fat32, 1, 64 << 11));
    put(&mut card, "/old", &vec![1; 1 << 20]).unwrap();
    insert(&mut s, card);
    // In the trash it still needs its room.
    play(&mut s, "open files; wait 500");
    assert!(s.stage.sys.trash_file(0).is_some());
    s.wait(1000);
    let (free, mut card) = block_on(async {
        let mut cache = vec![CacheSlot::EMPTY; 8];
        let mut v = Volume::mount(eject(&mut s), &mut cache, MountOptions::default()).await.unwrap();
        let free = v.free_bytes().await.unwrap();
        (free, v.unmount().await.0)
    });
    put(&mut card, "/big", &vec![1; free as usize]).unwrap();
    insert(&mut s, card);
    s.stage.sys.rest.gps = true;
    play(
        &mut s,
        "open maps; tap 210 303; wait 30000; press space; open track; tap 205 303; key right; key enter; wait 1000",
    );
    assert_eq!(s.stage.sys.track_saving(), Saving::Failed);
    s.stage.sys.empty_trash();
    s.wait(30_000);
    assert_eq!(s.stage.sys.track_saving(), Saving::Done);
    let (all, _) = files(eject(&mut s), "/Tracks");
    assert_eq!((all.len(), read(&all[0].1).points.len()), (1, 2), "and no empty one beside it");
}

/// Places are kept by a finger on the map, found, renamed and deleted, and are
/// there after a restart.
#[test]
fn places_are_kept() {
    let mut s = boot(vec![village::build()]);
    insert(&mut s, Card::empty());
    let names = |s: &Sim<Real>| {
        (0..).map_while(|i| s.stage.sys.my_place(i)).map(|p| p.name.as_str().to_string()).collect::<Vec<_>>()
    };
    play(&mut s, "open maps; wait 300");
    let (middle, zoom) = s.stage.sys.map_place();
    s.stage.hold(60, 100);
    s.wait(300);
    assert_eq!(s.stage.shell.sheet(), Some(Id::Rename));
    play(&mut s, "type Café <&> bench; key enter; wait 1000");
    let p = s.stage.sys.my_place(0).unwrap();
    let (a, b) = (p.at.pixel(zoom), middle.pixel(zoom));
    assert_eq!((a.0 - b.0, a.1 - b.1), (60 - 120, 100 - 154));
    play(&mut s, "open mapplaces; wait 300; tap 20 303; type Second; key enter; wait 1000");
    assert_eq!(names(&s), ["Second", "Café <&> bench"]);
    let mut found = Vec::new();
    s.stage.sys.find("cafe", &mut |h| found.push(h));
    assert_eq!(s.stage.sys.place(found[0].id).unwrap().at, p.at);
    s.stage.keys(&[Key::Command('E')]);
    s.wait(100);
    play(&mut s, "type -time; key enter; wait 1000");
    s.stage.keys(&[Key::Down, Key::Command('T')]);
    assert_eq!(names(&s), ["Second-time"]);
    s.wait(1000);
    // Undo.
    s.stage.keys(&[Key::Command('Z')]);
    s.wait(1000);
    assert_eq!(names(&s), ["Second-time", "Café <&> bench"]);
    let card = eject(&mut s);
    assert!(names(&s).is_empty());
    let (all, card) = files(card, "/Maps");
    assert_eq!(all.len(), 1);
    assert!(all[0].1.contains("Café &lt;&amp;&gt; bench"));
    let mut s = boot(vec![village::build()]);
    insert(&mut s, card);
    assert_eq!(names(&s), ["Second-time", "Café <&> bench"]);
    // As far as a file can tell: a ten-millionth of a degree.
    let far = hand_map::geo::distance_mm(s.stage.sys.my_place(1).unwrap().at.lat_lon(), p.at.lat_lon());
    assert!(far < 50, "{far}");
}

/// A file with more in it than we know is read, and never written.
#[test]
fn a_foreign_file_of_places_stays_as_it_is() {
    let one = |i: u32| format!("<wpt lat=\"51.0\" lon=\"{}\"><name>P{i}</name></wpt>", f64::from(i) / 100.0);
    let many: String = (0..130).map(one).collect();
    for inside in [many, one(1) + "<trk><trkseg><trkpt lat=\"1\" lon=\"1\"/></trkseg></trk>"] {
        let text = format!("<?xml version=\"1.0\"?><gpx version=\"1.1\">{inside}</gpx>");
        let mut card = Card::empty();
        put(&mut card, "/Maps/Places.gpx", text.as_bytes()).unwrap();
        let mut s = boot(vec![village::build()]);
        insert(&mut s, card);
        let p = s.stage.sys.my_place(0).unwrap();
        assert_eq!(s.stage.sys.keep_place(None, &p), Err(PlaceFault::Foreign));
        assert!(!s.stage.sys.trash_place(0));
        s.wait(1000);
        assert_eq!(files(eject(&mut s), "/Maps").0[0].1, text);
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
