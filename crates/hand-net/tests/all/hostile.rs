//! Servers that mean harm: whatever they send, every call ends, and nobody
//! gets more than was asked for.

use std::io::Write;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use hand_net::Error;
use hand_net::http::{Buffers, Client, Get, Limits};
use hand_net::maps::{Region, download, list};
use hand_net::tiles::Purpose::Keep;

use crate::card::Sd;
use crate::net::{Net, Request, Server, path, run};

const OK: &str = "HTTP/1.1 200 OK\r\n\r\n";
const PIECES: &str = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n";

fn with<R>(net: &Net, f: impl AsyncFnOnce(&mut Client<'_, Net, Net>) -> R) -> R {
    let mut buffers = Box::new(Buffers::new());
    let mut client = Client::plain(net, net, &mut buffers);
    // What does not end by itself fails, and does not hang. Far more than it
    // takes, as the PC may be busy.
    let limit = Duration::from_secs(60);
    run(async { tokio::time::timeout(limit, f(&mut client)).await.expect("it must end by itself") })
}

/// The usual limits with shorter times.
fn quick(l: &mut Limits) {
    let ms = embassy_time::Duration::from_millis;
    (l.answer, l.start, l.silence, l.whole) = (ms(1500), ms(2500), ms(1000), ms(1500));
}

/// Everything, or the error, and how much came before it.
async fn all(c: &mut Client<'_, Net, Net>, g: &Get<'_>) -> (usize, Result<(), Error>) {
    let mut reply = match c.get(g).await {
        Ok(r) => r,
        Err(e) => return (0, Err(e)),
    };
    let (mut n, mut b) = (0, [0; 700]);
    loop {
        match reply.read(&mut b).await {
            Ok(0) => return (n, Ok(())),
            Ok(more) => n += more,
            Err(e) => {
                // It stays at its end.
                assert_eq!(reply.read(&mut b).await, Ok(0));
                return (n, Err(e));
            }
        }
    }
}

/// `part` again and again until the other side has gone.
fn endless(out: &mut dyn Write, part: &str, pause: u64) -> std::io::Result<bool> {
    let many = if pause > 0 { part.to_owned() } else { part.repeat(1 + 4000 / part.len()) };
    loop {
        out.write_all(many.as_bytes())?;
        out.flush()?;
        std::thread::sleep(Duration::from_millis(pause));
    }
}

/// One letter now and then, so that it is never silent for long.
const DRIP: u64 = 100;

#[test]
fn a_list_without_an_end() {
    let server = Server::http(|r: &Request, out| {
        write!(out, "{OK}")?;
        match path(r) {
            "/line" => endless(out, "x", 0),
            "/drip" => endless(out, "x", DRIP),
            "/empty" => endless(out, "\n", DRIP),
            _ => endless(out, &format!("10 {} a.hmap\n", "ab".repeat(32)), 0),
        }
    });
    with(&Net::new(), async |c| {
        quick(&mut c.limits);
        let mut n = 0;
        let mut each = |_| {
            n += 1;
            true
        };
        assert_eq!(list(c, &server.url("/line"), &mut each).await, Err(Error::Answer));
        assert_eq!(list(c, &server.url("/drip"), &mut each).await, Err(Error::Timeout));
        assert_eq!(list(c, &server.url("/empty"), &mut each).await, Err(Error::Timeout));
        assert_eq!(list(c, &server.url("/maps"), &mut each).await, Err(Error::Answer));
        assert!((1..5000).contains(&n), "{n}");
    });
}

#[test]
fn heads_without_an_end() {
    let server = Server::http(|r: &Request, out| {
        let head = "HTTP/1.1 200 OK\r\n";
        match path(r) {
            "/many" => write!(out, "{head}{}\r\n", "a:\r\n".repeat(1000)).map(|()| false),
            "/fair" => write!(out, "{head}{}\r\n", "a:\r\n".repeat(100)).map(|()| false),
            "/drip" => {
                write!(out, "{head}")?;
                endless(out, "a:\r\n", DRIP)
            }
            "/wait" => endless(out, "HTTP/1.1 100 Go on\r\n\r\n", DRIP / 5),
            _ => {
                // Each answer alone is quick enough.
                std::thread::sleep(Duration::from_millis(800));
                write!(out, "HTTP/1.1 302 F\r\nLocation: {}x\r\nContent-Length: 0\r\n\r\n", path(r)).map(|()| true)
            }
        }
    });
    with(&Net::new(), async |c| {
        quick(&mut c.limits);
        assert_eq!(all(c, &Get::new(&server.url("/fair"), Keep)).await, (0, Ok(())));
        assert_eq!(all(c, &Get::new(&server.url("/many"), Keep)).await, (0, Err(Error::Answer)));
        assert_eq!(all(c, &Get::new(&server.url("/drip"), Keep)).await, (0, Err(Error::Timeout)));
        assert_eq!(all(c, &Get::new(&server.url("/wait"), Keep)).await, (0, Err(Error::Answer)));
        assert_eq!(all(c, &Get::new(&server.url("/on"), Keep)).await, (0, Err(Error::Timeout)));
    });
    // Three times 800 ms fit into the 2.5 seconds for the start, not five.
    assert!(server.requests().len() <= 4 + 4);
}

#[test]
fn contents_without_an_end() {
    let server = Server::http(|r: &Request, out| {
        let (head, part, pause) = match path(r) {
            "/rest" => (OK, "x", 0),
            "/pieces" => (PIECES, "1\r\nx\r\n", 0),
            "/drip" => (OK, "x", DRIP),
            "/drops" => (PIECES, "1\r\nx\r\n", DRIP),
            // Lines between the pieces that never end.
            "/returns" => (PIECES, "\r", 0),
            "/note" => (PIECES, "1;note", 0),
            // The headers after the last piece.
            _ => (PIECES, "0\r\n", 0),
        };
        write!(out, "{head}")?;
        endless(out, part, pause)
    });
    let net = Net::new();
    with(&net, async |c| {
        quick(&mut c.limits);
        let most = c.limits.bytes as usize;
        for path in ["/rest", "/pieces"] {
            // Pieces of one byte cost more than they bring.
            c.limits.whole = embassy_time::Duration::from_secs(8);
            let (n, e) = all(c, &Get::new(&server.url(path), Keep)).await;
            assert_eq!(e, Err(Error::Answer), "{path}");
            assert!(n <= most && n > most / 2, "{path} {n}");
        }
        assert_eq!(all(c, &Get::new(&server.url("/rest"), Keep).up_to(1000)).await.1, Err(Error::Answer));
        quick(&mut c.limits);
        for path in ["/drip", "/drops"] {
            let (n, e) = all(c, &Get::new(&server.url(path), Keep)).await;
            assert_eq!(e, Err(Error::Timeout), "{path}");
            assert!(n < 40, "{path} {n}");
        }
        for path in ["/returns", "/note", "/trailer"] {
            assert_eq!(all(c, &Get::new(&server.url(path), Keep)).await, (0, Err(Error::Answer)), "{path}");
        }
        // Also for whoever takes every answer.
        let mut b = vec![0; most + 1];
        let url = server.url("/rest");
        let mut r = c.send(&Get::new(&url, Keep)).await.unwrap();
        assert_eq!(r.read_all(&mut b).await, Err(Error::Answer));
    });
    // Nothing of such a connection is used again.
    assert_eq!(net.connects.load(Relaxed), 9);
}

#[test]
fn a_part_in_pieces_is_not_longer_than_the_part() {
    let server = Server::http(|r: &Request, out| {
        let body = match path(r) {
            "/one" => "8\r\n01234567\r\n0\r\n\r\n",
            "/next" => "4\r\n0123\r\n4\r\n4567\r\n0\r\n\r\n",
            "/less" => "3\r\n012\r\n0\r\n\r\n",
            _ => "1\r\n0\r\n3\r\n123\r\n0\r\n\r\n",
        };
        write!(out, "HTTP/1.1 206 P\r\nContent-Range: bytes 0-3/9\r\nTransfer-Encoding: chunked\r\n\r\n{body}")?;
        Ok(true)
    });
    with(&Net::new(), async |c| {
        for (most, len) in [(4, Some(4)), (4, Some(9)), (4, None)] {
            let mut get = async |path| all(c, &Get::new(&server.url(path), Keep).range(0, len)).await;
            assert_eq!(get("/good").await, (4, Ok(())));
            for bad in ["/one", "/next"] {
                let (n, e) = get(bad).await;
                assert!(n <= most && e == Err(Error::Answer), "{bad} {n} {e:?}");
            }
            assert_eq!(get("/less").await, (3, Err(Error::Cut)));
        }
    });
}

#[test]
fn a_download_that_never_comes_to_an_end() {
    let server = Server::http(|r: &Request, out| {
        let pause = if path(r).ends_with("slow.hmap") { DRIP } else { 0 };
        write!(out, "{OK}")?;
        endless(out, "x", pause)
    });
    let region = |name| Region::parse(&format!("50000 {} {name}.hmap", "ab".repeat(32))).unwrap();
    with(&Net::new(), async |c| {
        quick(&mut c.limits);
        let mut buf = [0; 4096];
        for (name, e) in [("slow", Error::Timeout), ("fast", Error::Damaged)] {
            let mut card = Sd::new();
            let got = download(c, &server.url("/"), &region(name), &mut card, &mut buf, |_| {}).await;
            assert!(card.finished.is_none() && card.file.len() <= 50_000);
            // Too many bytes, or the wrong ones: which shows first depends on
            // how they arrive.
            assert!(got == Err(e) || (name == "fast" && got == Err(Error::Answer)), "{name} {got:?}");
        }
    });
}
