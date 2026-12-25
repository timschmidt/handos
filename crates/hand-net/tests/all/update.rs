use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use ed25519_dalek::{Signer, SigningKey};
use hand_net::Error;
use hand_net::http::{Buffers, Client};
use hand_net::update::{load, look};
use hand_update::{BOARD_T_DECK_PRO, HEADER_LEN, Header, Installer, SECTOR, Slot};
use sha2::{Digest, Sha256};

use crate::flash::Flash;
use crate::net::{Net, Server, header, run, send_file};

const SLOT: Slot = Slot { start: 8192, len: 65_536 };

fn key() -> SigningKey {
    SigningKey::from_bytes(&[7; 32])
}

fn image() -> Vec<u8> {
    (0..50_001u32).map(|i| ((i * i) >> 7) as u8).collect()
}

fn signed(board: u32, build: u32, image: &[u8]) -> Vec<u8> {
    let h = Header::new(board, build, "1.2", image.len() as u32, Sha256::digest(image).into()).unwrap();
    let mut file = h.to_signed_bytes().to_vec();
    file.extend(key().sign(&file).to_bytes());
    assert_eq!(file.len(), HEADER_LEN);
    file.extend_from_slice(image);
    file
}

fn with<R>(f: impl AsyncFnOnce(&mut Client<'_, Net, Net>) -> R) -> R {
    let net = Net::new();
    let mut buffers = Box::new(Buffers::new());
    run(f(&mut Client::plain(&net, &net, &mut buffers)))
}

#[test]
fn in_one_go_and_with_breaks() {
    let file = signed(BOARD_T_DECK_PRO, 12, &image());
    let count = Arc::new(AtomicUsize::new(0));
    let n = count.clone();
    let server = Server::http(move |r, out| {
        // Every second download breaks after a while.
        if header(r, "Range").as_deref() != Some("bytes=0-255") && n.fetch_add(1, Relaxed).is_multiple_of(2) {
            let mut all = Vec::new();
            send_file(r, &mut all, &file, "\"v12\"")?;
            all.truncate(9_000);
            out.write_all(&all)?;
            return Ok(false);
        }
        send_file(r, out, &file, "\"v12\"")
    });
    with(async |c| {
        let url = server.url("/handos.hup");
        let offer = look(c, &url, &[[1; 32], key().verifying_key().to_bytes()]).await.unwrap();
        assert!(offer.is_newer(11) && !offer.is_newer(12) && offer.header.version() == "1.2");
        let mut flash = Flash::new(128 * 1024);
        let mut buf = [0; SECTOR];
        let mut installer = Installer::new(&flash, offer.header, SLOT, &mut buf).unwrap();
        let (mut last, mut breaks) = (0, 0);
        let mut progress = |p| {
            assert!(p >= last);
            last = p;
        };
        let done = loop {
            match load(c, &url, &offer, &mut installer, &mut flash, &mut progress).await {
                Ok(done) => break done,
                Err(e) => {
                    assert!(e.passes(), "{e:?}");
                    breaks += 1;
                }
            }
        };
        assert_eq!((done.slot(), breaks, last), (SLOT, 1, 1000));
        assert!(flash.0[8192..][..50_001] == image());
    });
}

#[test]
fn nothing_but_a_good_file() {
    let image = image();
    let good = signed(BOARD_T_DECK_PRO, 12, &image);
    let mut damaged = good.clone();
    damaged[30_000] ^= 1;
    let mut forged = good.clone();
    forged[12] ^= 1;
    let files = [
        ("/good", good.clone()),
        ("/damaged", damaged),
        ("/forged", forged),
        ("/other", signed(77, 12, &image)),
        ("/short", good[..40_000].to_vec()),
        ("/tiny", good[..100].to_vec()),
        ("/page", b"<html>".repeat(100)),
    ];
    let new = signed(BOARD_T_DECK_PRO, 13, &image);
    let server = Server::http(move |r, out| {
        let path = crate::net::path(r);
        if path == "/new" {
            // Replaced between the look and the download.
            let first = header(r, "Range").as_deref() == Some("bytes=0-255");
            return if first { send_file(r, out, &good, "\"a\"") } else { send_file(r, out, &new, "\"b\"") };
        }
        let file = files.iter().find(|f| f.0 == path).unwrap();
        send_file(r, out, &file.1, "\"1\"")
    });
    let keys = [key().verifying_key().to_bytes()];
    with(async |c| {
        use hand_update::Error as E;
        for (path, e) in [
            ("/forged", Error::Update(E::Signature)),
            ("/other", Error::Update(E::Board)),
            ("/tiny", Error::Update(E::Short)),
            ("/page", Error::Update(E::Format)),
            ("/short", Error::Damaged),
        ] {
            assert_eq!(look(c, &server.url(path), &keys).await.unwrap_err(), e, "{path}");
        }
        assert_eq!(look(c, &server.url("/good"), &[[9; 32]]).await.unwrap_err(), Error::Update(E::Signature));
        for (path, e) in [("/damaged", Error::Update(E::Hash)), ("/new", Error::Changed)] {
            let offer = look(c, &server.url(path), &keys).await.unwrap();
            let mut flash = Flash::new(128 * 1024);
            let mut buf = [0; SECTOR];
            let mut installer = Installer::new(&flash, offer.header, SLOT, &mut buf).unwrap();
            let got = load(c, &server.url(path), &offer, &mut installer, &mut flash, |_| {}).await;
            assert_eq!(got.unwrap_err(), e, "{path}");
        }
    });
}
