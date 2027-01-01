//! Real SSH connections for the terminal, for whoever asks for them.

use crate::machine::{Outside, Real, random};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embedded_io_adapters::tokio_1::FromTokio;
use hand_apps::services::SESSIONS;
use hand_ssh::{Random, RandomError, Time};
use hand_system::far;
use hand_system::remote::Wish;
use hand_system::ssh::{Buffers, Dial, Line, both, run};
use hand_system::wire::{Wire, carry};
use std::pin::Pin;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::net::tcp::{ReadHalf, WriteHalf};
use tokio::runtime::{Builder, Runtime};

/// How long an address may be silent before it counts as out of reach.
const REACH: Duration = Duration::from_secs(15);

struct PcTime(Instant);

impl Time for PcTime {
    fn now(&self) -> u64 {
        self.0.elapsed().as_millis() as u64
    }
    async fn sleep(&self, ms: u64) {
        tokio::time::sleep(Duration::from_millis(ms)).await;
    }
}

#[derive(Clone, Copy)]
struct PcRandom;

impl Random for PcRandom {
    fn fill(&mut self, buf: &mut [u8]) -> Result<(), RandomError> {
        random(buf);
        Ok(())
    }
}

/// Holds the one connection that there is.
#[derive(Default)]
struct PcDial(Option<TcpStream>);

impl Dial for PcDial {
    type Reader<'a> = FromTokio<ReadHalf<'a>>;
    type Writer<'a> = FromTokio<WriteHalf<'a>>;
    async fn dial(&mut self, address: &str, port: u16) -> Option<(Self::Reader<'_>, Self::Writer<'_>)> {
        self.0 = None;
        let s = tokio::time::timeout(REACH, TcpStream::connect((address, port))).await.ok()?.ok()?;
        s.set_nodelay(true).ok()?;
        let (r, w) = self.0.insert(s).split();
        Some((FromTokio::new(r), FromTokio::new(w)))
    }
    async fn find(&mut self, name: &str) -> Option<[u8; 4]> {
        let mut all = tokio::time::timeout(REACH, tokio::net::lookup_host((name, 0))).await.ok()?.ok()?;
        all.find_map(|a| if let std::net::IpAddr::V4(a) = a.ip() { Some(a.octets()) } else { None })
    }
    fn close(&mut self) {
        self.0 = None;
    }
}

/// The two tasks that have threads of their own on the device, one for SSH and
/// one with the sockets. Here they go on whenever the simulator has nothing
/// else to do.
pub struct Carrier {
    pub lines: [&'static Line<NoopRawMutex>; SESSIONS],
    files: &'static far::Line,
    /// There is a network, as far as the device knows.
    pub online: bool,
    runtime: Runtime,
    task: Pin<Box<dyn Future<Output = ()>>>,
}

impl Carrier {
    /// # Errors
    /// If the PC gives no network to this program.
    pub fn new() -> std::io::Result<Self> {
        let runtime = Builder::new_current_thread().enable_all().build()?;
        // One for the whole run of the program.
        let lines: [&'static Line<NoopRawMutex>; SESSIONS] = [(); SESSIONS].map(|()| &*Box::leak(Box::default()));
        let files: &'static far::Line = Box::leak(Box::default());
        let one = move |line| async move {
            let (time, mut buffers) = (PcTime(Instant::now()), Box::new(Buffers::NEW));
            let (wire, mut sockets) = (Box::new(Wire::<NoopRawMutex>::new()), PcDial::default());
            let (mut dial, mut dice) = (wire.far(), [PcRandom; 2]);
            let ssh = run(line, files, &mut dial, &time, both(&mut dice), &mut buffers, &hand_apps::strings::EN);
            embassy_futures::join::join(ssh, carry(&wire, &mut sockets)).await;
        };
        let task = Box::pin(async move { _ = embassy_futures::join::join_array(lines.map(one)).await });
        Ok(Self { lines, files, online: true, runtime, task })
    }

    /// The terminal wants something else.
    pub fn close(&self) {
        self.lines.iter().for_each(|l| l.wish(Wish::Close));
    }

    /// Where the connection keeps everything between two steps, but for its
    /// buffers, and the first line: for a test that looks for what stays there.
    #[must_use]
    pub fn places(&self) -> [std::ops::Range<usize>; 2] {
        fn place<T: ?Sized>(t: &T) -> std::ops::Range<usize> {
            let start = std::ptr::from_ref(t).cast::<u8>().addr();
            start..start + size_of_val(t)
        }
        [place(&*self.task), place(self.lines[0])]
    }

    /// Session `k` is for something else now.
    pub fn hang_up(&self, k: usize) {
        self.lines[k].wish(Wish::Close);
    }

    /// Lets the connection work for a millisecond, and brings everything both
    /// ways. True if there is something new to see.
    pub fn carry(&mut self, sys: &mut Real<impl Outside>) -> bool {
        sys.console.set_files(self.files);
        let mut news = sys.exchange(&self.lines, self.online, true);
        let task = &mut self.task;
        self.runtime.block_on(async { _ = tokio::time::timeout(Duration::from_millis(1), task).await });
        news |= sys.exchange(&self.lines, self.online, true);
        news
    }
}
