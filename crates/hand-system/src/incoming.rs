//! Files from a paired computer onto the card, and the way back.
//!
//! The session ([`crate::sync`]) runs in the thread of the interface and may be
//! dropped at any time: when the cable is pulled, for example. Nobody may drop
//! work on a file system in the middle. So the session only passes on what is
//! to be done, one thing at a time, and [`Desk::keep`] does it: a task that is
//! never dropped, in a thread with a large stack.
//!
//! As with [`crate::put`], a file is made in a folder of the system's own and
//! moved to its place when all of it is there. Another one is replaced only
//! with the owner's yes, and goes to the trash. What is read is in
//! [`crate::outgoing`].

use crate::folder::{Path, below};
use crate::outgoing::Source;
use crate::put::{Cards, Failed, Memory, Old, PIECE, Put, can_go, split};
use crate::real::real;
use core::cell::Cell;
use embassy_sync::blocking_mutex::{Mutex as Blocking, raw::CriticalSectionRawMutex as Cs};
use embassy_sync::mutex::Mutex;
use embassy_sync::signal::Signal;
use hand_apps::services::{Drawer, Moment};
use hand_fs::{BlockDevice, DirEntry, Error, Volume};
use hand_sync::Reason;
use zeroize::Zeroize;

/// Where files are made. Not that of the bench, which empties its own.
pub const FOLDER: &str = "/.handos/incoming";

/// What the session wants. Names and pieces lie in [`Desk::given`].
#[derive(Clone, Copy)]
enum Wish {
    /// Could so many bytes come into this folder? Gives back its name on the
    /// card.
    Look(u64),
    /// Is there a file with this name in it that can go to the trash? 1 or 0.
    Taken,
    /// A file of this name in that folder, and its size. 1 if it replaces one.
    Begin(u64, Old),
    Piece,
    Finish,
    /// This folder is to be read. Gives back its name on the card, and what it
    /// is.
    Find,
    /// How long the file with this name in it is; 0 if there is none.
    Size,
    /// The same file is to be read.
    Open,
    /// Gives back the next piece of it.
    Read,
    /// Gives back the next items of the folder.
    List,
    /// Whatever is on its way will not come to its end.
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
    done: Signal<Cs, (u32, Result<u64, Failed>)>,
    number: Blocking<Cs, Cell<u32>>,
    /// A file has begun to come, and is not whole yet.
    takes: Blocking<Cs, Cell<bool>>,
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
        Failed::Missing => Reason::Missing,
        Failed::Changed => Reason::Changed,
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
            takes: Blocking::new(Cell::new(false)),
        }
    }

    /// Whether a file is on its way, which is lost if the card goes now.
    #[must_use]
    pub fn takes_a_file(&self) -> bool {
        self.takes.lock(Cell::get)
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
    async fn ask(&self, wish: Wish, with: &[u8]) -> Result<u64, Reason> {
        // Until the last piece of work is over, also that of another session.
        let mut given = self.given.lock().await;
        // Nothing that was read before stays.
        given.bytes.zeroize();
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

    /// The bytes that the last answer has given back.
    async fn take<T>(&self, f: impl FnOnce(&[u8]) -> T) -> T {
        let given = self.given.lock().await;
        f(&given.bytes[..given.len])
    }

    async fn path(&self) -> Path {
        self.take(|b| hand_pim::wire::text(b).into()).await
    }

    /// The folder as the card calls it, empty for the root.
    pub(crate) async fn look(&self, folder: &str, bytes: u64) -> Result<Path, Reason> {
        self.ask(Wish::Look(bytes), folder.as_bytes()).await?;
        Ok(self.path().await)
    }

    pub(crate) async fn is_taken(&self, name: &str) -> Result<bool, Reason> {
        Ok(self.ask(Wish::Taken, name.as_bytes()).await? != 0)
    }

    /// Whether it takes the place of another one, which it may if there is
    /// `replace`: the time for the trash.
    pub(crate) async fn begin(&self, name: &str, size: u64, replace: Option<Moment>) -> Result<bool, Reason> {
        let old = replace.map_or(Old::Stays, |at| Old::Goes(at.is_known().then_some(at)));
        Ok(self.ask(Wish::Begin(size, old), name.as_bytes()).await? != 0)
    }

    pub(crate) async fn piece(&self, bytes: &[u8]) -> Result<(), Reason> {
        self.ask(Wish::Piece, bytes).await.map(|_| ())
    }

    pub(crate) async fn finish(&self) -> Result<(), Reason> {
        self.ask(Wish::Finish, &[]).await.map(|_| ())
    }

    /// What a computer wants to read, as the card calls it. That it is not
    /// there is not said here.
    pub(crate) async fn find(&self, folder: &str) -> Result<(Path, Drawer), Reason> {
        let drawer = match self.ask(Wish::Find, folder.as_bytes()).await? {
            RECORDINGS => Drawer::Recordings,
            TRACKS => Drawer::Tracks,
            _ => Drawer::Other,
        };
        Ok((self.path().await, drawer))
    }

    pub(crate) async fn size(&self, name: &str) -> Result<u64, Reason> {
        self.ask(Wish::Size, name.as_bytes()).await
    }

    pub(crate) async fn open(&self, name: &str) -> Result<u64, Reason> {
        self.ask(Wish::Open, name.as_bytes()).await
    }

    async fn fill(&self, wish: Wish, to: &mut [u8]) -> Result<usize, Reason> {
        self.ask(wish, &[]).await?;
        self.take(|b| {
            to.get_mut(..b.len()).ok_or(Reason::Changed)?.copy_from_slice(b);
            Ok(b.len())
        })
        .await
    }

    /// Never more than [`PIECE`] bytes, for which there must be room.
    pub(crate) async fn read(&self, to: &mut [u8]) -> Result<usize, Reason> {
        self.fill(Wish::Read, to).await
    }

    pub(crate) async fn list(&self, to: &mut [u8]) -> Result<usize, Reason> {
        self.fill(Wish::List, to).await
    }

    /// Does not wait. If something else is wished for before anybody has seen
    /// this, that is a [`Desk::look`], a [`Desk::find`] or a [`Desk::begin`]:
    /// they do the same.
    pub(crate) fn forget(&self) {
        self.put(Wish::Forget);
    }

    /// Does the work, for ever. `cards` lends the card for one session.
    /// `arrived` is called when there is a new file.
    pub async fn keep<C: Cards>(&self, mut cards: impl FnMut() -> C, m: &mut Memory, arrived: impl Fn()) -> ! {
        let (mut card, mut folder, mut put, mut source) = (cards(), Path::new(), None::<Put>, None::<Source>);
        // Of what goes to the trash. Another card has other numbers.
        let mut next = 0;
        loop {
            let (number, wish) = self.wish.wait().await;
            let given = &mut *self.given.lock().await;
            let len = given.len;
            let bytes = &given.bytes[..len];
            // One that is no text is no name on any card.
            let text = core::str::from_utf8(bytes).unwrap_or("");
            if matches!(wish, Wish::Look(_) | Wish::Find | Wish::Begin(..) | Wish::Forget) {
                source = None;
                if let Some(p) = put.take() {
                    p.stop(&mut card).await;
                }
            }
            // So much is given back in its place.
            let mut back = 0;
            let done = match (wish, &mut put, &mut source) {
                (Wish::Look(size), ..) => {
                    (card, next) = (cards(), 0);
                    let found = look(&mut card, text, size, &mut m.entry).await;
                    folder = *found.as_ref().unwrap_or(&Path::new());
                    back = give(&mut given.bytes, &folder);
                    found.map(|_| 0)
                }
                (Wish::Taken, ..) => is_taken(&mut card, &folder, text, &mut m.entry).await.map(u64::from),
                (Wish::Begin(size, old), None, _) => {
                    begin(&mut card, &folder, text, size, old, m).await.map(|p| put.insert(p).replaces.is_some().into())
                }
                (Wish::Piece, Some(p), _) => p.piece(&mut card, bytes).await.map(|()| 0),
                (Wish::Finish, Some(p), _) => {
                    let done = p.finish(&mut card, &mut next, m).await;
                    if let Some(p) = put.take_if(|_| done.is_err()) {
                        p.stop(&mut card).await;
                    }
                    if done.is_ok() {
                        arrived();
                    }
                    put = None;
                    done.map(|()| 0)
                }
                (Wish::Find | Wish::Size | Wish::Open | Wish::Read | Wish::List, _, s) => {
                    if matches!(wish, Wish::Find) {
                        card = cards();
                    }
                    // Nothing but hidden files so far: others have their turn.
                    loop {
                        let to = &mut given.bytes;
                        let done = card.with(async |c| reads(c, wish, s, to, len, &mut back, &mut m.entry).await).await;
                        if !matches!(done, Ok(None)) {
                            break done.map(Option::unwrap_or_default);
                        }
                    }
                }
                (Wish::Forget, ..) => {
                    given.bytes.zeroize();
                    Ok(0)
                }
                _ => Err(Failed::Line),
            };
            given.len = back;
            self.takes.lock(|t| t.set(put.is_some()));
            self.done.signal((number, done));
        }
    }
}

/// All that only reads, with one loan of the card: each kind of loan is a copy
/// of the way to the card in the firmware. The name is in `bytes`, and `back`
/// bytes are given back there. None: ask again.
async fn reads<D: BlockDevice>(
    card: &mut Volume<'_, D>,
    wish: Wish,
    source: &mut Option<Source>,
    bytes: &mut [u8; PIECE],
    len: usize,
    back: &mut usize,
    e: &mut DirEntry,
) -> Result<Option<u64>, Failed> {
    let text = core::str::from_utf8(&bytes[..len]).unwrap_or("");
    if matches!(wish, Wish::Find) {
        let s = source.insert(Source::find(card, text, e).await?);
        *back = give(bytes, &s.folder);
        return Ok(Some(match s.drawer {
            Drawer::Other => 0,
            Drawer::Recordings => RECORDINGS,
            Drawer::Tracks => TRACKS,
        }));
    }
    let s = source.as_mut().ok_or(Failed::Line)?;
    let n = match wish {
        Wish::Read => s.read(card, bytes).await?,
        Wish::List => s.list(card, bytes, e).await?,
        _ => return s.size(card, text, matches!(wish, Wish::Open), e).await.map(Some),
    };
    *back = n.unwrap_or(0);
    Ok(n.map(|_| 0))
}

/// What [`Wish::Find`] says of a folder.
const RECORDINGS: u64 = 1;
const TRACKS: u64 = 2;

fn give(to: &mut [u8; PIECE], path: &Path) -> usize {
    to[..path.len()].copy_from_slice(path.as_bytes());
    path.len()
}

/// What would make the owner's yes useless is said before anybody asks. The
/// folder as the card calls it; the root is an empty one here.
async fn look(card: &mut impl Cards, said: &str, size: u64, e: &mut DirEntry) -> Result<Path, Failed> {
    // `below` finds out whether a file in it could have a path at all.
    let inside = below(said.trim_end_matches('/'), "x").ok_or(Failed::Path)?;
    let (folder, _) = split(&inside).filter(|_| said.starts_with('/')).ok_or(Failed::Path)?;
    let mut to = Path::new();
    loop {
        let there = async |card: &mut Volume<'_, _>| {
            if card.is_read_only() {
                return Err(Failed::Card);
            }
            if real(card, folder, e, &mut to).await? && !folder.is_empty() && !e.is_dir() {
                return Err(Failed::Path);
            }
            match card.free_bytes_step().await {
                // It has to be counted, which takes many turns.
                Err(Error::Again) => Ok(false),
                free => {
                    if free? < size {
                        Err(Failed::Full)
                    } else {
                        Ok(true)
                    }
                }
            }
        };
        if card.with(there).await? {
            break;
        }
        to = Path::new();
    }
    Ok(to)
}

async fn is_taken(card: &mut impl Cards, folder: &str, name: &str, e: &mut DirEntry) -> Result<bool, Failed> {
    // With a name that cannot be, it is told when the file comes.
    let Some(path) = below(folder, name).filter(|p| split(p).is_some_and(|s| s.0 == folder)) else { return Ok(false) };
    card.with(async |card| can_go(card, &path, e).await).await
}

async fn begin(
    card: &mut impl Cards,
    folder: &str,
    name: &str,
    size: u64,
    old: Old,
    m: &mut Memory,
) -> Result<Put, Failed> {
    let path = below(folder, name).filter(|_| !name.contains('/')).ok_or(Failed::Path)?;
    Put::begin_in(FOLDER, card, &path, size, old, m).await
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
            desk.begin("a", 5, None).await.unwrap();
            desk.piece(b"12").await.unwrap();
            desk.forget();
            desk.begin("b", 2, None).await.unwrap();
            desk.piece(b"ok").await.unwrap();
            desk.finish().await.unwrap();
            desk.begin("c", 5, None).await.unwrap();
            // The session goes in the middle of a piece, and the next one comes.
            assert!(matches!(select(desk.piece(b"12"), async {}).await, Either::Second(())));
            desk.forget();
            desk.look("/New", 10).await.unwrap();
            assert_eq!(desk.piece(b"12").await, Err(Reason::Damaged));
            desk.begin("d", 2, None).await.unwrap();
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

    type Card = RefCell<Volume<'static, SparseDisk>>;

    fn card(kind: FsKind) -> Card {
        let cache = Box::leak(Box::new([CacheSlot::EMPTY; 8]));
        let disk = blank(kind, 8, 64 << 11);
        RefCell::new(block_on(Volume::mount(disk, cache, MountOptions::default())).unwrap())
    }

    /// Makes the folders on the way too.
    fn write(card: &Card, path: &str, bytes: &[u8]) {
        let c = &mut *card.borrow_mut();
        for (i, _) in path.match_indices('/').skip(1) {
            _ = block_on(c.create_dir(&path[..i]));
        }
        let mut f = block_on(c.open(path, OpenMode::Truncate)).unwrap();
        assert_eq!(block_on(c.write(&mut f, bytes)).unwrap(), bytes.len());
        block_on(c.close(f)).unwrap();
    }

    fn read(card: &Card, path: &str) -> Vec<u8> {
        let c = &mut *card.borrow_mut();
        let mut f = block_on(c.open(path, OpenMode::Read)).unwrap();
        let mut b = vec![0; f.size() as usize];
        assert_eq!(block_on(c.read_exact_or_eof(&mut f, &mut b)).unwrap(), b.len());
        b
    }

    fn with<T>(card: &Card, session: impl AsyncFnOnce(&Desk) -> T) -> T {
        let (desk, mut m) = (Desk::new(), Box::new(Memory::new()));
        match block_on(select(session(&desk), desk.keep(|| Slot(card), &mut m, || ()))) {
            Either::First(t) => t,
        }
    }

    /// A folder is what it is, however a computer spells it: the question must
    /// name it, and ours is closed.
    #[test]
    fn a_folder_goes_by_its_own_name() {
        for kind in [FsKind::Fat16, FsKind::ExFat] {
            let card = card(kind);
            write(&card, "/.handos/apps/one", b"secret");
            write(&card, "/Recordings/a.wav", b"voice");
            write(&card, "/Tracks/a.gpx", b"track");
            write(&card, "/Music/Long name/song.mp3", b"song");
            let alias = kind == FsKind::Fat16;
            assert_eq!(block_on(card.borrow_mut().exists("/HANDOS~1/apps")).unwrap(), alias);
            with(&card, async |desk| {
                let ours = ["/.handos", "/.HANDOS/apps", "/Music/.x", "/Music/../.handos", "Music", "/a//b"];
                for path in ours {
                    assert_eq!(desk.find(path).await, Err(Reason::Path), "{path}");
                    assert_eq!(desk.look(path, 1).await, Err(Reason::Path), "{path}");
                }
                for path in ["/HANDOS~1", "/handos~1/apps"].iter().filter(|_| alias) {
                    assert_eq!(desk.find(path).await, Err(Reason::Path), "{path}");
                    assert_eq!(desk.look(path, 1).await, Err(Reason::Path), "{path}");
                }
                let mut same = vec![
                    ("/", "", Drawer::Other),
                    ("/music/long NAME/", "/Music/Long name", Drawer::Other),
                    ("/recordings", "/Recordings", Drawer::Recordings),
                    ("/TRACKS/", "/Tracks", Drawer::Tracks),
                    // What is not there is asked for all the same.
                    ("/recordings/Old", "/Recordings/Old", Drawer::Recordings),
                    ("/Nowhere", "/Nowhere", Drawer::Other),
                ];
                if alias {
                    same.extend([
                        ("/RECORD~1", "/Recordings", Drawer::Recordings),
                        ("/Music/LONGNA~1", "/Music/Long name", Drawer::Other),
                    ]);
                }
                for (path, name, drawer) in same {
                    assert_eq!(desk.find(path).await, Ok((name.into(), drawer)), "{path}");
                    assert_eq!(desk.look(path, 1).await, Ok(name.into()), "{path}");
                }
                assert_eq!(desk.look("/Music/Long name/song.mp3", 1).await, Err(Reason::Path));
            });
        }
    }

    #[test]
    fn reading_a_file_and_a_list() {
        let card = card(FsKind::ExFat);
        let long: Vec<u8> = (0..10_000u32).map(|i| (i.wrapping_mul(i) >> 7) as u8).collect();
        write(&card, "/Music/long", &long);
        write(&card, "/Music/empty", b"");
        write(&card, "/Music/.hidden", b"no");
        for i in 0..300 {
            write(&card, &format!("/Many/{i} {}", "ä".repeat(60)), b"12");
        }
        with(&card, async |desk| {
            let mut b = [0; PIECE];
            desk.find("/Music").await.unwrap();
            assert_eq!(desk.size("long").await, Ok(10_000));
            for no in ["nowhere", ".hidden", "", "../Music/long", "a/b", &"x".repeat(600)] {
                assert_eq!(desk.size(no).await, Ok(0), "{no}");
                assert!(matches!(desk.open(no).await, Err(Reason::Missing | Reason::Path)), "{no}");
            }
            for (name, all) in [("long", &long[..]), ("empty", b"")] {
                assert_eq!(desk.open(name).await, Ok(all.len() as u64));
                let mut got = Vec::<u8>::new();
                loop {
                    let n = desk.read(&mut b).await.unwrap();
                    got.extend(&b[..n]);
                    if n == 0 {
                        break;
                    }
                }
                assert_eq!(got, all);
            }
            // Nothing of it stays when the session goes.
            desk.open("long").await.unwrap();
            desk.read(&mut b).await.unwrap();
            desk.forget();
            embassy_futures::yield_now().await;
            assert_eq!(desk.read(&mut b).await, Err(Reason::Damaged));
            assert_eq!(desk.given.lock().await.bytes, [0; PIECE]);

            for (folder, count) in [("/Music", 2), ("/Many", 300), ("/", 2)] {
                desk.find(folder).await.unwrap();
                let mut names = 0;
                loop {
                    let n = desk.list(&mut b).await.unwrap();
                    if n == 0 {
                        break;
                    }
                    let mut at = 0;
                    while at < n {
                        at += 11 + usize::from(u16::from_le_bytes([b[at + 9], b[at + 10]]));
                        names += 1;
                    }
                }
                assert_eq!(names, count, "{folder}");
            }
            // A folder that comes later was not asked for.
            desk.find("/Later").await.unwrap();
            write(&card, "/Later/a", b"new");
            assert_eq!(desk.open("a").await, Err(Reason::Missing));
            assert_eq!(desk.list(&mut b).await, Err(Reason::Missing));
        });
    }

    /// Its place on the card can belong to another file a moment later.
    #[test]
    fn a_file_that_goes_while_it_is_read() {
        let card = card(FsKind::ExFat);
        let mut b = [0; PIECE];
        for how in 0..3 {
            write(&card, "/Music/a", &[7; 3 * PIECE]);
            with(&card, async |desk| {
                desk.find("/Music").await.unwrap();
                desk.open("a").await.unwrap();
                assert_eq!(desk.read(&mut b).await, Ok(PIECE));
                match how {
                    0 => _ = block_on(card.borrow_mut().remove("/Music/a")),
                    1 => _ = block_on(card.borrow_mut().rename("/Music/a", "/b")),
                    _ => write(&card, "/Music/a", &[8; 3 * PIECE + 1]),
                }
                if how == 0 {
                    write(&card, "/Recordings/a", &[9; 3 * PIECE]);
                }
                assert_eq!(desk.read(&mut b).await, Err(Reason::Changed), "{how}");
            });
        }
    }

    #[test]
    fn a_replaced_file_goes_to_the_trash() {
        for kind in [FsKind::Fat16, FsKind::ExFat] {
            let card = card(kind);
            write(&card, "/Music/A long name.mp3", b"old");
            write(&card, "/Music/folder/x", b"");
            write(&card, "/Recordings/a.wav", b"voice");
            // Of the owner, who counts from below; and one of an earlier day.
            write(&card, "/.handos/trash/7/x", b"");
            write(&card, "/.handos/trash/8388610/y", b"");
            let at = Moment { day: 20_000, minute: 61 };
            with(&card, async |desk| {
                desk.look("/Music", 10).await.unwrap();
                for (name, taken) in [("a LONG name.mp3", true), ("new", false), ("folder", false), ("", false)] {
                    assert_eq!(desk.is_taken(name).await, Ok(taken), "{name}");
                }
                // Without a yes to it, and what is no file.
                assert_eq!(desk.begin("A long name.mp3", 3, None).await, Err(Reason::Exists));
                assert_eq!(desk.begin("folder", 3, Some(at)).await, Err(Reason::Exists));
                if kind == FsKind::Fat16 {
                    assert_eq!(desk.is_taken("ALONGN~1.MP3").await, Ok(false));
                    assert_eq!(desk.begin("ALONGN~1.MP3", 3, Some(at)).await, Err(Reason::Exists));
                }
                assert_eq!(desk.begin("new", 1, Some(at)).await, Ok(false));
                // One that does not come whole leaves the old one.
                assert_eq!(desk.begin("A long name.mp3", 3, Some(at)).await, Ok(true));
                desk.piece(b"ne").await.unwrap();
                desk.forget();
                for new in [b"new", b"NEW"] {
                    assert_eq!(desk.begin("A long name.mp3", 3, Some(at)).await, Ok(true));
                    desk.piece(new).await.unwrap();
                    desk.finish().await.unwrap();
                }
                desk.look("/Recordings", 10).await.unwrap();
                assert_eq!(desk.is_taken("a.wav").await, Ok(false));
                assert_eq!(desk.begin("a.wav", 3, Some(at)).await, Err(Reason::Exists));
            });
            assert_eq!(read(&card, "/Music/A long name.mp3"), b"NEW");
            assert_eq!(read(&card, "/Recordings/a.wav"), b"voice");
            for (n, was) in [(8_388_611, b"old"), (8_388_612, b"new")] {
                assert_eq!(read(&card, &format!("/.handos/trash/{n}/A long name.mp3")), was);
                let note = String::from_utf8(read(&card, &format!("/.handos/trash/{n}.was"))).unwrap();
                assert_eq!(note, "HandOS trash 1\n/Music/A long name.mp3\n2024-10-04 01:01\n");
            }
            assert!(!block_on(card.borrow_mut().exists("/.handos/incoming/A long name.mp3")).unwrap());
        }
    }
}
