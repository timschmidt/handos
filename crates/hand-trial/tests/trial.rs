//! Against a model of the boot loader, written after `bootloader_utility.c`
//! and `bootloader_common_loader.c` of ESP-IDF 5.5.1 without rollback.
use embassy_futures::block_on;
use embedded_storage_async::nor_flash::{
    ErrorType, MultiwriteNorFlash, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash,
};
use hand_trial::{Begin, TRIES, begin, healthy, pardon};
use hand_update::Error;

const S: usize = 4096;
const AT: u32 = S as u32;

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
    erased: u32,
}

impl Flash {
    fn step(&mut self, n: usize) -> (usize, Result<(), Cut>) {
        let done = n.min(self.left);
        self.left -= done;
        (done, if done < n { Err(Cut) } else { Ok(()) })
    }
}
impl ErrorType for Flash {
    type Error = Cut;
}
impl ReadNorFlash for Flash {
    const READ_SIZE: usize = 1;
    async fn read(&mut self, at: u32, b: &mut [u8]) -> Result<(), Cut> {
        b.copy_from_slice(&self.data[at as usize..][..b.len()]);
        Ok(())
    }
    fn capacity(&self) -> usize {
        self.data.len()
    }
}
impl NorFlash for Flash {
    const WRITE_SIZE: usize = 4;
    const ERASE_SIZE: usize = S;
    async fn erase(&mut self, from: u32, to: u32) -> Result<(), Cut> {
        assert!(from >= AT && to <= AT + 2 * S as u32, "outside the boot data");
        self.erased += 1;
        let (n, r) = self.step((to - from) as usize);
        self.data[from as usize..][..n].fill(0xFF);
        r
    }
    async fn write(&mut self, at: u32, b: &[u8]) -> Result<(), Cut> {
        assert!(at >= AT && at as usize + b.len() <= AT as usize + 2 * S, "outside the boot data");
        let (n, r) = self.step(b.len());
        self.data[at as usize..].iter_mut().zip(&b[..n]).for_each(|(cell, v)| *cell &= v);
        r
    }
}
impl MultiwriteNorFlash for Flash {}

/// `esp_rom_crc32_le(UINT32_MAX, …)` from its definition.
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

/// As tools/install.py leaves it: the old firmware in slot 0 is good, the new
/// one in slot 1 was never started.
fn installed() -> Flash {
    let mut f = Flash { data: vec![0xFF; 4 * S], left: usize::MAX, erased: 0 };
    f.data[S..S + 32].copy_from_slice(&record(1, 2));
    f.data[2 * S..2 * S + 32].copy_from_slice(&record(2, 0));
    f
}

/// The slot that the boot loader starts.
fn boot(f: &Flash) -> u32 {
    let word = |at: usize| u32::from_le_bytes(f.data[at..at + 4].try_into().unwrap());
    let seq = |i: usize| {
        let at = S * (1 + i);
        let (seq, state) = (word(at), word(at + 24));
        (seq != u32::MAX && state != 3 && state != 4 && word(at + 28) == crc(&seq.to_le_bytes())).then_some(seq)
    };
    // No record is good: "trying OTA 0".
    seq(0).max(seq(1)).map_or(0, |s| s.wrapping_sub(1) % 2)
}

#[test]
fn a_firmware_that_never_gets_well_is_left_after_three_starts() {
    let mut f = installed();
    for start in 1..=TRIES {
        assert_eq!(boot(&f), 1);
        assert_eq!(block_on(begin(&mut f, AT, 1)), Ok(Begin::Trial { start }));
    }
    assert_eq!(f.erased, 0, "counting must not erase");
    assert_eq!(boot(&f), 1);
    assert_eq!(block_on(begin(&mut f, AT, 1)), Ok(Begin::WentBack));
    for _ in 0..5 {
        assert_eq!(boot(&f), 0);
        let before = f.data.clone();
        assert_eq!(block_on(begin(&mut f, AT, 0)), Ok(Begin::Settled));
        assert_eq!(f.data, before);
    }
}

#[test]
fn a_healthy_firmware_stays() {
    for failed in 0..TRIES {
        let mut f = installed();
        for start in 1..=failed + 1 {
            assert_eq!(block_on(begin(&mut f, AT, 1)), Ok(Begin::Trial { start }));
        }
        assert_eq!(block_on(healthy(&mut f, AT, 1)), Ok(true));
        assert_eq!(block_on(healthy(&mut f, AT, 1)), Ok(false));
        for _ in 0..10 {
            assert_eq!(boot(&f), 1);
            assert_eq!(block_on(begin(&mut f, AT, 1)), Ok(Begin::Settled));
        }
    }
}

#[test]
fn wanted_restarts_do_not_count() {
    let mut f = installed();
    for _ in 0..10 {
        assert_eq!(boot(&f), 1);
        assert_eq!(block_on(begin(&mut f, AT, 1)), Ok(Begin::Trial { start: 1 }));
        assert_eq!(block_on(begin(&mut f, AT, 1)), Ok(Begin::Trial { start: 2 }));
        block_on(pardon(&mut f, AT, 1)).unwrap();
    }
    // Still on trial, not confirmed.
    for start in 1..=TRIES {
        assert_eq!(block_on(begin(&mut f, AT, 1)), Ok(Begin::Trial { start }));
    }
    assert_eq!(block_on(begin(&mut f, AT, 1)), Ok(Begin::WentBack));
    assert_eq!(boot(&f), 0);
}

#[test]
fn a_settled_firmware_is_left_alone() {
    let mut f = installed();
    // The boot loader took slot 0, because the image in slot 1 does not load.
    let before = f.data.clone();
    assert_eq!(block_on(begin(&mut f, AT, 0)), Ok(Begin::Settled));
    assert_eq!(block_on(healthy(&mut f, AT, 0)), Ok(false));
    block_on(pardon(&mut f, AT, 0)).unwrap();
    assert_eq!(f.data, before);
    // Empty boot data, as after flashing without it.
    f.data.fill(0xFF);
    assert_eq!(block_on(begin(&mut f, AT, 0)), Ok(Begin::Settled));
    assert!(f.data.iter().all(|b| *b == 0xFF));
}

#[test]
fn without_another_firmware_it_goes_on() {
    let mut f = installed();
    f.data[S..2 * S].fill(0xFF);
    for start in 1..=TRIES {
        assert_eq!(block_on(begin(&mut f, AT, 1)), Ok(Begin::Trial { start }));
    }
    for _ in 0..3 {
        assert_eq!(block_on(begin(&mut f, AT, 1)), Ok(Begin::NoWayBack));
        assert_eq!(boot(&f), 1);
    }
}

/// Wherever the power fails, a firmware starts, and a bad one is still left
/// in the end.
#[test]
fn no_power_failure_does_harm() {
    type Change = fn(&mut Flash) -> Result<(), Error>;
    let changes: [Change; 3] = [
        |f| block_on(begin(f, AT, 1)).map(drop),
        |f| block_on(healthy(f, AT, 1)).map(drop),
        |f| block_on(pardon(f, AT, 1)),
    ];
    for change in changes {
        for tried in 0..=TRIES {
            let mut start = installed();
            for _ in 0..tried {
                let _ = block_on(begin(&mut start, AT, 1));
            }
            let mut whole = start.clone();
            change(&mut whole).unwrap();
            for left in 0..S + 40 {
                let mut f = Flash { left, ..start.clone() };
                let _ = change(&mut f);
                f.left = usize::MAX;
                let mut starts = 0;
                while boot(&f) == 1 && block_on(begin(&mut f, AT, 1)) != Ok(Begin::Settled) {
                    starts += 1;
                    assert!(starts <= TRIES + 1, "never left: tried {tried}, cut after {left}");
                }
            }
        }
    }
}

#[test]
fn any_content_is_survived() {
    let mut x = 1u32;
    for round in 0..2000 {
        let mut f = installed();
        for i in 0..2 * S {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            if x % 97 < round % 97 {
                f.data[S + i] = (x >> 8) as u8;
            }
        }
        for running in [0, 1, 2, u32::MAX] {
            let _ = block_on(begin(&mut f, AT, running));
            let _ = block_on(pardon(&mut f, AT, running));
            let _ = block_on(healthy(&mut f, AT, running));
        }
    }
}
