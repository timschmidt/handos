//! The device's side over tokio, and servers with a fixed behaviour.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use embedded_io_adapters::tokio_1::FromTokio;
use embedded_nal_async::{AddrType, Dns, TcpConnect};

/// Every name leads to this PC, unless `at` says something else.
pub struct Net {
    pub at: IpAddr,
    pub connects: AtomicUsize,
    /// It has no memory for a connection.
    pub poor: bool,
    /// Names that were looked up.
    pub asked: Mutex<Vec<String>>,
}

impl Net {
    pub fn new() -> Self {
        Self { at: Ipv4Addr::LOCALHOST.into(), connects: AtomicUsize::new(0), poor: false, asked: Mutex::default() }
    }
}

impl TcpConnect for Net {
    type Error = std::io::Error;
    type Connection<'a> = FromTokio<tokio::net::TcpStream>;

    async fn connect<'a>(&'a self, remote: SocketAddr) -> std::io::Result<Self::Connection<'a>> {
        self.connects.fetch_add(1, Relaxed);
        if self.poor {
            return Err(std::io::ErrorKind::OutOfMemory.into());
        }
        let s = tokio::net::TcpStream::connect(remote).await?;
        s.set_nodelay(true)?;
        Ok(FromTokio::new(s))
    }
}

impl Dns for Net {
    type Error = std::io::Error;

    async fn get_host_by_name(&self, host: &str, _: AddrType) -> std::io::Result<IpAddr> {
        self.asked.lock().unwrap().push(host.to_owned());
        if host.ends_with(".invalid") { Err(std::io::ErrorKind::NotFound.into()) } else { Ok(self.at) }
    }
    async fn get_host_by_address(&self, _: IpAddr, _: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

pub fn run<F: Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
}

pub trait Both: Read + Write + Send {}
impl<T: Read + Write + Send> Both for T {}

/// The lines of one request.
pub type Request = Vec<String>;

pub fn header(r: &Request, name: &str) -> Option<String> {
    let of = |l: &String| {
        let (n, v) = l.split_once(": ")?;
        n.eq_ignore_ascii_case(name).then(|| v.to_owned())
    };
    r.iter().find_map(of)
}

pub struct Server {
    pub port: u16,
    pub seen: Arc<Mutex<Vec<Request>>>,
}

impl Server {
    /// Raw connections.
    pub fn raw(each: impl Fn(TcpStream) + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let each = Arc::new(each);
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let each = each.clone();
                // So that no thread waits for ever when a test is over.
                s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
                s.set_nodelay(true).unwrap();
                std::thread::spawn(move || each(s));
            }
        });
        Self { port, seen: Arc::default() }
    }

    /// HTTP over what `wrap` makes of a connection. `answer` writes to the
    /// stream; with `false` the connection ends.
    pub fn over(
        wrap: impl Fn(TcpStream) -> Option<Box<dyn Both>> + Send + Sync + 'static,
        answer: impl Fn(&Request, &mut dyn Write) -> std::io::Result<bool> + Send + Sync + 'static,
    ) -> Self {
        let seen: Arc<Mutex<Vec<Request>>> = Arc::default();
        let log = seen.clone();
        let raw = Self::raw(move |s| {
            let Some(s) = wrap(s) else { return };
            let mut s = BufReader::new(s);
            loop {
                let mut request = Request::new();
                loop {
                    let mut line = String::new();
                    if !s.read_line(&mut line).is_ok_and(|n| n > 0) {
                        return;
                    }
                    let line = line.strip_suffix("\r\n").expect("lines end so");
                    if line.is_empty() {
                        break;
                    }
                    request.push(line.to_owned());
                }
                log.lock().unwrap().push(request.clone());
                let more = answer(&request, s.get_mut());
                if s.get_mut().flush().is_err() || !more.unwrap_or(false) {
                    return;
                }
            }
        });
        Self { seen, ..raw }
    }

    pub fn http(answer: impl Fn(&Request, &mut dyn Write) -> std::io::Result<bool> + Send + Sync + 'static) -> Self {
        Self::over(|s| Some(Box::new(s)), answer)
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    pub fn requests(&self) -> Vec<Request> {
        self.seen.lock().unwrap().clone()
    }
}

/// `GET /path HTTP/1.1` to `/path`.
pub fn path(r: &Request) -> &str {
    r[0].split(' ').nth(1).unwrap()
}

/// Sends `file` as a good server does, with ranges and `If-Range`.
pub fn send_file(r: &Request, out: &mut dyn Write, file: &[u8], tag: &str) -> std::io::Result<bool> {
    let range = header(r, "Range").filter(|_| header(r, "If-Range").is_none_or(|t| t == tag));
    let range = range.map(|r| {
        let (a, b) = r.strip_prefix("bytes=").unwrap().split_once('-').unwrap();
        (a.parse::<usize>().unwrap(), b.parse::<usize>().map_or(file.len(), |b| (b + 1).min(file.len())))
    });
    match range {
        Some((a, _)) if a >= file.len() => write!(out, "HTTP/1.1 416 No\r\nContent-Length: 0\r\n\r\n")?,
        Some((a, b)) => {
            let n = file.len();
            write!(out, "HTTP/1.1 206 Part\r\nETag: {tag}\r\nContent-Range: bytes {a}-{}/{n}\r\n", b - 1)?;
            write!(out, "Content-Length: {}\r\n\r\n", b - a)?;
            out.write_all(&file[a..b])?;
        }
        None => {
            write!(out, "HTTP/1.1 200 OK\r\nETag: {tag}\r\nContent-Length: {}\r\n\r\n", file.len())?;
            out.write_all(file)?;
        }
    }
    Ok(true)
}
