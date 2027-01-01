//! The tunnel from the screens to the single frame: a file from the card, a
//! terminal on a computer that only the tunnel leads to, and what leaves the
//! device meanwhile. The terminal needs `sshd`, as in `ssh.rs`:
//!
//! ```text
//! HAND_SSH_TEST_DIR=/tmp/ssh cargo test -p hand-sim --test vpn
//! ```

mod servers;

use embassy_net::dns::DnsQueryType;
use embassy_net::udp::{PacketMetadata, UdpSocket};
use hand_apps::Id;
use hand_apps::services::*;
use hand_fs::BlockDevice;
use hand_fs::host::block_on;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::wifi::{self, INSIDE, Left, NETWORKS, Server, Wifi, conf_file};
use hand_system::tunnel::ask_time;
use hand_ui::{Key, Str};
use hand_wg::conf::{read_key, write_key};
use hand_wg::public_key;
use servers::{Folder, free_port, openssh, output, play, rows, until};

const PRIVATE: [u8; 32] = [0x51; 32];
const THEIRS: [u8; 32] = [0x62; 32];
const SHARED: [u8; 32] = [0x73; 32];

fn text(key: &[u8; 32]) -> String {
    String::from_utf8(write_key(key).to_vec()).unwrap()
}

/// The server that knows [`PRIVATE`].
fn server() -> Server {
    wifi::server(THEIRS, public_key(&PRIVATE), SHARED)
}

fn boot(disk: &Disk, server: &Server, port: u16) -> Sim<Real> {
    let mut all = start(disk.clone(), Vec::new()).unwrap();
    let wifi = Wifi::new(server.clone(), port).unwrap();
    wifi.open(&mut all.0, disk.networks.clone()).unwrap();
    all.1.wifi = Some(wifi);
    let mut s = Sim::new(all);
    s.started();
    s
}

fn wifi(s: &mut Sim<Real>) -> &mut Wifi {
    s.helpers.wifi.as_mut().unwrap()
}

/// Joins a network by its row.
fn join(s: &mut Sim<Real>, name: &str) {
    play(s, "open wifi; wait 300");
    until(s, "list", |s| s.stage.sys.networks() == NETWORKS.len());
    let i = (0..2).find(|i| s.stage.sys.network(*i).unwrap().name == *name).unwrap();
    s.stage.tap(80, 22 + 2 * 33 + 1 + 33 * i as i32 + 15);
    until(s, name, |s| (0..2).any(|i| s.stage.sys.network(i).is_some_and(|n| n.name == *name && n.connected)));
}

/// Lays a file on the card, opens it in Files and takes it; the file goes.
fn take_file(s: &mut Sim<Real>, nets: &str) {
    let more = format!("PresharedKey = {}\n", text(&SHARED));
    take(s, &conf_file(&text(&PRIVATE), &text(&public_key(&THEIRS)), nets, &more));
}

fn take(s: &mut Sim<Real>, file: &str) {
    assert!(s.helpers.lay("/home.conf", file.as_bytes()));
    play(s, "open files; wait 500");
    let i = (0..s.stage.sys.files()).find(|i| s.stage.sys.file(*i).unwrap().name == "home.conf").unwrap();
    s.stage.keys(&vec![Key::Down; i]);
    s.stage.keys(&[Key::Enter]);
    assert_eq!(s.stage.shell.screen(), Id::VpnOpened);
    until(s, "file", |s| matches!(s.stage.sys.vpn_file(), VpnFile::Ready(v) if v.host == "vpn.example.org"));
    s.stage.keys(&[Key::Enter]);
    assert!(s.stage.sys.vpn().unwrap().on);
    s.stage.keys(&[Key::Enter]);
    assert_eq!(s.stage.shell.screen(), Id::Vpn);
    s.wait(300);
    assert_eq!(s.helpers.contents("/home.conf"), None, "the keys do not stay on the card");
}

fn way(s: &Sim<Real>) -> VpnWay {
    s.stage.sys.vpn().unwrap().way
}

/// It gives the server twelve seconds, and tries again every five.
#[track_caller]
fn slowly(s: &mut Sim<Real>, to: VpnWay) {
    let start = std::time::Instant::now();
    while way(s) != to {
        assert!(start.elapsed().as_secs() < 40, "{:?} and not {to:?}", way(s));
        s.wait(50);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

struct Dice;

impl hand_vault::Random for Dice {
    fn fill(&mut self, out: &mut [u8]) -> Result<(), hand_vault::NoRandom> {
        out.fill(3);
        Ok(())
    }
}

/// What the task for the time does.
fn wants_time(s: &mut Sim<Real>) {
    let ways = wifi(s).ways;
    wifi(s).beside(700, ask_time(ways, "time.example.org", &mut Dice));
}

/// Somebody who does not ask which way to go, and takes the Wi-Fi's stack: for
/// a name, and for an address.
fn forgets_the_tunnel(s: &mut Sim<Real>) {
    let near = wifi(s).ways.near;
    wifi(s).beside(300, near.dns_query("forgotten.example.org", DnsQueryType::A));
    let send = async {
        let (mut rx, mut tx, mut a, mut b) = ([0; 9], [0; 99], [PacketMetadata::EMPTY], [PacketMetadata::EMPTY]);
        let mut socket = UdpSocket::new(near, &mut a, &mut rx, &mut b, &mut tx);
        socket.bind(0).unwrap();
        socket.send_to(b"forgotten", (std::net::Ipv4Addr::new(198, 51, 100, 200), 9)).await.unwrap();
        std::future::pending::<()>().await;
    };
    wifi(s).beside(300, send);
}

/// Asks for a name in the shell of the device, which is the last of the hosts,
/// and waits for a row that holds `answer`.
#[track_caller]
fn asks_in_the_shell(s: &mut Sim<Real>, answer: &str) {
    s.stage.open(Id::Hosts, 0);
    let last = (0..).take_while(|i| s.stage.sys.host(*i).is_some()).count() - 1;
    s.stage.keys(&vec![Key::Down; last]);
    s.stage.keys(&[Key::Enter]);
    s.wait(300);
    play(s, "type dns shell.example.org; key enter");
    until(s, answer, |s| rows(s).iter().any(|r| r.contains(answer)));
}

/// Nothing but the tunnel, and what leads to its server.
#[track_caller]
fn only_the_tunnel(left: &Left) {
    assert!(left.others.is_empty(), "{left:?}");
    assert!(left.names.iter().all(|n| n == "vpn.example.org"), "{left:?}");
}

/// Without this one the others would prove nothing: the counters count.
#[test]
fn without_a_tunnel_everything_goes_by_the_wifi() {
    let mut s = boot(&Disk::new(), &server(), 1);
    join(&mut s, "Harbour");
    wants_time(&mut s);
    let left = wifi(&mut s).take_seen();
    forgets_the_tunnel(&mut s);
    assert_eq!(wifi(&mut s).take_seen().others.len(), 1);
    assert_eq!((left.names, left.others.values().sum::<usize>()), (vec!["time.example.org".to_string()], 1));
    assert_eq!((left.tunnel, left.inside.len()), (0, 0));
    asks_in_the_shell(&mut s, "203.0.113.80  (");
    assert_eq!(wifi(&mut s).take_seen().names, ["shell.example.org"]);
}

#[test]
fn nothing_leaves_while_it_is_down() {
    let mut s = boot(&Disk::new(), &server(), 1);
    wifi(&mut s).answers(false);
    take_file(&mut s, "0.0.0.0/0, ::/0");
    join(&mut s, "Harbour");
    slowly(&mut s, VpnWay::Silent);
    assert!(s.stage.sys.radio(Radio::Wifi).detail.ends_with("no VPN"), "{}", s.stage.sys.radio(Radio::Wifi).detail);
    // The time, somebody at the terminal, and somebody who does it wrong.
    wants_time(&mut s);
    let held = wifi(&mut s).ways.line.told().held;
    forgets_the_tunnel(&mut s);
    assert!(wifi(&mut s).ways.line.told().held > held + 1);
    add(&mut s, "198.51.100.200", 22, "me", None);
    play(&mut s, "open hosts; key enter; wait 500");
    let Link::Closed(why) = s.stage.sys.link() else { panic!("{:?}", s.stage.sys.link()) };
    assert!(why.contains("VPN is down"), "{why}");
    asks_in_the_shell(&mut s, "VPN is down");
    let left = wifi(&mut s).take_seen();
    only_the_tunnel(&left);
    assert!(left.tunnel > 2 && left.dhcp > 0 && left.arp > 0 && !left.names.is_empty(), "{left:?}");

    // The server is back: everything goes, and all of it inside.
    wifi(&mut s).answers(true);
    slowly(&mut s, VpnWay::Up);
    wants_time(&mut s);
    let left = wifi(&mut s).take_seen();
    only_the_tunnel(&left);
    // The first question may have waited for the tunnel too.
    assert!(left.inside.contains(&"time.example.org".to_string()), "{left:?}");

    // Only its switch opens the way beside it.
    s.stage.sys.set_vpn(false, true);
    s.wait(200);
    wants_time(&mut s);
    assert!(wifi(&mut s).take_seen().names.contains(&"time.example.org".to_string()));
}

/// The keys are not only out of the list: nothing on the card has them any more.
#[test]
fn a_deleted_file_leaves_no_key() {
    let key = text(&PRIVATE);
    let on_card = |s: &mut Sim<Real>| {
        let mut card = s.helpers.eject(&mut s.stage.sys).unwrap();
        let mut found = false;
        let mut piece = vec![[0; 512]; 2048];
        for at in (0..card.sector_count()).step_by(2048) {
            let n = (card.sector_count() - at).min(2048) as usize;
            block_on(card.read(at, &mut piece[..n])).unwrap();
            found |= piece[..n].as_flattened().windows(44).any(|w| w == key.as_bytes());
        }
        found
    };
    // Not in the first cluster, which the next file on the card may fill.
    let file = conf_file(&key, &text(&public_key(&THEIRS)), "0.0.0.0/0", "");
    let file = format!("{}{file}", "# long\n".repeat(800));
    let mut s = boot(&Disk::new(), &server(), 1);
    take(&mut s, &file);
    assert!(!on_card(&mut s));

    // It is found if it is there.
    let mut s = boot(&Disk::new(), &server(), 1);
    assert!(s.helpers.lay("/home.conf", file.as_bytes()));
    assert!(on_card(&mut s));
}

/// Files that are none are refused with the reason, and change nothing.
#[test]
fn a_file_that_is_no_tunnel() {
    let mut s = boot(&Disk::new(), &server(), 1);
    let good = conf_file(&text(&PRIVATE), &text(&public_key(&THEIRS)), "0.0.0.0/0", "");
    let files = [
        ("a.conf", String::new(), "The PrivateKey is missing."),
        ("b.conf", good.replace("PublicKey", "# PublicKey"), "The PublicKey of the server is missing."),
        (
            "c.conf",
            good.replace("Endpoint = vpn.example.org", "Endpoint = [2001:db8::1]"),
            "Line 8 has an IPv6 server.",
        ),
        ("d.conf", format!("{good}[Peer]\n"), "Line 10 begins a second server."),
        ("e.conf", format!("{good}{}", "# long\n".repeat(2000)), "The file is too large."),
        ("f.conf", good.replace("AllowedIPs = 0.0.0.0/0", "AllowedIPs = home"), "Line 9 is not understood."),
    ];
    for (name, bytes, _) in &files {
        assert!(s.helpers.lay(&format!("/{name}"), bytes.as_bytes()));
    }
    play(&mut s, "open files; wait 500");
    for (name, _, why) in &files {
        let i = (0..s.stage.sys.files()).find(|i| s.stage.sys.file(*i).unwrap().name == *name).unwrap();
        assert!(s.stage.sys.open_vpn_file(i));
        s.wait(300);
        let VpnFile::Refused(said) = s.stage.sys.vpn_file() else { panic!("{name}: {:?}", s.stage.sys.vpn_file()) };
        assert!(said.starts_with(why), "{name}: {said}");
        s.stage.sys.close_vpn_file(false);
    }
    assert_eq!(s.stage.sys.vpn(), None);
    assert!(!wifi(&mut s).ways.line.is_shut());
}

/// The server knows a later time than this device: from another one with the
/// same keys, or from before this one was erased. It answers nothing, until the
/// clock is right.
#[test]
fn a_clock_that_is_set_right_brings_it_back() {
    const NOW: i64 = 1_930_000_000;
    let server = server();
    let mut s = boot(&Disk::new(), &server, 1);
    s.set_clock(NOW);
    take_file(&mut s, "0.0.0.0/0");
    join(&mut s, "Harbour");
    until(&mut s, "tunnel", |s| way(s) == VpnWay::Up);
    drop(s);

    let mut s = boot(&Disk::new(), &server, 1);
    s.set_clock(NOW - 86_400);
    take_file(&mut s, "0.0.0.0/0");
    join(&mut s, "Harbour");
    slowly(&mut s, VpnWay::Silent);
    s.set_clock(NOW + 3600);
    slowly(&mut s, VpnWay::Up);
}

/// Of a tunnel for one network, nothing for that network goes beside it.
#[test]
fn some_networks_only() {
    let mut s = boot(&Disk::new(), &server(), 1);
    wifi(&mut s).answers(false);
    take_file(&mut s, "10.9.0.0/24");
    assert!(!s.stage.sys.vpn().unwrap().all);
    join(&mut s, "Harbour");
    slowly(&mut s, VpnWay::Silent);
    let ways = wifi(&mut s).ways;
    assert!(ways.open.is_up(), "the rest is free");
    for (host, beside) in [("10.9.0.1", false), ("198.51.100.200", true)] {
        wifi(&mut s).take_seen();
        wifi(&mut s).beside(500, ask_time(ways, host, &mut Dice));
        let left = wifi(&mut s).take_seen();
        assert_eq!(!left.others.is_empty(), beside, "{host}: {left:?}");
    }
    // The switch closes the rest too.
    s.stage.sys.set_vpn(true, true);
    s.wait(300);
    wifi(&mut s).take_seen();
    wants_time(&mut s);
    wifi(&mut s).beside(500, ask_time(ways, "198.51.100.200", &mut Dice));
    forgets_the_tunnel(&mut s);
    only_the_tunnel(&wifi(&mut s).take_seen());
}

/// Its keys are the vault's: before the first unlocking nobody has them, and
/// nothing goes out, though the network is there.
#[test]
fn locked_it_keeps_everything_in() {
    let (disk, server) = (Disk::new(), server());
    let mut s = boot(&disk, &server, 1);
    take_file(&mut s, "0.0.0.0/0");
    servers::set_pin(&mut s);
    s.wait(3000);
    drop(s);
    let mut s = boot(&disk, &server, 1);
    s.wait(500);
    assert_eq!(way(&s), VpnWay::Locked);
    assert!(wifi(&mut s).ways.line.is_shut());
    forgets_the_tunnel(&mut s);
    assert_eq!(wifi(&mut s).take_seen().others.len(), 0);

    play(&mut s, "press space; type 2468; key enter; wait 300");
    join(&mut s, "Harbour");
    until(&mut s, "tunnel", |s| way(s) == VpnWay::Up);
    only_the_tunnel(&wifi(&mut s).take_seen());
    // Locked again, it goes on.
    play(&mut s, "press side; wait 300");
    wants_time(&mut s);
    assert!(!wifi(&mut s).take_seen().inside.is_empty());
}

/// From Settings, without any other app: what OpenWrt calls Interface, and Peer.
fn enter(s: &mut Sim<Real>, private: &str) {
    play(s, "open settings; tap 100 73");
    assert_eq!(s.stage.shell.screen(), Id::Vpn);
    s.stage.tap(40, 303);
    assert_eq!(s.stage.shell.screen(), Id::VpnEdit);
    for field in [private, "10.9.0.2/24", "10.9.0.1", ""] {
        s.stage.type_text(field);
        s.stage.keys(&[Key::Down]);
    }
    s.stage.tap(180, 36);
    let peer = text(&public_key(&THEIRS));
    for (y, field) in [(69, &*peer), (100, &text(&SHARED)), (131, ""), (162, "vpn.example.org"), (193, "")] {
        s.stage.tap(150, y);
        s.stage.type_text(field);
    }
    s.stage.tap(30, 303);
    assert_eq!(s.stage.shell.screen(), Id::Vpn);
}

/// The server's owner has made the keys of both sides.
#[test]
fn entered_by_hand_with_a_key_from_there() {
    let mut s = boot(&Disk::new(), &server(), 1);
    enter(&mut s, &text(&PRIVATE));
    let v = s.stage.sys.vpn().expect("a tunnel");
    assert_eq!((v.on, v.key.as_str()), (true, text(&public_key(&PRIVATE)).as_str()), "the server knows it already");
    join(&mut s, "Station");
    until(&mut s, "tunnel", |s| way(s) == VpnWay::Up);
    // Changed, without the keys being typed again.
    play(&mut s, "open vpn; tap 40 303; tap 30 303");
    assert_eq!(s.stage.sys.vpn().unwrap().key, v.key);
    until(&mut s, "tunnel again", |s| way(s) == VpnWay::Up);
}

/// From Settings to a file on the card, as OpenWrt writes it under "Generate
/// configuration", and back to Settings.
#[test]
fn a_file_is_found_in_settings() {
    let mut s = boot(&Disk::new(), &server(), 1);
    play(&mut s, "open settings; tap 100 73; tap 200 303; wait 300");
    assert_eq!(s.stage.shell.screen(), Id::VpnFiles);
    assert_eq!((s.stage.sys.vpn_search(), s.stage.sys.vpn_found(0)), (VpnSearch::Done, None));
    let file = format!(
        "[Interface]\nPrivateKey = {}\nAddress = 10.9.0.2/32\n# ListenPort not defined\nDNS = 10.9.0.1\n\n\
         [Peer]\nPublicKey = {}\nPresharedKey = {}\nAllowedIPs = 0.0.0.0/0, ::/0\n\
         Endpoint = vpn.example.org:51820\nPersistentKeepAlive = 25",
        text(&PRIVATE),
        text(&public_key(&THEIRS)),
        text(&SHARED)
    );
    for (path, bytes) in [
        ("/Keys/Router.CONF", &*file),
        ("/Keys/Deep/hidden.conf", &file),
        ("/Keys/notes.txt", "no"),
        ("/.trash.conf", "no"),
        ("/other.conf", "no"),
    ] {
        assert!(s.helpers.lay(path, bytes.as_bytes()), "{path}");
    }
    play(&mut s, "key back; tap 200 303; wait 500");
    let all: Vec<_> = (0..).map_while(|i| s.stage.sys.vpn_found(i)).collect();
    let names: Vec<_> = all.iter().map(|f| (f.folder.as_str(), f.name.as_str())).collect();
    assert_eq!(names.len(), 2, "{names:?}");
    let i = names.iter().position(|n| *n == ("Keys", "Router.CONF")).expect("the file");
    s.stage.keys(&vec![Key::Down; i]);
    s.stage.keys(&[Key::Enter]);
    assert_eq!(s.stage.shell.screen(), Id::VpnOpened);
    until(&mut s, "file", |s| matches!(s.stage.sys.vpn_file(), VpnFile::Ready(v) if v.every && v.shared));
    // Not this one: the list again.
    s.stage.tap(210, 303);
    assert_eq!(s.stage.shell.screen(), Id::VpnFiles);
    s.wait(500);
    s.stage.keys(&vec![Key::Down; i]);
    s.stage.keys(&[Key::Enter]);
    until(&mut s, "file again", |s| matches!(s.stage.sys.vpn_file(), VpnFile::Ready(_)));
    s.stage.keys(&[Key::Enter, Key::Enter]);
    s.wait(300);
    assert_eq!(s.stage.shell.screen(), Id::Vpn);
    assert_eq!(s.helpers.contents("/Keys/Router.CONF"), None, "the keys do not stay on the card");
    play(&mut s, "key back");
    assert_eq!(s.stage.shell.screen(), Id::Settings);
    join(&mut s, "Station");
    until(&mut s, "tunnel", |s| way(s) == VpnWay::Up);
}

/// More than the list can show, and a card that is taken out and put in.
#[test]
fn the_list_of_files_follows_the_card() {
    let mut s = boot(&Disk::new(), &server(), 1);
    for i in 0..9 {
        assert!(s.helpers.lay(&format!("/{i}.conf"), b"no"));
    }
    play(&mut s, "open vpnfiles; wait 500");
    assert_eq!(s.stage.sys.vpn_search(), VpnSearch::Full);
    assert!(s.stage.sys.vpn_found(5).is_some() && s.stage.sys.vpn_found(6).is_none());
    let card = s.helpers.eject(&mut s.stage.sys).unwrap();
    s.wait(100);
    assert_eq!((s.stage.sys.vpn_search(), s.stage.sys.vpn_found(0)), (VpnSearch::NoCard, None));
    assert!(!s.stage.sys.open_vpn_found(0));
    drop(card);
}

/// By hand: the key is made here, and shown for the server.
#[test]
fn entered_by_hand() {
    let mut s = boot(&Disk::new(), &server(), 1);
    enter(&mut s, "");
    let v = s.stage.sys.vpn().expect("a tunnel");
    assert_eq!((s.stage.shell.screen(), v.on, v.every, v.shared), (Id::Vpn, false, true, true));
    let ours = *read_key(&v.key).unwrap();
    // The server's owner enters it.
    *s.helpers.wifi.as_mut().unwrap() = Wifi::new(wifi::server(THEIRS, ours, SHARED), 1).unwrap();
    play(&mut s, "wait 100; tap 214 38");
    join(&mut s, "Station");
    until(&mut s, "tunnel", |s| way(s) == VpnWay::Up);
    // The shared key is not shown, and stays if nothing is typed there.
    play(&mut s, "open vpn; tap 40 303");
    let f = s.stage.sys.vpn_form();
    assert_eq!((f.peer.as_str(), f.shared.as_str(), f.nets.as_str()), (text(&public_key(&THEIRS)).as_str(), "", ""));
    s.stage.tap(30, 303);
    assert!(s.stage.sys.vpn().unwrap().shared);
    until(&mut s, "tunnel again", |s| way(s) == VpnWay::Up);
    s.stage.sys.forget_vpn();
    s.wait(200);
    assert_eq!(s.stage.sys.vpn(), None);
    assert!(!wifi(&mut s).ways.line.is_shut());
}

fn add(s: &mut Sim<Real>, address: &str, port: u16, user: &str, key: Option<u32>) {
    let (name, command) = ("attic".into(), "exec /bin/sh".into());
    let h = HostForm { name, address: address.into(), port, user: user.into(), key, command, ..HostForm::default() };
    assert!(s.stage.sys.set_host(0, &h));
}

#[test]
fn the_terminal_reaches_what_only_the_tunnel_leads_to() {
    let Some(dir) = Folder::new("vpn") else { return };
    let (port, user) = (free_port(), output("id", &["-un"]).trim().to_string());
    dir.host_key("host");
    let (disk, server) = (Disk::new(), server());
    let mut s = boot(&disk, &server, port);
    let id = s.stage.sys.make_key("handos").unwrap();
    let mut line: Str<256> = Str::new();
    s.stage.sys.reveal(id, Piece::PublicKey, &mut line);
    std::fs::write(dir.0.join("authorized"), format!("{line}\n")).unwrap();
    let _sshd = openssh(&dir.0, port, "host", &user);
    let inside = std::net::Ipv4Addr::from(INSIDE).to_string();
    add(&mut s, &inside, 22, &user, Some(id));

    take_file(&mut s, "0.0.0.0/0");
    join(&mut s, "Harbour");
    until(&mut s, "tunnel", |s| way(s) == VpnWay::Up);
    play(&mut s, "open hosts; key enter");
    until(&mut s, "question about the host key", |s| s.stage.shell.sheet() == Some(Id::HostAsks));
    play(&mut s, "key right; key enter");
    until(&mut s, "shell", |s| s.stage.sys.link() == Link::Open);
    play(&mut s, "type echo $((6*7)); key enter");
    until(&mut s, "answer", |s| rows(s).iter().any(|r| r == "42"));

    // Another network: the same shell goes on, since inside nothing changed.
    play(&mut s, "type K=17; key enter; wait 200");
    join(&mut s, "Station");
    play(&mut s, "open terminal; type echo $((K*3)); key enter");
    until(&mut s, "answer in the other network", |s| rows(s).iter().any(|r| r == "51"));
    // More than one packet, both ways.
    play(&mut s, "type seq 20000 | tail -c 60000 | cksum; key enter");
    until(&mut s, "sum", |s| rows(s).iter().any(|r| r.ends_with(" 60000")));
    play(&mut s, "type clear && seq 9000 && echo end; key enter");
    until(&mut s, "all lines", |s| {
        let r = rows(s);
        r.iter().any(|r| r == "end") && r.iter().any(|r| r == "9000")
    });
    only_the_tunnel(&wifi(&mut s).take_seen());
    s.wait(2000);
    drop(s);

    // After a restart, with a clock that stands far in the past, as after an
    // empty battery. The server takes no handshake that seems older.
    let mut s = boot(&disk, &server, port);
    s.set_clock(1_000_000_000);
    // An open network is not joined by itself.
    join(&mut s, "Harbour");
    until(&mut s, "tunnel after the restart", |s| way(s) == VpnWay::Up);
    play(&mut s, "open hosts; key enter");
    until(&mut s, "shell after the restart", |s| s.stage.sys.link() == Link::Open);
    play(&mut s, "type echo $((5*5)); key enter");
    until(&mut s, "answer", |s| rows(s).iter().any(|r| r == "25"));
    only_the_tunnel(&wifi(&mut s).take_seen());
}

/// Nobody wants the network for longer than any key lives. The next one who
/// does waits for a handshake, and gets through.
#[test]
#[ignore = "takes four minutes"]
fn after_a_long_sleep() {
    let mut s = boot(&Disk::new(), &server(), 1);
    take_file(&mut s, "0.0.0.0/0");
    join(&mut s, "Harbour");
    until(&mut s, "tunnel", |s| way(s) == VpnWay::Up);
    s.wait(200);
    wifi(&mut s).take_seen();
    // The processor sleeps; only the clock goes on.
    std::thread::sleep(std::time::Duration::from_secs(230));
    s.wait(500);
    let left = wifi(&mut s).take_seen();
    assert!(left.tunnel == 0 && left.names.is_empty(), "nobody wanted anything: {left:?}");
    assert_eq!(way(&s), VpnWay::Up);
    wants_time(&mut s);
    let left = wifi(&mut s).take_seen();
    only_the_tunnel(&left);
    assert!(!left.inside.is_empty(), "{left:?}");
}
