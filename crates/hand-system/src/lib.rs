//! `hand-system`: what stands behind the screens of `hand-apps`.
//!
//! Each module puts one of the working crates behind the service traits.
//! Nothing here allocates; every part gets its memory from outside, in types
//! that can live in PSRAM, and says how much that is:
//!
//! | Part | Large, for PSRAM | Small |
//! |---|---|---|
//! | [`organiser`] | `Full` 1316 KB | |
//! | [`map`] | `Shelf` 81 KB, `Pictures` 200 KB, `Easel` 64 KB, `Painter` 3 KB | `Map` 13 KB |
//! | [`remote`] | `Paper` 110 KB | `Remote` 25 KB |
//! | [`fetch`] | `Line` 73 KB, and 1.7 MB while an area is cut out | `Downloads` 7 KB |
//! | [`ssh`] | `Buffers` 21 KB for each session | `Line` 10 KB for each |
//! | [`far`] | `Line` 6 KB | in `Remote` |
//! | [`post`] | `Buffers` 63 KB, `Line` 16 KB | |
//! | [`vpn`] | `Line` 1 KB; `tunnel::Room` 11 KB, `Pipe` 6 KB, `Frame` 2 KB | |
//! | [`wire`] | `Wire` 6 KB, `sockets::Buffers` 6 KB | |
//! | [`keeper`] | `Safe` 177 KB, and 2 MB while a code is checked | `Keeper` 2 KB |
//! | [`dictaphone`] | `Takes` 77 KB, `Tape` 2 KB and 70 KB of the player's | `Dictaphone` 1 KB |
//! | [`folder`] | `Rows` 171 KB | `Folder` 4 KB |
//! | [`gallery`] | `Roll` 88 KB, and 462 KB while a picture is made | `Gallery` 1 KB |
//! | [`reader`] | `Desk` 61 KB | `Reader` 1 KB |
//! | [`rune`] | `Memory` 506 KB, `Desk` 216 KB | |
//! | [`nets`] | `Line` 3 KB | `Nets` 4 KB |
//! | [`keyboards`] | `Line` 3 KB | `Keyboards` 2 KB |
//! | [`games`] | `hand_games::Shelf` 5 KB | |
//! | [`sync`] | `Memory` 35 KB | `Shared` 1 KB |
//! | [`port`] | `Port` 2 KB | |
//! | [`put`] | `Memory` 7 KB | |
//! | [`backup`] | `Line` 6 KB, `Memory` 14 KB, or in place of it `Room` over what an update has | `Backups` 1 KB |
//! | [`exchange`] | `Memory` 484 KB, while records come from the card or go there | 1 KB |
//! | [`talk`] | `Letters` 169 KB, 204 KB with `cellular`, `Bag` 156 KB | `Talk` 20 KB |
//! | `cell` | `Work` 7 KB, `Line` 9 KB | `Handset` 1 KB |
//! | [`bare`], [`motion`] | | `Bare` 4 KB |
//!
//! [`Bare`] is for what no part does yet: it has nothing and says so. The
//! invented data of `hand_apps::fake` never belongs on a device.
//!
//! Fill the large ones where they stay, as with `StaticCell::init_with`: an
//! optimised build then needs no stack for it. As the first value of a
//! `static` they would all be part of the firmware's image, since an empty
//! `Option` is not all zeros.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

#[cfg(feature = "mesh-sends")]
pub mod air;
pub mod backup;
pub mod bare;
pub mod care;
mod carry;
#[cfg(feature = "cellular")]
pub mod cell;
pub mod clock;
mod clocks;
pub mod dictaphone;
pub mod doze;
pub mod drain;
pub mod drift;
pub mod exchange;
mod export;
pub mod far;
pub mod fetch;
pub mod folder;
pub mod gallery;
pub mod games;
pub mod hosts;
pub mod incoming;
mod inside;
pub mod joined;
pub mod keeper;
pub mod kept;
pub mod keyboards;
pub mod lend;
pub mod listing;
pub mod map;
pub mod motion;
pub mod nets;
#[cfg(feature = "stack")]
pub mod online;
pub mod organiser;
mod outgoing;
pub mod part;
pub mod pieces;
mod png;
pub mod port;
pub mod post;
mod proof;
pub mod put;
pub mod queue;
pub mod reader;
mod real;
pub mod remote;
pub mod rune;
pub mod saver;
pub mod sealing;
mod sheet;
mod snippets;
#[cfg(feature = "stack")]
pub mod sockets;
pub mod ssh;
mod stock;
pub mod sync;
pub mod talk;
pub mod tiles;
pub mod tongue;
mod trip;
#[cfg(feature = "stack")]
pub mod tunnel;
pub mod updates;
pub mod vpn;
mod walks;
pub mod wall;
pub mod waste;
pub mod wire;

pub use bare::Bare;
pub use joined::{Joined, Music};
pub use trip::Recorder;

use core::future::Future;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use embedded_storage_async::nor_flash::ReadNorFlash;
use hand_pim::store::{SECTOR, USABLE};

/// What a piece of waiting work has led to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Work {
    /// There is nothing to do.
    Idle,
    /// There may be more: call again soon.
    More,
    /// The same, and the screen may show something else now
    /// ([`Notice::Changed`](hand_apps::Notice::Changed)).
    Changed,
}

/// Whether a partition of a record store holds nothing, as on a new device:
/// only then may it be formatted without asking. `buf` is scratch of any
/// length.
///
/// One empty sector says little: in a store that is in use the first one can
/// be erased when the power goes. So this looks at all of them; a store in use
/// is known from the first one that holds something. The heads of the sectors
/// do not count: after a power cut while formatting, one is all there is.
///
/// # Errors
/// Those of the flash.
pub fn blank<F: ReadNorFlash>(flash: &mut F, buf: &mut [u8]) -> Result<bool, F::Error> {
    // `USABLE` bytes behind the head of each sector are for records.
    const HEAD: usize = SECTOR - USABLE;
    // Whole words, as the chip reads them.
    let words = buf.len() / 4 * 4;
    let Some(buf) = buf.get_mut(..words).filter(|b| !b.is_empty()) else { return Ok(false) };
    for sector in (0..flash.capacity()).step_by(SECTOR) {
        let mut at = sector + HEAD;
        while at < sector + SECTOR {
            let len = (sector + SECTOR - at).min(buf.len());
            let part = &mut buf[..len];
            finish(flash.read(at as u32, part))?;
            if part.iter().any(|b| *b != 0xff) {
                return Ok(false);
            }
            at += len;
        }
    }
    Ok(true)
}

/// Runs a future of the record store to its end.
///
/// A screen asks for a row and wants it now. The chip's own flash answers
/// without the help of other tasks, so waiting here is right. A flash whose
/// driver needs other tasks to go on must not be used with this crate.
pub fn finish<T>(f: impl Future<Output = T>) -> T {
    let mut f = pin!(f);
    loop {
        if let Poll::Ready(t) = f.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            return t;
        }
        core::hint::spin_loop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use embedded_storage_async::nor_flash::{ErrorType, NorFlash};
    use hand_pim::record::Kind;
    use hand_pim::store::{Arena, Class, Env, Store, Work};
    use std::cell::RefCell;

    /// As the chip's: it clears bits, and erases 4 KB.
    #[derive(Clone)]
    struct Chip(std::rc::Rc<RefCell<Vec<u8>>>);

    impl ErrorType for Chip {
        type Error = core::convert::Infallible;
    }
    impl ReadNorFlash for Chip {
        const READ_SIZE: usize = 4;
        async fn read(&mut self, at: u32, out: &mut [u8]) -> Result<(), Self::Error> {
            out.copy_from_slice(&self.0.borrow()[at as usize..][..out.len()]);
            Ok(())
        }
        fn capacity(&self) -> usize {
            self.0.borrow().len()
        }
    }
    impl NorFlash for Chip {
        const WRITE_SIZE: usize = 4;
        const ERASE_SIZE: usize = 4096;
        async fn erase(&mut self, from: u32, to: u32) -> Result<(), Self::Error> {
            self.0.borrow_mut()[from as usize..to as usize].fill(0xff);
            Ok(())
        }
        async fn write(&mut self, at: u32, b: &[u8]) -> Result<(), Self::Error> {
            self.0.borrow_mut()[at as usize..].iter_mut().zip(b).for_each(|(to, b)| *to &= b);
            Ok(())
        }
    }
    impl embedded_storage_async::nor_flash::MultiwriteNorFlash for Chip {}

    struct Now;
    impl Env for Now {
        fn now(&mut self) -> u32 {
            1
        }
        fn random(&mut self, out: &mut [u8]) {
            out.fill(1);
        }
    }

    #[test]
    fn only_a_new_partition_is_blank() {
        let mut chip = Chip(std::rc::Rc::new(RefCell::new(vec![0xff; 16 * 4096])));
        let is_blank = |chip: &mut Chip| blank(chip, &mut [0; 64]).unwrap();
        assert!(is_blank(&mut chip) && !blank(&mut chip, &mut []).unwrap());
        finish(Store::format(&mut chip, &mut Box::new(Work::NEW))).unwrap();
        let mut arena = Box::new(Arena::<200, 300, 16, 0>::new());
        let (mut store, _) = finish(Store::mount(chip.clone(), arena.memory(), 1)).unwrap();
        for _ in 0..20 {
            finish(store.add(Class::new(Kind::NOTE), &[7; 900], &mut Now)).unwrap();
        }
        assert!(!is_blank(&mut chip));
        // The first sector was collected, and the power went after its erase,
        // or after its head was written.
        for head in [0xff, 0x55] {
            chip.0.borrow_mut()[..4096].fill(0xff);
            chip.0.borrow_mut()[..20].fill(head);
            assert!(!is_blank(&mut chip));
        }
        // The power went while a new one was being formatted.
        chip.0.borrow_mut().fill(0xff);
        chip.0.borrow_mut()[..12].fill(0x55);
        assert!(is_blank(&mut chip));
    }
}
