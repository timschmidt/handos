//! Where a program is said to be when its time is up. The clock here goes on by
//! looking at it, so that a limit in milliseconds ends a program after so many
//! instructions, on any PC, however busy.

use hand_rune::sample::{Hand, NOW, Report};
use hand_rune::{Port, Setup, serve};
use hand_rune_abi::host::{BUFFER, Origin, Session, usual};
use hand_rune_abi::link::{Link, words};
use hand_rune_abi::msg::{Purpose, RING_WORDS, Run, Trouble};
use std::cell::Cell;
use std::sync::atomic::AtomicU32;

/// More than the engine likes between two looks, so it looks at each one.
const TICK: u64 = 21;

struct Counted<'a> {
    words: &'a [AtomicU32],
    ms: Cell<u64>,
    /// It has told so often that there is news: that it is there, and that the
    /// program is compiled.
    news: Cell<u32>,
}

impl Port for Counted<'_> {
    fn link(&self) -> Link<'_> {
        Link::join(self.words).unwrap()
    }
    fn now(&self) -> u64 {
        if self.news.get() >= 2 {
            self.ms.set(self.ms.get() + TICK);
        }
        self.ms.get()
    }
    fn clock(&self) -> i64 {
        NOW
    }
    fn wait(&self, _: u32) {}
    fn wake(&self) {
        self.news.set(self.news.get() + 1);
    }
    fn is_over(&self) -> bool {
        true
    }
}

/// Runs a script that may take so many instructions.
fn after(source: &str, instructions: u32) -> Vec<Report> {
    let words: Vec<_> = (0..words(RING_WORDS)).map(|_| AtomicU32::new(0)).collect();
    let mut b = vec![vec![0; BUFFER]; 3];
    let [b0, b1, b2] = &mut b[..] else { unreachable!() };
    let mut session = Session::new(Link::create(&words).unwrap(), b0, b1, b2);
    let mut hand = Hand::trusting();
    let stop_after = instructions * TICK as u32;
    let run = Run { source, slow_after: u32::MAX, stop_after, ..usual(Purpose::Open) };
    session.start(&run, Hand::all(), Origin::Own, &mut hand).unwrap();
    serve(&Counted { words: &words, ms: Cell::new(0), news: Cell::new(0) }, Setup::default());
    session.poll(&mut hand, 0);
    hand.problems.into_iter().filter(|p| p.trouble != Trouble::Warning).collect()
}

/// The lines where it stands after 1, 2, 3 … instructions.
fn lines(source: &str) -> Vec<u32> {
    let all = (1..140).map(|n| after(source, n));
    let all: Vec<_> = all.map(|p| p.into_iter().map(|p| (p.trouble, p.line)).collect::<Vec<_>>()).collect();
    assert!(all.iter().all(|p| matches!(p[..], [(Trouble::Endless, _)])), "{all:?}");
    all.iter().map(|p| p[0].1).collect()
}

/// The jump back to the begin of the loop carried the place before the loop.
#[test]
fn a_loop_is_never_said_to_be_before_itself() {
    let all = lines("pub fn main() {\n    let n = 0;\n    loop { n += 1; if n > 5 { n = 0; } }\n}");
    let first = all.iter().position(|l| *l == 3).expect("it comes to the loop");
    assert!(all[..first].iter().all(|l| *l == 2), "{all:?}");
    assert!(all[first..].iter().all(|l| *l == 3), "{all:?}");
}

/// The first instruction of a called function carried the end of whatever
/// stands before that function.
#[test]
fn a_called_function_is_never_taken_for_its_neighbour() {
    let all = lines(
        "pub fn main() {\n    let n = 0;\n    loop { n = add(n); }\n}\n\
         fn other(n) {\n    n - 1\n}\nfn add(n) {\n    n + 1\n}",
    );
    let first = all.iter().position(|l| *l == 3).expect("it comes to the loop");
    assert!(all[first..].iter().all(|l| [3, 8, 9].contains(l)), "{all:?}");
    assert!(all.contains(&9), "{all:?}");
}
