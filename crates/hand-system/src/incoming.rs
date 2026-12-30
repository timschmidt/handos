//! Files from a paired computer, onto the card.
//!
//! The session ([`crate::sync`]) runs in the thread of the interface and may be
//! dropped at any time: when the cable is pulled, for example. Nobody may drop
//! work on a file system in the middle. So the session only passes on what is
//! to be done, one thing at a time, and [`Desk::keep`] does it: a task that is
//! never dropped, in a thread with a large stack.
//!
//! As with [`crate::put`], a file is made in a folder of the system's own and
//! moved to its place when all of it is there. Nothing is ever replaced.

use crate::folder::{Path, below};
use crate::put::{Cards, Failed, Memory, PIECE, Put, split};
use core::cell::Cell;
use embassy_sync::blocking_mutex::{Mutex as Blocking, raw::CriticalSectionRawMutex as Cs};
use embassy_sync::mutex::Mutex;
use embassy_sync::signal::Signal;
use hand_sync::Reason;

/// Where files are made. Not that of the bench, which empties its own.
pub const FOLDER: &str = "/.handos/incoming";

/// What the session wants. Names and pieces lie in [`Desk::given`].
#[derive(Clone, Copy)]
enum Wish {
    /// Could so many bytes come into this folder?
    Look(u64),
    /// A file of this name in that folder, and its size.
    Begin(u64),
    Piece,
    Finish,
    /// The file that is on its way will not come.
    Forget,
}

struct Given {
    bytes: [u8; PIECE],
    len: usize,
}

/// Between the session and the card. It may lie in PSRAM.
pub struct Desk {
    given: Mutex<Cs, Given>,
    /// With its number, so that nobody takes the answer to another one.
    wish: Signal<Cs, (u32, Wish)>,
    done: Signal<Cs, (u32, Result<(), Failed>)>,
    number: Blocking<Cs, Cell<u32>>,
}

impl Default for Desk {
    fn default() -> Self {
        Self::new()
    }
}

/// What the computer hears of it.
fn reason(f: Failed) -> Reason {
    match f {
        Failed::NoCard => Reason::NoCard,
        Failed::Card => Reason::Card,
        Failed::Full => Reason::CardFull,
        Failed::Exists => Reason::Exists,
        Failed::Path => Reason::Path,
        Failed::Line | Failed::Sum => Reason::Damaged,
    }
}

impl Desk {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            given: Mutex::new(Given { bytes: [0; PIECE], len: 0 }),
            wish: Signal::new(),
            done: Signal::new(),
            number: Blocking::new(Cell::new(0)),
        }
    }

    fn put(&self, wish: Wish) -> u32 {
        let number = self.number.lock(|n| {
            n.set(n.get().wrapping_add(1));
            n.get()
        });
        self.wish.signal((number, wish));
        number
    }

    /// Dropped while it waits, it leaves the work to its end.
    async fn ask(&self, wish: Wish, with: &[u8]) -> Result<(), Reason> {
        // Until the last piece of work is over, also that of another session.
        let mut given = self.given.lock().await;
        given.bytes.get_mut(..with.len()).ok_or(Reason::Path)?.copy_from_slice(with);
        given.len = with.len();
        let number = self.put(wish);
        drop(given);
        loop {
            let (n, done) = self.done.wait().await;
            if n == number {
                return done.map_err(reason);
            }
        }
    }

    pub(crate) async fn look(&self, folder: &str, bytes: u64) -> Result<(), Reason> {
        self.ask(Wish::Look(bytes), folder.as_bytes()).await
    }

    pub(crate) async fn begin(&self, name: &str, size: u64) -> Result<(), Reason> {
        self.ask(Wish::Begin(size), name.as_bytes()).await
    }

    pub(crate) async fn piece(&self, bytes: &[u8]) -> Result<(), Reason> {
        self.ask(Wish::Piece, bytes).await
    }

    pub(crate) async fn finish(&self) -> Result<(), Reason> {
        self.ask(Wish::Finish, &[]).await
    }

    /// Does not wait. If something else is wished for before anybody has seen
    /// this, that is a [`Desk::look`] or a [`Desk::begin`]: they do the same.
    pub(crate) fn forget(&self) {
        self.put(Wish::Forget);
    }

    /// Does the work, for ever. `cards` lends the card for one session.
    /// `arrived` is called when there is a new file.
    pub async fn keep<C: Cards>(&self, mut cards: impl FnMut() -> C, m: &mut Memory, arrived: impl Fn()) -> ! {
        let (mut card, mut folder, mut put) = (cards(), Path::new(), None::<Put>);
        loop {
            let (number, wish) = self.wish.wait().await;
            let given = self.given.lock().await;
            let bytes = &given.bytes[..given.len];
            let text = core::str::from_utf8(bytes).unwrap_or("");
            if matches!(wish, Wish::Look(_) | Wish::Begin(_) | Wish::Forget)
                && let Some(p) = put.take()
            {
                p.stop(&mut card).await;
            }
            let done = match (wish, &mut put) {
                (Wish::Look(size), _) => {
                    card = cards();
                    folder = text.trim_end_matches('/').into();
                    look(&mut card, text, &folder, size).await
                }
                (Wish::Begin(size), None) => begin(&mut card, &folder, text, size, m).await.map(|p| put = Some(p)),
                (Wish::Piece, Some(p)) => p.piece(&mut card, bytes).await,
                (Wish::Finish, Some(p)) => {
                    let done = p.finish(&mut card).await;
                    if let Some(p) = put.take_if(|_| done.is_err()) {
                        p.stop(&mut card).await;
                    }
                    if done.is_ok() {
                        arrived();
                    }
                    put = None;
                    done
                }
                (Wish::Forget, _) => Ok(()),
                _ => Err(Failed::Line),
            };
            drop(given);
            self.done.signal((number, done));
        }
    }
}

/// What would make the owner's yes useless is said before anybody asks.
async fn look(card: &mut impl Cards, said: &str, folder: &str, size: u64) -> Result<(), Failed> {
    // The root is an empty one here. `below` finds out whether a file in it
    // could have a path at all.
    let inside = below(folder, "x").ok_or(Failed::Path)?;
    if !said.starts_with('/') || said.trim_end_matches('/') != folder || split(&inside).is_none() {
        return Err(Failed::Path);
    }
    card.with(async |card| {
        if card.is_read_only() {
            return Err(Failed::Card);
        }
        if !folder.is_empty() && card.exists(folder).await? {
            // It may be a file.
            card.open_dir(folder).await?;
        }
        if card.free_bytes().await? < size { Err(Failed::Full) } else { Ok(()) }
    })
    .await
}

async fn begin(card: &mut impl Cards, folder: &str, name: &str, size: u64, m: &mut Memory) -> Result<Put, Failed> {
    let path = below(folder, name).filter(|_| !name.contains('/')).ok_or(Failed::Path)?;
    Put::begin_in(FOLDER, card, &path, size, m).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use embassy_futures::block_on;
    use embassy_futures::select::{Either, select};
    use hand_fs::host::{SparseDisk, blank};
    use hand_fs::{CacheSlot, FsKind, MountOptions, OpenMode, Volume};
    use std::cell::RefCell;

    struct Slot<'a>(&'a RefCell<Volume<'static, SparseDisk>>);

    impl Cards for Slot<'_> {
        type Device = SparseDisk;
        #[allow(clippy::await_holding_refcell_ref, reason = "nobody else has it")]
        async fn with<T>(
            &mut self,
            f: impl AsyncFnOnce(&mut Volume<'_, SparseDisk>) -> Result<T, Failed>,
        ) -> Result<T, Failed> {
            f(&mut self.0.borrow_mut()).await
        }
    }

    /// Something else is wished for before the writer has seen that the last
    /// file is to be forgotten, or before it has done its work.
    #[test]
    fn a_wish_in_place_of_another() {
        let cache = Box::leak(Box::new([CacheSlot::EMPTY; 8]));
        let disk = blank(FsKind::ExFat, 8, 32 << 11);
        let card = RefCell::new(block_on(Volume::mount(disk, cache, MountOptions::default())).unwrap());
        let (desk, mut m) = (Desk::new(), Box::new(Memory::new()));
        let session = async {
            desk.look("/", 10).await.unwrap();
            desk.begin("a", 5).await.unwrap();
            desk.piece(b"12").await.unwrap();
            desk.forget();
            desk.begin("b", 2).await.unwrap();
            desk.piece(b"ok").await.unwrap();
            desk.finish().await.unwrap();
            desk.begin("c", 5).await.unwrap();
            // The session goes in the middle of a piece, and the next one comes.
            assert!(matches!(select(desk.piece(b"12"), async {}).await, Either::Second(())));
            desk.forget();
            desk.look("/New", 10).await.unwrap();
            assert_eq!(desk.piece(b"12").await, Err(Reason::Damaged));
            desk.begin("d", 2).await.unwrap();
            desk.piece(b"ok").await.unwrap();
            desk.finish().await.unwrap();
        };
        let arrived = Cell::new(0);
        let keep = desk.keep(|| Slot(&card), &mut m, || arrived.set(arrived.get() + 1));
        assert!(matches!(block_on(select(session, keep)), Either::First(())));
        assert_eq!(arrived.get(), 2);
        let mut card = card.into_inner();
        for (path, there) in [("/a", false), ("/b", true), ("/c", false), ("/New/d", true)] {
            assert_eq!(block_on(card.open(path, OpenMode::Read)).is_ok(), there, "{path}");
        }
        assert!(!block_on(card.exists("/.handos/incoming/c")).unwrap());
    }
}
