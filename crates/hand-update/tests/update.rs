//! Updates into a simulated flash: whole, damaged, cut off at every
//! operation, and out of order.

use ed25519_dalek::{Signer, SigningKey};
use embassy_futures::block_on;
use embedded_storage_async::nor_flash::{ErrorType, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash};
use hand_testkit::adversarial::{config, damaged, prefixes};
use hand_update::{Error, HEADER_LEN, Header, Installer, SECTOR, SIGNED_LEN, Slot, Verified};
use proptest::prelude::*;
use sha2::{Digest, Sha256};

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

fn key() -> SigningKey {
    SigningKey::from_bytes(&[42; 32])
}

fn trusted() -> [[u8; 32]; 2] {
    [SigningKey::from_bytes(&[1; 32]).verifying_key().to_bytes(), key().verifying_key().to_bytes()]
}

fn seal(b: [u8; SIGNED_LEN], key: &SigningKey) -> Vec<u8> {
    let mut v = b.to_vec();
    v.extend(key.sign(&b).to_bytes());
    v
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
    for len in [1, 100, SECTOR - 1, SECTOR, SECTOR + 1, SLOT_LEN as usize] {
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
    assert_eq!(whole.changes, 8);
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
    let good = seal(h.to_signed_bytes(), &key());
    assert_eq!(good.len(), HEADER_LEN);
    assert_eq!(Header::open(&good, &trusted(), BOARD), Ok(h));
    assert_eq!(Header::open(&good, &trusted()[..1], BOARD), Err(Error::Signature));
    assert_eq!(Header::open(&good, &[], BOARD), Err(Error::Signature));
    assert_eq!(Header::open(&good, &trusted(), BOARD + 1), Err(Error::Board));
    prefixes(&good, |p| assert_eq!(Header::open(p, &trusted(), BOARD), Err(Error::Short)));
    damaged(&good, |at, b| assert!(Header::open(b, &trusted(), BOARD).is_err(), "byte {at}"));
    // Every single bit counts.
    for bit in 0..HEADER_LEN * 8 {
        let mut b = good.clone();
        b[bit / 8] ^= 1 << (bit % 8);
        assert!(Header::open(&b, &trusted(), BOARD).is_err(), "bit {bit}");
    }
    // Signed, but not sound.
    let change = |at: usize, v: u8| {
        let mut b = h.to_signed_bytes();
        b[at] = v;
        Header::open(&seal(b, &key()), &trusted(), BOARD)
    };
    assert_eq!(change(16, 0xFF), Err(Error::Format), "version is not text");
    assert_eq!(change(40, b'x'), Err(Error::Format), "text behind the end");
    assert_eq!(change(100, 1), Err(Error::Format), "reserved bytes");
    let empty = Header::new(BOARD, 1, "", 0, [0; 32]).unwrap();
    assert_eq!(Header::open(&seal(empty.to_signed_bytes(), &key()), &trusted(), BOARD), Err(Error::Size));
    assert!(Header::new(BOARD, 1, &"v".repeat(49), 1, [0; 32]).is_none());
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
