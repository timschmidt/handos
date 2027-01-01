//! SFTP: a server that lets everybody in and then answers as it likes. The connection is a real one, encrypted, with
//! the server of `sunset`.
use crate::Target;
use crate::damage::Dice;
use crate::net::{Clock, Numbers};
use embassy_futures::block_on;
use embedded_io_async::{ErrorKind, ErrorType, Read, Write};
use hand_ssh::known::KnownHost;
use hand_ssh::sftp::{Existing, Sftp, SftpError};
use hand_ssh::{Client, Config, Event, Memory};
use std::cell::{Cell, RefCell};
use sunset::{ChanData, ChanHandle, Event as Happens, Runner, ServEvent, Server, SignKey};

pub fn targets() -> Vec<Target> {
    vec![Target {
        name: "ssh-sftp",
        samples: sessions,
        most: 8 << 10,
        words: &[
            b"\xff\xff\xff\xff",
            b"\xff\xff\xff\xff\xff\xff\xff\xff",
            b"\0\0\0\x05\x66\0\0\0",
            b"\0\0\0\x01..",
            b"\0\0\0\x02..",
            b"\x80\0\0\0",
            b"\0\0\0\x18posix-rename@openssh.com\0\0\0\x011",
        ],
        run: sftp,
    }]
}

/// The server and the line to it. It has all day, so it works whenever the client waits for it.
struct Far<'a> {
    run: Runner<'a, Server>,
    key: SignKey,
    channel: Option<ChanHandle>,
    open: bool,
    /// What it will still say in the channel.
    rest: &'a [u8],
}

impl Far<'_> {
    fn work(&mut self) -> Option<()> {
        // Until nothing happens any more.
        for _ in 0..20 {
            match self.run.progress().ok()? {
                Happens::None => break,
                Happens::Serv(e) => match e {
                    ServEvent::Hostkeys(h) => h.hostkeys(&[&self.key]).ok()?,
                    ServEvent::FirstAuth(a) => a.allow().ok()?,
                    ServEvent::OpenSession(o) => self.channel = Some(o.accept().ok()?),
                    ServEvent::SessionSubsystem(s) => {
                        s.succeed().ok()?;
                        self.open = true;
                    }
                    ServEvent::Defunct => return None,
                    _ => {}
                },
                _ => {}
            }
        }
        let c = self.channel.as_ref().filter(|_| self.open)?;
        // What it is asked does not matter: the answers are there already.
        let mut b = [0; 512];
        while self.run.read_channel(c, ChanData::Normal, &mut b).is_ok_and(|n| n > 0) {}
        if !self.run.is_output_pending() && !self.rest.is_empty() {
            let n = self.rest.len().min(1000);
            let sent = self.run.write_channel(c, ChanData::Normal, &self.rest[..n]).ok()?;
            self.rest = &self.rest[sent..];
        }
        Some(())
    }
}

#[derive(Clone, Copy)]
struct End<'f, 'a>(&'f RefCell<Far<'a>>);

impl ErrorType for End<'_, '_> {
    type Error = ErrorKind;
}

impl Read for End<'_, '_> {
    async fn read(&mut self, to: &mut [u8]) -> Result<usize, ErrorKind> {
        let far = &mut *self.0.borrow_mut();
        for _ in 0..50 {
            let n = far.run.output_buf().len().min(to.len());
            if n > 0 {
                to[..n].copy_from_slice(&far.run.output_buf()[..n]);
                far.run.consume_output(n);
                return Ok(n);
            }
            far.work();
        }
        // It has nothing more to say, and hangs up.
        Ok(0)
    }
}

impl Write for End<'_, '_> {
    async fn write(&mut self, b: &[u8]) -> Result<usize, ErrorKind> {
        let far = &mut *self.0.borrow_mut();
        for _ in 0..50 {
            match far.run.input(b) {
                Ok(0) => _ = far.work(),
                Ok(n) => return Ok(n),
                Err(_) => break,
            }
        }
        Err(ErrorKind::ConnectionReset)
    }
    async fn flush(&mut self) -> Result<(), ErrorKind> {
        Ok(())
    }
}

/// The first byte says what the client wants; then come the server's answers, without the version, which is `data`'s
/// too: everything that it says in the channel.
fn sftp(data: &[u8]) {
    _ = talk(data);
}

/// How it ended, if the service began.
fn talk(data: &[u8]) -> Option<Result<(), SftpError>> {
    let (what, says) = data.split_first()?;
    let (mut input, mut output) = (vec![0; 4096], vec![0; 4096]);
    let mut far_dice = Numbers(Dice::new(6));
    let mut run = Runner::new_server(&mut input, &mut output);
    run.set_random(&mut far_dice);
    let key = SignKey::Ed25519(sunset::ed25519_dalek::SigningKey::from_bytes(&[3; 32]));
    let far = RefCell::new(Far { run, key, channel: None, open: false, rest: says });
    let clock = Clock(Cell::new(0));
    let (mut input, mut output, mut window) = (vec![0; 8192], vec![0; 4096], vec![0; 4096]);
    let memory = Memory { input: &mut input, output: &mut output, window: &mut window };
    let mut random = Numbers(Dice::new(5));
    let cfg = Config::new("a.example", 22, "me");
    let mut c = Client::new((End(&far), End(&far)), &clock, &mut random, memory, cfg).expect("buffers");
    block_on(async {
        loop {
            match c.next().await.expect("a login") {
                Event::HostKey => {
                    _ = c.check_host_key([] as [KnownHost; 0]);
                    c.trust_new_host().expect("a new one");
                }
                Event::LoggedIn => break,
                _ => {}
            }
        }
        let mut s = Sftp::start(&mut c).await.ok()?;
        let r = ask(&mut s, *what, says).await;
        assert!(!s.message().contains(char::is_control));
        _ = s.end();
        Some(r)
    })
}

async fn ask<R: Read, W: Write, T: hand_ssh::Time>(
    s: &mut Sftp<'_, '_, R, W, T>,
    what: u8,
    says: &[u8],
) -> Result<(), SftpError> {
    let mut b = [0; 700];
    match what % 6 {
        0 => {
            if let Ok(home) = s.real_path::<64>(".").await {
                assert!(home.is_empty() || says.windows(home.len()).any(|w| w == home.as_bytes()), "{home}");
            }
            _ = s.stat("/a").await.map(|a| format!("{a}"));
        }
        1 => {
            let mut l = s.list("/").await?;
            let mut n = 0;
            while let Some(e) = l.next().await? {
                let name = e.name.as_str();
                let bad = |c: char| c.is_control() || c == '/' || c == '\\';
                assert!(!name.contains(bad) && (!e.usable || !["", ".", ".."].contains(&name)), "{name:?}");
                _ = (format!("{}", e.attributes), e.attributes.is_dir(), e.attributes.is_link());
                n += 1;
            }
            assert!(n <= says.len() / 12);
            l.close().await?;
        }
        2 => {
            let from = u64::from(what / 6) * 100;
            let mut f = s.get("/a", from).await?;
            let mut all = 0;
            loop {
                let n = f.read(&mut b).await?;
                all += n as u64;
                assert!(f.position() == from + all && all <= says.len() as u64);
                if n == 0 {
                    break;
                }
            }
            f.close().await?;
        }
        3 | 4 => {
            let how = if what.is_multiple_of(2) { Existing::Continue } else { Existing::Replace };
            let mut f = s.put("/a", how).await?;
            for _ in 0..8 {
                f.write_all(&b).await?;
                assert!(f.confirmed() <= f.position());
            }
            f.finish().await?;
            s.rename("/a", "/b", true).await?;
        }
        _ => {
            let end = if what / 6 == 1 { u64::MAX } else { 5 };
            _ = s.same_tail("/a", end, b"world").await?;
            s.make_dir("/d").await?;
            s.remove("/a").await?;
            s.remove_dir("/d").await?;
        }
    }
    Ok(())
}

fn sessions() -> Vec<Vec<u8>> {
    let s = |b: &[u8]| [&(b.len() as u32).to_be_bytes()[..], b].concat();
    let n = |v: u32| v.to_be_bytes().to_vec();
    // A message of a kind, with the number of the request.
    let m = |kind: u8, id: u32, body: &[u8]| s(&[&[kind][..], &id.to_be_bytes(), body].concat());
    let status = |id, code: u32| m(101, id, &[n(code), s(b"Text"), s(b"en")].concat());
    let attributes =
        |size: u64| [n(0xd), size.to_be_bytes().into(), n(0o100_644), n(1_700_000_000), n(1_800_000_000)].concat();
    let version =
        s(&[vec![2], n(3), s(b"posix-rename@openssh.com"), s(b"1"), s(b"fsync@openssh.com"), s(b"1")].concat());
    let name = |f: &[u8]| [s(f), s(b"-rw-r--r-- 1 me me"), attributes(5)].concat();
    let session = |what: u8, all: &[Vec<u8>]| [&[what][..], &version, &all.concat()].concat();
    // Each operation that opens a file gets a handle and what the file is.
    let open = |id, size| [m(102, id, &s(b"h1")), m(105, id + 1, &attributes(size))].concat();
    vec![
        session(0, &[m(104, 1, &[n(1), name(b"/home/me")].concat()), m(105, 2, &attributes(7))]),
        session(0, &[status(1, 2), status(2, 3)]),
        session(
            1,
            &[
                m(102, 1, &s(b"h1")),
                m(104, 2, &[n(3), name(b"."), name(b"a file.txt"), name(b"M\xe4rz")].concat()),
                m(104, 3, &[n(1), name(b"../../x")].concat()),
                status(4, 1),
                status(5, 0),
            ],
        ),
        session(2, &[open(1, 9), m(103, 3, &s(b"some text")), status(4, 1), status(5, 0)]),
        session(2, &[open(1, 9000), m(103, 3, &s(&[7; 2048])), m(103, 4, &s(&[8; 100])), m(103, 5, &s(&[9; 2048]))]),
        session(3, &[open(1, 0), (3..30).map(|i| status(i, 0)).collect::<Vec<_>>().concat()]),
        session(4, &[open(1, 1234), (3..30).map(|i| status(i, 0)).collect::<Vec<_>>().concat()]),
        session(4, &[open(1, u64::MAX - 1000), (3..30).map(|i| status(i, 0)).collect::<Vec<_>>().concat()]),
        session(5, &[open(1, 5), m(103, 3, &s(b"world")), status(4, 0), status(5, 0), status(6, 0), status(7, 4)]),
        session(11, &[open(1, 5), m(103, 3, &s(b"world, and more"))]),
    ]
}

/// Without damage they come to their ends, so the cases get as far as that too.
#[test]
fn the_samples_are_sound() {
    let ends: Vec<_> = sessions().iter().map(|s| talk(s).expect("a service")).collect();
    let whole: Vec<bool> = ends.iter().map(Result::is_ok).collect();
    // One is broken off, one goes on behind the last number that there is, and the last one says no.
    assert_eq!(whole, [true, true, true, true, false, true, true, false, false, false], "{ends:?}");
}
