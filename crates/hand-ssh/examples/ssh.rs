//! A plain SSH client for a PC, to try the crate by hand:
//!
//! ```text
//! cargo run -p hand-ssh --example ssh -- [-p PORT] [-i KEY] [-J USER@HOST[:PORT]] USER@HOST [COMMAND]
//! cargo run -p hand-ssh --example ssh -- keygen FILE
//! ```
//!
//! Known hosts are kept in `hand-ssh-hosts` in the current directory, or the file named by
//! `HAND_SSH_HOSTS`. Your own `~/.ssh` is not touched, and keys are only read if named with `-i`.

use embedded_io_adapters::tokio_1::FromTokio;
use embedded_io_async::{Read, Write};
use hand_ssh::key::{KeyError, PrivateKey};
use hand_ssh::known::{KnownHost, Verdict};
use hand_ssh::link::Link;
use hand_ssh::{Client, Config, Error, Event, Exit, Memory, Open, Random, Stream, Terminal, Time};
use std::io::{BufRead, Read as _, Write as _};
use std::process::{Command, Stdio};
use tokio::io::AsyncReadExt;
use tokio::signal::unix::{SignalKind, signal};

type Failure = Box<dyn std::error::Error>;

struct PcTime(std::time::Instant);

impl Time for PcTime {
    fn now(&self) -> u64 {
        self.0.elapsed().as_millis() as u64
    }

    async fn sleep(&self, ms: u64) {
        tokio::time::sleep(std::time::Duration::from_millis(ms)).await
    }
}

struct PcRandom;

impl Random for PcRandom {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), hand_ssh::RandomError> {
        let file = std::fs::File::open("/dev/urandom");
        file.and_then(|mut f| f.read_exact(buf)).map_err(|_| hand_ssh::random_failed())
    }
}

/// Puts the terminal back as it was.
struct Raw(String);

impl Raw {
    fn new() -> Option<Self> {
        let old = stty(&["-g"])?;
        stty(&["raw", "-echo"])?;
        Some(Self(old.trim().into()))
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        stty(&[&self.0]);
    }
}

fn stty(args: &[&str]) -> Option<String> {
    let out = Command::new("stty").args(args).stdin(Stdio::inherit()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into())
}

fn size() -> (u16, u16) {
    let s = stty(&["size"]).unwrap_or_default();
    let mut n = s.split_whitespace().filter_map(|w| w.parse().ok());
    let rows = n.next().filter(|n| *n > 0).unwrap_or(24);
    (n.next().filter(|n| *n > 0).unwrap_or(80), rows)
}

fn ask(prompt: &str, echo: bool) -> std::io::Result<String> {
    eprint!("{prompt}");
    std::io::stderr().flush()?;
    if !echo {
        stty(&["-echo"]);
    }
    let mut line = String::new();
    let r = std::io::stdin().lock().read_line(&mut line);
    if !echo {
        stty(&["echo"]);
        eprintln!();
    }
    r?;
    Ok(line.trim_end_matches(['\r', '\n']).into())
}

fn hosts_file() -> String {
    std::env::var("HAND_SSH_HOSTS").unwrap_or("hand-ssh-hosts".into())
}

fn read_hosts() -> Vec<KnownHost> {
    let text = std::fs::read_to_string(hosts_file()).unwrap_or_default();
    text.lines().filter_map(|l| KnownHost::from_line(l).ok()).collect()
}

fn read_key(path: &str) -> Result<PrivateKey, Failure> {
    let text = std::fs::read_to_string(path)?;
    match PrivateKey::from_openssh(&text, None) {
        Err(KeyError::NeedsPassphrase) => {
            let p = ask(&format!("Passphrase for {path}: "), false)?;
            PrivateKey::from_openssh(&text, Some(&p))
        }
        r => r,
    }
    .map_err(|e| format!("{path}: {e:?}").into())
}

/// Everything up to the login.
async fn login<R: Read, W: Write>(
    c: &mut Client<'_, R, W, PcTime>,
    cfg: Config<'_>,
    key: Option<&PrivateKey>,
) -> Result<(), Failure> {
    let mut key = key;
    loop {
        match c.next().await? {
            Event::HostKey => {
                let verdict = c.check_host_key(read_hosts())?;
                let shown = c.host_key().ok_or("no key")?.fingerprint();
                match verdict {
                    Verdict::Known => (),
                    Verdict::New { other_type } => {
                        eprintln!("First contact with {}. Its key is\n  ED25519 {shown}", cfg.host);
                        if other_type {
                            eprintln!("Other types of keys are known for this host.");
                        }
                        if ask("Is that right? (yes/no) ", true)? != "yes" {
                            return Err("not trusted".into());
                        }
                        c.trust_new_host()?;
                    }
                    Verdict::Changed { was } => {
                        eprintln!("THE KEY OF {} HAS CHANGED.\nIt was {was}\nand is  {shown}", cfg.host);
                        eprintln!("Somebody may be reading along. To go on, type the new key.");
                        if ask("New key: ", true)? != shown.to_string() {
                            return Err("host key changed".into());
                        }
                        c.replace_host_key(&shown)?;
                    }
                    Verdict::Revoked => return Err("this host key is revoked".into()),
                }
            }
            Event::RememberHost => {
                let new = c.known_host().ok_or("no key")?;
                let old = std::fs::read_to_string(hosts_file()).unwrap_or_default();
                let mut text = String::new();
                for l in old.lines() {
                    let replaced =
                        KnownHost::from_line(l).is_ok_and(|k| k.key().is_some() && k.is_for(cfg.host, cfg.port));
                    if !replaced {
                        text += l;
                        text += "\n";
                    }
                }
                new.write_line(&mut text)?;
                std::fs::write(hosts_file(), text + "\n")?;
            }
            Event::Key => match key.take() {
                Some(k) => c.use_key(k)?,
                None => c.skip()?,
            },
            Event::Password => c.use_password(&ask(&format!("Password of {}@{}: ", cfg.user, cfg.host), false)?)?,
            Event::Questions => {
                let (text, prompts) = c.questions(|q| {
                    let p: Vec<(String, bool)> = q.prompts().map(|(t, e)| (t.into(), e)).collect();
                    (format!("{}\n{}", q.title(), q.text()), p)
                })?;
                eprintln!("{}", text.trim());
                let answers = prompts.iter().map(|(t, e)| ask(t, *e)).collect::<Result<Vec<_>, _>>()?;
                c.answer(&answers.iter().map(|a| a.as_str()).collect::<Vec<_>>())?;
            }
            Event::Data => copy_out(c)?,
            Event::LoggedIn => return Ok(()),
            _ => (),
        }
    }
}

fn copy_out<R: Read, W: Write>(c: &mut Client<'_, R, W, PcTime>) -> std::io::Result<()> {
    let mut buf = [0; 4096];
    loop {
        match c.try_read(&mut buf) {
            (0, _) => return std::io::stdout().flush(),
            (n, Stream::Out) => std::io::stdout().write_all(&buf[..n])?,
            (n, _) => std::io::stderr().write_all(&buf[..n])?,
        }
    }
}

/// Runs a shell or a command until it ends.
async fn session<R: Read, W: Write>(c: &mut Client<'_, R, W, PcTime>, command: Option<&str>) -> Result<u8, Failure> {
    let term = std::env::var("TERM").unwrap_or("xterm".into());
    let (columns, rows) = size();
    let _raw = match command {
        Some(cmd) => {
            c.open(Open::Command(cmd)).await?;
            None
        }
        None => {
            c.open(Open::Shell(Terminal { term: &term, columns, rows, erase: 0x7f })).await?;
            Raw::new()
        }
    };
    let mut resized = signal(SignalKind::window_change())?;
    let mut stdin = tokio::io::stdin();
    let (mut buf, mut at, mut len) = ([0; 4096], 0, 0);
    let mut input = true;
    loop {
        if at < len {
            at += c.try_write(&buf[at..len])?;
        }
        tokio::select! {
            e = c.next() => match e? {
                Event::Data => copy_out(c)?,
                Event::Finished => break,
                _ => (),
            },
            _ = resized.recv() => {
                let (columns, rows) = size();
                c.resize(columns, rows);
            }
            n = stdin.read(&mut buf), if input && at == len => match n? {
                0 => {
                    input = false;
                    c.finish_input();
                }
                n => (at, len) = (0, n),
            },
        }
    }
    copy_out(c)?;
    Ok(match c.exit() {
        Some(Exit::Status(s)) => *s as u8,
        Some(Exit::Signal(s)) => {
            eprintln!("Ended by SIG{s}");
            255
        }
        None => 255,
    })
}

fn target(s: &str) -> Option<(&str, &str, Option<u16>)> {
    let (user, host) = s.rsplit_once('@')?;
    Some(match host.rsplit_once(':').and_then(|(h, p)| Some((h, p.parse().ok()?))) {
        Some((h, p)) => (user, h, Some(p)),
        None => (user, host, None),
    })
}

const USAGE: &str = "ssh [-p PORT] [-i KEY] [-J USER@HOST[:PORT]] USER@HOST [COMMAND]\nssh keygen FILE";

async fn run() -> Result<u8, Failure> {
    let mut args = std::env::args().skip(1).peekable();
    let (mut port, mut key, mut jump) = (22, None, None);
    while let Some(a) = args.next_if(|a| a.starts_with('-')) {
        let v = args.next().ok_or(USAGE)?;
        match a.as_str() {
            "-p" => port = v.parse()?,
            "-i" => key = Some(read_key(&v)?),
            "-J" => jump = Some(v),
            _ => return Err(USAGE.into()),
        }
    }
    let to = args.next().ok_or(USAGE)?;
    let rest: Vec<String> = args.collect();
    if to == "keygen" {
        return keygen(rest.first().ok_or(USAGE)?);
    }
    let command = (!rest.is_empty()).then(|| rest.join(" "));
    let (user, host, p) = target(&to).ok_or(USAGE)?;
    let cfg = Config::new(host, p.unwrap_or(port), user);

    let (mut rng, mut rng2) = (PcRandom, PcRandom);
    let time = || PcTime(std::time::Instant::now());
    let mut b = [vec![0; 9000], vec![0; 4096], vec![0; 32768], vec![0; 9000], vec![0; 4096], vec![0; 32768]];
    let [i1, o1, w1, i2, o2, w2] = &mut b;
    let memory = Memory { input: i1, output: o1, window: w1 };

    let Some(jump) = jump else {
        let mut s = tokio::net::TcpStream::connect((host, cfg.port)).await?;
        s.set_nodelay(true)?;
        let (r, w) = s.split();
        let mut c = Client::new((FromTokio::new(r), FromTokio::new(w)), time(), &mut rng, memory, cfg)?;
        let code = whole(&mut c, cfg, key.as_ref(), command.as_deref()).await?;
        c.close().await;
        return Ok(code);
    };

    let (juser, jhost, jport) = target(&jump).ok_or(USAGE)?;
    let jcfg = Config::new(jhost, jport.unwrap_or(22), juser);
    let mut s = tokio::net::TcpStream::connect((jhost, jcfg.port)).await?;
    s.set_nodelay(true)?;
    let (r, w) = s.split();
    let mut outer = Client::new((FromTokio::new(r), FromTokio::new(w)), time(), &mut rng, memory, jcfg)?;
    login(&mut outer, jcfg, key.as_ref()).await.map_err(|e| explain(&outer, e))?;
    outer.open(Open::Tunnel { host, port: cfg.port }).await.map_err(|e| explain(&outer, e.into()))?;
    let link = Link::<512>::new();
    let memory = Memory { input: i2, output: o2, window: w2 };
    let mut inner = Client::new(link.ends(), time(), &mut rng2, memory, cfg)?;
    let work = async {
        let code = whole(&mut inner, cfg, key.as_ref(), command.as_deref()).await;
        inner.close().await;
        code
    };
    tokio::pin!(work);
    let relay = link.relay(&mut outer);
    let code = {
        tokio::pin!(relay);
        tokio::select! {
            code = &mut work => code,
            // The inner client notices, and says what became of it
            _ = &mut relay => work.await,
        }
    };
    outer.close().await;
    code
}

/// Adds what the server had to say.
fn explain<R: Read, W: Write>(c: &Client<'_, R, W, PcTime>, e: Failure) -> Failure {
    if c.last_words().is_empty() { e } else { format!("{e} ({})", c.last_words()).into() }
}

async fn whole<R: Read, W: Write>(
    c: &mut Client<'_, R, W, PcTime>,
    cfg: Config<'_>,
    key: Option<&PrivateKey>,
    command: Option<&str>,
) -> Result<u8, Failure> {
    let r = match login(c, cfg, key).await {
        Ok(()) => session(c, command).await,
        Err(e) => Err(e),
    };
    if matches!(r.as_ref().map_err(|e| e.downcast_ref()), Err(Some(Error::Disconnected(_)))) {
        copy_out(c)?;
    }
    r.map_err(|e| explain(c, e))
}

fn keygen(path: &str) -> Result<u8, Failure> {
    use std::os::unix::fs::OpenOptionsExt;
    let comment = "hand-ssh";
    let key = PrivateKey::generate(&mut PcRandom, comment).map_err(|e| format!("{e:?}"))?;
    let p = ask("Passphrase (empty for none): ", false)?;
    let text = key.to_openssh(Some(&p), &mut PcRandom).map_err(|e| format!("{e:?}"))?;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    f.write_all(text.as_bytes())?;
    let mut line = String::new();
    key.write_public(&mut line)?;
    std::fs::write(format!("{path}.pub"), format!("{line}\n"))?;
    println!("{line}\n{}", key.public().fingerprint());
    Ok(0)
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let code = run().await.unwrap_or_else(|e| {
        eprintln!("{e}");
        255
    });
    // Reading from the terminal can't be interrupted
    std::process::exit(code.into())
}
