//! All targets. Those with a body in a crate's `fuzz` folder share it with cargo-fuzz and with the crate's tests.
use crate::samples::{corpus, folder, unhex};
use crate::{Target, card as texts_on_card, files, json, mesh, net, others, records};
use hand_map::format::HEADER_LEN;
use hand_map::label::{Face, Font};
use hand_map::{draw, format, gpx, label, make, mvt, pmtiles};
use hand_rune_abi::calls::Permissions;
use hand_rune_abi::msg::SOURCE_MAX;
use hand_rune_abi::package::{self, Manifest, Package};

#[path = "../../hand-audio/fuzz/src/lib.rs"]
mod audio;
#[path = "../../hand-blue/tests/damage/mod.rs"]
mod blue;
#[path = "../../hand-books/fuzz/src/lib.rs"]
mod books;
#[path = "../../hand-cell/tests/damage/mod.rs"]
mod cell;
#[path = "../../hand-games/fuzz/src/lib.rs"]
mod games;
#[path = "../../hand-hid/tests/damage/mod.rs"]
mod hid;
#[path = "../../hand-image/fuzz/src/lib.rs"]
mod image;
#[path = "../../hand-index/fuzz/src/lib.rs"]
mod index;
#[path = "../../hand-library/fuzz/src/lib.rs"]
mod library;
#[path = "../../hand-otp/fuzz/src/lib.rs"]
mod otp;
#[path = "../../hand-player/fuzz/src/lib.rs"]
mod player;
#[path = "../../hand-settings/fuzz/src/lib.rs"]
mod settings;
#[path = "../../hand-speech/fuzz/src/lib.rs"]
mod speech;
#[path = "../../hand-tags/fuzz/src/lib.rs"]
mod tags;
#[path = "../../hand-usb/tests/damage/mod.rs"]
mod usb;
#[path = "../../hand-wg/tests/damage/mod.rs"]
mod wg;

/// A target whose samples are the stored inputs of `$crate/tests/corpus/$corpus`.
macro_rules! stored {
    ($name:literal, $of:literal, $corpus:literal, $run:expr) => {
        stored!($name, $of, $corpus, $run, 64 << 10, &[])
    };
    ($name:literal, $of:literal, $corpus:literal, $run:expr, $most:expr, $words:expr) => {
        Target { name: $name, samples: || corpus($of, $corpus), most: $most, words: $words, run: $run }
    };
}

pub fn all() -> Vec<Target> {
    use audio::targets as a;
    const XML: &[&[u8]] = &[
        b"<",
        b"</",
        b"/>",
        b"<![CDATA[",
        b"]]>",
        b"<!--",
        b"-->",
        b"&#x0;",
        b"&amp;",
        b"&#1114112;",
        b"<?xml",
        b"\xef\xbb\xbf",
    ];
    let mut all = vec![
        stored!("audio-any", "hand-audio", "decode_any", a::decode_any),
        stored!("audio-wav", "hand-audio", "wav", a::wav),
        stored!("audio-mp3", "hand-audio", "mp3", a::mp3),
        stored!("audio-flac", "hand-audio", "flac", a::flac),
        stored!("audio-vorbis", "hand-audio", "vorbis", a::vorbis),
        stored!("audio-opus", "hand-audio", "opus", a::opus),
        stored!(
            "audio-ogg",
            "hand-audio",
            "ogg",
            a::ogg,
            64 << 10,
            &[b"OggS\0", b"OpusHead", b"\x01vorbis", b"\x03vorbis"]
        ),
        stored!(
            "audio-probe",
            "hand-audio",
            "probe",
            a::probe,
            64 << 10,
            &[b"ID3", b"OggS", b"fLaC", b"RIFF", b"\xff\xfb"]
        ),
        stored!(
            "tags-meta",
            "hand-tags",
            "meta",
            tags::meta,
            64 << 10,
            &[b"ID3\x03", b"ID3\x04", b"TIT2", b"APIC", b"USLT", b"APETAGEX", b"TAG"]
        ),
        stored!(
            "tags-lyrics",
            "hand-tags",
            "lyrics",
            tags::lyrics,
            16 << 10,
            &[b"[00:01.00]", b"[offset:", b"[", b"]", b"<00:"]
        ),
        stored!("books-convert", "hand-books", "books_convert", books::books_convert, 64 << 10, XML),
        stored!("books-layout", "hand-books", "books_layout", books::books_layout, 16 << 10, &[]),
        stored!(
            "books-zip",
            "hand-books",
            "books_zip",
            books::books_zip,
            64 << 10,
            &[b"PK\x01\x02", b"PK\x03\x04", b"PK\x05\x06", b"PK\x06\x06", b"PK\x06\x07"]
        ),
        stored!("books-epub", "hand-books", "books_epub", books::books_epub, 64 << 10, XML),
        stored!(
            "image-decode",
            "hand-image",
            "decode",
            image::decode,
            64 << 10,
            &[b"\xff\xda", b"\xff\xc4", b"\xff\xc2", b"\xff\xdd", b"IDAT", b"tRNS", b"PLTE", b"\x21\xf9"]
        ),
        stored!("image-thumb", "hand-image", "decode", image::thumb, 64 << 10, &[]),
        stored!("card-index", "hand-index", "index_open", index::index_open),
        stored!("card-library", "hand-library", "library_open", library::library_open),
        stored!(
            "otp-uri",
            "hand-otp",
            "otp_uri",
            otp::otp_uri,
            4 << 10,
            &[b"otpauth://", b"totp/", b"&secret=", b"&digits=", b"&period=", b"%", b"%00"]
        ),
        Target { name: "wireguard", samples: wg::samples, most: 4 << 10, words: wg::WORDS, run: wg::run },
        stored!("player-queue", "hand-player", "player_queue", player::player_queue),
        stored!("player-resume", "hand-player", "player_resume", player::player_resume),
        stored!("settings-mount", "hand-settings", "settings_mount", settings::settings_mount),
        stored!("speech-text", "hand-speech", "tts_text", speech::tts_text, 4 << 10, &[]),
        stored!("speech-synth", "hand-speech", "tts_synth", speech::tts_synth, 1 << 10, &[]),
        stored!("speech-lexicon", "hand-speech", "tts_lexicon", speech::tts_lexicon),
        stored!("games-tiles", "hand-games", "tiles_keys", games::tiles_keys, 4 << 10, &[]),
        stored!("games-blocks", "hand-games", "blocks_keys", games::blocks_keys, 4 << 10, &[]),
        stored!("games-solitaire", "hand-games", "solitaire_keys", games::solitaire_keys, 4 << 10, &[]),
        stored!("games-salvo", "hand-games", "salvo_keys", games::salvo_keys, 4 << 10, &[]),
        stored!("games-bricks", "hand-games", "bricks_keys", games::bricks_keys, 4 << 10, &[]),
        stored!("card-mount", "hand-fs", "mount_walk", card, 1 << 10, &[]),
        Target { name: "card-chains", samples: chains, most: 251, words: &[], run: hand_fs::crafted::run },
        Target { name: "map-tile", samples: tiles, most: 48 << 10, words: &[], run: tile },
        Target {
            name: "map-make",
            samples: sources,
            most: 64 << 10,
            words: &[b"water", b"ocean", b"places", b"highway", b"motorway"],
            run: source,
        },
        Target { name: "map-pmtiles", samples: directories, most: 8 << 10, words: &[], run: directory },
        Target { name: "map-gpx", samples: tracks, most: 64 << 10, words: XML, run: track },
        Target {
            name: "terminal",
            samples: recordings,
            most: 32 << 10,
            words: &[
                b"\x1b[",
                b"\x1b]0;",
                b"\x1b[?1049h",
                b"\x1b[1;1r",
                b"\x1b[99999999999999999999",
                b"\x1b[2J",
                b"\x1bM",
                b"\x1b[65535S",
            ],
            run: terminal,
        },
        Target {
            name: "telnet",
            samples: orders,
            most: 8 << 10,
            words: &[
                b"\xff\xfd\x18",
                b"\xff\xfe\x1f",
                b"\xff\xfb\x01",
                b"\xff\xfc\x01",
                b"\xff\xfa\x18\x01\xff\xf0",
                b"\xff\xff",
                b"\r\0",
            ],
            run: telnet,
        },
        Target {
            name: "gps",
            samples: fixes,
            most: 4 << 10,
            words: &[b"\xb5\x62\x01\x07", b"$GNRMC,", b"$GNGGA,", b"*", b"\r\n"],
            run: gps,
        },
        Target {
            name: "app-file",
            samples: apps,
            most: 40 << 10,
            words: &[
                b"\n\n",
                b"// uses: ",
                b"// id: ",
                b"// icon: ",
                b"// check: ",
                b"// HandOS app 2",
                b"\r\n",
                b"\xe2\x80\xae",
            ],
            run: app,
        },
        Target { name: "cell-message", samples: texts, most: 192, words: &[], run: cell::message },
        Target {
            name: "cell-modem",
            samples: || vec![cell::TALK.into()],
            most: 4 << 10,
            words: &[b"\r\nOK\r\n", b"+CMGL: ", b"+CLCC: ", b"+CDS: 25\r\n", b"> ", b"\"", b",", b"RING\r\n"],
            run: cell::modem,
        },
    ];
    all.push(Target {
        name: "hid",
        samples: hid::samples,
        most: 2 << 10,
        words: &[b"\xa1\x01", b"\x05\x07"],
        run: hid::keyboard,
    });
    all.push(Target {
        name: "bluetooth",
        samples: blue::samples,
        most: 2 << 10,
        words: &[b"\x01\x3e\x13\x01\x00\x01\x00\x00", b"\x01\x08\x04\x00\x01\x00\x01", b"\x04\x00\x1b\x10\x00"],
        run: |data| _ = blue::radio(data),
    });
    all.push(Target {
        name: "usb",
        samples: usb::samples,
        most: 1 << 10,
        words: &[b"\x01\x2a\x00", b"\x01\x28\x00", b"\x04\x2a\x00", b"\x09", b"\x0a"],
        run: usb::hostile,
    });
    all.extend(net::targets());
    all.extend(mesh::targets());
    all.extend(records::targets());
    all.extend(texts_on_card::targets());
    all.extend(files::targets());
    all.extend(json::targets());
    all.extend(others::targets());
    all
}

/// Apps as files, with and without all that their heads can say.
fn apps() -> Vec<Vec<u8>> {
    let manifest = |id: &str, uses| Manifest {
        id: id.into(),
        name: "Tea timer".into(),
        category: "Daily".into(),
        version: 3,
        uses: Permissions(uses),
    };
    let source = "pub fn start() { #{ left: 180 } }\npub fn view(s) { ui::page(\"Tea\", []) }\n";
    let file = |id, uses, icon, source: &str| {
        let mut out = String::new();
        Package { manifest: manifest(id, uses), icon, source }.write(&mut out).unwrap();
        out.into_bytes()
    };
    vec![
        file("tea-timer", 0b101, Some([0x3c; 128]), source),
        file("t", 0, None, ""),
        file("long", 0, None, &source.repeat(400)),
        format!("{}\n// name: Tea\n\n{source}", package::FIRST_LINE).into(),
    ]
}

fn app(data: &[u8]) {
    let Ok(p) = package::read(data) else { return };
    assert!(p.source.len() <= SOURCE_MAX && package::is_id(&p.manifest.id));
    assert!(!p.manifest.name.is_empty() && !p.manifest.name.contains(char::is_control));
    // What was read is written, and read as the same.
    let mut out = String::new();
    p.write(&mut out).unwrap();
    assert_eq!(package::read(out.as_bytes()), Ok(p));
}

/// Text messages: one from a published example, one part of a longer one, and a report.
fn texts() -> Vec<Vec<u8>> {
    [
        "0891180978563412F0040B809010325476F80008022031611463630A30533093306B3061306F",
        "0044048121430000622113210000401205000 3CC0201906536FB0DBABFE56C32",
        "0006290181016221132100004062211321000040 00",
    ]
    .map(|s| unhex(&s.replace(' ', "")))
    .into()
}

/// A chain that ends, and one in a circle, for each volume.
fn chains() -> Vec<Vec<u8>> {
    let chain = |last: u8| move |volume: u8| std::iter::once(volume).chain(1..200).chain([last]).collect();
    (0..8).map(chain(255)).chain((0..8).map(chain(90))).collect()
}

fn card(data: &[u8]) {
    static BASES: std::sync::LazyLock<Vec<Vec<u8>>> = std::sync::LazyLock::new(hand_fs::host::fuzz_bases);
    let bases: Vec<&[u8]> = BASES.iter().map(Vec::as_slice).collect();
    hand_fs::host::fuzz_one(&bases, data);
}

// -- Maps

fn varint(out: &mut Vec<u8>, v: u32) {
    let mut b = [0; 5];
    let n = format::write_varint(v, &mut b);
    out.extend_from_slice(&b[..n]);
}

fn bytes(out: &mut Vec<u8>, tag: u32, b: &[u8]) {
    varint(out, tag << 3 | 2);
    varint(out, b.len() as u32);
    out.extend_from_slice(b);
}

/// A layer of a vector tile (the format of Mapbox, as protobuf): one feature for each kind, drawn as `shape`.
fn layer(name: &str, shape: u32, kinds: &[(&str, &str)], points: &[(i32, i32)]) -> Vec<u8> {
    let mut l = Vec::new();
    bytes(&mut l, 1, name.as_bytes());
    let mut geometry = Vec::new();
    let mut last = (0, 0);
    for (i, p) in points.iter().enumerate() {
        match i {
            0 => varint(&mut geometry, 1 << 3 | 1),
            1 => varint(&mut geometry, (points.len() as u32 - 1) << 3 | 2),
            _ => {}
        }
        varint(&mut geometry, format::zigzag(p.0 - last.0));
        varint(&mut geometry, format::zigzag(p.1 - last.1));
        last = *p;
    }
    if shape == 3 {
        varint(&mut geometry, 1 << 3 | 7);
    }
    for i in 0..kinds.len() as u32 {
        let mut f = Vec::new();
        bytes(&mut f, 2, &[0, 3 * i as u8, 1, 3 * i as u8 + 1, 2, 3 * i as u8 + 2]);
        varint(&mut f, 3 << 3);
        varint(&mut f, shape);
        bytes(&mut f, 4, &geometry);
        bytes(&mut l, 2, &f);
    }
    ["kind", "kind_detail", "name"].iter().for_each(|k| bytes(&mut l, 3, k.as_bytes()));
    for (kind, detail) in kinds {
        for v in [kind, detail, &"Quay of the Old Town"] {
            let mut value = Vec::new();
            bytes(&mut value, 1, v.as_bytes());
            bytes(&mut l, 4, &value);
        }
    }
    varint(&mut l, 5 << 3);
    varint(&mut l, 4096);
    l
}

fn sources() -> Vec<Vec<u8>> {
    let ring = [(100, 100), (3000, 100), (3000, 3000), (100, 3000)];
    let line = [(0, 0), (900, 40), (1000, 900), (4000, 4000)];
    let parts = [
        layer("water", 3, &[("ocean", ""), ("lake", ""), ("river", "")], &ring),
        layer("landuse", 3, &[("park", ""), ("forest", "")], &ring),
        layer("buildings", 3, &[("building", "")], &ring),
        layer("roads", 2, &[("minor_road", "residential"), ("highway", "motorway"), ("rail", ""), ("path", "")], &line),
        layer("boundaries", 2, &[("country", ""), ("region", "")], &line),
        layer("places", 1, &[("locality", "town"), ("locality", "city")], &[(5, 5)]),
    ];
    let whole = |all: &[Vec<u8>]| {
        let mut t = Vec::new();
        all.iter().for_each(|l| bytes(&mut t, 3, l));
        t
    };
    let mut v: Vec<_> = parts.iter().map(|p| whole(std::slice::from_ref(p))).collect();
    v.push(whole(&parts));
    v
}

fn made(source: &[u8], zoom: u8, part: make::Part, list: usize, room: usize) -> Vec<u8> {
    let (mut list, mut points) = (vec![0; list], [make::Point::default(); 64]);
    let mut out = vec![0; room];
    let n = make::tile(
        source,
        zoom,
        part,
        &mut make::Work { list: &mut list, points: &mut points, stop: &|| false },
        &mut out,
    )
    .len;
    out.truncate(n);
    out
}

fn tiles() -> Vec<Vec<u8>> {
    let sources = sources();
    let all: Vec<_> = sources.iter().map(|s| made(s, 15, make::Part::default(), 4000, format::MAX_TILE)).collect();
    assert!(all.iter().filter(|t| !t.is_empty()).count() > 4, "the sources are no longer understood");
    all
}

/// Letters are boxes.
struct Boxes;

impl Font for Boxes {
    fn advance(&self, _: Face, _: char) -> i32 {
        6
    }
    fn rows(&self, _: Face) -> (i32, i32) {
        (8, 2)
    }
    fn pixels(&self, _: Face, _: char, put: &mut dyn FnMut(i32, i32)) {
        (0..40).for_each(|i| put(i % 5, i / 5));
    }
}

fn read_tile(data: &[u8], zoom: u8, part: draw::Part) {
    for f in format::features(data) {
        f.points(|_, _, _| {});
        _ = (f.at(), f.room());
    }
    let (mut out, mut mask) = (Box::new(draw::Bitmap::WHITE), Box::new(draw::Bitmap::WHITE));
    draw::draw(data, zoom, part, &mut out, &mut mask);
    label::labels(data, zoom, part, &Boxes).paint_on(&Boxes, &mut out);
}

fn tile(data: &[u8]) {
    for (zoom, deeper, x, y) in [(15, 0, 0, 0), (17, 2, 3, 1), (11, 0, 0, 0), (255, 200, u16::MAX, 65_535)] {
        read_tile(data, zoom, draw::Part { deeper, x, y });
    }
    let (mut records, mut words, mut seen) = (vec![0; 4000], vec![0; 200], vec![0; 200]);
    let mut names = hand_map::make::Names::new(&mut records, &mut words, &mut seen);
    names.take(data, 15, 32_767, 0, |_| true);
    let (records, words) = names.finish();
    assert!(records.len() <= 4000 && words.len() <= 200);
}

fn source(data: &[u8]) {
    let n = data.len();
    for l in mvt::layers(data) {
        let mut room = [0; 4];
        let index = l.find_values(&mut room);
        l.features(index).for_each(|f| f.points(|_, _, _| {}));
    }
    let part = make::Part { deeper: (n % 5) as u8, x: 0, y: (n % 2) as u32 };
    // The tile is read by the device afterwards.
    let out = made(data, [6, 9, 13, 15][n % 4], part, [40, 4000][n / 4 % 2], [4096, format::MAX_TILE][n / 8 % 2]);
    read_tile(&out, 15, draw::Part::default());
    made(data, 15, part, 40, 7);
}

fn directories() -> Vec<Vec<u8>> {
    // Number, run, length and offset, in columns.
    let of = |entries: &[[u32; 4]]| {
        let mut out = Vec::new();
        varint(&mut out, entries.len() as u32);
        (0..4).for_each(|c| entries.iter().for_each(|e| varint(&mut out, e[c])));
        out
    };
    let mut header = vec![0; pmtiles::HEADER_LEN];
    header[..8].copy_from_slice(b"PMTiles\x03");
    vec![header, of(&[[5, 1, 100, 1], [1, 3, 50, 0], [14, 0, 700, 901], [2980, 1, 1, 0]]), of(&[[0, 1, 1, 1]; 200])]
}

fn directory(data: &[u8]) {
    if let Some(b) = data.first_chunk() {
        _ = pmtiles::Header::decode(b);
    }
    if let Some(b) = data.first_chunk::<HEADER_LEN>()
        && let Ok(h) = format::Header::decode(b)
    {
        _ = (h.encode(), (0..=255).filter(|z| h.level_for(*z).is_some()).count());
        h.levels.iter().flatten().for_each(|l| _ = (l.tiles(), l.entry(3, 4), l.entry(u32::MAX, u32::MAX)));
    }
    [0, 7, 3000, u64::MAX].iter().for_each(|id| _ = pmtiles::find(data, *id));
    assert!(pmtiles::entries(data).count() <= data.len());
}

const GPX: &str = "<?xml version=\"1.0\"?><gpx version=\"1.1\"><wpt lat=\"48.5\" lon='-123.25'><ele>12.5</ele>\
    <time>2026-12-24T10:41:00Z</time><name>Gate &amp; <![CDATA[<wall>]]></name></wpt><!-- a -- b --><trk><name>Way</name>\
    <trkseg><trkpt lat=\"1\" lon=\"2\"><ele>-3</ele><time>2026-12-24T10:41:00.5+01:30</time><extensions><name>x</name>\
    </extensions></trkpt><trkpt lat=\"1.0000001\" lon=\"179.9999999\"/></trkseg></trk><rte><rtept lat=\"-90\" lon=\"180\"/>\
    </rte></gpx>";

fn tracks() -> Vec<Vec<u8>> {
    vec![GPX.into(), GPX.replace("><", ">\n <").into()]
}

fn track(data: &[u8]) {
    let mut out = String::new();
    let mut w = gpx::Writer::start(&mut out).expect("a string takes all");
    w.track(&mut out, "x").expect("a string takes all");
    let (mut r, mut n) = (gpx::Reader::new(), 0);
    for piece in data.chunks(1 + data.len() % 200) {
        r.push(piece, |e| {
            n += 1;
            if let gpx::Event::TrackPoint(p) = e {
                w.track_point(&mut out, &p).expect("a string takes all");
            }
        });
    }
    assert!(n <= data.len());
    w.end(&mut out).expect("a string takes all");
    // What was written can be read.
    let mut again = 0;
    gpx::Reader::new().push(out.as_bytes(), |e| again += usize::from(matches!(e, gpx::Event::TrackPoint(_))));
    assert_eq!(again, out.matches("<trkpt").count());
}

// -- The terminal and the GPS

fn recordings() -> Vec<Vec<u8>> {
    let all = folder("hand-term/tests/data");
    // The pictures next to the recordings are text without a single command.
    all.into_iter()
        .filter(|f| f.contains(&0x1b))
        .map(|mut f| {
            f.truncate(16 << 10);
            f
        })
        .collect()
}

fn terminal(data: &[u8]) {
    use hand_term::{Cell, Marked, Memory, Row, Terminal, cells_for};
    let (cols, rows) = (80, 33);
    let (mut cells, mut marks, mut history) =
        (vec![Cell::BLANK; cells_for(cols, rows)], vec![Marked::FREE; 64], vec![0; 3000]);
    let memory = Memory { cells: &mut cells, marks: &mut marks, history: &mut history };
    let mut t = Terminal::new(memory, 40 + data.len() % 41, 10 + data.len() % 24).expect("a size that fits");
    let mut row = Row::new();
    for (i, piece) in data.chunks(1000).enumerate() {
        t.feed(piece);
        if i % 3 == 2 {
            _ = t.resize(1 + data[i] as usize % cols, 1 + data[i + 1] as usize % rows);
            t.scroll_view(data[i] as isize - 100);
        }
        (0..t.size().1).for_each(|y| t.row(y, &mut row));
        _ = (t.cursor(), t.title().len(), t.take_events(), t.take_damage());
        t.clear_replies();
        t.view_end();
    }
}

fn orders() -> Vec<Vec<u8>> {
    vec![
        b"\xff\xfd\x18\xff\xfd\x1f\xff\xfb\x01\xff\xfb\x03\xff\xfa\x18\x01\xff\xf0\r\nlogin: ".to_vec(),
        b"no orders\r\0at all\r\n\xff\xff\xff\xfd\x22\xff\xfe\x1f\xff\xfd\x1f".to_vec(),
    ]
}

/// No more letters than bytes, and no host gets much more than it sends.
fn telnet(data: &[u8]) {
    use hand_term::telnet::{ANSWER_MAX, Telnet};
    let mut t = Telnet::new((40, 21));
    let (mut letters, mut answers) = (0, 0);
    for (i, b) in data.iter().enumerate() {
        let (letter, answer) = t.hear(*b);
        letters += usize::from(letter.is_some());
        answers += answer.len();
        if i % 500 == 499 {
            assert!(t.resize((u16::from(*b), 255)).len() <= ANSWER_MAX);
        }
    }
    assert!(letters <= data.len() && answers <= 5 * data.len(), "{letters}, {answers} of {}", data.len());
    let mut out = [0; 100];
    for room in [0, 1, 2, 3, 100] {
        let (took, len) = Telnet::say(data, &mut out[..room]);
        assert!(took <= data.len() && len <= room && took <= len);
    }
}

fn fixes() -> Vec<Vec<u8>> {
    let sentence = |s: &str| format!("${s}*{:02X}\r\n", s.bytes().fold(0, |a, b| a ^ b)).into_bytes();
    let framed = |class, id, payload: &[u8]| {
        let mut b = [0; 600];
        hand_board::gps::frame(class, id, payload, &mut b).expect("it fits").to_vec()
    };
    let mut v = vec![
        sentence("GNRMC,123456.25,A,4830.00000,S,12315.00000,W,0.1,,010630,,,A,V"),
        sentence("GNGGA,123456.00,4830.00000,S,12315.00000,W,1,12,0.98,-1.5,M,-20.0,M,,"),
        framed(1, 7, &[3; 92]),
        framed(1, 0x35, &[2; 8 + 12 * 12]),
        framed(5, 1, &[6, 0x8a]),
        framed(0x13, 0x60, &[1, 0, 0, 0x20, 0, 0, 0, 0]),
    ];
    v.push(v.concat());
    v
}

fn gps(data: &[u8]) {
    use hand_board::gps::{Decoder, Message};
    // Damage would nearly always be seen by the sums. So the same once more with sums that are right.
    let mut right = data.to_vec();
    for at in 0..right.len() {
        if right[at..].starts_with(b"\xb5\x62")
            && let Some(len) = right.get(at + 4..at + 6).map(|l| usize::from(l[0]) | usize::from(l[1]) << 8)
            && at + 8 + len <= right.len()
        {
            let sum = right[at + 2..at + 6 + len].iter().fold((0u8, 0u8), |(a, b), v| {
                let a = a.wrapping_add(*v);
                (a, b.wrapping_add(a))
            });
            (right[at + 6 + len], right[at + 7 + len]) = sum;
        }
    }
    for data in [data, &right] {
        let mut d = Decoder::new();
        for piece in data.chunks(1 + data.len() % 90) {
            d.take(piece, |m| match m {
                Message::Fix(p) => _ = (p.has_position(), format!("{p:?}")),
                Message::Satellites(s) => assert!(s.iter().count() <= s.len()),
                Message::Nmea(n) => _ = n.utc(),
                other => _ = format!("{other:?}"),
            });
        }
    }
}

#[test]
fn every_target_has_samples_that_it_takes() {
    let mut names = std::collections::BTreeSet::new();
    for t in all() {
        assert!(names.insert(t.name), "{} twice", t.name);
        let samples = (t.samples)();
        assert!(!samples.is_empty(), "{}", t.name);
        samples.iter().take(3).for_each(|s| (t.run)(&s[..s.len().min(t.most)]));
    }
}
