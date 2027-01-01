//! HTTP/1.1: GET, and POST with a short text. One connection is kept open and
//! used again for the next request to the same server.
//!
//! Without encryption it talks only to devices nearby
//! ([`is_nearby`]), such as a PC with
//! `cargo xtask maps serve`. A server that leads from https to http is not
//! followed.
//!
//! A server may be broken or hostile. So whatever it sends has an end: every
//! step, every answer and every line in it has [`Limits`] in bytes and time,
//! and the caller has to do nothing for that.
//!
//! A [`Client`] needs one [`Buffers`], 28 KB, which may lie in PSRAM.

use core::net::{IpAddr, SocketAddr};
use core::pin::pin;

use embassy_time::{Duration, Instant, with_timeout};
use embedded_io_async::{Error as _, ErrorKind, Read, Write};
use embedded_nal_async::{AddrType, Dns, TcpConnect};

use crate::tiles::{self, Purpose};
#[cfg(feature = "tls")]
use crate::tls::{INCOMING, OUTGOING, Room, Session, Tls};
use crate::url::{MAX, Text, Url, is_nearby, join};
use crate::{Apart, Error};

/// All that a request says about its sender.
pub const USER_AGENT: &str = concat!("HandOS/", env!("CARGO_PKG_VERSION"));

const ABOUT: &str = " (+https://timschmidt.github.io/handos/)";

/// Longest head of an answer. Large sites send up to 6 KB of rules for
/// browsers with every page.
const HEAD: usize = 8 * 1024;
/// Most headers in an answer. Large sites send about 40.
const MAX_HEADERS: usize = 128;
/// Most answers of the kind "go on" before the real one.
const MAX_INTERIM: usize = 8;
/// Longest line between the pieces of an answer. It holds a number.
const LINE: usize = 256;
/// Longest mark by which a file is known again.
pub const MAX_TAG: usize = 128;

pub struct Buffers {
    head: [u8; HEAD],
    #[cfg(feature = "tls")]
    incoming: [u8; INCOMING],
    #[cfg(feature = "tls")]
    outgoing: [u8; OUTGOING],
}

impl Buffers {
    pub const fn new() -> Self {
        Self {
            head: [0; HEAD],
            #[cfg(feature = "tls")]
            incoming: [0; INCOMING],
            #[cfg(feature = "tls")]
            outgoing: [0; OUTGOING],
        }
    }
}

impl Default for Buffers {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// For the name, the connection and the handshake, each.
    pub connect: Duration,
    /// From the request to the end of the answer's head.
    pub answer: Duration,
    /// From the call to the contents, over all of the above and all redirects.
    pub start: Duration,
    /// Without a single byte of the contents.
    pub silence: Duration,
    /// For all contents of an answer: this time, and a second more for every
    /// `slowest` bytes that came. Without it one byte now and then would keep
    /// the connection for ever.
    pub whole: Duration,
    pub slowest: u32,
    /// Longest contents, unless the request says something else: see
    /// [`Get::up_to`].
    pub bytes: u64,
    pub redirects: u8,
}

impl Default for Limits {
    fn default() -> Self {
        let s = Duration::from_secs;
        Self {
            connect: s(20),
            answer: s(20),
            start: s(60),
            silence: s(20),
            whole: s(30),
            slowest: 2048,
            bytes: 256 * 1024,
            redirects: 5,
        }
    }
}

/// What to fetch.
#[derive(Clone, Copy, Debug)]
pub struct Get<'r> {
    url: &'r str,
    /// First byte and how many; no number for all the rest.
    range: Option<(u64, Option<u64>)>,
    /// The range is only wanted from the file with this [`Answer::tag`].
    tag: Option<&'r str>,
    /// Longest contents.
    most: Option<u64>,
    /// This text is sent, with POST.
    body: Option<&'r str>,
    /// Redirects are only followed on the same server.
    stay: bool,
    purpose: Purpose,
    /// Also unencrypted to anybody: only to find a sign-in page.
    pub(crate) open: bool,
}

impl<'r> Get<'r> {
    pub fn new(url: &'r str, purpose: Purpose) -> Self {
        Self { url, range: None, tag: None, most: None, body: None, stay: false, purpose, open: false }
    }

    /// Sends a text with POST instead of asking for one.
    pub fn post(url: &'r str, body: &'r str, purpose: Purpose) -> Self {
        Self { body: Some(body), ..Self::new(url, purpose) }
    }

    /// Follows redirects only on the same server. The answer that leads
    /// elsewhere is handed back; see [`Answer::leads_to`].
    pub fn stay(self) -> Self {
        Self { stay: true, ..self }
    }

    pub fn range(self, first: u64, len: Option<u64>) -> Self {
        Self { range: Some((first, len)), ..self }
    }

    /// Contents of more bytes are an error. Without this the limit is the
    /// length of the range, or else [`Limits::bytes`].
    pub fn up_to(self, most: u64) -> Self {
        Self { most: Some(most), ..self }
    }

    fn most(&self, limits: &Limits) -> u64 {
        self.most.or(self.range.and_then(|r| r.1)).unwrap_or(limits.bytes)
    }

    /// Only from the file with this [`Answer::tag`]; an empty one says nothing.
    pub fn tag(self, tag: &'r str) -> Self {
        Self { tag: Some(tag).filter(|t| !t.is_empty()), ..self }
    }
}

/// The head of an answer.
#[derive(Clone, Debug, Default)]
pub struct Answer {
    pub status: u16,
    /// Length of what follows, if the server said so.
    pub len: Option<u64>,
    /// Length of the whole file.
    pub total: Option<u64>,
    /// First byte of a partial answer.
    first: Option<u64>,
    /// Marks this version of the file, for going on later. Empty if there is
    /// nothing reliable.
    pub tag: Text<MAX_TAG>,
    /// For how many seconds the server lets a copy be used.
    pub max_age: Option<u32>,
    pub(crate) location: Option<Text<MAX>>,
}

impl Answer {
    /// Where a redirect that was not followed leads.
    pub fn leads_to(&self) -> Option<&str> {
        self.location.as_ref().map(Text::as_str)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Body {
    /// So many bytes are still to come.
    Known(u64),
    /// In a piece with so many bytes left.
    Piece(u64),
    /// Before the line with the next piece's length; not the first time a
    /// line break comes before it.
    NextPiece {
        first: bool,
    },
    /// Until the connection ends.
    Rest,
    Done,
}

struct Conn<C> {
    io: C,
    https: bool,
    host: Text<256>,
    port: u16,
    #[cfg(feature = "tls")]
    session: Option<Session>,
    /// Unread bytes in `Buffers::head`.
    from: usize,
    to: usize,
    /// An answer is not read to its end yet.
    busy: bool,
    /// The server closes after this answer.
    last: bool,
    used: bool,
}

pub struct Client<'a, T: TcpConnect + 'a, D: Dns> {
    tcp: &'a T,
    dns: &'a D,
    #[cfg(feature = "tls")]
    tls: Option<&'a Tls>,
    buffers: &'a mut Buffers,
    pub limits: Limits,
    conn: Option<Conn<T::Connection<'a>>>,
}

impl<'a, T: TcpConnect + 'a, D: Dns> Client<'a, T, D> {
    /// Without https: for networks that only consist of devices nearby.
    pub fn plain(tcp: &'a T, dns: &'a D, buffers: &'a mut Buffers) -> Self {
        Self {
            tcp,
            dns,
            #[cfg(feature = "tls")]
            tls: None,
            buffers,
            limits: Limits::default(),
            conn: None,
        }
    }

    #[cfg(feature = "tls")]
    pub fn new(tcp: &'a T, dns: &'a D, tls: &'a Tls, buffers: &'a mut Buffers) -> Self {
        Self { tls: Some(tls), ..Self::plain(tcp, dns, buffers) }
    }

    /// Whether the connection that is open was made so that a recording of it
    /// stays closed to a quantum computer too. `None` without https, and
    /// without a connection.
    #[cfg(feature = "tls")]
    pub fn resists_quantum(&self) -> Option<bool> {
        self.conn.as_ref()?.session.as_ref().map(Session::resists_quantum)
    }
    #[cfg(not(feature = "tls"))]
    pub fn resists_quantum(&self) -> Option<bool> {
        None
    }

    /// End the connection that is kept open.
    pub async fn close(&mut self) {
        if let Some(mut c) = self.conn.take()
            && !c.busy
        {
            #[cfg(feature = "tls")]
            if let Some(s) = &mut c.session {
                let _ = with_timeout(Duration::from_secs(2), s.close(&mut c.io, &mut room(self.buffers))).await;
            }
            let _ = with_timeout(Duration::from_secs(2), c.io.flush()).await;
        }
    }

    /// Fetch, following redirects. Gives an answer only if it holds what was
    /// asked for: the file, or exactly the range.
    pub async fn get(&mut self, get: &Get<'_>) -> Result<Reply<'_, 'a, T, D>, Error> {
        let mut answer = Answer::default();
        let body = self.follow(get, &mut answer).await?;
        match (answer.status, get.range) {
            (200, None | Some((0, None))) => {}
            // A server that does not know `If-Range` still shows its tag.
            (206, Some(_)) if get.tag.is_some_and(|t| !answer.tag.is_empty() && t != answer.tag.as_str()) => {
                return Err(Error::Changed);
            }
            (206, Some((first, _))) if answer.first == Some(first) => {}
            (200, Some(_)) if get.tag.is_some_and(|t| t != answer.tag.as_str()) => return Err(Error::Changed),
            (200, Some(_)) => return Err(Error::NoRanges),
            (200..300, _) => return Err(Error::Answer),
            (s, _) => return Err(Error::Status(s)),
        }
        // Never more than was asked for: the caller has made room for that.
        if let (Some((_, Some(most))), Some(len)) = (get.range, answer.len)
            && len > most
        {
            return Err(Error::Answer);
        }
        Ok(self.reply(answer, body, get))
    }

    /// Send the request and follow redirects. Gives every answer, whatever its
    /// status says.
    pub async fn send(&mut self, get: &Get<'_>) -> Result<Reply<'_, 'a, T, D>, Error> {
        let mut answer = Answer::default();
        let body = self.follow(get, &mut answer).await?;
        Ok(self.reply(answer, body, get))
    }

    /// The contents after [`ask`](Self::ask), whose answer was looked at.
    pub(crate) fn reply(&mut self, answer: Answer, body: Body, get: &Get<'_>) -> Reply<'_, 'a, T, D> {
        let most = get.most(&self.limits);
        // A part of a file can come in pieces, which must add up to it.
        let exact = answer.len.filter(|_| matches!(body, Body::NextPiece { .. }));
        Reply { client: self, answer, body, begin: Instant::now(), got: 0, most, exact }
    }

    // An answer has more than 1 KB. It is written where it stays, as each hand
    // that it went through would take so much of the stack again.

    async fn follow(&mut self, get: &Get<'_>, answer: &mut Answer) -> Result<Body, Error> {
        let limit = self.limits.start;
        let done = with_timeout(limit, self.follow_on(get, answer)).await;
        done.unwrap_or_else(|_| {
            self.conn = None;
            Err(Error::Timeout)
        })
    }

    async fn follow_on(&mut self, get: &Get<'_>, answer: &mut Answer) -> Result<Body, Error> {
        let mut at = Text::<MAX>::of(get.url).ok_or(Error::Address)?;
        let mut left = self.limits.redirects;
        let mut get = *get;
        loop {
            let url = Url::parse(at.as_str())?;
            let body = self.ask(&url, &get, answer).await?;
            let Some(to) = answer.location.take() else { return Ok(body) };
            left = left.checked_sub(1).ok_or(Error::TooManyRedirects)?;
            let to = join(&url, to.as_str())?;
            if get.stay && !Url::parse(to.as_str())?.same_server(&url) {
                answer.location = Some(to);
                return Ok(body);
            }
            if !matches!(answer.status, 307 | 308) {
                // The others ask for the page that tells what became of it.
                get.body = None;
            }
            if url.https && !Url::parse(to.as_str())?.https {
                return Err(Error::NotEncrypted);
            }
            self.skip(body);
            at = to;
        }
    }

    /// Goes past the page of a redirect if it is here already; otherwise the
    /// next request takes a new connection.
    fn skip(&mut self, body: Body) {
        if let (Some(c), Body::Known(n)) = (&mut self.conn, body)
            && let Ok(n) = usize::try_from(n)
            && c.to - c.from >= n
        {
            c.from += n;
            c.busy = false;
        }
    }

    /// One request and the head of its answer, without following.
    pub(crate) async fn ask(&mut self, url: &Url<'_>, get: &Get<'_>, answer: &mut Answer) -> Result<Body, Error> {
        tiles::check(url, get.purpose)?;
        let same = |c: &Conn<_>| {
            // Bytes that nobody asked for would be taken for the next answer.
            let idle = !c.busy && !c.last && c.from == c.to;
            idle && url.same_server(&Url { https: c.https, host: c.host.as_str(), port: c.port, path: "" })
        };
        // An old connection can break after the text has arrived, and it must
        // not be sent twice.
        if get.body.is_some() || !self.conn.as_ref().is_some_and(same) {
            self.connect(url, get.open).await?;
        }
        let limit = self.limits.answer;
        let mut done =
            with_timeout(limit, Apart(pin!(self.exchange(url, get, answer)))).await.unwrap_or(Err(Error::Timeout));
        // The server may have closed a connection that was idle.
        if matches!(done, Err(Error::Cut)) && self.conn.as_ref().is_some_and(|c| c.used && c.to == 0) {
            self.connect(url, get.open).await?;
            done =
                with_timeout(limit, Apart(pin!(self.exchange(url, get, answer)))).await.unwrap_or(Err(Error::Timeout));
        }
        if done.is_err() {
            self.conn = None;
        }
        done
    }

    async fn connect(&mut self, url: &Url<'_>, open: bool) -> Result<(), Error> {
        self.conn = None;
        #[cfg(feature = "tls")]
        let tls = if url.https {
            let tls = self.tls.ok_or(Error::Tls)?;
            // Said before anything is sent.
            tls.ready()?;
            Some(tls)
        } else {
            None
        };
        #[cfg(not(feature = "tls"))]
        if url.https {
            return Err(Error::Tls);
        }
        let limit = self.limits.connect;
        let ip: IpAddr = match url.ip() {
            Some(ip) => ip,
            None => with_timeout(limit, Apart(pin!(self.dns.get_host_by_name(url.host, AddrType::Either))))
                .await
                .map_err(|_| Error::Timeout)?
                .map_err(|_| Error::Name)?,
        };
        if !url.https && !open && !is_nearby(ip) {
            return Err(Error::NotEncrypted);
        }
        let connected = with_timeout(limit, Apart(pin!(self.tcp.connect(SocketAddr::new(ip, url.port))))).await;
        let io = connected.map_err(|_| Error::Timeout)?.map_err(|e| match e.kind() {
            ErrorKind::OutOfMemory => Error::Memory,
            _ => Error::Connect,
        })?;
        #[cfg(feature = "tls")]
        let session = tls.map(|tls| Session::begin(tls, url.host)).transpose()?;
        // It goes to its place before the handshake, which needs the stack. Until
        // that is done nobody may use it.
        let c = self.conn.insert(Conn {
            io,
            https: url.https,
            host: Text::of(url.host).ok_or(Error::Address)?,
            port: url.port,
            #[cfg(feature = "tls")]
            session,
            from: 0,
            to: 0,
            busy: true,
            last: false,
            used: false,
        });
        #[cfg(feature = "tls")]
        if let Some(session) = &mut c.session {
            let mut room = room(self.buffers);
            let done = with_timeout(limit, session.shake(&mut c.io, &mut room)).await;
            if let Err(e) = done.unwrap_or(Err(Error::Timeout)) {
                self.conn = None;
                return Err(e);
            }
        }
        c.busy = false;
        Ok(())
    }

    async fn exchange(&mut self, url: &Url<'_>, get: &Get<'_>, answer: &mut Answer) -> Result<Body, Error> {
        use core::fmt::Write as _;
        let mut ask = Text::<{ MAX + 640 }>::new();
        let path = if url.path.is_empty() { "/" } else { url.path };
        let mut put = || {
            let verb = if get.body.is_some() { "POST" } else { "GET" };
            write!(ask, "{verb} {path} HTTP/1.1\r\nHost: {}", url.host)?;
            if !url.usual_port() {
                write!(ask, ":{}", url.port)?;
            }
            // Who gives pictures of maps away wants to know whom to ask about the program.
            let about = if matches!(get.purpose, Purpose::Look(_)) { ABOUT } else { "" };
            write!(ask, "\r\nUser-Agent: {USER_AGENT}{about}\r\nAccept-Encoding: identity\r\n")?;
            if let Some((first, len)) = get.range {
                write!(ask, "Range: bytes={first}-")?;
                if let Some(len) = len {
                    write!(ask, "{}", first.saturating_add(len.max(1) - 1))?;
                }
                write!(ask, "\r\n")?;
                if let Some(tag) = get.tag.filter(|t| !t.is_empty() && t.bytes().all(|b| matches!(b, b' '..=b'~'))) {
                    write!(ask, "If-Range: {tag}\r\n")?;
                }
            }
            if let Some(b) = get.body {
                let kind = if b.starts_with(['{', '[']) { "application/json" } else { "text/plain; charset=utf-8" };
                write!(ask, "Content-Type: {kind}\r\nContent-Length: {}\r\n", b.len())?;
            }
            write!(ask, "\r\n")
        };
        put().map_err(|_| Error::Address)?;

        let c = self.conn.as_mut().ok_or(Error::Connect)?;
        c.busy = true;
        (c.from, c.to) = (0, 0);
        write_all(c, self.buffers, ask.as_str().as_bytes()).await?;
        if let Some(b) = get.body.filter(|b| !b.is_empty()) {
            write_all(c, self.buffers, b.as_bytes()).await?;
        }
        for _ in 0..=MAX_INTERIM {
            let end = loop {
                if let Some(end) = head_end(&self.buffers.head[c.from..c.to]) {
                    break c.from + end;
                }
                if c.from > 0 {
                    self.buffers.head.copy_within(c.from..c.to, 0);
                    (c.from, c.to) = (0, c.to - c.from);
                }
                if c.to == HEAD {
                    return Err(Error::Answer);
                }
                c.to += fill(c, self.buffers).await?;
            };
            let head = parse(&self.buffers.head[c.from..end]).ok_or(Error::Answer)?;
            c.from = end;
            // "Go on" and hints before the real answer.
            if !(100..200).contains(&head.answer.status) {
                c.used = true;
                c.last = head.close || head.body == Body::Rest;
                c.busy = head.body != Body::Done;
                *answer = head.answer;
                return Ok(head.body);
            }
        }
        Err(Error::Answer)
    }
}

#[cfg(feature = "tls")]
fn room(b: &mut Buffers) -> Room<'_> {
    Room { incoming: &mut b.incoming, outgoing: &mut b.outgoing }
}

async fn write_all<C: Read + Write>(c: &mut Conn<C>, b: &mut Buffers, data: &[u8]) -> Result<(), Error> {
    #[cfg(feature = "tls")]
    if let Some(s) = &mut c.session {
        return s.write_all(&mut c.io, &mut room(b), data).await;
    }
    let _ = b;
    c.io.write_all(data).await.map_err(|_| Error::Cut)?;
    c.io.flush().await.map_err(|_| Error::Cut)
}

/// New bytes. 0 is an end in order: without TLS that proves nothing, so the
/// caller must know the length or a checksum.
async fn read<C: Read + Write>(c: &mut Conn<C>, b: &mut Buffers, out: &mut [u8]) -> Result<usize, Error> {
    #[cfg(feature = "tls")]
    if let Some(s) = &mut c.session {
        return s.read(&mut c.io, &mut room(b), out).await;
    }
    let _ = b;
    c.io.read(out).await.map_err(|_| Error::Cut)
}

/// More bytes behind those in `Buffers::head`.
async fn fill<C: Read + Write>(c: &mut Conn<C>, b: &mut Buffers) -> Result<usize, Error> {
    let free = &mut b.head[c.to..];
    #[cfg(feature = "tls")]
    if let Some(s) = &mut c.session {
        let mut room = Room { incoming: &mut b.incoming, outgoing: &mut b.outgoing };
        return s.read(&mut c.io, &mut room, free).await.and_then(some);
    }
    c.io.read(free).await.map_err(|_| Error::Cut).and_then(some)
}

/// For places where the end must not come yet.
fn some(n: usize) -> Result<usize, Error> {
    if n == 0 { Err(Error::Cut) } else { Ok(n) }
}

/// Bytes up to and with the empty line. Some servers leave out the `\r`.
fn head_end(b: &[u8]) -> Option<usize> {
    let mut line = 0;
    for (i, c) in b.iter().enumerate() {
        if *c == b'\n' {
            if matches!(&b[line..i], b"" | b"\r") {
                return Some(i + 1);
            }
            line = i + 1;
        }
    }
    None
}

struct Head {
    answer: Answer,
    body: Body,
    close: bool,
}

fn number(s: &str) -> Option<u64> {
    if s.bytes().all(|b| b.is_ascii_digit()) { s.parse().ok() } else { None }
}

fn parse(head: &[u8]) -> Option<Head> {
    let mut lines = head.split(|b| *b == b'\n').map(|l| l.strip_suffix(b"\r").unwrap_or(l));
    let first = lines.next()?;
    let minor = first.strip_prefix(b"HTTP/1.")?;
    let [version, b' ', status @ ..] = minor else { return None };
    let status = number(core::str::from_utf8(status.get(..3)?).ok()?)? as u16;
    if status < 100 || !matches!(minor.get(5), None | Some(b' ')) {
        return None;
    }
    let mut a = Answer { status, len: None, total: None, first: None, tag: Text::new(), max_age: None, location: None };
    let (mut close, mut pieces, mut tag, mut date) = (*version == b'0', false, "", "");
    for (i, line) in lines.take_while(|l| !l.is_empty()).enumerate() {
        if i == MAX_HEADERS {
            return None;
        }
        // What is not text is in a header that does not matter here.
        let Ok(line) = core::str::from_utf8(line) else { continue };
        // A space in front continues the line before, long out of use.
        let (name, value) = line.split_once(':').filter(|(n, _)| !n.is_empty() && !n.contains([' ', '\t']))?;
        let value = value.trim_matches([' ', '\t']);
        let is = |n: &str| name.eq_ignore_ascii_case(n);
        let has = |w: &str| value.split(',').any(|v| v.trim().eq_ignore_ascii_case(w));
        if is("content-length") {
            let n = number(value).filter(|_| !value.is_empty())?;
            // Two different lengths are a trick, not a mistake.
            if a.len.replace(n).is_some_and(|old| old != n) {
                return None;
            }
        } else if is("transfer-encoding") {
            // Other kinds were not asked for.
            if !value.eq_ignore_ascii_case("chunked") || pieces {
                return None;
            }
            pieces = true;
        } else if is("content-encoding") {
            if !value.eq_ignore_ascii_case("identity") && !value.is_empty() {
                return None;
            }
        } else if is("connection") {
            close |= has("close");
        } else if is("content-range") && status == 206 {
            let (range, total) = value.strip_prefix("bytes ")?.trim().split_once('/')?;
            let (from, to) = range.split_once('-')?;
            let (from, to) = (number(from).filter(|_| !from.is_empty())?, number(to).filter(|_| !to.is_empty())?);
            a.first = Some(from);
            a.total = if total == "*" { None } else { Some(number(total).filter(|t| to < *t)?) };
            // Checked against the contents' length below.
            let n = to.checked_sub(from)?.checked_add(1)?;
            if a.len.replace(n).is_some_and(|old| old != n) {
                return None;
            }
        } else if is("etag") {
            // A weak mark does not promise the same bytes.
            tag = if value.starts_with("W/") { "" } else { value };
        } else if is("last-modified") {
            date = value;
        } else if is("cache-control") {
            let age = |v: &str| number(v.trim().strip_prefix("max-age=")?);
            a.max_age = value.split(',').find_map(age).map(|n| n.min(u64::from(u32::MAX)) as u32);
        } else if is("location") && matches!(status, 301 | 302 | 303 | 307 | 308) {
            a.location = Text::of(value);
            a.location?;
        }
    }
    a.tag = Text::of(if tag.is_empty() { date } else { tag }).unwrap_or_default();
    if status == 200 {
        a.total = a.len;
    }
    if status == 206 && a.first.is_none() {
        return None;
    }
    let body = match (status, a.len) {
        (100..200 | 204 | 304, _) => Body::Done,
        _ if pieces => Body::NextPiece { first: true },
        (_, Some(0)) => Body::Done,
        (_, Some(n)) => Body::Known(n),
        (_, None) => Body::Rest,
    };
    if pieces && status != 206 {
        // The length of the pieces counts, whatever else was said.
        close |= a.len.is_some();
        (a.len, a.total) = (None, None);
    }
    Some(Head { answer: a, body, close })
}

/// An answer whose contents are read next. If it is dropped before the end,
/// the next request makes a new connection.
pub struct Reply<'c, 'a, T: TcpConnect + 'a, D: Dns> {
    client: &'c mut Client<'a, T, D>,
    pub answer: Answer,
    body: Body,
    begin: Instant,
    /// Bytes handed over, how many there may be, and how many there must be.
    got: u64,
    most: u64,
    exact: Option<u64>,
}

impl<'a, T: TcpConnect + 'a, D: Dns> Reply<'_, 'a, T, D> {
    /// The next bytes; 0 at the end. An early end is [`Error::Cut`], too much
    /// is [`Error::Answer`], and after either nothing more comes.
    pub async fn read(&mut self, out: &mut [u8]) -> Result<usize, Error> {
        if out.is_empty() || self.body == Body::Done {
            return Ok(0);
        }
        let limit = self.client.limits.silence.min(self.time_left());
        let done = with_timeout(limit, self.read_on(out)).await.unwrap_or(Err(Error::Timeout));
        let done = done.and_then(|n| self.count(n));
        if done.is_err() {
            self.client.conn = None;
            self.body = Body::Done;
        }
        done
    }

    fn time_left(&self) -> Duration {
        let l = &self.client.limits;
        let earned = Duration::from_millis(self.got.saturating_mul(1000) / u64::from(l.slowest.max(1)));
        let all = l.whole.checked_add(earned).unwrap_or(Duration::MAX);
        all.checked_sub(self.begin.elapsed()).unwrap_or(Duration::MIN)
    }

    /// Whether these bytes, or this end, may come now.
    fn count(&mut self, n: usize) -> Result<usize, Error> {
        self.got = self.got.saturating_add(n as u64);
        if self.got > self.most.min(self.exact.unwrap_or(u64::MAX)) {
            return Err(Error::Answer);
        }
        if n == 0 && self.exact.is_some_and(|all| self.got < all) {
            return Err(Error::Cut);
        }
        Ok(n)
    }

    async fn read_on(&mut self, out: &mut [u8]) -> Result<usize, Error> {
        loop {
            match self.body {
                Body::Done => return Ok(0),
                Body::Known(left) => {
                    let n = self.next(out, left).await.and_then(some)?;
                    let left = left - n as u64;
                    self.body = if left > 0 { Body::Known(left) } else { Body::Done };
                    self.free();
                    return Ok(n);
                }
                Body::Rest => {
                    let n = self.next(out, u64::MAX).await?;
                    if n == 0 {
                        self.body = Body::Done;
                    }
                    return Ok(n);
                }
                Body::Piece(left) => {
                    let n = self.next(out, left).await.and_then(some)?;
                    let left = left - n as u64;
                    self.body = if left > 0 { Body::Piece(left) } else { Body::NextPiece { first: false } };
                    return Ok(n);
                }
                Body::NextPiece { first } => {
                    if !first && !self.line().await?.is_empty() {
                        return Err(Error::Answer);
                    }
                    let line = self.line().await?;
                    let digits = line.as_str().split(';').next().unwrap_or("").trim_end();
                    let hex = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_hexdigit());
                    let n = u64::from_str_radix(digits, 16).ok().filter(|_| hex).ok_or(Error::Answer)?;
                    if n > 0 {
                        self.body = Body::Piece(n);
                        continue;
                    }
                    // Headers may follow; nobody needs them.
                    let mut lines = 0;
                    while !self.line().await?.is_empty() {
                        lines += 1;
                        if lines > 32 {
                            return Err(Error::Answer);
                        }
                    }
                    self.body = Body::Done;
                    self.free();
                }
            }
        }
    }

    /// The connection can be used again.
    fn free(&mut self) {
        if let (Body::Done, Some(c)) = (self.body, &mut self.client.conn) {
            c.busy = false;
        }
    }

    /// Up to `most` bytes: those that came with the head, then new ones.
    async fn next(&mut self, out: &mut [u8], most: u64) -> Result<usize, Error> {
        let b = &mut *self.client.buffers;
        let c = self.client.conn.as_mut().ok_or(Error::Cut)?;
        let n = out.len().min(usize::try_from(most).unwrap_or(usize::MAX));
        let out = &mut out[..n];
        if c.from < c.to {
            let n = n.min(c.to - c.from);
            out[..n].copy_from_slice(&b.head[c.from..c.from + n]);
            c.from += n;
            return Ok(n);
        }
        read(c, b, out).await
    }

    /// A line between the pieces.
    async fn line(&mut self) -> Result<Text<LINE>, Error> {
        let mut line = Text::<LINE>::new();
        for _ in 0..LINE {
            let mut b = [0];
            self.next(&mut b, 1).await.and_then(some)?;
            match b[0] {
                b'\n' => return Ok(line),
                b'\r' => {}
                b if b.is_ascii() => {
                    line.push(core::str::from_utf8(&[b]).unwrap_or("")).ok_or(Error::Answer)?;
                }
                _ => return Err(Error::Answer),
            }
        }
        Err(Error::Answer)
    }

    /// Everything at once, if it fits.
    pub async fn read_all<'o>(&mut self, out: &'o mut [u8]) -> Result<&'o [u8], Error> {
        let mut n = 0;
        loop {
            if n == out.len() {
                // One byte more shows that it is too long.
                return if self.read(&mut [0]).await? == 0 { Ok(out) } else { Err(Error::Answer) };
            }
            match self.read(&mut out[n..]).await? {
                0 => return Ok(&out[..n]),
                more => n += more,
            }
        }
    }
}
