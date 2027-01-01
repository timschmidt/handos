use std::io::Write;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use hand_net::Error;
use hand_net::http::{Buffers, Client, Get, USER_AGENT};
use hand_net::tiles::{Purpose::Keep, View, request};

use crate::net::{Net, Server, header, path, run, send_file};

/// Fetches in small pieces and hands back everything.
async fn get(client: &mut Client<'_, Net, Net>, g: &Get<'_>) -> Result<Vec<u8>, Error> {
    let mut reply = client.get(g).await?;
    let (mut out, mut piece) = (Vec::new(), [0; 700]);
    loop {
        match reply.read(&mut piece).await? {
            0 => return Ok(out),
            n => out.extend_from_slice(&piece[..n]),
        }
    }
}

fn with<R>(net: &Net, f: impl AsyncFnOnce(&mut Client<'_, Net, Net>) -> R) -> R {
    let mut buffers = Box::new(Buffers::new());
    let mut client = Client::plain(net, net, &mut buffers);
    run(f(&mut client))
}

fn one(answer: &'static [u8]) -> Result<Vec<u8>, Error> {
    let server = Server::http(move |_, out| out.write_all(answer).map(|()| false));
    with(&Net::new(), async |c| get(c, &Get::new(&server.url("/"), Keep)).await)
}

#[test]
fn asks_politely_and_says_nothing_more() {
    let server = Server::http(|r, out| send_file(r, out, b"0123456789", "\"a\""));
    let net = Net::new();
    with(&net, async |c| {
        let url = server.url("/a%20b.hmap?x=1#part");
        assert_eq!(get(c, &Get::new(&url, Keep)).await.unwrap(), b"0123456789");
        assert_eq!(get(c, &Get::new(&url, Keep).range(3, Some(4))).await.unwrap(), b"3456");
        assert_eq!(get(c, &Get::new(&url, Keep).range(8, None)).await.unwrap(), b"89");
        let tagged = |tag| Get::new(&url, Keep).range(8, None).tag(tag);
        assert_eq!(get(c, &tagged("\"a\"")).await.unwrap(), b"89");
        assert_eq!(get(c, &tagged("\"b\"")).await, Err(Error::Changed));
        assert_eq!(get(c, &Get::new(&url, Keep).range(10, None)).await, Err(Error::Status(416)));
    });
    let all = server.requests();
    let host = format!("Host: 127.0.0.1:{}", server.port);
    let agent = format!("User-Agent: {USER_AGENT}");
    assert_eq!(all[0], ["GET /a%20b.hmap?x=1 HTTP/1.1", &host, &agent, "Accept-Encoding: identity"]);
    assert_eq!(header(&all[1], "Range").unwrap(), "bytes=3-6");
    assert_eq!(
        (header(&all[3], "Range").unwrap(), header(&all[3], "If-Range").unwrap()),
        ("bytes=8-".into(), "\"a\"".into())
    );
    assert!(USER_AGENT.starts_with("HandOS/") && USER_AGENT.len() < 16);
    // Those who give pictures of maps away want to know whom to ask. And
    // nothing else tells one device from another.
    let template = server.url("/{z}/{x}/{y}.png");
    let view = View { zoom: 3, x: (1, 1), y: (2, 2) };
    let (url, purpose) = request(&template, &view, 1, 2).unwrap();
    with(&net, async |c| get(c, &Get::new(url.as_str(), purpose)).await).unwrap();
    let about = format!("{agent} (+https://timschmidt.github.io/handos/)");
    assert_eq!(server.requests()[6], ["GET /3/1/2.png HTTP/1.1", &host, &about, "Accept-Encoding: identity"]);
    // One connection, and a new one after an answer that was not read.
    assert_eq!(net.connects.load(Relaxed), 3);
}

#[test]
fn pieces() {
    let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";
    let server = Server::http(move |r, out| {
        let body = match path(r) {
            "/good" => "5\r\nhello\r\n00001;note=1\r\n \r\nA\r\n0123456789\r\n0\r\nX-More: 1\r\n\r\n",
            "/sign" => "+5\r\nhello\r\n0\r\n\r\n",
            "/long" => "5\r\nhello!\r\n0\r\n\r\n",
            "/huge" => "ffffffffffffffffff\r\n",
            "/none" => "\r\n",
            _ => "5\r\nhel",
        };
        // In odd parts, to meet every boundary.
        for part in format!("{head}{body}").as_bytes().chunks(3) {
            out.write_all(part)?;
            out.flush()?;
        }
        Ok(path(r) == "/good")
    });
    let net = Net::new();
    with(&net, async |c| {
        for _ in 0..3 {
            assert_eq!(get(c, &Get::new(&server.url("/good"), Keep)).await.unwrap(), b"hello 0123456789");
        }
        assert_eq!(net.connects.load(Relaxed), 1);
        for bad in ["/sign", "/long", "/huge", "/none"] {
            assert_eq!(get(c, &Get::new(&server.url(bad), Keep)).await, Err(Error::Answer), "{bad}");
        }
        assert_eq!(get(c, &Get::new(&server.url("/cut"), Keep)).await, Err(Error::Cut));
    });
}

#[test]
fn odd_answers() {
    // Old servers: no length, the end is the end of the connection.
    assert_eq!(one(b"HTTP/1.0 200 OK\n\nhello").unwrap(), b"hello");
    assert_eq!(one(b"HTTP/1.1 200\r\ncontent-length:5\r\n\r\nhello").unwrap(), b"hello");
    assert_eq!(one(b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").unwrap(), b"ok");
    assert_eq!(one(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n"), Err(Error::Status(404)));
    assert_eq!(one(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nhello"), Err(Error::Cut));
    assert_eq!(one(b"HTTP/1.1 200 OK\r\nContent-Le"), Err(Error::Cut));
    assert_eq!(one(b""), Err(Error::Cut));
    for bad in [
        &b"HTTP/2 200 OK\r\n\r\n"[..],
        b"SSH-2.0-OpenSSH\r\n\r\n",
        b"HTTP/1.1 20 OK\r\n\r\n",
        b"HTTP/1.1 2000 OK\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nno colon\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\nhello!",
        b"HTTP/1.1 200 OK\r\nContent-Length: -5\r\n\r\nhello",
        b"HTTP/1.1 200 OK\r\nContent-Length : 5\r\n\r\nhello",
        b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 5\r\n\r\nhello",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n",
        // Parts of a file that nobody asked for.
        b"HTTP/1.1 206 Part\r\nContent-Range: bytes 0-4/9\r\nContent-Length: 5\r\n\r\nhello",
    ] {
        assert_eq!(one(bad), Err(Error::Answer), "{}", String::from_utf8_lossy(bad));
    }
    // A head without an end.
    let server = Server::http(|_, out| {
        write!(out, "HTTP/1.1 200 OK\r\n")?;
        while write!(out, "X-Rule: {}\r\n", "x".repeat(90)).is_ok() {}
        Ok(false)
    });
    let e = with(&Net::new(), async |c| get(c, &Get::new(&server.url("/"), Keep)).await);
    assert_eq!(e, Err(Error::Answer));
}

#[test]
fn only_the_part_that_was_asked_for() {
    let answers = |r: &crate::net::Request, out: &mut dyn Write| {
        let head = match path(r) {
            "/other" => "206 P\r\nContent-Range: bytes 4-7/10",
            "/more" => "206 P\r\nContent-Range: bytes 3-9/10",
            "/total" => "206 P\r\nContent-Range: bytes 3-6/5",
            "/none" => "206 P",
            _ => "200 OK",
        };
        write!(out, "HTTP/1.1 {head}\r\n\r\n3456789").map(|()| false)
    };
    let server = Server::http(answers);
    with(&Net::new(), async |c| {
        for bad in ["/other", "/more", "/total", "/none"] {
            let e = get(c, &Get::new(&server.url(bad), Keep).range(3, Some(4))).await;
            assert_eq!(e, Err(Error::Answer), "{bad}");
        }
        let whole = get(c, &Get::new(&server.url("/whole"), Keep).range(3, Some(4))).await;
        assert_eq!(whole, Err(Error::NoRanges));
    });
}

#[test]
fn redirects() {
    let server = Server::http(|r, out| {
        let to = match path(r) {
            "/a" => "/b",
            "/b" => "c?x=1",
            "/loop" => "loop",
            "/osm" => "https://tile.openstreetmap.org/1/1/1.png",
            "/bad" => "ftp://example.org/",
            _ => return send_file(r, out, b"here", "\"1\""),
        };
        write!(out, "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 4\r\n\r\ngone").map(|()| true)
    });
    let net = Net::new();
    with(&net, async |c| {
        assert_eq!(get(c, &Get::new(&server.url("/a"), Keep)).await.unwrap(), b"here");
        assert_eq!(net.connects.load(Relaxed), 1);
        assert_eq!(get(c, &Get::new(&server.url("/loop"), Keep)).await, Err(Error::TooManyRedirects));
        assert_eq!(get(c, &Get::new(&server.url("/bad"), Keep)).await, Err(Error::Address));
        // The rule holds after a detour too.
        assert_eq!(get(c, &Get::new(&server.url("/osm"), Keep)).await, Err(Error::Forbidden));
    });
    let paths: Vec<_> = server.requests().iter().take(3).map(|r| path(r).to_owned()).collect();
    assert_eq!(paths, ["/a", "/b", "/c?x=1"]);
}

#[test]
fn unencrypted_only_nearby() {
    let net = Net { at: "192.0.2.7".parse().unwrap(), ..Net::new() };
    with(&net, async |c| {
        for url in ["http://maps.example/", "http://8.8.8.8/"] {
            assert_eq!(get(c, &Get::new(url, Keep)).await, Err(Error::NotEncrypted));
        }
        assert_eq!(get(c, &Get::new("http://nowhere.invalid/", Keep)).await, Err(Error::Name));
        // No way to verify, no connection.
        assert_eq!(get(c, &Get::new("https://127.0.0.1:1/", Keep)).await, Err(Error::Tls));
        assert_eq!(get(c, &Get::new("http://127.0.0.1:1/", Keep)).await, Err(Error::Connect));
    });
    assert_eq!(net.connects.load(Relaxed), 1);
}

/// It must not look like a server that does not answer.
#[test]
fn too_little_memory_is_told_apart() {
    with(&Net { poor: true, ..Net::new() }, async |c| {
        let e = get(c, &Get::new("http://127.0.0.1:1/", Keep)).await;
        assert_eq!(e, Err(Error::Memory));
        assert!(Error::Memory.passes(), "it is worth another try");
    });
}

#[test]
fn silence() {
    let server = Server::http(|r, out| {
        match path(r) {
            "/head" => write!(out, "HTTP/1.1 200 OK\r\nContent-")?,
            "/slow" => {
                write!(out, "HTTP/1.1 200 OK\r\nContent-Length: 8\r\n\r\n")?;
                for b in b"steadily" {
                    out.write_all(&[*b])?;
                    out.flush()?;
                    std::thread::sleep(Duration::from_millis(150));
                }
            }
            _ => write!(out, "HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\nhello")?,
        }
        out.flush()?;
        std::thread::sleep(Duration::from_secs(3));
        Ok(false)
    });
    with(&Net::new(), async |c| {
        let short = embassy_time::Duration::from_millis(800);
        (c.limits.answer, c.limits.silence) = (short, short);
        let begin = Instant::now();
        assert_eq!(get(c, &Get::new(&server.url("/head"), Keep)).await, Err(Error::Timeout));
        assert_eq!(get(c, &Get::new(&server.url("/body"), Keep)).await, Err(Error::Timeout));
        assert!(begin.elapsed() < Duration::from_secs(4));
        // Twice as long as the limit in all, but never silent for so long.
        assert_eq!(get(c, &Get::new(&server.url("/slow"), Keep)).await.unwrap(), b"steadily");
    });
}

#[test]
fn a_connection_that_was_closed_while_idle() {
    let server = Server::http(|r, out| {
        send_file(r, out, b"hello", "\"1\"")?;
        // Says nothing about closing.
        Ok(false)
    });
    let net = Net::new();
    with(&net, async |c| {
        for _ in 0..3 {
            assert_eq!(get(c, &Get::new(&server.url("/"), Keep)).await.unwrap(), b"hello");
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    });
    assert_eq!(net.connects.load(Relaxed), 3);
}

#[test]
fn random_damage() {
    let good = b"HTTP/1.1 206 Partial\r\nETag: \"abc\"\r\nCache-Control: public, max-age=60\r\n\
        Content-Range: bytes 0-15/16\r\nTransfer-Encoding: chunked\r\n\r\n8\r\n01234567\r\n8\r\n89abcdef\r\n0\r\n\r\n";
    let count = std::sync::atomic::AtomicU32::new(1);
    let server = Server::http(move |_, out| {
        let mut n = count.fetch_add(1, Relaxed);
        let mut data = good.to_vec();
        for _ in 0..1 + n % 3 {
            n = n.wrapping_mul(2_654_435_761) ^ (n >> 15);
            let at = n as usize % data.len();
            data[at] = (n >> 11) as u8;
        }
        out.write_all(&data).map(|()| false)
    });
    with(&Net::new(), async |c| {
        c.limits.silence = embassy_time::Duration::from_millis(100);
        c.limits.answer = c.limits.silence;
        for _ in 0..1500 {
            // Any result will do, but it is never longer than what was asked for.
            if let Ok(all) = get(c, &Get::new(&server.url("/"), Keep).range(0, Some(16))).await {
                assert!(all.len() <= 16, "{}", all.len());
            }
        }
    });
}

#[test]
fn a_text_is_sent_once_and_every_answer_told() {
    use std::io::{Read, Write};
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let log = seen.clone();
    let server = Server::raw(move |mut s| {
        let (mut all, mut b) = (Vec::new(), [0; 100]);
        while !all.ends_with(b"fin") {
            match s.read(&mut b) {
                Ok(n) if n > 0 => all.extend(&b[..n]),
                _ => return,
            }
        }
        let text = String::from_utf8(all).unwrap();
        let answer: &[u8] = match text.split(' ').nth(1).unwrap() {
            "/no" => b"HTTP/1.1 404 No\r\nContent-Length: 4\r\n\r\ngone",
            "/away" => b"HTTP/1.1 307 There\r\nLocation: http://elsewhere.test/x\r\nContent-Length: 0\r\n\r\n",
            "/on" => b"HTTP/1.1 308 There\r\nLocation: /no\r\nContent-Length: 0\r\n\r\n",
            // Closed without a word: nobody knows whether it was taken.
            _ => b"",
        };
        log.lock().unwrap().push(text);
        _ = s.write_all(answer);
    });
    let net = Net::new();
    with(&net, async |c| {
        let mut buf = [0; 100];
        for path in ["/no", "/on"] {
            let url = server.url(path);
            let mut r = c.send(&Get::post(&url, "{\"a\":1} fin", Keep).stay()).await.unwrap();
            assert_eq!((r.answer.status, r.answer.leads_to()), (404, None));
            assert_eq!(r.read_all(&mut buf).await.unwrap(), b"gone");
        }
        let r = c.send(&Get::post(&server.url("/away"), "fin", Keep).stay()).await.unwrap();
        assert_eq!((r.answer.status, r.answer.leads_to()), (307, Some("http://elsewhere.test/x")));
        assert_eq!(c.send(&Get::post(&server.url("/shut"), "fin", Keep)).await.err(), Some(Error::Cut));
    });
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 5);
    assert!(seen[0].starts_with("POST /no HTTP/1.1\r\n") && seen[0].contains("\r\nContent-Length: 11\r\n"));
    assert!(seen[0].contains("\r\nContent-Type: application/json\r\n") && seen[0].ends_with("\r\n\r\n{\"a\":1} fin"));
    assert!(net.asked.lock().unwrap().is_empty(), "the other server was not even looked up");
}
