//! Real downloads of maps, and `http` for programs, for whoever asks for
//! them.

use crate::card::Card;
use crate::machine::{Outside, Real, keep, random};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embedded_io_adapters::tokio_1::FromTokio;
use embedded_nal_async::{AddrType, Dns, TcpConnect};
use hand_fs::Volume;
use hand_fs::host::block_on;
use hand_net::http::{Buffers, Client};
use hand_net::pick::Memory;
use hand_net::tls::{Clock, Crypto, Entropy, Tls};
use hand_system::Work;
use hand_system::fetch::{Desk, Line, run};
use hand_system::map::{Easel, Painter};
use std::cell::RefCell;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::time::{Duration, SystemTime};
use tokio::net::TcpStream;
use tokio::runtime::{Builder, Runtime};

struct PcRandom;

impl Entropy for PcRandom {
    fn fill(&self, out: &mut [u8]) -> Result<(), hand_vault::NoRandom> {
        random(out);
        Ok(())
    }
}

/// Certificates belong to the real day, whatever the simulator's is.
struct PcClock;

impl Clock for PcClock {
    fn unix(&self) -> Option<u64> {
        SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).ok().map(|t| t.as_secs())
    }
}

static CRYPTO: Crypto = Crypto::new(&PcRandom);
static CLOCK: PcClock = PcClock;

struct PcNet;

impl TcpConnect for PcNet {
    type Error = std::io::Error;
    type Connection<'a> = FromTokio<TcpStream>;

    async fn connect<'a>(&'a self, to: SocketAddr) -> std::io::Result<Self::Connection<'a>> {
        let s = TcpStream::connect(to).await?;
        s.set_nodelay(true)?;
        Ok(FromTokio::new(s))
    }
}

impl Dns for PcNet {
    type Error = std::io::Error;

    async fn get_host_by_name(&self, host: &str, _: AddrType) -> std::io::Result<IpAddr> {
        // Always this PC, by RFC 6761.
        if host == "localhost" || host.ends_with(".localhost") {
            return Ok(Ipv4Addr::LOCALHOST.into());
        }
        let first = tokio::net::lookup_host((host, 0)).await?.next();
        first.map(|a| a.ip()).ok_or_else(|| std::io::ErrorKind::NotFound.into())
    }
    async fn get_host_by_address(&self, _: IpAddr, _: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

/// How often the card and the network take turns in one go.
const TURNS: usize = 200;

/// The task that is one of its own on the device. Here it goes on whenever
/// the simulator has nothing else to do.
pub struct Fetcher {
    line: &'static Line<NoopRawMutex>,
    desk: Desk,
    runtime: Runtime,
    task: Pin<Box<dyn Future<Output = ()>>>,
}

/// The certificates (DER) in a file of either kind: DER itself, or PEM with one
/// or more.
///
/// # Errors
/// There is none in it.
pub fn certificates(file: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let none = || "there is no certificate in it".to_string();
    let Some(text) = std::str::from_utf8(file).ok().filter(|t| t.contains(BEGIN)) else {
        // Every certificate is a sequence.
        return if file.first() == Some(&0x30) { Ok(vec![file.to_vec()]) } else { Err(none()) };
    };
    let one = |part: &str| {
        let (body, _) = part.split_once(END)?;
        let (mut out, mut bits, mut n) = (Vec::new(), 0_u32, 0);
        for c in body.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
            let v = match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return None,
            };
            (bits, n) = (bits << 6 | u32::from(v), n + 6);
            if n >= 8 {
                n -= 8;
                out.push((bits >> n) as u8);
            }
        }
        Some(out)
    };
    text.split(BEGIN).skip(1).map(|p| one(p).ok_or_else(|| "a certificate in it is damaged".to_string())).collect()
}

impl Fetcher {
    /// `roots` are certificates (DER) that count like the usual ones.
    ///
    /// # Errors
    /// A sentence about what is missing.
    pub fn new(roots: &[&[u8]]) -> Result<Self, String> {
        let runtime = Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
        let tls = Tls::new(&CRYPTO, &CLOCK, roots).map_err(|e| format!("no certificates: {e}"))?;
        // Each once for the whole run of the program.
        let line: &'static Line<NoopRawMutex> = Box::leak(Box::default());
        let room: &'static RefCell<Memory> = keep(|| RefCell::new(Memory::new()))?;
        let task = Box::pin(async move {
            let mut buffers = Box::new(Buffers::new());
            let mut client = Client::new(&PcNet, &PcNet, &tls, &mut buffers);
            run(line, &mut client, || room.try_borrow_mut().ok()).await;
        });
        Ok(Self { line, desk: Desk::new(), runtime, task })
    }

    /// The card goes: what is open is closed.
    pub fn leave(&mut self, card: &mut Volume<'static, Card>) {
        block_on(self.desk.leave(card));
    }

    /// Makes black and white of the picture of a map that came.
    pub fn develop(&self, painter: &Painter, easel: &mut Easel) -> bool {
        block_on(painter.develop(easel, self.line))
    }

    /// The card in the slot is another one.
    pub fn new_card(&mut self) {
        self.desk.close();
    }

    /// Lets the task work, and does its work on the card. True if there is
    /// something new to see.
    pub fn carry(&mut self, sys: &mut Real<impl Outside>, mut card: Option<&mut Volume<'static, Card>>) -> bool {
        let mut news = false;
        for _ in 0..TURNS {
            news |= sys.exchange_net(self.line, true);
            let task = &mut self.task;
            self.runtime.block_on(async { _ = tokio::time::timeout(Duration::from_millis(1), task).await });
            let done = card.as_mut().map(|c| block_on(sys.serve_net(self.line, &mut self.desk, c)));
            match done {
                None | Some(Work::Idle) => break,
                Some(w) => news |= w == Work::Changed,
            }
        }
        news | sys.exchange_net(self.line, true)
    }
}
