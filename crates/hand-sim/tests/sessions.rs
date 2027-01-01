//! Several connections at the same time, with keys, against `server.py` and
//! OpenSSH. They run as those of `ssh.rs` do.

mod servers;

use hand_apps::Id;
use hand_apps::services::*;
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_ui::{Key, Str};
use servers::{Folder, accept_old, free_port, openssh_with, output, play, python, rows, until};

fn cmd(s: &mut Sim<Real>, c: char) {
    s.stage.keys(&[Key::Command(c)]);
    s.wait(300);
}

fn boot() -> Sim<Real> {
    let mut all = start(Disk::new(), Vec::new()).unwrap();
    all.1.allow_ssh().unwrap();
    let mut s = Sim::new(all);
    s.started();
    s
}

fn is_open(s: &Sim<Real>) -> bool {
    s.stage.sys.link() == Link::Open
}

fn add(s: &mut Sim<Real>, name: &str, port: u16, user: &str, key: Option<u32>) {
    let (name, address, user) = (name.into(), "127.0.0.1".into(), user.into());
    let command = if key.is_some() { "exec /bin/sh".into() } else { Str::new() };
    let h = HostForm { name, address, port, user, key, command, ..HostForm::default() };
    let i = s.stage.sys.console.hosts.len();
    assert!(s.stage.sys.set_host(i, &h));
}

/// Goes to the row of this host in the list.
fn choose(s: &mut Sim<Real>, name: &str) {
    play(s, "open hosts; wait 200");
    let i = (0..).find(|i| s.stage.sys.host(*i).unwrap().name == name).unwrap();
    s.stage.keys(&[Key::Up; 8]);
    s.stage.keys(&vec![Key::Down; i]);
}

fn by_password(s: &mut Sim<Real>, name: &str, is_new: bool) {
    choose(s, name);
    play(s, "key enter");
    if is_new {
        until(s, "question about the host key", |s| s.stage.shell.sheet() == Some(Id::HostAsks));
        play(s, "key right; key enter");
    }
    accept_old(s);
    until(s, "question", |s| s.stage.sys.link() == Link::Password { again: false });
    play(s, "wait 200; type correct horse; key enter");
    until(s, "shell", |s| is_open(s) && rows(s)[0] == "ready");
}

/// Two hosts at the same time. What is typed arrives where it is seen.
#[test]
fn two_shells_side_by_side() {
    let Some(dir) = Folder::new("two") else { return };
    dir.host_key("host");
    let ports = [free_port(), free_port(), free_port()];
    let _servers = ports.map(|p| python(&dir.0, p, "password"));
    let mut s = boot();
    for (name, port) in ["alpha", "beta", "gamma"].into_iter().zip(ports) {
        add(&mut s, name, port, "pi", None);
    }
    by_password(&mut s, "alpha", true);
    play(&mut s, "type from alpha; key enter");
    until(&mut s, "answer", |s| rows(s).iter().any(|r| r == "FROM ALPHA"));
    by_password(&mut s, "beta", true);
    assert!(!rows(&s).iter().any(|r| r.contains("ALPHA")), "{:?}", rows(&s));
    play(&mut s, "type from beta; key enter");
    until(&mut s, "answer", |s| rows(s).iter().any(|r| r == "FROM BETA"));

    // There and back. Each has its own text, and half a line stays where it is.
    play(&mut s, "type half");
    assert!(s.stage.sys.name().starts_with("beta"));
    cmd(&mut s, 'S');
    assert!(s.stage.sys.name().starts_with("alpha"));
    let seen = rows(&s);
    assert!(seen.iter().any(|r| r == "FROM ALPHA") && !seen.iter().any(|r| r.contains("BETA")), "{seen:?}");
    play(&mut s, "type more; key enter");
    until(&mut s, "answer", |s| rows(s).iter().any(|r| r == "MORE"));
    cmd(&mut s, 'S');
    play(&mut s, "type way; key enter");
    until(&mut s, "answer", |s| rows(s).iter().any(|r| r == "HALFWAY"));

    // Turned on its side, both are.
    cmd(&mut s, 'W');
    cmd(&mut s, 'S');
    assert_eq!(s.stage.sys.console_size(), (80, 28));
    cmd(&mut s, 'W');

    // There is no third, and nothing of the two is lost by asking.
    choose(&mut s, "gamma");
    play(&mut s, "key enter");
    assert!(s.stage.says("Two connections are open."));
    assert_eq!(s.stage.shell.screen(), Id::Hosts);
    // Enter on an open one goes there.
    choose(&mut s, "beta");
    play(&mut s, "key enter; wait 200");
    assert_eq!(s.stage.shell.screen(), Id::Terminal);
    assert!(is_open(&s) && rows(&s).iter().any(|r| r == "HALFWAY"));
    // Without one of them there is room, and the other goes on.
    cmd(&mut s, 'D');
    assert_eq!(s.stage.shell.screen(), Id::Hosts);
    s.wait(300);
    by_password(&mut s, "gamma", true);
    assert!(!rows(&s).iter().any(|r| r.contains("HALF")), "{:?}", rows(&s));
    cmd(&mut s, 'S');
    play(&mut s, "type last; key enter");
    until(&mut s, "answer", |s| rows(s).iter().any(|r| r == "LAST"));

    // A host that is deleted takes its session with it, and only that.
    choose(&mut s, "gamma");
    cmd(&mut s, 'T');
    play(&mut s, "key right; key enter");
    until(&mut s, "one end", |s| {
        (0..SESSIONS).filter_map(|k| s.stage.sys.session(k)).filter(|k| k.is_live).count() == 1
    });
    choose(&mut s, "alpha");
    play(&mut s, "key enter; wait 200; type still; key enter");
    until(&mut s, "answer", |s| rows(s).iter().any(|r| r == "STILL"));
}

/// A shell, the files of the same host beside it, and back.
#[test]
fn files_beside_a_shell() {
    let Some(dir) = Folder::new("beside") else { return };
    dir.host_key("host");
    let home = dir.0.join("home");
    std::fs::create_dir(&home).unwrap();
    let data: Vec<u8> = (0..900_000u32).map(|i| (i.wrapping_mul(0x9e37_79b1) >> 23) as u8).collect();
    std::fs::write(home.join("big.bin"), &data).unwrap();
    let (port, user) = (free_port(), output("id", &["-un"]).trim().to_string());
    let mut s = boot();
    let id = s.stage.sys.make_key("handos").unwrap();
    let mut line: Str<256> = Str::new();
    s.stage.sys.reveal(id, Piece::PublicKey, &mut line);
    std::fs::write(dir.0.join("authorized"), format!("{line}\n")).unwrap();
    let more = format!("Subsystem sftp internal-sftp -d {}\n", home.display());
    let _server = openssh_with(&dir.0, port, "host", &user, &more);
    add(&mut s, "here", port, &user, Some(id));
    choose(&mut s, "here");
    play(&mut s, "key enter");
    until(&mut s, "question about the host key", |s| s.stage.shell.sheet() == Some(Id::HostAsks));
    play(&mut s, "key right; key enter");
    until(&mut s, "shell", is_open);
    play(&mut s, "type echo $((6*7)); key enter");
    until(&mut s, "answer", |s| rows(s).iter().any(|r| r == "42"));

    cmd(&mut s, 'F');
    assert_eq!(s.stage.shell.screen(), Id::HostFiles);
    until(&mut s, "the folder", |s| is_open(s) && s.stage.sys.host_files() == 1);
    s.wait(300);
    play(&mut s, "key enter");
    until(&mut s, "its beginning", |s| s.stage.sys.ferry().is_some_and(|f| f.done > 0));
    // The shell works while the file comes.
    cmd(&mut s, 'S');
    assert_eq!(s.stage.shell.screen(), Id::Terminal);
    play(&mut s, "type echo $((7*7)); key enter");
    until(&mut s, "answer", |s| rows(s).iter().any(|r| r == "49"));
    assert!(rows(&s).iter().any(|r| r == "42"));
    until(&mut s, "the whole of it", |s| s.stage.sys.ferry().is_none());
    assert!(s.helpers.contents("/Downloads/big.bin").unwrap() == data);
    // Both are taken now.
    cmd(&mut s, 'L');
    assert!(s.stage.says("Two connections are open."));
    cmd(&mut s, 'S');
    assert_eq!((s.stage.shell.screen(), s.stage.sys.host_files()), (Id::HostFiles, 1));
    // In its place one more shell of the same host.
    cmd(&mut s, 'D');
    choose(&mut s, "here");
    play(&mut s, "key enter; wait 200");
    assert_eq!(s.stage.shell.screen(), Id::Terminal);
    cmd(&mut s, 'L');
    until(&mut s, "second shell", is_open);
    assert!(!rows(&s).iter().any(|r| r == "42"));
    play(&mut s, "type echo $((8*8)); key enter");
    until(&mut s, "answer", |s| rows(s).iter().any(|r| r == "64"));
}
