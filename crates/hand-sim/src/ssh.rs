//! Real SSH connections for the terminal, for whoever asks for them.

use crate::machine::{Real, random};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embedded_io_adapters::tokio_1::FromTokio;
use hand_ssh::{Random, RandomError, Time};
use hand_system::ssh::{Buffers, Dial, Line, run};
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
}

/// The task that is one of its own on the device. Here it goes on whenever
/// the simulator has nothing else to do.
pub struct Carrier {
    pub line: &'static Line<NoopRawMutex>,
    runtime: Runtime,
    task: Pin<Box<dyn Future<Output = ()>>>,
}

impl Carrier {
    /// # Errors
    /// If the PC gives no network to this program.
    pub fn new() -> std::io::Result<Self> {
        let runtime = Builder::new_current_thread().enable_all().build()?;
        // One for the whole run of the program.
        let line: &'static Line<NoopRawMutex> = Box::leak(Box::default());
        let task = Box::pin(async move {
            let (mut dial, time, mut buffers) = (PcDial::default(), PcTime(Instant::now()), Box::new(Buffers::NEW));
            run(line, &mut dial, &time, &mut PcRandom, &mut buffers, &hand_apps::strings::EN).await;
        });
        Ok(Self { line, runtime, task })
    }

    /// Lets the connection work for a millisecond, and brings everything both
    /// ways. True if there is something new to see.
    pub fn carry(&mut self, sys: &mut Real) -> bool {
        let mut news = sys.exchange(self.line);
        let task = &mut self.task;
        self.runtime.block_on(async { _ = tokio::time::timeout(Duration::from_millis(1), task).await });
        news |= sys.exchange(self.line);
        news
    }
}
