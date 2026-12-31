//! The terminal's screens against real SSH servers, which the tests start
//! themselves on 127.0.0.1: OpenSSH's `sshd` as the current user, and
//! `server.py`. They run if `HAND_SSH_TEST_DIR` names a folder for keys:
//!
//! ```text
//! HAND_SSH_TEST_DIR=/tmp/ssh cargo test -p hand-sim --test ssh
//! ```

use hand_apps::Id;
use hand_apps::services::*;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_sim::script;
use hand_ui::{Key, Str, Switch};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// A folder of its own for each test, deleted at its end.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Option<Self> {
        let Some(dir) = std::env::var_os("HAND_SSH_TEST_DIR") else {
            eprintln!("HAND_SSH_TEST_DIR is not set: skipped");
            return None;
        };
        let dir = Path::new(&dir).join(format!("{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Some(Self(dir))
    }

    /// Makes a host key; returns its fingerprint, as OpenSSH shows it.
    fn host_key(&self, name: &str) -> String {
        let file = self.0.join(name);
        output("ssh-keygen", &["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f", file.to_str().unwrap()]);
        let line = output("ssh-keygen", &["-lf", file.to_str().unwrap()]);
        line.split(' ').nth(1).unwrap().trim_start_matches("SHA256:").to_string()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.0);
    }
}

fn output(program: &str, args: &[&str]) -> String {
    let out = Command::new(program).args(args).stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "{program}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        _ = self.0.kill();
        _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn serve(mut c: Command, port: u16) -> Server {
    let s = Server(c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    for _ in 0..100 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return s;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the server did not start");
}

fn openssh(dir: &Path, port: u16, host_key: &str, user: &str) -> Server {
    openssh_with(dir, port, host_key, user, "")
}

/// `more`: lines of its configuration.
fn openssh_with(dir: &Path, port: u16, host_key: &str, user: &str, more: &str) -> Server {
    let d = dir.display();
    let config = format!(
        "ListenAddress 127.0.0.1\nPort {port}\nHostKey {d}/{host_key}\nAuthorizedKeysFile {d}/authorized\n\
         PidFile none\nStrictModes no\nUsePAM no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\n\
         AllowUsers {user}@127.0.0.1\nSetEnv ENV=/dev/null\n{more}"
    );
    std::fs::write(dir.join("config"), config).unwrap();
    let mut c = Command::new("/usr/sbin/sshd");
    c.arg("-D").arg("-f").arg(dir.join("config")).arg("-E").arg(dir.join("log"));
    serve(c, port)
}

fn python(dir: &Path, port: u16, mode: &str) -> Server {
    let mut c = Command::new("python3");
    c.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/server.py"))
        .arg(port.to_string())
        .arg(dir.join("host"))
        .arg(mode);
    serve(c, port)
}

/// A line to `port` that goes dead when it is cut: it takes everything and
/// carries nothing. Dropping that breaks it.
fn cuttable(port: u16) -> (u16, Arc<AtomicBool>) {
    let (listener, cut) = (TcpListener::bind("127.0.0.1:0").unwrap(), Arc::new(AtomicBool::new(false)));
    let (own, dead) = (listener.local_addr().unwrap().port(), cut.clone());
    std::thread::spawn(move || {
        let near = listener.accept().unwrap().0;
        let far = TcpStream::connect(("127.0.0.1", port)).unwrap();
        for (mut from, mut to) in [(near.try_clone().unwrap(), far.try_clone().unwrap()), (far, near)] {
            let dead = dead.clone();
            std::thread::spawn(move || {
                let mut buf = [0; 4096];
                while let Ok(n @ 1..) = from.read(&mut buf) {
                    if dead.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(300));
                        break;
                    }
                    if to.write_all(&buf[..n]).is_err() {
                        break;
                    }
                }
                _ = to.shutdown(std::net::Shutdown::Both);
                _ = from.shutdown(std::net::Shutdown::Both);
            });
        }
    });
    (own, cut)
}

/// The first PIN, 2468, with the recovery code that comes with it.
fn set_pin(s: &mut Sim<Real>) {
    play(
        s,
        "open setup; key enter; key enter; key enter; key enter; key enter; key enter; key enter; type 2468; key enter; \
         wait 300",
    );
    let code = s.stage.sys.recovery();
    s.stage.type_text(&code[30..]);
    s.stage.keys(&[Key::Enter]);
}

/// The side key, which locks the device and with it the vault.
fn lock(s: &mut Sim<Real>) {
    s.stage.switch(Switch::Side);
    s.stage.settle();
    assert_eq!(s.stage.shell.screen(), Id::Lock);
    assert!(!s.stage.sys.is_open(Lock::Vault));
}

/// Goes on although the exchange of keys is an old one, as that of `python` is.
fn accept_old(s: &mut Sim<Real>) {
    until(s, "warning", |s| s.stage.sys.link() == Link::OldExchange && s.stage.shell.sheet() == Some(Id::HostAsks));
    play(s, "wait 200; key right; key enter");
}

/// Logs in to the server of `python` with its password.
fn log_in(s: &mut Sim<Real>) {
    play(s, "open hosts; key enter");
    until(s, "question about the host key", |s| s.stage.shell.sheet() == Some(Id::HostAsks));
    play(s, "key right; key enter");
    accept_old(s);
    until(s, "question", |s| s.stage.sys.link() == Link::Password { again: false });
    play(s, "wait 200; type correct horse; key enter");
    until(s, "shell", |s| s.stage.sys.link() == Link::Open && rows(s)[0] == "ready");
}

fn boot(disk: &Disk) -> Sim<Real> {
    let mut all = start(disk.clone(), Vec::new()).unwrap();
    all.1.allow_ssh().unwrap();
    let mut s = Sim::new(all);
    s.started();
    s
}

fn play(s: &mut Sim<Real>, script: &str) {
    script::run(s, script, 1).unwrap();
}

fn rows(s: &Sim<Real>) -> Vec<String> {
    (0..21).map(|y| s.stage.sys.console.row_text(y).trim_end().to_string()).collect()
}

/// Real time passes for the server, so this waits for it.
#[track_caller]
fn until(s: &mut Sim<Real>, what: &str, f: impl Fn(&Sim<Real>) -> bool) {
    for _ in 0..1000 {
        s.wait(50);
        if f(s) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("no {what}: {:?} {:?} {:#?}", s.stage.shell.sheet(), s.stage.sys.link(), rows(s));
}

fn add(s: &mut Sim<Real>, name: &str, port: u16, user: &str, key: Option<u32>, command: &str) {
    let h = HostForm {
        name: name.into(),
        address: "127.0.0.1".into(),
        port,
        user: user.into(),
        key,
        command: command.into(),
        ..HostForm::default()
    };
    let i = s.stage.sys.console.hosts.len();
    assert!(s.stage.sys.set_host(i, &h));
}

#[test]
fn log_in_with_a_key_lose_the_line_and_find_it_changed() {
    let Some(dir) = Folder::new("key") else { return };
    let (port, user) = (free_port(), output("id", &["-un"]).trim().to_string());
    let (first, second) = (dir.host_key("host"), dir.host_key("other"));
    let disk = Disk::new();
    let mut s = boot(&disk);
    let id = s.stage.sys.make_key("handos").unwrap();
    let mut line: Str<256> = Str::new();
    s.stage.sys.reveal(id, Piece::PublicKey, &mut line);
    std::fs::write(dir.0.join("authorized"), format!("{line}\n")).unwrap();
    // OpenSSH reads the line, and calls the key what it is.
    assert!(output("ssh-keygen", &["-lf", dir.0.join("authorized").to_str().unwrap()]).contains("handos (ED25519)"));
    let server = openssh(&dir.0, port, "host", &user);
    add(&mut s, "here", port, &user, Some(id), "exec /bin/sh");
    assert!(s.stage.sys.host(0).unwrap().detail.ends_with("key “handos”"));
    assert!(s.stage.sys.secret(2, 0).unwrap().sub.ends_with("used by here"));

    play(&mut s, "open hosts; key enter");
    until(&mut s, "question about the host key", |s| s.stage.shell.sheet() == Some(Id::HostAsks));
    assert!(matches!(s.stage.sys.link(), Link::NewKey { print, .. } if print == first.as_str()));
    play(&mut s, "key right; key enter");
    until(&mut s, "shell", |s| s.stage.sys.link() == Link::Open);
    assert_eq!(s.stage.shell.screen(), Id::Terminal);
    play(&mut s, "type echo $((6*7)) $(stty size); key enter");
    until(&mut s, "answer", |s| rows(s).iter().any(|r| r == "42 21 40"));
    s.stage.keys(&[Key::Command('W')]);
    s.wait(300);
    play(&mut s, "type stty size; key enter");
    until(&mut s, "new size", |s| rows(s).iter().any(|r| r == "28 80"));
    s.stage.keys(&[Key::Command('W')]);

    // The line breaks; one key brings it back, without another question.
    play(&mut s, "type kill -9 $PPID; key enter");
    until(&mut s, "end", |s| matches!(s.stage.sys.link(), Link::Closed(_)));
    play(&mut s, "wait 100; key enter");
    until(&mut s, "second shell", |s| s.stage.sys.link() == Link::Open);
    assert!(rows(&s).iter().any(|r| r == "28 80"), "what was there stays: {:#?}", rows(&s));
    play(&mut s, "type exit; key enter");
    until(&mut s, "end", |s| matches!(s.stage.sys.link(), Link::Closed(w) if w.is_empty()));
    s.wait(3000);
    drop((s, server));

    // After a restart the host is still there, and known. It shows another
    // key now.
    let _server = openssh(&dir.0, port, "other", &user);
    let mut s = boot(&disk);
    assert_eq!(s.stage.sys.host(0).unwrap().state, HostState::Known);
    play(&mut s, "open hosts; key enter");
    until(&mut s, "warning", |s| matches!(s.stage.sys.link(), Link::ChangedKey { .. }));
    // Neither Enter nor the wrong letters go on.
    play(&mut s, "key enter; wait 300; type abcdef; key enter; wait 300");
    assert!(matches!(s.stage.sys.link(), Link::ChangedKey { .. }));
    s.stage.keys(&[Key::Backspace; 6]);
    s.stage.type_text(&second[37..]);
    s.stage.keys(&[Key::Down, Key::Right, Key::Enter]);
    until(&mut s, "shell", |s| s.stage.sys.link() == Link::Open);
}

/// Before the key of the owner or a password is used.
#[test]
fn an_exchange_without_protection_is_asked_about() {
    let Some(dir) = Folder::new("quantum") else { return };
    dir.host_key("host");
    let (port, user) = (free_port(), output("id", &["-un"]).trim().to_string());
    let disk = Disk::new();
    let mut s = boot(&disk);
    let id = s.stage.sys.make_key("handos").unwrap();
    let mut line: Str<256> = Str::new();
    s.stage.sys.reveal(id, Piece::PublicKey, &mut line);
    std::fs::write(dir.0.join("authorized"), format!("{line}\n")).unwrap();
    add(&mut s, "here", port, &user, Some(id), "exec /bin/sh");
    let only = |kex: &str| openssh_with(&dir.0, port, "host", &user, &format!("KexAlgorithms {kex}\n"));
    let log = || std::fs::read_to_string(dir.0.join("log")).unwrap();
    let last = |s: &Sim<Real>| s.stage.sys.host_exchange(0);
    let is_open = |s: &Sim<Real>| s.stage.sys.link() == Link::Open;
    let leave = |s: &mut Sim<Real>| {
        s.stage.sys.disconnect();
        s.wait(500);
    };

    let mut server = Some(only("curve25519-sha256"));
    assert_eq!(last(&s), None);
    play(&mut s, "open hosts; key enter");
    until(&mut s, "question about the host key", |s| matches!(s.stage.sys.link(), Link::NewKey { .. }));
    play(&mut s, "key right; key enter");
    let warned = |s: &Sim<Real>| {
        assert!(!is_open(s), "nobody was asked");
        s.stage.sys.link() == Link::OldExchange && s.stage.shell.sheet() == Some(Id::HostAsks)
    };
    until(&mut s, "warning", warned);
    // Enter is Cancel, and the server has seen nothing of the key.
    play(&mut s, "wait 300; key enter; wait 300");
    assert_eq!((s.stage.sys.link(), s.stage.shell.screen()), (Link::Closed(Str::new()), Id::Hosts));
    assert!(!log().contains("Accepted"), "{}", log());
    assert_eq!(last(&s), Some(Exchange::X25519));

    // The key of the host is known by now. Going on once is for once.
    for _ in 0..2 {
        play(&mut s, "open hosts; key enter");
        until(&mut s, "warning", warned);
        play(&mut s, "wait 300; key right; key enter");
        until(&mut s, "shell", is_open);
        assert!(!s.stage.sys.host_form(0).unwrap().old_is_fine);
        leave(&mut s);
    }

    // From Cancel up to the box, and to Connect.
    play(&mut s, "open hosts; key enter");
    until(&mut s, "warning", warned);
    play(&mut s, "wait 300; key up; key enter; key down; key right; key enter");
    until(&mut s, "shell", is_open);
    assert!(s.stage.sys.host_form(0).unwrap().old_is_fine);
    leave(&mut s);
    s.wait(3000);
    drop(s);

    // Also after a restart.
    let mut s = boot(&disk);
    assert_eq!((last(&s), s.stage.sys.host_form(0).unwrap().old_is_fine), (Some(Exchange::X25519), true));
    let quietly = |s: &mut Sim<Real>| {
        play(s, "open hosts; key enter");
        until(s, "shell without a question", |s| {
            assert!(s.stage.sys.link() != Link::OldExchange);
            is_open(s)
        });
        leave(s);
    };
    quietly(&mut s);
    // The host's page takes it back.
    play(&mut s, "open hosts");
    s.stage.keys(&[Key::Command('E')]);
    assert_eq!(s.stage.shell.screen(), Id::HostEdit);
    s.stage.tap(120, 270);
    assert!(!s.stage.sys.host_form(0).unwrap().old_is_fine);

    // Newer servers are never asked about.
    for (kex, is) in [("sntrup761x25519-sha512", Exchange::Sntrup), ("mlkem768x25519-sha256", Exchange::MlKem)] {
        server.take();
        server = Some(only(kex));
        quietly(&mut s);
        assert_eq!(last(&s), Some(is));
    }
    server.take();
    let _server = only("curve25519-sha256");
    play(&mut s, "open hosts; key enter");
    until(&mut s, "warning", warned);
}

#[test]
fn a_wrong_password_is_asked_for_again() {
    let Some(dir) = Folder::new("password") else { return };
    dir.host_key("host");
    let port = free_port();
    let _server = python(&dir.0, port, "password");
    let mut s = boot(&Disk::new());
    add(&mut s, "", port, "sam", None, "");
    play(&mut s, "open hosts; key enter");
    until(&mut s, "question about the host key", |s| s.stage.shell.sheet() == Some(Id::HostAsks));
    play(&mut s, "key right; key enter");
    accept_old(&mut s);
    until(&mut s, "question", |s| s.stage.sys.link() == Link::Password { again: false });
    play(&mut s, "wait 200; type wrong; key enter");
    until(&mut s, "second question", |s| s.stage.sys.link() == Link::Password { again: true });
    play(&mut s, "wait 200; type correct horse; key enter");
    until(&mut s, "shell", |s| s.stage.sys.link() == Link::Open && rows(s)[0] == "ready");
    play(&mut s, "type quiet; key enter");
    until(&mut s, "answer", |s| rows(s)[1] == "QUIET");
}

#[test]
fn questions_come_one_after_the_other() {
    let Some(dir) = Folder::new("code") else { return };
    dir.host_key("host");
    let port = free_port();
    let _server = python(&dir.0, port, "code");
    let mut s = boot(&Disk::new());
    add(&mut s, "", port, "sam", None, "");
    play(&mut s, "open hosts; key enter");
    until(&mut s, "question about the host key", |s| s.stage.shell.sheet() == Some(Id::HostAsks));
    play(&mut s, "key right; key enter");
    accept_old(&mut s);
    let asked = |text: &'static str, shown| {
        move |s: &Sim<Real>| s.stage.sys.link() == Link::Question { text: text.into(), shown }
    };
    until(&mut s, "first question", asked("Two steps Password:", false));
    play(&mut s, "wait 200; type correct horse; key enter");
    until(&mut s, "second question", asked("Two steps Code:", true));
    play(&mut s, "wait 200; type 123456; key enter");
    until(&mut s, "shell", |s| s.stage.sys.link() == Link::Open);
}

#[test]
fn nobody_there_is_told_in_words() {
    let mut s = boot(&Disk::new());
    add(&mut s, "", free_port(), "sam", None, "");
    play(&mut s, "open hosts; key enter");
    until(&mut s, "end", |s| s.stage.sys.link() == Link::Closed("No way to this address".into()));
    assert_eq!(s.stage.shell.screen(), Id::Hosts);
}

/// While somebody else has the device in their hands.
#[test]
fn a_session_goes_on_behind_the_lock_and_nobody_sees_it() {
    let Some(dir) = Folder::new("lock") else { return };
    dir.host_key("host");
    let port = free_port();
    let _server = python(&dir.0, port, "password");
    let mut s = boot(&Disk::new());
    set_pin(&mut s);
    add(&mut s, "", port, "sam", None, "");
    log_in(&mut s);
    // It answers when the lock is there already.
    play(&mut s, "type later secret; key enter");
    lock(&mut s);
    let locked = *s.stage.frame();
    until(&mut s, "answer", |s| rows(s)[1] == "LATER SECRET");
    assert_eq!(s.stage.sys.link(), Link::Open);
    assert!(*s.stage.frame() == locked, "something of it is to be seen");
    // What is typed now is a PIN and not for the server.
    play(&mut s, "press space; type 1357; key enter; wait 300; key back; wait 300");
    s.wait(1000);
    assert!(rows(&s)[2..].iter().all(|r| r.is_empty()), "{:#?}", rows(&s));
    // The end is told when somebody is there who may know of it.
    play(&mut s, "press space; type 2468; key enter; wait 300");
    if s.stage.shell.screen() != Id::Terminal {
        play(&mut s, "open terminal; wait 300");
    }
    play(&mut s, "type more; key enter");
    until(&mut s, "answer", |s| rows(s)[2] == "MORE");

    // Nothing stays when it is left.
    s.stage.sys.disconnect();
    s.wait(500);
    assert!(rows(&s).iter().all(|r| r.is_empty()), "{:#?}", rows(&s));
    assert!(!s.helpers.ssh().unwrap().line.is_busy());
}

#[test]
fn a_lock_takes_the_key_out_of_a_login() {
    let Some(dir) = Folder::new("login") else { return };
    dir.host_key("host");
    let port = free_port();
    let _server = python(&dir.0, port, "password");
    let mut s = boot(&Disk::new());
    set_pin(&mut s);
    let id = s.stage.sys.make_key("handos").unwrap();
    add(&mut s, "", port, "sam", Some(id), "");
    play(&mut s, "open hosts; key enter");
    until(&mut s, "question about the host key", |s| s.stage.shell.sheet() == Some(Id::HostAsks));
    lock(&mut s);
    until(&mut s, "end", |s| s.stage.sys.link() == Link::Closed("The vault was locked before the login".into()));
    s.wait(200);
    assert!(!s.helpers.ssh().unwrap().line.is_busy());
}

#[test]
fn typing_into_a_dead_line_is_not_swallowed_silently() {
    let Some(dir) = Folder::new("dead") else { return };
    dir.host_key("host");
    let port = free_port();
    for typed in [true, false] {
        let mut server = Some(python(&dir.0, port, "password"));
        let (line, cut) = cuttable(port);
        let mut s = boot(&Disk::new());
        add(&mut s, "", line, "sam", None, "");
        log_in(&mut s);
        play(&mut s, "type heard; key enter");
        until(&mut s, "answer", |s| rows(s)[1] == "HEARD");
        if typed {
            cut.store(true, Ordering::Relaxed);
            play(&mut s, "type rm; key enter");
        } else {
            // It goes, and nothing was on its way.
            server.take();
        }
        until(&mut s, "end", |s| matches!(s.stage.sys.link(), Link::Closed(_)));
        let lost = s.stage.sys.link() == Link::Closed("It broke. The last typing may be lost".into());
        assert_eq!(lost, typed, "{:?}", s.stage.sys.link());
    }
}

#[test]
fn without_a_network_it_says_so_at_once() {
    let mut s = boot(&Disk::new());
    s.helpers.ssh().unwrap().online = false;
    add(&mut s, "", free_port(), "sam", None, "");
    play(&mut s, "open hosts; key enter; wait 100");
    assert_eq!(s.stage.sys.link(), Link::Closed("No network. Join a Wi-Fi in Settings".into()));
    assert_eq!(s.stage.shell.screen(), Id::Hosts);
}

/// How often something lies in the memory of the connection.
fn traces(s: &mut Sim<Real>, of: &[u8]) -> usize {
    let mut memory = std::fs::File::open("/proc/self/mem").unwrap();
    let places = s.helpers.ssh().unwrap().places();
    let count = |place: std::ops::Range<usize>| {
        let mut all = vec![0; place.len()];
        memory.seek(SeekFrom::Start(place.start as u64)).unwrap();
        memory.read_exact(&mut all).unwrap();
        all.windows(of.len()).filter(|w| *w == of).count()
    };
    places.into_iter().map(count).sum()
}

/// A program that never stops, and each few bytes of it fill the screen anew.
#[test]
fn a_flood_can_be_stopped_and_left() {
    let Some(dir) = Folder::new("flood") else { return };
    dir.host_key("host");
    let (port, user) = (free_port(), output("id", &["-un"]).trim().to_string());
    let mut s = boot(&Disk::new());
    let id = s.stage.sys.make_key("handos").unwrap();
    let mut line: Str<256> = Str::new();
    s.stage.sys.reveal(id, Piece::PublicKey, &mut line);
    std::fs::write(dir.0.join("authorized"), format!("{line}\n")).unwrap();
    let flood = "trap 'printf \"\\033ccaught\"; exec sleep 60' INT\n\
                 while :; do printf '\\033[4hx\\033[65535b'; done\n";
    std::fs::write(dir.0.join("flood"), flood).unwrap();
    let _server = openssh(&dir.0, port, "host", &user);
    add(&mut s, "", port, &user, Some(id), "exec /bin/sh");
    play(&mut s, "open hosts; key enter");
    until(&mut s, "question about the host key", |s| s.stage.shell.sheet() == Some(Id::HostAsks));
    play(&mut s, "key right; key enter");
    until(&mut s, "shell", |s| s.stage.sys.link() == Link::Open);
    let full = |s: &Sim<Real>| rows(s).iter().filter(|r| **r == "x".repeat(40)).count() >= 20;
    let start = format!(". {}", dir.0.join("flood").display());
    s.stage.type_text(&start);
    s.stage.keys(&[Key::Enter]);
    until(&mut s, "flood", full);
    s.stage.keys(&[Key::Ctrl('c')]);
    until(&mut s, "end of it", |s| rows(s).iter().any(|r| r == "caught"));
    // Once more, and away.
    s.stage.keys(&[Key::Ctrl('c')]);
    s.wait(200);
    s.stage.sys.reconnect();
    until(&mut s, "shell", |s| s.stage.sys.link() == Link::Open);
    s.stage.type_text(&start);
    s.stage.keys(&[Key::Enter]);
    until(&mut s, "flood", full);
    s.stage.keys(&[Key::Command('D')]);
    s.stage.settle();
    assert_eq!((s.stage.shell.screen(), s.stage.sys.link()), (Id::Hosts, Link::Closed(Str::new())));
    s.wait(200);
    assert!(rows(&s).iter().all(String::is_empty), "nothing comes after it");
}

/// The device keeps this in slow memory, which outlives a restart.
#[test]
fn neither_password_nor_key_stays_with_the_connection() {
    let Some(dir) = Folder::new("traces") else { return };
    dir.host_key("host");
    let (port, second) = (free_port(), free_port());
    let _server = python(&dir.0, port, "password");
    let mut s = boot(&Disk::new());
    add(&mut s, "", port, "sam", None, "");
    log_in(&mut s);
    assert_eq!(traces(&mut s, b"correct horse"), 0, "the password, while it is open");
    s.stage.sys.disconnect();
    s.wait(500);
    assert_eq!(traces(&mut s, b"correct horse"), 0, "the password");
    assert_eq!(traces(&mut s, b"ready"), 0, "what the server said");

    let user = output("id", &["-un"]).trim().to_string();
    let id = s.stage.sys.make_key("handos").unwrap();
    let mut line: Str<256> = Str::new();
    s.stage.sys.reveal(id, Piece::PublicKey, &mut line);
    std::fs::write(dir.0.join("authorized"), format!("{line}\n")).unwrap();
    let seed = s.stage.sys.keeper.key_seed(&s.stage.sys.organiser, id).unwrap();
    let _server = openssh(&dir.0, second, "host", &user);
    s.stage.sys.trash_host(0);
    add(&mut s, "", second, &user, Some(id), "exec /bin/sh");
    play(&mut s, "open hosts; key enter");
    until(&mut s, "question about the host key", |s| s.stage.shell.sheet() == Some(Id::HostAsks));
    // So this looks in the right place.
    assert_eq!(traces(&mut s, &*seed), 1, "the key, before it is used");
    play(&mut s, "key right; key enter");
    until(&mut s, "shell", |s| s.stage.sys.link() == Link::Open);
    assert_eq!(traces(&mut s, &*seed), 0, "the key, while it is open");
    s.stage.sys.disconnect();
    s.wait(500);
    assert_eq!(traces(&mut s, &*seed), 0, "the key");
}
