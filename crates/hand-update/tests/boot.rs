//! The boot data against a model of Espressif's bootloader, written after
//! `bootloader_utility.c` of ESP-IDF 5.4 and not after this crate, with the
//! power cut at every change of the flash.

use embassy_futures::block_on;
use embedded_storage_async::nor_flash::{ErrorType, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash};
use hand_update::boot::{BOOT_DATA_LEN, BootData, RECORD_LEN, Start, State, Write};
use hand_update::{Ask, Device, Error, Header, Layout, PublicKey, ROOM, SECTOR, Secret, Slot, Stamp, Verified};
use sha2::{Digest, Sha256};
use std::sync::LazyLock;

const S: usize = SECTOR;
const OTADATA: u32 = S as u32;
const SLOTS: [Slot; 2] = [Slot { start: 4 * S as u32, len: S as u32 }, Slot { start: 5 * S as u32, len: S as u32 }];

#[derive(Debug)]
struct Cut;
impl NorFlashError for Cut {
    fn kind(&self) -> NorFlashErrorKind {
        NorFlashErrorKind::Other
    }
}

#[derive(Clone)]
struct Flash {
    data: Vec<u8>,
    /// Bytes that may still change before the power fails.
    left: usize,
}

impl Flash {
    fn new() -> Flash {
        Flash { data: vec![0xFF; 6 * S], left: usize::MAX }
    }
    /// How many of `n` bytes the change reaches.
    fn step(&mut self, n: usize) -> (usize, Result<(), Cut>) {
        let done = n.min(self.left);
        self.left -= done;
        (done, if done < n || self.left == 0 { Err(Cut) } else { Ok(()) })
    }
}
impl ErrorType for Flash {
    type Error = Cut;
}
impl ReadNorFlash for Flash {
    const READ_SIZE: usize = 4;
    async fn read(&mut self, at: u32, b: &mut [u8]) -> Result<(), Cut> {
        b.copy_from_slice(&self.data[at as usize..at as usize + b.len()]);
        if self.left == 0 { Err(Cut) } else { Ok(()) }
    }
    fn capacity(&self) -> usize {
        self.data.len()
    }
}
impl NorFlash for Flash {
    const WRITE_SIZE: usize = 32;
    const ERASE_SIZE: usize = S;
    async fn erase(&mut self, from: u32, to: u32) -> Result<(), Cut> {
        assert!(from >= OTADATA, "outside the test's partitions");
        let (n, r) = self.step((to - from) as usize);
        self.data[from as usize..from as usize + n].fill(0xFF);
        r
    }
    async fn write(&mut self, at: u32, b: &[u8]) -> Result<(), Cut> {
        let (n, r) = self.step(b.len());
        for (cell, v) in self.data[at as usize..].iter_mut().zip(&b[..n]) {
            *cell &= v;
        }
        r
    }
}

// -- the bootloader -----------------------------------------------------------

#[derive(Clone, Copy)]
struct Entry {
    seq: u32,
    state: u32,
    crc: u32,
    raw: [u8; 32],
}

/// `esp_rom_crc32_le(UINT32_MAX, …)`, a bit at a time from its definition.
fn rom_crc(b: &[u8]) -> u32 {
    let mut c = 0u32;
    for &v in b {
        c ^= u32::from(v);
        for _ in 0..8 {
            c = (c >> 1) ^ if c & 1 == 1 { 0xEDB8_8320 } else { 0 };
        }
    }
    !c
}

impl Entry {
    fn read(f: &Flash, i: usize) -> Entry {
        let raw: [u8; 32] = f.data[OTADATA as usize + i * S..][..32].try_into().unwrap();
        let w = |at: usize| u32::from_le_bytes(raw[at..at + 4].try_into().unwrap());
        Entry { seq: w(0), state: w(24), crc: w(28), raw }
    }
    fn invalid(&self) -> bool {
        self.seq == u32::MAX || self.state == 3 || self.state == 4
    }
    fn crc_ok(&self) -> bool {
        self.crc == rom_crc(&self.seq.to_le_bytes())
    }
    fn set_state(&mut self, s: u32) {
        self.state = s;
        self.raw[24..28].copy_from_slice(&s.to_le_bytes());
    }
}

struct Bootloader {
    rollback: bool,
    /// Slots whose image can be loaded.
    good: [bool; 2],
}

impl Bootloader {
    fn write(f: &mut Flash, i: usize, raw: &[u8; 32]) -> Result<(), Cut> {
        let at = OTADATA + (i * S) as u32;
        block_on(f.erase(at, at + S as u32))?;
        block_on(f.write(at, raw))
    }

    /// The slot it starts; `None` if nothing can be loaded. An error is a power
    /// cut while it writes.
    fn run(&self, f: &mut Flash) -> Result<Option<u32>, Cut> {
        let mut e = [Entry::read(f, 0), Entry::read(f, 1)];
        if self.rollback {
            for (i, e) in e.iter_mut().enumerate() {
                if e.state == 1 {
                    e.set_state(4);
                    Bootloader::write(f, i, &e.raw)?;
                }
            }
        }
        let (mut index, mut initial) = (-1i32, false);
        if e[0].invalid() && e[1].invalid() {
            index = 0;
            initial = e.iter().all(|e| e.seq == u32::MAX || !e.crc_ok());
        } else {
            let ok = [0, 1].map(|i| !e[i].invalid() && e[i].crc_ok());
            let active = match ok {
                [true, true] => Some(usize::from(e[1].seq > e[0].seq)),
                [true, false] => Some(0),
                [false, true] => Some(1),
                _ => None,
            };
            if let Some(a) = active {
                index = (e[a].seq.wrapping_sub(1) % 2) as i32;
                if self.rollback && e[a].state == 0 {
                    e[a].set_state(1);
                    let raw = e[a].raw;
                    Bootloader::write(f, a, &raw)?;
                }
            }
        }
        // Backwards from the chosen one, then forwards.
        let order = (0..=index).rev().chain(index + 1..2);
        let Some(got) = order.into_iter().find(|&i| self.good[i as usize]) else { return Ok(None) };
        if initial {
            let mut raw = [0xFF; 32];
            raw[..4].copy_from_slice(&(got as u32 + 1).to_le_bytes());
            raw[24..28].copy_from_slice(&2u32.to_le_bytes());
            raw[28..].copy_from_slice(&rom_crc(&(got as u32 + 1).to_le_bytes()).to_le_bytes());
            Bootloader::write(f, 0, &raw)?;
        }
        Ok(Some(got as u32))
    }
}

// -- the firmware -------------------------------------------------------------

/// Proof that the slot holds a good image, from another flash: the boot data
/// here do not look into the slots.
fn image(slot: usize) -> Verified {
    // Signing takes a while, and there are thousands of calls.
    static SIGNED: LazyLock<(Header, PublicKey)> = LazyLock::new(|| {
        let key = Secret::from_seed(&[42; Secret::SEED]);
        let h = Header::new(7, 1, "1.0", 100, Sha256::digest([7u8; 100]).into()).unwrap();
        (Header::open(&key.seal(&h.to_signed_bytes()), &[key.public()], 7).unwrap(), key.public())
    });
    let (data, (h, key)) = ([7u8; 100], *SIGNED);
    let mut f = Flash { data: vec![0xFF; 11 * S], left: usize::MAX };
    let mut buf = [0; S];
    let device = Device {
        board: 7,
        keys: &[key],
        stamp: Stamp { build: 0, interface: 0 },
        running: 1 - slot as u32,
        layout: Layout { otadata: OTADATA, slots: SLOTS, rune: Slot { start: 6 * S as u32, len: 5 * S as u32 } },
    };
    let plan = block_on(device.plan(&mut f, &h, None, Ask::Newer, &mut [0; ROOM])).unwrap();
    let mut i = block_on(device.installer(&mut f, &plan, &mut buf)).unwrap();
    block_on(i.write(&mut f, 0, &data)).unwrap();
    block_on(i.verify(&mut f)).unwrap().unwrap()
}

fn load(f: &mut Flash) -> BootData {
    let left = std::mem::replace(&mut f.left, usize::MAX);
    let b = block_on(BootData::load(f, OTADATA)).unwrap();
    f.left = left;
    b
}

fn store(f: &mut Flash, w: Write) -> Result<(), Error> {
    block_on(w.store(f, OTADATA))
}

/// The start of a firmware that follows the rules; `works` is its self-test.
/// `false` if it restarts at once.
fn firmware(f: &mut Flash, running: u32, works: bool) -> Result<bool, Error> {
    match load(f).start(running) {
        Start::Settled => {}
        Start::Trial(w) => {
            if let Some(w) = w {
                store(f, w)?;
            }
            let b = load(f);
            if works {
                if let Some(w) = b.confirm(running) {
                    store(f, w)?;
                }
            } else if let Ok(w) = b.reject(running) {
                store(f, w)?;
                return Ok(false);
            }
        }
        Start::GoBack(w) => {
            store(f, w)?;
            return Ok(false);
        }
        Start::Instead(w) => store(f, w)?,
    }
    Ok(true)
}

fn select(f: &mut Flash, slot: usize, running: u32) -> Result<(), Error> {
    for w in load(f).select(&image(slot), &SLOTS, running)?.into_iter().flatten() {
        store(f, w)?;
    }
    Ok(())
}

/// A flash on which slot `running` was started and is confirmed, after `n`
/// updates.
fn after(n: usize, b: &Bootloader) -> (Flash, u32) {
    let mut f = Flash::new();
    let mut running = b.run(&mut f).unwrap().unwrap();
    assert_eq!(running, 0);
    for _ in 0..n {
        let to = 1 - running;
        select(&mut f, to as usize, running).unwrap();
        running = b.run(&mut f).unwrap().unwrap();
        assert_eq!(running, to);
        assert!(firmware(&mut f, running, true).unwrap());
    }
    (f, running)
}

fn both() -> [Bootloader; 2] {
    [true, false].map(|rollback| Bootloader { rollback, good: [true; 2] })
}

#[test]
fn updates_take_turns() {
    for b in both() {
        for n in 0..5 {
            let (mut f, running) = after(n, &b);
            assert_eq!(running, n as u32 % 2);
            for _ in 0..3 {
                assert_eq!(b.run(&mut f).unwrap(), Some(running), "it stays");
                assert_eq!(load(&mut f).start(running), Start::Settled);
                assert_eq!(load(&mut f).next_slot(), running);
                assert_eq!(load(&mut f).failed_slot(), None);
            }
        }
    }
}

/// A new firmware that crashes, or says that it does not work: the old one is
/// back, says which failed, and can be updated again.
#[test]
fn a_bad_firmware_goes_back() {
    for b in both() {
        for n in 0..4 {
            for says_so in [false, true] {
                let (mut f, old) = after(n, &b);
                let new = 1 - old;
                select(&mut f, new as usize, old).unwrap();
                assert_eq!(b.run(&mut f).unwrap(), Some(new));
                if says_so {
                    assert!(!firmware(&mut f, new, false).unwrap(), "it restarts");
                } else if let Start::Trial(Some(w)) = load(&mut f).start(new) {
                    // It crashes after its first act.
                    store(&mut f, w).unwrap();
                }
                let mut now = b.run(&mut f).unwrap().unwrap();
                if now == new {
                    assert!(!b.rollback && !says_so, "only a bootloader that does not watch starts it again");
                    assert!(!firmware(&mut f, new, true).unwrap(), "the firmware goes back by itself");
                    now = b.run(&mut f).unwrap().unwrap();
                }
                assert_eq!(now, old);
                assert_eq!(load(&mut f).start(old), Start::Settled);
                assert_eq!(load(&mut f).failed_slot(), Some(new));
                // And the next update works.
                select(&mut f, new as usize, old).unwrap();
                assert_eq!(b.run(&mut f).unwrap(), Some(new));
                assert!(firmware(&mut f, new, true).unwrap());
                assert_eq!(b.run(&mut f).unwrap(), Some(new));
                assert_eq!(load(&mut f).failed_slot(), None);
            }
        }
    }
}

/// The power fails after every single byte that an update changes in the boot
/// data, whoever writes it. Afterwards one of the two firmwares starts, never
/// one that failed its test, and it stays.
#[test]
fn power_cut_at_every_byte() {
    let mut cuts = 0;
    for b in both() {
        for n in 0..3 {
            for works in [true, false] {
                let (start, old) = after(n, &b);
                let new = 1 - old;
                let update = |f: &mut Flash| -> Result<(), ()> {
                    select(f, new as usize, old).map_err(|_| ())?;
                    for _ in 0..4 {
                        let now = b.run(f).map_err(|_| ())?.expect("something starts");
                        // The old firmware always works.
                        if firmware(f, now, works || now == old).map_err(|_| ())? {
                            break;
                        }
                    }
                    Ok(())
                };
                let mut whole = start.clone();
                let much = 1 << 30;
                whole.left = much;
                update(&mut whole).unwrap();
                let all = much - whole.left;
                assert!(all >= 2 * (S + RECORD_LEN));
                // Within an erased sector only the record matters.
                for left in (1..=all).filter(|l| l % (S + RECORD_LEN) <= RECORD_LEN || l % (S + RECORD_LEN) >= S - 1) {
                    let mut f = start.clone();
                    f.left = left;
                    let _ = update(&mut f);
                    f.left = usize::MAX;
                    cuts += 1;
                    let mut last = None;
                    for _ in 0..5 {
                        let now = b.run(&mut f).unwrap().expect("something starts");
                        let stays = firmware(&mut f, now, works || now == old).unwrap();
                        last = stays.then_some(now);
                    }
                    let last = last.expect("it settles");
                    assert!(works || last == old, "cut {left}: the bad firmware stayed");
                    assert_eq!(load(&mut f).start(last), Start::Settled, "cut {left}");
                    // It can still be updated.
                    select(&mut f, 1 - last as usize, last).unwrap();
                    assert_eq!(b.run(&mut f).unwrap(), Some(1 - last));
                }
            }
        }
    }
    assert!(cuts > 1000, "{cuts}");
}

/// The image in the chosen slot does not load: the bootloader takes the other,
/// and the boot data follows.
#[test]
fn an_image_that_does_not_load() {
    for mut b in both() {
        let (mut f, old) = after(1, &b);
        assert_eq!(old, 1);
        select(&mut f, 0, old).unwrap();
        b.good[0] = false;
        assert_eq!(b.run(&mut f).unwrap(), Some(old));
        assert!(matches!(load(&mut f).start(old), Start::Instead(_)));
        assert!(firmware(&mut f, old, true).unwrap());
        assert_eq!(load(&mut f).start(old), Start::Settled);
        assert_eq!(b.run(&mut f).unwrap(), Some(old));
    }
}

/// Running from the second slot without any record, as after flashing by hand:
/// the running firmware gets a record first, so that there is a way back.
#[test]
fn no_record_yet() {
    for b in both() {
        let mut f = Flash::new();
        assert_eq!(load(&mut f).start(1), Start::Settled);
        assert_eq!(load(&mut f).confirm(1), None);
        assert_eq!(load(&mut f).reject(1), Err(Error::State));
        select(&mut f, 0, 1).unwrap();
        assert_eq!(b.run(&mut f).unwrap(), Some(0));
        assert!(!firmware(&mut f, 0, false).unwrap());
        assert_eq!(b.run(&mut f).unwrap(), Some(1));
    }
}

#[test]
fn what_is_refused() {
    let (mut f, running) = after(1, &both()[0]);
    let b = load(&mut f);
    assert_eq!(b.select(&image(1), &SLOTS, 1), Err(Error::Setup), "never over the running one");
    assert_eq!(b.select(&image(0), &SLOTS, 7), Err(Error::Setup));
    let elsewhere = [SLOTS[1], Slot { start: 0, len: 9 }];
    assert_eq!(b.select(&image(0), &elsewhere, 1), Err(Error::Setup), "not a slot of the table");
    // Not confirmed: it cannot be what one goes back to.
    select(&mut f, 0, running).unwrap();
    both()[0].run(&mut f).unwrap();
    assert_eq!(load(&mut f).select(&image(1), &SLOTS, 0), Err(Error::State));
    // A partition that does not fit.
    let w = load(&mut f).confirm(0).unwrap();
    for at in [1, f.data.len() as u32 - BOOT_DATA_LEN + S as u32, u32::MAX - 4095] {
        assert_eq!(block_on(w.store(&mut f, at)), Err(Error::Setup));
    }
}

/// Any bytes at all: no panic, and the same slot as the bootloader takes.
#[test]
fn any_records() {
    let mut r = 0x1234_5678_9ABC_DEF1u64;
    let mut next = || {
        r ^= r << 13;
        r ^= r >> 7;
        r ^= r << 17;
        r as u32
    };
    for _ in 0..200_000 {
        let mut b = [[0u8; 32]; 2];
        for b in &mut b {
            let seq = [0, 1, 2, 3, next(), u32::MAX - 1, u32::MAX][next() as usize % 7];
            let state = [0, 1, 2, 3, 4, u32::MAX, next()][next() as usize % 7];
            let crc = if next() % 5 == 0 { next() } else { rom_crc(&seq.to_le_bytes()) };
            b[..4].copy_from_slice(&seq.to_le_bytes());
            b[24..28].copy_from_slice(&state.to_le_bytes());
            b[28..].copy_from_slice(&crc.to_le_bytes());
        }
        let data = BootData::parse(&b[0], &b[1]);
        let mut f = Flash::new();
        for (i, b) in b.iter().enumerate() {
            f.data[OTADATA as usize + i * S..][..32].copy_from_slice(b);
        }
        let plain = Bootloader { rollback: false, good: [true; 2] };
        assert_eq!(plain.run(&mut f).unwrap(), Some(data.next_slot()), "{b:?}");
        for running in 0..2 {
            let _ = (data.start(running), data.confirm(running), data.reject(running), data.failed_slot());
        }
    }
    assert_eq!(State::Pending as u32, 1);
}
