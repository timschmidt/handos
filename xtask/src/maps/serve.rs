//! A small web server for map files, for devices on the same network.
//!
//! `GET /` lists the files, one line of `bytes sha256 name` each, with `-` for
//! the checksum of a `.pmtiles` file, which is never loaded as a whole;
//! `GET /name` sends one, whole or a range of it. Only `.hmap` and `.pmtiles` files that lie in
//! the folder itself are offered, and only to local addresses.
use anyhow::{Context, ensure};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Ipv6Addr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Connections at the same time.
const MAX_CLIENTS: usize = 32;
const MAX_HEAD: u64 = 16 << 10;

fn is_local(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
    }
}

/// Name, length and path of the files offered.
fn list(folder: &Path) -> std::io::Result<Vec<(String, u64, PathBuf)>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(folder)? {
        let path = e?.path();
        let known = path.extension().is_some_and(|x| x == "hmap" || x == "pmtiles");
        // A file that has gone meanwhile is not an error.
        if let (true, Ok(m), Some(name)) = (known, path.metadata(), path.file_name().and_then(|n| n.to_str()))
            && m.is_file()
            && !name.starts_with('.')
            && !name.contains(char::is_control)
        {
            out.push((name.to_owned(), m.len(), path));
        }
    }
    out.sort();
    Ok(out)
}

/// A folder, and the checksums of its files as long as they do not change.
struct Folder {
    path: PathBuf,
    sums: Mutex<HashMap<PathBuf, (u64, SystemTime, String)>>,
}

impl Folder {
    fn new(path: &Path) -> Self {
        Self { path: path.to_owned(), sums: Mutex::default() }
    }

    /// `None` if the file has gone or changes right now.
    fn sum(&self, path: &Path) -> Option<String> {
        let state = || path.metadata().and_then(|m| Ok((m.len(), m.modified()?))).ok();
        let (len, time) = state()?;
        let sums = || self.sums.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((l, t, sum)) = sums().get(path)
            && (*l, *t) == (len, time)
        {
            return Some(sum.clone());
        }
        let (mut file, mut hash, mut buf) = (File::open(path).ok()?, Sha256::new(), vec![0; 1 << 20]);
        loop {
            match file.read(&mut buf).ok()? {
                0 => break,
                n => hash.update(&buf[..n]),
            }
        }
        let sum: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        (state()? == (len, time)).then(|| sums().insert(path.to_owned(), (len, time, sum.clone())));
        Some(sum)
    }

    /// The list as the device reads it: see `hand_net::maps`.
    fn text(&self) -> std::io::Result<String> {
        let mut out = String::new();
        for (name, len, path) in list(&self.path)? {
            let whole = path.extension().is_some_and(|x| x == "hmap");
            if let Some(sum) = if whole { self.sum(&path) } else { Some("-".to_owned()) } {
                out += &format!("{len} {sum} {name}\n");
            }
        }
        Ok(out)
    }
}

/// Print the list, for a folder that another web server offers. The device
/// asks for the files beside it.
pub fn print_list(folder: &Path) -> anyhow::Result<()> {
    print!("{}", Folder::new(folder).text().with_context(|| folder.display().to_string())?);
    Ok(())
}

fn percent_decode(s: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut b = s.bytes();
    while let Some(c) = b.next() {
        out.push(match c {
            b'%' => {
                let mut digit = || char::from(b.next()?).to_digit(16);
                (digit()? * 16 + digit()?) as u8
            }
            c => c,
        });
    }
    String::from_utf8(out).ok()
}

#[derive(Debug, PartialEq)]
enum Part {
    Whole,
    /// First byte and length.
    Range(u64, u64),
    Outside,
}

/// What a `Range` header asks of a file. Several ranges, and what is not
/// understood, give the whole file, as the standard allows.
fn part(range: Option<&str>, len: u64) -> Part {
    let Some((a, b)) = range.and_then(|r| r.trim().strip_prefix("bytes=")?.split_once('-')) else {
        return Part::Whole;
    };
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse::<u64>().ok()).flatten();
    match (a, digits(a), digits(b)) {
        ("", _, Some(n)) if n == 0 || len == 0 => Part::Outside,
        ("", _, Some(n)) => Part::Range(len - n.min(len), n.min(len)),
        (_, Some(a), end) if end.is_some() || b.is_empty() => {
            let last = end.unwrap_or(u64::MAX);
            match a {
                _ if last < a => Part::Whole,
                a if a >= len => Part::Outside,
                a => Part::Range(a, last.min(len - 1) - a + 1),
            }
        }
        _ => Part::Whole,
    }
}

struct Request {
    method: String,
    path: String,
    range: Option<String>,
    if_range: Option<String>,
    close: bool,
}

/// The next request, or `None` when the other side is done.
fn request(from: &mut impl BufRead) -> std::io::Result<Option<Request>> {
    let bad = || std::io::Error::other("not a request");
    let mut head = from.take(MAX_HEAD);
    let mut line = String::new();
    if head.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    let mut words = line.split_whitespace();
    let (Some(method), Some(path), Some(version)) = (words.next(), words.next(), words.next()) else {
        return Err(bad());
    };
    let mut r = Request {
        method: method.to_owned(),
        path: path.to_owned(),
        range: None,
        if_range: None,
        close: version != "HTTP/1.1",
    };
    loop {
        line.clear();
        if head.read_line(&mut line)? == 0 {
            return Err(bad());
        }
        if line.trim().is_empty() {
            return Ok(Some(r));
        }
        let Some((name, value)) = line.split_once(':') else { return Err(bad()) };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "range" => r.range = Some(value.to_owned()),
            "if-range" => r.if_range = Some(value.to_owned()),
            "connection" if value.eq_ignore_ascii_case("close") => r.close = true,
            // A body would be taken for the next request.
            "content-length" | "transfer-encoding" => r.close = true,
            _ => {}
        }
    }
}

fn answer(folder: &Folder, r: &Request, out: &mut impl Write) -> std::io::Result<()> {
    let body = r.method != "HEAD";
    let text = |out: &mut dyn Write, status: &str, more: &str, text: &str| {
        let kind = "text/plain; charset=utf-8";
        write!(out, "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n{more}\r\n", text.len())?;
        if body { out.write_all(text.as_bytes()) } else { Ok(()) }
    };
    if r.method != "GET" && r.method != "HEAD" {
        return text(out, "405 Method Not Allowed", "Allow: GET, HEAD\r\n", "only GET and HEAD\n");
    }
    let path = r.path.split('?').next().unwrap_or_default();
    if path == "/" {
        return text(out, "200 OK", "", &folder.text()?);
    }
    // The name is only compared with the list, so no path leads elsewhere.
    let name = path.strip_prefix('/').and_then(percent_decode);
    let found =
        list(&folder.path)?.into_iter().find(|f| Some(&f.0) == name.as_ref()).and_then(|f| File::open(f.2).ok());
    let Some(mut file) = found else { return text(out, "404 Not Found", "", "no such map\n") };
    let meta = file.metadata()?;
    let len = meta.len();
    let changed = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).unwrap_or_default();
    let tag = format!("\"{len:x}-{:x}\"", changed.as_nanos());
    // A download goes on only if the file is still the same.
    let same = r.if_range.as_ref().is_none_or(|t| *t == tag);
    let (status, from, n, more) = match part(r.range.as_deref().filter(|_| same), len) {
        Part::Whole => ("200 OK", 0, len, String::new()),
        Part::Range(from, n) => {
            ("206 Partial Content", from, n, format!("Content-Range: bytes {from}-{}/{len}\r\n", from + n - 1))
        }
        Part::Outside => {
            return text(out, "416 Range Not Satisfiable", &format!("Content-Range: bytes */{len}\r\n"), "");
        }
    };
    let fixed = "Content-Type: application/octet-stream\r\nAccept-Ranges: bytes";
    write!(out, "HTTP/1.1 {status}\r\n{fixed}\r\nETag: {tag}\r\nContent-Length: {n}\r\n{more}\r\n")?;
    if body {
        file.seek(SeekFrom::Start(from))?;
        let sent = std::io::copy(&mut file.take(n), out)?;
        // Too little was sent: only closing the connection tells.
        if sent < n {
            return Err(std::io::Error::other("the file became shorter"));
        }
    }
    Ok(())
}

fn client(folder: &Folder, stream: TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    stream.set_nodelay(true)?;
    let mut from = BufReader::new(stream.try_clone()?);
    let mut to = stream;
    while let Some(r) = request(&mut from)? {
        answer(folder, &r, &mut to)?;
        if r.close {
            break;
        }
    }
    Ok(())
}

fn accept(folder: Arc<Folder>, listener: &TcpListener) {
    let clients = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            // Out of handles, for example; do not spin.
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        if !stream.peer_addr().is_ok_and(|a| is_local(a.ip())) {
            continue;
        }
        if clients.fetch_add(1, Ordering::Relaxed) >= MAX_CLIENTS {
            clients.fetch_sub(1, Ordering::Relaxed);
            continue;
        }
        let (folder, clients) = (folder.clone(), clients.clone());
        std::thread::spawn(move || {
            // A client that goes away is no concern of the others.
            let _ = client(&folder, stream);
            clients.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

pub fn serve(folder: &Path, port: u16) -> anyhow::Result<()> {
    let files = list(folder).with_context(|| folder.display().to_string())?;
    ensure!(!files.is_empty(), "no .hmap or .pmtiles files in {}", folder.display());
    // Both IP versions if the system has them.
    let listener = TcpListener::bind((Ipv6Addr::UNSPECIFIED, port))
        .or_else(|_| TcpListener::bind(("0.0.0.0", port)))
        .with_context(|| format!("port {port}"))?;
    // Choosing a route sends nothing, but tells our own address.
    let own = UdpSocket::bind("0.0.0.0:0").and_then(|s| s.connect("192.0.2.1:9").and_then(|()| s.local_addr()));
    let own = own.map_or("localhost".to_owned(), |a| a.ip().to_string());
    println!("{} files at http://{own}:{}/ for this network; Ctrl-C ends", files.len(), listener.local_addr()?.port());
    let folder = Folder::new(folder);
    // Once now, so that the first device need not wait.
    folder.text()?;
    accept(Arc::new(folder), &listener);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        let p = |r| part(Some(r), 100);
        assert_eq!(part(None, 100), Part::Whole);
        assert_eq!(p("bytes=0-0"), Part::Range(0, 1));
        assert_eq!(p("bytes=90-"), Part::Range(90, 10));
        assert_eq!(p("bytes=90-500"), Part::Range(90, 10));
        assert_eq!(p("bytes=-10"), Part::Range(90, 10));
        assert_eq!(p("bytes=-1000"), Part::Range(0, 100));
        assert_eq!(p("bytes=100-"), Part::Outside);
        assert_eq!(p("bytes=-0"), Part::Outside);
        for odd in ["bytes=5-2", "bytes=a-b", "bytes=1-2,5-6", "lines=1-2", "bytes=", "bytes=-", "bytes=+1-2"] {
            assert_eq!(p(odd), Part::Whole, "{odd}");
        }
        assert_eq!(part(Some("bytes=0-"), 0), Part::Outside);
    }

    #[test]
    fn only_local_peers() {
        for ip in
            ["127.0.0.1", "10.1.2.3", "192.168.1.9", "169.254.3.4", "::1", "fe80::1", "fd00::5", "::ffff:10.0.0.1"]
        {
            assert!(is_local(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "172.32.0.1", "2001:db8::1", "::ffff:8.8.8.8"] {
            assert!(!is_local(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn serves_files_and_nothing_else() {
        let folder = std::env::temp_dir().join(format!("handos-serve-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let content: Vec<u8> = (0..=255).collect();
        std::fs::write(folder.join("a map.hmap"), &content).unwrap();
        std::fs::write(folder.join("secret.txt"), "no").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let shared = Arc::new(Folder::new(&folder));
        std::thread::spawn(move || accept(shared, &listener));

        let ask = |text: &str| {
            let mut s = TcpStream::connect(address).unwrap();
            s.write_all(text.as_bytes()).unwrap();
            let mut out = Vec::new();
            s.read_to_end(&mut out).unwrap();
            let at = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            (String::from_utf8(out[..at].to_vec()).unwrap(), out[at + 4..].to_vec())
        };
        let get = |path: &str, more: &str| ask(&format!("GET {path} HTTP/1.1\r\nConnection: close\r\n{more}\r\n"));
        std::fs::write(folder.join("all.pmtiles"), "12345").unwrap();
        // The sum of the bytes 0 to 255, from `sha256sum`.
        let sum = "40aff2e9d2d8922e47afd4648e6967497158785fbd1da870e7110266bf944880";
        let list = |sum| format!("256 {sum} a map.hmap\n5 - all.pmtiles\n");
        assert_eq!(String::from_utf8(get("/", "").1).unwrap(), list(sum));
        // Another content of the same length.
        std::fs::write(folder.join("a map.hmap"), [0; 256]).unwrap();
        let sum = "5341e6b2646979a70e57653007a1f310169421ec9bdd9f1a5648f75ade005af1";
        assert_eq!(String::from_utf8(get("/", "").1).unwrap(), list(sum));
        std::fs::write(folder.join("a map.hmap"), &content).unwrap();
        let (head, body) = get("/a%20map.hmap", "");
        assert!(head.starts_with("HTTP/1.1 200") && body == content);
        let (head, body) = get("/a%20map.hmap", "Range: bytes=16-31\r\n");
        assert!(head.contains("206") && head.contains("Content-Range: bytes 16-31/256"), "{head}");
        assert_eq!(body, &content[16..32]);
        let tag = head.lines().find_map(|l| l.strip_prefix("ETag: ")).unwrap().to_owned();
        assert_eq!(get("/a%20map.hmap", &format!("Range: bytes=250-\r\nIf-Range: {tag}\r\n")).1.len(), 6);
        assert_eq!(get("/a%20map.hmap", "Range: bytes=250-\r\nIf-Range: \"old\"\r\n").1.len(), 256);
        assert!(get("/a%20map.hmap", "Range: bytes=256-\r\n").0.starts_with("HTTP/1.1 416"));
        for path in ["/secret.txt", "/../secret.txt", "/%2e%2e/secret.txt", "//etc/passwd", "/a%2", "/%ff", "x"] {
            assert!(get(path, "").0.starts_with("HTTP/1.1 404"), "{path}");
        }
        // Two requests over one connection, the first without a body.
        let (head, rest) = ask("HEAD /a%20map.hmap HTTP/1.1\r\n\r\nPOST / HTTP/1.1\r\nConnection: close\r\n\r\n");
        assert!(head.contains("Content-Length: 256") && rest.starts_with(b"HTTP/1.1 405"));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
