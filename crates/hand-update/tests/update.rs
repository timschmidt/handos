//! Updates into a simulated flash: whole, damaged, cut off at every
//! operation, and out of order.

use embassy_futures::block_on;
use embedded_storage_async::nor_flash::{ErrorType, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash};
use hand_testkit::adversarial::{config, damaged};
use hand_update::{
    Error, HEADER_LEN, Header, Installer, Kind, Part, PublicKey, SECTOR, SIGNED_LEN, Secret, Slot, Verified,
};
use proptest::prelude::*;
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

const BOARD: u32 = 7;
const SLOT_LEN: u32 = 8 * SECTOR as u32;
/// The running firmware, then the slot to write, then somebody else's data.
const RUNNING: Slot = Slot { start: SECTOR as u32, len: SLOT_LEN };
const TARGET: Slot = Slot { start: SECTOR as u32 + SLOT_LEN, len: SLOT_LEN };
const CAPACITY: usize = SECTOR + 2 * SLOT_LEN as usize + SECTOR;

#[derive(Debug)]
struct Cut;
impl NorFlashError for Cut {
    fn kind(&self) -> NorFlashErrorKind {
        NorFlashErrorKind::Other
    }
}

/// NOR flash: erasing sets bits, programming only clears them.
struct Sim {
    data: Vec<u8>,
    /// Changes until the power fails; that change happens half way.
    left: Option<usize>,
    changes: usize,
    /// A cell that keeps its bits.
    stuck: Option<usize>,
}

impl Sim {
    fn new() -> Sim {
        let data = (0..CAPACITY).map(|i| ((i * 31) >> 3) as u8).collect();
        Sim { data, left: None, changes: 0, stuck: None }
    }
    /// How many of `n` bytes the next change reaches.
    fn step(&mut self, n: usize) -> (usize, Result<(), Cut>) {
        self.changes += 1;
        match &mut self.left {
            None => (n, Ok(())),
            Some(0) => (0, Err(Cut)),
            Some(1) => {
                self.left = Some(0);
                (n / 2 + 3, Err(Cut))
            }
            Some(k) => {
                *k -= 1;
                (n, Ok(()))
            }
        }
    }
}

impl ErrorType for Sim {
    type Error = Cut;
}
impl ReadNorFlash for Sim {
    const READ_SIZE: usize = 4;
    async fn read(&mut self, at: u32, b: &mut [u8]) -> Result<(), Cut> {
        assert!(at.is_multiple_of(4) && b.len().is_multiple_of(4));
        b.copy_from_slice(&self.data[at as usize..at as usize + b.len()]);
        if self.left == Some(0) { Err(Cut) } else { Ok(()) }
    }
    fn capacity(&self) -> usize {
        CAPACITY
    }
}
impl NorFlash for Sim {
    // As with the chip's flash encryption on.
    const WRITE_SIZE: usize = 32;
    const ERASE_SIZE: usize = 4096;
    async fn erase(&mut self, from: u32, to: u32) -> Result<(), Cut> {
        assert!(from.is_multiple_of(4096) && to.is_multiple_of(4096) && from < to);
        let (n, r) = self.step((to - from) as usize);
        self.data[from as usize..from as usize + n].fill(0xFF);
        r
    }
    async fn write(&mut self, at: u32, b: &[u8]) -> Result<(), Cut> {
        assert!(at.is_multiple_of(32) && b.len().is_multiple_of(32));
        let (n, r) = self.step(b.len());
        for (i, &v) in b[..n].iter().enumerate() {
            let cell = at as usize + i;
            if self.stuck != Some(cell) {
                self.data[cell] &= v;
            }
        }
        r
    }
}

static KEY: LazyLock<Secret> = LazyLock::new(|| Secret::from_seed(&[42; Secret::SEED]));
static OTHER: LazyLock<Secret> = LazyLock::new(|| Secret::from_seed(&[1; Secret::SEED]));

fn trusted() -> [PublicKey; 2] {
    [OTHER.public(), KEY.public()]
}

fn open(file: &[u8]) -> Result<Header, Error> {
    Header::open(file, &trusted(), BOARD)
}

fn image(len: usize) -> Vec<u8> {
    (0..len).map(|i| ((i * i) >> 5) as u8 ^ 0xE9).collect()
}

fn header(image: &[u8]) -> Header {
    Header::new(BOARD, 12, "0.2.0", image.len() as u32, Sha256::digest(image).into()).unwrap()
}

fn run(flash: &mut Sim, h: Header, image: &[u8], piece: usize) -> Result<Verified, Error> {
    block_on(async {
        let mut buf = [0; SECTOR];
        let mut i = Installer::new(flash, h, TARGET, &mut buf)?;
        for (k, c) in image.chunks(piece).enumerate() {
            i.write(flash, (k * piece) as u32, c).await?;
        }
        loop {
            if let Some(v) = i.verify(flash).await? {
                assert_eq!(i.permille(), 1000);
                return Ok(v);
            }
        }
    })
}

fn in_target(flash: &Sim, image: &[u8]) -> bool {
    flash.data[TARGET.start as usize..][..image.len()] == *image
}

fn outside_untouched(flash: &Sim) {
    let new = Sim::new();
    let (a, b) = (TARGET.start as usize, (TARGET.start + TARGET.len) as usize);
    assert!(flash.data[..a] == new.data[..a] && flash.data[b..] == new.data[b..]);
}

#[test]
fn installs_in_pieces_of_any_size() {
    for len in [64, 100, SECTOR - 1, SECTOR, SECTOR + 1, SLOT_LEN as usize] {
        let img = image(len);
        for piece in [33, 1000, SECTOR, 3 * SECTOR + 5] {
            let mut flash = Sim::new();
            let v = run(&mut flash, header(&img), &img, piece).unwrap();
            assert_eq!((v.slot(), v.header().version()), (TARGET, "0.2.0"));
            assert!(in_target(&flash, &img));
            outside_untouched(&flash);
        }
    }
}

#[test]
fn a_power_cut_at_every_change_leaves_the_running_firmware() {
    let img = image(3 * SECTOR + 77);
    let mut whole = Sim::new();
    run(&mut whole, header(&img), &img, 500).unwrap();
    // Four sectors, and the first bytes last.
    assert_eq!(whole.changes, 9);
    for cut in 1..=whole.changes {
        let mut flash = Sim::new();
        flash.left = Some(cut);
        assert_eq!(run(&mut flash, header(&img), &img, 500), Err(Error::Flash), "cut {cut}");
        outside_untouched(&flash);
        // After the restart the same update goes through.
        flash.left = None;
        run(&mut flash, header(&img), &img, 500).unwrap();
        assert!(in_target(&flash, &img));
        outside_untouched(&flash);
    }
}

#[test]
fn bad_flash_and_bad_images_are_never_verified() {
    let img = image(2 * SECTOR + 9);
    for at in [0, SECTOR, 2 * SECTOR + 8] {
        // A cell that does not take its value.
        let mut flash = Sim::new();
        flash.stuck = Some(TARGET.start as usize + at);
        assert_eq!(run(&mut flash, header(&img), &img, 700), Err(Error::Verify), "cell {at}");
        // A byte changed on the way.
        let mut bad = img.clone();
        bad[at] ^= 1;
        assert_eq!(run(&mut Sim::new(), header(&img), &bad, 700), Err(Error::Hash), "byte {at}");
    }
}

#[test]
fn order_repeats_and_misuse() {
    let img = image(SECTOR + 500);
    let mut f = Sim::new();
    let mut buf = [0; SECTOR];
    block_on(async {
        let mut i = Installer::new(&f, header(&img), TARGET, &mut buf).unwrap();
        assert_eq!(i.verify(&mut f).await, Err(Error::State));
        i.write(&mut f, 0, &img[..4000]).await.unwrap();
        assert_eq!(i.write(&mut f, 4001, &img[4001..4100]).await, Err(Error::Order), "a gap");
        assert_eq!(i.write(&mut f, u32::MAX, &[0; 9]).await, Err(Error::Order));
        // Repeated whole, and repeated with something new behind it.
        i.write(&mut f, 0, &img[..4000]).await.unwrap();
        i.write(&mut f, 3000, &img[3000..4200]).await.unwrap();
        assert_eq!(i.received(), 4200);
        assert_eq!(i.write(&mut f, 4200, &vec![0; img.len()]).await, Err(Error::Order), "too long");
        i.write(&mut f, 4200, &img[4200..]).await.unwrap();
        assert_eq!(i.verify(&mut f).await, Ok(None));
        assert!(i.verify(&mut f).await.unwrap().is_some());
        assert_eq!(i.verify(&mut f).await, Err(Error::State));
    });
    let setup = |slot, len| Installer::new(&f, header(&img), slot, &mut vec![0; len]).err();
    assert_eq!(setup(TARGET, SECTOR - 1), Some(Error::Setup));
    assert_eq!(setup(Slot { start: 100, ..TARGET }, SECTOR), Some(Error::Setup));
    assert_eq!(setup(Slot { start: u32::MAX - 4095, ..TARGET }, SECTOR), Some(Error::Setup));
    assert_eq!(setup(Slot { len: CAPACITY as u32, ..TARGET }, SECTOR), Some(Error::Setup));
    assert_eq!(setup(Slot { len: SECTOR as u32, ..TARGET }, SECTOR), Some(Error::Size));
    assert_eq!(setup(RUNNING, SECTOR), None, "which slot runs is the caller's to know");
}

#[test]
fn only_signed_headers_for_this_board_open() {
    let h = header(&image(5000));
    let good = KEY.seal(&h.to_signed_bytes());
    let opened = open(&good).unwrap();
    assert_eq!((opened.to_signed_bytes(), opened.is_signed(), h.is_signed()), (h.to_signed_bytes(), true, false));
    assert_eq!(Header::open(&good, &trusted()[..1], BOARD), Err(Error::Signature));
    assert_eq!(Header::open(&good, &[], BOARD), Err(Error::Signature));
    assert_eq!(Header::open(&good, &trusted(), BOARD + 1), Err(Error::Board));
    for n in [0, 3, 4, SIGNED_LEN, SIGNED_LEN + 64, HEADER_LEN - 1] {
        assert_eq!(open(&good[..n]), Err(Error::Short));
    }
    damaged(&good[..400], |at, b| assert!(open(&[b, &good[400..]].concat()).is_err(), "byte {at}"));
    // Every single bit counts: all of the header and of the first signature, and
    // one in each byte of the second.
    for at in 0..HEADER_LEN {
        for bit in if at < 300 { 0..8 } else { at % 8..at % 8 + 1 } {
            let mut b = good;
            b[at] ^= 1 << bit;
            assert!(open(&b).is_err(), "bit {bit} of byte {at}");
        }
    }
    // Signed, but not sound.
    let change = |at: usize, v: u8| {
        let mut b = h.to_signed_bytes();
        b[at] = v;
        open(&KEY.seal(&b))
    };
    assert_eq!(change(16, 0xFF), Err(Error::Format), "version is not text");
    assert_eq!(change(40, b'x'), Err(Error::Format), "text behind the end");
    assert_eq!(change(170, 1), Err(Error::Format), "reserved bytes");
    assert_eq!(change(76, 1), Err(Error::Format), "reserved bytes of a part");
    assert_eq!(change(64, 3), Err(Error::Format), "a part of an unknown kind");
    assert_eq!(change(8, 1), Err(Error::Format), "a length that is not the sum");
    let empty = Header::new(BOARD, 1, "", 0, [0; 32]).unwrap();
    assert_eq!(open(&KEY.seal(&empty.to_signed_bytes())), Err(Error::Size));
    assert!(Header::new(BOARD, 1, &"v".repeat(49), 1, [0; 32]).is_none());
}

/// Two parts: only in one order, and each kind once.
#[test]
fn signed_headers_with_parts_in_disorder() {
    let part = |interface| Some(Part { len: 100, interface, sha256: [9; 32] });
    let h = Header::of(BOARD, 1, "", part(3 << 16), part(3 << 16 | 5)).unwrap();
    let good = h.to_signed_bytes();
    let open = |b: [u8; SIGNED_LEN]| open(&KEY.seal(&b));
    let opened = open(good).unwrap();
    assert_eq!((opened.start(Kind::Firmware), opened.start(Kind::Rune), opened.image_len), (0, 100, 200));
    assert_eq!(opened.to_signed_bytes(), good);
    let entries = |a: &[u8], b: &[u8]| {
        let mut all = good;
        all[64..112].copy_from_slice(a);
        all[112..160].copy_from_slice(b);
        open(all)
    };
    let (f, r) = (&good[64..112], &good[112..160]);
    assert_eq!(entries(f, r), Ok(opened));
    for (a, b) in [(r, f), (f, f), (r, r), (&[0; 48], r), (&[0; 48], &[0; 48])] {
        assert_eq!(entries(a, b), Err(Error::Format));
    }
    assert_eq!(Header::of(BOARD, 1, "", None, None), None);
    let huge = Some(Part { len: u32::MAX - 50, interface: 0, sha256: [0; 32] });
    assert_eq!(Header::of(BOARD, 1, "", huge, part(0)), None);
    let apart = Header::of(BOARD, 1, "", part(3 << 16), part(4 << 16)).unwrap();
    assert_eq!(open(apart.to_signed_bytes()), Err(Error::Interface));
}

/// One good signature is none, whichever it is, and two by different owners are
/// none either.
#[test]
fn both_signatures_are_needed() {
    let (h, other) = (header(&image(500)).to_signed_bytes(), header(&image(501)).to_signed_bytes());
    let good = KEY.seal(&h);
    assert!(open(&good).is_ok());
    let second = SIGNED_LEN + 64;
    let mixed = |ed: &[u8], slh: &[u8]| [&h[..], &ed[SIGNED_LEN..second], &slh[second..]].concat();
    assert!(open(&mixed(&good, &good)).is_ok());
    for stranger in [OTHER.seal(&h), KEY.seal(&other), [0; HEADER_LEN]] {
        assert_eq!(open(&mixed(&good, &stranger)), Err(Error::Signature));
        assert_eq!(open(&mixed(&stranger, &good)), Err(Error::Signature));
    }
    // Two halves of two trusted keys are no trusted key.
    let [a, b] = trusted();
    let halves = [[&a[..32], &b[32..]].concat(), [&b[..32], &a[32..]].concat()];
    let halves = halves.map(|k| PublicKey::try_from(k).unwrap());
    assert_eq!(Header::open(&good, &halves, BOARD), Err(Error::Signature));
}

/// A release that is signed with the old key brings a firmware that knows both.
/// The next one is signed with the new key.
#[test]
fn a_key_is_replaced() {
    let [new, old] = trusted();
    let (first, next) =
        (KEY.seal(&header(&[1; 64]).to_signed_bytes()), OTHER.seal(&header(&[2; 64]).to_signed_bytes()));
    let opens = |file: &[u8], keys: &[PublicKey]| Header::open(file, keys, BOARD).is_ok();
    assert!(opens(&first, &[old]) && !opens(&next, &[old]));
    assert!(opens(&first, &[old, new]) && opens(&next, &[old, new]));
    assert!(!opens(&first, &[new]) && opens(&next, &[new]));
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

/// A header laid out by a Python script with `struct` and signed twice by OpenSSL
/// 3.5, with the key of test 1 in RFC 8032, 7.1, and that of test 1 for key
/// generation with SLH-DSA-SHA2-128s in NIST's ACVP. Of the second signature
/// only the hash is here, over the whole start of the file.
#[test]
fn openssl_signs_the_same() {
    const SEED: &str = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60\
        1010a04fbdbbe331ef54e52b4e58bcb00a7334ac5998af386cd155d989d6246c50db57e8f03f02b7c670e4611f07c8cf";
    const PUBLIC: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a\
        50db57e8f03f02b7c670e4611f07c8cf3c91e93cd3e8586312337465d64b2056";
    const START: &str = "\
        4855503354445031401f000029000000302e342e3120c3a90000000000000000000000000000000000000000000000000000\
        000000000000000000000000000001000000881300000100030000000000b0abe1fc3221488396cb845b73dad2a083892383\
        7dfd67247b06e596fff3f2c302000000b80b00000000030000000000bdeffa6f143e78454ac8606903c4a51fc5af144de4a0\
        ed1348710b9818132bb100000000000000000000000000000000000000000000000000000000000000000000000000000000\
        0000000000000000a82ba1bdc9fe67c39f2b079835ac217d43e9f3e86a1ecb7a6d0492e141da960d4593fd8a4084b09a1f4c\
        87d31519b5d619411c89bb1a7960a30f1d456a3dbf0e";
    const WHOLE: &str = "d3b2ca8b9b9645fb47989ddc7b9ee759660eecc2184f52d74efda2111ca549ee";
    let key = Secret::from_seed(&unhex(SEED).try_into().unwrap());
    assert_eq!(key.public()[..], unhex(PUBLIC));

    let part = |step: usize, len: usize, interface| {
        let data: Vec<u8> = (0..len).map(|i| (i * step) as u8).collect();
        Some(Part { len: len as u32, interface, sha256: Sha256::digest(data).into() })
    };
    let firmware = part(7, 5000, 0x3_0001);
    let h = Header::of(hand_update::BOARD_T_DECK_PRO, 41, "0.4.1 é", firmware, part(13, 3000, 0x3_0000)).unwrap();
    let file = key.seal(&h.to_signed_bytes());
    assert_eq!(file[..SIGNED_LEN + 64], unhex(START));
    assert_eq!(Sha256::digest(file)[..], unhex(WHOLE));
    assert!(Header::open(&file, &[key.public()], hand_update::BOARD_T_DECK_PRO).is_ok());
}

/// Three of NIST's own tests for SLH-DSA-SHA2-128s (usnistgov/ACVP-Server, FIPS
/// 205, external and pure): signing without random numbers, 160, and checking,
/// 258 and 266. The crate's own tests with them are not in what it publishes.
#[test]
fn slh_dsa_as_nist_has_it() {
    use slh_dsa::{Sha2_128s, Signature, SigningKey, VerifyingKey};
    let mut rest = &include_bytes!("data/acvp-slh-dsa.bin")[..];
    let mut next = || {
        let (len, more) = rest.split_first_chunk().unwrap();
        let (field, more) = more.split_at(u32::from_le_bytes(*len) as usize);
        rest = more;
        field
    };
    for (id, good) in [(160, true), (258, true), (266, false)] {
        let [secret, public, context, message, signature] = std::array::from_fn(|_| next());
        let signature = Signature::<Sha2_128s>::try_from(signature).unwrap();
        let public = VerifyingKey::<Sha2_128s>::try_from(public).unwrap();
        assert_eq!(public.try_verify_with_context(message, context, &signature).is_ok(), good, "{id}");
        if id == 160 {
            let secret = SigningKey::<Sha2_128s>::try_from(secret).unwrap();
            assert!(secret.try_sign_with_context(message, context, None).unwrap() == signature);
        }
    }
    assert!(rest.is_empty());
}

/// With an Ed25519 key of small order, one signature would fit every message. The
/// strict check knows them, so the other signature is not even looked at.
#[test]
fn a_worthless_key_opens_nothing() {
    let mut worthless = KEY.public();
    worthless[..32].fill(0);
    worthless[0] = 1;
    // R is the neutral element and S is zero: S·B = R + k·A holds for any k.
    let mut file = KEY.seal(&header(&image(500)).to_signed_bytes());
    file[SIGNED_LEN..SIGNED_LEN + 64].fill(0);
    file[SIGNED_LEN] = 1;
    assert_eq!(Header::open(&file, &[worthless], BOARD), Err(Error::Signature));
}

proptest! {
    #![proptest_config(config("update", 256))]

    /// Any pieces in any order: verified only if the whole image is there.
    #[test]
    fn pieces_in_any_order(cuts in prop::collection::vec((0u32..9000, 0usize..5000), 0..40)) {
        let img = image(2 * SECTOR + 100);
        let mut f = Sim::new();
        let mut buf = [0; SECTOR];
        block_on(async {
            let mut i = Installer::new(&f, header(&img), TARGET, &mut buf).unwrap();
            for (at, n) in cuts {
                let from = (at as usize).min(img.len());
                let _ = i.write(&mut f, at, &img[from..(from + n).min(img.len())]).await;
            }
            let all = i.received() as usize == img.len();
            let mut done = false;
            while let Ok(v) = i.verify(&mut f).await {
                done |= v.is_some();
            }
            assert_eq!(done, all);
            assert!(!done || in_target(&f, &img));
        });
        outside_untouched(&f);
    }
}
