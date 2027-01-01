//! Rune on a thread of the PC, and the screen of one app beside it.

use crate::sample::{Hand, NOW};
use crate::{Port, Setup, serve};
use hand_rune_abi::calls::Permissions;
use hand_rune_abi::host::{Asked, BUFFER, Origin, Phase, Session, usual};
use hand_rune_abi::link::{Link, LinkError, words};
use hand_rune_abi::msg::{MESSAGE_MAX, Purpose, RING_WORDS, Run};
use hand_rune_abi::page::Part;
use hand_rune_abi::view::{AppView, NoMap};
use hand_ui::tokens::screen::{HEIGHT, WIDTH};
use hand_ui::{Done, Gesture, Input, Key, Panel, Point, Status, TextTools, WORDS};
use std::boxed::Box;
use std::collections::VecDeque;
use std::format;
use std::io::{self, Read, Write};
use std::path::Path;
use std::string::String;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::vec;
use std::vec::Vec;

/// A thing to wait for.
#[derive(Debug, Default)]
struct Bell {
    rung: Mutex<bool>,
    changed: Condvar,
}

impl Bell {
    fn ring(&self) {
        *self.rung.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.changed.notify_all();
    }

    fn wait(&self, ms: u32) {
        let rung = self.rung.lock().unwrap_or_else(|e| e.into_inner());
        let wait = self.changed.wait_timeout_while(rung, Duration::from_millis(ms.into()), |r| !*r);
        *wait.unwrap_or_else(|e| e.into_inner()).0 = false;
    }
}

/// What both threads share.
#[derive(Debug)]
struct Wire {
    words: Vec<AtomicU32>,
    start: Instant,
    /// What [`Port::worked`] said last.
    worked: AtomicU64,
    /// How often Rune had nothing to do and began to wait.
    rests: AtomicU32,
    /// The time that programs see.
    clock: AtomicI64,
    /// It is the time at `start` and runs on; otherwise it stands still.
    runs: AtomicBool,
    to_rune: Bell,
    to_hand: Bell,
    over: AtomicBool,
    /// Something more urgent goes on.
    urgent: AtomicBool,
}

impl Wire {
    fn new(clock: i64, runs: bool) -> Self {
        Self {
            words: (0..words(RING_WORDS)).map(|_| AtomicU32::new(0)).collect(),
            start: Instant::now(),
            worked: AtomicU64::new(0),
            rests: AtomicU32::new(0),
            clock: AtomicI64::new(clock),
            runs: AtomicBool::new(runs),
            to_rune: Bell::default(),
            to_hand: Bell::default(),
            over: AtomicBool::new(false),
            urgent: AtomicBool::new(false),
        }
    }
}

/// Miri takes some thousand times as long for everything, and the limits of a program count time.
const SLOWER: u64 = if cfg!(miri) { 5000 } else { 1 };

impl Port for Wire {
    fn link(&self) -> Link<'_> {
        Link::join(&self.words).expect("made in `run`")
    }

    fn now(&self) -> u64 {
        self.start.elapsed().as_millis() as u64 / SLOWER
    }

    /// A PC with a lot to do may give this thread only now and then a moment.
    fn worked(&self) -> u64 {
        let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: it only writes the time into `t`.
        let ms = match unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) } {
            0 => (t.tv_sec as u64 * 1000 + t.tv_nsec as u64 / 1_000_000) / SLOWER,
            _ => self.now(),
        };
        self.worked.store(ms, Ordering::Relaxed);
        ms
    }

    fn clock(&self) -> i64 {
        let gone = if self.runs.load(Ordering::Relaxed) { self.now() as i64 / 1000 } else { 0 };
        self.clock.load(Ordering::Relaxed).saturating_add(gone)
    }

    fn wait(&self, ms: u32) {
        self.rests.fetch_add(1, Ordering::Release);
        self.to_rune.wait(ms);
    }

    fn wake(&self) {
        self.to_hand.ring();
    }

    fn give_way(&self) {
        while self.urgent.load(Ordering::Relaxed) && !self.over.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn is_over(&self) -> bool {
        self.over.load(Ordering::Relaxed)
    }
}

/// One app on an invented device.
#[derive(Debug)]
pub struct Stage<'a> {
    /// The app's name in the launcher.
    pub name: String,
    pub session: Session<'a>,
    pub hand: Hand,
    pub view: AppView,
    pub frame: [u32; WORDS],
    /// The last line that was shown for a moment.
    pub toast: Option<String>,
    status: Status,
    tools: TextTools,
    wire: &'a Wire,
    drawn: bool,
    again: Option<u64>,
}

/// The stack of the Rune thread, in bytes. Programs need about twice as much
/// here as on the device.
pub const STACK: usize = 512 * 1024;
/// What programs may believe to have, so that they end where they would end on
/// the device.
const LIKE_THE_DEVICE: usize = 128 * 1024;

/// Starts Rune, and gives `f` a stage for programs.
///
/// # Panics
///
/// If the PC has no thread left.
pub fn run<T>(setup: Setup, hand: Hand, f: impl FnOnce(&mut Stage<'_>) -> T) -> T {
    run_with_stack(setup, hand, STACK, f)
}

/// The same with another stack, to find out how much is needed.
///
/// # Panics
///
/// If the PC has no thread left.
pub fn run_with_stack<T>(setup: Setup, hand: Hand, stack: usize, f: impl FnOnce(&mut Stage<'_>) -> T) -> T {
    let wire = Wire::new(NOW, false);
    let link = Link::create(&wire.words).expect("the block is large enough");
    let mut buffers = [vec![0; BUFFER], vec![0; BUFFER]];
    let [a, b] = &mut buffers;
    /// Ends the thread also when `f` fails.
    struct End<'a>(&'a Wire);
    impl Drop for End<'_> {
        fn drop(&mut self) {
            self.0.over.store(true, Ordering::Relaxed);
            // The run, if one is at work, has any number but 0.
            self.0.to_rune.ring();
        }
    }
    std::thread::scope(|s| {
        let rune = std::thread::Builder::new().name("rune".into()).stack_size(stack);
        rune.spawn_scoped(s, || serve(&wire, Setup { stack: stack.min(LIKE_THE_DEVICE), ..setup })).expect("a thread");
        let end = End(&wire);
        let mut stage = Stage {
            session: Session::new(link, a, b),
            hand,
            view: AppView::new("App"),
            name: "App".into(),
            frame: [u32::MAX; WORDS],
            toast: None,
            status: Status { clock: "10:41".into(), percent: 82, ..Status::default() },
            tools: TextTools::default(),
            wire: &wire,
            drawn: false,
            again: None,
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut stage)));
        stage.session.stop(0);
        drop(end);
        match result {
            Ok(r) => r,
            Err(e) => std::panic::resume_unwind(e),
        }
    })
}

impl Stage<'_> {
    pub fn now(&self) -> u64 {
        self.wire.now()
    }

    /// Milliseconds that Rune's thread has had the processor, as of its last look.
    #[must_use]
    pub fn worked(&self) -> u64 {
        self.wire.worked.load(Ordering::Relaxed)
    }

    /// Whether Rune has to wait at the next chance, for something more urgent.
    pub fn urgent(&self, on: bool) {
        self.wire.urgent.store(on, Ordering::Relaxed);
    }

    /// Lets the program's clock go on.
    pub fn pass(&self, seconds: i64) {
        self.wire.clock.fetch_add(seconds, Ordering::Relaxed);
        self.wire.to_rune.ring();
    }

    /// Starts a program with the state that was kept last, and with all
    /// permissions to ask for.
    ///
    /// # Errors
    ///
    /// As [`Session::start`].
    pub fn start(&mut self, source: &str) -> Result<(), LinkError> {
        self.start_as(&usual(Purpose::Open), source, Hand::all(), Origin::Own)
    }

    /// The same with other limits, permissions, and from someone else.
    ///
    /// # Errors
    ///
    /// As [`Session::start`].
    pub fn start_as(
        &mut self,
        run: &Run<'_>,
        source: &str,
        uses: Permissions,
        origin: Origin,
    ) -> Result<(), LinkError> {
        let state = self.hand.state.clone();
        let run = Run { source, state: &state, seed: 7, hours24: true, ..*run };
        self.session.start(&run, uses, origin, &mut self.hand)?;
        self.view = AppView::new(&self.name);
        self.toast = None;
        self.drawn = false;
        self.wire.to_rune.ring();
        Ok(())
    }

    /// Takes messages, gives answers, and draws if something changed. True if
    /// it drew.
    pub fn work(&mut self) -> bool {
        let now = self.now();
        let seen = self.session.poll(&mut self.hand, now);
        let session = &mut self.session;
        while self.hand.deliver(|n, a| session.answer(n, a)) {}
        let due = self.again.is_some_and(|t| now >= t);
        let draw = seen || !self.drawn || due;
        if draw {
            self.draw(now);
        }
        self.wire.to_rune.ring();
        draw
    }

    fn draw(&mut self, now: u64) {
        if let Some(t) = self.session.take_toast() {
            self.toast = Some(t.as_str().into());
        }
        let mut panel = Panel(&mut self.frame);
        self.again = self.view.draw(&mut panel, &mut self.session, &mut self.hand, &self.status, &mut NoMap, now);
        self.drawn = true;
    }

    /// Works until `done`, at most ten seconds of Rune's own time. Gives
    /// whether it is done.
    pub fn until(&mut self, done: impl FnMut(&Self) -> bool) -> bool {
        self.until_worked(10_000, done)
    }

    /// Works until `done`, or until Rune's thread has had the processor for `ms`
    /// more: on a PC with a lot to do that takes much longer than `ms`. If it does
    /// not work at all, this gives up after some minutes.
    pub fn until_worked(&mut self, ms: u64, mut done: impl FnMut(&Self) -> bool) -> bool {
        let (now, worked) = (self.now(), self.worked());
        while !self.until_within(ms.min(100), &mut done) {
            let gone = self.now() - now;
            if gone > ms && (self.worked() > worked + ms || gone > ms + 120_000) {
                return false;
            }
        }
        true
    }

    /// Works until `done`, at most `ms`.
    pub fn until_within(&mut self, ms: u64, mut done: impl FnMut(&Self) -> bool) -> bool {
        let end = self.now() + ms;
        loop {
            self.work();
            if done(self) {
                return true;
            }
            if self.now() > end {
                return false;
            }
            self.wire.to_hand.wait(5);
        }
    }

    /// Works until the program has nothing to do any more: no news for a
    /// while, and the page shows the last event. A pause alone does not say
    /// that: on a PC with a lot to do, Rune may not even have begun. A loop without
    /// end is left after a second of its own time, a page that moves by itself after two.
    pub fn settle(&mut self) {
        let rests = |s: &Self| s.wire.rests.load(Ordering::Acquire);
        let mut quiet = (self.now(), self.worked(), rests(self));
        let begun = quiet;
        loop {
            // Asked before the messages are taken: what Rune sent before it
            // rested is then among them.
            let (now, worked, rested) = (self.now(), self.worked(), rests(self));
            if self.work() || self.session.phase() == Phase::Starting {
                quiet = (now, worked, rested);
            }
            // The first time it may have looked for messages before the last one
            // was sent.
            let rested = rested.wrapping_sub(quiet.2) >= 2 || worked > quiet.1 + 1000 || now > quiet.0 + 120_000;
            if rested && now >= quiet.0 + 60 {
                return;
            }
            // A page that changes by itself every 50 ms is never quiet.
            if rests(self).wrapping_sub(begun.2) >= 20 && now >= begun.0 + 2000 {
                return;
            }
            self.wire.to_hand.wait(5);
        }
    }

    /// Works for so long.
    pub fn wait(&mut self, ms: u64) {
        self.until_within(ms, |_| false);
    }

    /// Whether the program ended.
    #[must_use]
    pub fn is_over(&self) -> bool {
        matches!(self.session.phase(), Phase::Ended | Phase::Failed | Phase::Dead)
    }

    pub fn input(&mut self, i: Input) -> Done {
        let now = self.now();
        let done = self.view.input(i, &mut self.session, &mut self.hand, &self.status, &mut self.tools, now);
        self.drawn = false;
        self.wire.to_rune.ring();
        done
    }

    pub fn key(&mut self, k: Key) -> Done {
        self.input(Input::Key(k.into()))
    }

    pub fn keys(&mut self, text: &str) {
        for c in text.chars() {
            self.key(Key::Char(c));
        }
    }

    pub fn tap(&mut self, x: i32, y: i32) -> Done {
        let at = Point { x, y };
        self.input(Input::Touch(Gesture::Down(at)));
        self.input(Input::Touch(Gesture::Tap(at)))
    }

    pub fn hold(&mut self, x: i32, y: i32) -> Done {
        let at = Point { x, y };
        self.input(Input::Touch(Gesture::Down(at)));
        self.input(Input::Touch(Gesture::Hold(at)));
        self.input(Input::Touch(Gesture::Lift(at)))
    }

    /// Everything on the page as text, one line for each part or row.
    #[must_use]
    pub fn text(&self) -> String {
        let Some((page, _)) = self.session.page() else { return String::new() };
        let mut out = format!("= {}\n", page.head.title);
        if !page.tabs.is_empty() {
            let all: Vec<_> = page.tabs.collect();
            out += &format!("tabs {} {}\n", page.tab, all.join("|"));
        }
        for p in page.parts {
            out += &match p {
                Part::Text { text, .. } => format!("{text}\n"),
                Part::Line => "---\n".into(),
                Part::Progress(n) => format!("progress {n}\n"),
                Part::Field { label, text } | Part::Number { label, text, .. } => format!("{label}: {text}\n"),
                Part::Switch { label, on } => format!("{label}: {on}\n"),
                Part::Slider { label, value, .. } => format!("{label}: {value}\n"),
                Part::Pick { label, chosen, values } => {
                    format!("{label}: {}\n", chosen.and_then(|c| values.get(c.into())).unwrap_or("?"))
                }
                Part::List(l) if l.rows.is_empty() => format!("({})\n", l.empty),
                Part::List(l) => l
                    .rows
                    .map(|r| {
                        let tick = r.ticked.map_or("", |on| if on { "[x] " } else { "[ ] " });
                        let sub = if r.sub.is_empty() { String::new() } else { format!(" / {}", r.sub) };
                        let value = if r.value.is_empty() { String::new() } else { format!(" = {}", r.value) };
                        format!("{tick}{}{sub}{value}\n", r.text)
                    })
                    .collect(),
                Part::Map(m) => format!("map {} pins {} points\n", m.pins().count(), m.track().count()),
                Part::Canvas { strokes, .. } => format!("canvas {} steps\n", strokes.count()),
            };
        }
        let buttons: Vec<_> = page.buttons.collect();
        if !buttons.is_empty() {
            out += &format!("[{}]\n", buttons.join("] ["));
        }
        out
    }

    /// What lies over the page: a question, or a sentence for a moment.
    pub fn over(&self) -> String {
        let question = self.session.question().map(|q| match &q.what {
            Asked::Confirm { text, verb } => format!("? {text} [{verb}]\n"),
            Asked::Input { label, text } => format!("? {label}: {text}\n"),
            Asked::Permit { permission, what } => format!("? {} {what}\n", permission.name()),
        });
        let toast = self.toast.as_ref().map(|t| format!("! {t}\n"));
        question.unwrap_or_default() + &toast.unwrap_or_default()
    }

    /// Writes the screen as a picture.
    ///
    /// # Errors
    ///
    /// If the file cannot be written.
    pub fn save_png(&self, scale: u32, path: &Path) -> io::Result<()> {
        save_png(&self.frame, scale, path)
    }
}

/// The colour of a pixel: true for white.
#[must_use]
pub fn is_white(frame: &[u32; WORDS], x: i32, y: i32) -> bool {
    let i = (y * WIDTH + x) as usize;
    frame[i / 32].swap_bytes() >> (31 - i % 32) & 1 != 0
}

fn save_png(frame: &[u32; WORDS], scale: u32, path: &Path) -> io::Result<()> {
    let scale = scale.clamp(1, 8);
    let (w, h) = (WIDTH as u32 * scale, HEIGHT as u32 * scale);
    let mut data = Vec::with_capacity((w / 8 * h) as usize);
    for y in 0..h {
        let row = |x: u32| u8::from(is_white(frame, (x / scale) as i32, (y / scale) as i32));
        data.extend((0..w / 8).map(|b| (0..8).fold(0, |byte, i| byte << 1 | row(b * 8 + i))));
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut e = png::Encoder::new(io::BufWriter::new(std::fs::File::create(path)?), w, h);
    e.set_color(png::ColorType::Grayscale);
    e.set_depth(png::BitDepth::One);
    e.write_header()?.write_image_data(&data)?;
    Ok(())
}

/// Frames of [`pipe`] that are words of the link, not messages.
pub mod pipe_kind {
    /// `u32` run: ends it at once.
    pub const STOP: u16 = 0xFFF0;
    /// The owner chose Wait.
    pub const GO_ON: u16 = 0xFFF1;
    /// `i64` seconds since 1970 in the owner's time zone. Runs on from there.
    pub const CLOCK: u16 = 0xFFF2;
}

type Frames = VecDeque<(u16, Vec<u8>)>;

/// Runs Rune for a HandOS in another process, which has the other compiler:
/// messages go through `input` and `output`, each as `u16` kind, `u16` 0, `u32`
/// length and its bytes. Returns when `input` ends.
///
/// # Errors
///
/// When a pipe breaks, a frame is damaged, or Rune's thread has died.
///
/// # Panics
///
/// Never.
pub fn pipe(setup: Setup, mut input: impl Read + Send + 'static, mut output: impl Write) -> io::Result<()> {
    let utc = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    // Both threads may still be at work when this returns.
    let wire: &'static Wire = Box::leak(Box::new(Wire::new(utc, true)));
    let link = Link::create(&wire.words).expect("the block is large enough");
    let rune = std::thread::Builder::new().name("rune".into()).stack_size(STACK);
    let rune = rune.spawn(move || serve(wire, Setup { stack: LIKE_THE_DEVICE, ..setup }))?;

    // Stop has to get through while messages wait for room, so the reader
    // never waits for Rune.
    let queue: Arc<Mutex<Frames>> = Arc::default();
    let lock = |q: &Arc<Mutex<Frames>>, f: &mut dyn FnMut(&mut Frames)| {
        f(&mut q.lock().unwrap_or_else(|e| e.into_inner()));
    };
    let incoming = queue.clone();
    let reader = std::thread::Builder::new().name("input".into()).spawn(move || {
        let done = read_all(&mut input, wire, link, &mut |m| {
            let mut m = Some(m);
            lock(&incoming, &mut |q| q.extend(m.take()));
        });
        wire.over.store(true, Ordering::Relaxed);
        wire.to_rune.ring();
        wire.to_hand.ring();
        done
    })?;

    let broken = |e: LinkError| io::Error::other(format!("{e:?}"));
    let mut buf = vec![0; MESSAGE_MAX];
    let mut next: Option<(u16, Vec<u8>)> = None;
    loop {
        loop {
            if next.is_none() {
                lock(&queue, &mut |q| next = q.pop_front());
            }
            let Some((kind, b)) = &next else { break };
            match link.send(*kind, &[b]) {
                Ok(()) => next = None,
                Err(LinkError::Full) => break,
                Err(e) => return Err(broken(e)),
            }
            wire.to_rune.ring();
        }
        let mut any = false;
        while let Some((kind, len)) = link.receive(&mut buf).map_err(broken)? {
            write_frame(&mut output, kind, &buf[..len])?;
            any = true;
        }
        if any {
            output.flush()?;
            wire.to_rune.ring();
        }
        // The reader says `over` before it ends, and Rune may end first: so
        // look at Rune, and only then whether it was told to.
        let dead = rune.is_finished();
        if wire.over.load(Ordering::Relaxed) || reader.is_finished() {
            return reader.join().unwrap_or_else(|_| Err(io::Error::other("the reader has failed")));
        }
        if dead {
            return Err(io::Error::other("Rune's thread has died"));
        }
        wire.to_hand.wait(if next.is_some() { 5 } else { 200 });
    }
}

fn read_all(
    input: &mut impl Read,
    wire: &Wire,
    link: Link<'_>,
    message: &mut dyn FnMut((u16, Vec<u8>)),
) -> io::Result<()> {
    let bad = |_| io::Error::from(io::ErrorKind::InvalidData);
    while let Some((kind, b)) = read_frame(input)? {
        match kind {
            pipe_kind::STOP => link.stop(u32::from_le_bytes(b.as_slice().try_into().map_err(bad)?)),
            pipe_kind::GO_ON => link.go_on(),
            pipe_kind::CLOCK => {
                let now = i64::from_le_bytes(b.as_slice().try_into().map_err(bad)?);
                wire.clock.store(now.saturating_sub(wire.now() as i64 / 1000), Ordering::Relaxed);
            }
            _ => message((kind, b)),
        }
        wire.to_rune.ring();
        wire.to_hand.ring();
    }
    Ok(())
}

/// One frame of [`pipe`]; `None` at the end of the stream.
///
/// # Errors
///
/// When the stream breaks off, or the frame is longer than a message can be.
pub fn read_frame(input: &mut impl Read) -> io::Result<Option<(u16, Vec<u8>)>> {
    let mut head = [0; 8];
    if input.read(&mut head[..1])? == 0 {
        return Ok(None);
    }
    input.read_exact(&mut head[1..])?;
    let [k0, k1, _, _, len @ ..] = head;
    let len = u32::from_le_bytes(len) as usize;
    if len > MESSAGE_MAX {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut b = vec![0; len];
    input.read_exact(&mut b)?;
    Ok(Some((u16::from_le_bytes([k0, k1]), b)))
}

/// # Errors
///
/// When the stream breaks.
pub fn write_frame(output: &mut impl Write, kind: u16, b: &[u8]) -> io::Result<()> {
    output.write_all(&u32::from(kind).to_le_bytes())?;
    output.write_all(&(b.len() as u32).to_le_bytes())?;
    output.write_all(b)
}
