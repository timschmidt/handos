//! SSH behind the terminal, on `hand-ssh`.
//!
//! The screens and the connection live in different tasks. Between them is a
//! [`Line`]: the UI task calls [`Remote::exchange`](crate::remote::Remote)
//! whenever something was typed and whenever [`Line::news`] says so, and a
//! task with a large stack (56 KB if the feature `pq` is on) runs [`run`].
//!
//! Passwords and keys pass through the line in places of their own, which are
//! wiped as soon as they were read. What is typed and shown is wiped as well.
//!
//! The library below writes session data to `log` at the level `trace`. That
//! level is compiled out here, whatever the firmware's logger is set to.

use crate::far;
use crate::remote::Wish;
use core::cell::RefCell;
use embassy_futures::select::{Either, select};
use embassy_sync::blocking_mutex::{Mutex, raw::RawMutex};
use embassy_sync::signal::Signal;
use embedded_io_async::{Read, Write};
use hand_apps::services::{Exchange, Link};
use hand_apps::strings::Strings;
use hand_ssh::key::PrivateKey;
use hand_ssh::known::{KnownHost, Verdict};
use hand_ssh::sftp::{Sftp, SftpError};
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
pub(crate) struct Ring<const N: usize> {
    bytes: [u8; N],
    at: usize,
    len: usize,
}

impl<const N: usize> Ring<N> {
    pub(crate) const NEW: Self = Self { bytes: [0; N], at: 0, len: 0 };

    pub(crate) fn room(&self) -> usize {
        N - self.len
    }

    /// Takes in as much as there is room for.
    pub(crate) fn put(&mut self, from: &[u8]) -> usize {
        let from = &from[..from.len().min(self.room())];
        // The first part reaches to the end of the memory at most.
        let end = (self.at + self.len) % N;
        let (a, b) = from.split_at(from.len().min(N - end));
        self.bytes[end..end + a.len()].copy_from_slice(a);
        self.bytes[..b.len()].copy_from_slice(b);
        self.len += from.len();
        from.len()
    }

    /// Hands out the oldest bytes, as many as fit and lie side by side.
    pub(crate) fn take(&mut self, to: &mut [u8]) -> usize {
        let n = self.copy(to);
        self.done(n);
        n
    }

    /// The same, but they stay.
    fn copy(&self, to: &mut [u8]) -> usize {
        let from = self.first();
        let n = from.len().min(to.len());
        to[..n].copy_from_slice(&from[..n]);
        n
    }

    /// The oldest bytes that lie side by side.
    pub(crate) fn first(&self) -> &[u8] {
        &self.bytes[self.at..(self.at + self.len).min(N)]
    }

    pub(crate) fn done(&mut self, n: usize) {
        let n = n.min(self.first().len());
        self.bytes[self.at..self.at + n].zeroize();
        (self.at, self.len) = ((self.at + n) % N, self.len - n);
    }

    pub(crate) fn clear(&mut self) {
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
    /// The owner wants no question if it protects against no quantum computer.
    pub old_is_fine: bool,
    pub size: (usize, usize),
    /// For the files of the host, and not for a shell.
    pub files: bool,
}

/// The key of a host: its address, its port, and the key.
pub type Learned = (Str<64>, u16, [u8; 32]);

struct State {
    typed: Ring<1024>,
    shown: Ring<8192>,
    target: Option<Target>,
    /// The present connection is to end.
    leave: bool,
    /// There is one, or what is left of it.
    busy: bool,
    /// The key to log in with. It lies here and nowhere else until the moment
    /// that it is used, and is overwritten here: what is moved from one future
    /// into the next leaves a copy behind, which nobody wipes.
    key: [u8; 32],
    key_waits: bool,
    /// It has a key of the vault, or waits for its turn with one.
    has_key: bool,
    /// What was asked about the host was confirmed.
    agreed: bool,
    size: Option<(usize, usize)>,
    /// Wiped when it is read.
    answer: Answer,
    answered: bool,
    link: Option<Link>,
    /// With the address that it belongs to: the screens may have gone on to
    /// another host.
    learned: Option<Learned>,
    exchange: Option<(Str<64>, u16, Exchange)>,
}

impl State {
    fn forget_key(&mut self) {
        self.key.zeroize();
        self.key_waits = false;
    }

    /// Nobody will read it any more. Often it is a password.
    fn forget_answer(&mut self) {
        self.answer.wipe();
        self.answered = false;
    }
}

/// What passes between the screens and the connection, 10 KB.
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
            busy: false,
            key: [0; 32],
            key_waits: false,
            has_key: false,
            agreed: false,
            size: None,
            answer: Str::new(),
            answered: false,
            link: None,
            learned: None,
            exchange: None,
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
            Wish::Trust | Wish::Replace | Wish::Anyway => s.agreed = true,
            Wish::Resize(columns, rows) => s.size = Some((columns, rows)),
            Wish::Close => {
                (s.leave, s.target) = (true, None);
                s.forget_key();
                s.forget_answer();
                s.shown.clear();
            }
            Wish::Open(_) | Wish::Answer => {}
        });
        self.poke.signal(());
    }

    /// Leaves whatever there is and goes to `t`, to log in with the key of this
    /// `seed`, if there is one.
    pub fn open(&self, t: Target, seed: Option<&[u8; 32]>) {
        self.with(|s| {
            s.typed.clear();
            s.shown.clear();
            s.answer.wipe();
            s.key.zeroize();
            if let Some(seed) = seed {
                s.key.copy_from_slice(seed);
            }
            (s.key_waits, s.has_key) = (seed.is_some(), seed.is_some());
            (s.target, s.leave, s.agreed, s.answered) = (Some(t), true, false, false);
            (s.size, s.link, s.learned, s.exchange) = (None, None, None, None);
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

    /// The vault is locked. Nothing out of it may wait here for a login: that
    /// ends, and says `why`. A session that is open has no key any more.
    pub fn lock(&self, why: &str) {
        let had = self.with(|s| {
            let had = core::mem::take(&mut s.has_key);
            if had {
                s.forget_key();
                s.forget_answer();
                (s.leave, s.target, s.link) = (true, None, Some(Link::Closed(why.into())));
            }
            had
        });
        if had {
            self.poke.signal(());
            self.news.signal(());
        }
    }

    /// Whether a connection has something of the owner's in its memory. The
    /// screens hear of the end by [`Line::news`].
    pub fn is_busy(&self) -> bool {
        self.with(|s| s.busy || s.target.is_some())
    }

    /// Takes what was typed; returns how much of it.
    pub fn typed(&self, bytes: &[u8]) -> usize {
        let n = self.with(|s| s.typed.put(bytes));
        if n > 0 {
            self.poke.signal(());
        }
        n
    }

    /// Hands over what the host sent, until there is no more or `f` takes
    /// less than it got. The rest waits here, and so does the host once this is
    /// full; [`Line::news`] tells of it again at once.
    pub fn shown(&self, mut f: impl FnMut(&[u8]) -> usize) {
        let mut buf = [0; 256];
        let mut any = false;
        loop {
            // The terminal works on it while nobody is kept waiting.
            let n = self.with(|s| s.shown.copy(&mut buf));
            if n == 0 {
                break;
            }
            let took = f(&buf[..n]).min(n);
            any |= took > 0;
            self.with(|s| s.shown.done(took));
            if took < n {
                self.news.signal(());
                break;
            }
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

    /// The way in which a host, at its address and port, has agreed on keys.
    pub fn agreed_by(&self) -> Option<(Str<64>, u16, Exchange)> {
        self.with(|s| s.exchange.take())
    }

    // -- the side of the connection -------------------------------------------

    /// This key belongs to the host that the connection was opened to.
    fn learn(&self, t: &Target, key: [u8; 32]) {
        self.with(|s| s.learned = Some((t.address, t.port, key)));
        self.news.signal(());
    }

    /// `t` has proven who it is, and agreed on keys in this way.
    fn used(&self, t: &Target, exchange: Exchange) {
        self.with(|s| s.exchange = Some((t.address, t.port, exchange)));
        self.news.signal(());
    }

    /// There must be room for it. Nothing of a host that was left is shown:
    /// the terminal may belong to the next one already.
    fn show(&self, bytes: &[u8]) {
        self.with(|s| {
            if !s.leave {
                s.shown.put(bytes);
            }
        });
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
    /// Closes the connection, if there is one. What was written still goes out.
    fn close(&mut self);
}

/// What a connection works in, 21 KB. For PSRAM.
pub struct Buffers {
    input: [u8; 9000],
    output: [u8; 4096],
    window: [u8; 8 << 10],
}

impl Buffers {
    pub const NEW: Self = Self { input: [0; 9000], output: [0; 4096], window: [0; 8 << 10] };
}

/// How a connection was left.
enum End {
    /// By the wish of the person.
    Left,
    /// The shell has ended.
    Done,
    /// The host lets nobody at its files, or not in this way.
    NoFiles,
    Failed(Error),
}

impl From<Error> for End {
    fn from(e: Error) -> Self {
        Self::Failed(e)
    }
}

/// Connects whenever the screens want that, one host at a time. It never
/// ends; run it in a task of its own. For each session that is to be open at
/// the same time there is one of these, with its own line and buffers.
pub async fn run<M: RawMutex, D: Dial, T: Time>(
    line: &Line<M>,
    files: &far::Line,
    dial: &mut D,
    time: &T,
    random: &mut (dyn Random + Send),
    buffers: &mut Buffers,
    words: &Strings,
) -> ! {
    loop {
        let t = line
            .wait(|s| {
                let t = s.target.take()?;
                (s.leave, s.busy) = (false, true);
                Some(t)
            })
            .await;
        line.tell(Link::Connecting);
        let end = connect((line, files), &mut *dial, time, &mut *random, buffers, words, t).await;
        dial.close();
        line.with(|s| {
            // Its key is wiped, unless the next one waits with another.
            if s.target.is_none() {
                s.has_key = false;
                s.forget_key();
            }
            s.busy = false;
            // The host may have gone while it was typed. The next one has not
            // asked yet.
            s.forget_answer();
            // For the next one this is empty already, and may be in use.
            if s.leave && s.target.is_none() {
                s.typed.clear();
                s.shown.clear();
            }
        });
        if let Some(why) = end {
            line.tell(Link::Closed(why));
        }
        line.news.signal(());
    }
}

/// One connection from beginning to end. Why it has ended, unless the person
/// has left it.
async fn connect<M: RawMutex, D: Dial, T: Time>(
    (line, files): (&Line<M>, &far::Line),
    dial: &mut D,
    time: &T,
    random: &mut (dyn Random + Send),
    buffers: &mut Buffers,
    words: &Strings,
    t: Target,
) -> Option<Str<48>> {
    let socket = match select(dial.dial(&t.address, t.port), line.wait(|s| s.leave.then_some(()))).await {
        Either::First(Some(s)) => s,
        Either::First(None) => return Some(words.ssh_no_way.into()),
        Either::Second(()) => return None,
    };
    let memory = Memory { input: &mut buffers.input, output: &mut buffers.output, window: &mut buffers.window };
    let cfg = Config::new(&t.address, t.port, &t.user);
    let mut client = None;
    begin(&mut client, socket, time, random, memory, cfg);
    let Some(c) = &mut client else { return Some(words.ssh_bad_host.into()) };
    let end = session(line, files, c, &time, &t).await;
    let why = match end {
        End::Left => None,
        End::Done => Some(Str::new()),
        End::NoFiles => Some(words.far_none.into()),
        // Keys that were typed into a dead line must not seem to have arrived.
        End::Failed(Error::Closed | Error::Socket(_) | Error::Dead)
            if !t.files && (c.is_unheard() || line.with(|s| s.typed.len > 0)) =>
        {
            Some(words.ssh_typing_lost.into())
        }
        End::Failed(e) => Some(why(e, c.last_words(), words)),
    };
    c.close().await;
    why
}

/// Not in the future: what is made there and then moved lies on the stack below
/// everything that the connection does later.
#[inline(never)]
fn begin<'a, R: Read, W: Write, T: Time>(
    to: &mut Option<Client<'a, R, W, T>>,
    socket: (R, W),
    time: T,
    random: &'a mut (dyn Random + Send),
    memory: Memory<'a>,
    cfg: Config<'a>,
) {
    *to = Client::new(socket, time, random, memory, cfg).ok();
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
        Error::KeyExchange => 9,
        Error::Protocol | Error::TooLarge(_) | Error::Usage => 8,
    }]
    .into()
}

/// From the first byte to the last.
async fn session<R: Read, W: Write, T: Time, M: RawMutex>(
    line: &Line<M>,
    files: &far::Line,
    c: &mut Client<'_, R, W, T>,
    time: &T,
    t: &Target,
) -> End {
    if let Err(end) = login(line, c, t).await {
        return end;
    }
    if t.files {
        return browse(line, files, c, time, t).await;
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

/// The files of the host, until the connection ends or is left.
async fn browse<R: Read, W: Write, T: Time, M: RawMutex>(
    line: &Line<M>,
    files: &far::Line,
    c: &mut Client<'_, R, W, T>,
    time: &T,
    t: &Target,
) -> End {
    let mut sftp = match Sftp::start(c).await {
        Ok(s) => s,
        Err(SftpError::Connection(e)) if !matches!(e, Error::Refused(_)) => return End::Failed(e),
        Err(_) => return End::NoFiles,
    };
    far::reset(files).await;
    line.tell(Link::Open);
    let who: Str<110> = text!("{}@{}:{}", t.user, t.address, t.port);
    let work = far::serve(files, &mut sftp, time, &who, || line.news.signal(()));
    match select(work, line.wait(|s| s.leave.then_some(()))).await {
        Either::First(e) => End::Failed(e),
        Either::Second(()) => End::Left,
    }
}

async fn login<R: Read, W: Write, T: Time, M: RawMutex>(
    line: &Line<M>,
    c: &mut Client<'_, R, W, T>,
    t: &Target,
) -> Result<(), End> {
    let (mut asked, mut signed, mut warned) = (false, false, false);
    loop {
        let event = match select(c.next(), line.wait(|s| s.leave.then_some(()))).await {
            Either::First(e) => e?,
            Either::Second(()) => return Err(End::Left),
        };
        if core::mem::take(&mut signed) {
            // The server has answered to the key, and nothing of it is left.
            line.with(|s| s.has_key &= s.target.is_some());
        }
        // Before anything is sent that nobody else should ever read. A new key
        // of the host is kept by then.
        let secret = matches!(event, Event::Key | Event::Password | Event::Questions | Event::LoggedIn);
        if secret && !core::mem::replace(&mut warned, true) {
            check_exchange(line, c.exchange(), t).await?;
        }
        match event {
            Event::HostKey => {
                let known = t.known.and_then(|k| KnownHost::new(&t.address, t.port, PublicKey(k)));
                let verdict = c.check_host_key(known)?;
                let shown = c.host_key().ok_or(Error::HostKey)?.fingerprint();
                let print = text!("{shown}") as Str<64>;
                // Without "SHA256:", which says nothing to a person.
                let print = print.rsplit(':').next().unwrap_or("").into();
                let kind = "ED25519".into();
                match verdict {
                    Verdict::Known => continue,
                    Verdict::Revoked => return Err(Error::HostKey.into()),
                    Verdict::New { .. } => confirm(line, Link::NewKey { kind, print }).await?,
                    Verdict::Changed { .. } => confirm(line, Link::ChangedKey { kind, print }).await?,
                }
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
            Event::Key => {
                signed = use_key(line, c)?;
                if !signed {
                    c.skip()?;
                }
            }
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

/// Asks about a host whose keys are agreed on without protection against
/// quantum computers, unless the owner has said that this one is fine.
async fn check_exchange<M: RawMutex>(line: &Line<M>, x: Option<hand_ssh::Exchange>, t: &Target) -> Result<(), End> {
    let x = match x {
        Some(hand_ssh::Exchange::MlKem) => Exchange::MlKem,
        Some(hand_ssh::Exchange::Sntrup) => Exchange::Sntrup,
        _ => Exchange::X25519,
    };
    line.used(t, x);
    // Without the feature it would be the device that is behind.
    if !cfg!(feature = "pq") || x.is_quantum_safe() || t.old_is_fine {
        return Ok(());
    }
    confirm(line, Link::OldExchange).await
}

/// Shows `l`, and waits until a person has agreed to it.
async fn confirm<M: RawMutex>(line: &Line<M>, l: Link) -> Result<(), End> {
    line.with(|s| s.agreed = false);
    line.tell(l);
    let agreed = |s: &mut State| core::mem::take(&mut s.agreed).then_some(());
    line.unless_left(agreed).await.ok_or(End::Left)
}

/// Hands over the key, if there is one. Not in a future, so that no copy gets
/// into its memory; the stack is wiped when the vault is locked.
#[inline(never)]
fn use_key<R: Read, W: Write, T: Time, M: RawMutex>(line: &Line<M>, c: &mut Client<'_, R, W, T>) -> Result<bool, End> {
    let key = line.with(|s| {
        // With `leave` it is the one of the next host already.
        let key = (s.key_waits && !s.leave).then(|| PrivateKey::from_seed(&s.key, ""));
        if key.is_some() {
            s.forget_key();
        }
        key
    });
    let Some(key) = key else { return Ok(false) };
    c.use_key(&key)?;
    Ok(true)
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
    line.with(State::forget_answer);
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
        line.show(&buf[..n]);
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
            let n = line.with(|s| s.typed.copy(&mut *buf));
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
            assert_eq!(r.session_in_use(), 0);
            r.exchange(0, &line, None, |_| None, true, 0);
            line.with(|s| s.target.take()).unwrap()
        };
        let first = open(&mut remote, "a.example.org");
        remote.disconnect();
        let _second = open(&mut remote, "b.example.org");
        line.learn(&first, [7; 32]);
        remote.exchange(0, &line, None, |_| None, true, 0);
        assert_eq!(remote.hosts.known("a.example.org", 22), Some([7; 32]));
        assert_eq!(remote.hosts.known("b.example.org", 22), None);
    }

    fn target() -> Target {
        Target { address: "a.example.org".into(), port: 22, ..Target::default() }
    }

    /// The first host still talks when the owner has gone on.
    #[test]
    fn a_host_that_was_left_shows_nothing() {
        let line = Line::<embassy_sync::blocking_mutex::raw::NoopRawMutex>::new();
        let seen = || {
            let mut all = std::vec::Vec::new();
            line.shown(|b| {
                all.extend_from_slice(b);
                b.len()
            });
            all
        };
        line.show(b"one");
        assert_eq!(seen(), b"one");
        for go in [|l: &Line<_>| l.open(target(), None), |l: &Line<_>| l.wish(Wish::Close)] {
            line.with(|s| s.leave = false);
            line.show(b"two");
            go(&line);
            line.show(b"three");
            assert_eq!(seen(), b"");
        }
    }

    #[test]
    fn no_key_waits_behind_a_lock() {
        let line = Line::<embassy_sync::blocking_mutex::raw::NoopRawMutex>::new();
        line.open(target(), None);
        line.lock("why");
        assert!(line.is_busy() && line.link().is_none(), "it has nothing of the vault");
        line.open(target(), Some(&[7; 32]));
        line.lock("why");
        assert!(!line.is_busy() && line.with(|s| s.target.is_none() && s.leave && !s.key_waits && s.key == [0; 32]));
        assert_eq!(line.link(), Some(Link::Closed("why".into())));
        line.lock("why");
        assert_eq!(line.link(), None, "once is enough");
    }

    type Here = Line<embassy_sync::blocking_mutex::raw::NoopRawMutex>;

    /// A terminal with a shell on its other side.
    fn connected(paper: &mut crate::remote::Paper) -> crate::remote::Remote<'_> {
        use hand_apps::services::Console as _;
        let mut remote = crate::remote::Remote::new(paper);
        let address = "example.org".into();
        assert!(remote.set_host(0, &hand_apps::services::HostForm { address, ..Default::default() }));
        assert!(remote.connect(0));
        _ = remote.take_wish();
        remote.set_link(Link::Open);
        remote
    }

    /// Everything that has room, again and again.
    fn flood(line: &Here, with: &[u8]) {
        while line.with(|s| s.shown.room() >= with.len()) {
            line.show(with);
        }
    }

    /// The dearest there is: each few bytes fill the screen anew.
    #[test]
    fn keys_go_first_in_a_flood() {
        use hand_apps::services::Console as _;
        use hand_ui::Key;
        let (mut paper, line) = (Box::new(crate::remote::Paper::new()), Here::new());
        let mut remote = connected(&mut paper);
        for dear in ["\u{65e5}\x1b[65535b", "\x1b[4hx\x1b[65535b", "\x1b[65535S", "\x1b[2J\x1b[H\x1b[65535L"] {
            flood(&line, dear.as_bytes());
            let all = line.with(|s| s.shown.len);
            let took = |remote: &mut crate::remote::Remote<'_>, seen| {
                let before = line.with(|s| s.shown.len);
                line.news.reset();
                remote.exchange(0, &line, None, |_| None, seen, 0);
                assert!(line.news.signaled(), "it goes on by itself");
                before - line.with(|s| s.shown.len)
            };
            remote.type_key(Key::Ctrl('c'));
            let seen = took(&mut remote, true);
            // It has not waited for what the host sent.
            assert_eq!(line.with(|s| (s.typed.first().to_vec(), s.typed.clear()).0), [3], "{dear:?}");
            assert!((1..all / 2).contains(&seen), "{seen} of {all} bytes of {dear:?} in one round");
            assert!(took(&mut remote, false) <= seen);
            line.with(|s| s.shown.clear());
        }
        // Plain text comes as fast as before.
        line.show(b"\x1bc");
        flood(&line, b"A line of text, as programs write it\r\n");
        line.news.reset();
        remote.exchange(0, &line, None, |_| None, true, 0);
        assert!(!line.news.signaled() && line.with(|s| s.shown.len) == 0);
        // Whoever leaves waits for nothing.
        flood(&line, b"x\x1b[65535b");
        remote.disconnect();
        remote.exchange(0, &line, None, |_| None, true, 0);
        assert!(line.with(|s| s.leave && s.shown.len == 0));
    }

    #[test]
    fn questions_leave_room_for_keys() {
        use hand_apps::services::Console as _;
        use hand_ui::Key;
        let (mut paper, line) = (Box::new(crate::remote::Paper::new()), Here::new());
        let mut remote = connected(&mut paper);
        // The connection takes nothing away: the host does not read.
        for _ in 0..20 {
            flood(&line, b"\x1b[c");
            remote.exchange(0, &line, None, |_| None, true, 0);
        }
        assert_eq!(line.with(|s| s.typed.room()), 0);
        let before = remote.outgoing().len();
        (0..100).for_each(|_| remote.type_key(Key::Ctrl('c')));
        assert_eq!(remote.outgoing()[before..], [3; 100]);
    }

    /// A program says that it is in the middle of a picture, and never that
    /// this is complete.
    #[test]
    fn a_picture_is_not_held_back_for_ever() {
        let (mut paper, line) = (Box::new(crate::remote::Paper::new()), Here::new());
        let mut remote = connected(&mut paper);
        let mut at = |ms, bytes: &[u8]| {
            line.show(bytes);
            (remote.exchange(0, &line, None, |_| None, true, ms), remote.due())
        };
        assert_eq!(at(1000, b"one"), (true, None));
        assert_eq!(at(1000, b"\x1b[?2026htwo"), (false, Some(1500)));
        assert_eq!(at(1200, b"three"), (false, Some(1500)));
        assert_eq!(at(1500, b""), (true, None));
        // Nothing new, so there is nothing to wait for.
        assert_eq!(at(1600, b""), (false, None));
        assert_eq!(at(1700, b"four"), (false, Some(2200)));
        assert_eq!(at(1800, b"\x1b[?2026l"), (true, None));
    }

    /// The owner leaves, or the device is locked, before the connection has
    /// read what was typed.
    #[test]
    fn no_password_waits_for_nobody() {
        for go in [|l: &Line<_>| l.wish(Wish::Close), |l: &Line<_>| l.lock("why")] {
            let line = Line::<embassy_sync::blocking_mutex::raw::NoopRawMutex>::new();
            line.open(target(), Some(&[7; 32]));
            line.answer("correct horse");
            assert!(line.with(|s| s.answered && s.answer == "correct horse"));
            go(&line);
            assert!(line.with(|s| !s.answered && s.answer.is_empty()));
        }
    }

    /// The same while the terminal still has it.
    #[test]
    fn no_password_waits_in_the_terminal() {
        use crate::remote::{Paper, Remote};
        use hand_apps::services::{Console as _, HostForm};
        for go in [|r: &mut Remote<'_>| r.disconnect(), |r: &mut Remote<'_>| r.reconnect()] {
            let mut paper = Box::new(Paper::new());
            let mut remote = Remote::new(&mut paper);
            assert!(remote.hosts.set(0, &HostForm { address: "a.example.org".into(), ..HostForm::default() }));
            remote.connect(0);
            remote.set_link(Link::Password { again: false });
            remote.answer_host("correct horse");
            go(&mut remote);
            remote.answer(|a| assert_eq!(a, ""));
        }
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
