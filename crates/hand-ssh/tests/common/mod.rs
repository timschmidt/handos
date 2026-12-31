//! Servers and faulty networks for the tests, all on 127.0.0.1.

use embedded_io_adapters::tokio_1::FromTokio;
use hand_ssh::key::PrivateKey;
use hand_ssh::known::{KnownHost, Verdict};
use hand_ssh::{Client, Config, Error, Event, Memory, Random, Stream, Time};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpListener, TcpStream};

pub struct PcTime(Instant);

impl Time for PcTime {
    fn now(&self) -> u64 {
        self.0.elapsed().as_millis() as u64
    }

    async fn sleep(&self, ms: u64) {
        tokio::time::sleep(Duration::from_millis(ms)).await
    }
}

pub struct PcRandom;

impl Random for PcRandom {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), hand_ssh::RandomError> {
        use std::io::Read;
        std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(buf)).map_err(|_| hand_ssh::random_failed())
    }
}

/// Repeatable numbers for the tests themselves.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
}

/// The folder for keys and files of the servers. Without it the tests have nothing to do.
pub fn folder() -> Option<PathBuf> {
    let dir = std::env::var_os("HAND_SSH_TEST_DIR").map(PathBuf::from);
    if dir.is_none() {
        eprintln!("HAND_SSH_TEST_DIR is not set: skipped");
    }
    dir
}

fn output(program: &str, args: &[&str]) -> String {
    let out = Command::new(program).args(args).stdin(Stdio::null()).output().unwrap();
    assert!(out.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// A server that is stopped, and its folder deleted, at the end of the test.
pub struct Server {
    child: Child,
    pub port: u16,
    pub dir: PathBuf,
    pub user: String,
    pub key: PrivateKey,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

impl Server {
    fn prepare(folder: &Path) -> (PathBuf, PrivateKey, String) {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let dir = folder.join(format!("server-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["host", "user"] {
            let file = dir.join(name);
            output("ssh-keygen", &["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f", file.to_str().unwrap()]);
        }
        let key = std::fs::read_to_string(dir.join("user")).unwrap();
        (dir, PrivateKey::from_openssh(&key, None).unwrap(), output("id", &["-un"]).trim().into())
    }

    /// OpenSSH as the current user, who alone can log in, with a key made for this test.
    pub fn openssh(folder: &Path, more: &str) -> Self {
        let (dir, key, user) = Self::prepare(folder);
        let port = free_port();
        let d = dir.display();
        let host_key = if more.contains("HostKey ") { String::new() } else { format!("HostKey {d}/host\n") };
        let sftp = if more.contains("Subsystem ") { "" } else { "Subsystem sftp internal-sftp\n" };
        let level = if more.contains("LogLevel ") { "" } else { "LogLevel DEBUG1\n" };
        let more = more.replace("DIR", dir.to_str().unwrap());
        let config = format!(
            "ListenAddress 127.0.0.1\nPort {port}\n{host_key}AuthorizedKeysFile {d}/user.pub\nPidFile none\n\
             StrictModes no\nUsePAM no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\n\
             AllowUsers {user}@127.0.0.1\nAllowAgentForwarding no\nX11Forwarding no\n{level}\
             {sftp}{more}\n"
        );
        std::fs::write(dir.join("config"), config).unwrap();
        let (config, log) = (dir.join("config"), dir.join("log"));
        let mut c = Command::new("/usr/sbin/sshd");
        c.arg("-D").arg("-f").arg(config).arg("-E").arg(log);
        Self::run(c, port, dir, key, user)
    }

    /// Dropbear, if `HAND_SSH_TEST_DROPBEAR` names the folder with its programs.
    pub fn dropbear(folder: &Path) -> Option<Self> {
        let programs = PathBuf::from(std::env::var_os("HAND_SSH_TEST_DROPBEAR")?);
        // It takes no keys from below a folder that others may write to. The user's own one for running programs is
        // never such a folder.
        let own = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let (dir, key, user) = Self::prepare(own.as_deref().unwrap_or(folder));
        let port = free_port();
        let host = dir.join("dropbear-host");
        let convert = programs.join("dropbearconvert");
        let args =
            ["openssh", "dropbear", dir.join("host").to_str().unwrap(), host.to_str().unwrap()].map(String::from);
        output(convert.to_str().unwrap(), &args.each_ref().map(|a| a.as_str()));
        std::fs::copy(dir.join("user.pub"), dir.join("authorized_keys")).unwrap();
        let mut c = Command::new(programs.join("dropbear"));
        c.args(["-F", "-E", "-s", "-g", "-p", &format!("127.0.0.1:{port}"), "-P"]).arg(dir.join("pid"));
        c.arg("-r").arg(host).arg("-D").arg(&dir);
        Some(Self::run(c, port, dir, key, user))
    }

    /// The small server in `server.py`, for logins that OpenSSH only offers with root's rights.
    pub fn python(folder: &Path, mode: &str) -> Self {
        let (dir, key, _) = Self::prepare(folder);
        // As written by OpenSSH, but this library wants to be told the type
        let port = free_port();
        let mut c = Command::new("python3");
        c.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/server.py")).arg(port.to_string()).arg(&dir).arg(mode);
        c.stderr(Stdio::null());
        Self::run(c, port, dir, key, "somebody".into())
    }

    fn run(mut c: Command, port: u16, dir: PathBuf, key: PrivateKey, user: String) -> Self {
        let child = c.stdin(Stdio::null()).spawn().unwrap();
        let s = Self { child, port, dir, user, key };
        // A minute: on a busy PC Python alone needs seconds
        for _ in 0..1200 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return s;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the server didn't start");
    }

    pub fn log(&self) -> String {
        String::from_utf8_lossy(&std::fs::read(self.dir.join("log")).unwrap()).into()
    }

    pub fn host_key(&self) -> KnownHost {
        let key = std::fs::read_to_string(self.dir.join("host.pub")).unwrap();
        KnownHost::from_line(&format!("[127.0.0.1]:{} {key}", self.port)).unwrap()
    }

    /// Connected and logged in with the key.
    pub async fn login(&self, window: usize) -> C {
        self.login_at(self.port, window).await
    }

    /// The same through a [`network`].
    pub async fn login_at(&self, port: u16, window: usize) -> C {
        let mut c = connect(port, &self.user, window).await;
        login(&mut c, &mut Answers::key(&self.key)).await.unwrap();
        c
    }
}

pub type C = Client<'static, FromTokio<OwnedReadHalf>, FromTokio<OwnedWriteHalf>, PcTime>;

fn leak<V>(v: V) -> &'static mut V {
    Box::leak(Box::new(v))
}

pub fn memory(window: usize) -> Memory<'static> {
    Memory { input: leak(vec![0; 8192]), output: leak(vec![0; 4096]), window: leak(vec![0; window]) }
}

pub fn time() -> PcTime {
    PcTime(Instant::now())
}

pub fn random() -> &'static mut PcRandom {
    leak(PcRandom)
}

pub async fn connect(port: u16, user: &str, window: usize) -> C {
    connect_with(Config::new("127.0.0.1", port, leak(user.to_string())), window).await
}

pub async fn connect_with(cfg: Config<'static>, window: usize) -> C {
    let s = TcpStream::connect(("127.0.0.1", cfg.port)).await.unwrap();
    s.set_nodelay(true).unwrap();
    let (r, w) = s.into_split();
    Client::new((FromTokio::new(r), FromTokio::new(w)), time(), random(), memory(window), cfg).unwrap()
}

/// What the user of a test knows.
#[derive(Default)]
pub struct Answers<'a> {
    pub key: Option<&'a PrivateKey>,
    pub passwords: Vec<&'a str>,
    /// The passwords may also answer questions.
    pub stored: bool,
    pub answers: Vec<Vec<&'a str>>,
    pub known: Vec<KnownHost>,
    /// Everything that happened and was asked.
    pub story: Vec<String>,
}

impl<'a> Answers<'a> {
    pub fn key(key: &'a PrivateKey) -> Self {
        Self { key: Some(key), ..Default::default() }
    }
}

pub async fn login<R: embedded_io_async::Read, W: embedded_io_async::Write>(
    c: &mut Client<'_, R, W, PcTime>,
    a: &mut Answers<'_>,
) -> Result<(), Error> {
    loop {
        let e = c.next().await?;
        a.story.push(format!("{e:?}"));
        match e {
            Event::HostKey => match c.check_host_key(&a.known)? {
                Verdict::Known => (),
                Verdict::New { .. } => c.trust_new_host()?,
                _ => return Err(Error::HostKey),
            },
            Event::Key => match a.key.take() {
                Some(k) => c.use_key(k)?,
                None => c.skip()?,
            },
            Event::Password if a.passwords.is_empty() => c.skip()?,
            Event::Password => c.use_password(a.passwords.remove(0))?,
            Event::Questions => {
                a.story.push(
                    c.questions(|q| format!("{}|{}|{:?}", q.title(), q.text(), q.prompts().collect::<Vec<_>>()))?,
                );
                if a.stored && !a.passwords.is_empty() && c.wants_only_password() {
                    c.answer(&[a.passwords.remove(0)])?
                } else if a.answers.is_empty() {
                    c.skip()?
                } else {
                    c.answer(&a.answers.remove(0))?
                }
            }
            Event::LoggedIn => return Ok(()),
            _ => (),
        }
    }
}

/// Reads until the end. Returns output, errors and how it ended.
pub async fn read_all(c: &mut C) -> Result<(Vec<u8>, Vec<u8>), Error> {
    let (mut out, mut err) = (vec![], vec![]);
    let mut buf = [0; 5000];
    loop {
        match c.read(&mut buf).await? {
            (0, _) => break,
            (n, Stream::Out) => out.extend(&buf[..n]),
            (n, _) => err.extend(&buf[..n]),
        }
    }
    Ok((out, err))
}

/// Waits for the end of a command.
pub async fn finished(c: &mut C) {
    while c.next().await.unwrap() != Event::Finished {}
}

#[derive(Clone, Copy, Debug)]
pub enum Fault {
    None,
    /// The connection is cut after so many bytes from the server.
    Cut(usize),
    /// Nothing gets through any more, in either direction.
    Freeze(usize),
    /// One bit flips, at this byte from the server.
    FromServer(usize, u8),
    /// One bit flips, at this byte to the server.
    ToServer(usize, u8),
}

/// Stands between client and server, and passes data on in small pieces of changing size.
/// Returns its port, and what the server has sent.
pub async fn network(to: u16, fault: Fault) -> (u16, &'static Mutex<Vec<u8>>) {
    let sent: &Mutex<Vec<u8>> = leak(Mutex::new(vec![]));
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (a, _) = l.accept().await.unwrap();
        let b = TcpStream::connect(("127.0.0.1", to)).await.unwrap();
        let ((mut ar, mut aw), (mut br, mut bw)) = (a.into_split(), b.into_split());
        let up = async {
            let (mut buf, mut at, mut rng) = ([0; 3000], 0, Rng(7));
            loop {
                let max = 1 + rng.next() as usize % buf.len();
                let Ok(n @ 1..) = ar.read(&mut buf[..max]).await else { return };
                if let Fault::ToServer(p, bit) = fault
                    && (at..at + n).contains(&p)
                {
                    buf[p - at] ^= 1 << bit;
                }
                at += n;
                if let Fault::Freeze(p) = fault
                    && sent.lock().unwrap().len() >= p
                {
                    std::future::pending::<()>().await;
                }
                if bw.write_all(&buf[..n]).await.is_err() {
                    return;
                }
            }
        };
        let down = async {
            let (mut buf, mut rng) = ([0; 3000], Rng(9));
            loop {
                let max = 1 + rng.next() as usize % buf.len();
                let Ok(n @ 1..) = br.read(&mut buf[..max]).await else { return };
                let at = {
                    let mut sent = sent.lock().unwrap();
                    sent.extend(&buf[..n]);
                    sent.len() - n
                };
                match fault {
                    Fault::Cut(p) if at + n >= p => return,
                    Fault::Freeze(p) if at + n >= p => std::future::pending().await,
                    Fault::FromServer(p, bit) if (at..at + n).contains(&p) => buf[p - at] ^= 1 << bit,
                    _ => (),
                }
                if aw.write_all(&buf[..n]).await.is_err() {
                    return;
                }
            }
        };
        tokio::select! { _ = up => (), _ = down => () }
    });
    (port, sent)
}

/// Whether byte `at` from the server is padding of a packet from before the encryption starts.
/// The protocol doesn't protect that, and nobody looks at it.
pub fn is_open_padding(sent: &[u8], at: usize) -> bool {
    let mut p = sent.iter().position(|b| *b == b'\n').unwrap() + 1;
    while p + 6 < sent.len() && p <= at {
        let len = u32::from_be_bytes(sent[p..p + 4].try_into().unwrap()) as usize;
        let (padding, kind) = (sent[p + 4] as usize, sent[p + 5]);
        p += 4 + len;
        if (p - padding..p).contains(&at) {
            return true;
        }
        const NEWKEYS: u8 = 21;
        if kind == NEWKEYS {
            break;
        }
    }
    false
}
