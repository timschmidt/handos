//! A host behind another one. They run as those of `ssh.rs` do.

mod servers;

use hand_apps::Id;
use hand_apps::services::*;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_ui::{Key, Str};
use servers::{Folder, accept_old, free_port, openssh_with, output, play, python, rows, until};

struct Bench {
    s: Sim<Real>,
    dir: Folder,
    user: String,
    key: u32,
}

impl Bench {
    /// Keys of hosts are `jump` and `far`, and ours is let in by both.
    fn new(name: &str) -> Option<Self> {
        let dir = Folder::new(name)?;
        dir.host_key("jump");
        dir.host_key("far");
        let mut all = start(Disk::new(), Vec::new()).unwrap();
        all.1.allow_ssh().unwrap();
        let mut s = Sim::new(all);
        s.started();
        let key = s.stage.sys.make_key("handos").unwrap();
        let mut line: Str<256> = Str::new();
        s.stage.sys.reveal(key, Piece::PublicKey, &mut line);
        std::fs::write(dir.0.join("authorized"), format!("{line}\n")).unwrap();
        Some(Self { s, dir, user: output("id", &["-un"]).trim().to_string(), key })
    }

    fn add(&mut self, name: &str, port: u16, by_key: bool, via: Option<&str>) {
        let sys = &mut self.s.stage.sys;
        let id = |n: &str| (0..).find(|i| sys.host(*i).unwrap().name == n).and_then(|i| sys.host_id(i)).unwrap();
        let h = HostForm {
            name: name.into(),
            address: "127.0.0.1".into(),
            port,
            user: self.user.as_str().into(),
            key: by_key.then_some(self.key),
            command: if by_key { "exec /bin/sh".into() } else { Str::new() },
            via: via.map(id),
            ..HostForm::default()
        };
        let i = sys.console.hosts.len();
        assert!(sys.set_host(i, &h));
    }

    fn open(&mut self, name: &str, key: &[Key]) {
        play(&mut self.s, "open hosts; wait 200");
        let i = (0..).find(|i| self.s.stage.sys.host(*i).unwrap().name == name).unwrap();
        self.s.stage.keys(&[Key::Up; 8]);
        self.s.stage.keys(&vec![Key::Down; i]);
        self.s.stage.keys(key);
    }

    /// The device asks whether this is the key of `name`.
    fn trust(&mut self, name: &str) {
        let asked = |s: &Sim<Real>| {
            let new = matches!(s.stage.sys.link(), Link::NewKey { .. });
            new && s.stage.shell.sheet() == Some(Id::HostAsks) && s.stage.sys.name() == name
        };
        until(&mut self.s, &format!("question about the key of {name}"), asked);
        play(&mut self.s, "key right; key enter");
    }

    fn closed(&mut self, why: &str) {
        until(&mut self.s, why, |s| s.stage.sys.link() == Link::Closed(why.into()));
        self.s.wait(300);
    }
}

fn is_open(s: &Sim<Real>) -> bool {
    s.stage.sys.link() == Link::Open
}

/// Each of the two is asked about by its own name, and remembered.
#[test]
fn a_shell_behind_a_jump_host() {
    let Some(mut b) = Bench::new("jump") else { return };
    let (jump, far) = (free_port(), free_port());
    let _jump = openssh_with(&b.dir.0, jump, "jump", &b.user, "");
    let _far = openssh_with(&b.dir.0, far, "far", &b.user, "");
    b.add("gate", jump, true, None);
    b.add("behind", far, true, Some("gate"));
    assert!(b.s.stage.sys.host(1).unwrap().detail.ends_with(" · via gate"));
    b.open("behind", &[Key::Enter]);
    b.trust("gate");
    b.trust("behind");
    until(&mut b.s, "shell", is_open);
    // By the port that it came in on, it is the far one.
    play(&mut b.s, "type echo ${SSH_CONNECTION##* }; key enter");
    until(&mut b.s, "answer", |s| rows(s).iter().any(|r| *r == far.to_string()));
    let keys = [0, 1].map(|i| b.s.stage.sys.console.hosts.get(i).unwrap().known);
    assert!(keys[0].is_some() && keys[1].is_some() && keys[0] != keys[1]);
    play(&mut b.s, "type exit; key enter");
    b.closed("");

    // Both are known now, so nothing is asked any more.
    b.open("behind", &[Key::Enter]);
    until(&mut b.s, "shell", is_open);
    b.s.stage.sys.disconnect();
    b.s.wait(300);

    // Without the jump host there is no way, and none is taken beside it.
    b.s.stage.sys.trash_host(0);
    b.open("behind", &[Key::Enter]);
    b.closed("Its jump host is not there");
    b.s.stage.sys.restore_host();
    b.open("behind", &[Key::Enter]);
    until(&mut b.s, "shell", is_open);
}

/// Files go the same way.
#[test]
fn files_behind_a_jump_host() {
    let Some(mut b) = Bench::new("jump-files") else { return };
    let home = b.dir.0.join("home");
    std::fs::create_dir(&home).unwrap();
    let data: Vec<u8> = (0..700_000u32).map(|i| (i.wrapping_mul(0x9e37_79b1) >> 23) as u8).collect();
    std::fs::write(home.join("big.bin"), &data).unwrap();
    let (jump, far) = (free_port(), free_port());
    let _gate = openssh_with(&b.dir.0, jump, "jump", &b.user, "");
    let _far =
        openssh_with(&b.dir.0, far, "far", &b.user, &format!("Subsystem sftp internal-sftp -d {}\n", home.display()));
    b.add("gate", jump, true, None);
    b.add("behind", far, true, Some("gate"));
    b.open("behind", &[Key::Command('F')]);
    b.trust("gate");
    b.trust("behind");
    until(&mut b.s, "the folder", |s| is_open(s) && s.stage.sys.host_files() == 1 && !s.stage.sys.host_is_busy());
    b.s.wait(300);
    play(&mut b.s, "key enter");
    // Its name is there only when all of it is. To look for a beginning first
    // failed now and then: it can be over before anyone looks.
    let mut got = None;
    for _ in 0..3000 {
        b.s.wait(50);
        got = b.s.helpers.contents("/Downloads/big.bin");
        if got.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(got.expect("the whole of it") == data);
}

/// A password is for the one that asks, and its name stands there.
#[test]
fn passwords_go_to_whom_they_belong() {
    let Some(mut b) = Bench::new("jump-password") else { return };
    let (jump, far, shut) = (free_port(), free_port(), free_port());
    let _jump = openssh_with(&b.dir.0, jump, "jump", &b.user, "");
    let _shut = openssh_with(&b.dir.0, shut, "jump", &b.user, "AllowTcpForwarding no\n");
    b.dir.host_key("host");
    let _far = python(&b.dir.0, far, "password");
    b.add("gate", jump, true, None);
    b.add("shut", shut, true, None);
    b.add("behind", far, false, Some("gate"));
    b.add("nowhere", far, false, Some("shut"));
    b.open("behind", &[Key::Enter]);
    b.trust("gate");
    b.trust("behind");
    accept_old(&mut b.s);
    until(&mut b.s, "question", |s| s.stage.sys.link() == Link::Password { again: false });
    assert_eq!(b.s.stage.sys.name(), "behind");
    play(&mut b.s, "wait 200; type correct horse; key enter");
    until(&mut b.s, "shell", |s| is_open(s) && rows(s)[0] == "ready");
    b.s.stage.sys.disconnect();
    b.s.wait(300);
    // One that leads nowhere says so before anything is asked about the host.
    b.open("nowhere", &[Key::Enter]);
    b.trust("shut");
    b.closed("The jump host does not lead there");
}

/// Old equipment in a far network: protected as far as the jump host goes.
#[test]
fn telnet_behind_a_jump_host() {
    use std::io::{Read, Write};
    let Some(mut b) = Bench::new("telnet") else { return };
    let jump = free_port();
    let _jump = openssh_with(&b.dir.0, jump, "jump", &b.user, "");
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut c = l.accept().unwrap().0;
        c.write_all(b"\xff\xfb\x01old switch> ").unwrap();
        let mut all = Vec::new();
        while !all.ends_with(b"\r\0") {
            let mut b = [0; 1];
            c.read_exact(&mut b).unwrap();
            all.push(b[0]);
        }
        c.write_all(format!("\r\n{:?}\r\n", &all[3..]).as_bytes()).unwrap();
    });
    b.add("gate", jump, true, None);
    b.add("switch", port, false, Some("gate"));
    let form = HostForm { telnet: true, ..b.s.stage.sys.host_form(1).unwrap() };
    assert!(b.s.stage.sys.set_host(1, &form));
    assert!(b.s.stage.sys.host(1).unwrap().detail.ends_with(" · Telnet · via gate"));
    b.open("switch", &[Key::Enter]);
    b.trust("gate");
    until(&mut b.s, "prompt", |s| rows(s).iter().any(|r| r == "old switch>"));
    play(&mut b.s, "type hi; key enter");
    until(&mut b.s, "answer", |s| rows(s).iter().any(|r| r == "[104, 105, 13, 0]"));
    b.closed("");
}
