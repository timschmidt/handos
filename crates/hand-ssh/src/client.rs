//! One connection.

use crate::key::PrivateKey;
use crate::known::{self, KnownHost, Verdict};
use crate::public::{Fingerprint, PublicKey};
use crate::ring::{Ring, Stream};
use crate::{Random, Time};
use core::borrow::Borrow;
use core::future::pending;
use embassy_futures::select::{Either, Either3, select, select3};
use embedded_io_async::{Error as _, ErrorKind, Read, Write};
use heapless::String;
use sunset::packets::WinChange;
use sunset::{
    ChanData, ChanFail, ChanHandle, CliEvent, CliSessionExit, DisconnectReason, ModePair, Pty, Runner, SignKey,
};

/// Why a connection ended or didn't come about. It stays that way: the only thing left is to read
/// what had arrived, and to make a new connection.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    /// The other side or the network closed the connection.
    Closed,
    /// The socket failed.
    Socket(ErrorKind),
    /// The server didn't answer in time while connecting or logging in.
    Timeout,
    /// No sign of life for several keep-alive periods.
    Dead,
    /// The server ended the connection and gave a reason, see [`Client::last_words`].
    /// The number is one of RFC 4253, section 11.1.
    Disconnected(u32),
    /// The host key was not accepted, or it changed during the connection.
    HostKey,
    /// The server refuses the user, or no way to log in is left.
    Login,
    /// The server knows none of the methods we accept: `kex`, `hostkey`, `encryption` or `mac`.
    NoCommon(&'static str),
    /// The other side doesn't speak SSH 2.
    NotSsh,
    /// The server's part of the key exchange is of the wrong length, or would give a secret that
    /// others know.
    KeyExchange,
    /// What arrived is damaged, or not what the protocol allows.
    Protocol,
    /// A packet is larger than [`Memory::input`]. Often this is damage as well.
    TooLarge(usize),
    /// The source of random numbers failed.
    Random,
    /// The call isn't possible in this state. This doesn't end the connection.
    Usage,
    /// The server refused a shell, command or tunnel. This doesn't end the connection.
    Refused(Refused),
}

/// What the server refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refused {
    /// Any session.
    Session,
    /// A tunnel: it isn't allowed, or the address can't be reached. See [`Client::last_words`].
    Tunnel,
    /// A terminal.
    Terminal,
    /// The shell, command or subsystem.
    Command,
}

/// What [`Client::next`] reports.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    /// The server shows its key. Call [`Client::check_host_key`].
    HostKey,
    /// The server has proven that it owns a key which was accepted as new or as a replacement.
    /// Store [`Client::known_host`], and delete other entries for the host after a replacement.
    RememberHost,
    /// A key may be used to log in. Answer with [`Client::use_key`] or [`Client::skip`].
    /// It comes again after a key that the server doesn't take.
    Key,
    /// Answer with [`Client::use_password`] or [`Client::skip`].
    /// It comes again after a wrong password.
    Password,
    /// The server asks something, for a password or a one-time code as a rule. Look at
    /// [`Client::questions`], and answer with [`Client::answer`] or [`Client::skip`].
    Questions,
    /// Now [`Client::open`] something.
    LoggedIn,
    /// There is more to [`Client::try_read`]. Not repeated while it isn't read.
    Data,
    /// [`Client::try_write`] will take more again, after it didn't take everything.
    Writable,
    /// The server will send nothing more. It may still take data.
    Eof,
    /// The shell, command or tunnel has ended, see [`Client::exit`]. Another can be opened.
    Finished,
}

/// How the two sides agreed on their keys.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Exchange {
    /// ML-KEM-768 with X25519, RFC 10042. In OpenSSH since 9.9.
    MlKem,
    /// Streamlined NTRU Prime 761 with X25519, RFC 9941. In OpenSSH since 8.5.
    Sntrup,
    /// Only X25519: who records the connection can read it once there is a large enough quantum
    /// computer.
    X25519,
}

impl Exchange {
    /// The name in the protocol.
    pub fn name(self) -> &'static str {
        match self {
            Self::MlKem => "mlkem768x25519-sha256",
            Self::Sntrup => "sntrup761x25519-sha512",
            Self::X25519 => "curve25519-sha256",
        }
    }

    pub fn is_post_quantum(self) -> bool {
        self != Self::X25519
    }
}

/// How a shell or command ended.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Exit {
    Status(u32),
    /// Ended by a signal, given as `TERM`, `SEGV` and so on.
    Signal(String<16>),
}

/// Where to connect, and how patient to be.
#[derive(Clone, Copy, Debug)]
pub struct Config<'a> {
    /// Name or address of the server, as the user gave it. Its key is filed under this name.
    pub host: &'a str,
    pub port: u16,
    pub user: &'a str,
    /// Ask for a sign of life after this many seconds without any. 0 to never ask.
    pub keepalive_s: u16,
    /// The connection is dead after this many unanswered requests in a row.
    pub keepalive_tries: u8,
    /// Longest wait for an answer of the server before the login.
    pub login_s: u16,
}

impl<'a> Config<'a> {
    /// A dead connection is noticed after 80 seconds.
    pub fn new(host: &'a str, port: u16, user: &'a str) -> Self {
        Self { host, port, user, keepalive_s: 20, keepalive_tries: 3, login_s: 30 }
    }
}

/// Buffers of a connection. They are wiped when the [`Client`] is dropped.
pub struct Memory<'a> {
    /// Holds one packet of the server. At least [`Memory::MIN_PACKET`]. Some servers show a long
    /// text before the login, which must fit too, so 8 kB are better.
    pub input: &'a mut [u8],
    /// Holds packets to send. At least [`Memory::MIN_PACKET`].
    pub output: &'a mut [u8],
    /// Holds what was received and not read yet. It limits how much is under way, and so the
    /// speed: no more than its size arrives per round trip. At least [`Memory::MIN_WINDOW`].
    pub window: &'a mut [u8],
}

impl Memory<'_> {
    pub const MIN_PACKET: usize = 2048;
    pub const MIN_WINDOW: usize = 1024;
}

/// The terminal that a shell runs in.
#[derive(Clone, Copy, Debug)]
pub struct Terminal<'a> {
    /// The value of `TERM`, at most 32 characters.
    pub term: &'a str,
    pub columns: u16,
    pub rows: u16,
    /// What the backspace key sends: 0x7f or 0x08.
    pub erase: u8,
}

/// What to run on the server.
#[derive(Clone, Copy, Debug)]
pub enum Open<'a> {
    /// The user's shell, in a terminal.
    Shell(Terminal<'a>),
    /// One command without a terminal. Its standard error is kept apart.
    Command(&'a str),
    /// A command in a terminal, such as `tmux attach`.
    CommandIn(Terminal<'a>, &'a str),
    /// A service by name, such as `sftp`.
    Subsystem(&'a str),
    /// A TCP connection from the server to somewhere else.
    Tunnel { host: &'a str, port: u16 },
}

/// Questions of the server. The texts are whatever it sends.
pub struct Questions<'a>(sunset::packets::UserauthInfoRequest<'a>);

impl<'a> Questions<'a> {
    pub fn title(&self) -> &'a str {
        self.0.name.to_str().unwrap_or("")
    }

    pub fn text(&self) -> &'a str {
        self.0.instruction.to_str().unwrap_or("")
    }

    /// Each prompt, and whether the answer may be seen while it is typed.
    pub fn prompts(&self) -> impl Iterator<Item = (&'a str, bool)> + use<'a> {
        self.0.prompts.iter().map(|(t, echo)| (t.to_str().unwrap_or("?"), echo))
    }
}

/// A question that the application must answer before anything goes on.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ask {
    /// With the key, and what was said about it.
    HostKey(PublicKey, Option<Verdict>),
    Key,
    Password,
    Questions,
}

/// What happened and was not reported yet, in the order in which it is reported.
#[derive(Default)]
struct News {
    remember: bool,
    ask: bool,
    logged_in: bool,
    data: bool,
    eof: bool,
    finished: bool,
    writable: bool,
}

/// Progress of opening a channel.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Opening {
    No,
    /// The channel is requested.
    Channel,
    /// Requests for terminal and command were sent, these many answers are due.
    Requests {
        terminal: bool,
        command: bool,
    },
    Done,
    Refused(Refused),
}

/// Received bytes on their way from the socket to `sunset`. They are still encrypted.
struct Stage {
    buf: [u8; 512],
    at: usize,
    len: usize,
}

/// One connection to a server.
///
/// It belongs to one task, which awaits [`Self::next`] together with whatever else can happen,
/// such as a key press. All `async` functions may be dropped before they are done, except
/// [`Self::open`] and [`Self::close`]; the socket halves must allow that for a single read and
/// write, as those of `embassy-net` do.
pub struct Client<'a, R, W, T> {
    run: Runner<'a, sunset::Client>,
    rd: R,
    wr: W,
    time: T,
    cfg: Config<'a>,
    stage: Stage,
    ring: Ring<'a>,

    ask: Option<Ask>,
    news: News,
    over: Option<Error>,
    last_words: String<96>,

    /// The key that was accepted for this connection, once the server has proven to own it.
    host_key: Option<PublicKey>,
    /// It wasn't known before.
    host_is_new: bool,
    /// The server shows the accepted key again, for new keys of a running connection.
    same_key: bool,
    authed: bool,
    /// The user's password can stand in for the first question.
    asked_questions: bool,

    chan: Option<ChanHandle>,
    opening: Opening,
    exit: Option<Exit>,
    /// `Eof` was reported.
    eof: bool,
    /// The last write was cut short.
    full: bool,
    /// Window size still to be told to the server.
    resize: Option<(u16, u16)>,
    /// The end of the input too.
    input_ends: bool,

    /// When the server was last heard, or asked.
    heard: u64,
    unanswered: u8,
    /// Nothing has come since the last write.
    unheard: bool,
}

fn error(e: sunset::Error) -> Error {
    use sunset::Error as E;
    match e {
        E::NotSSH => Error::NotSsh,
        E::AlgoNoMatch { algo } => Error::NoCommon(algo),
        E::NoAuthMethods => Error::Login,
        E::BigPacket { size } => Error::TooLarge(size),
        E::Custom { msg: "no random numbers" } => Error::Random,
        E::BadUsage { .. } => Error::Usage,
        E::BadKex => Error::KeyExchange,
        // Only the host signs anything
        E::BadSig => Error::HostKey,
        E::ChannelEOF | E::SessionEOF => Error::Closed,
        E::NoChannels => Error::Refused(Refused::Session),
        _ => Error::Protocol,
    }
}

/// "Try again later" is not an error.
fn busy<V>(r: sunset::Result<V>) -> Result<Option<V>, Error> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(sunset::Error::BusySend { .. }) => Ok(None),
        Err(e) => Err(error(e)),
    }
}

/// Copies text of the server without its control characters, as much as fits.
fn plain<const N: usize>(text: &str) -> String<N> {
    let mut s = String::new();
    for c in text.trim().chars() {
        if s.push(if c.is_control() { ' ' } else { c }).is_err() {
            break;
        }
    }
    s
}

impl<'a, R: Read, W: Write, T: Time> Client<'a, R, W, T> {
    /// Takes a socket that is connected already, as its two halves. Nothing happens before the
    /// first [`Self::next`]. Fails if the buffers are too small or the names unusable.
    pub fn new(
        socket: (R, W),
        time: T,
        random: &'a mut (dyn Random + Send),
        memory: Memory<'a>,
        cfg: Config<'a>,
    ) -> Result<Self, Error> {
        let Memory { input, output, window } = memory;
        let small = input.len().min(output.len()) < Memory::MIN_PACKET || window.len() < Memory::MIN_WINDOW;
        if small
            || cfg.user.is_empty()
            || cfg.user.len() > sunset::config::MAX_USERNAME
            || known::file_name(cfg.host, cfg.port).is_none()
        {
            return Err(Error::Usage);
        }
        // Room for the header, padding and check of a packet; 32 kB are the most that servers send
        let packet = (input.len() - 100).min(window.len()).min(32_768);
        let mut run = Runner::new_client(input, output);
        run.set_random(random);
        run.set_channel_window(window.len(), packet, true).map_err(error)?;
        run.enable_interactive().map_err(error)?;
        let heard = time.now();
        Ok(Self {
            run,
            rd: socket.0,
            wr: socket.1,
            time,
            cfg,
            stage: Stage { buf: [0; 512], at: 0, len: 0 },
            ring: Ring::new(window),
            ask: None,
            news: News::default(),
            over: None,
            last_words: String::new(),
            host_key: None,
            host_is_new: false,
            same_key: false,
            authed: false,
            asked_questions: false,
            chan: None,
            opening: Opening::No,
            exit: None,
            eof: false,
            full: false,
            resize: None,
            input_ends: false,
            heard,
            unanswered: 0,
            unheard: false,
        })
    }

    /// Keeps the connection going until there is something to report.
    ///
    /// Received data, answers to the server's keep-alives and new keys are handled in here or in
    /// the other `async` functions, so one of them should be awaited most of the time.
    pub async fn next(&mut self) -> Result<Event, Error> {
        loop {
            let r = self.advance(None);
            if let Some(e) = self.report() {
                return Ok(e);
            }
            r?;
            self.wait().await;
        }
    }

    fn report(&mut self) -> Option<Event> {
        let n = &mut self.news;
        for (flag, event) in [
            (&mut n.remember, Event::RememberHost),
            (&mut n.logged_in, Event::LoggedIn),
            (&mut n.data, Event::Data),
            (&mut n.eof, Event::Eof),
            (&mut n.finished, Event::Finished),
            (&mut n.writable, Event::Writable),
        ] {
            if core::mem::take(flag) {
                return Some(event);
            }
        }
        if !core::mem::take(&mut n.ask) {
            return None;
        }
        Some(match self.ask? {
            Ask::HostKey(..) => Event::HostKey,
            Ask::Key => Event::Key,
            Ask::Password => Event::Password,
            Ask::Questions => Event::Questions,
        })
    }

    // ---- The machine ----

    /// Does all that is possible without waiting.
    fn advance(&mut self, open: Option<&Open<'_>>) -> Result<(), Error> {
        if let Some(e) = self.over {
            return Err(e);
        }
        let r = self.advance_inner(open);
        if let Err(e) = r {
            self.over = Some(e);
        }
        r
    }

    fn advance_inner(&mut self, open: Option<&Open<'_>>) -> Result<(), Error> {
        loop {
            let mut moved = false;
            if self.ask.is_none() {
                if self.stage.at < self.stage.len && self.run.is_input_ready() {
                    let n = self.run.input(&self.stage.buf[self.stage.at..self.stage.len]).map_err(error)?;
                    if n == 0 {
                        return Err(Error::Protocol); // would never end
                    }
                    self.stage.at += n;
                    moved = true;
                }
                moved |= self.progress(open)?;
                if core::mem::take(&mut self.same_key) {
                    // Not in `progress`: its large frame must be gone by then
                    self.accept_shown()?;
                }
            }
            // A step without an event may have uncovered data, or made room for input
            moved |= self.take_data()?;
            let more = self.ask.is_none() && self.stage.at < self.stage.len && self.run.is_input_ready();
            if !moved && !more {
                break;
            }
        }

        if let Some(chan) = &self.chan {
            if let Some((cols, rows)) = self.resize
                && self.opening == Opening::Done
            {
                let w = WinChange { cols: cols.into(), rows: rows.into(), width: 0, height: 0 };
                if busy(self.run.term_window_change(chan, &w))?.is_some() {
                    self.resize = None;
                }
            }
            if self.input_ends && self.opening == Opening::Done && busy(self.run.channel_send_eof(chan))?.is_some() {
                self.input_ends = false;
            }
            if self.run.is_channel_eof(chan) && !self.eof && self.opening == Opening::Done {
                self.eof = true;
                self.news.eof = true;
            }
            if self.run.is_channel_closed(chan) {
                self.end_channel()?;
                self.news.eof = false;
                self.news.finished = true;
                if !matches!(self.opening, Opening::Done | Opening::Refused(_)) {
                    // Closed before it was in use
                    self.opening = Opening::Refused(Refused::Command);
                }
            } else if self.full && self.run.write_channel_ready(chan, ChanData::Normal).map_err(error)? != Some(0) {
                self.full = false;
                self.news.writable = true;
            }
        }
        Ok(())
    }

    fn end_channel(&mut self) -> Result<(), Error> {
        if let Some(chan) = self.chan.take() {
            self.run.channel_done(chan).map_err(error)?;
        }
        self.full = false;
        self.resize = None;
        self.input_ends = false;
        Ok(())
    }

    /// Moves received data to where the application reads it.
    fn take_data(&mut self) -> Result<bool, Error> {
        let mut moved = false;
        while let Some((_, kind, len)) = self.run.read_channel_ready() {
            let Some(chan) = &self.chan else {
                return Err(Error::Protocol);
            };
            let stream = match kind {
                ChanData::Normal => Stream::Out,
                ChanData::Stderr => Stream::Err,
            };
            if len > self.ring.free() {
                // More than we allowed it to send
                return Err(Error::Protocol);
            }
            if !self.ring.accepts(stream) {
                // It stays where it is until something is read
                break;
            }
            let n = self.run.read_channel(chan, kind, self.ring.space()).map_err(error)?;
            self.ring.added(stream, n);
            self.news.data = true;
            moved = true;
        }
        Ok(moved)
    }

    /// Lets the protocol take one step.
    #[inline(never)]
    fn progress(&mut self, open: Option<&Open<'_>>) -> Result<bool, Error> {
        let event = match self.run.progress().map_err(error)? {
            sunset::Event::None => return Ok(false),
            sunset::Event::Cli(e) => e,
            _ => return Ok(true),
        };
        let mut ask = None;
        match event {
            CliEvent::Hostkey(h) => {
                let sunset::PubKey::Ed25519(k) = h.hostkey().map_err(error)? else {
                    return Err(Error::NoCommon("hostkey"));
                };
                let key = PublicKey(k.key.0);
                match self.host_key {
                    None => ask = Some(Ask::HostKey(key, None)),
                    // New keys for a running connection
                    Some(k) if k == key => self.same_key = true,
                    Some(_) => return Err(Error::HostKey),
                }
            }
            CliEvent::Username(u) => {
                u.username(self.cfg.user).map_err(error)?;
                // This comes only after the server has signed with its host key
                self.news.remember = self.host_is_new;
            }
            CliEvent::Pubkey(_) => ask = Some(Ask::Key),
            CliEvent::Password(_) => ask = Some(Ask::Password),
            CliEvent::Interactive(i) => {
                let q = Questions(i.request().map_err(error)?);
                if q.0.prompts.is_empty() {
                    // Only something to read
                    for t in [q.title(), q.text()] {
                        if !t.is_empty() && self.ring.accepts(Stream::Message) {
                            self.ring.push(Stream::Message, t.as_bytes());
                            self.ring.push(Stream::Message, b"\r\n");
                            self.news.data = true;
                        }
                    }
                    i.answer(&[]).map_err(error)?;
                } else {
                    ask = Some(Ask::Questions);
                }
            }
            CliEvent::AgentSign(_) => return Err(Error::Usage),
            CliEvent::Authenticated => {
                self.authed = true;
                self.news.logged_in = true;
            }
            CliEvent::Banner(b) => {
                let text = b.raw_banner();
                self.ring.push(Stream::Message, text.0);
                self.news.data |= !text.0.is_empty();
            }
            CliEvent::SessionOpened(mut o) => {
                o.want_replies();
                let (terminal, command) = match open {
                    Some(Open::Shell(t)) => (Some(t), None),
                    Some(Open::CommandIn(t, c)) => (Some(t), Some(*c)),
                    Some(Open::Command(c) | Open::Subsystem(c)) => (None, Some(*c)),
                    _ => return Err(Error::Usage),
                };
                if let Some(t) = terminal {
                    o.pty(pty(t)?).map_err(error)?;
                }
                match (open, command) {
                    (Some(Open::Subsystem(_)), Some(c)) => o.subsystem(c),
                    (_, Some(c)) => o.exec(c),
                    _ => o.shell(),
                }
                .map_err(error)?;
                self.opening = Opening::Requests { terminal: terminal.is_some(), command: true };
            }
            CliEvent::TcpOpened(_) => self.opening = Opening::Done,
            CliEvent::OpenFailed(f) => {
                self.last_words = plain(f.desc().unwrap_or(""));
                if self.last_words.is_empty() {
                    let _ = self.last_words.push_str(match f.reason() {
                        Some(ChanFail::SSH_OPEN_ADMINISTRATIVELY_PROHIBITED) => "not allowed",
                        Some(ChanFail::SSH_OPEN_CONNECT_FAILED) => "connection failed",
                        Some(ChanFail::SSH_OPEN_UNKNOWN_CHANNEL_TYPE) => "not supported",
                        Some(ChanFail::SSH_OPEN_RESOURCE_SHORTAGE) => "too many",
                        None => "",
                    });
                }
                let what = if matches!(open, Some(Open::Tunnel { .. })) { Refused::Tunnel } else { Refused::Session };
                self.opening = Opening::Refused(what);
            }
            CliEvent::RequestReply { success, .. } => {
                // Answers come in the order of the requests
                if let Opening::Requests { terminal, .. } = self.opening {
                    self.opening = match (terminal, success) {
                        (true, true) => Opening::Requests { terminal: false, command: true },
                        (false, true) => Opening::Done,
                        (true, false) => Opening::Refused(Refused::Terminal),
                        (false, false) => Opening::Refused(Refused::Command),
                    };
                }
            }
            CliEvent::SessionExit(e) => {
                self.exit = Some(match e {
                    CliSessionExit::Status(s) => Exit::Status(s),
                    CliSessionExit::Signal(s) => Exit::Signal(plain(s.signal)),
                });
            }
            CliEvent::Disconnected(d) => {
                self.last_words = plain(d.desc().unwrap_or(""));
                return Err(Error::Disconnected(d.reason_code()));
            }
            CliEvent::Defunct => return Err(Error::Closed),
            CliEvent::PollAgain => (),
        }
        if ask.is_some() {
            self.ask = ask;
            self.news.ask = true;
        }
        Ok(true)
    }

    /// Waits for the socket or the clock.
    async fn wait(&mut self) {
        let can_read = self.stage.at == self.stage.len && (self.run.is_input_ready() || self.ask.is_some());
        let now = self.time.now();
        // Before the login the server owes an answer, unless the user does
        let period = match (self.authed, &self.ask) {
            (_, Some(_)) => 0,
            (false, None) => self.cfg.login_s,
            (true, None) => self.cfg.keepalive_s,
        };
        let out = self.run.output_buf();
        if period == 0 || (!can_read && out.is_empty()) {
            // Nobody can be blamed for the silence
            self.heard = now;
        }
        let left = (self.heard + u64::from(period) * 1000).saturating_sub(now);
        let write = async { if out.is_empty() { pending().await } else { self.wr.write(out).await } };
        let read = async { if can_read { self.rd.read(&mut self.stage.buf).await } else { pending().await } };
        let sleep = async { if period == 0 { pending().await } else { self.time.sleep(left).await } };
        // Writing comes first: it ends by itself, and lets the other side send more
        match select3(write, read, sleep).await {
            Either3::First(Ok(0)) | Either3::Second(Ok(0)) => self.over = Some(Error::Closed),
            Either3::First(Ok(n)) => self.run.consume_output(n),
            Either3::Second(Ok(n)) => {
                self.stage.at = 0;
                self.stage.len = n;
                self.heard = self.time.now();
                self.unanswered = 0;
                self.unheard = false;
            }
            Either3::First(Err(e)) => self.over = Some(Error::Socket(e.kind())),
            Either3::Second(Err(e)) => self.over = Some(Error::Socket(e.kind())),
            Either3::Third(()) => self.silence(),
        }
    }

    /// Nothing was heard for a whole period.
    fn silence(&mut self) {
        self.heard = self.time.now();
        if !self.authed {
            self.over = Some(Error::Timeout);
        } else if self.unanswered >= self.cfg.keepalive_tries {
            self.over = Some(Error::Dead);
        } else {
            self.unanswered += 1;
            // If it can't be sent now then something else is waiting for an answer
            let _ = self.run.send_keepalive();
        }
    }

    // ---- Login ----

    /// Compares the key that the server shows with those stored. `known` must be all of them, or
    /// at least every one that [is for](KnownHost::is_for) this host.
    ///
    /// After [`Verdict::Known`] the connection goes on. After [`Verdict::New`] a person must
    /// compare [`Self::host_key`] and then [`Self::trust_new_host`]. After [`Verdict::Changed`] only
    /// [`Self::replace_host_key`] goes on, and after [`Verdict::Revoked`] nothing does.
    pub fn check_host_key<K: Borrow<KnownHost>>(
        &mut self,
        known: impl IntoIterator<Item = K>,
    ) -> Result<Verdict, Error> {
        let Some(Ask::HostKey(key, _)) = self.ask else { return Err(Error::Usage) };
        let verdict = known::check(self.cfg.host, self.cfg.port, &key, known);
        self.ask = Some(Ask::HostKey(key, Some(verdict)));
        if verdict == Verdict::Known {
            self.accept_host_key(key, false)?;
        }
        Ok(verdict)
    }

    /// The key that the server shows, or has shown.
    pub fn host_key(&self) -> Option<PublicKey> {
        match self.ask {
            Some(Ask::HostKey(k, _)) => Some(k),
            _ => self.host_key,
        }
    }

    /// How the keys of this connection were agreed on. Known since [`Event::HostKey`].
    pub fn exchange(&self) -> Option<Exchange> {
        let name = self.run.kex_method()?;
        // A method that is not known here counts as an old one
        let new = [Exchange::MlKem, Exchange::Sntrup].into_iter().find(|e| e.name() == name);
        Some(new.unwrap_or(Exchange::X25519))
    }

    /// The user has compared the key of a host that wasn't known before.
    pub fn trust_new_host(&mut self) -> Result<(), Error> {
        match self.ask {
            Some(Ask::HostKey(key, Some(Verdict::New { .. }))) => self.accept_host_key(key, true),
            _ => Err(Error::Usage),
        }
    }

    /// The user insists on a key other than the one known. This must never be a button that is
    /// pressed out of habit: `new` is the fingerprint that the user has seen and confirmed.
    pub fn replace_host_key(&mut self, new: &Fingerprint) -> Result<(), Error> {
        match self.ask {
            Some(Ask::HostKey(key, Some(Verdict::Changed { .. }))) if key.fingerprint() == *new => {
                self.accept_host_key(key, true)
            }
            _ => Err(Error::Usage),
        }
    }

    /// Works out the common secret and checks the host's signature.
    ///
    /// With ML-KEM this takes more than 30 kB of stack, so nothing else that is large may be below
    /// it: neither here nor in the callers, where that is possible.
    #[inline(never)]
    fn accept_shown(&mut self) -> Result<(), Error> {
        let Ok(sunset::Event::Cli(CliEvent::Hostkey(h))) = self.run.pending_event() else {
            return Err(Error::Usage);
        };
        h.accept().map_err(error)
    }

    fn accept_host_key(&mut self, key: PublicKey, new: bool) -> Result<(), Error> {
        let r = self.accept_shown();
        self.answered(r)?;
        self.host_is_new = new;
        self.host_key = Some(key);
        Ok(())
    }

    /// The entry to store after [`Event::RememberHost`].
    pub fn known_host(&self) -> Option<KnownHost> {
        KnownHost::new(self.cfg.host, self.cfg.port, self.host_key?)
    }

    /// Try to log in with a key. A copy is kept until the server has decided, then wiped.
    pub fn use_key(&mut self, key: &PrivateKey) -> Result<(), Error> {
        self.expect(Ask::Key)?;
        let Ok(sunset::Event::Cli(CliEvent::Pubkey(p))) = self.run.pending_event() else {
            return Err(Error::Usage);
        };
        let r = p.pubkey(SignKey::Ed25519(key.signing_key())).map_err(error);
        self.answered(r)
    }

    /// Try to log in with a password. It is sent encrypted, and not kept.
    pub fn use_password(&mut self, password: &str) -> Result<(), Error> {
        self.expect(Ask::Password)?;
        let Ok(sunset::Event::Cli(CliEvent::Password(p))) = self.run.pending_event() else {
            return Err(Error::Usage);
        };
        let r = p.password(password).map_err(error);
        self.answered(r)
    }

    /// Shows what the server asks.
    pub fn questions<V>(&mut self, f: impl FnOnce(&Questions<'_>) -> V) -> Result<V, Error> {
        self.expect(Ask::Questions)?;
        let Ok(sunset::Event::Cli(CliEvent::Interactive(i))) = self.run.pending_event() else {
            return Err(Error::Usage);
        };
        Ok(f(&Questions(i.request().map_err(error)?)))
    }

    /// Many servers ask for the password with a question. `true` the first time that there is
    /// just one prompt with a hidden answer: then a stored password will do.
    pub fn wants_only_password(&mut self) -> bool {
        let one = self.questions(|q| q.0.prompts.len() == 1 && q.prompts().all(|(_, echo)| !echo));
        one == Ok(true) && !core::mem::replace(&mut self.asked_questions, true)
    }

    /// Answers the prompts in their order.
    pub fn answer(&mut self, answers: &[&str]) -> Result<(), Error> {
        self.expect(Ask::Questions)?;
        let Ok(sunset::Event::Cli(CliEvent::Interactive(i))) = self.run.pending_event() else {
            return Err(Error::Usage);
        };
        if i.request().map_err(error)?.prompts.len() != answers.len() {
            return Err(Error::Usage);
        }
        let r = i.answer(answers).map_err(error);
        self.answered(r)
    }

    /// No key, password or answer. The next method follows, or the login fails.
    pub fn skip(&mut self) -> Result<(), Error> {
        let Ok(sunset::Event::Cli(e)) = self.run.pending_event() else {
            return Err(Error::Usage);
        };
        let r = match e {
            CliEvent::Pubkey(p) => p.skip(),
            CliEvent::Password(p) => p.skip(),
            CliEvent::Interactive(i) => i.skip(),
            _ => return Err(Error::Usage),
        };
        self.answered(r.map_err(error))
    }

    fn expect(&self, ask: Ask) -> Result<(), Error> {
        if self.ask == Some(ask) { Ok(()) } else { Err(Error::Usage) }
    }

    fn answered(&mut self, r: Result<(), Error>) -> Result<(), Error> {
        self.ask = None;
        self.news.ask = false;
        self.heard = self.time.now();
        if let Err(e) = r {
            self.over = Some(e);
        }
        r
    }

    // ---- A shell, command or tunnel ----

    /// Starts something on the server, once logged in and when nothing else runs. If it is refused
    /// the connection lives on. Messages from before that were not read are lost.
    pub async fn open(&mut self, what: Open<'_>) -> Result<(), Error> {
        if let Some(e) = self.over {
            return Err(e);
        }
        if !self.authed || self.chan.is_some() {
            return Err(Error::Usage);
        }
        if let Open::Shell(t) | Open::CommandIn(t, _) = &what {
            pty(t)?;
        }
        // The server may now send as much as the ring holds
        self.ring.wipe();
        self.news = News::default();
        self.exit = None;
        self.eof = false;
        self.input_ends = false;
        self.last_words.clear();
        self.opening = Opening::Channel;
        loop {
            if self.chan.is_none() && self.opening == Opening::Channel {
                let r = match what {
                    Open::Tunnel { host, port } => self.run.open_direct_tcpip(host, port, "127.0.0.1", 0),
                    _ => self.run.open_client_session(),
                };
                // Not while keys are exchanged, or if the packet doesn't fit
                self.chan = busy(r)?;
            }
            self.advance(Some(&what))?;
            match self.opening {
                Opening::Done => return Ok(()),
                Opening::Refused(r) => {
                    self.end_channel()?;
                    self.news = News::default();
                    return Err(Error::Refused(r));
                }
                _ => (),
            }
            self.wait().await;
        }
    }

    /// Takes received data, without waiting. `(0, _)` if there is none.
    pub fn try_read(&mut self, buf: &mut [u8]) -> (usize, Stream) {
        let (n, stream) = self.ring.read(buf);
        if stream != Stream::Message
            && n > 0
            && let Some(chan) = &self.chan
            // It only fails for a channel that is closed
            && self.run.channel_consumed(chan, n).is_err()
        {
            self.full = false;
        }
        (n, stream)
    }

    /// Takes received data, and waits for some if there is none. `(0, _)` once nothing more comes.
    pub async fn read(&mut self, buf: &mut [u8]) -> Result<(usize, Stream), Error> {
        loop {
            let r = if self.ring.len() == 0 { self.advance(None) } else { Ok(()) };
            let got = self.try_read(buf);
            if got.0 > 0 || buf.is_empty() || (r.is_ok() && self.ended()) {
                self.news.data = self.ring.len() > 0;
                return Ok(got);
            }
            r?;
            self.wait().await;
        }
    }

    /// Bytes that can be read without waiting.
    pub fn available(&self) -> usize {
        self.ring.len()
    }

    pub(crate) fn window(&self) -> usize {
        self.ring.capacity()
    }

    /// The server has said that nothing more comes.
    fn ended(&self) -> bool {
        self.eof || self.chan.is_none()
    }

    /// Sends data, without waiting. Returns how much was taken: less than all if the server is slow
    /// or keys are being exchanged. [`Event::Writable`] then tells when to go on.
    pub fn try_write(&mut self, data: &[u8]) -> Result<usize, Error> {
        if let Some(e) = self.over {
            return Err(e);
        }
        let Some(chan) = self.chan.as_ref().filter(|_| self.opening == Opening::Done) else {
            return Err(Error::Usage);
        };
        let mut n = 0;
        while n < data.len() {
            match self.run.write_channel(chan, ChanData::Normal, &data[n..]).map_err(error)? {
                0 => break,
                l => n += l,
            }
        }
        if !data.is_empty() {
            self.full = n < data.len();
            self.news.writable = false;
        }
        self.unheard |= n > 0;
        Ok(n)
    }

    /// Nothing at all has come from the server since the last write. If the connection ends like
    /// this, nobody knows whether that was received.
    pub fn is_unheard(&self) -> bool {
        self.unheard
    }

    /// Sends data, waiting until some of it is taken. Returns 0 if instead the received data must
    /// be read first, because its buffer is full: both sides could otherwise wait forever.
    pub async fn write(&mut self, data: &[u8]) -> Result<usize, Error> {
        loop {
            self.advance(None)?;
            let n = self.try_write(data)?;
            if n > 0 || data.is_empty() || self.ring.free() == 0 {
                self.news.writable = false;
                return Ok(n);
            }
            self.wait().await;
        }
    }

    /// Sends all the data, also while received data can't get in. Only for a protocol where the
    /// server takes this much without its answers being read, or both sides wait forever.
    pub(crate) async fn write_blindly(&mut self, mut data: &[u8]) -> Result<(), Error> {
        loop {
            self.advance(None)?;
            data = &data[self.try_write(data)?..];
            if data.is_empty() {
                self.news.writable = false;
                return Ok(());
            }
            self.wait().await;
        }
    }

    /// Sends all the data. For servers that don't answer with much: fails with [`Error::Usage`] if
    /// received data must be read first, see [`Self::write`].
    pub async fn write_all(&mut self, mut data: &[u8]) -> Result<(), Error> {
        while !data.is_empty() {
            match self.write(data).await? {
                0 => return Err(Error::Usage),
                n => data = &data[n..],
            }
        }
        Ok(())
    }

    /// Tells the command that its input has ended.
    pub fn finish_input(&mut self) {
        self.input_ends = true;
    }

    /// The terminal has a new size. Can be called at any time, the latest size counts.
    pub fn resize(&mut self, columns: u16, rows: u16) {
        self.resize = Some((columns, rows));
    }

    /// Ends the shell or command from this side, whether or not the server agrees. What was received
    /// can still be read, the rest and the exit status are lost. A server may keep a command running
    /// that ignores this; up to three such don't prevent another [`Self::open`].
    pub fn hang_up(&mut self) -> Result<(), Error> {
        if self.over.is_some() || self.chan.is_none() {
            return Err(Error::Usage);
        }
        self.end_channel()?;
        self.news.eof = false;
        self.news.finished = true;
        Ok(())
    }

    /// How the shell or command ended. `None` if the server didn't say, or if it still runs.
    pub fn exit(&self) -> Option<&Exit> {
        self.exit.as_ref()
    }

    /// The server's own words when it refused something or ended the connection.
    pub fn last_words(&self) -> &str {
        &self.last_words
    }

    /// Says goodbye and sends what is left, for two seconds at most. Then drop the client, which
    /// wipes its memory, and close the socket.
    pub async fn close(&mut self) {
        let reason = match self.over {
            None => Some(DisconnectReason::SSH_DISCONNECT_BY_APPLICATION),
            // RFC 10042, section 2.1, demands it for the hybrid methods, and RFC 4253, section 7.1,
            // that a server without a common method hears of it too
            Some(Error::KeyExchange | Error::NoCommon(_)) => Some(DisconnectReason::SSH_DISCONNECT_KEY_EXCHANGE_FAILED),
            Some(_) => None,
        };
        if let Some(reason) = reason {
            if let Some(chan) = &self.chan {
                let _ = self.run.close_channel(chan);
            }
            let _ = self.run.disconnect(reason, "");
            let flush = async {
                while self.run.is_output_pending() {
                    match self.wr.write(self.run.output_buf()).await {
                        Ok(n) if n > 0 => self.run.consume_output(n),
                        _ => break,
                    }
                }
            };
            let _: Either<(), ()> = select(flush, self.time.sleep(2000)).await;
            self.over.get_or_insert(Error::Closed);
        }
        self.ring.wipe();
    }
}

/// RFC 4254 section 8. Servers set sane values for everything else.
fn pty(t: &Terminal<'_>) -> Result<Pty, Error> {
    const VERASE: u8 = 3;
    const IUTF8: u8 = 42;
    let mut modes = heapless::Vec::new();
    let _ = modes.push(ModePair { opcode: VERASE, arg: t.erase.into() });
    let _ = modes.push(ModePair { opcode: IUTF8, arg: 1 });
    Ok(Pty {
        term: t.term.try_into().map_err(|_| Error::Usage)?,
        cols: t.columns.into(),
        rows: t.rows.into(),
        width: 0,
        height: 0,
        modes,
    })
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Error::Closed => "connection closed",
            Error::Socket(k) => return write!(f, "network error: {k:?}"),
            Error::Timeout => "the server does not answer",
            Error::Dead => "connection lost",
            Error::Disconnected(n) => return write!(f, "the server ended the connection, reason {n}"),
            Error::HostKey => "wrong host key",
            Error::Login => "login refused",
            Error::NoCommon(what) => return write!(f, "no {what} method in common"),
            Error::NotSsh => "not an SSH server",
            Error::KeyExchange => "unusable keys from the server",
            Error::Protocol => "damaged data, or a fault of the server",
            Error::TooLarge(n) => return write!(f, "packet of {n} bytes is too large, or damaged"),
            Error::Random => "no random numbers",
            Error::Usage => "not possible now",
            Error::Refused(Refused::Session) => "the server refuses a session",
            Error::Refused(Refused::Tunnel) => "the server can't reach the address",
            Error::Refused(Refused::Terminal) => "the server refuses a terminal",
            Error::Refused(Refused::Command) => "the server refuses the command",
        })
    }
}

impl core::error::Error for Error {}
