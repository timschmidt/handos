//! The picture on the lock page, in flash: it is there without a card, and it
//! takes no memory.
//!
//! Two places of two sectors each. A new one is written into the free place, its
//! first bytes last, and only then the other one is erased: after a power cut
//! there is the old one or the new one, and nothing half made. It is not sealed,
//! as everybody can read it on the locked device anyway.

use crate::finish;
use core::cell::RefCell;
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services::LOCK_PICTURE;
use hand_image::thumb::crc32;

const SECTOR: u32 = hand_settings::SECTOR;
const PLACE: u32 = 2 * SECTOR;
/// Bytes of flash.
pub const SIZE: usize = 2 * PLACE as usize;

const ROW: usize = LOCK_PICTURE.0 as usize / 8;
const ROWS: usize = LOCK_PICTURE.1 as usize;
/// Rows that are written and checked at once.
const SOME: usize = 4;
/// What it begins with: this, and the sum of its pixels.
const HEAD: usize = 8;
const MAGIC: [u8; 4] = *b"HWL1";
const _: () = assert!(HEAD + ROW * ROWS <= PLACE as usize && ROWS.is_multiple_of(SOME));

/// See the [module's](self) description.
pub struct Wall<F> {
    /// Reading it changes nothing that anybody could see.
    flash: RefCell<Option<F>>,
    /// Where the picture lies.
    at: Option<u32>,
}

impl<F: NorFlash> Wall<F> {
    /// Without flash, until [`Wall::open`]: then there is none, and none can be
    /// kept.
    pub(crate) const fn new() -> Self {
        Self { flash: RefCell::new(None), at: None }
    }

    /// Takes its flash, and finds the picture in there.
    pub(crate) fn open(&mut self, mut flash: F) {
        const { assert!(F::WRITE_SIZE <= 4 && F::ERASE_SIZE <= SECTOR as usize) };
        self.at = [0, PLACE].into_iter().find(|at| is_whole(&mut flash, *at));
        *self.flash.get_mut() = Some(flash);
    }

    pub(crate) fn is_there(&self) -> bool {
        self.at.is_some()
    }

    pub(crate) fn row(&self, y: i32) -> [u32; 8] {
        let mut out = [0; 8];
        let mut bytes = [0; ROW];
        if let (Some(at), Ok(y @ 0..ROWS), Some(f)) = (self.at, usize::try_from(y), self.flash.borrow_mut().as_mut())
            && finish(f.read(at + (HEAD + y * ROW) as u32, &mut bytes)).is_ok()
        {
            for (i, b) in bytes.iter().enumerate() {
                out[i / 4] |= u32::from(*b) << (24 - i % 4 * 8);
            }
        }
        out
    }

    /// True if it is kept.
    pub(crate) fn set(&mut self, row: impl Fn(i32) -> [u32; 8]) -> bool {
        let to = if self.at == Some(0) { PLACE } else { 0 };
        let Some(f) = self.flash.get_mut() else { return false };
        let done = write(f, to, row).is_ok() && is_whole(f, to);
        if !done {
            return false;
        }
        // Nothing of the last one stays in the flash.
        if let Some(old) = self.at.replace(to) {
            _ = finish(f.erase(old, old + PLACE));
        }
        true
    }

    pub(crate) fn clear(&mut self) {
        if let Some(f) = self.flash.get_mut() {
            _ = finish(f.erase(0, SIZE as u32));
        }
        self.at = None;
    }
}

fn write<F: NorFlash>(f: &mut F, to: u32, row: impl Fn(i32) -> [u32; 8]) -> Result<(), F::Error> {
    finish(f.erase(to, to + PLACE))?;
    let mut sum = 0;
    let mut some = [0; ROW * SOME];
    for y in 0..ROWS {
        let words = row(y as i32);
        for (i, b) in some[y % SOME * ROW..][..ROW].iter_mut().enumerate() {
            *b = (words[i / 4] >> (24 - i % 4 * 8)) as u8;
        }
        if y % SOME == SOME - 1 {
            sum = crc32(sum, &some);
            finish(f.write(to + (HEAD + (y + 1 - SOME) * ROW) as u32, &some))?;
        }
    }
    let mut head = [0; HEAD];
    head[..4].copy_from_slice(&MAGIC);
    head[4..].copy_from_slice(&sum.to_le_bytes());
    finish(f.write(to, &head))
}

fn is_whole<F: NorFlash>(f: &mut F, at: u32) -> bool {
    let mut head = [0; HEAD];
    if finish(f.read(at, &mut head)).is_err() || head[..4] != MAGIC {
        return false;
    }
    let (mut sum, mut some) = (0, [0; ROW * SOME]);
    for y in (0..ROWS).step_by(SOME) {
        if finish(f.read(at + (HEAD + y * ROW) as u32, &mut some)).is_err() {
            return false;
        }
        sum = crc32(sum, &some);
    }
    head[4..] == sum.to_le_bytes()
}
