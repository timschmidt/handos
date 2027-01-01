//! Downloads of maps over the real network of this PC, from servers that the
//! tests start themselves on 127.0.0.1.

use hand_apps::Id;
use hand_apps::services::Maps as _;
use hand_apps::services::{Files as _, NameFault, Permission, Programs as _, RunState};
use hand_map::pmtiles::HEADER_LEN;
use hand_rune_abi::host::Asked;
use hand_sim::card::Card;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::{script, village};
use hand_ui::Key;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Files behind a list, as `cargo xtask maps serve` offers them.
struct Server {
    port: u16,
    /// Path and range of each request.
    seen: Arc<Mutex<Vec<(String, String)>>>,
    /// The connection breaks after so many bytes of a file.
    cut: Arc<AtomicUsize>,
}

const NEVER: usize = usize::MAX;

impl Server {
    fn new(files: Vec<(&'static str, Vec<u8>)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (seen, cut): (Arc<Mutex<Vec<_>>>, _) = (Arc::default(), Arc::new(AtomicUsize::new(NEVER)));
        let (log, limit, files) = (seen.clone(), cut.clone(), Arc::new(files));
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let (log, limit, files) = (log.clone(), limit.clone(), files.clone());
                s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
                std::thread::spawn(move || answer(s, &files, &log, &limit));
            }
        });
        Self { port, seen, cut }
    }

    fn requests(&self, path: &str) -> Vec<String> {
        self.seen.lock().unwrap().iter().filter(|r| r.0 == path).map(|r| r.1.clone()).collect()
    }
}

fn answer(
    s: TcpStream,
    files: &[(&'static str, Vec<u8>)],
    log: &Mutex<Vec<(String, String)>>,
    cut: &AtomicUsize,
) -> Option<()> {
    let mut s = BufReader::new(s);
    loop {
        let (mut path, mut range) = (String::new(), String::new());
        loop {
            let mut line = String::new();
            s.read_line(&mut line).ok().filter(|n| *n > 0)?;
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some(p) = line.strip_prefix("GET ") {
                path = p.split(' ').next()?.into();
            }
            if let Some(r) = line.strip_prefix("Range: bytes=") {
                range = r.into();
            }
        }
        log.lock().unwrap().push((path.clone(), range.clone()));
        let out = s.get_mut();
        if path == "/" {
            let list: String = files
                .iter()
                .map(|(name, f)| {
                    let sum: String = Sha256::digest(f).iter().map(|b| format!("{b:02x}")).collect();
                    let sum = if name.ends_with(".hmap") { sum } else { "-".into() };
                    format!("{} {sum} {name}\n", f.len())
                })
                .collect();
            write!(out, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{list}", list.len()).ok()?;
            continue;
        }
        let Some((_, f)) = files.iter().find(|f| f.0.replace(' ', "%20") == path[1..]) else {
            write!(out, "HTTP/1.1 404 No\r\nContent-Length: 0\r\n\r\n").ok()?;
            continue;
        };
        let (from, to) = range.split_once('-').map_or((0, f.len()), |(a, b)| {
            (a.parse().unwrap(), b.parse::<usize>().map_or(f.len(), |b| (b + 1).min(f.len())))
        });
        let part = &f[from..to];
        let status = if range.is_empty() { "200 OK" } else { "206 Part" };
        write!(out, "HTTP/1.1 {status}\r\nETag: \"1\"\r\nContent-Length: {}\r\n", part.len()).ok()?;
        if !range.is_empty() {
            write!(out, "Content-Range: bytes {from}-{}/{}\r\n", to - 1, f.len()).ok()?;
        }
        write!(out, "\r\n").ok()?;
        let left = cut.load(SeqCst);
        if left < part.len() {
            out.write_all(&part[..left]).ok()?;
            return None;
        }
        out.write_all(part).ok()?;
    }
}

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

/// A PMTiles world whose tiles are all the same: a road from west to east.
fn world() -> Vec<u8> {
    const LAST: u8 = 15;
    let mut line = Vec::new();
    // To (0, 1000), then 4096 to the east.
    [9, 0, 2000, 2 | 1 << 3, 8192, 0].iter().for_each(|v| varint(&mut line, *v));
    let mut feature = Vec::new();
    field(&mut feature, 2, &[0, 0, 1, 1]);
    feature.extend([3 << 3, 2]);
    field(&mut feature, 4, &line);
    let mut layer = Vec::new();
    field(&mut layer, 1, b"roads");
    field(&mut layer, 2, &feature);
    for k in ["kind", "kind_detail"] {
        field(&mut layer, 3, k.as_bytes());
    }
    for v in ["major_road", "primary"] {
        let mut b = Vec::new();
        field(&mut b, 1, v.as_bytes());
        field(&mut layer, 4, &b);
    }
    layer.extend([5 << 3, 0x80, 0x20]);
    let mut tile = Vec::new();
    field(&mut tile, 3, &layer);
    // One entry for every tile of every zoom.
    let mut root = Vec::new();
    let all = ((1u64 << (2 * (u32::from(LAST) + 1))) - 1) / 3;
    [1, 0, all, tile.len() as u64, 1].iter().for_each(|v| varint(&mut root, *v));
    let mut file = vec![0; HEADER_LEN];
    file[..8].copy_from_slice(b"PMTiles\x03");
    file[97..102].copy_from_slice(&[1, 1, 1, 0, LAST]);
    for (i, part) in [root, b"{}".to_vec(), Vec::new(), tile].into_iter().enumerate() {
        let at = file.len() as u64;
        file[8 + 16 * i..][..8].copy_from_slice(&at.to_le_bytes());
        file[16 + 16 * i..][..8].copy_from_slice(&(part.len() as u64).to_le_bytes());
        file.extend(part);
    }
    file
}

/// A card in a file, which goes with the test.
struct CardFile(PathBuf);

impl CardFile {
    fn new(name: &str) -> Self {
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}.img", std::process::id()));
        _ = std::fs::remove_file(&path);
        Self(path)
    }
}

impl Drop for CardFile {
    fn drop(&mut self) {
        _ = std::fs::remove_file(&self.0);
    }
}

fn boot(disk: &Disk, card: &CardFile, net: bool) -> Sim<Real> {
    let mut all = start(disk.clone(), Vec::new()).unwrap();
    all.1.insert(&mut all.0, Some(Card::open(&card.0).unwrap())).unwrap();
    if net {
        all.1.allow_net(&[]).unwrap();
    }
    let mut s = Sim::new(all);
    s.started();
    s
}

fn play(s: &mut Sim<Real>, script: &str) {
    script::run(s, script, 1).unwrap();
}

/// Real time passes for the server, so this waits for it.
#[track_caller]
fn until(s: &mut Sim<Real>, what: &str, f: impl Fn(&Sim<Real>) -> bool) {
    for _ in 0..1500 {
        s.wait(50);
        if f(s) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let areas: Vec<_> = (0..).map_while(|i| s.stage.sys.area(i)).collect();
    panic!("no {what}: {:?} {areas:?}", s.stage.sys.map_server());
}

fn done(s: &Sim<Real>) -> bool {
    s.stage.sys.area(0).is_some_and(|a| a.loading.is_none())
}

/// Types the server's address as an owner does.
fn set_server(s: &mut Sim<Real>, address: &str) {
    s.stage.sys.set_map_server("").unwrap();
    s.stage.open(Id::MapServer, 0);
    play(s, &format!("type {address}; key enter"));
}

#[test]
fn a_whole_map_comes_over_a_bad_line_and_a_power_cut() {
    let map = village::build();
    let server = Server::new(vec![("Ferrow lake.hmap", map.clone())]);
    let (disk, card) = (Disk::new(), CardFile::new("whole"));
    let mut s = boot(&disk, &card, true);
    set_server(&mut s, &format!("127.0.0.1:{}", server.port));
    assert_eq!(&*s.stage.sys.map_server().address, format!("http://127.0.0.1:{}", server.port));
    until(&mut s, "list", |s| s.stage.sys.map_source(0).is_some());
    let source = s.stage.sys.map_source(0).unwrap();
    assert_eq!((&*source.name, source.whole), ("Ferrow lake", true));

    server.cut.store(map.len() / 3, SeqCst);
    s.stage.open(Id::MapSave, 0);
    play(&mut s, "key enter");
    assert_eq!(s.stage.shell.screen(), Id::MapAreas);
    until(&mut s, "beginning", |s| s.stage.sys.area(0).is_some_and(|a| a.loading.is_some_and(|p| p > 10)));
    assert!(s.stage.sys.map_place().1 > 0);
    // In Files nobody takes away what the download still needs.
    play(&mut s, "open files; wait 300");
    let find = |s: &Sim<Real>, name: &str| {
        (0..s.stage.sys.files())
            .find(|i| s.stage.sys.file(*i).unwrap().name == *name)
            .unwrap_or_else(|| panic!("{name}"))
    };
    for name in ["Maps", "Ferrow lake.hmap.part", "Ferrow lake.hmap.note"] {
        let i = find(&s, name);
        let sys = &mut s.stage.sys;
        assert_eq!((sys.trash_file(i), sys.rename_file(i, "other")), (None, Err(NameFault::Busy)), "{name}");
        assert!(!sys.pick_up(i, false), "{name}");
        if name == "Maps" {
            sys.enter_folder(i);
            s.wait(300);
        }
    }
    // The settings are written after a moment; then the power goes.
    s.wait(3000);
    drop(s);
    server.cut.store(NEVER, SeqCst);
    let before = server.requests("/Ferrow%20lake.hmap").len();

    // Nothing is touched: it goes on by itself, where it was.
    let mut s = boot(&disk, &card, true);
    assert_eq!(&*s.stage.sys.area(0).unwrap().name, "Ferrow lake");
    until(&mut s, "map", done);
    play(&mut s, "open files; wait 300");
    let maps = find(&s, "Maps");
    assert_eq!(s.stage.sys.rename_file(maps, "Maps"), Ok(()), "free again");
    s.wait(300);
    let after = server.requests("/Ferrow%20lake.hmap");
    assert_eq!(after.len(), before + 1);
    assert!(after[before].starts_with(char::is_numeric) && !after[before].starts_with("0-"), "{after:?}");
    let a = s.stage.sys.area(0).unwrap();
    assert_eq!((&*a.name, a.bytes, a.trouble), ("Ferrow and the lake", map.len() as u64, ""));
    assert!(s.stage.sys.map_credit().contains("OpenStreetMap"));
    // The map is drawn from the card.
    let (at, zoom) = s.stage.sys.area_place(0).unwrap();
    s.stage.sys.set_map_place(at, zoom.max(14));
    s.stage.open(Id::Maps, 0);
    s.wait(3000);
    let black = hand_sim::pixels(s.stage.frame()).filter(|white| !white).count();
    assert!(black > 8000, "{black}");

    // Again, then away with it.
    assert!(s.stage.sys.update_area(0));
    until(&mut s, "update", |_| server.requests("/Ferrow%20lake.hmap").len() > after.len());
    until(&mut s, "updated map", done);
    s.stage.sys.delete_area(0);
    s.wait(300);
    assert!(s.stage.sys.area(0).is_none());
    drop(s);
    assert!(boot(&disk, &card, false).stage.sys.area(0).is_none());
}

#[test]
fn an_area_is_cut_out_of_a_large_file() {
    let server = Server::new(vec![("planet.pmtiles", world())]);
    let (disk, card) = (Disk::new(), CardFile::new("part"));
    let mut s = boot(&disk, &card, true);
    set_server(&mut s, &format!("http://localhost:{}/", server.port));
    until(&mut s, "list", |s| s.stage.sys.map_source(0).is_some());
    let place = |s: &mut Sim<Real>, zoom| {
        let here = hand_map::geo::World::new(village::HERE);
        s.stage.sys.set_map_place(here, zoom);
        s.stage.open(Id::MapSave, 0);
    };
    // Half a continent is too much, and the button says so.
    place(&mut s, 5);
    play(&mut s, "key enter");
    assert_eq!((s.stage.shell.screen(), s.stage.sys.area(0)), (Id::MapSave, None));
    place(&mut s, 13);
    play(&mut s, "key enter");
    until(&mut s, "map", done);
    let a = s.stage.sys.area(0).unwrap();
    assert_eq!(&*a.name, "51.00° N 0.99° W");
    let first = a.bytes;
    // The same once more gets another name.
    place(&mut s, 13);
    play(&mut s, "key enter");
    until(&mut s, "second", |s| s.stage.sys.area(1).is_some_and(|a| a.loading.is_none()));
    assert_eq!(&*s.stage.sys.area(1).unwrap().name, "51.00° N 0.99° W (2)");
    // Made again as it was, with the same zooms.
    let before = server.requests("/planet.pmtiles").len();
    assert!(s.stage.sys.update_area(0));
    until(&mut s, "update", |_| server.requests("/planet.pmtiles").len() > before);
    until(&mut s, "updated map", |s| (0..2).all(|i| s.stage.sys.area(i).is_some_and(|a| a.loading.is_none())));
    let all: Vec<_> = (0..2).map(|i| s.stage.sys.area(i).unwrap().bytes).collect();
    assert!(all.iter().all(|b| b.abs_diff(first) < 8), "{first} {all:?}");
    // One that is given up in the middle leaves nothing.
    place(&mut s, 11);
    server.cut.store(0, SeqCst);
    play(&mut s, "key enter");
    until(&mut s, "break", |s| s.stage.sys.area(2).is_some_and(|a| a.trouble == "No answer"));
    s.stage.sys.delete_area(2);
    s.wait(1000);
    assert!(s.stage.sys.area(2).is_none());
    let names: Vec<String> = s.helpers.names("/Maps");
    assert_eq!(names.len(), 2, "{names:?}");
}

#[test]
fn nothing_goes_out_unasked_and_troubles_are_told() {
    let server = Server::new(vec![("Good.hmap", village::build()), ("Bad.hmap", vec![7; 5000])]);
    let (disk, card) = (Disk::new(), CardFile::new("trouble"));
    // Without a server there is nothing to choose.
    let mut s = boot(&disk, &card, true);
    s.stage.open(Id::MapSave, 0);
    s.wait(500);
    play(&mut s, "key enter");
    assert_eq!((s.stage.sys.map_source(0), s.stage.sys.area(0)), (None, None));
    for (bad, why) in [
        ("https://tile.openstreetmap.org/", "Not allowed by its owner"),
        ("http://9.9.9.9/maps", "Not encrypted"),
        ("two words", "Not an address"),
        ("ftp://10.0.0.1/", "Not an address"),
    ] {
        assert_eq!(s.stage.sys.set_map_server(bad), Err(why), "{bad}");
        assert_eq!(&*s.stage.sys.map_server().address, "");
    }
    assert_eq!(s.stage.sys.set_map_server("maps.example.org/a"), Ok(()));
    assert_eq!(&*s.stage.sys.map_server().address, "https://maps.example.org/a");
    // Before a second has passed: nobody has asked that one.
    set_server(&mut s, &format!("127.0.0.1:{}/", server.port));
    until(&mut s, "list", |s| s.stage.sys.map_source(1).is_some());
    s.wait(2000);
    drop(s);

    // Without --net it says what it waits for, and asks nobody.
    let n = server.seen.lock().unwrap().len();
    let mut s = boot(&disk, &card, false);
    s.wait(3000);
    assert_eq!(s.stage.sys.map_server().trouble, "Waits for a network");
    assert_eq!(server.seen.lock().unwrap().len(), n);
    drop(s);

    // A file that is no map.
    let mut s = boot(&disk, &card, true);
    s.stage.open(Id::MapSave, 0);
    until(&mut s, "list", |s| s.stage.sys.map_source(1).is_some());
    play(&mut s, "tap 95 245; key down; key enter; tap 40 303");
    until(&mut s, "verdict", |s| s.stage.sys.area(0).is_some_and(|a| !a.trouble.is_empty()));
    assert_eq!(s.stage.sys.area(0).unwrap().trouble, "Not a map");
    s.stage.sys.delete_area(0);
    s.wait(300);
    assert_eq!((s.stage.sys.area(0), s.helpers.names("/Maps").len()), (None, 0));

    // A server that is gone, and a card that is taken out in the middle.
    s.stage.sys.set_map_server("127.0.0.1:1").unwrap();
    until(&mut s, "no answer", |s| s.stage.sys.map_server().trouble == "No answer");
}

/// The provider has no key exchange against quantum computers, which is no
/// concern of the tests.
#[allow(deprecated)]
fn provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// A server with a certificate of our own, for the name `web.localhost`, and
/// the certificate that stands behind it.
fn https(log: Arc<Mutex<Vec<String>>>) -> (u16, Vec<u8>) {
    use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
    let mut ca = CertificateParams::new([]).unwrap();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let root = CertifiedIssuer::self_signed(ca, KeyPair::generate().unwrap()).unwrap();
    let key = KeyPair::generate().unwrap();
    let leaf = CertificateParams::new(["web.localhost".to_owned()]).unwrap().signed_by(&key, &root).unwrap();
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
    let ring = Arc::new(provider());
    let config = rustls::ServerConfig::builder_with_provider(ring).with_safe_default_protocol_versions().unwrap();
    let config = Arc::new(config.with_no_client_auth().with_single_cert(vec![leaf.der().clone()], key).unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            let (config, log) = (config.clone(), log.clone());
            std::thread::spawn(move || {
                let tls = rustls::ServerConnection::new(config).unwrap();
                page(rustls::StreamOwned::new(tls, s), &log)
            });
        }
    });
    (port, root.der().to_vec())
}

fn page(s: impl std::io::Read + Write, log: &Mutex<Vec<String>>) -> Option<()> {
    use std::io::Read;
    let mut s = BufReader::new(s);
    loop {
        let (mut first, mut len) = (String::new(), 0);
        s.read_line(&mut first).ok().filter(|n| *n > 0)?;
        loop {
            let mut line = String::new();
            s.read_line(&mut line).ok().filter(|n| *n > 0)?;
            if let Some(n) = line.strip_prefix("Content-Length: ") {
                len = n.trim_end().parse().unwrap();
            }
            if line == "\r\n" {
                break;
            }
        }
        let mut body = vec![0; len];
        s.read_exact(&mut body).ok()?;
        let body = String::from_utf8(body).unwrap();
        let path = first.split(' ').nth(1)?.to_owned();
        log.lock().unwrap().push(format!("{} {path} {body}", first.split(' ').next()?));
        let (status, more, text) = match path.as_str() {
            "/list" => (200, "", "5000 - planet.pmtiles\n".to_owned()),
            "/tree" => (200, "", r#"{"name":"Ash"}"#.to_owned()),
            "/away" => (302, "Location: https://other.localhost/x\r\n", String::new()),
            "/odd" => (302, "Location: ftp://other.localhost/x\r\n", String::new()),
            "/long" => (200, "", "x".repeat(60 << 10)),
            "/most" => (200, "", "x".repeat(56 << 10)),
            // Nobody waits so long.
            "/slow" => {
                std::thread::sleep(Duration::from_secs(5));
                (200, "", String::new())
            }
            _ => (404, "", format!("no {body}")),
        };
        write!(s.get_mut(), "HTTP/1.1 {status} X\r\n{more}Content-Length: {}\r\n\r\n{text}", text.len()).ok()?;
        s.get_mut().flush().ok()?;
    }
}

/// OpenSSL as a server with a list of maps at `/list`, its port and the
/// certificate behind it. It has the key exchange against quantum computers.
fn openssl(dir: &hand_testkit::Scratch) -> (std::process::Child, u16, Vec<u8>) {
    use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};
    let mut ca = CertificateParams::new([]).unwrap();
    ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let root = CertifiedIssuer::self_signed(ca, KeyPair::generate().unwrap()).unwrap();
    let key = KeyPair::generate().unwrap();
    let leaf = CertificateParams::new(["web.localhost".to_owned()]).unwrap().signed_by(&key, &root).unwrap();
    std::fs::write(dir.join("cert"), leaf.pem()).unwrap();
    std::fs::write(dir.join("key"), key.serialize_pem()).unwrap();
    let list = "5000 - planet.pmtiles\n";
    let page = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{list}", list.len());
    std::fs::write(dir.join("list"), page).unwrap();
    let mut child = hand_testkit::tool("openssl")
        .args(["s_server", "-accept", "127.0.0.1:0", "-HTTP", "-cert", "cert", "-key", "key"])
        .current_dir(dir.join("."))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let port = loop {
        let mut line = String::new();
        assert!(out.read_line(&mut line).unwrap() > 0, "openssl does not start");
        if let Some(to) = line.strip_prefix("ACCEPT ") {
            break to.trim().rsplit(':').next().unwrap().parse().unwrap();
        }
    };
    std::thread::spawn(move || std::io::copy(&mut out, &mut std::io::sink()));
    (child, port, root.der().to_vec())
}

/// Black dots in the line that tells how the list came.
fn dots(s: &mut Sim<Real>) -> usize {
    let black =
        hand_sim::pixels(s.stage.frame()).enumerate().filter(|(i, white)| !white && (84..96).contains(&(i / 240)));
    black.count()
}

/// The page of the map server says how its list came.
#[test]
#[cfg_attr(not(feature = "tools"), ignore = "needs the program openssl, 3.5 or later")]
fn the_page_of_the_server_tells_what_protects_it() {
    let dir = hand_testkit::Scratch::new("openssl");
    let (mut child, port, root) = openssl(&dir);
    let (old, old_root) = https(Arc::default());
    let near = Server::new(vec![("planet.pmtiles", world())]);
    let mut all = start(Disk::new(), Vec::new()).unwrap();
    all.1.allow_net(&[&root, &old_root]).unwrap();
    let mut s = Sim::new(all);
    s.started();
    let mut seen = Vec::new();
    for (address, quantum) in [
        (format!("https://web.localhost:{port}/list"), Some(true)),
        (format!("https://web.localhost:{old}/list"), Some(false)),
        // Not encrypted at all, which only a computer nearby may be.
        (format!("127.0.0.1:{}", near.port), None),
    ] {
        set_server(&mut s, &address);
        s.stage.open(Id::MapServer, 0);
        until(&mut s, "list", |s| s.stage.sys.map_source(0).is_some());
        s.wait(500);
        assert_eq!(s.stage.sys.map_server().quantum, quantum, "{address}");
        if let Some(to) = std::env::var_os("HAND_PICTURES") {
            let to = PathBuf::from(to).join(format!("quantum-{quantum:?}.png"));
            hand_sim::save_png(s.stage.frame(), 2, &to).unwrap();
        }
        seen.push(dots(&mut s));
    }
    // Whatever the server says, it said it over such a connection.
    set_server(&mut s, &format!("https://web.localhost:{old}/nothing"));
    s.stage.open(Id::MapServer, 0);
    until(&mut s, "answer", |s| s.stage.sys.map_server().trouble == "Not on the server");
    assert_eq!(s.stage.sys.map_server().quantum, Some(false));
    // Without a connection there is nothing to tell.
    set_server(&mut s, "https://web.localhost:1/list");
    until(&mut s, "no answer", |s| s.stage.sys.map_server().trouble == "No answer");
    assert_eq!(s.stage.sys.map_server().quantum, None);
    _ = child.kill();
    _ = child.wait();
    assert!(seen[0] > 100 && seen[1] > 100 && seen[0] != seen[1], "{seen:?}");
    // The dotted line lies there otherwise.
    assert!(seen[2] < seen[0].min(seen[1]), "{seen:?}");
}

/// Runs a program to its end and allows what it asks for. What it printed, and
/// the hosts that the owner was asked about.
fn run(s: &mut Sim<Real>, source: &str) -> (Vec<String>, Vec<String>) {
    let id = s.stage.sys.create_program("Web", source).unwrap();
    s.stage.open(Id::Code, id);
    s.stage.keys(&[Key::Command('R')]);
    let mut asked = Vec::new();
    for _ in 0..600 {
        s.wait(50);
        s.stage.sys.stage(&mut |session, _, services, _| {
            let q = session.question().map(|q| q.what);
            if let Some(Asked::Permit { permission: Permission::Http, what }) = q {
                asked.push(what.as_str().to_owned());
            }
            if session.question().is_some() {
                session.agree(services, true);
            }
        });
        if s.stage.sys.progress().1 == RunState::Ended {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let r = s.stage.sys.report().unwrap();
    assert_eq!(s.stage.sys.progress().1, RunState::Ended, "{:?} {:?}", r.failure, r.flaws());
    ((0..r.lines()).map(|i| r.line(i).unwrap().text.to_string()).collect(), asked)
}

#[test]
fn a_program_reaches_the_hosts_that_were_allowed() {
    let Some(engine) = hand_sim::rune::built() else { return };
    let log: Arc<Mutex<Vec<String>>> = Arc::default();
    let (port, root) = https(log.clone());
    let mut all = start(Disk::new(), Vec::new()).unwrap();
    all.1.allow_net(&[&root]).unwrap();
    let mut s = Sim::new(all);
    s.use_rune(&engine).unwrap();
    s.started();
    let program = r#"
fn tell(r) {
    match r {
        Ok(a) => println!("{} {}", a.status, a.text.len()),
        Err(e) => println!("{}", e),
    }
}
pub async fn main() {
    let web = "https://web.localhost:PORT";
    println!("{}", http::json(`${web}/tree`).await?.name);
    let a = http::post(`${web}/note`, "Bread & \u{e4}pples").await?;
    println!("{} {}", a.status, a.text);
    tell(http::get(`${web}/away`).await);
    tell(http::get(`${web}/odd`).await);
    tell(http::get(`${web}/most`).await);
    tell(http::get(`${web}/long`).await);
    tell(http::get("https://wrong.localhost:PORT/tree").await);
    tell(http::get("http://web.localhost:PORT/tree").await);
}
"#
    .replace("PORT", &port.to_string());
    let (printed, asked) = run(&mut s, &program);
    assert_eq!(
        printed,
        [
            "Ash",
            "404 no Bread & äpples",
            "The server leads on to other.localhost",
            "Not an address",
            "200 57344",
            "The answer is longer than 56 KB",
            "Not the right certificate",
            "The address has to begin with https://",
        ]
    );
    // Once for each host, whatever is asked there.
    assert_eq!(asked, ["web.localhost", "wrong.localhost"]);
    let seen = log.lock().unwrap().clone();
    assert_eq!(
        seen,
        ["GET /tree ", "POST /note Bread & äpples", "GET /away ", "GET /odd ", "GET /most ", "GET /long "]
    );

    // One that was closed leaves the way free for the next.
    let slow = format!("pub async fn main() {{ http::get(\"https://web.localhost:{port}/slow\").await; }}\n");
    let id = s.stage.sys.create_program("Slow", &slow).unwrap();
    s.stage.open(Id::Code, id);
    s.stage.keys(&[Key::Command('R')]);
    for _ in 0..600 {
        s.wait(50);
        s.stage.sys.stage(&mut |session, _, services, _| {
            if session.question().is_some() {
                session.agree(services, true);
            }
        });
        if log.lock().unwrap().last().is_some_and(|l| l.contains("/slow")) {
            break;
        }
    }
    let began = std::time::Instant::now();
    let (printed, _) = run(&mut s, &program);
    assert_eq!(printed.len(), 8);
    assert!(began.elapsed() < Duration::from_secs(4), "{:?}", began.elapsed());
}

/// A server for maps that takes the question and says nothing holds up nobody
/// else for long.
#[test]
fn a_slow_list_of_maps_lets_programs_go_first() {
    let Some(engine) = hand_sim::rune::built() else { return };
    let (port, root) = https(Arc::default());
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("127.0.0.1:{}/", silent.local_addr().unwrap().port());
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    std::thread::spawn(move || {
        let mut all = Vec::new();
        for s in silent.incoming().flatten() {
            count.fetch_add(1, SeqCst);
            all.push(s);
        }
    });
    let mut all = start(Disk::new(), Vec::new()).unwrap();
    all.1.allow_net(&[&root]).unwrap();
    let mut s = Sim::new(all);
    s.use_rune(&engine).unwrap();
    s.started();
    set_server(&mut s, &address);
    until(&mut s, "the question", |_| asked.load(SeqCst) > 0);
    let program = format!(
        "pub async fn main() {{ println!(\"{{}}\", http::json(\"https://web.localhost:{port}/tree\").await?.name); }}\n"
    );
    let began = std::time::Instant::now();
    assert_eq!(run(&mut s, &program).0, ["Ash"]);
    assert!(began.elapsed() < Duration::from_secs(15), "{:?}", began.elapsed());
    // Afterwards the list is asked for again.
    until(&mut s, "the question again", |_| asked.load(SeqCst) > 1);
}

/// What `--root` reads: both kinds of files, and several in one.
#[test]
fn certificates_are_read_from_both_kinds_of_files() {
    use hand_sim::net::certificates;
    let made = |name: &str| {
        let key = rcgen::KeyPair::generate().unwrap();
        rcgen::CertificateParams::new([name.to_owned()]).unwrap().self_signed(&key).unwrap()
    };
    let (a, b) = (made("a.localhost"), made("web.localhost"));
    assert_eq!(certificates(a.der()).unwrap(), [a.der().to_vec()]);
    let both = format!("Two of them\n{}\n{}", a.pem(), b.pem());
    assert_eq!(certificates(both.as_bytes()).unwrap(), [a.der().to_vec(), b.der().to_vec()]);
    for bad in [
        "",
        "hello",
        "-----BEGIN CERTIFICATE-----\nMII",
        "-----BEGIN CERTIFICATE-----\nM*I=\n-----END CERTIFICATE-----",
    ] {
        assert!(certificates(bad.as_bytes()).is_err(), "{bad:?}");
    }
}
