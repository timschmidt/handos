//! From a PIN or passphrase to a key: Argon2id, version 1.3 (RFC 9106), one lane.
//!
//! **Time on the device:** measured, 1.02 s for [`Cost::UNLOCK`], on an
//! ESP32-S3 at 240 MHz with the memory in quad PSRAM. See `FORMAT.md`.
//!
//! **Before changing anything here: a fault of the Xtensa compiler.** Locals
//! aligned to more than 16 bytes make it read arguments from the wrong place.
//! `argon2` aligns [`Block`] to 64 and crashed on the device, so `fw/` patches
//! it to 16 (`fw/vendor/argon2/src/block.rs`). A new version of the crate, or
//! another program for the device, needs that patch again. Then run `vault` of
//! `fw/src/measure.rs`, which checks the example of RFC 9106 on the chip.

use crate::Error;
use crate::secret::{DEEP, Secret, scrub};
use argon2::{Algorithm, Argon2, Block, Params, Version};
use zeroize::Zeroize;

/// Work per try. Stored with what it protects, so a later version may ask for more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cost {
    /// Memory in KiB, which is also the number of [`Block`]s needed.
    pub kib: u32,
    pub passes: u32,
}

impl Cost {
    /// For the lock: the memory that the plan leaves free, and as many passes
    /// as fit into a second.
    pub const UNLOCK: Cost = Cost { kib: 2048, passes: 2 };
    /// For files that leave the device. Same memory, three times the passes.
    pub const EXPORT: Cost = Cost { kib: 2048, passes: 6 };

    /// Bounds for what is read back: damage must not make the device hang.
    pub fn is_sane(&self) -> bool {
        (8..=1 << 20).contains(&self.kib) && self.passes >= 1 && u64::from(self.kib) * u64::from(self.passes) <= 1 << 22
    }
}

/// `device` is mixed in if it is not empty. The memory is wiped afterwards.
pub(crate) fn derive(
    code: &[u8],
    salt: &[u8; 16],
    device: &[u8],
    cost: Cost,
    memory: &mut [Block],
    out: &mut Secret<64>,
) -> Result<(), Error> {
    if !cost.is_sane() {
        return Err(Error::Malformed);
    }
    let memory = memory.get_mut(..cost.kib as usize).ok_or(Error::Memory)?;
    let done = argon2id(code, salt, device, cost, memory, out);
    // The last block leads straight to the key.
    memory.iter_mut().for_each(|b| b.zeroize());
    scrub::<DEEP>();
    done
}

/// The crate leaves the key in its own part of the stack; hence the scrubbing.
#[inline(never)]
fn argon2id(
    code: &[u8],
    salt: &[u8; 16],
    device: &[u8],
    cost: Cost,
    memory: &mut [Block],
    out: &mut Secret<64>,
) -> Result<(), Error> {
    let params = Params::new(cost.kib, cost.passes, 1, Some(64)).map_err(|_| Error::Malformed)?;
    let argon =
        Argon2::new_with_secret(device, Algorithm::Argon2id, Version::V0x13, params).map_err(|_| Error::Length)?;
    argon.hash_password_into_with_memory(code, salt, &mut out.0, memory).map_err(|_| Error::Memory)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::hex;

    fn key(code: &[u8], salt: &[u8; 16], device: &[u8], kib: u32, passes: u32) -> [u8; 64] {
        let mut memory = vec![Block::new(); kib as usize];
        let mut out = Secret::new();
        derive(code, salt, device, Cost { kib, passes }, &mut memory, &mut out).unwrap();
        assert!(memory.iter().all(|b| b.as_ref().iter().all(|w| *w == 0)), "memory not wiped");
        out.0
    }

    /// RFC 9106, section 5.3. It uses four lanes and associated data, which
    /// `derive` does not, so this checks the crate and not the wrapper.
    #[test]
    fn rfc_9106() {
        let params = argon2::ParamsBuilder::new()
            .m_cost(32)
            .t_cost(3)
            .p_cost(4)
            .data(argon2::AssociatedData::new(&[4; 12]).unwrap())
            .build()
            .unwrap();
        let a = Argon2::new_with_secret(&[3; 8], Algorithm::Argon2id, Version::V0x13, params).unwrap();
        let mut out = [0; 32];
        a.hash_password_into_with_memory(&[1; 32], &[2; 16], &mut out, &mut [Block::new(); 32][..]).unwrap();
        assert_eq!(out[..], hex("0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659"));
    }

    /// From the reference implementation in C, through argon2-cffi (tests/data/make.py).
    #[test]
    fn reference_implementation() {
        for line in include_str!("../tests/data/argon2.txt").lines() {
            let f: Vec<&str> = line.split(' ').collect();
            let (kib, passes) = (f[0].parse().unwrap(), f[1].parse().unwrap());
            assert_eq!(key(&hex(f[2]), &hex(f[3]).try_into().unwrap(), b"", kib, passes)[..], hex(f[4]), "{line}");
        }
    }

    #[test]
    fn every_input_counts() {
        let base = key(b"1234", &[1; 16], b"", 64, 2);
        assert_ne!(base, key(b"1235", &[1; 16], b"", 64, 2));
        assert_ne!(base, key(b"1234", &[2; 16], b"", 64, 2));
        assert_ne!(base, key(b"1234", &[1; 16], b"x", 64, 2));
        assert_ne!(base, key(b"1234", &[1; 16], b"", 65, 2));
        assert_ne!(base, key(b"1234", &[1; 16], b"", 64, 3));
    }

    #[test]
    fn senseless_costs_are_refused() {
        let mut out = Secret::new();
        let mut memory = vec![Block::new(); 64];
        let mut go = |kib, passes| derive(b"1234", &[0; 16], b"", Cost { kib, passes }, &mut memory, &mut out);
        assert_eq!(go(65, 1), Err(Error::Memory));
        for (kib, passes) in [(0, 1), (7, 1), (64, 0), (64, u32::MAX), (u32::MAX, 1), (u32::MAX, u32::MAX)] {
            assert_eq!(go(kib, passes), Err(Error::Malformed));
        }
    }
}
