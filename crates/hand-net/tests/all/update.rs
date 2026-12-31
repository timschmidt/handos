use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, LazyLock};

use hand_net::Error;
use hand_net::http::{Buffers, Client};
use hand_net::update::{Offer, load, look};
use hand_testkit::updates::Maker;
use hand_update::{
    Ask, BOARD_T_DECK_PRO, Device, Error as E, HEADER_LEN, Header, Installer, KEY_LEN, Kind, Layout, Part, PublicKey,
    ROOM, SECTOR, Slot, Stamp,
};
use sha2::{Digest, Sha256};

use crate::flash::Flash;
use crate::net::{Net, Server, header, run, send_file};

const S: u32 = SECTOR as u32;
const SLOT: Slot = Slot { start: 32 * S, len: 16 * S };
const LAYOUT: Layout =
    Layout { otadata: S, slots: [Slot { start: 8 * S, len: 16 * S }, SLOT], rune: Slot { start: 56 * S, len: 18 * S } };

/// The device, which runs build 12 from the first slot.
fn device(keys: &[PublicKey]) -> Device<'_> {
    Device { board: BOARD_T_DECK_PRO, keys, stamp: Stamp { build: 12, interface: 0 }, running: 0, layout: LAYOUT }
}

fn flash() -> Flash {
    Flash::new(80 * SECTOR)
}

static KEY: LazyLock<Maker> = LazyLock::new(|| Maker::new(7));

/// What the first request asks for.
fn head_range() -> String {
    format!("bytes=0-{}", HEADER_LEN - 1)
}

fn image() -> Vec<u8> {
    (0..50_001u32).map(|i| ((i * i) >> 7) as u8).collect()
}

fn seal(h: Header, parts: &[&[u8]]) -> Vec<u8> {
    let mut file = KEY.seal(&h).to_vec();
    parts.iter().for_each(|p| file.extend_from_slice(p));
    file
}

fn signed(board: u32, build: u32, image: &[u8]) -> Vec<u8> {
    let h = Header::new(board, build, "1.2", image.len() as u32, Sha256::digest(image).into()).unwrap();
    seal(h, &[image])
}

fn with<R>(f: impl AsyncFnOnce(&mut Client<'_, Net, Net>) -> R) -> R {
    let net = Net::new();
    let mut buffers = Box::new(Buffers::new());
    run(f(&mut Client::plain(&net, &net, &mut buffers)))
}

#[test]
fn in_one_go_and_with_breaks() {
    let file = signed(BOARD_T_DECK_PRO, 13, &image());
    let count = Arc::new(AtomicUsize::new(0));
    let n = count.clone();
    let server = Server::http(move |r, out| {
        // Every second download breaks after a while.
        if header(r, "Range").as_deref() != Some(head_range().as_str()) && n.fetch_add(1, Relaxed).is_multiple_of(2) {
            let mut all = Vec::new();
            send_file(r, &mut all, &file, "\"v13\"")?;
            all.truncate(9_000);
            out.write_all(&all)?;
            return Ok(false);
        }
        send_file(r, out, &file, "\"v13\"")
    });
    with(async |c| {
        let url = server.url("/handos.hup");
        let keys = [[1; KEY_LEN], KEY.public];
        let (device, mut flash, mut buf) = (device(&keys), flash(), [0; SECTOR]);
        let offer = look(c, &url, &device, &mut [0; ROOM]).await.unwrap();
        assert_eq!((offer.header().build, offer.header().version()), (13, "1.2"));
        let plan = offer.plan(&device, &mut flash, Ask::Newer, &mut [0; ROOM]).await.unwrap();
        let mut installer = device.installer(&mut flash, &plan, &mut buf).await.unwrap();
        let (mut last, mut breaks) = (0, 0);
        let mut progress = |p| {
            assert!(p >= last);
            last = p;
        };
        let done = loop {
            match load(c, &url, &offer, &plan, &mut installer, &mut flash, &mut progress).await {
                Ok(done) => break done,
                Err(e) => {
                    assert!(e.passes(), "{e:?}");
                    breaks += 1;
                }
            }
        };
        assert_eq!((done.slot(), breaks, last), (SLOT, 1, 1000));
        assert!(flash.0[SLOT.start as usize..][..50_001] == image());
    });
}

/// A server, or whoever sits in the way, offers an old file with a good
/// signature. Only what the owner agreed to brings it onto the device.
#[test]
fn never_back_without_the_owner() {
    let (old, same) = (signed(BOARD_T_DECK_PRO, 11, &image()), signed(BOARD_T_DECK_PRO, 12, &image()));
    let server = Server::http(move |r, out| {
        send_file(r, out, if crate::net::path(r) == "/old" { &old } else { &same }, "\"1\"")
    });
    let keys = [KEY.public];
    with(async |c| {
        let (device, mut flash) = (device(&keys), flash());
        let clean = flash.0.clone();
        let old = look(c, &server.url("/old"), &device, &mut [0; ROOM]).await.unwrap();
        let same = look(c, &server.url("/same"), &device, &mut [0; ROOM]).await.unwrap();
        let mut plan = async |o: &Offer, ask| o.plan(&device, &mut flash, ask, &mut [0; ROOM]).await;
        assert_eq!(plan(&old, Ask::Newer).await, Err(Error::Update(E::Older)));
        assert_eq!(plan(&same, Ask::Newer).await, Err(Error::Update(E::Nothing)));
        // The owner said yes to another one.
        assert_eq!(plan(&old, Ask::OwnerAgreed(10)).await, Err(Error::Update(E::Older)));
        let agreed = plan(&old, Ask::OwnerAgreed(11)).await.unwrap();

        // A yes to the one does not bring the other, also not with an
        // installer that was made past all rules.
        let mut buf = [0; SECTOR];
        let mut installer = Installer::new(&flash, *same.header(), SLOT, &mut buf).unwrap();
        let got = load(c, &server.url("/same"), &same, &agreed, &mut installer, &mut flash, |_| {}).await;
        assert_eq!(got.unwrap_err(), Error::Changed);
        let got = load(c, &server.url("/old"), &old, &agreed, &mut installer, &mut flash, |_| {}).await;
        assert_eq!(got.unwrap_err(), Error::Changed);
        assert!(flash.0 == clean, "nothing was written");

        let mut installer = device.installer(&mut flash, &agreed, &mut buf).await.unwrap();
        load(c, &server.url("/old"), &old, &agreed, &mut installer, &mut flash, |_| {}).await.unwrap();
    });
}

/// Of a file with two parts each is asked for alone.
#[test]
fn one_part_at_a_time() {
    const V: u32 = 3 << 16;
    let (image, rune) = (image(), b"HRim-and-more-of-it.".repeat(400));
    let part = |b: &[u8]| Some(Part { len: b.len() as u32, interface: V, sha256: Sha256::digest(b).into() });
    let h = Header::of(BOARD_T_DECK_PRO, 13, "1.3", part(&image), part(&rune)).unwrap();
    let file = seal(h, &[&image, &rune]);
    let (end, all) = (HEADER_LEN + image.len(), file.len());
    let server = Server::http(move |r, out| send_file(r, out, &file, "\"1\""));
    let keys = [KEY.public];
    with(async |c| {
        let (url, mut flash, mut buf) = (server.url("/"), flash(), [0; SECTOR]);
        let old = device(&keys);
        let mut head = [0; ROOM];
        let offer = look(c, &url, &old, &mut head).await.unwrap();
        let plan = offer.plan(&old, &mut flash, Ask::Newer, &mut [0; ROOM]).await.unwrap();
        assert!(plan.next() == Kind::Firmware && plan.rune_follows());
        let mut installer = old.installer(&mut flash, &plan, &mut buf).await.unwrap();
        load(c, &url, &offer, &plan, &mut installer, &mut flash, |_| {}).await.unwrap();

        // The new firmware runs. For it this is the build it has, and the
        // plan says what is still missing.
        let new = Device { stamp: Stamp { build: 13, interface: V }, ..old };
        let plan = offer.plan(&new, &mut flash, Ask::Newer, &mut [0; ROOM]).await.unwrap();
        assert_eq!(plan.next(), Kind::Rune);
        new.note(&mut flash, &plan, &head).await.unwrap();
        let mut installer = new.installer(&mut flash, &plan, &mut buf).await.unwrap();
        load(c, &url, &offer, &plan, &mut installer, &mut flash, |_| {}).await.unwrap();
        assert!(flash.0[LAYOUT.rune.start as usize..].starts_with(&rune));
    });
    let ranges: Vec<_> = server.requests().iter().map(|r| header(r, "Range").unwrap()).collect();
    assert_eq!(ranges, [head_range(), format!("bytes={HEADER_LEN}-{}", end - 1), format!("bytes={end}-{}", all - 1)]);
}

#[test]
fn nothing_but_a_good_file() {
    let image = image();
    let good = signed(BOARD_T_DECK_PRO, 13, &image);
    let mut damaged = good.clone();
    damaged[30_000] ^= 1;
    let mut forged = good.clone();
    forged[12] ^= 1;
    let files = [
        ("/good", good.clone()),
        ("/damaged", damaged),
        ("/forged", forged),
        ("/other", signed(77, 13, &image)),
        ("/short", good[..40_000].to_vec()),
        ("/tiny", good[..100].to_vec()),
        ("/page", b"<html>".repeat(100)),
    ];
    let new = signed(BOARD_T_DECK_PRO, 14, &image);
    let server = Server::http(move |r, out| {
        let path = crate::net::path(r);
        if path == "/new" {
            // Replaced between the look and the download.
            let first = header(r, "Range").as_deref() == Some(head_range().as_str());
            return if first { send_file(r, out, &good, "\"a\"") } else { send_file(r, out, &new, "\"b\"") };
        }
        let file = files.iter().find(|f| f.0 == path).unwrap();
        send_file(r, out, &file.1, "\"1\"")
    });
    let keys = [KEY.public];
    with(async |c| {
        let device = device(&keys);
        for (path, e) in [
            ("/forged", Error::Update(E::Signature)),
            ("/other", Error::Update(E::Board)),
            ("/tiny", Error::Update(E::Short)),
            ("/page", Error::Update(E::Format)),
            ("/short", Error::Damaged),
        ] {
            assert_eq!(look(c, &server.url(path), &device, &mut [0; ROOM]).await.unwrap_err(), e, "{path}");
        }
        let other = Device { keys: &[[9; KEY_LEN]], ..device };
        assert_eq!(
            look(c, &server.url("/good"), &other, &mut [0; ROOM]).await.unwrap_err(),
            Error::Update(E::Signature)
        );
        for (path, e) in [("/damaged", Error::Update(E::Hash)), ("/new", Error::Changed)] {
            let offer = look(c, &server.url(path), &device, &mut [0; ROOM]).await.unwrap();
            let (mut flash, mut buf) = (flash(), [0; SECTOR]);
            let plan = offer.plan(&device, &mut flash, Ask::Newer, &mut [0; ROOM]).await.unwrap();
            let mut installer = device.installer(&mut flash, &plan, &mut buf).await.unwrap();
            let got = load(c, &server.url(path), &offer, &plan, &mut installer, &mut flash, |_| {}).await;
            assert_eq!(got.unwrap_err(), e, "{path}");
        }
    });
}
