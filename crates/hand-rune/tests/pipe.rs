//! `hand-rune --serve` as the simulator uses it: HandOS here, Rune in another
//! process.

use hand_rune::pc::{pipe_kind, read_frame, write_frame};
use hand_rune::sample::{Hand, NOW};
use hand_rune_abi::host::{BUFFER, Origin, Phase, Session, usual};
use hand_rune_abi::link::{Link, words};
use hand_rune_abi::msg::{Act, Purpose, RING_WORDS, Run, from_rune};
use hand_rune_abi::page::Part;
use std::io::{Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::AtomicU32;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const SOURCE: &str = "
pub fn start() { #{ n: 0 } }
pub fn view(s) {
    ui::page(`Year ${clock::parts(clock::now()).year}`, [ui::text(s.n)])
        .button(\"+\", add).button(\"L\", forever)
}
fn add(s) { s.n += 1; }
fn forever(s) { loop {} }
";

fn text(s: &Session<'_>) -> String {
    let Some((p, _)) = s.page() else { return String::new() };
    let parts: Vec<_> = p.parts.map(|p| if let Part::Text { text, .. } = p { text } else { "?" }).collect();
    format!("{}: {}", p.head.title, parts.join(","))
}

/// Rune as a process, as the simulator has it, and its end of the link.
struct Rune<'a> {
    child: Child,
    to: Option<ChildStdin>,
    news: Receiver<(u16, Vec<u8>)>,
    link: Link<'a>,
    stopped: u32,
    patience: u32,
}

impl<'a> Rune<'a> {
    fn new(block: &'a [AtomicU32]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_hand-rune"))
            .arg("--serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut to = child.stdin.take().unwrap();
        let mut from = child.stdout.take().unwrap();
        let (send, news) = channel();
        std::thread::spawn(move || {
            while let Ok(Some(m)) = read_frame(&mut from) {
                if send.send(m).is_err() {
                    return;
                }
            }
        });
        write_frame(&mut to, pipe_kind::CLOCK, &(NOW + 86_400 * 365).to_le_bytes()).unwrap();
        let link = Link::join(block).unwrap();
        Self { child, to: Some(to), news, link, stopped: 0, patience: link.patience() }
    }

    fn turn(&mut self) {
        let Some(to) = &mut self.to else { return };
        let mut buf = vec![0; BUFFER];
        while let Some((kind, len)) = self.link.receive(&mut buf).unwrap() {
            // It may be dead.
            _ = write_frame(to, kind, &buf[..len]);
        }
        if self.link.stopped() != self.stopped {
            self.stopped = self.link.stopped();
            _ = write_frame(to, pipe_kind::STOP, &self.stopped.to_le_bytes());
        }
        if self.link.patience() != self.patience {
            self.patience = self.link.patience();
            _ = write_frame(to, pipe_kind::GO_ON, &[]);
        }
        _ = to.flush();
        while let Ok((kind, b)) = self.news.recv_timeout(Duration::from_millis(5)) {
            self.link.send(kind, &[&b]).unwrap();
        }
    }

    fn until(&mut self, s: &mut Session<'_>, hand: &mut Hand, done: impl Fn(&Session<'_>) -> bool) {
        let start = Instant::now();
        while !done(s) {
            assert!(start.elapsed().as_secs() < 20, "{:?} {} {:?}", s.phase(), text(s), hand.problems);
            self.turn();
            s.poll(hand, now());
            s.shown();
        }
    }
}

fn now() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn block() -> Vec<AtomicU32> {
    (0..words(RING_WORDS)).map(|_| AtomicU32::new(0)).collect()
}

fn usual_run() -> Run<'static> {
    Run { source: SOURCE, slow_after: 300, stop_after: u32::MAX, ..usual(Purpose::Open) }
}

#[test]
fn another_process() {
    let block = block();
    let mut b = vec![vec![0; BUFFER]; 3];
    let [b0, b1, b2] = &mut b[..] else { unreachable!() };
    let mut s = Session::new(Link::create(&block).unwrap(), b0, b1, b2);
    let (mut rune, mut hand) = (Rune::new(&block), Hand::default());
    s.start(&usual_run(), Hand::all(), Origin::Own, &mut hand).unwrap();
    rune.until(&mut s, &mut hand, |s| text(s) == "Year 2027: 0");
    s.event(Act::Button(0));
    rune.until(&mut s, &mut hand, |s| text(s) == "Year 2027: 1");
    s.event(Act::Button(1));
    rune.until(&mut s, &mut hand, |s| s.phase() == Phase::Slow);
    assert_eq!(s.slow_line(), 8);
    s.go_on();
    rune.until(&mut s, &mut hand, |s| s.phase() == Phase::Slow);
    s.stop(now());
    rune.until(&mut s, &mut hand, |s| s.phase() == Phase::Ended);
    assert_eq!(hand.problems, []);
    s.start(&usual_run(), Hand::all(), Origin::Own, &mut hand).unwrap();
    rune.until(&mut s, &mut hand, |s| text(s).starts_with("Year 2027"));
    // The end of the input ends the program.
    rune.to = None;
    assert!(rune.child.wait().unwrap().success());
}

/// Rune dies, and a new one takes its place under the same session.
#[test]
fn a_new_rune() {
    let block = block();
    let mut b = vec![vec![0; BUFFER]; 3];
    let [b0, b1, b2] = &mut b[..] else { unreachable!() };
    let mut s = Session::new(Link::create(&block).unwrap(), b0, b1, b2);
    let (mut rune, mut hand) = (Rune::new(&block), Hand::default());
    s.start(&usual_run(), Hand::all(), Origin::Foreign, &mut hand).unwrap();
    rune.until(&mut s, &mut hand, |s| text(s) == "Year 2027: 0");
    rune.child.kill().unwrap();
    rune.child.wait().unwrap();
    // Not asked for before it is dead: nothing happens.
    s.buried(&mut hand, Link::create(&block).unwrap());
    assert_eq!(s.phase(), Phase::Open);
    s.close(now());
    rune.until(&mut s, &mut hand, |s| s.phase() == Phase::Dead);
    assert!(s.start(&usual_run(), Hand::all(), Origin::Own, &mut hand).is_err());
    assert_eq!(s.origin(), Some(Origin::Foreign));

    // The old one left something, also half a message.
    let old = Link::join(&block).unwrap();
    old.send(from_rune::PRINT, &[&1u32.to_le_bytes(), &0u32.to_le_bytes(), &3u16.to_le_bytes(), b"old"]).unwrap();
    let link = Link::create(&block).unwrap();
    let mut rune = Rune::new(&block);
    s.buried(&mut hand, link);
    assert_eq!((s.phase(), s.origin()), (Phase::Failed, None));
    s.start(&usual_run(), Hand::all(), Origin::Own, &mut hand).unwrap();
    rune.until(&mut s, &mut hand, |s| text(s).starts_with("Year 2027"));
    assert_eq!((hand.printed.as_str(), &hand.problems[..]), ("", &[][..]));
    // HandOS has no Rune at all: it says so without waiting.
    s.give_up(&mut hand, "Rune is not installed");
    assert_eq!((s.phase(), s.origin(), hand.problems.len()), (Phase::Dead, None, 1));
    assert_eq!(hand.problems[0].text, "Rune is not installed");
    rune.to = None;
    assert!(rune.child.wait().unwrap().success());
}

/// The end of the input is no failure, whichever thread sees it first.
#[test]
fn the_end_is_quiet() {
    use hand_rune::Setup;
    for _ in 0..300 {
        hand_rune::pc::pipe(Setup { keep: false, ..Setup::default() }, std::io::empty(), std::io::sink()).unwrap();
    }
}

#[test]
fn damaged_frames() {
    // Longer than any message, broken off, and a stop without a number.
    for bytes in [&[1, 0, 0, 0, 255, 255, 255, 127][..], &[1, 0, 0], &[0xF0, 0xFF, 0, 0, 1, 0, 0, 0, 9]] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_hand-rune"))
            .arg("--serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(bytes).unwrap();
        let mut out = vec![];
        child.stdout.take().unwrap().read_to_end(&mut out).unwrap();
        assert!(!child.wait().unwrap().success());
    }
}
