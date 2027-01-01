//! Files of a host, with keys and fingers, against OpenSSH's own server. They
//! run as those of `ssh.rs` do, if `HAND_SSH_TEST_DIR` names a folder.

mod servers;

use hand_apps::Id;
use hand_apps::services::*;
use hand_sim::card::Card;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_ui::{Key, Str};
use servers::{Folder, Server, cuttable, free_port, openssh_with, output, play, python, until};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const PARTS: &str = "/.handos/host";

fn noise(len: u32, seed: u32) -> Vec<u8> {
    (0..len).map(|i| ((i ^ seed).wrapping_mul(0x9e37_79b1) >> 21) as u8).collect()
}

/// A device, and a host whose files begin in `home`.
struct Both {
    s: Sim<Real>,
    dir: Folder,
    home: PathBuf,
    port: u16,
    _server: Server,
}

impl Both {
    fn new(name: &str) -> Option<Self> {
        let dir = Folder::new(name)?;
        dir.host_key("host");
        let home = dir.0.join("home");
        std::fs::create_dir(&home).unwrap();
        let (port, user) = (free_port(), output("id", &["-un"]).trim().to_string());
        let mut s = boot(&Disk::new());
        let id = s.stage.sys.make_key("handos").unwrap();
        let mut line: Str<256> = Str::new();
        s.stage.sys.reveal(id, Piece::PublicKey, &mut line);
        std::fs::write(dir.0.join("authorized"), format!("{line}\n")).unwrap();
        let more = format!("Subsystem sftp internal-sftp -d {}\n", home.display());
        let server = openssh_with(&dir.0, port, "host", &user, &more);
        add(&mut s, port, &user, Some(id));
        Some(Self { s, dir, home, port, _server: server })
    }

    /// From the list of hosts to its files. The key of the host is new.
    fn open(&mut self) {
        play(&mut self.s, "open hosts; wait 200; key menu; type f");
        until(&mut self.s, "question about the host key", |s| s.stage.shell.sheet() == Some(Id::HostAsks));
        play(&mut self.s, "key right; key enter");
        self.ready();
        assert_eq!(self.s.stage.shell.screen(), Id::HostFiles);
    }

    /// A folder is there, and nothing is on its way.
    fn ready(&mut self) {
        until(&mut self.s, "folder", |s| {
            s.stage.sys.link() == Link::Open && !s.stage.sys.host_folder().is_empty() && !s.stage.sys.host_is_busy()
        });
    }

    fn rows(&self) -> Vec<String> {
        (0..).map_while(|i| self.s.stage.sys.host_file(i)).map(|f| f.name.as_str().to_owned()).collect()
    }

    /// Goes to this row with the arrows.
    fn choose(&mut self, name: &str) {
        let i = self.rows().iter().position(|n| n == name).unwrap_or_else(|| panic!("{name}: {:?}", self.rows()));
        self.s.stage.keys(&[Key::Up; 40]);
        self.s.stage.keys(&vec![Key::Down; i]);
    }

    /// A key with Sym, then what a script says.
    fn cmd(&mut self, c: char, then: &str) {
        self.s.stage.keys(&[Key::Command(c)]);
        play(&mut self.s, &format!("wait 200; {then}"));
    }

    #[track_caller]
    fn said(&mut self, what: &str) {
        for _ in 0..1000 {
            if self.s.stage.says(what) {
                return;
            }
            self.s.wait(50);
        }
        panic!("nobody said {what}: {:?} {:?}", self.s.stage.sys.link(), self.s.stage.sys.ferry());
    }

    fn on_card(&mut self, path: &str) -> Option<Vec<u8>> {
        self.s.helpers.contents(path)
    }
}

fn boot(disk: &Disk) -> Sim<Real> {
    let mut all = start(disk.clone(), Vec::new()).unwrap();
    all.1.allow_ssh().unwrap();
    let mut s = Sim::new(all);
    s.started();
    s
}

fn add(s: &mut Sim<Real>, port: u16, user: &str, key: Option<u32>) {
    let (name, address) = ("attic".into(), "127.0.0.1".into());
    let h = HostForm { name, address, port, user: user.into(), key, ..HostForm::default() };
    assert!(s.stage.sys.set_host(0, &h));
}

/// The card as it is now, as if the battery was taken out.
fn torn(s: &mut Sim<Real>) -> Card {
    let Card::Memory(d) = s.helpers.card().unwrap().device() else { panic!("another card") };
    Card::Memory(d.clone())
}

#[test]
fn folders_are_browsed_and_changed() {
    let Some(mut b) = Both::new("browse") else { return };
    for d in ["logs", "maps", "Empty"] {
        std::fs::create_dir(b.home.join(d)).unwrap();
    }
    for f in ["page 10.txt", "page 9.txt", "logs/a.log", ".hidden"] {
        std::fs::write(b.home.join(f), "12345").unwrap();
    }
    std::os::unix::fs::symlink("maps", b.home.join("link")).unwrap();
    b.open();
    assert_eq!(b.rows(), ["Empty", "logs", "maps", ".hidden", "link", "page 9.txt", "page 10.txt"]);
    assert!(b.s.stage.sys.host_folder().ends_with("/home"), "{}", b.s.stage.sys.host_folder());
    // Into a folder and back, to the row where one was.
    b.choose("logs");
    play(&mut b.s, "key enter");
    b.ready();
    assert_eq!(b.rows(), ["a.log"]);
    play(&mut b.s, "key back");
    b.ready();
    assert_eq!(b.rows().len(), 7);
    // A new folder is the chosen one, and gets another name.
    b.cmd('N', "type new one; key enter");
    b.ready();
    until(&mut b.s, "the new folder", |s| s.stage.sys.host_files() == 8);
    assert!(b.home.join("new one").is_dir());
    b.cmd('E', "type r; key enter");
    until(&mut b.s, "its other name", |_| b.home.join("new oner").is_dir());
    b.ready();
    // A name that is there already is refused in the sheet.
    b.cmd('N', "type maps; key enter");
    assert_eq!(b.s.stage.shell.sheet(), Some(Id::Rename));
    play(&mut b.s, "key down; key enter; wait 4000");
    assert_eq!(b.s.stage.shell.sheet(), None);
    // A link to a folder opens it.
    b.choose("link");
    play(&mut b.s, "key enter");
    until(&mut b.s, "the folder behind it", |s| s.stage.sys.host_folder().ends_with("/link"));
    b.ready();
    play(&mut b.s, "key back");
    b.ready();
    // Nothing goes without a question, and Cancel is an answer.
    b.choose("page 9.txt");
    b.cmd('T', "key left; key enter; wait 500");
    assert!(b.home.join("page 9.txt").exists());
    b.cmd('T', "key right; key enter");
    until(&mut b.s, "end of the file", |_| !b.home.join("page 9.txt").exists());
    b.ready();
    // A folder with something in it stays.
    b.choose("logs");
    b.cmd('T', "key right; key enter");
    b.said("only if it is");
    assert!(b.home.join("logs/a.log").exists());
    b.choose("Empty");
    b.cmd('T', "key right; key enter");
    until(&mut b.s, "end of the folder", |_| !b.home.join("Empty").exists());
    b.ready();
    // All the way up.
    for _ in 0..20 {
        if b.s.stage.sys.host_folder() == "/" {
            break;
        }
        play(&mut b.s, "key back");
        b.ready();
    }
    assert!(b.rows().iter().any(|r| r == "usr"));
}

#[test]
fn a_file_comes_whole_or_not_at_all() {
    let Some(mut b) = Both::new("get") else { return };
    let data = noise(900_001, 1);
    std::fs::write(b.home.join("north coast.bin"), &data).unwrap();
    std::fs::write(b.home.join("what: is it?."), "odd").unwrap();
    std::fs::write(b.home.join("nothing"), "").unwrap();
    b.open();
    b.choose("north coast.bin");
    play(&mut b.s, "key enter");
    until(&mut b.s, "its beginning", |s| s.stage.sys.ferry().is_some_and(|f| f.done > 100_000));
    assert_eq!(b.s.stage.sys.ferry().unwrap().all, 900_001);
    assert_eq!(b.s.helpers.names("/Downloads"), [""; 0]);
    // The card cannot go meanwhile.
    b.s.stage.sys.request(Request::EjectCard);
    b.s.wait(200);
    assert!(b.s.helpers.card().is_some());
    b.said("In Downloads: north coast.bin");
    assert!(b.on_card("/Downloads/north coast.bin").unwrap() == data);
    assert_eq!(b.s.helpers.names(PARTS), [""; 0]);
    // Once more: it replaces nothing.
    play(&mut b.s, "wait 5000; key enter");
    b.said("(2).bin");
    assert!(b.on_card("/Downloads/north coast (2).bin").unwrap() == data);
    // A name that no card can have.
    b.choose("what: is it?.");
    play(&mut b.s, "wait 5000; key enter");
    b.said("what_ is it__");
    assert_eq!(b.on_card("/Downloads/what_ is it__").unwrap(), b"odd");
    b.choose("nothing");
    play(&mut b.s, "wait 5000; key enter");
    b.said("nothing");
    assert_eq!(b.on_card("/Downloads/nothing").unwrap(), b"");
}

/// A slow line that breaks in the middle, and the owner who wants it again.
#[test]
fn a_broken_transfer_goes_on() {
    let Some(mut b) = Both::new("again") else { return };
    let data = noise(1_200_000, 2);
    std::fs::write(b.home.join("big.bin"), &data).unwrap();
    let user = output("id", &["-un"]).trim().to_string();
    let key = b.s.stage.sys.host_form(0).unwrap().key;
    let (port, cut): (u16, Arc<AtomicBool>) = cuttable(b.port);
    add(&mut b.s, port, &user, key);
    b.open();
    b.choose("big.bin");
    play(&mut b.s, "key enter");
    until(&mut b.s, "a good part", |s| s.stage.sys.ferry().is_some_and(|f| f.done > 600_000));
    cut.store(true, Ordering::Relaxed);
    until(&mut b.s, "the end of the line", |s| matches!(s.stage.sys.link(), Link::Closed(_)));
    assert_eq!(b.s.stage.sys.ferry(), None);
    assert_eq!(b.s.helpers.names("/Downloads"), [""; 0]);
    let there = |b: &mut Both| b.on_card("/.handos/host/part").map_or(0, |p| p.len());
    assert!(there(&mut b) > 500_000);

    // The same host by its own port is another name for it, so it begins anew.
    // By this one it goes on.
    let listen = cuttable_at(port, b.port);
    play(&mut b.s, "wait 4000; key enter");
    b.ready();
    b.choose("big.bin");
    play(&mut b.s, "key enter");
    until(&mut b.s, "its beginning", |s| s.stage.sys.ferry().is_some_and(|f| f.done > 0));
    assert!(b.s.stage.sys.ferry().unwrap().done > 500_000, "{:?}", b.s.stage.sys.ferry());
    // Stopped by hand it stays as well.
    b.cmd('X', "wait 1");
    b.said("Stopped. Choose");
    assert_eq!(b.s.helpers.names("/Downloads"), [""; 0]);
    b.ready();
    play(&mut b.s, "wait 5000; key enter");
    b.said("In Downloads: big.bin");
    assert!(b.on_card("/Downloads/big.bin").unwrap() == data);
    drop(listen);
}

/// The same as [`cuttable`] on a port that was in use.
fn cuttable_at(port: u16, to: u16) -> std::thread::JoinHandle<()> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    std::thread::spawn(move || servers::pass(&listener, to, &Arc::default()))
}

/// The file on the host is another one by now: nothing of the old one may be
/// in the new one.
#[test]
fn another_file_of_that_name_begins_anew() {
    let Some(mut b) = Both::new("other") else { return };
    std::fs::write(b.home.join("big.bin"), noise(900_000, 3)).unwrap();
    b.open();
    b.choose("big.bin");
    play(&mut b.s, "key enter");
    until(&mut b.s, "a good part", |s| s.stage.sys.ferry().is_some_and(|f| f.done > 300_000));
    b.cmd('X', "wait 1");
    b.said("Stopped. Choose");
    // The same length, and even the same time.
    let time = std::fs::metadata(b.home.join("big.bin")).unwrap().modified().unwrap();
    let data = noise(900_000, 4);
    std::fs::write(b.home.join("big.bin"), &data).unwrap();
    std::fs::File::options().write(true).open(b.home.join("big.bin")).unwrap().set_modified(time).unwrap();
    b.ready();
    play(&mut b.s, "wait 5000; key enter");
    b.said("In Downloads: big.bin");
    assert!(b.on_card("/Downloads/big.bin").unwrap() == data);
}

/// The battery is taken out at many moments. What is in Downloads then is
/// whole, and what is not there goes on.
#[test]
fn a_power_cut_leaves_no_half_file() {
    let Some(mut b) = Both::new("cut") else { return };
    let data = noise(3_000_000, 5);
    std::fs::write(b.home.join("big.bin"), &data).unwrap();
    b.open();
    b.choose("big.bin");
    play(&mut b.s, "key enter");
    let (mut cards, mut done) = (Vec::new(), false);
    for i in 0..4000 {
        b.s.wait(1);
        done |= b.s.stage.sys.ferry().is_none() && i > 10;
        cards.push(torn(&mut b.s));
        if done {
            break;
        }
    }
    assert!(done, "it did not come");
    let count = cards.len();
    let (mut whole, mut parts) = (0, 0);
    for (i, card) in cards.into_iter().enumerate() {
        b.s.helpers.insert(&mut b.s.stage.sys, Some(card)).unwrap();
        for name in b.s.helpers.names("/Downloads") {
            assert!(b.on_card(&format!("/Downloads/{name}")).unwrap() == data, "{i} of {count}: {name}");
            whole += 1;
        }
        let part = b.on_card("/.handos/host/part").map_or(0, |p| p.len());
        parts += usize::from(part > 0);
        // Some of them go on.
        if part > 0 && i % 30 == 0 {
            b.s.wait(200);
            b.ready();
            play(&mut b.s, "wait 5000; key enter");
            b.said("In Downloads: big.bin");
            assert!(b.on_card("/Downloads/big.bin").unwrap() == data, "{i} of {count}");
        }
    }
    assert!(whole > 0 && parts > 3, "{whole} {parts}");
}

/// Copy in Files, and put it down on the host.
#[test]
fn a_file_goes_to_the_host() {
    let Some(mut b) = Both::new("put") else { return };
    let data = noise(9_000_003, 6);
    assert!(b.s.helpers.lay("/a tune.bin", &data));
    b.s.stage.sys.files_changed();
    b.open();
    // The menu leads to Files, and back leads here.
    b.cmd('V', "wait 500");
    assert_eq!(b.s.stage.shell.screen(), Id::Files);
    let i = (0..).find(|i| b.s.stage.sys.file(*i).unwrap().name == "a tune.bin").unwrap();
    b.s.stage.keys(&vec![Key::Down; i]);
    b.cmd('C', "key back; wait 300");
    assert_eq!(b.s.stage.shell.screen(), Id::HostFiles);
    b.cmd('V', "wait 1");
    until(&mut b.s, "its beginning", |s| s.stage.sys.ferry().is_some_and(|f| f.done > 100_000));
    assert!(!b.home.join("a tune.bin").exists());
    assert!(b.home.join(".a tune.bin.handos-part").exists());
    b.cmd('X', "wait 1");
    b.said("Stopped. Choose");
    b.ready();
    assert!(!b.home.join("a tune.bin").exists());
    let part = std::fs::metadata(b.home.join(".a tune.bin.handos-part")).unwrap().len();
    b.s.wait(5000);
    b.cmd('V', "wait 1");
    until(&mut b.s, "its beginning", |s| s.stage.sys.ferry().is_some_and(|f| f.done > 0));
    assert!(b.s.stage.sys.ferry().unwrap().done + 70_000 > part, "it began anew");
    b.said("On the host: a tune.bin");
    assert!(std::fs::read(b.home.join("a tune.bin")).unwrap() == data);
    b.ready();
    assert_eq!(b.rows(), ["a tune.bin"]);
    assert!(!b.home.join(".a tune.bin.handos-part").exists());

    // It is there now. Nothing is replaced without a question.
    std::fs::write(b.home.join("a tune.bin"), "mine").unwrap();
    b.s.wait(5000);
    b.cmd('V', "wait 1500");
    play(&mut b.s, "key left; key enter; wait 500");
    assert_eq!(std::fs::read(b.home.join("a tune.bin")).unwrap(), b"mine");
    b.cmd('V', "wait 1500; key right; key enter");
    b.said("On the host: a tune.bin");
    assert!(std::fs::read(b.home.join("a tune.bin")).unwrap() == data);
}

/// With fingers only, and behind the lock.
#[test]
fn fingers_and_the_lock() {
    let Some(mut b) = Both::new("touch") else { return };
    std::fs::create_dir(b.home.join("logs")).unwrap();
    let data = noise(900_000, 7);
    std::fs::write(b.home.join("logs/mesh.bin"), &data).unwrap();
    servers::set_pin(&mut b.s);
    b.open();
    // The first row, then the first in there.
    play(&mut b.s, "tap 100 60");
    until(&mut b.s, "folder", |s| s.stage.sys.host_folder().ends_with("/logs"));
    b.ready();
    play(&mut b.s, "wait 300; tap 100 60");
    until(&mut b.s, "its beginning", |s| s.stage.sys.ferry().is_some());
    b.s.stage.switch(hand_ui::Switch::Side);
    b.s.stage.settle();
    assert_eq!(b.s.stage.shell.screen(), Id::Lock);
    until(&mut b.s, "the whole of it", |s| s.stage.sys.ferry().is_none());
    assert!(b.on_card("/Downloads/mesh.bin").unwrap() == data);
}

#[test]
fn a_host_without_files_says_so() {
    let Some(dir) = Folder::new("nofiles") else { return };
    dir.host_key("host");
    let port = free_port();
    let _server = python(&dir.0, port, "password");
    let mut s = boot(&Disk::new());
    add(&mut s, port, "pi", None);
    play(&mut s, "open hosts; wait 200; key menu; type f");
    until(&mut s, "question about the host key", |s| s.stage.shell.sheet() == Some(Id::HostAsks));
    play(&mut s, "key right; key enter");
    servers::accept_old(&mut s);
    until(&mut s, "question", |s| s.stage.sys.link() == Link::Password { again: false });
    play(&mut s, "wait 200; type correct horse; key enter");
    until(&mut s, "the reason", |s| s.stage.sys.link() == Link::Closed("The host gives out no files".into()));
}

/// More than there is room for is cut, and says so.
#[test]
fn a_folder_of_thousands() {
    let Some(mut b) = Both::new("many") else { return };
    for i in 0..3000 {
        std::fs::write(b.home.join(format!("a file with a long name, number {i}")), "").unwrap();
    }
    b.open();
    assert!(b.s.stage.sys.more_host_files());
    let count = b.s.stage.sys.host_files();
    assert!((1000..3000).contains(&count), "{count}");
    assert!((0..count).all(|i| b.s.stage.sys.host_file(i).is_some()));
    drop(b.dir);
}
