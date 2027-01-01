//! Tests against real servers, which they start themselves on 127.0.0.1: OpenSSH's `sshd` as the
//! current user, and `server.py`. They run if `HAND_SSH_TEST_DIR` names a folder for keys and files:
//!
//! ```text
//! HAND_SSH_TEST_DIR=/tmp/ssh cargo test -p hand-ssh --test servers
//! ```
//!
//! With `HAND_SSH_TEST_DROPBEAR`, the folder of `dropbear` and `dropbearconvert`, that server too.

mod common;

use common::*;
use embedded_io_adapters::tokio_1::FromTokio;
use hand_ssh::known::Verdict;
use hand_ssh::link::Link;
use hand_ssh::sftp::{Existing, Sftp, SftpError};
use hand_ssh::{Client, Config, Error, Event, Exit, Memory, Open, Refused, Stream, Terminal};
use std::time::Duration;
use tokio::time::{sleep, timeout};

const TERMINAL: Terminal<'static> = Terminal { term: "xterm-256color", columns: 71, rows: 23, erase: 0x7f };

async fn run(c: &mut C, command: &str) -> (String, String, Option<Exit>) {
    c.open(Open::Command(command)).await.unwrap();
    let (out, err) = read_all(c).await.unwrap();
    // The exit status may come after the end of the output
    if c.exit().is_none() {
        finished(c).await;
    } else {
        while c.hang_up().is_ok() && c.next().await.unwrap() != Event::Finished {}
    }
    (String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap(), c.exit().cloned())
}

/// Reads until `what` has appeared.
async fn until(c: &mut C, what: &str) -> String {
    let mut seen = vec![];
    let mut buf = [0; 1000];
    loop {
        let (n, _) = timeout(Duration::from_secs(10), c.read(&mut buf))
            .await
            .unwrap_or_else(|_| panic!("{what:?} not in {:?}", String::from_utf8_lossy(&seen)))
            .unwrap();
        assert!(n > 0, "{:?}", String::from_utf8_lossy(&seen));
        seen.extend(&buf[..n]);
        let s = String::from_utf8_lossy(&seen);
        if s.contains(what) {
            return s.into();
        }
    }
}

#[tokio::test]
async fn shell_in_a_terminal() {
    let Some(dir) = folder() else { return };
    let s = Server::openssh(&dir, "SetEnv ENV=/dev/null");
    let mut c = s.login(16384).await;
    c.open(Open::CommandIn(TERMINAL, "exec /bin/sh")).await.unwrap();
    c.write_all(b"echo $TERM; stty size; stty -a; echo 'e'nd\n").await.unwrap();
    let t = until(&mut c, "\nend").await;
    assert!(t.contains("xterm-256color\r\n") && t.contains("\n23 71\r\n"), "{t}");
    assert!(t.contains("erase = ^?") && t.contains(" iutf8"), "{t}");
    c.resize(132, 50);
    c.resize(133, 51);
    // Sent before the text
    c.write_all(b"stty size; echo 'e'nd\n").await.unwrap();
    let t = until(&mut c, "\nend").await;
    assert!(t.contains("51 133\r\n"), "{t}");
    c.write_all(b"exit 7\n").await.unwrap();
    finished(&mut c).await;
    assert_eq!(c.exit(), Some(&Exit::Status(7)));

    // The login shell too, on the same connection
    c.open(Open::Shell(TERMINAL)).await.unwrap();
    c.write_all(b"exec sh -c 'echo again; kill -TERM $$'\n").await.unwrap();
    finished(&mut c).await;
    assert_eq!(c.exit(), Some(&Exit::Signal("TERM".try_into().unwrap())));
    c.close().await;
    assert_eq!(c.next().await, Err(Error::Closed));
}

#[tokio::test]
async fn commands() {
    let Some(dir) = folder() else { return };
    let s = Server::openssh(&dir, "ClientAliveInterval 1");
    let mut c = s.login(16384).await;
    let r = run(&mut c, "echo out; echo err >&2; tty; exit 3").await;
    assert_eq!(r, ("out\nnot a tty\n".into(), "err\n".into(), Some(Exit::Status(3))));
    for i in 0..40 {
        assert_eq!(run(&mut c, &format!("echo {i}")).await.0, format!("{i}\n"));
    }
    // With input
    c.open(Open::Command("sort")).await.unwrap();
    assert_eq!(c.open(Open::Command("ls")).await, Err(Error::Usage));
    c.write_all(b"b\na\n").await.unwrap();
    c.finish_input();
    assert_eq!(read_all(&mut c).await.unwrap().0, b"a\nb\n");
    finished(&mut c).await;
    // Ended from here
    c.open(Open::Command("sleep 1000")).await.unwrap();
    c.hang_up().unwrap();
    finished(&mut c).await;
    // The server asks for signs of life meanwhile
    assert_eq!(run(&mut c, "sleep 4; echo x").await.0, "x\n");
}

/// The checks of `sha256sum` are independent of everything here.
fn sha256(data: &[u8]) -> String {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut p = Command::new("sha256sum").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    p.stdin.take().unwrap().write_all(data).unwrap();
    String::from_utf8(p.wait_with_output().unwrap().stdout).unwrap()
}

/// The key exchanges that we offer, the best first.
const KEX: &[&str] = &[
    #[cfg(feature = "pq")]
    "mlkem768x25519-sha256",
    #[cfg(feature = "pq")]
    "sntrup761x25519-sha512",
    #[cfg(feature = "pq")]
    "sntrup761x25519-sha512@openssh.com",
    "curve25519-sha256",
    "curve25519-sha256@libssh.org",
];

/// 10 MB and more each way at the same time, while the server makes new keys all the time.
#[tokio::test]
async fn large_transfers_with_new_keys() {
    let Some(dir) = folder() else { return };
    for (i, kex) in KEX.iter().enumerate() {
        let s = Server::openssh(&dir, &format!("RekeyLimit 1M\nKexAlgorithms {kex}"));
        transfer(&s, if i == 0 { 30_000_000 } else { 10_000_000 }).await;
        let log = s.log();
        let times = log.split("kex: algorithm: ").skip(1).filter(|l| l.split_whitespace().next() == Some(kex)).count();
        assert_eq!(times, log.matches("SSH2_MSG_NEWKEYS received").count(), "{kex}");
        assert!(times > if i == 0 { 20 } else { 6 }, "{kex}: {times}");
    }
}

async fn transfer(s: &Server, size: usize) {
    let mut c = s.login(32768).await;
    let data = Rng(1).bytes(size);
    c.open(Open::Command("cat")).await.unwrap();
    let (mut sent, mut got) = (0, Vec::<u8>::new());
    let mut buf = [0; 7000];
    while got.len() < data.len() {
        if sent < data.len() {
            sent += c.try_write(&data[sent..(sent + 9000).min(data.len())]).unwrap();
        }
        loop {
            let (n, _) = c.try_read(&mut buf);
            got.extend(&buf[..n]);
            if n == 0 {
                break;
            }
        }
        if got.len() < sent {
            timeout(Duration::from_secs(20), c.next()).await.expect("stuck").unwrap();
        }
    }
    assert!(got == data);
}

/// Data waits, and none is lost, however slow the reader is.
#[tokio::test]
async fn slow_reader() {
    let Some(dir) = folder() else { return };
    let s = Server::openssh(&dir, "");
    let data = Rng(2).bytes(3_000_000);
    std::fs::write(s.dir.join("data"), &data).unwrap();
    let (port, sent) = network(s.port, Fault::None).await;
    let mut c = s.login_at(port, 8192).await;
    c.open(Open::Command(&format!("cat {}/data", s.dir.display()))).await.unwrap();
    // Nobody reads for a while: only the window arrives
    // The first round is over when it is full, which takes a busy PC a while; the second shows that no more comes
    for full in [true, false] {
        for _ in 0..if full { 200 } else { 5 } {
            let _ = timeout(Duration::from_millis(200), async {
                loop {
                    c.next().await.unwrap();
                }
            })
            .await;
            if full && c.available() == 8192 {
                break;
            }
        }
    }
    assert_eq!(c.available(), 8192);
    assert!(sent.lock().unwrap().len() < 20_000);
    let mut got = Vec::<u8>::new();
    let mut rng = Rng(3);
    let mut buf = [0; 3000];
    loop {
        let max = 1 + rng.next() as usize % buf.len();
        let (n, _) = c.read(&mut buf[..max]).await.unwrap();
        got.extend(&buf[..n]);
        if n == 0 {
            break;
        }
        if rng.next().is_multiple_of(50) {
            sleep(Duration::from_millis(5)).await;
        }
    }
    assert!(got == data);
}

/// `next` is dropped all the time, as an application does whose user types.
#[tokio::test]
async fn interrupted_waiting() {
    let Some(dir) = folder() else { return };
    let s = Server::openssh(&dir, "RekeyLimit 200K");
    let (port, _) = network(s.port, Fault::None).await;
    let mut c = s.login_at(port, 5000).await;
    let data = Rng(4).bytes(2_000_000);
    c.open(Open::Command("cat")).await.unwrap();
    let (mut sent, mut got) = (0, Vec::<u8>::new());
    let mut buf = [0; 1234];
    while got.len() < data.len() {
        sent += c.try_write(&data[sent..(sent + 1500).min(data.len())]).unwrap();
        tokio::select! {
            biased;
            r = c.next() => { r.unwrap(); }
            _ = tokio::task::yield_now() => (),
        }
        let (n, _) = c.try_read(&mut buf);
        got.extend(&buf[..n]);
    }
    assert!(got == data);
}

#[tokio::test]
async fn three_at_once() {
    let Some(dir) = folder() else { return };
    let s = Server::openssh(&dir, "");
    let one = async |seed| {
        let mut c = s.login(16384).await;
        let data = Rng(seed).bytes(2_000_000);
        let file = s.dir.join(format!("f{seed}"));
        std::fs::write(&file, &data).unwrap();
        c.open(Open::Command(&format!("cat {}", file.display()))).await.unwrap();
        assert!(read_all(&mut c).await.unwrap().0 == data);
    };
    tokio::join!(one(1), one(2), one(3));
}

#[tokio::test]
async fn refusals() {
    let Some(dir) = folder() else { return };
    let s = Server::openssh(&dir, "PermitTTY no\nPermitOpen 127.0.0.1:1");
    let mut c = s.login(4096).await;
    let refused = |r| Err(Error::Refused(r));
    assert_eq!(c.open(Open::Shell(TERMINAL)).await, refused(Refused::Terminal));
    assert_eq!(c.open(Open::Subsystem("nothing")).await, refused(Refused::Command));
    assert_eq!(c.open(Open::Tunnel { host: "127.0.0.1", port: 1 }).await, refused(Refused::Tunnel));
    assert_eq!(c.last_words(), "Connection refused");
    assert_eq!(c.open(Open::Tunnel { host: "127.0.0.1", port: 2 }).await, refused(Refused::Tunnel));
    assert_eq!(c.last_words(), "open failed");
    // It lives on
    assert_eq!(run(&mut c, "echo x").await.0, "x\n");
}

#[tokio::test]
async fn host_keys() {
    let Some(dir) = folder() else { return };
    let s = Server::openssh(&dir, "");
    let other = Server::openssh(&dir, "");
    // Known
    let mut a = Answers::key(&s.key);
    a.known = vec![s.host_key()];
    login(&mut connect(s.port, &s.user, 4096).await, &mut a).await.unwrap();
    assert_eq!(a.story, ["HostKey", "Key", "LoggedIn"]);
    // New: remembered only after the server has proven to own the key
    let mut a = Answers::key(&s.key);
    let mut c = connect(s.port, &s.user, 4096).await;
    login(&mut c, &mut a).await.unwrap();
    assert_eq!(a.story, ["HostKey", "RememberHost", "Key", "LoggedIn"]);
    assert_eq!(c.known_host().unwrap().key(), s.host_key().key());

    // Changed: nothing goes on by itself or by the usual consent
    let line = std::fs::read_to_string(other.dir.join("host.pub")).unwrap();
    let wrong = hand_ssh::known::KnownHost::from_line(&format!("[127.0.0.1]:{} {line}", s.port)).unwrap();
    let mut c = connect(s.port, &s.user, 4096).await;
    assert_eq!(c.next().await, Ok(Event::HostKey));
    assert_eq!(c.trust_new_host(), Err(Error::Usage));
    let was = wrong.key().unwrap().fingerprint();
    assert_eq!(c.check_host_key([&wrong]), Ok(Verdict::Changed { was }));
    assert_eq!(c.trust_new_host(), Err(Error::Usage));
    assert_eq!(c.replace_host_key(&was), Err(Error::Usage));
    assert_eq!(c.use_key(&s.key), Err(Error::Usage));
    assert_eq!(c.skip(), Err(Error::Usage));
    assert!(timeout(Duration::from_millis(500), c.next()).await.is_err());
    let new = c.host_key().unwrap().fingerprint();
    c.replace_host_key(&new).unwrap();
    assert_eq!(c.next().await, Ok(Event::RememberHost));
    assert_eq!(c.next().await, Ok(Event::Key));
}

#[tokio::test]
async fn refused_logins() {
    let Some(dir) = folder() else { return };
    let s = Server::openssh(&dir, "");
    let wrong = hand_ssh::key::PrivateKey::generate(&mut PcRandom, "").unwrap();
    for (user, key) in [(&*s.user, &wrong), ("nobody-here", &s.key)] {
        let mut c = connect(s.port, user, 4096).await;
        let mut a = Answers::key(key);
        assert_eq!(login(&mut c, &mut a).await, Err(Error::Login));
        assert_eq!(a.story, ["HostKey", "RememberHost", "Key", "Key"]);
        assert_eq!(c.next().await, Err(Error::Login));
    }
}

#[tokio::test]
async fn algorithms() {
    let Some(dir) = folder() else { return };
    let one = async |line: String| {
        let s = Server::openssh(&dir, &line);
        let mut c = connect(s.port, &s.user, 4096).await;
        login(&mut c, &mut Answers::key(&s.key)).await?;
        assert_eq!(run(&mut c, "echo x").await.0, "x\n", "{line}");
        let exchange = c.exchange().unwrap();
        let log = s.log();
        // It says so only when it tells everything
        assert!(!line.contains("DEBUG3") || log.contains("will use strict KEX ordering"), "{log}");
        let used = |what| {
            let l = log.lines().find(|l| l.contains(what)).unwrap();
            l.split(what).nth(1).unwrap().split_whitespace().next().unwrap().to_string()
        };
        // An alias has another name with the same start
        assert!(used("kex: algorithm:").starts_with(exchange.name()), "{line}: {exchange:?}");
        assert_eq!(exchange.is_post_quantum(), !used("kex: algorithm:").starts_with("curve25519"));
        Ok::<_, Error>((used("kex: algorithm:"), used("kex: client->server cipher:")))
    };
    for k in KEX {
        assert_eq!(one(format!("KexAlgorithms {k}\nLogLevel DEBUG3")).await.unwrap().0, *k);
    }
    // What a server with its own defaults takes
    let (k, cipher) = one(String::new()).await.unwrap();
    println!("OpenSSH's defaults: {k}, {cipher}");
    assert_eq!(k, KEX[0]);
    for c in ["chacha20-poly1305@openssh.com", "aes256-ctr"] {
        assert!(one(format!("Ciphers {c}\nMACs hmac-sha2-256")).await.unwrap().1.starts_with(c));
    }
    // The names of OpenSSH 9.0 to 9.8, in its order: the oldest one that is safe
    let old = "KexAlgorithms sntrup761x25519-sha512@openssh.com,curve25519-sha256,curve25519-sha256@libssh.org";
    let safe = if cfg!(feature = "pq") { "sntrup761x25519-sha512@openssh.com" } else { "curve25519-sha256" };
    assert_eq!(one(old.into()).await.unwrap().0, safe);
    // Nothing old, not even if the server has nothing else
    for (line, what) in [
        ("KexAlgorithms diffie-hellman-group14-sha256", "kex"),
        ("Ciphers aes128-cbc", "encryption"),
        ("Ciphers aes256-ctr\nMACs hmac-sha1", "mac"),
    ] {
        assert_eq!(one(line.into()).await, Err(Error::NoCommon(what)), "{line}");
    }
}

/// Stands between client and server and lets `f` change the server's part of the key exchange.
/// Returns its port, and at the end the last packet of the client without its length and padding.
async fn forger(to: u16, f: fn(&mut Vec<u8>)) -> (u16, tokio::task::JoinHandle<Vec<u8>>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    const REPLY: u8 = 31;
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let work = tokio::spawn(async move {
        let (a, _) = l.accept().await.unwrap();
        let b = TcpStream::connect(("127.0.0.1", to)).await.unwrap();
        let ((mut ar, mut aw), (mut br, mut bw)) = (a.into_split(), b.into_split());
        let up = async {
            let (mut all, mut buf) = (vec![], [0; 3000]);
            while let Ok(n @ 1..) = ar.read(&mut buf).await {
                all.extend(&buf[..n]);
                let _ = bw.write_all(&buf[..n]).await;
            }
            all
        };
        let down = async {
            let mut line = vec![];
            while line.last() != Some(&b'\n') {
                line.push(br.read_u8().await.unwrap());
            }
            aw.write_all(&line).await.unwrap();
            loop {
                let mut p = vec![0; br.read_u32().await.unwrap() as usize];
                br.read_exact(&mut p).await.unwrap();
                let reply = p[1] == REPLY;
                if reply {
                    // After the kind: the host key, the server's part, the signature
                    let at = 6 + u32::from_be_bytes(p[2..6].try_into().unwrap()) as usize;
                    let len = u32::from_be_bytes(p[at..at + 4].try_into().unwrap()) as usize;
                    let mut part = p[at + 4..at + 4 + len].to_vec();
                    f(&mut part);
                    let mut new = p[1..at].to_vec();
                    new.extend((part.len() as u32).to_be_bytes());
                    new.extend(part);
                    new.extend(&p[at + 4 + len..p.len() - p[0] as usize]);
                    let padding = 4 + (8 - (5 + new.len() + 4) % 8) % 8;
                    p = [vec![padding as u8], new, vec![0; padding]].concat();
                }
                aw.write_all(&(p.len() as u32).to_be_bytes()).await.unwrap();
                aw.write_all(&p).await.unwrap();
                if reply {
                    return std::future::pending::<()>().await;
                }
            }
        };
        let all = tokio::select! { all = up => all, _ = down => unreachable!() };
        let mut at = all.iter().position(|b| *b == b'\n').unwrap() + 1;
        let mut last = vec![];
        while at + 5 < all.len() {
            let len = u32::from_be_bytes(all[at..at + 4].try_into().unwrap()) as usize;
            last = all[at + 5..at + 4 + len - all[at + 4] as usize].to_vec();
            at += 4 + len;
        }
        last
    });
    (port, work)
}

/// A server's part that is unusable ends the connection before anything is sent, and the server
/// hears why. RFC 10042, section 2.1, and RFC 8731, section 3.
#[tokio::test]
async fn unusable_replies() {
    let Some(dir) = folder() else { return };
    type Change = fn(&mut Vec<u8>);
    let bad: [(&str, Change, Error); 8] = [
        ("empty", |p| p.clear(), Error::KeyExchange),
        ("short", |p| _ = p.pop(), Error::KeyExchange),
        ("long", |p| p.push(0), Error::KeyExchange),
        ("without X25519", |p| p.truncate(p.len() - 32), Error::KeyExchange),
        ("only X25519", |p| _ = p.drain(..p.len() - 31), Error::KeyExchange),
        ("a point of low order", |p| _ = p.splice(p.len() - 32.., [0; 32]), Error::KeyExchange),
        // Right by its form: the secret is another one, and the signature shows it
        ("changed at the end", |p| *p.last_mut().unwrap() ^= 1, Error::HostKey),
        ("changed at the start", |p| p[0] ^= 1, Error::HostKey),
    ];
    for kex in KEX.iter().filter(|k| !k.contains('@')) {
        let s = Server::openssh(&dir, &format!("KexAlgorithms {kex}"));
        for (name, change, error) in &bad {
            let (port, sent) = forger(s.port, *change).await;
            let mut c = connect(port, &s.user, 4096).await;
            let mut a = Answers::key(&s.key);
            assert_eq!(login(&mut c, &mut a).await, Err(*error), "{kex}: {name}");
            assert_eq!(a.story, ["HostKey"]);
            c.close().await;
            assert_eq!(c.next().await, Err(*error));
            drop(c);
            let last = timeout(Duration::from_secs(5), sent).await.unwrap().unwrap();
            // SSH_MSG_DISCONNECT with SSH_DISCONNECT_KEY_EXCHANGE_FAILED
            assert_eq!(last.starts_with(&[1, 0, 0, 0, 3]), *error == Error::KeyExchange, "{kex}: {name}: {last:?}");
        }
    }
}

#[tokio::test]
async fn passwords_and_questions() {
    let Some(dir) = folder() else { return };
    let go = async |mode, mut a: Answers<'static>| {
        let s = Server::python(&dir, mode);
        let mut c = connect(s.port, &s.user, 4096).await;
        let r = login(&mut c, &mut a).await;
        if r.is_ok() {
            let banner = c.available();
            assert_eq!(banner > 3000, mode == "banner");
            assert_eq!(run(&mut c, "it").await.0, "ran it");
        }
        a.story.retain(|s| !matches!(&**s, "HostKey" | "RememberHost" | "Key"));
        (r, a.story)
    };
    let right = "correct horse ä";
    let a = Answers { passwords: vec!["wrong", right], ..Default::default() };
    assert_eq!(go("password", a).await, (Ok(()), ["Password", "Password", "LoggedIn"].map(String::from).into()));
    let a = Answers { passwords: vec!["wrong"], ..Default::default() };
    assert_eq!(go("password", a).await.0, Err(Error::Login));
    let a = Answers { passwords: vec![right], ..Default::default() };
    assert_eq!(go("banner", a).await.0, Ok(()));

    let a = Answers { answers: vec![vec![right]], ..Default::default() };
    let (r, story) = go("ask", a).await;
    assert_eq!((r, &*story[1]), (Ok(()), "||[(\"Password: \", false)]"));
    // A stored password answers a single hidden question, once
    let a = Answers { passwords: vec![right], stored: true, ..Default::default() };
    assert_eq!(go("ask", a).await.0, Ok(()));
    let a = Answers { passwords: vec!["wrong", right], stored: true, ..Default::default() };
    assert_eq!(go("ask", a).await.0, Err(Error::Login));
    let a = Answers { passwords: vec![right], stored: true, ..Default::default() };
    assert_eq!(go("code", a).await.0, Err(Error::Login));
    let a = Answers { answers: vec![vec!["one", "two"]], ..Default::default() };
    let (r, story) = go("code", a).await;
    assert_eq!((r, &*story[1]), (Ok(()), "Login|Two things|[(\"Password: \", false), (\"Code: \", true)]"));
    // The third step has no question
    let a = Answers { answers: vec![vec!["first"], vec!["second"]], ..Default::default() };
    let (r, story) = go("steps", a).await;
    assert_eq!((r, story.len()), (Ok(()), 6), "{story:?}");
    let a = Answers { answers: vec![vec!["wrong"]], ..Default::default() };
    assert_eq!(go("ask", a).await.0, Err(Error::Login));
    // Skipping the questions leaves the password
    let a = Answers { passwords: vec![right], ..Default::default() };
    assert_eq!(go("both", a).await.0, Ok(()));
}

/// Nothing of a session is left in the memory that the caller gets back.
#[tokio::test]
async fn memory_is_wiped() {
    let Some(dir) = folder() else { return };
    let s = Server::openssh(&dir, "");
    let (mut input, mut output, mut window) = (vec![0; 4096], vec![0; 4096], vec![0; 4096]);
    {
        let (r, w) = tokio::net::TcpStream::connect(("127.0.0.1", s.port)).await.unwrap().into_split();
        let socket = (FromTokio::new(r), FromTokio::new(w));
        let memory = Memory { input: &mut input, output: &mut output, window: &mut window };
        let cfg = Config::new("127.0.0.1", s.port, &s.user);
        let mut c = Client::new(socket, time(), random(), memory, cfg).unwrap();
        login(&mut c, &mut Answers::key(&s.key)).await.unwrap();
        c.open(Open::Command("cat; yes secret")).await.unwrap();
        c.write_all(b"secret").await.unwrap();
        c.finish_input();
        while c.available() < 4000 {
            c.next().await.unwrap();
        }
    }
    assert!([input, output, window].concat().iter().all(|b| *b == 0));
}

#[tokio::test]
async fn files() {
    let Some(dir) = folder() else { return };
    let s = Server::openssh(&dir, "RekeyLimit 1M");
    let mut c = s.login(32768).await;
    let d = s.dir.join("files");
    let at = |name: &str| format!("{}/{name}", d.display());
    let mut f = Sftp::start(&mut c).await.unwrap();
    f.make_dir(d.to_str().unwrap()).await.unwrap();
    assert_eq!(f.make_dir(d.to_str().unwrap()).await, Err(SftpError::Failed));
    assert_eq!(f.stat(&at("none")).await, Err(SftpError::NoSuchFile));
    assert_eq!(f.message(), "No such file");

    // Up
    let data = Rng(5).bytes(10_000_001);
    let mut p = f.put(&at("a"), Existing::Refuse).await.unwrap();
    p.write_all(&data[..4_000_000]).await.unwrap();
    assert!(p.confirmed() > 3_000_000 && p.confirmed() <= p.position());
    p.finish().await.unwrap();
    assert_eq!(f.put(&at("a"), Existing::Refuse).await.err(), Some(SftpError::Failed));
    // And the rest later
    assert!(f.same_tail(&at("a"), 4_000_000, &data[3_990_000..4_000_000]).await.unwrap());
    assert!(!f.same_tail(&at("a"), 4_000_000, &data[3_990_001..4_000_001]).await.unwrap());
    let mut p = f.put(&at("a"), Existing::Continue).await.unwrap();
    assert_eq!(p.position(), 4_000_000);
    p.write_all(&data[4_000_000..]).await.unwrap();
    p.finish().await.unwrap();
    assert!(std::fs::read(d.join("a")).unwrap() == data);

    // Down, in two parts
    let mut got = vec![0; 3_000_000];
    let mut g = f.get(&at("a"), 0).await.unwrap();
    assert_eq!(g.attributes().size, Some(data.len() as u64));
    let mut n = 0;
    while n < got.len() {
        n += g.read(&mut got[n..]).await.unwrap();
    }
    assert_eq!(g.position(), n as u64);
    g.close().await.unwrap();
    let mut g = f.get(&at("a"), n as u64).await.unwrap();
    let mut buf = [0; 5000];
    loop {
        match g.read(&mut buf).await.unwrap() {
            0 => break,
            n => got.extend(&buf[..n]),
        }
    }
    g.close().await.unwrap();
    assert!(got == data);
    // Past the end, and a file without a known size
    assert_eq!(f.get(&at("a"), 20_000_000).await.unwrap().read(&mut buf).await, Ok(0));
    assert_eq!(f.stat(&at("a")).await, Err(SftpError::Unfinished));
    drop(f);
    c.hang_up().unwrap();
    finished(&mut c).await;
    let mut f = Sftp::start(&mut c).await.unwrap();
    let mut g = f.get("/proc/self/status", 0).await.unwrap();
    let n = g.read(&mut buf).await.unwrap();
    assert!(buf[..n].starts_with(b"Name:"));
    g.close().await.unwrap();

    // Names
    use std::os::unix::ffi::OsStrExt;
    std::fs::write(d.join(std::ffi::OsStr::from_bytes(b"bad\xff")), "").unwrap();
    std::fs::write(d.join("ä \u{1f600}"), "").unwrap();
    std::fs::write(d.join("new\nline"), "").unwrap();
    std::os::unix::fs::symlink("a", d.join("link")).unwrap();
    for i in 0..500 {
        std::fs::write(d.join(format!("many-{i:0200}")), "").unwrap();
    }
    let mut l = f.list(d.to_str().unwrap()).await.unwrap();
    let mut names = vec![];
    while let Some(e) = l.next().await.unwrap() {
        if e.name.starts_with("many") {
            assert!(e.usable && e.attributes.is_file());
        }
        names.push((e.name.to_string(), e.usable, e.attributes.is_link()));
    }
    l.close().await.unwrap();
    names.sort();
    assert_eq!(names.len(), 505);
    names.retain(|n| !n.0.starts_with("many"));
    let expected = [
        ("a", true, false),
        ("bad\u{fffd}", false, false),
        ("link", true, true),
        ("new\u{fffd}line", false, false),
        ("ä \u{1f600}", true, false),
    ];
    assert_eq!(names, expected.map(|(n, u, l)| (n.to_string(), u, l)));
    let mut l = f.list(d.to_str().unwrap()).await.unwrap();
    l.next().await.unwrap();
    l.close().await.unwrap();

    f.rename(&at("a"), &at("b"), false).await.unwrap();
    assert_eq!(f.rename(&at("b"), &at("link"), false).await, Err(SftpError::Failed));
    f.rename(&at("b"), &at("link"), true).await.unwrap();
    assert_eq!(f.stat(&at("link")).await.unwrap().size, Some(data.len() as u64));
    f.remove(&at("link")).await.unwrap();
    assert_eq!(f.remove(&at("link")).await, Err(SftpError::NoSuchFile));
    assert_eq!(f.remove_dir(d.to_str().unwrap()).await, Err(SftpError::Failed));
    std::fs::remove_dir_all(&d).unwrap();
    f.make_dir(d.to_str().unwrap()).await.unwrap();
    f.remove_dir(d.to_str().unwrap()).await.unwrap();
    assert!(!d.exists());
    assert_eq!(f.real_path::<100>("/usr/../etc").await.unwrap(), "/etc");
    assert_eq!(f.real_path::<3>("/usr/../etc").await, Err(SftpError::Unsupported));
    assert_eq!(f.get("/etc/shadow", 0).await.err(), Some(SftpError::Denied));
    f.end().unwrap();
    assert_eq!(run(&mut c, "echo x").await.0, "x\n");
}

/// Requests are sent while the window is full and the server makes new keys.
#[tokio::test]
async fn files_through_a_small_window() {
    let Some(dir) = folder() else { return };
    let s = Server::openssh(&dir, "RekeyLimit 100K");
    let mut c = s.login(2048).await;
    let data = Rng(9).bytes(3_000_000);
    let file = s.dir.join("file");
    let path = file.to_str().unwrap();
    let mut f = Sftp::start(&mut c).await.unwrap();
    let mut p = f.put(path, Existing::Refuse).await.unwrap();
    p.write_all(&data).await.unwrap();
    p.finish().await.unwrap();
    let mut g = f.get(path, 0).await.unwrap();
    let (mut got, mut buf) = (vec![], [0; 700]);
    loop {
        let n = g.read(&mut buf).await.unwrap();
        got.extend_from_slice(&buf[..n]);
        if n == 0 {
            break;
        }
    }
    g.close().await.unwrap();
    assert!(got == data);
}

/// A server that answers nonsense gets an error, or its nonsense is a file's content. No panic,
/// and the connection goes on.
#[tokio::test]
async fn damaged_answers() {
    let Some(dir) = folder() else { return };
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/flip.py");
    let real = ["/usr/libexec/openssh/sftp-server", "/usr/lib/openssh/sftp-server", "/usr/lib/ssh/sftp-server"];
    let real = real.into_iter().find(|p| std::path::Path::new(p).exists()).expect("no sftp-server");
    // In place of the built-in one
    let s = Server::openssh(&dir, &format!("Subsystem sftp python3 {script} {real} DIR/seed"));
    let mut c = s.login(8192).await;
    std::fs::write(s.dir.join("data"), Rng(10).bytes(50_000)).unwrap();
    let path = |n: &str| s.dir.join(n).to_str().unwrap().to_string();
    let (mut good, mut bad) = (0, 0);
    for seed in 0..100 {
        std::fs::write(s.dir.join("seed"), seed.to_string()).unwrap();
        let all = async {
            let mut f = Sftp::start(&mut c).await?;
            let mut l = f.list(&path("")).await?;
            while l.next().await?.is_some() {}
            l.close().await?;
            f.real_path::<100>(".").await?;
            let mut g = f.get(&path("data"), 0).await?;
            let mut buf = [0; 3000];
            while g.read(&mut buf).await? > 0 {}
            g.close().await?;
            let mut p = f.put(&path("up"), Existing::Replace).await?;
            p.write_all(&[1; 50_000]).await?;
            p.finish().await?;
            f.remove(&path("up")).await
        };
        match timeout(Duration::from_secs(if seed == 0 { 10 } else { 1 }), all).await {
            Ok(Ok(())) => good += 1,
            // Waiting for the rest of an answer that never comes is the user's to end
            Ok(Err(_)) | Err(_) => bad += 1,
        }
        assert!(seed > 0 || good == 1);
        if c.hang_up().is_ok() {
            finished(&mut c).await;
        }
    }
    println!("{good} unharmed, {bad} failed");
    assert!(bad > 50);
    // Only three that were hung up may still run, and on a busy PC they take a while to end
    for _ in 0..100 {
        match c.open(Open::Command("true")).await {
            Err(Error::Refused(Refused::Session)) => _ = timeout(Duration::from_millis(200), c.next()).await,
            r => {
                r.unwrap();
                finished(&mut c).await;
                break;
            }
        }
    }
    assert_eq!(run(&mut c, "echo x").await.0, "x\n");
}

/// The same as with OpenSSH, in short.
#[tokio::test]
async fn dropbear() {
    let Some(dir) = folder() else { return };
    let Some(s) = Server::dropbear(&dir) else {
        eprintln!("HAND_SSH_TEST_DROPBEAR is not set: skipped");
        return;
    };
    let mut a = Answers::key(&s.key);
    a.known = vec![s.host_key()];
    let mut c = connect(s.port, &s.user, 16384).await;
    login(&mut c, &mut a).await.unwrap();
    assert_eq!(a.story, ["HostKey", "Key", "LoggedIn"]);
    let r = run(&mut c, "echo out; echo err >&2; exit 3").await;
    assert_eq!(r, ("out\n".into(), "err\n".into(), Some(Exit::Status(3))));
    assert_eq!(run(&mut c, "kill -TERM $$").await.2, Some(Exit::Signal("TERM".try_into().unwrap())));

    c.open(Open::CommandIn(TERMINAL, "exec /bin/sh")).await.unwrap();
    c.resize(133, 51);
    c.write_all(b"echo $TERM; stty size; stty -a; echo 'e'nd\n").await.unwrap();
    let t = until(&mut c, "\nend").await;
    assert!(t.contains("xterm-256color\r\n") && t.contains("51 133\r\n") && t.contains("erase = ^?"), "{t}");
    c.hang_up().unwrap();
    finished(&mut c).await;

    let data = Rng(1).bytes(3_000_000);
    let file = s.dir.join("file");
    let path = file.to_str().unwrap();
    let mut f = Sftp::start(&mut c).await.unwrap();
    let mut p = f.put(path, Existing::Refuse).await.unwrap();
    p.write_all(&data).await.unwrap();
    p.finish().await.unwrap();
    assert!(std::fs::read(&file).unwrap() == data);
    f.end().unwrap();
    c.open(Open::Command(&format!("cat {path}"))).await.unwrap();
    assert!(read_all(&mut c).await.unwrap().0 == data);
    c.close().await;

    let mut c = s.login(4096).await;
    c.open(Open::Tunnel { host: "127.0.0.1", port: s.port }).await.unwrap();
    until(&mut c, "SSH-2.0-dropbear").await;
    c.hang_up().unwrap();
    let r = c.open(Open::Tunnel { host: "127.0.0.1", port: 1 }).await;
    assert_eq!(r, Err(Error::Refused(Refused::Tunnel)));

    let wrong = hand_ssh::key::PrivateKey::generate(&mut PcRandom, "").unwrap();
    let mut c = connect(s.port, &s.user, 4096).await;
    assert_eq!(login(&mut c, &mut Answers::key(&wrong)).await, Err(Error::Login));
}

#[tokio::test]
async fn through_a_jump_host() {
    let Some(dir) = folder() else { return };
    let (jump, far) = (Server::openssh(&dir, ""), Server::openssh(&dir, ""));
    let mut outer = jump.login(16384).await;
    outer.open(Open::Tunnel { host: "127.0.0.1", port: far.port }).await.unwrap();
    let link = Link::<512>::new();
    let user = far.user.clone();
    let cfg = Config::new("127.0.0.1", far.port, &user);
    let mut inner = Client::new(link.ends(), time(), random(), memory(16384), cfg).unwrap();
    let data = Rng(6).bytes(3_000_000);
    std::fs::write(far.dir.join("data"), &data).unwrap();
    let work = async {
        let mut a = Answers::key(&far.key);
        a.known = vec![far.host_key()];
        login(&mut inner, &mut a).await.unwrap();
        inner.open(Open::Command(&format!("cat {}/data", far.dir.display()))).await.unwrap();
        let mut got = Vec::<u8>::new();
        let mut buf = [0; 4000];
        loop {
            match inner.read(&mut buf).await.unwrap() {
                (0, _) => break,
                (n, _) => got.extend(&buf[..n]),
            }
        }
        assert!(got == data);
        while inner.next().await.unwrap() != Event::Finished {}
        // The far server ends: the inner client learns of it through the tunnel
        inner.open(Open::Command("kill $PPID")).await.unwrap();
        loop {
            if let Err(e) = inner.next().await {
                return e;
            }
        }
    };
    let (e, r) = tokio::join!(work, link.relay(&mut outer));
    assert!(matches!(e, Error::Closed | Error::Disconnected(_) | Error::Socket(_)), "{e:?}");
    assert_eq!(r, Ok(()));
}

#[tokio::test]
async fn lost_connections() {
    let Some(dir) = folder() else { return };
    // It counts logins that came to nothing, and after fifteen it refuses all.
    let s = Server::openssh(&dir, "PerSourcePenalties no");
    // Cut or silent at any time during connecting and login, about 3 kB
    for at in (0..3200).step_by(200) {
        for fault in [Fault::Cut(at), Fault::Freeze(at)] {
            let (port, _) = network(s.port, fault).await;
            let user: &'static str = s.user.clone().leak();
            // On a busy PC the server needs seconds to get as far as the cut
            let login_s = if matches!(fault, Fault::Freeze(_)) { 1 } else { 20 };
            let mut c = connect_with(Config { login_s, ..Config::new("127.0.0.1", port, user) }, 4096).await;
            let r = timeout(Duration::from_secs(25), login(&mut c, &mut Answers::key(&s.key))).await;
            match (fault, r.expect("hangs")) {
                (Fault::Cut(_), Err(Error::Closed | Error::Socket(_))) | (Fault::Freeze(_), Err(Error::Timeout)) => (),
                (_, Ok(())) if at > 1500 => (),
                (f, r) => panic!("{f:?}: {r:?}"),
            }
        }
    }
    // Later: noticed by missing answers
    let cfg = |port| {
        let user: &'static str = s.user.clone().leak();
        Config { keepalive_s: 1, keepalive_tries: 2, ..Config::new("127.0.0.1", port, user) }
    };
    let (port, _) = network(s.port, Fault::Freeze(100_000)).await;
    let mut c = connect_with(cfg(port), 4096).await;
    login(&mut c, &mut Answers::key(&s.key)).await.unwrap();
    c.open(Open::Command("sleep 4; head -c 200000 /dev/zero; sleep 100")).await.unwrap();
    let start = std::time::Instant::now();
    let mut buf = [0; 4096];
    let mut n = 0;
    let e = loop {
        match c.read(&mut buf).await {
            Ok((l, _)) => n += l,
            Err(e) => break e,
        }
    };
    let s = start.elapsed().as_secs();
    // It lived as long as the server answered
    assert!(e == Error::Dead && n > 50_000 && (6..30).contains(&s), "{e:?} {n} {s}");
}

/// Every flipped bit is noticed, in either direction, and nothing panics.
#[tokio::test]
async fn damaged_connections() {
    let Some(dir) = folder() else { return };
    let s = Server::openssh(&dir, "MaxStartups 100\nPerSourcePenalties no");
    let mut rng = Rng(11);
    let mut results = std::collections::BTreeMap::<String, u32>::new();
    let mut undone = 0;
    for i in 0..120 {
        let (at, bit) = (rng.next() as usize % if i % 3 == 0 { 40_000 } else { 3500 }, rng.next() as u8 % 8);
        let fault = if i % 4 == 0 { Fault::ToServer(at, bit) } else { Fault::FromServer(at, bit) };
        let (port, sent) = network(s.port, fault).await;
        let user: &'static str = s.user.clone().leak();
        let mut c = connect_with(Config { login_s: 1, ..Config::new("127.0.0.1", port, user) }, 4096).await;
        let all = async {
            login(&mut c, &mut Answers::key(&s.key)).await?;
            c.open(Open::Command("head -c 40000 /dev/zero")).await?;
            read_all(&mut c).await
        };
        let r = timeout(Duration::from_secs(20), all).await.unwrap_or_else(|_| panic!("{fault:?} hangs"));
        match r {
            Ok((out, _)) => {
                // Only if the byte came after everything of interest, or if it doesn't matter
                let sent = sent.lock().unwrap();
                let reached = matches!(fault, Fault::FromServer(..)) && sent.len() > at + 100;
                assert!(!reached || is_open_padding(&sent, at), "{fault:?} not noticed");
                assert!(out.len() == 40_000 && out.iter().all(|b| *b == 0));
                undone += 1;
            }
            Err(e) => *results.entry(format!("{e:?}").split('(').next().unwrap().into()).or_default() += 1,
        }
    }
    println!("{results:?}, no effect {undone}");
    assert!(results.values().sum::<u32>() > 80);
}

/// Something else listens there.
#[tokio::test]
async fn not_ssh() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut rng = Rng(12);
    let mut kinds: Vec<Vec<u8>> = vec![
        b"HTTP/1.1 400 Bad Request\r\n\r\n".into(),
        b"SSH-1.5-old\r\n".into(),
        b"SSH-2.0-x\r\n".into(),
        vec![b'a'; 100_000],
        vec![b'\n'; 100_000],
        vec![0; 100_000],
        vec![0xff; 100_000],
        [b"SSH-2.0-x\r\n", &[0xff; 5000][..]].concat(),
        [b"SSH-2.0-x\r\n", &[0; 5000][..]].concat(),
        vec![],
    ];
    for i in 0..200 {
        let mut v = if i % 2 == 0 { b"SSH-2.0-x\r\n".to_vec() } else { vec![] };
        if i % 4 == 0 {
            // A sensible length and type of message
            v.extend([0, 0, 1, 0, 4, [20, 21, 31, 1, 2, 4, 80, 90][i / 4 % 8]]);
        }
        v.extend(rng.bytes(3000));
        kinds.push(v);
    }
    for (i, k) in kinds.into_iter().enumerate() {
        for close in [true, false] {
            if !close && i > 20 {
                continue;
            }
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = l.local_addr().unwrap().port();
            let k = k.clone();
            let server = tokio::spawn(async move {
                let (mut s, _) = l.accept().await.unwrap();
                let _ = s.write_all(&k).await;
                if !close {
                    let _ = s.read_to_end(&mut vec![]).await;
                }
            });
            let mut c = connect_with(Config { login_s: 1, ..Config::new("127.0.0.1", port, "x") }, 4096).await;
            let r = timeout(Duration::from_secs(5), c.next()).await.unwrap_or_else(|_| panic!("{i} hangs"));
            assert!(r.is_err(), "{i} {r:?}");
            server.abort();
        }
    }
}

#[tokio::test]
async fn output_is_whole_when_the_server_ends_at_once() {
    let Some(dir) = folder() else { return };
    let s = Server::openssh(&dir, "");
    let mut c = s.login(4096).await;
    let data = Rng(8).bytes(300_000);
    std::fs::write(s.dir.join("data"), &data).unwrap();
    c.open(Open::Command(&format!("cat {}/data; exit 5", s.dir.display()))).await.unwrap();
    sleep(Duration::from_millis(300)).await;
    let (out, _) = read_all(&mut c).await.unwrap();
    assert_eq!(sha256(&out), sha256(&data));
    if c.exit().is_none() {
        finished(&mut c).await;
    }
    assert_eq!(c.exit(), Some(&Exit::Status(5)));
    let _ = Stream::Out;
}

/// What we write is read by `ssh-keygen`.
#[test]
fn openssh_reads_our_files() {
    use hand_ssh::key::PrivateKey;
    use hand_ssh::known::KnownHost;
    use std::os::unix::fs::OpenOptionsExt;
    let Some(dir) = folder() else { return };
    let dir = dir.join(format!("server-keygen-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let keygen = |args: &[&str]| {
        let o = std::process::Command::new("ssh-keygen").args(args).current_dir(&dir).output().unwrap();
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    };
    for (i, pass) in [None, Some("a pässword")].into_iter().enumerate() {
        for comment in ["", "a", "test key"] {
            let k = PrivateKey::generate(&mut PcRandom, comment).unwrap();
            let name = format!("k{i}{}", comment.len());
            let mut f =
                std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(dir.join(&name)).unwrap();
            std::io::Write::write_all(&mut f, k.to_openssh(pass, &mut PcRandom).unwrap().as_bytes()).unwrap();
            let mut line = String::new();
            k.write_public(&mut line).unwrap();
            assert_eq!(keygen(&["-y", "-P", pass.unwrap_or(""), "-f", &name]), line);
            assert!(keygen(&["-lf", &name]).contains(&k.public().fingerprint().to_string()));
        }
    }
    let key = PrivateKey::generate(&mut PcRandom, "").unwrap().public();
    let mut text = String::new();
    KnownHost::new("Plain.example", 22, key).unwrap().write_line(&mut text).unwrap();
    text += "\n";
    KnownHost::hashed("hidden.example", 2222, key, [5; 20]).unwrap().write_line(&mut text).unwrap();
    std::fs::write(dir.join("hosts"), text + "\n").unwrap();
    for name in ["plain.example", "[hidden.example]:2222"] {
        assert!(keygen(&["-F", name, "-f", "hosts"]).contains(&key.to_string()), "{name}");
    }
    assert_eq!(keygen(&["-F", "hidden.example", "-f", "hosts"]), "");
    std::fs::remove_dir_all(&dir).unwrap();
}
