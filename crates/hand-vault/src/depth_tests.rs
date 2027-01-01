//! Measures how deep below each `scrub` the stack was used, so that its
//! depth is no guess: the stack is painted first, and before anything is wiped
//! a second thread looks how much of the paint is gone. The second thread is
//! needed because looking uses stack as well; it reads and writes through
//! `/proc/self/mem`, which needs no unsafe code.

use crate::entry::{Entry, Field, Head, HeadBuffer, Kind, List, Role, Row, open_head};
use crate::export::{Export, Import, MAX_PIECE};
use crate::generate::{Recipe, passphrase};
use crate::kdf::Cost;
use crate::keys::Keys;
use crate::lock::{Lock, NewCode, RecoveryCode, Style};
use crate::secret::{Secret, wipe_stack};
use crate::testing::{Flash, TestRandom, run};
use crate::{Block, Error};
use core::cell::Cell;
use core::hint::spin_loop;
use core::panic::Location;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering::SeqCst};
use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::Mutex;

const PAINT: u8 = 0xa5;
/// How far down the paint goes.
const REACH: usize = 96 * 1024;
/// Kept free below the caller, for the frame that asks.
const NEAR: usize = 512;

const IDLE: u8 = 0;
const FILL: u8 = 1;
const LOOK: u8 = 2;
const QUIT: u8 = 3;

static WISH: AtomicU8 = AtomicU8::new(IDLE);
static FROM: AtomicUsize = AtomicUsize::new(0);
static TO: AtomicUsize = AtomicUsize::new(0);
static FOUND: AtomicUsize = AtomicUsize::new(0);
/// The painter has ended, wanted or not: nobody may wait for it any more.
static GONE: AtomicBool = AtomicBool::new(false);
/// Tests run side by side, but there is one painter.
static ONE: Mutex<()> = Mutex::new(());

/// For each place that scrubs: how deep the stack was used, and what is wiped.
type Depths = BTreeMap<(&'static str, u32), (usize, usize)>;

std::thread_local! {
    static BOTTOM: Cell<usize> = const { Cell::new(0) };
    static SEEN: Cell<Depths> = const { Cell::new(BTreeMap::new()) };
}

fn painter() {
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            GONE.store(true, SeqCst);
        }
    }
    let _end = End;
    let mut mem = std::fs::File::options().read(true).write(true).open("/proc/self/mem").unwrap();
    let mut b = vec![0; REACH];
    loop {
        let wish = WISH.load(SeqCst);
        let (from, to) = (FROM.load(SeqCst), TO.load(SeqCst));
        match wish {
            FILL => {
                b.fill(PAINT);
                mem.seek(SeekFrom::Start(from as u64)).unwrap();
                mem.write_all(&b[..to - from]).unwrap();
            }
            LOOK => {
                mem.seek(SeekFrom::Start(from as u64)).unwrap();
                mem.read_exact(&mut b[..to - from]).unwrap();
                FOUND.store(from + b[..to - from].iter().take_while(|b| **b == PAINT).count(), SeqCst);
            }
            QUIT => return,
            _ => {
                spin_loop();
                continue;
            }
        }
        WISH.store(IDLE, SeqCst);
    }
}

/// Has the painter do something with the stack below here. Waits without
/// calling anything, so that it leaves no traces itself.
#[inline(never)]
fn ask(wish: u8, bottom: usize) -> usize {
    let here = 0u8;
    let here = core::hint::black_box(&raw const here) as usize;
    FROM.store(bottom, SeqCst);
    TO.store(here - NEAR, SeqCst);
    WISH.store(wish, SeqCst);
    while WISH.load(SeqCst) != IDLE {
        assert!(!GONE.load(SeqCst), "the painter is gone");
        spin_loop();
    }
    here
}

/// Called by `scrub` before it wipes `size` bytes.
#[track_caller]
#[inline(never)]
pub(crate) fn before(size: usize) {
    let bottom = BOTTOM.get();
    if bottom != 0 {
        let depth = ask(LOOK, bottom) - FOUND.load(SeqCst);
        let place = Location::caller();
        let mut seen = SEEN.take();
        let most = seen.entry((place.file(), place.line())).or_insert((0, size));
        most.0 = depth.max(most.0);
        SEEN.set(seen);
    }
}

/// Called by `scrub` afterwards: new paint for what follows.
pub(crate) fn after() {
    let bottom = BOTTOM.get();
    if bottom != 0 {
        ask(FILL, bottom);
    }
}

/// Runs `f` with a painter, on a stack of its own that reaches further down than
/// the paint. `f` gets the address where the paint begins.
fn painted<T: Send>(f: impl FnOnce(usize) -> T + Send) -> T {
    let _one = ONE.lock();
    // The test before this one has left its last wish.
    WISH.store(IDLE, SeqCst);
    GONE.store(false, SeqCst);
    std::thread::scope(|s| {
        s.spawn(painter);
        let thread = std::thread::Builder::new().stack_size(1 << 20).spawn_scoped(s, || {
            let here = 0u8;
            f(core::hint::black_box(&raw const here) as usize - REACH)
        });
        let done = thread.map(|t| t.join());
        // Before anything can fail, or the scope would wait for the painter.
        WISH.store(QUIT, SeqCst);
        done.unwrap().unwrap()
    })
}

/// Runs `f` on a painted stack.
fn depths(f: impl FnOnce() + Send) -> Depths {
    painted(|bottom| {
        BOTTOM.set(bottom);
        after();
        f();
        BOTTOM.set(0);
        SEEN.take()
    })
}

const FAST: Cost = Cost { kib: 32, passes: 2 };
const PIN: &[u8] = b"walrus-teapot-gondola";
/// The hash with the largest state, and a secret longer than its block.
const LONG_OTP: &str = "otpauth://totp/Bank:somebody@example.org?algorithm=SHA512&digits=8&issuer=Bank&secret=\
    ONSWG4TFOQQHG2DBOJSWIIDGN5ZCA5DFON2ONSWG4TFOQQHG2DBOJSWIIDGN5ZCA5DFON2A";

/// Everything that handles secrets, with entries of several sizes.
fn everything() {
    let mut random = TestRandom::new();
    let mut memory = vec![Block::new(); 32];
    let mut keys = Keys::new();
    let mut code = |random: &mut TestRandom| {
        let mut c = NewCode::new(Style::Passphrase, FAST, random).unwrap();
        c.derive(PIN, b"device", &mut memory).unwrap();
        c
    };
    let mut lock = run(Lock::create(Flash::new(4), &mut code(&mut random), &mut random, 0, &mut keys)).unwrap();
    let mut new = code(&mut random);
    let mut again = code(&mut random);
    let mut attempt = |lock: &mut Lock<Flash>| {
        let mut a = run(lock.begin(0)).unwrap();
        a.derive(PIN, b"device", &mut memory).unwrap();
        a
    };
    let mut a = attempt(&mut lock);
    run(lock.unlock(&mut a, 0, &mut keys)).unwrap();
    let mut paper = RecoveryCode::new();
    let mut a = attempt(&mut lock);
    run(lock.add_recovery(&mut a, &mut paper, &mut random, 0)).unwrap();
    let mut text = [0; 34];
    paper.write(&mut text);
    paper.read(core::str::from_utf8(&text).unwrap()).unwrap();
    let mut a = attempt(&mut lock);
    run(lock.change(&mut a, &mut new, &mut random, 0)).unwrap();
    run(lock.recover(&paper, &mut again, &mut random, 0, &mut keys)).unwrap();

    let stamp = crate::stamp::Stamp::of(&keys).unwrap();
    assert!(stamp.fits(&[1; 300], &stamp.tag(&[1; 300]).unwrap()));

    let mut export = Export::new(FAST, &mut random).unwrap();
    export.derive(PIN, &mut memory).unwrap();
    let mut import = Import::new(export.header()).unwrap();
    import.derive(PIN, &mut memory).unwrap();
    let (mut buf, mut out, mut work) = (vec![0; MAX_PIECE], vec![0; MAX_PIECE], vec![0; MAX_PIECE]);
    let long = "long ".repeat(800);
    for size in SIZES {
        for otp in [LONG_OTP, "ONSWG4TFOQQHG2DB"] {
            let mut e = Entry::new(&mut buf, &Head::new(Kind::LOGIN, "Title", "somebody")).unwrap();
            e.push(&Field::new(Role::NOTES, &long[..size])).unwrap();
            e.push_otp(otp).unwrap();
            assert!(e.code(1).is_some());
            let sealed = e.seal(&keys, &mut out, &mut random).unwrap().to_vec();
            drop(e);
            let e = Entry::open(&keys, &sealed, &mut work).unwrap();
            let piece = export.entry(&e, &mut out, &mut random).unwrap();
            let p = import.piece(*piece.first_chunk().unwrap()).unwrap();
            buf[..p.size()].copy_from_slice(&piece[4..]);
            assert!(import.open(p, &mut buf).unwrap().is_some());
            let mut rows = [Row::EMPTY; 3];
            let mut list = List::new(&mut rows);
            for id in 0..3 {
                list.put(id, &open_head(&keys, &sealed, &mut HeadBuffer::new()).unwrap()).unwrap();
            }
            list.sort();
            list.remove(1);
        }
    }
    assert!(Entry::from_otp(&mut buf, LONG_OTP).is_ok());
    assert_eq!(Entry::from_otp(&mut buf, "no code!").err(), Some(Error::Malformed));
    Recipe::default().generate(&mut Secret::new(), &mut random).unwrap();
    passphrase(12, '-', &mut Secret::new(), &mut random).unwrap();
}

/// Around the block sizes of the cipher (64, and 256 at once with AVX2).
const SIZES: [usize; 9] = [0, 1, 40, 63, 64, 200, 256, 1000, 4000];

#[test]
fn deep_enough() {
    let depths = depths(everything);
    for ((file, line), (depth, wiped)) in &depths {
        println!("{file}:{line}: {depth} of {wiped}");
        // A quarter to spare, for other compilers and their other frames.
        assert!(depth * 4 <= wiped * 3, "{file}:{line}: {depth} bytes used, only {wiped} wiped");
    }
    // Every place was reached.
    let sources = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap();
    let texts = sources.map(|f| f.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "rs"));
    let calls = |p: std::path::PathBuf| {
        let text = std::fs::read_to_string(p).unwrap();
        text.lines().filter(|l| l.trim_start().starts_with("scrub::<")).count()
    };
    assert_eq!(depths.len(), texts.map(calls).sum::<usize>());
}

/// No four bytes of paint in a row are left, except close to both ends.
#[test]
fn whole_stack() {
    let left = painted(|bottom| {
        let top = ask(FILL, bottom) - NEAR;
        wipe_stack(bottom);
        let mut mem = std::fs::File::open("/proc/self/mem").unwrap();
        let mut b = vec![0; top - bottom];
        mem.seek(SeekFrom::Start(bottom as u64)).unwrap();
        mem.read_exact(&mut b).unwrap();
        assert!(b[..512].iter().all(|b| *b == PAINT), "went below the end");
        b.windows(4).rposition(|w| w == [PAINT; 4]).unwrap()
    });
    assert!(left < 2048, "paint left {left} bytes above the end");
}

/// Both must end: a test that waits for a painter that has left hung once.
#[test]
fn fails_instead_of_hanging() {
    for _ in 0..200 {
        painted(|bottom| ask(FILL, bottom));
    }
    let gone = std::panic::catch_unwind(|| {
        painted(|bottom| {
            // Not a stack: the painter fails.
            ask(FILL, bottom);
            FROM.store(8, SeqCst);
            TO.store(16, SeqCst);
            WISH.store(FILL, SeqCst);
            while !GONE.load(SeqCst) {
                spin_loop();
            }
            ask(FILL, bottom);
        });
    });
    assert!(gone.is_err());
}
