//! What outlives a restart and is no record of the organiser: the settings,
//! and the hosts of the terminal. Both lie in `hand-settings` stores of
//! three flash sectors each.
//!
//! None of it is sealed: `hand-vault`'s THREATS.md says why, and the page
//! about the lock says so to the owner. Passwords are therefore not kept
//! here, and of an SSH key only its number in the vault.

use crate::fetch::Downloads;
use crate::finish;
use crate::hosts::{Hosts, Saved};
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services::{Flag, Level, Pref, Radio, System, Wake};
use hand_settings::{Nor, Store};
use hand_ui::Str;

/// Bytes of flash for each of the two.
pub const SIZE: usize = 3 * hand_settings::SECTOR as usize;

/// A partition as `hand-settings` wants to see it.
pub struct Bare<F>(F);

impl<F: NorFlash> Nor for Bare<F> {
    type Error = F::Error;
    async fn read(&mut self, off: u32, buf: &mut [u8]) -> Result<(), F::Error> {
        self.0.read(off, buf).await
    }
    async fn program(&mut self, off: u32, data: &[u8]) -> Result<(), F::Error> {
        self.0.write(off, data).await
    }
    async fn erase(&mut self, sector_off: u32) -> Result<(), F::Error> {
        self.0.erase(sector_off, sector_off + hand_settings::SECTOR).await
    }
}

/// Why something was not kept, or not found again.
pub type Error<F> = hand_settings::Error<<F as embedded_storage_async::nor_flash::ErrorType>::Error>;

/// A store of small values, with room for `K` of them.
struct Drawer<F: NorFlash, const K: usize>(Store<Bare<F>, 3, K>);

impl<F: NorFlash, const K: usize> Drawer<F, K> {
    /// An erased partition becomes an empty store.
    fn mount(flash: F) -> Result<Self, Error<F>> {
        const { assert!(F::WRITE_SIZE <= 4 && F::ERASE_SIZE <= hand_settings::SECTOR as usize) };
        finish(Store::mount(Bare(flash))).map(Self)
    }

    fn get<'b>(&mut self, key: u16, buf: &'b mut [u8]) -> Option<&'b [u8]> {
        let n = finish(self.0.get(key, buf)).ok()??;
        buf.get(..n)
    }

    /// Nothing is written if it is there already: flash wears out.
    fn put(&mut self, key: u16, value: &[u8]) -> Result<(), Error<F>> {
        if self.get(key, &mut [0; 512]) == Some(value) {
            return Ok(());
        }
        finish(self.0.set(key, value))
    }
}

const PREF: u16 = 0x100;
const LEVEL: u16 = 0x200;
const FLAG: u16 = 0x300;
const RADIO: u16 = 0x400;
const MESH_NAME: u16 = 0x500;
const WAKE: u16 = 0x600;
/// The server for maps, and behind it the downloads.
const MAPS: u16 = 0x700;

const TIMER: u16 = 0x800;

/// Those that make sense after a restart. Aeroplane mode does: nobody wants
/// to transmit because the battery ran empty in the air.
const FLAGS: [Flag; 4] = [Flag::Night, Flag::Silent, Flag::Aeroplane, Flag::Saver];
const LEVELS: [Level; 2] = [Level::ScreenLight, Level::Volume];
const WAKES: usize = 8;

/// The settings in flash. They are used from wherever the system has them;
/// this compares, and stores what has changed.
pub struct Settings<F: NorFlash> {
    drawer: Drawer<F, 96>,
}

impl<F: NorFlash> Settings<F> {
    /// # Errors
    /// Those of the flash.
    pub fn mount(flash: F) -> Result<Self, Error<F>> {
        Drawer::mount(flash).map(|drawer| Self { drawer })
    }

    /// Gives `sys` what was kept. Whatever is not there, or damaged, stays as
    /// it is.
    pub fn load(&mut self, sys: &mut impl System) {
        let mut buf = [0; 64];
        let d = &mut self.drawer;
        for p in Pref::ALL {
            if let Some(Ok(v)) = d.get(PREF + p as u16, &mut buf).map(<[u8; 4]>::try_from) {
                sys.set_pref(p, i32::from_le_bytes(v));
            }
        }
        for l in LEVELS {
            if let Some(&[v]) = d.get(LEVEL + l as u16, &mut buf) {
                sys.set_level(l, i32::from(v.min(100)));
            }
        }
        for f in FLAGS {
            if let Some(&[v]) = d.get(FLAG + f as u16, &mut buf) {
                sys.set_flag(f, v != 0);
            }
        }
        for r in Radio::ALL {
            if let Some(&[v]) = d.get(RADIO + r as u16, &mut buf) {
                sys.set_radio(r, v != 0);
            }
        }
        if let Some(Ok(name)) = d.get(MESH_NAME, &mut buf).map(core::str::from_utf8) {
            sys.set_mesh_name(name);
        }
        for i in 0..WAKES {
            if let Some(w) = d.get(WAKE + i as u16, &mut buf).and_then(read_wake) {
                sys.set_wake(i, &w);
            }
        }
    }

    pub(crate) fn load_maps(&mut self, to: &mut Downloads) {
        let mut buf = [0; 512];
        for i in 0..=crate::fetch::JOBS {
            if let Some(b) = self.drawer.get(MAPS + i as u16, &mut buf) {
                to.load(i, b);
            }
        }
    }

    pub(crate) fn save_maps(&mut self, from: &mut Downloads) -> Result<(), Error<F>> {
        from.store(|i, b| {
            let key = MAPS + i as u16;
            if b.is_empty() { finish(self.drawer.0.remove(key)) } else { self.drawer.put(key, b) }
        })
    }

    /// See `clocks::Clocks::timer_bytes`.
    pub(crate) fn timer(&mut self) -> Option<[u8; 16]> {
        self.drawer.get(TIMER, &mut [0; 16])?.try_into().ok()
    }

    pub(crate) fn set_timer(&mut self, t: &[u8; 16]) -> Result<(), Error<F>> {
        self.drawer.put(TIMER, t)
    }

    /// Stores what is different now. It reads some 50 small values.
    ///
    /// # Errors
    /// The rest is not tried then.
    pub fn save(&mut self, sys: &impl System) -> Result<(), Error<F>> {
        let d = &mut self.drawer;
        for p in Pref::ALL {
            d.put(PREF + p as u16, &sys.pref(p).to_le_bytes())?;
        }
        for l in LEVELS {
            d.put(LEVEL + l as u16, &[sys.level(l).clamp(0, 100) as u8])?;
        }
        for f in FLAGS {
            d.put(FLAG + f as u16, &[sys.flag(f).into()])?;
        }
        for r in Radio::ALL {
            // None: there is no such part, or aeroplane mode hides it.
            if let Some(on) = sys.radio(r).on {
                d.put(RADIO + r as u16, &[on.into()])?;
            }
        }
        d.put(MESH_NAME, sys.mesh_name().as_bytes())?;
        for (i, w) in (0..WAKES).map_while(|i| Some((i, sys.wake(i)?))) {
            let mut out = [0; 32];
            d.put(WAKE + i as u16, write_wake(&w, &mut out))?;
        }
        Ok(())
    }
}

fn write_wake<'b>(w: &Wake, out: &'b mut [u8; 32]) -> &'b [u8] {
    out[..2].copy_from_slice(&w.minute.to_le_bytes());
    (out[2], out[3]) = (w.days, w.on.into());
    out[4..8].copy_from_slice(&w.day.to_le_bytes());
    let end = 8 + w.name.len();
    out[8..end].copy_from_slice(w.name.as_bytes());
    &out[..end]
}

fn read_wake(b: &[u8]) -> Option<Wake> {
    let (&[m0, m1, days, on, d0, d1, d2, d3], name) = b.split_first_chunk()?;
    let name: Str<24> = core::str::from_utf8(name).ok()?.into();
    let minute = Some(u16::from_le_bytes([m0, m1])).filter(|m| *m < 24 * 60)?;
    Some(Wake { minute, name, days: days & 0x7f, day: i32::from_le_bytes([d0, d1, d2, d3]), on: on != 0 })
}

/// The hosts in flash.
pub struct HostStore<F: NorFlash> {
    drawer: Drawer<F, 32>,
}

impl<F: NorFlash> HostStore<F> {
    /// # Errors
    /// Those of the flash.
    pub fn mount(flash: F) -> Result<Self, Error<F>> {
        Drawer::mount(flash).map(|drawer| Self { drawer })
    }

    pub fn load(&mut self) -> Hosts {
        let mut buf = [0; Saved::MAX];
        let mut hosts = Hosts::default();
        for slot in 0..crate::hosts::HOSTS as u16 {
            if let Some(h) = self.drawer.get(slot + 1, &mut buf).and_then(|b| Saved::read(slot as u8, b)) {
                hosts.insert(h);
            }
        }
        hosts
    }

    /// Stores what [`Hosts`] says has changed.
    ///
    /// # Errors
    /// It then says so still, and the next call tries again.
    pub fn save(&mut self, hosts: &mut Hosts) -> Result<(), Error<F>> {
        while let Some((slot, host)) = hosts.unsaved() {
            let key = u16::from(slot) + 1;
            match host {
                Some(h) => {
                    let mut buf = [0; Saved::MAX];
                    let n = h.write(&mut buf);
                    self.drawer.put(key, &buf[..n])?;
                }
                None => finish(self.drawer.0.remove(key))?,
            }
            hosts.saved(slot);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_alarm_reads_back_and_noise_does_not() {
        let w = Wake { minute: 405, name: "Early bus".into(), days: 0b11111, day: 20_811, on: true };
        let mut out = [0; 32];
        assert_eq!(read_wake(write_wake(&w, &mut out)), Some(w));
        assert_eq!(read_wake(&[0xff; 20]), None);
        assert_eq!(read_wake(&[1, 2, 3]), None);
    }
}
