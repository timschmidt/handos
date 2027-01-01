//! A web server on 127.0.0.1 for the tests, with files and a bad line.

use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Files behind a list, as `cargo xtask maps serve` offers them.
pub struct Server {
    pub port: u16,
    /// Path and range of each request.
    pub seen: Arc<Mutex<Vec<(String, String)>>>,
    files: Files,
    /// The connection breaks after so many bytes of a file.
    pub cut: Arc<AtomicUsize>,
}

type Files = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

pub const NEVER: usize = usize::MAX;

/// Makes the file at a path as it is asked for.
type Make = fn(&str) -> Option<Vec<u8>>;

impl Server {
    #[allow(dead_code, reason = "not every test needs it")]
    pub fn new(files: Vec<(&str, Vec<u8>)>) -> Self {
        Self::with(files, |_| None)
    }

    pub fn with(files: Vec<(&str, Vec<u8>)>, make: Make) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (seen, cut): (Arc<Mutex<Vec<_>>>, _) = (Arc::default(), Arc::new(AtomicUsize::new(NEVER)));
        let files: Files = Arc::new(Mutex::new(files.into_iter().map(|(n, f)| (n.into(), f)).collect()));
        let (log, limit, all) = (seen.clone(), cut.clone(), files.clone());
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let (log, limit, files) = (log.clone(), limit.clone(), all.clone());
                s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
                std::thread::spawn(move || answer(s, (&files, make), &log, &limit));
            }
        });
        Self { port, seen, files, cut }
    }

    /// Another file, or a new one in place of an old one.
    #[allow(dead_code, reason = "not every test needs it")]
    pub fn put(&self, name: &str, file: Vec<u8>) {
        let mut files = self.files.lock().unwrap();
        files.retain(|f| f.0 != name);
        files.push((name.into(), file));
    }

    #[allow(dead_code, reason = "not every test needs it")]
    pub fn requests(&self, path: &str) -> Vec<String> {
        self.seen.lock().unwrap().iter().filter(|r| r.0 == path).map(|r| r.1.clone()).collect()
    }
}

fn answer(
    s: TcpStream,
    (files, make): (&Files, Make),
    log: &Mutex<Vec<(String, String)>>,
    cut: &AtomicUsize,
) -> Option<()> {
    let mut s = BufReader::new(s);
    loop {
        let (mut path, mut range) = (String::new(), String::new());
        loop {
            let mut line = String::new();
            s.read_line(&mut line).ok().filter(|n| *n > 0)?;
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some(p) = line.strip_prefix("GET ") {
                path = p.split(' ').next()?.into();
            }
            if let Some(r) = line.strip_prefix("Range: bytes=") {
                range = r.into();
            }
        }
        log.lock().unwrap().push((path.clone(), range.clone()));
        let files = files.lock().unwrap().clone();
        let out = s.get_mut();
        if path == "/" {
            let list: String = files
                .iter()
                .map(|(name, f)| {
                    let sum: String = Sha256::digest(f).iter().map(|b| format!("{b:02x}")).collect();
                    let sum = if name.ends_with(".hmap") { sum } else { "-".into() };
                    format!("{} {sum} {name}\n", f.len())
                })
                .collect();
            write!(out, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{list}", list.len()).ok()?;
            continue;
        }
        let found = files.iter().find(|f| f.0.replace(' ', "%20") == path[1..]).map(|f| f.1.clone());
        let Some(f) = found.or_else(|| make(&path[1..])) else {
            write!(out, "HTTP/1.1 404 No\r\nContent-Length: 0\r\n\r\n").ok()?;
            continue;
        };
        let (from, to) = range.split_once('-').map_or((0, f.len()), |(a, b)| {
            (a.parse().unwrap(), b.parse::<usize>().map_or(f.len(), |b| (b + 1).min(f.len())))
        });
        let part = &f[from..to];
        let status = if range.is_empty() { "200 OK" } else { "206 Part" };
        write!(out, "HTTP/1.1 {status}\r\nETag: \"1\"\r\nContent-Length: {}\r\n", part.len()).ok()?;
        if !range.is_empty() {
            write!(out, "Content-Range: bytes {from}-{}/{}\r\n", to - 1, f.len()).ok()?;
        }
        write!(out, "\r\n").ok()?;
        let left = cut.load(SeqCst);
        if left < part.len() {
            out.write_all(&part[..left]).ok()?;
            return None;
        }
        out.write_all(part).ok()?;
    }
}
