//! SSH behind the terminal, on `hand-ssh`.
//!
//! The screens and the connection live in different tasks. Between them is a
//! [`Line`]: the UI task calls [`Remote::exchange`](crate::remote::Remote)
//! whenever something was typed and whenever [`Line::news`] says so, and a
//! task with a large stack (55 KB if the feature `pq` is on) runs [`run`].
//!
//! Passwords and keys pass through the line in places of their own, which are
//! wiped as soon as they were read. What is typed and shown is wiped as well.
//!
//! The library below writes session data to `log` at the level `trace`. That
//! level is compiled out here, whatever the firmware's logger is set to.

use crate::remote::Wish;
use core::cell::RefCell;
use embassy_futures::select::{Either, select};
use embassy_sync::blocking_mutex::{Mutex, raw::RawMutex};
use embassy_sync::signal::Signal;
use embedded_io_async::{Read, Write};
use hand_apps::services::Link;
use hand_apps::strings::Strings;
use hand_ssh::key::PrivateKey;
use hand_ssh::known::{KnownHost, Verdict};
use hand_ssh::{Client, Config, Error, Event, Memory, Open, PublicKey, Random, Terminal, Time};
use hand_ui::{Str, text};
use zeroize::{Zeroize, Zeroizing};

// Features add up over a whole build, and somebody could turn it on again.
const _: () = assert!(log::STATIC_MAX_LEVEL as usize <= log::LevelFilter::Debug as usize, "sessions would be logged");

/// Prompts of one question that are answered; more of them is no login.
const PROMPTS: usize = 4;

/// The longest answer or password.
pub type Answer = Str<128>;

/// One that is wiped when it goes.
#[derive(Default)]
struct Wiped(Answer);

impl Drop for Wiped {
    fn drop(&mut self) {
        self.0.wipe();
    }
}

/// Bytes on their way. Those that were taken out are wiped.
struct Ring<const N: usize> {
    bytes: [u8; N],
    at: usize,
    len: usize,
}

impl<const N: usize> Ring<N> {
    const NEW: Self = Self { bytes: [0; N], at: 0, len: 0 };

    /// Takes in as much as there is room for.
    fn put(&mut self, from: &[u8]) -> usize {
        let n = from.len().min(N - self.len);
        for b in &from[..n] {
            self.bytes[(self.at + self.len) % N] = *b;
            self.len += 1;
        }
        n
    }

    /// The oldest bytes that lie side by side.
    fn first(&self) -> &[u8] {
        &self.bytes[self.at..(self.at + self.len).min(N)]
    }

    fn done(&mut self, n: usize) {
        let n = n.min(self.first().len());
        self.bytes[self.at..self.at + n].zeroize();
        (self.at, self.len) = ((self.at + n) % N, self.len - n);
    }

    fn clear(&mut self) {
        self.bytes.zeroize();
        (self.at, self.len) = (0, 0);
    }
}

/// Where to go, and what is needed there.
#[derive(Clone, Default)]
pub struct Target {
    pub address: Str<64>,
    pub port: u16,
    pub user: Str<32>,
    pub command: Str<64>,
    /// The host's key, if it is known.
    pub known: Option<[u8; 32]>,
    /// The key to log in with.
    pub seed: Option<Zeroizing<[u8; 32]>>,
    pub size: (usize, usize),
}

/// The key of a host: its address, its port, and the key.
pub type Learned = (Str<64>, u16, [u8; 32]);

struct State {
    typed: Ring<4096>,
    shown: Ring<8192>,
    target: Option<Target>,
    /// The present connection is to end.
    leave: bool,
    /// A host key was confirmed.
    agreed: bool,
    size: Option<(usize, usize)>,
    /// Wiped when it is read.
    answer: Answer,
    answered: bool,
    link: Option<Link>,
    /// With the address that it belongs to: the screens may have gone on to
    /// another host.
    learned: Option<Learned>,
}

/// What passes between the screens and the connection, 13 KB.
pub struct Line<M: RawMutex> {
    state: Mutex<M, RefCell<State>>,
    /// For the connection.
    poke: Signal<M, ()>,
    /// For the screens.
    news: Signal<M, ()>,
}

impl<M: RawMutex> Default for Line<M> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: RawMutex> Line<M> {
    #[must_use]
    pub const fn new() -> Self {
        let state = State {
            typed: Ring::NEW,
            shown: Ring::NEW,
            target: None,
            leave: false,
            agreed: false,
            size: None,
            answer: Str::new(),
            answered: false,
            link: None,
            learned: None,
        };
        Self { state: Mutex::new(RefCell::new(state)), poke: Signal::new(), news: Signal::new() }
    }

    fn with<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        self.state.lock(|s| f(&mut s.borrow_mut()))
    }

    /// Waits until the connection has something for the screens.
    pub async fn news(&self) {
        self.news.wait().await;
    }

    // -- the side of the screens ----------------------------------------------

    /// A wish of the screens. [`Wish::Open`] is for [`Line::open`], and
    /// [`Wish::Answer`] for [`Line::answer`].
    pub fn wish(&self, w: Wish) {
        self.with(|s| match w {
            Wish::Trust | Wish::Replace => s.agreed = true,
            Wish::Resize(columns, rows) => s.size = Some((columns, rows)),
            Wish::Close => (s.leave, s.target) = (true, None),
            Wish::Open(_) | Wish::Answer => {}
        });
        self.poke.signal(());
    }

    /// Leaves whatever there is and goes to `t`.
    pub fn open(&self, t: Target) {
        self.with(|s| {
            s.typed.clear();
            s.shown.clear();
            s.answer.wipe();
            (s.target, s.leave, s.agreed, s.answered) = (Some(t), true, false, false);
            (s.size, s.link, s.learned) = (None, None, None);
        });
        self.poke.signal(());
    }

    pub fn answer(&self, answer: &str) {
        self.with(|s| {
            s.answer.wipe();
            s.answer.push_str(answer);
            s.answered = true;
        });
        self.poke.signal(());
    }

    /// Takes what was typed; returns how much of it.
    pub fn typed(&self, bytes: &[u8]) -> usize {
        let n = self.with(|s| s.typed.put(bytes));
        if n > 0 {
            self.poke.signal(());
        }
        n
    }

    /// Hands over what the host sent, until there is no more.
    pub fn shown(&self, mut f: impl FnMut(&[u8])) {
        let mut buf = [0; 256];
        let mut any = false;
        loop {
            // The terminal works on it while nobody is kept waiting.
            let n = self.with(|s| {
                let n = s.shown.first().len().min(buf.len());
                buf[..n].copy_from_slice(&s.shown.first()[..n]);
                s.shown.done(n);
                n
            });
            if n == 0 {
                break;
            }
            any = true;
            f(&buf[..n]);
        }
        buf.zeroize();
        if any {
            self.poke.signal(());
        }
    }

    /// How the connection goes, if that has changed.
    pub fn link(&self) -> Option<Link> {
        self.with(|s| s.link.take())
    }

    /// A host has proven that this is its key: keep it.
    pub fn learned(&self) -> Option<Learned> {
        self.with(|s| s.learned.take())
    }

    // -- the side of the connection -------------------------------------------

    /// This key belongs to the host that the connection was opened to.
    fn learn(&self, t: &Target, key: [u8; 32]) {
        self.with(|s| s.learned = Some((t.address, t.port, key)));
        self.news.signal(());
    }

    fn tell(&self, l: Link) {
        // Whoever was asked to leave has nothing to tell any more.
        self.with(|s| {
            if !s.leave {
                s.link = Some(l);
            }
        });
        self.news.signal(());
    }

    /// Waits until `f` finds something.
    async fn wait<T>(&self, mut f: impl FnMut(&mut State) -> Option<T>) -> T {
        loop {
            if let Some(t) = self.with(&mut f) {
                return t;
            }
            self.poke.wait().await;
        }
    }

    /// `None`: leave.
    async fn unless_left<T>(&self, mut f: impl FnMut(&mut State) -> Option<T>) -> Option<T> {
        self.wait(|s| if s.leave { Some(None) } else { f(s).map(Some) }).await
    }
}

/// Opens connections, for example with `embassy-net`.
#[allow(async_fn_in_trait)] // it stays in one task
pub trait Dial {
    type Reader<'a>: Read
    where
        Self: 'a;
    type Writer<'a>: Write
    where
        Self: 'a;
    /// A TCP connection. `None`: there is no way to that address. The one
    /// before is closed by then. It may be dropped before it is done.
    async fn dial(&mut self, address: &str, port: u16) -> Option<(Self::Reader<'_>, Self::Writer<'_>)>;
}

/// What a connection works in, 29 KB. For PSRAM.
pub struct Buffers {
    input: [u8; 9000],
    output: [u8; 4096],
    window: [u8; 16 << 10],
}

impl Buffers {
    pub const NEW: Self = Self { input: [0; 9000], output: [0; 4096], window: [0; 16 << 10] };
}

/// How a connection was left.
enum End {
    /// By the wish of the person.
    Left,
    /// The shell has ended.
    Done,
    Failed(Error),
}

impl From<Error> for End {
    fn from(e: Error) -> Self {
        Self::Failed(e)
    }
}

/// Connects whenever the screens want that, one host at a time. It never
/// ends; run it in a task of its own.
pub async fn run<M: RawMutex, D: Dial, T: Time>(
    line: &Line<M>,
    dial: &mut D,
    time: &T,
    random: &mut (dyn Random + Send),
    buffers: &mut Buffers,
    words: &Strings,
) -> ! {
    loop {
        let mut t = line
            .wait(|s| {
                let t = s.target.take()?;
                s.leave = false;
                Some(t)
            })
            .await;
        line.tell(Link::Connecting);
        let dialled = select(dial.dial(&t.address, t.port), line.wait(|s| s.leave.then_some(()))).await;
        let socket = match dialled {
            Either::First(Some(s)) => s,
            Either::First(None) => {
                line.tell(Link::Closed(words.ssh_no_way.into()));
                continue;
            }
            Either::Second(()) => continue,
        };
        let memory = Memory { input: &mut buffers.input, output: &mut buffers.output, window: &mut buffers.window };
        let seed = t.seed.take();
        let cfg = Config::new(&t.address, t.port, &t.user);
        let mut c = match Client::new(socket, time, &mut *random, memory, cfg) {
            Ok(c) => c,
            Err(_) => {
                line.tell(Link::Closed(words.ssh_bad_host.into()));
                continue;
            }
        };
        let end = session(line, &mut c, &t, seed).await;
        match end {
            End::Left => {}
            End::Done => line.tell(Link::Closed(Str::new())),
            End::Failed(e) => line.tell(Link::Closed(why(e, c.last_words(), words))),
        }
        c.close().await;
    }
}

/// What to tell about the end of a connection. The server's own words stand
/// in quotation marks, since nobody has checked them.
fn why(e: Error, last_words: &str, s: &Strings) -> Str<48> {
    if !last_words.is_empty() {
        // Always with its end mark, however long it is.
        let mut t: Str<48> = text!("{} “", s.ssh_says);
        let shown = &last_words[..last_words.floor_char_boundary(48 - 6 - t.len())];
        t.push_str(shown);
        t.push_str(if shown.len() < last_words.len() { "…" } else { "" });
        t.push('”');
        return t;
    }
    s.ssh_errors[match e {
        Error::Closed | Error::Socket(_) | Error::Disconnected(_) => 0,
        Error::Timeout => 1,
        Error::Dead => 2,
        Error::Login => 3,
        Error::HostKey => 4,
        Error::NoCommon(_) | Error::NotSsh => 5,
        Error::Refused(_) => 6,
        Error::Random => 7,
        Error::Protocol | Error::TooLarge(_) | Error::Usage => 8,
    }]
    .into()
}

/// From the first byte to the last.
async fn session<R: Read, W: Write, T: Time, M: RawMutex>(
    line: &Line<M>,
    c: &mut Client<'_, R, W, T>,
    t: &Target,
    seed: Option<Zeroizing<[u8; 32]>>,
) -> End {
    if let Err(end) = login(line, c, t, seed).await {
        return end;
    }
    let size = line.with(|s| s.size.take()).unwrap_or(t.size);
    let terminal = Terminal { term: hand_term::TERM, columns: size.0 as u16, rows: size.1 as u16, erase: 0x7f };
    let what = if t.command.is_empty() { Open::Shell(terminal) } else { Open::CommandIn(terminal, &t.command) };
    // Not to be dropped half-way; it ends by itself if the server does not
    // answer.
    if let Err(e) = c.open(what).await {
        return End::Failed(e);
    }
    line.tell(Link::Open);
    match talk(line, c).await {
        Ok(end) => end,
        Err(e) => {
            // What came before the end is worth reading.
            rest(line, c).await;
            End::Failed(e)
        }
    }
}

async fn login<R: Read, W: Write, T: Time, M: RawMutex>(
    line: &Line<M>,
    c: &mut Client<'_, R, W, T>,
    t: &Target,
    mut seed: Option<Zeroizing<[u8; 32]>>,
) -> Result<(), End> {
    let mut asked = false;
    loop {
        let event = match select(c.next(), line.wait(|s| s.leave.then_some(()))).await {
            Either::First(e) => e?,
            Either::Second(()) => return Err(End::Left),
        };
        match event {
            Event::HostKey => {
                let known = t.known.and_then(|k| KnownHost::new(&t.address, t.port, PublicKey(k)));
                let verdict = c.check_host_key(known)?;
                let shown = c.host_key().ok_or(Error::HostKey)?.fingerprint();
                let print = text!("{shown}") as Str<64>;
                // Without "SHA256:", which says nothing to a person.
                let print = print.rsplit(':').next().unwrap_or("").into();
                let kind = "ED25519".into();
                line.with(|s| s.agreed = false);
                match verdict {
                    Verdict::Known => continue,
                    Verdict::Revoked => return Err(Error::HostKey.into()),
                    Verdict::New { .. } => line.tell(Link::NewKey { kind, print }),
                    Verdict::Changed { .. } => line.tell(Link::ChangedKey { kind, print }),
                }
                let agreed = |s: &mut State| core::mem::take(&mut s.agreed).then_some(());
                line.unless_left(agreed).await.ok_or(End::Left)?;
                if matches!(verdict, Verdict::New { .. }) {
                    c.trust_new_host()?;
                } else {
                    c.replace_host_key(&shown)?;
                }
            }
            Event::RememberHost => {
                if let Some(k) = c.host_key() {
                    line.learn(t, k.0);
                }
            }
            Event::Key => match seed.take() {
                Some(seed) => c.use_key(&PrivateKey::from_seed(&seed, ""))?,
                None => c.skip()?,
            },
            Event::Password => {
                let password = ask(line, Link::Password { again: core::mem::replace(&mut asked, true) }).await?;
                c.use_password(&password.0)?;
            }
            Event::Questions => {
                let mut prompts = [None; PROMPTS];
                let count = c.questions(|q| {
                    let head: Str<96> = text!("{} {}", q.title().trim(), q.text().trim());
                    for (to, (prompt, shown)) in prompts.iter_mut().zip(q.prompts()) {
                        *to = Some((question(&head, prompt), shown));
                    }
                    q.prompts().count()
                })?;
                if count > PROMPTS {
                    c.skip()?;
                    continue;
                }
                let mut answers = [const { Wiped(Str::new()) }; PROMPTS];
                for (to, (text, shown)) in answers.iter_mut().zip(prompts.into_iter().flatten()) {
                    *to = ask(line, Link::Question { text, shown }).await?;
                }
                let given = answers.each_ref().map(|a| a.0.as_str());
                c.answer(&given[..count])?;
            }
            Event::Data => pass(line, c),
            Event::LoggedIn => return Ok(()),
            _ => {}
        }
    }
}

/// What the server asks, in one text. If it does not fit, the prompt itself
/// is what must be read.
fn question(head: &str, prompt: &str) -> Str<96> {
    let mut out: Str<96> = Str::new();
    let (head, prompt) = (head.trim(), prompt.trim());
    let room = (96usize - 5).saturating_sub(prompt.len());
    if !head.is_empty() && room > 8 {
        out.push_str(&head[..head.floor_char_boundary(room)]);
        out.push_str(if out.len() < head.len() { "… " } else { " " });
    }
    out.push_str(prompt);
    // It is a line of text and nothing else.
    let mut plain = Str::new();
    out.chars().for_each(|c| plain.push(if c.is_control() { ' ' } else { c }));
    plain
}

async fn ask<M: RawMutex>(line: &Line<M>, l: Link) -> Result<Wiped, End> {
    line.with(|s| {
        s.answer.wipe();
        s.answered = false;
    });
    line.tell(l);
    let answer = |s: &mut State| {
        core::mem::take(&mut s.answered).then(|| {
            let mut a = Wiped::default();
            a.0.push_str(&s.answer);
            s.answer.wipe();
            a
        })
    };
    line.unless_left(answer).await.ok_or(End::Left)
}

/// Gives the screens what has arrived, as much as they have room for.
fn pass<R: Read, W: Write, T: Time, M: RawMutex>(line: &Line<M>, c: &mut Client<'_, R, W, T>) {
    let mut buf = [0; 512];
    loop {
        let room = line.with(|s| s.shown.bytes.len() - s.shown.len).min(buf.len());
        let (n, _) = c.try_read(&mut buf[..room]);
        if n == 0 {
            break;
        }
        line.with(|s| s.shown.put(&buf[..n]));
        line.news.signal(());
    }
    buf.zeroize();
}

/// Waits until everything that has arrived was shown.
async fn rest<R: Read, W: Write, T: Time, M: RawMutex>(line: &Line<M>, c: &mut Client<'_, R, W, T>) {
    pass(line, c);
    while c.available() > 0 {
        if line.unless_left(|s| (s.shown.len < s.shown.bytes.len()).then_some(())).await.is_none() {
            return;
        }
        pass(line, c);
    }
}

/// The open shell, until it ends or is left.
async fn talk<R: Read, W: Write, T: Time, M: RawMutex>(
    line: &Line<M>,
    c: &mut Client<'_, R, W, T>,
) -> Result<End, Error> {
    let mut buf = Zeroizing::new([0; 256]);
    // The server takes no more for now.
    let mut full = false;
    loop {
        pass(line, c);
        while !full {
            let n = line.with(|s| {
                let n = s.typed.first().len().min(buf.len());
                buf[..n].copy_from_slice(&s.typed.first()[..n]);
                n
            });
            if n == 0 {
                break;
            }
            let sent = c.try_write(&buf[..n])?;
            line.with(|s| s.typed.done(sent));
            full = sent < n;
            line.news.signal(());
        }
        let (leave, size) = line.with(|s| (s.leave, s.size.take()));
        if leave {
            return Ok(End::Left);
        }
        if let Some((columns, rows)) = size {
            c.resize(columns as u16, rows as u16);
        }
        match select(c.next(), line.poke.wait()).await {
            Either::First(Ok(Event::Finished)) => {
                rest(line, c).await;
                return Ok(End::Done);
            }
            Either::First(Ok(Event::Writable)) => full = false,
            Either::First(e) => _ = e?,
            Either::Second(()) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_keeps_the_order_and_no_trace() {
        let mut r = Ring::<8>::NEW;
        let mut out = std::vec::Vec::new();
        for piece in [&b"abcde"[..], b"fghij", b"klm", b"n"] {
            let mut at = 0;
            while at < piece.len() {
                at += r.put(&piece[at..]);
                let n = r.first().len().min(3);
                out.extend_from_slice(&r.first()[..n]);
                r.done(n);
            }
        }
        while r.len > 0 {
            out.push(r.first()[0]);
            r.done(1);
        }
        assert_eq!(out, b"abcdefghijklmn");
        assert_eq!(r.bytes, [0; 8]);
    }

    /// The owner accepts the key of one host and opens another one, before
    /// the first connection has noticed.
    #[test]
    fn a_key_stays_with_its_host() {
        use crate::remote::{Paper, Remote};
        use hand_apps::services::{Console as _, HostForm};
        let mut paper = Box::new(Paper::new());
        let mut remote = Remote::new(&mut paper);
        let line = Line::<embassy_sync::blocking_mutex::raw::NoopRawMutex>::new();
        for (i, name) in ["a.example.org", "b.example.org"].into_iter().enumerate() {
            let form = HostForm { name: name.into(), address: name.into(), port: 22, ..HostForm::default() };
            assert!(remote.hosts.set(i, &form));
        }
        let at = |r: &Remote<'_>, a: &str| (0..2).find(|i| r.hosts.get(*i).unwrap().form.address == a).unwrap();
        let open = |r: &mut Remote<'_>, a: &str| {
            let i = at(r, a);
            r.connect(i);
            r.exchange(&line, |_| None);
            line.with(|s| s.target.take()).unwrap()
        };
        let first = open(&mut remote, "a.example.org");
        let _second = open(&mut remote, "b.example.org");
        line.learn(&first, [7; 32]);
        remote.exchange(&line, |_| None);
        assert_eq!(remote.hosts.known("a.example.org", 22), Some([7; 32]));
        assert_eq!(remote.hosts.known("b.example.org", 22), None);
    }

    #[test]
    fn the_prompt_wins_over_the_text_around_it() {
        assert_eq!(question("", "Password: "), "Password:");
        assert_eq!(question("Two steps", "Code:\u{1b}[2J"), "Two steps Code: [2J");
        let long = "x".repeat(200);
        let q = question(&long, "One-time code: ");
        assert!(q.ends_with("x… One-time code:") && q.len() <= 96);
        assert_eq!(question("Notice", &long).len(), 96);
    }
}
