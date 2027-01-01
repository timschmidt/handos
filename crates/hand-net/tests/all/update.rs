use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use hand_net::Error;
use hand_net::http::{Buffers, Client};
use hand_net::update::{file_url, load, look};
use hand_testkit::updates::Maker;
use hand_update::{BOARD_T_DECK_PRO as BOARD, Error as E, KEY_LEN, NOTES_MAX, POSTER_MAX, Poster, PublicKey};

use crate::card::Sd;
use crate::net::{Net, Server, header, path, run, send_file};

static KEY: LazyLock<Maker> = LazyLock::new(|| Maker::new(7));
const NOTES: &str = "Maps load twice as fast.\nThe alarm rings again after a restart.";

/// What lies on the card in the end is for `hand-update` to judge. Here any
/// bytes do.
fn file() -> Vec<u8> {
    (0..150_001u32).map(|i| (i.wrapping_mul(i) >> 7) as u8).collect()
}

fn with<R>(f: impl AsyncFnOnce(&mut Client<'_, Net, Net>) -> R) -> R {
    let net = Net::new();
    let mut buffers = Box::new(Buffers::new());
    run(f(&mut Client::plain(&net, &net, &mut buffers)))
}

async fn see(c: &mut Client<'_, Net, Net>, url: &str, keys: &[PublicKey]) -> Result<(Poster, String), Error> {
    look(c, url, keys, BOARD, &mut [0; POSTER_MAX]).await.map(|(p, n)| (p, n.to_owned()))
}

/// The line breaks, the power goes, and the server is published anew
/// meanwhile, which gives the same file another mark.
#[test]
fn it_goes_on_after_every_break() {
    static TIMES: AtomicUsize = AtomicUsize::new(0);
    let server = Server::http(move |r, out| match path(r) {
        "/new/stable.hpo" => send_file(r, out, &KEY.poster(BOARD, 13, "1.3", &file(), NOTES), "\"1\""),
        "/new/handos-13.hup" => {
            let n = TIMES.fetch_add(1, Relaxed);
            let mut all = Vec::new();
            send_file(r, &mut all, &file(), &format!("\"{n}\""))?;
            all.truncate(if n < 3 { 50_000 } else { usize::MAX });
            out.write_all(&all)?;
            Ok(n >= 3)
        }
        p => panic!("{p}"),
    });
    with(async |c| {
        let url = server.url("/new/stable.hpo");
        // One of several keys is enough.
        let (p, notes) = see(c, &url, &[[1; KEY_LEN], KEY.public]).await.unwrap();
        assert_eq!((p.build, p.version(), p.file_len, notes.as_str()), (13, "1.3", 150_001, NOTES));
        assert!(file_url(&url, &p).unwrap().as_str().ends_with("/new/handos-13.hup"));
        let (mut card, mut buf, mut breaks) = (Sd::new(), [0; 4096], 0);
        while let Err(e) = load(c, &url, &p, &mut card, &mut buf, |_| {}).await {
            assert!(e.passes(), "{e:?}");
            breaks += 1;
            if breaks == 2 {
                card.power_cut();
            }
        }
        assert_eq!((breaks, card.finished), (3, Some(file())));
    });
    let ranges: Vec<_> = server.requests().iter().filter_map(|r| header(r, "Range")).collect();
    assert_eq!(ranges.len(), 3, "{ranges:?}");
    assert!(ranges.iter().all(|r| !r.starts_with("bytes=0-")), "{ranges:?}");
}

#[test]
fn nothing_but_what_was_announced() {
    let good = KEY.poster(BOARD, 13, "1.3", &file(), NOTES);
    let mut words = good.clone();
    *words.last_mut().unwrap() ^= 1;
    let mut later = good.clone();
    later[8] ^= 1;
    let pages = [
        ("/good", good.clone()),
        ("/words", words),
        ("/more", [&good[..], b"!"].concat()),
        ("/later", later),
        ("/other", KEY.poster(77, 13, "1.3", &file(), NOTES)),
        ("/stranger", Maker::new(8).poster(BOARD, 13, "1.3", &file(), NOTES)),
        ("/short", good[..good.len() - 1].to_vec()),
        ("/tiny", good[..100].to_vec()),
        ("/page", b"<html>".repeat(100)),
        ("/long", vec![b'x'; 1 << 20]),
        ("/handos-13.hup", {
            let mut f = file();
            f[90_000] ^= 1;
            f
        }),
    ];
    let server = Server::http(move |r, out| {
        let file = pages.iter().find(|f| f.0 == path(r)).unwrap();
        send_file(r, out, &file.1, "\"1\"")
    });
    with(async |c| {
        for (path, e) in [
            ("/words", Error::Update(E::Format)),
            ("/more", Error::Update(E::Format)),
            ("/later", Error::Update(E::Signature)),
            ("/other", Error::Update(E::Board)),
            ("/stranger", Error::Update(E::Signature)),
            ("/short", Error::Update(E::Format)),
            ("/tiny", Error::Update(E::Short)),
            ("/page", Error::Update(E::Format)),
            ("/long", Error::Answer),
        ] {
            assert_eq!(see(c, &server.url(path), &[KEY.public]).await.unwrap_err(), e, "{path}");
        }
        let url = server.url("/good");
        let (p, _) = see(c, &url, &[KEY.public]).await.unwrap();
        let mut card = Sd::new();
        // Right in length, and wrong in one bit.
        let got = load(c, &url, &p, &mut card, &mut [0; 4096], |_| {}).await;
        assert_eq!((got, card.finished, card.file.len()), (Err(Error::Damaged), None, 0));
        let mut card = Sd { free: 1 << 20, ..Sd::new() };
        let got = load(c, &url, &p, &mut card, &mut [0; 4096], |_| {}).await;
        assert!(matches!(got, Err(Error::Full(_))), "{got:?}");
    });
    assert!(Poster::of(BOARD, 1, "1", 1, [0; 32], &"x".repeat(NOTES_MAX + 1)).is_none());
}
