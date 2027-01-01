//! Whole updates on a small device: a flash, the boot loader, firmwares that
//! follow the rules, and an owner with a card. The power fails at every erase
//! and every write, in five ways, and again while the device recovers.

use std::sync::LazyLock;

use embassy_futures::block_on;
use embedded_storage_async::nor_flash::{
    ErrorType, MultiwriteNorFlash, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash,
};
use hand_testkit::updates::Maker;
use hand_trial::Begin;
use hand_update::boot::BootData;
use hand_update::{
    Ask, Check, Device, Done, Error, HEADER_LEN, Header, Installer, Kind, Layout, Part, Plan, PublicKey, ROOM,
    RUNE_KEPT, SECTOR, Slot, Stamp,
};
use sha2::{Digest, Sha256};

const S: u32 = SECTOR as u32;
const BOARD: u32 = 7;
/// Between the areas are sectors that belong to somebody else.
const LAYOUT: Layout = Layout {
    otadata: S,
    slots: [Slot { start: 4 * S, len: 4 * S }, Slot { start: 8 * S, len: 4 * S }],
    rune: Slot { start: 13 * S, len: 7 * S },
};
const CAPACITY: u32 = 21 * S;

// -- the flash ----------------------------------------------------------------

/// How the change during which the power fails ends.
#[derive(Clone, Copy, Debug)]
enum Tear {
    Nothing,
    Half,
    AllButOne,
    /// Done, and nobody hears of it.
    Whole,
    Noise,
}
const TEARS: [Tear; 5] = [Tear::Nothing, Tear::Half, Tear::AllButOne, Tear::Whole, Tear::Noise];

#[derive(Debug)]
struct Off;
impl NorFlashError for Off {
    fn kind(&self) -> NorFlashErrorKind {
        NorFlashErrorKind::Other
    }
}

#[derive(Clone)]
struct Flash {
    data: Vec<u8>,
    /// Erases and writes so far, and where they were.
    changes: usize,
    rune_changes: usize,
    /// Numbers of the changes at which the power fails, in order.
    cuts: Vec<(usize, Tear)>,
    off: bool,
    random: u64,
}

impl Flash {
    fn new() -> Flash {
        let data = (0..CAPACITY).map(|i| ((i * 31) >> 3) as u8).collect();
        Flash { data, changes: 0, rune_changes: 0, cuts: Vec::new(), off: false, random: 0x1234_5678_9ABC_DEF1 }
    }
    fn next(&mut self) -> u8 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        self.random as u8
    }
    fn change(&mut self, at: u32, new: &[u8], erase: bool) -> Result<(), Off> {
        if self.off {
            return Err(Off);
        }
        let ours = |s: Slot| at >= s.start && at + new.len() as u32 <= s.start + s.len;
        let [a, b] = LAYOUT.slots;
        assert!([Slot { start: S, len: 2 * S }, a, b, LAYOUT.rune].into_iter().any(ours), "not ours: {at:#x}");
        self.changes += 1;
        self.rune_changes += usize::from(ours(LAYOUT.rune));
        let tear = self.cuts.first().filter(|c| c.0 == self.changes).map(|c| c.1);
        let (n, noise) = match tear {
            None | Some(Tear::Whole) => (new.len(), false),
            Some(Tear::Nothing) => (0, false),
            Some(Tear::Half) => (new.len().div_ceil(2), false),
            Some(Tear::AllButOne) => (new.len() - 1, false),
            Some(Tear::Noise) => (new.len(), true),
        };
        for (i, &v) in new[..n].iter().enumerate() {
            let r = if noise { self.next() } else { 0 };
            let cell = &mut self.data[at as usize + i];
            // Erased or written halfway, a bit can be anything between.
            *cell = if erase { if noise { r } else { 0xFF } } else { *cell & (v | r) };
        }
        if tear.is_some() {
            self.cuts.remove(0);
            self.off = true;
            return Err(Off);
        }
        Ok(())
    }
    fn at(&self, slot: Slot) -> &[u8] {
        &self.data[slot.start as usize..][..slot.len as usize]
    }
    fn put(&mut self, at: u32, b: &[u8]) {
        self.data[at as usize..][..b.len()].copy_from_slice(b);
    }
}

impl ErrorType for Flash {
    type Error = Off;
}
impl ReadNorFlash for Flash {
    const READ_SIZE: usize = 4;
    async fn read(&mut self, at: u32, b: &mut [u8]) -> Result<(), Off> {
        assert!(at.is_multiple_of(4) && b.len().is_multiple_of(4));
        b.copy_from_slice(&self.data[at as usize..][..b.len()]);
        if self.off { Err(Off) } else { Ok(()) }
    }
    fn capacity(&self) -> usize {
        self.data.len()
    }
}
impl NorFlash for Flash {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = SECTOR;
    async fn erase(&mut self, from: u32, to: u32) -> Result<(), Off> {
        assert!(from.is_multiple_of(S) && to.is_multiple_of(S) && from < to);
        self.change(from, &vec![0xFF; (to - from) as usize], true)
    }
    async fn write(&mut self, at: u32, b: &[u8]) -> Result<(), Off> {
        assert!(at.is_multiple_of(4) && b.len().is_multiple_of(4));
        let there = &self.data[at as usize..][..b.len()];
        // Zeros may go over anything.
        let good = there.iter().all(|v| *v == 0xFF) || b.iter().all(|v| *v == 0);
        assert!(self.off || good, "written twice without an erase: {at:#x}");
        self.change(at, b, false)
    }
}
impl MultiwriteNorFlash for Flash {}

// -- the images ---------------------------------------------------------------

static KEY: LazyLock<Maker> = LazyLock::new(|| Maker::new(42));
static KEYS: LazyLock<[PublicKey; 1]> = LazyLock::new(|| [KEY.public]);

fn sealed(mut b: Vec<u8>) -> Vec<u8> {
    let hash = Sha256::digest(&b);
    b.extend(hash);
    b
}

/// A firmware of 2.4 sectors: a magic number, whether it gets well, its stamp,
/// and a hash for the boot loader at the end.
fn firmware(build: u32, interface: u32, well: bool) -> Vec<u8> {
    let mut b = vec![0xE9, well.into(), build as u8, 0];
    b.extend(Stamp { build, interface }.to_bytes());
    b.extend((0..9_800u32).map(|i| ((i * i) >> 6) as u8 ^ build as u8));
    sealed(b)
}

/// A Rune image of 2.7 sectors, as tools/rune_image.py makes it.
fn rune(build: u32, interface: u32) -> Vec<u8> {
    let len = 11_000u32;
    let mut b = b"HRim".to_vec();
    for v in [interface, 4096, 4096, 0x4381_0100, len, 64] {
        b.extend(v.to_le_bytes());
    }
    b.extend((b.len() as u32..len).map(|i| ((i * 7) >> 2) as u8 ^ build as u8));
    sealed(b)
}

fn interface_of(image: &[u8]) -> u32 {
    let at = if image.starts_with(b"HRim") { 4 } else { 24 };
    u32::from_le_bytes(image[at..at + 4].try_into().unwrap())
}

fn part(image: &Option<Vec<u8>>) -> Option<Part> {
    let i = image.as_ref()?;
    Some(Part { len: i.len() as u32, interface: interface_of(i), sha256: Sha256::digest(i).into() })
}

fn open(file: &[u8]) -> Result<Header, Error> {
    Header::open(file, &*KEYS, BOARD)
}

/// An update file.
fn file(build: u32, firmware: Option<Vec<u8>>, rune: Option<Vec<u8>>) -> Vec<u8> {
    let h = Header::of(BOARD, build, "test", part(&firmware), part(&rune)).unwrap();
    [&KEY.seal(&h)[..], &firmware.unwrap_or_default(), &rune.unwrap_or_default()].concat()
}

/// The owner said yes to exactly this file.
fn agreed(file: &[u8]) -> Ask {
    Ask::OwnerAgreed(u32::from_le_bytes(file[12..16].try_into().unwrap()))
}

// -- the device ---------------------------------------------------------------

/// `esp_rom_crc32_le(UINT32_MAX, …)`, from its definition.
fn crc(b: &[u8]) -> u32 {
    let mut c = 0u32;
    for &v in b {
        c ^= u32::from(v);
        for _ in 0..8 {
            c = (c >> 1) ^ if c & 1 == 1 { 0xEDB8_8320 } else { 0 };
        }
    }
    !c
}

fn record(seq: u32, state: u32) -> Vec<u8> {
    let mut r = vec![0xFF; 32];
    r[..4].copy_from_slice(&seq.to_le_bytes());
    r[24..28].copy_from_slice(&state.to_le_bytes());
    r[28..].copy_from_slice(&crc(&seq.to_le_bytes()).to_le_bytes());
    r
}

/// The slot that the boot loader starts: written after `bootloader_utility.c`
/// and `bootloader_common_loader.c` of ESP-IDF 5.5.1, without rollback.
fn boot(f: &Flash) -> u32 {
    let word = |at: usize| u32::from_le_bytes(f.data[at..at + 4].try_into().unwrap());
    let seq = |i: usize| {
        let at = LAYOUT.otadata as usize + i * SECTOR;
        let (seq, state) = (word(at), word(at + 24));
        (seq != u32::MAX && state != 3 && state != 4 && word(at + 28) == crc(&seq.to_le_bytes())).then_some(seq)
    };
    let first = seq(0).max(seq(1)).map_or(0, |s| s.wrapping_sub(1) % 2);
    let loads = |slot: u32| {
        let (image, hash) = f.at(LAYOUT.slots[slot as usize])[..9_868].split_at(9_836);
        image[0] == 0xE9 && Sha256::digest(image)[..] == *hash
    };
    *[first, 1 - first].iter().find(|s| loads(**s)).expect("no firmware starts")
}

/// The Rune image that would run under a firmware with this interface: the
/// checks of fw/src/rune.rs, written anew.
fn runs(f: &Flash, interface: u32) -> Option<Vec<u8>> {
    let place = f.at(LAYOUT.rune);
    let word = |at: usize| u32::from_le_bytes(place[at..at + 4].try_into().unwrap());
    let len = word(20) as usize;
    if &place[..4] != b"HRim" || len > place.len() - 32 || word(4) >> 16 != interface >> 16 {
        return None;
    }
    (Sha256::digest(&place[..len])[..] == place[len..len + 32]).then(|| place[..len + 32].to_vec())
}

/// The gate before Rune, in the three steps of fw/src/rune.rs.
fn starts(device: &Device, flash: &mut Flash) -> Result<Option<Part>, Error> {
    let mut room = [0; ROOM];
    block_on(device.read_known(flash, &mut room))?;
    let known = device.known(&room);
    block_on(device.rune_start(flash, known))
}

fn waiting(device: &Device, flash: &mut Flash) -> Result<Option<Plan>, Error> {
    block_on(device.waiting(flash, &mut [0; ROOM]))
}

struct World {
    flash: Flash,
    /// What the device begins with.
    old: (Vec<u8>, Option<Vec<u8>>),
    /// What the owner wants to install.
    card: Vec<u8>,
    ask: Ask,
    /// The Rune image of the beginning came by an update.
    known: bool,
    /// The new firmware was found to work, or began to be.
    confirmed: bool,
}

/// How a start of the device ended.
#[derive(Debug, PartialEq, Eq)]
enum End {
    /// Restarted, crashed, or without power.
    Again,
    /// There is nothing left to do.
    Rest,
}

impl World {
    /// The old firmware runs from the first slot. `known` if its Rune image
    /// came by an update, not over USB.
    fn new(old: (Vec<u8>, Option<Vec<u8>>), known: Option<u32>, card: Vec<u8>, ask: Ask) -> World {
        let mut flash = Flash::new();
        flash.put(S, &[record(1, 2), vec![0xFF; SECTOR - 32], vec![0xFF; SECTOR]].concat());
        flash.put(LAYOUT.slots[0].start, &old.0);
        flash.put(LAYOUT.rune.start, &[0xFF; 7 * SECTOR]);
        if let Some(r) = &old.1 {
            flash.put(LAYOUT.rune.start, r);
            if let Some(build) = known {
                let kept = [&file(build, None, old.1.clone())[..HEADER_LEN], &r[..32], &r[r.len() - 32..]].concat();
                flash.put(LAYOUT.rune.start + LAYOUT.rune.len - RUNE_KEPT, &kept);
            }
        }
        World { flash, old, card, ask, known: known.is_some(), confirmed: false }
    }

    fn device(&self, running: u32) -> (Device<'static>, Vec<u8>) {
        let image = self.flash.at(LAYOUT.slots[running as usize])[..9_868].to_vec();
        let stamp = Stamp::find(&image).unwrap();
        (Device { board: BOARD, keys: &*KEYS, stamp, running, layout: LAYOUT }, image)
    }

    /// The Rune image that a release starts: what its firmware has to do.
    fn starts(&mut self, device: &Device) -> Option<Vec<u8>> {
        let part = starts(device, &mut self.flash).ok()?.expect("a release");
        let image = &self.flash.at(LAYOUT.rune)[..part.len as usize];
        (Sha256::digest(image)[..] == part.sha256).then(|| image.to_vec())
    }

    /// Of the image that is there and whole, only a signed one starts.
    fn check_start(&mut self, device: &Device) {
        let there = runs(&self.flash, device.stamp.interface);
        let signed = |r: &Vec<u8>| self.card.ends_with(r) || (self.known && self.old.1.as_ref() == Some(r));
        let allowed = there.filter(signed);
        let starts = self.starts(device);
        // A power cut between the image and its record: it is installed again.
        assert!(starts == allowed || (starts.is_none() && self.confirmed), "{starts:?}");
    }

    /// The next part of `plan` from the card.
    fn install(&mut self, device: &Device, plan: &Plan) -> Result<Done, Error> {
        let mut buf = [0; SECTOR];
        block_on(async {
            assert!(self.card.starts_with(&plan.header().to_signed_bytes()), "another file is needed");
            let mut check = Check::new(*plan.header());
            check.add(&self.card[HEADER_LEN..]).unwrap();
            check.end().unwrap();
            if plan.next() == Kind::Rune {
                device.note(&mut self.flash, plan, &self.card).await?;
            }
            let mut i = device.installer(&mut self.flash, plan, &mut buf).await?;
            while i.received() < plan.header().image_len {
                let at = i.received() as usize;
                let piece = &self.card[HEADER_LEN + at..];
                i.write(&mut self.flash, at as u32, &piece[..piece.len().min(1000)]).await?;
            }
            loop {
                if let Some(done) = i.verify(&mut self.flash).await? {
                    if plan.rune_follows() {
                        device.note(&mut self.flash, plan, &self.card).await?;
                    }
                    return device.finish(&mut self.flash, &done, &mut [0; ROOM]).await;
                }
            }
        })
    }

    /// One start of the device, until it restarts, dies or rests.
    fn start(&mut self) -> End {
        self.flash.off = false;
        let slot = boot(&self.flash);
        let (device, image) = self.device(slot);
        let new = image != self.old.0;
        let rune = runs(&self.flash, device.stamp.interface);
        if !new && !self.confirmed {
            assert_eq!(rune, self.old.1, "the old firmware came back to another Rune");
        }
        self.check_start(&device);
        match block_on(hand_trial::begin(&mut self.flash, LAYOUT.otadata, slot)) {
            Ok(Begin::Settled) => {}
            Ok(Begin::Trial { .. }) => {
                assert!(new);
                // Whatever the owner tries now is refused.
                let changes = self.flash.changes;
                let (h, ask) = (open(&self.card).unwrap(), agreed(&self.card));
                let plan = block_on(device.plan(&mut self.flash, &h, None, ask, &mut [0; ROOM]));
                assert_eq!(plan, Err(Error::State));
                assert_eq!(waiting(&device, &mut self.flash), Ok(None));
                assert_eq!(self.flash.changes, changes);
                // The second byte says whether it gets well.
                if image[1] == 0 {
                    return End::Again;
                }
                self.confirmed = true;
                if block_on(hand_trial::healthy(&mut self.flash, LAYOUT.otadata, slot)).is_err() {
                    return End::Again;
                }
            }
            Ok(Begin::NoWayBack) => panic!("no way back"),
            Ok(Begin::WentBack) | Err(_) => return End::Again,
        }
        let plan = match waiting(&device, &mut self.flash) {
            Ok(Some(plan)) => {
                assert!(new || plan.header().part(Kind::Firmware).is_none(), "a note that does not count");
                plan
            }
            Ok(None) => {
                // The owner tries again, unless the update has failed.
                let boot = block_on(BootData::load(&mut self.flash, LAYOUT.otadata)).unwrap();
                if boot.failed_slot().is_some() || (new && self.ask != Ask::Newer) {
                    return End::Rest;
                }
                let (h, len) = (open(&self.card).unwrap(), self.card.len() as u64);
                match block_on(device.plan(&mut self.flash, &h, Some(len), self.ask, &mut [0; ROOM])) {
                    Ok(plan) => plan,
                    Err(Error::Nothing) => return End::Rest,
                    Err(e) => panic!("{e:?}"),
                }
            }
            Err(e) => panic!("{e:?}"),
        };
        match self.install(&device, &plan) {
            Ok(Done::Restart) => End::Again,
            Ok(Done::Rune) => {
                assert!(self.starts(&device).is_some_and(|r| self.card.ends_with(&r)));
                End::Rest
            }
            Err(e) => {
                assert_eq!(e, Error::Flash);
                assert!(self.flash.off);
                End::Again
            }
        }
    }

    /// Until nothing is left to do. The firmware and the Rune image that run
    /// in the end.
    fn live(&mut self) -> (Vec<u8>, Option<Vec<u8>>) {
        let before = Flash::new();
        for _ in 0..60 {
            if self.start() == End::Rest {
                for s in [0, 3, 12, 20] {
                    let area = Slot { start: s * S, len: S };
                    assert!(self.flash.at(area) == before.at(area), "sector {s} is not ours");
                }
                let slot = boot(&self.flash);
                let (device, image) = self.device(slot);
                self.check_start(&device);
                return (image, runs(&self.flash, device.stamp.interface));
            }
        }
        panic!("it never comes to rest");
    }
}

/// `make` a world and expect that it ends with `end`, wherever the power fails.
fn cut_everywhere(make: impl Fn() -> World, end: &(Vec<u8>, Option<Vec<u8>>)) {
    let mut whole = make();
    assert!(whole.live() == *end, "without a cut");
    let all = whole.flash.changes;
    assert!(all > 8, "{all}");
    for cut in 1..=all {
        for tear in TEARS {
            let mut w = make();
            w.flash.cuts = vec![(cut, tear)];
            assert!(w.live() == *end, "cut {cut} of {all}, {tear:?}");
            assert!(w.flash.cuts.is_empty());
        }
    }
    // And up to four times, also while it recovers.
    let mut r = 0x9E37_79B9_7F4A_7C15u64;
    for round in 0..300 {
        let mut w = make();
        let mut at = 0;
        for _ in 0..1 + round % 4 {
            r ^= r << 13;
            r ^= r >> 7;
            r ^= r << 17;
            at += 1 + (r >> 8) as usize % (all / 2);
            w.flash.cuts.push((at, TEARS[(r >> 40) as usize % 5]));
        }
        let cuts = w.flash.cuts.clone();
        let (got, old) = (w.live(), w.old.clone());
        // Three cuts can be the three starts of the trial: then the old pair is
        // right.
        assert!(got == *end || (cuts.len() >= 3 && got == old), "cuts {cuts:?}");
    }
}

const V3: u32 = 3 << 16;
const V4: u32 = 4 << 16;

type Pair = (Vec<u8>, Option<Vec<u8>>);

fn pair(build: u32, interface: u32) -> Pair {
    (firmware(build, interface, true), Some(rune(build, interface)))
}

/// The interface changes, or only grows; the Rune image in place came by an
/// update, or over USB, or there is none.
#[test]
fn both_parts() {
    for interface in [V4, V3 + 1] {
        for (known, there) in [(Some(11), true), (None, true), (None, false)] {
            let mut old = pair(11, V3);
            old.1 = old.1.filter(|_| there);
            let new = pair(12, interface);
            let card = file(12, Some(new.0.clone()), new.1.clone());
            cut_everywhere(|| World::new(old.clone(), known, card.clone(), Ask::Newer), &new);
        }
    }
}

/// The new firmware does not get well: the old one is back with its own Rune.
#[test]
fn a_bad_firmware_leaves_the_old_pair() {
    for (interface, known) in [(V4, Some(11)), (V4, None), (V3 + 1, Some(11)), (V3 + 1, None)] {
        let old = pair(11, V3);
        let card = file(12, Some(firmware(12, interface, false)), Some(rune(12, interface)));
        cut_everywhere(|| World::new(old.clone(), known, card.clone(), Ask::Newer), &old);
        // The same when the owner wanted to go back to an older one.
        let card = file(10, Some(firmware(10, interface, false)), Some(rune(10, interface)));
        cut_everywhere(|| World::new(old.clone(), known, card.clone(), agreed(&card)), &old);
    }
}

#[test]
fn one_part_alone() {
    let old = pair(11, V3);
    // Rune: HandOS runs on, and its apps work again in the end.
    let new = (old.0.clone(), Some(rune(12, V3 + 2)));
    let card = file(12, None, new.1.clone());
    for known in [Some(11), None] {
        cut_everywhere(
            || {
                let mut w = World::new(old.clone(), known, card.clone(), Ask::Newer);
                w.confirmed = true;
                w
            },
            &new,
        );
    }
    // The firmware: nobody touches Rune.
    let new = (firmware(12, V3 + 1, true), old.1.clone());
    let card = file(12, Some(new.0.clone()), None);
    cut_everywhere(|| World::new(old.clone(), Some(11), card.clone(), Ask::Newer), &new);
}

#[test]
fn back_to_an_older_pair() {
    let (old, new) = (pair(11, V3), pair(10, 2 << 16));
    let card = file(10, Some(new.0.clone()), new.1.clone());
    for known in [Some(11), None] {
        cut_everywhere(|| World::new(old.clone(), known, card.clone(), agreed(&card)), &new);
    }
}

fn plan_of(w: &mut World, first: &[u8], len: Option<u64>, ask: Ask) -> Result<Plan, Error> {
    let (device, _) = w.device(boot(&w.flash));
    let changes = w.flash.changes;
    let plan = open(first).and_then(|h| block_on(device.plan(&mut w.flash, &h, len, ask, &mut [0; ROOM])));
    assert_eq!(w.flash.changes, changes, "a plan changes nothing");
    plan
}

/// Everything that is refused before the first byte is erased.
#[test]
fn what_is_refused() {
    let world = |card: Vec<u8>| World::new(pair(11, V3), Some(11), card, Ask::Newer);
    let (f12, r12) = pair(12, V4);
    let good = file(12, Some(f12.clone()), r12.clone());
    let mut w = world(good.clone());
    let mut plan = |file: &[u8], ask| plan_of(&mut w, file, Some(file.len() as u64), ask);
    let yes = agreed(&good);

    let p = plan(&good, Ask::Newer).unwrap();
    assert_eq!((p.next(), p.rune_follows(), p.rune_rests()), (Kind::Firmware, true, true));
    assert_eq!(plan(&good[..good.len() - 1], yes), Err(Error::Short));
    assert_eq!(plan(&good[..100], yes), Err(Error::Short));
    assert_eq!(plan(&[&good[..], &[0]].concat(), yes), Err(Error::Format));
    for at in 0..HEADER_LEN {
        let mut b = good.clone();
        b[at] ^= 0x10;
        assert!(plan(&b, yes).is_err(), "byte {at}");
    }
    // The right header, signed by somebody else.
    let mut other = good.clone();
    let h = open(&good).unwrap();
    other[..HEADER_LEN].copy_from_slice(&Maker::new(1).seal(&h));
    assert_eq!(plan(&other, yes), Err(Error::Signature));

    // Older files that were good once, with both parts and with one.
    let (f10, r10) = pair(10, V3);
    for (f, r) in [(Some(f10.clone()), r10.clone()), (Some(f10.clone()), None), (None, r10.clone())] {
        let old = file(10, f, r);
        assert_eq!(plan(&old, Ask::Newer), Err(Error::Older));
        assert!(plan(&old, agreed(&old)).is_ok());
        // What the owner agreed to was another file.
        assert_eq!(plan(&old, Ask::OwnerAgreed(9)), Err(Error::Older));
        assert_eq!(plan(&old, yes), Err(Error::Older));
    }
    // What is there already. Exactly this again is possible on request.
    let same = file(11, Some(pair(11, V3).0), pair(11, V3).1);
    assert_eq!(plan(&same, Ask::Newer), Err(Error::Nothing));
    assert_eq!(plan(&same, agreed(&same)).unwrap().next(), Kind::Firmware);
    let same = file(11, None, pair(11, V3).1);
    assert_eq!(plan(&same, Ask::Newer), Err(Error::Nothing));
    assert_eq!(plan(&same, agreed(&same)).unwrap().next(), Kind::Rune);

    // The same number, and something else in it.
    let same = file(11, Some(firmware(11, V3 + 1, true)), Some(rune(77, V3)));
    assert_eq!(plan(&same, Ask::Newer), Err(Error::Older));
    assert_eq!(plan(&file(11, Some(f12.clone()), None), Ask::Newer), Err(Error::Nothing));

    // Parts that do not fit each other, or what is here.
    assert_eq!(plan(&file(12, Some(f12.clone()), Some(rune(12, V3))), yes), Err(Error::Interface));
    assert_eq!(plan(&file(12, None, r12.clone()), yes), Err(Error::Interface));
    let alone = file(12, Some(f12.clone()), None);
    assert_eq!(plan(&alone, Ask::Newer), Err(Error::Interface), "it would end the Rune apps");
    assert!(plan(&alone, yes).unwrap().rune_rests());

    // Too large for its place, by a byte.
    let sized = |firmware, rune| {
        let part = |len| (len > 0).then_some(Part { len, interface: V3, sha256: [0; 32] });
        KEY.seal(&Header::of(BOARD, 12, "", part(firmware), part(rune)).unwrap())
    };
    for (f, r, e) in [
        (4 * S, 0, None),
        (4 * S + 1, 0, Some(Error::Size)),
        (0, 3 * S, None),
        (0, 3 * S + 1, Some(Error::Size)),
        (4 * S, 3 * S + 1, Some(Error::Size)),
        (0, 63, Some(Error::Size)),
        (63, 64, Some(Error::Size)),
    ] {
        assert_eq!(plan_of(&mut w, &sized(f, r), None, Ask::Newer).err(), e, "{f} {r}");
    }

    // Layouts that cannot be.
    let (device, _) = w.device(0);
    let [a, b] = LAYOUT.slots;
    for layout in [
        Layout { otadata: 3 * S, ..LAYOUT },
        Layout { otadata: 1, ..LAYOUT },
        Layout { slots: [a, a], ..LAYOUT },
        Layout { slots: [a, Slot { len: b.len + 2 * S, ..b }], ..LAYOUT },
        Layout { rune: Slot { len: 4 * S, ..LAYOUT.rune }, ..LAYOUT },
        Layout { rune: Slot { len: 9 * S, ..LAYOUT.rune }, ..LAYOUT },
        Layout { rune: Slot { start: u32::MAX - S + 1, ..LAYOUT.rune }, ..LAYOUT },
    ] {
        let plan = block_on(Device { layout, ..device }.plan(&mut w.flash, &h, None, Ask::Newer, &mut [0; ROOM]));
        assert_eq!(plan, Err(Error::Setup), "{layout:?}");
    }
    let plan = block_on(Device { running: 2, ..device }.plan(&mut w.flash, &h, None, Ask::Newer, &mut [0; ROOM]));
    assert_eq!(plan, Err(Error::Setup));
    // Too little room, and a header that nobody has signed.
    let plan = block_on(device.plan(&mut w.flash, &h, None, Ask::Newer, &mut [0; ROOM - 1]));
    assert_eq!(plan, Err(Error::Setup));
    let own = Header::of(BOARD, 12, "", part(&Some(f12)), None).unwrap();
    let plan = block_on(device.plan(&mut w.flash, &own, None, yes, &mut [0; ROOM]));
    assert_eq!(plan, Err(Error::Signature));
    assert_eq!(w.flash.changes, 0);
}

/// What the flash has as the record of the Rune image in place.
fn placed_record(w: &World) -> Vec<u8> {
    w.flash.data[(LAYOUT.rune.start + LAYOUT.rune.len - RUNE_KEPT) as usize..][..ROOM].to_vec()
}

/// A replayed older Rune image behind a newer one, and an image from USB.
#[test]
fn what_is_known_about_the_rune_in_place() {
    let old = pair(11, V3);
    let newest = file(14, None, Some(rune(14, V3)));
    let mut w = World::new(old.clone(), None, newest.clone(), Ask::Newer);
    w.confirmed = true;
    assert_eq!(w.live().1, Some(rune(14, V3)));
    for build in [12, 13] {
        let replayed = file(build, None, Some(rune(build, V3)));
        assert_eq!(plan_of(&mut w, &replayed, None, Ask::Newer), Err(Error::Older));
        // With a newer firmware too: the release is older than what is here.
        let both = file(build, Some(firmware(build, V3, true)), Some(rune(build, V3)));
        assert_eq!(plan_of(&mut w, &both, None, Ask::Newer), Err(Error::Older));
        assert!(plan_of(&mut w, &replayed, None, agreed(&replayed)).is_ok());
    }
    assert_eq!(plan_of(&mut w, &newest, None, Ask::Newer), Err(Error::Nothing));
    let other = file(14, None, Some(rune(15, V3)));
    assert_eq!(plan_of(&mut w, &other, None, Ask::Newer), Err(Error::Older), "the same number");
    // Found to be damaged, it can be put there again.
    let (device, _) = w.device(0);
    block_on(device.rune_is_damaged(&mut w.flash)).unwrap();
    assert_eq!(plan_of(&mut w, &newest, None, Ask::Newer).unwrap().next(), Kind::Rune);
    assert_eq!(w.live().1, Some(rune(14, V3)));
    // Another one written over it by a cable: nobody brings back the first by
    // itself, and any release may follow.
    w.flash.put(LAYOUT.rune.start, &rune(99, V3));
    let known = device.known(&placed_record(&w));
    assert_eq!(block_on(device.rune(&mut w.flash, known)), Ok(None));
    assert_eq!(waiting(&device, &mut w.flash), Ok(None));
    // A release does not start it, a firmware in development does.
    assert_eq!(starts(&device, &mut w.flash), Err(Error::Signature));
    let own = Device { stamp: Stamp { build: 0, interface: V3 }, ..device };
    assert_eq!(starts(&own, &mut w.flash), Ok(None));
    let later = Device { stamp: Stamp { build: 0, interface: V4 }, ..device };
    assert_eq!(starts(&later, &mut w.flash), Err(Error::Interface));
    assert!(plan_of(&mut w, &file(13, None, Some(rune(13, V3))), None, Ask::Newer).is_ok());
}

/// The same Rune image in the next release is not written again.
#[test]
fn an_unchanged_rune_stays() {
    let old = pair(11, V3);
    let new = (firmware(12, V3, true), old.1.clone());
    let mut w = World::new(old, Some(11), file(12, Some(new.0.clone()), new.1.clone()), Ask::Newer);
    assert!(w.live() == new);
    assert_eq!(w.flash.rune_changes, 0);
}

/// A firmware alone arrives while the Rune image of the one before is still to
/// come: that has to come first. After an update that failed nothing is.
#[test]
fn a_note_and_a_firmware_alone() {
    for well in [true, false] {
        let old = pair(11, V3);
        let first = file(12, Some(firmware(12, V3, well)), Some(rune(12, V3)));
        let mut w = World::new(old.clone(), Some(11), first, Ask::Newer);
        // The update, and all starts of its trial.
        assert_eq!(w.start(), End::Again);
        let slot = boot(&w.flash);
        assert_eq!(slot, 1);
        while block_on(hand_trial::begin(&mut w.flash, S, slot)) != Ok(Begin::WentBack) {
            if well {
                assert_eq!(block_on(hand_trial::healthy(&mut w.flash, S, slot)), Ok(true));
                break;
            }
        }
        let next = firmware(13, V3, true);
        let (device, _) = w.device(boot(&w.flash));
        assert_eq!(waiting(&device, &mut w.flash).unwrap().is_some(), well);
        w.card = file(13, Some(next.clone()), None);
        let card = w.card.clone();
        w.confirmed = true;
        if well {
            assert_eq!(plan_of(&mut w, &card, None, Ask::Newer), Err(Error::State));
        }
        // Agreed: the old image stays, and nothing is still to come.
        let plan = plan_of(&mut w, &card, None, if well { agreed(&card) } else { Ask::Newer }).unwrap();
        assert_eq!(w.install(&device, &plan), Ok(Done::Restart));
        w.old.0 = Vec::new();
        assert!(w.live() == (next, old.1), "{well}");
    }
}

/// Without a plan nothing can be selected, however well it is signed.
#[test]
fn only_a_plan_leads_to_a_selection() {
    let old = pair(11, V3);
    let mut w = World::new(old, Some(11), file(12, Some(firmware(12, V3, true)), None), Ask::Newer);
    let (device, _) = w.device(0);
    let h = open(&w.card).unwrap();
    let mut buf = [0; SECTOR];
    let mut i = Installer::new(&w.flash, h, LAYOUT.slots[1], &mut buf).unwrap();
    block_on(i.write(&mut w.flash, 0, &w.card[HEADER_LEN..])).unwrap();
    let done = loop {
        if let Some(done) = block_on(i.verify(&mut w.flash)).unwrap() {
            break done;
        }
    };
    let changes = w.flash.changes;
    assert_eq!(block_on(device.finish(&mut w.flash, &done, &mut [0; ROOM])), Err(Error::State));
    let boot_data = block_on(BootData::load(&mut w.flash, S)).unwrap();
    assert_eq!(boot_data.select(&done, &LAYOUT.slots, 0), Err(Error::Setup));
    assert_eq!((w.flash.changes, boot(&w.flash)), (changes, 0));
}

/// The record that the tool makes for USB is the one that the device makes.
#[test]
fn placed_over_usb() {
    let new = pair(12, V3);
    let card = file(12, None, new.1.clone());
    let mut w = World::new(pair(11, V3), None, card.clone(), Ask::Newer);
    w.confirmed = true;
    let (device, _) = w.device(0);
    assert_eq!(starts(&device, &mut w.flash), Err(Error::Signature));
    w.live();
    let h = open(&card).unwrap();
    let r = new.1.unwrap();
    let record = hand_update::placed(&card, &h, &r).unwrap();
    let at = (LAYOUT.rune.start + LAYOUT.rune.len - RUNE_KEPT) as usize;
    assert!(w.flash.data[at..][..record.len()] == record);
    assert_eq!(hand_update::placed(&card, &h, &r[1..]), None);
    assert_eq!(hand_update::placed(&card, &h, &rune(13, V3)), None);
}

/// Files that are damaged behind their good header.
#[test]
fn damaged_files() {
    let new = pair(12, V3);
    let (f, r) = (new.0.clone(), new.1.clone().unwrap());
    let good = file(12, Some(f.clone()), new.1);
    let h = open(&good).unwrap();
    let swapped = [&good[..HEADER_LEN], &r, &f].concat();
    let mut files = vec![(swapped, 0)];
    // One changed byte: in the first and the last of each part, and between.
    for at in [0, 5000, f.len() - 1, f.len(), f.len() + 4096, f.len() + r.len() - 1] {
        let mut b = good.clone();
        b[HEADER_LEN + at] ^= 1;
        files.push((b, at));
    }
    for (bad, at) in files {
        for piece in [1, 700, bad.len()] {
            let mut check = Check::new(h);
            let found = bad[HEADER_LEN..].chunks(piece).map(|c| check.add(c)).find(|r| r.is_err());
            assert_eq!((found, check.end()), (Some(Err(Error::Hash)), Err(Error::Hash)), "byte {at}");
        }
        // Without that look, as from the network. Which part is bad?
        let old = pair(11, V3);
        let mut w = World::new(old.clone(), Some(11), good.clone(), Ask::Newer);
        let mut buf = [0; SECTOR];
        let mut slot = 0;
        for step in 0..2 {
            let (device, _) = w.device(slot);
            let plan = match waiting(&device, &mut w.flash).unwrap() {
                Some(plan) => plan,
                None => plan_of(&mut w, &good, None, Ask::Newer).unwrap(),
            };
            let result = block_on(async {
                if plan.next() == Kind::Rune {
                    device.note(&mut w.flash, &plan, &good).await?;
                }
                let mut i = device.installer(&mut w.flash, &plan, &mut buf).await?;
                i.write(&mut w.flash, 0, &bad[HEADER_LEN..]).await?;
                assert_eq!(i.received(), h.image_len);
                while i.verify(&mut w.flash).await?.is_none() {}
                Ok(())
            });
            if at < f.len() || step == 1 {
                assert_eq!(result, Err(Error::Hash));
                assert_eq!(boot(&w.flash), slot, "never selected");
                let left = runs(&w.flash, V3);
                assert_eq!(left, if step == 0 { old.1.clone() } else { None }, "byte {at}");
                break;
            }
            // The firmware was good. Bring it in and confirm it.
            assert_eq!(result, Ok(()));
            assert_eq!(w.install(&device, &plan), Ok(Done::Restart));
            slot = boot(&w.flash);
            assert_eq!(block_on(hand_trial::healthy(&mut w.flash, S, slot)), Ok(true));
        }
        // The good file still helps.
        w.confirmed = true;
        assert!(w.live() == (f.clone(), Some(r.clone())));
    }
    for n in [0, 1, f.len(), f.len() + r.len() - 1] {
        let mut check = Check::new(h);
        check.add(&good[HEADER_LEN..][..n]).unwrap();
        assert_eq!(check.end(), Err(Error::Short));
    }
    let mut check = Check::new(h);
    assert_eq!(check.add(&[&good[HEADER_LEN..], &[0]].concat()), Err(Error::Order));
}

/// Any content in the two sectors behind the image, and in the boot data.
#[test]
fn any_records_are_survived() {
    let mut w = World::new(pair(11, V3), Some(11), file(12, None, Some(rune(12, V3))), Ask::Newer);
    let (device, _) = w.device(0);
    let kept = (LAYOUT.rune.start + LAYOUT.rune.len - RUNE_KEPT) as usize;
    let good = [&w.card[..HEADER_LEN], &[0; ROOM - HEADER_LEN]].concat();
    let note = kept + RUNE_KEPT as usize / 2;
    for round in 0..500usize {
        w.flash.put(kept as u32, &good);
        w.flash.put(note as u32, &good);
        // Some bytes, in half of the rounds only where the header is, not the
        // signatures.
        for _ in 0..round / 40 {
            for at in [kept, note] {
                let among = if round % 2 == 0 { 300 } else { ROOM };
                let i = (usize::from(w.flash.next()) << 8 | usize::from(w.flash.next())) % among;
                w.flash.data[at + i] = w.flash.next();
            }
        }
        // The note is good only in a round that damaged nothing.
        let whole = w.flash.data[note..][..HEADER_LEN] == good[..HEADER_LEN];
        assert_eq!(waiting(&device, &mut w.flash).unwrap().is_some(), whole);
        let known = device.known(&placed_record(&w));
        assert_eq!(block_on(device.rune(&mut w.flash, known)), Ok(None), "it does not name this image");
    }
}

/// Units that ran an earlier HandOS have records of the format before, one
/// sector each, at the end of the same place: they are not known, and in nobody's
/// way.
#[test]
fn records_of_the_format_before_are_strangers() {
    let new = pair(12, V3);
    let mut w = World::new(pair(11, V3), None, file(12, Some(new.0.clone()), new.1.clone()), Ask::Newer);
    let old = [&b"HUP2"[..], &w.card[4..192], &[7; 64], &[9; 64]].concat();
    let end = LAYOUT.rune.start + LAYOUT.rune.len;
    w.flash.put(end - 2 * S, &old);
    w.flash.put(end - S, &old[..256]);
    let (device, _) = w.device(0);
    assert_eq!(waiting(&device, &mut w.flash), Ok(None));
    assert_eq!(starts(&device, &mut w.flash), Err(Error::Signature), "a release wants the image again");
    let own = Device { stamp: Stamp { build: 0, interface: V3 }, ..device };
    assert_eq!(starts(&own, &mut w.flash), Ok(None), "and the workshop's firmware starts it");
    assert!(w.live() == new);
}

/// The two facts about the Rune image that this crate states by itself.
#[test]
fn agrees_with_the_interface() {
    assert_eq!(hand_rune_abi::image::MAGIC, u32::from_le_bytes(*b"HRim"));
    for v in [0, 1, V3 - 1, V3, V3 + 1, V4 - 1, V4, u32::MAX] {
        assert_eq!(hand_update::alike(hand_rune_abi::VERSION, v), hand_rune_abi::understands(v), "{v:#x}");
    }
    assert!(!hand_update::alike(0, 0), "a firmware without Rune");
}

#[test]
fn stamps() {
    let (a, b) = (Stamp { build: 12, interface: V3 }, Stamp { build: 13, interface: V3 });
    let image = |stamps: &[Stamp]| {
        let mut v = vec![7; 1001];
        stamps.iter().for_each(|s| v.extend(s.to_bytes()));
        v.extend([7; 99]);
        v
    };
    assert_eq!(Stamp::find(&image(&[a])), Some(a));
    assert_eq!(Stamp::find(&image(&[a, a])), Some(a));
    assert_eq!(Stamp::find(&image(&[a, b])), None);
    assert_eq!(Stamp::find(&image(&[])), None);
    for at in 0..Stamp::LEN {
        let mut v = image(&[a]);
        v[1001 + at] ^= 4;
        assert_eq!(Stamp::find(&v), None, "byte {at}");
    }
}

/// A firmware as Espressif's tools make it, with the version of its first
/// segment and a stamp at `at`.
fn whole_image(version: &str, stamp: Option<Stamp>, at: usize) -> Vec<u8> {
    let mut first = vec![0; 256];
    first[..4].copy_from_slice(&0xABCD_5432u32.to_le_bytes());
    first[16..16 + version.len()].copy_from_slice(version.as_bytes());
    let mut second: Vec<u8> = (0..9_000u32).map(|i| ((i * i) >> 5) as u8).collect();
    if let Some(s) = stamp {
        second[at..at + Stamp::LEN].copy_from_slice(&s.to_bytes());
    }
    let mut b = vec![0; 24];
    (b[0], b[1], b[12], b[23]) = (0xE9, 2, 9, 1);
    for s in [&first, &second] {
        b.extend([0; 4]);
        b.extend((s.len() as u32).to_le_bytes());
        b.extend(s);
    }
    b.resize((b.len() + 1).next_multiple_of(16), 0);
    sealed(b)
}

/// Build 6 runs from the second slot, and 5 worked before it.
fn updated(image: &[u8]) -> Flash {
    let mut f = Flash::new();
    f.put(LAYOUT.slots[0].start, image);
    f.put(LAYOUT.otadata, &record(1, 2));
    f.put(LAYOUT.otadata + S, &record(2, 2));
    f
}

const SIX: Stamp = Stamp { build: 6, interface: 3 << 16 };

fn six() -> Device<'static> {
    Device { board: BOARD, keys: &[], stamp: SIX, running: 1, layout: LAYOUT }
}

#[test]
fn back_to_the_firmware_before() {
    let five = Stamp { build: 5, interface: 3 << 16 };
    let mut buf = vec![0; SECTOR + 32];
    // Wherever the stamp lies, also across two pieces that are read.
    for at in [0, 3_700, 3_760, 3_776, 3_790, 8_900] {
        let mut f = updated(&whole_image("0.5.0", Some(five), at));
        let old = block_on(six().old(&mut f, &mut buf)).unwrap().unwrap_or_else(|| panic!("{at}"));
        assert_eq!((old.version(), old.stamp), ("0.5.0", five));
        assert_eq!(f.changes, 0);
    }
    let image = whole_image("0.5.0", Some(five), 99);
    let old = block_on(six().old(&mut updated(&image), &mut buf)).unwrap().unwrap();
    // The power goes at each change, in every way: one of the two starts.
    for cut in 1..=3 {
        for tear in TEARS {
            let mut f = updated(&image);
            f.cuts = vec![(cut, tear)];
            let done = block_on(six().go_back(&mut f, &old, &mut buf));
            let (off, left) = (f.off, f.cuts.len());
            f.off = false;
            let next = block_on(BootData::load(&mut f, LAYOUT.otadata)).unwrap().next_slot();
            if off {
                assert!(
                    done.is_err() && (next == 1 || matches!(tear, Tear::Whole | Tear::AllButOne)),
                    "{cut} {tear:?}"
                );
                // And once more; unless the record is gone that it ever worked.
                let known = block_on(six().old(&mut f, &mut buf));
                assert!(known == Ok(None) || known == Ok(Some(old)) && next == 1, "{cut} {tear:?} {known:?}");
                let again = block_on(six().go_back(&mut f, &old, &mut buf));
                assert_eq!(again.is_ok(), known == Ok(Some(old)), "{cut} {tear:?}");
            } else {
                assert_eq!((done, left, next), (Ok(Done::Restart), 1, 0));
            }
            assert!(f.at(LAYOUT.slots[0]).starts_with(&image));
        }
    }
    // It is on trial like any other, and this one comes back if it is not well.
    let mut f = updated(&image);
    assert_eq!(block_on(six().go_back(&mut f, &old, &mut buf)), Ok(Done::Restart));
    assert!(matches!(block_on(hand_trial::begin(&mut f, LAYOUT.otadata, 0)), Ok(Begin::Trial { .. })));
    let five_runs = Device { stamp: five, running: 0, ..six() };
    assert_eq!(block_on(five_runs.old(&mut f, &mut buf)), Err(Error::State));
    for _ in 0..3 {
        _ = block_on(hand_trial::begin(&mut f, LAYOUT.otadata, 0));
    }
    assert_eq!(block_on(BootData::load(&mut f, LAYOUT.otadata)).unwrap().next_slot(), 1);
    // It has failed, so nobody is led there again.
    assert_eq!(block_on(six().old(&mut f, &mut buf)), Ok(None));
}

#[test]
fn nothing_to_go_back_to() {
    let five = Stamp { build: 5, interface: 3 << 16 };
    let good = whole_image("0.5.0", Some(five), 99);
    let mut buf = vec![0; SECTOR + 32];
    let mut old = |f: &mut Flash| block_on(six().old(f, &mut buf));
    assert!(old(&mut updated(&good)).unwrap().is_some());
    // Each byte of it counts, also those that say how long it is.
    for i in (0..40).chain((40..good.len()).step_by(97)).chain([good.len() - 1]) {
        let mut bad = good.clone();
        bad[i] ^= 0x40;
        assert_eq!(old(&mut updated(&bad)), Ok(None), "{i}");
    }
    // An update that was cut off has no beginning yet.
    let mut cut = good.clone();
    cut[..32].fill(0xFF);
    // A bench build, one that is no HandOS, and nothing at all.
    let bench = whole_image("0.5.0", Some(Stamp { build: 0, ..five }), 99);
    for image in [cut, bench, whole_image("0.5.0", None, 0), vec![0xFF; 64]] {
        assert_eq!(old(&mut updated(&image)), Ok(None));
    }
    // Never started, started once, failed twice: those did not work here.
    for state in [0, 1, 3, 4] {
        let mut f = updated(&good);
        f.put(LAYOUT.otadata, &record(1, state));
        assert_eq!(old(&mut f), Ok(None), "{state}");
    }
    let mut f = updated(&good);
    f.put(LAYOUT.otadata, &[0xFF; 32]);
    assert_eq!(old(&mut f), Ok(None));
}
