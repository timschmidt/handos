//! SSH servers for the tests, and the simulator in front of them.
#![allow(dead_code, reason = "each test file uses some of it")]

use hand_apps::Id;
use hand_apps::services::*;
use hand_sim::machine::{Real, Sim};
use hand_sim::script;
use hand_ui::Key;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// A folder of its own for each test, deleted at its end.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new(name: &str) -> Option<Self> {
        let Some(dir) = std::env::var_os("HAND_SSH_TEST_DIR") else {
            eprintln!("HAND_SSH_TEST_DIR is not set: skipped");
            return None;
        };
        let dir = Path::new(&dir).join(format!("{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Some(Self(dir))
    }

    /// Makes a host key; returns its fingerprint, as OpenSSH shows it.
    pub fn host_key(&self, name: &str) -> String {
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

pub fn output(program: &str, args: &[&str]) -> String {
    let out = Command::new(program).args(args).stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "{program}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

pub struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        _ = self.0.kill();
        _ = self.0.wait();
    }
}

pub fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

pub fn serve(mut c: Command, port: u16) -> Server {
    let s = Server(c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    for _ in 0..100 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return s;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the server did not start");
}

pub fn openssh(dir: &Path, port: u16, host_key: &str, user: &str) -> Server {
    openssh_with(dir, port, host_key, user, "")
}

/// `more`: lines of its configuration.
pub fn openssh_with(dir: &Path, port: u16, host_key: &str, user: &str, more: &str) -> Server {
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

pub fn python(dir: &Path, port: u16, mode: &str) -> Server {
    let mut c = Command::new("python3");
    c.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/server.py"))
        .arg(port.to_string())
        .arg(dir.join("host"))
        .arg(mode);
    serve(c, port)
}

/// A line to `port` that goes dead when it is cut: it takes everything and
/// carries nothing. Dropping that breaks it.
pub fn cuttable(port: u16) -> (u16, Arc<AtomicBool>) {
    let (listener, cut) = (TcpListener::bind("127.0.0.1:0").unwrap(), Arc::new(AtomicBool::new(false)));
    let (own, dead) = (listener.local_addr().unwrap().port(), cut.clone());
    std::thread::spawn(move || pass(&listener, port, &dead));
    (own, cut)
}

/// Hands on one connection to `port`, until it is cut.
pub fn pass(listener: &TcpListener, port: u16, dead: &Arc<AtomicBool>) {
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
}

/// Goes on although the exchange of keys is an old one, as that of `python` is.
pub fn accept_old(s: &mut Sim<Real>) {
    until(s, "warning", |s| s.stage.sys.link() == Link::OldExchange && s.stage.shell.sheet() == Some(Id::HostAsks));
    play(s, "wait 200; key right; key enter");
}

pub fn play(s: &mut Sim<Real>, script: &str) {
    script::run(s, script, 1).unwrap();
}

pub fn rows(s: &Sim<Real>) -> Vec<String> {
    (0..21).map(|y| s.stage.sys.console.row_text(y).trim_end().to_string()).collect()
}

/// Real time passes for the server, so this waits for it.
#[track_caller]
pub fn until(s: &mut Sim<Real>, what: &str, f: impl Fn(&Sim<Real>) -> bool) {
    for _ in 0..1000 {
        s.wait(50);
        if f(s) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("no {what}: {:?} {:?} {:#?}", s.stage.shell.sheet(), s.stage.sys.link(), rows(s));
}

/// The first PIN, 2468, with the recovery code that comes with it.
pub fn set_pin(s: &mut Sim<Real>) {
    play(
        s,
        "open setup; key enter; key enter; key enter; key enter; key enter; key enter; key enter; type 2468; key enter; \
         wait 300",
    );
    let code = s.stage.sys.recovery();
    s.stage.type_text(&code[30..]);
    s.stage.keys(&[Key::Enter]);
}
