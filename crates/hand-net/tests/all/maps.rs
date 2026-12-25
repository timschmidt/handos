use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use hand_map::format::Header;
use hand_net::Error;
use hand_net::http::{Buffers, Client};
use hand_net::maps::{Region, download, list};
use sha2::{Digest, Sha256};

use crate::card::Sd;
use crate::net::{Net, Request, Server, header, path, run, send_file};

fn with<R>(f: impl AsyncFnOnce(&mut Client<'_, Net, Net>) -> R) -> R {
    let net = Net::new();
    let mut buffers = Box::new(Buffers::new());
    run(f(&mut Client::plain(&net, &net, &mut buffers)))
}

fn map() -> Vec<u8> {
    let mut f = Header::default().encode().unwrap().to_vec();
    f.extend((0..200_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8));
    f
}

fn region(file: &[u8]) -> Region {
    let sum: String = Sha256::digest(file).iter().map(|b| format!("{b:02x}")).collect();
    Region::parse(&format!("{} {sum} the ridge.hmap", file.len())).unwrap()
}

async fn load(c: &mut Client<'_, Net, Net>, s: &Server, r: &Region, card: &mut Sd) -> Result<(), Error> {
    let mut buf = [0; 4096];
    let mut last = None;
    let done = download(c, &s.url("/maps/"), r, card, &mut buf, |n| last = Some(n)).await;
    assert!(done.is_err() || last == Some(r.bytes));
    done
}

#[test]
fn lists() {
    let sum = "ab".repeat(32);
    let long = "x".repeat(2000);
    let text = format!("# maps\n10 {sum} a.hmap\r\n{long}\n5 - b.pmtiles\n\n7 bad c.hmap\n11 {sum} last.hmap");
    let server = Server::http(move |r, out| match path(r) {
        "/empty" => send_file(r, out, b"", "\"1\""),
        "/page" => send_file(r, out, b"<html>\n</html>", "\"1\""),
        _ => send_file(r, out, text.as_bytes(), "\"1\""),
    });
    with(async |c| {
        let mut names = Vec::new();
        let mut each = |r: Region| {
            names.push((r.name.as_str().to_owned(), r.bytes));
            true
        };
        list(c, &server.url("/"), &mut each).await.unwrap();
        list(c, &server.url("/empty"), &mut each).await.unwrap();
        assert_eq!(list(c, &server.url("/page"), &mut each).await, Err(Error::Answer));
        assert_eq!(names, [("a.hmap".into(), 10), ("b.pmtiles".into(), 5), ("last.hmap".into(), 11)]);
        let mut n = 0;
        list(c, &server.url("/"), |_| {
            n += 1;
            false
        })
        .await
        .unwrap();
        assert_eq!(n, 1);
        let osm = list(c, "https://tile.openstreetmap.org/", |_| true).await;
        assert_eq!(osm, Err(Error::Forbidden));
    });
}

#[test]
fn whole_and_after_breaks() {
    let file = map();
    let r = region(&file);
    let n = AtomicUsize::new(0);
    let all = file.clone();
    // Every answer breaks off, later each time.
    let server = Server::http(move |r: &Request, out: &mut dyn Write| {
        assert_eq!(path(r), "/maps/the%20ridge.hmap");
        let mut b = Vec::new();
        send_file(r, &mut b, &all, "\"v1\"")?;
        b.truncate(3_000 + n.fetch_add(1, Relaxed) * 9_000);
        out.write_all(&b).map(|()| false)
    });
    with(async |c| {
        let mut card = Sd::new();
        let mut breaks = 0;
        while let Err(e) = load(c, &server, &r, &mut card).await {
            assert_eq!(e, Error::Cut);
            breaks += 1;
            // The card is as it was after the last flush, in every case.
            card.power_cut();
            assert!(card.finished.is_none() && breaks < 20);
        }
        assert!(card.finished.as_ref() == Some(&file) && breaks > 3);
    });
    let asked = server.requests();
    assert_eq!(header(&asked[0], "Range"), None);
    assert!(asked[1..].iter().all(|r| header(r, "If-Range").unwrap() == "\"v1\""));
    let from: Vec<usize> = asked[1..]
        .iter()
        .map(|r| header(r, "Range").unwrap()["bytes=".len()..].trim_end_matches('-').parse().unwrap())
        .collect();
    assert!(from.is_sorted() && from[0] > 2000, "{from:?}");
}

#[test]
fn servers_that_change_their_mind() {
    let file = map();
    let r = region(&file);
    let half = |card: &mut Sd, tag: &'static str| {
        // A first try that breaks in the middle.
        let file = file.clone();
        let server = Server::http(move |r, out| {
            let mut b = Vec::new();
            send_file(r, &mut b, &file, tag)?;
            out.write_all(&b[..100_000]).map(|()| false)
        });
        with(async |c| assert_eq!(load(c, &server, &r, card).await, Err(Error::Cut)));
        assert!(card.file.len() > 90_000);
    };
    let good = file.clone();
    let mut other = file.clone();
    other[150_000] ^= 1;
    // No ranges at all: from the start.
    let server = Server::http(move |_, out| {
        write!(out, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", good.len())?;
        out.write_all(&good).map(|()| true)
    });
    let mut card = Sd::new();
    half(&mut card, "W/\"weak\"");
    with(async |c| load(c, &server, &r, &mut card).await).unwrap();
    assert!(card.finished.as_ref() == Some(&file));

    // Another file under this name: known by its mark, or in the end by the
    // checksum. Nothing of it stays.
    let server = Server::http(move |r, out| send_file(r, out, &other, "\"v2\""));
    for (tag, e) in [("\"v1\"", Error::Changed), ("\"v2\"", Error::Damaged)] {
        let mut card = Sd::new();
        half(&mut card, tag);
        assert_eq!(with(async |c| load(c, &server, &r, &mut card).await), Err(e));
        assert!(card.finished.is_none() && card.file.is_empty());
    }
    // A length that is not the list's shows before anything is written.
    let short = Server::http(|r, out| send_file(r, out, b"short", "\"1\""));
    let mut card = Sd::new();
    assert_eq!(with(async |c| load(c, &short, &r, &mut card).await), Err(Error::Changed));
    assert!(card.file.is_empty());
}

#[test]
fn a_full_or_broken_card() {
    let file = map();
    let r = region(&file);
    let all = file.clone();
    let server = Server::http(move |r, out| send_file(r, out, &all, "\"1\""));
    with(async |c| {
        let mut card = Sd { free: (4 << 20) + 100_000, ..Sd::new() };
        assert_eq!(load(c, &server, &r, &mut card).await, Err(Error::Full(file.len() as u64 - 100_000)));
        assert!(server.requests().is_empty(), "the space is asked first");

        // It fails at every place once; then the power is off for a moment.
        let mut n = 0;
        loop {
            let mut card = Sd { left: Some(n), ..Sd::new() };
            let first = load(c, &server, &r, &mut card).await;
            if first.is_ok() {
                break;
            }
            assert_eq!(first, Err(Error::Storage));
            card.power_cut();
            assert!(card.finished.is_none());
            load(c, &server, &r, &mut card).await.unwrap();
            assert!(card.finished.unwrap() == file);
            n += 1;
        }
        assert!(n > 50);
    });
    // The right bytes, but no map.
    let text = b"This is not a map.".repeat(30);
    let r = region(&text);
    let server = Server::http(move |r, out| send_file(r, out, &text, "\"1\""));
    assert_eq!(with(async |c| load(c, &server, &r, &mut Sd::new()).await), Err(Error::Unusable));
}
