//! Files from a computer onto the card, in the network's thread, whose stack is
//! large.
//!
//! [`desk`] is what a session with a paired computer uses. [`ask`] is `put PATH
//! SIZE` on the bench, before there is a pairing, and not in a release:
//! [`hand_system::put`] says what goes over the port, and `tools/bench.py put`
//! is the other end.
use crate::{card, memory};
use core::sync::atomic::Ordering;
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex as Cs, once_lock::OnceLock};
use hand_fs::Volume;
use hand_system::{
    incoming::Desk,
    put::{Cards, Failed, Memory},
};

#[cfg(not(feature = "release"))]
pub use bench::ask;

static DESK: OnceLock<&'static Desk> = OnceLock::new();

/// For the session. Once, when there are services.
pub fn desk() -> &'static Desk {
    let desk: &'static Desk = memory::place(Desk::new);
    _ = DESK.init(desk);
    desk
}

/// Nobody may drop this in the middle of a write: it is a task.
pub async fn run() {
    let sessions = async {
        let desk = *DESK.get().await;
        desk.keep(|| Lent(None), memory::place(Memory::new)).await
    };
    #[cfg(not(feature = "release"))]
    embassy_futures::join::join(sessions, bench::serve()).await;
    #[cfg(feature = "release")]
    sessions.await
}

/// The card, as long as it is the same one: its number.
struct Lent(Option<u32>);

impl Cards for Lent {
    type Device = card::Far;

    async fn with<T>(
        &mut self,
        f: impl AsyncFnOnce(&mut Volume<'_, card::Far>) -> Result<T, Failed>,
    ) -> Result<T, Failed> {
        card::give_way().await;
        let mut files = card::FILES.lock().await;
        let now = card::MOUNTED.load(Ordering::Relaxed);
        if *self.0.get_or_insert(now) != now {
            return Err(Failed::NoCard);
        }
        f(files.as_mut().ok_or(Failed::NoCard)?).await
    }
}

#[cfg(not(feature = "release"))]
mod bench {
    use super::{Cs, Lent};
    use crate::{memory, port};
    use embassy_sync::signal::Signal;
    use embassy_time::{Duration, Instant};
    use hand_system::put::{Failed, Memory, Put};

    type Name = heapless::String<{ hand_system::port::LINE }>;
    static ASKED: Signal<Cs, (Name, u64)> = Signal::new();

    /// The computer begins at once, or not at all.
    const BEGINS: Duration = Duration::from_secs(10);

    /// What stands behind the command. False if it is no path and size.
    pub fn ask(words: &str) -> bool {
        let Some((path, size)) = words.trim().rsplit_once(' ') else { return false };
        let (Ok(path), Ok(size)) = (path.trim().try_into(), size.parse()) else { return false };
        ASKED.signal((path, size));
        true
    }

    pub async fn serve() {
        let memory = memory::place(Memory::new);
        loop {
            let (path, size) = ASKED.wait().await;
            let mut cards = Lent(None);
            let put = match Put::begin(&mut cards, &path, size, memory).await {
                Ok(p) => p,
                Err(e) => {
                    println!("hand_error put {e:?}");
                    continue;
                }
            };
            println!("hand_put ready");
            let Some(mut line) = port::other(BEGINS).await else {
                put.stop(&mut cards).await;
                println!("hand_error put {:?}", Failed::Line);
                continue;
            };
            let start = Instant::now();
            let done = put.run(&mut cards, &mut line, memory).await;
            drop(line);
            let ms = start.elapsed().as_millis();
            // The port is the console's again.
            port::quiet().await;
            println!("hand_put {done:?} bytes={size} ms={ms}");
        }
    }
}
