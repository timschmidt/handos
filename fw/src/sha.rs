//! The chip's own SHA-256, five times as fast as software.
//!
//! It keeps no state between two blocks, so its users only have to take
//! turns: whoever holds [`UNIT`] has it.
use embassy_sync::{blocking_mutex::raw::CriticalSectionRawMutex as Cs, mutex::Mutex};
use esp_hal::{peripherals::SHA, sha::Sha};
use hand_rns::stamp::Sha256;

pub struct Unit {
    /// Keeps it switched on.
    _on: Sha<'static>,
}

/// `None` until [`start`].
pub static UNIT: Mutex<Cs, Option<Unit>> = Mutex::new(None);

pub fn start(sha: SHA<'static>) {
    let on = Sha::new(sha);
    // SAFETY: 2 is SHA-256.
    SHA::regs().mode().write(|w| unsafe { w.bits(2) });
    if let Ok(mut u) = UNIT.try_lock() {
        *u = Some(Unit { _on: on });
    }
}

impl Sha256 for Unit {
    #[inline(always)]
    fn compress(&mut self, state: &mut [u32; 8], block: &[u8; 64]) {
        let r = SHA::regs();
        // SAFETY: plain numbers. The unit takes them in the byte order of
        // the message, and so does it with the state.
        unsafe {
            for (h, s) in r.h_mem_iter().zip(state.iter()) {
                h.write(|w| w.bits(s.swap_bytes()));
            }
            for (m, b) in r.m_mem_iter().zip(block.as_chunks::<4>().0) {
                m.write(|w| w.bits(u32::from_le_bytes(*b)));
            }
            r.continue_().write(|w| w.bits(1));
        }
        while r.busy().read().bits() != 0 {}
        for (s, h) in state.iter_mut().zip(r.h_mem_iter()) {
            *s = h.read().bits().swap_bytes();
        }
    }
}

const START: [u32; 8] =
    [0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab, 0x5be0_cd19];

/// The hash of whole blocks, in pieces, with others in between.
pub struct Long {
    state: [u32; 8],
    len: u64,
}

impl Long {
    pub fn new() -> Self {
        Self { state: START, len: 0 }
    }

    /// `blocks` in one go; 64 KB take the unit about 5 ms.
    pub fn add(&mut self, unit: &mut Unit, blocks: &[[u8; 64]]) {
        for b in blocks {
            unit.compress(&mut self.state, b);
        }
        self.len += 64 * blocks.len() as u64;
    }

    /// With the last bytes, fewer than a block.
    pub fn end(mut self, unit: &mut Unit, rest: &[u8]) -> [u8; 32] {
        let mut b = [[0; 64]; 2];
        let n = rest.len().min(63);
        b[0][..n].copy_from_slice(&rest[..n]);
        b[0][n] = 0x80;
        let bits = (8 * (self.len + n as u64)).to_be_bytes();
        let last = usize::from(n > 55);
        b[last][56..].copy_from_slice(&bits);
        for b in &b[..=last] {
            unit.compress(&mut self.state, b);
        }
        let mut out = [0; 32];
        for (o, s) in out.as_chunks_mut::<4>().0.iter_mut().zip(self.state) {
            *o = s.to_be_bytes();
        }
        out
    }
}
