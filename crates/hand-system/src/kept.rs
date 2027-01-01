//! What outlives a restart and is no record of the organiser: the settings,
//! and the hosts of the terminal. Both lie in `hand-settings` stores of
//! three flash sectors each.
//!
//! None of it is sealed: `hand-vault`'s THREATS.md says why, and the page
//! about the lock says so to the owner. Passwords are therefore not kept
//! here, and of an SSH key only its number in the vault. Those of Wi-Fi are in
//! a third store, which is [`nets`](crate::nets)'s, and sealed.

use crate::bare::Rest;
use crate::fetch::Downloads;
use crate::finish;
use crate::hosts::{Hosts, Saved};
use crate::snippets::Snippets;
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::services::{CalcState, Day, Flag, Level, Pref, Radio, SNIPPETS, Test, Tested, Verdict, Wake, Wakes};
use hand_apps::zones::Place;
use hand_settings::{Nor, Store};

/// Bytes of flash for each of the three.
pub const SIZE: usize = 3 * hand_settings::SECTOR as usize;

/// A partition as `hand-settings` wants to see it.
pub struct Chip<F>(F);

impl<F> Chip<F> {
    pub(crate) fn new(flash: F) -> Self {
        Self(flash)
    }
}

impl<F: NorFlash> Nor for Chip<F> {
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

/// A store of small values. All have room for as many, since each other size
/// would bring all of its code again: 8 KB.
pub(crate) struct Drawer<F: NorFlash>(Store<Chip<F>, 3, 96>);

impl<F: NorFlash> Drawer<F> {
    /// An erased partition becomes an empty store.
    pub(crate) fn mount(flash: F) -> Result<Self, Error<F>> {
        const { assert!(F::WRITE_SIZE <= 4 && F::ERASE_SIZE <= hand_settings::SECTOR as usize) };
        finish(Store::mount(Chip(flash))).map(Self)
    }

    /// The flash again, for the next time.
    pub(crate) fn close(self) -> F {
        self.0.close().0
    }

    pub(crate) fn get<'b>(&mut self, key: u16, buf: &'b mut [u8]) -> Option<&'b [u8]> {
        let n = finish(self.0.get(key, buf)).ok()??;
        buf.get(..n)
    }

    /// Nothing is written if it is there already: flash wears out. True if
    /// something was.
    pub(crate) fn put(&mut self, key: u16, value: &[u8]) -> Result<bool, Error<F>> {
        if self.get(key, &mut [0; 512]) == Some(value) {
            return Ok(false);
        }
        finish(self.0.set(key, value)).map(|()| true)
    }

    /// True if there was something.
    fn drop(&mut self, key: u16) -> Result<bool, Error<F>> {
        if self.get(key, &mut [0; 512]).is_none() {
            return Ok(false);
        }
        finish(self.0.remove(key)).map(|()| true)
    }

    pub(crate) fn remove(&mut self, key: u16) -> Result<(), Error<F>> {
        finish(self.0.remove(key))
    }
}

const PREF: u16 = 0x100;
const LEVEL: u16 = 0x200;
const FLAG: u16 = 0x300;
const SAVER: u16 = 0x310;
const RADIO: u16 = 0x400;
const MESH_NAME: u16 = 0x510;
/// The alarms, each with a key of its own; there may be gaps.
const WAKE: u16 = 0x610;
/// The zones of the world clock, two bytes each.
const CITIES: u16 = 0x620;
/// Where the name and the alarms were as long as the device began with
/// invented ones. They would come back from there. And the battery saver from
/// the time when it did nothing: it was kept as on, on every device.
const INVENTED: [core::ops::Range<u16>; 3] = [0x303..0x304, 0x500..0x501, 0x600..0x608];
/// The server for maps, and behind it the downloads.
const MAPS: u16 = 0x700;

const TIMER: u16 = 0x800;

/// How the calculator was left, with its lines; and its tape.
const CALC: u16 = 0x900;
const TAPE: u16 = 0x901;
/// What the hardware test has found.
const TESTED: u16 = 0x902;
/// What too many wrong tries have erased, until the owner has seen it.
const ERASED: u16 = 0x903;
/// How the clock goes.
const DRIFT: u16 = 0x904;
/// The longest value.
const LONG: usize = 512;

/// Those that make sense after a restart. Aeroplane mode does: nobody wants
/// to transmit because the battery ran empty in the air.
const FLAGS: [Flag; 4] = [Flag::Night, Flag::Silent, Flag::Aeroplane, Flag::Saver];
const LEVELS: [Level; 2] = [Level::ScreenLight, Level::Volume];

fn flag_key(f: Flag) -> u16 {
    if f == Flag::Saver { SAVER } else { FLAG + f as u16 }
}

/// Values that one step of saving writes. Each takes the flash half a
/// millisecond, and the first time all of them have to go there.
pub const AT_ONCE: usize = 6;

/// The settings in flash. They are used from wherever the system has them;
/// this compares, and stores what has changed.
pub struct Settings<F: NorFlash> {
    drawer: Drawer<F>,
    /// The value that the next step of [`Settings::save_some`] begins with.
    next: usize,
}

impl<F: NorFlash> Settings<F> {
    /// # Errors
    /// Those of the flash.
    pub fn mount(flash: F) -> Result<Self, Error<F>> {
        Drawer::mount(flash).map(|drawer| Self { drawer, next: 0 })
    }

    /// Gives `sys` what was kept. Whatever is not there, or damaged, stays as
    /// it is.
    pub fn load(&mut self, sys: &mut impl Rest) {
        let mut buf = [0; 64];
        let d = &mut self.drawer;
        for key in INVENTED.into_iter().flatten() {
            // Written once, and not worth a word if it fails.
            _ = finish(d.0.remove(key));
        }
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
        for r in Radio::ALL {
            if let Some(&[v]) = d.get(RADIO + r as u16, &mut buf) {
                sys.set_radio(r, v != 0);
            }
        }
        // After the radios: whoever switches one on takes it out of the saver.
        for f in FLAGS {
            if let Some(&[v]) = d.get(flag_key(f), &mut buf) {
                sys.set_flag(f, v != 0);
            }
        }
        if let Some(Ok(name)) = d.get(MESH_NAME, &mut buf).map(core::str::from_utf8) {
            sys.set_mesh_name(name);
        }
        // Once anything was kept, samples stand for nothing: they may be
        // changed, or deleted.
        if d.get(PREF, &mut buf).is_some() {
            while sys.wake(0).is_some() {
                sys.trash_wake(0);
            }
            while sys.city(0).is_some() {
                sys.trash_city(0);
            }
        }
        for i in 0..Wakes::MOST {
            if let Some(w) = d.get(WAKE + i as u16, &mut buf).and_then(read_wake) {
                sys.add_wake(&Wake { id: Wakes::id_for(i), ..w });
            }
        }
        for zone in d.get(CITIES, &mut buf).unwrap_or(&[]).as_chunks().0 {
            let zone = u16::from_le_bytes(*zone).into();
            if Place::chosen(zone).is_some() {
                sys.add_city(zone);
            }
        }
        let mut buf = [0; LONG];
        if let Some(b) = d.get(CALC, &mut buf) {
            read_calc(b, sys);
        }
        if let Some(b) = d.get(TAPE, &mut buf) {
            read_tape(b, sys);
        }
        if let Some(b) = d.get(TESTED, &mut buf) {
            read_tested(b, sys);
        }
        if let Some(Ok(b)) = d.get(DRIFT, &mut buf).map(TryInto::try_into) {
            sys.set_drift(b);
        }
    }

    pub(crate) fn erased(&mut self) -> Option<Loss> {
        self.drawer.get(ERASED, &mut [0; Loss::SIZE]).and_then(Loss::read)
    }

    pub(crate) fn set_erased(&mut self, loss: Option<&Loss>) -> Result<(), Error<F>> {
        match loss {
            Some(l) => self.drawer.put(ERASED, &l.write()).map(drop),
            None => self.drawer.drop(ERASED).map(drop),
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
            if b.is_empty() { finish(self.drawer.0.remove(key)) } else { self.drawer.put(key, b).map(drop) }
        })
    }

    /// See `clocks::Clocks::timer_bytes`.
    pub(crate) fn timer(&mut self) -> Option<[u8; 16]> {
        self.drawer.get(TIMER, &mut [0; 16])?.try_into().ok()
    }

    pub(crate) fn set_timer(&mut self, t: &[u8; 16]) -> Result<(), Error<F>> {
        self.drawer.put(TIMER, t).map(drop)
    }

    /// Stores what is different now, in steps: each reads some 50 small
    /// values at most and writes up to [`AT_ONCE`]. True if there is more, for
    /// the next call.
    ///
    /// # Errors
    /// The rest is not tried then, and the next call begins anew.
    pub fn save_some(&mut self, sys: &impl Rest) -> Result<bool, Error<F>> {
        let from = core::mem::take(&mut self.next);
        let mut written = 0;
        for i in from..VALUES {
            let mut buf = [0; LONG];
            let Some((key, value)) = value(sys, i, &mut buf) else { continue };
            written += usize::from(match value {
                Some(v) => self.drawer.put(key, v)?,
                None => self.drawer.drop(key)?,
            });
            if written == AT_ONCE {
                self.next = i + 1;
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The settings have changed again: the next step begins with the first.
    pub fn begin_again(&mut self) {
        self.next = 0;
    }
}

/// What was erased, as it is written down.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Loss {
    /// It is over. Before that this only says what was about to go.
    pub done: bool,
    /// Seconds since 1970, or 0: nobody knew the time.
    pub at: u32,
    pub secrets: u16,
    pub private: u16,
    pub paired: bool,
}

impl Loss {
    const SIZE: usize = 10;

    /// Whether it says that anything was lost.
    pub fn is_any(&self) -> bool {
        self.secrets != 0 || self.private != 0 || self.paired
    }

    fn write(&self) -> [u8; Self::SIZE] {
        let ([a, b, c, d], [e, f], [g, h]) =
            (self.at.to_le_bytes(), self.secrets.to_le_bytes(), self.private.to_le_bytes());
        [self.done.into(), a, b, c, d, e, f, g, h, self.paired.into()]
    }

    fn read(b: &[u8]) -> Option<Self> {
        let &[done, a, b, c, d, e, f, g, h, paired] = b.first_chunk::<{ Self::SIZE }>()?;
        Some(Self {
            done: done != 0,
            at: u32::from_le_bytes([a, b, c, d]),
            secrets: u16::from_le_bytes([e, f]),
            private: u16::from_le_bytes([g, h]),
            paired: paired != 0,
        })
    }
}

/// Every value has a number here, for steps.
const VALUES: usize = Pref::COUNT + LEVELS.len() + FLAGS.len() + Radio::ALL.len() + 1 + Wakes::MOST + 5;

/// Value `i` with its key, if it is one to be kept. Without a value there is
/// none any more.
fn value<'b>(sys: &impl Rest, mut i: usize, out: &'b mut [u8; LONG]) -> Option<(u16, Option<&'b [u8]>)> {
    let one = |v: u8, out: &'b mut [u8; LONG]| {
        out[0] = v;
        Some(&out[..1])
    };
    if let Some(p) = Pref::ALL.get(i) {
        out[..4].copy_from_slice(&sys.pref(*p).to_le_bytes());
        return Some((PREF + *p as u16, Some(&out[..4])));
    }
    i -= Pref::COUNT;
    if let Some(l) = LEVELS.get(i) {
        return Some((LEVEL + *l as u16, one(sys.level(*l).clamp(0, 100) as u8, out)));
    }
    i -= LEVELS.len();
    if let Some(f) = FLAGS.get(i) {
        return Some((flag_key(*f), one((sys.flag(*f) && sys.is_chosen(*f)).into(), out)));
    }
    i -= FLAGS.len();
    if let Some(r) = Radio::ALL.get(i) {
        // None: nothing works it. In aeroplane mode, or while the battery is
        // saved, nobody can see which ones are to come back.
        let hidden = sys.flag(Flag::Aeroplane) || sys.flag(Flag::Saver);
        let on = sys.radio(*r).on.filter(|_| !hidden)?;
        return Some((RADIO + *r as u16, one(on.into(), out)));
    }
    i -= Radio::ALL.len();
    let Some(i) = i.checked_sub(1) else {
        let name = sys.mesh_name();
        let out = out.get_mut(..name.len())?;
        out.copy_from_slice(name.as_bytes());
        return Some((MESH_NAME, Some(out)));
    };
    if i < Wakes::MOST {
        let w = (0..).map_while(|i| sys.wake(i)).find(|w| Wakes::place(w.id) == i);
        return Some((WAKE + i as u16, w.map(|w| write_wake(&w, out))));
    }
    match i - Wakes::MOST {
        1 => return Some((CALC, Some(write_calc(sys, out)))),
        2 => return Some((TAPE, write_tape(sys, out))),
        3 => return Some((TESTED, write_tested(&sys.tested(), out))),
        4 => {
            let kept = sys.drift().map(|d| {
                out[..d.len()].copy_from_slice(&d);
                &out[..d.len()]
            });
            return Some((DRIFT, kept));
        }
        _ => {}
    }
    let mut end = 0;
    for (c, to) in (0..).map_while(|i| sys.city(i)).zip(out.as_chunks_mut().0) {
        *to = (c.zone as u16).to_le_bytes();
        end += 2;
    }
    Some((CITIES, (end > 0).then_some(&out[..end])))
}

/// The day, or none, and one byte for each part. Nothing before the first test.
fn write_tested<'b>(t: &Tested, out: &'b mut [u8; LONG]) -> Option<&'b [u8]> {
    out[..4].copy_from_slice(&t.day.unwrap_or(Day::MIN).to_le_bytes());
    for (o, v) in out[4..].iter_mut().zip(t.found) {
        *o = v as u8;
    }
    (*t != Tested::default()).then_some(&out[..4 + Test::COUNT])
}

fn read_tested(b: &[u8], sys: &mut impl Rest) {
    let Some((day, found)) = b.split_first_chunk() else { return };
    let mut t = Tested { day: Some(Day::from_le_bytes(*day)).filter(|d| *d != Day::MIN), ..Tested::default() };
    for (v, b) in t.found.iter_mut().zip(found) {
        *v = match b {
            1 => Verdict::Passed,
            2 => Verdict::Failed,
            _ => Verdict::NotTried,
        };
    }
    sys.set_tested(t);
}

/// Bytes before the first line.
const CALC_HEAD: usize = 24;

fn write_calc<'b>(sys: &impl Rest, out: &'b mut [u8; LONG]) -> &'b [u8] {
    let c = sys.calc();
    out[..8].copy_from_slice(&c.memory.to_le_bytes());
    out[8..16].copy_from_slice(&c.bits.to_le_bytes());
    let small = [c.radians.into(), c.places, c.page, c.base, c.width, c.signed.into(), c.quantity, c.unit];
    out[16..CALC_HEAD].copy_from_slice(&small);
    let mut end = CALC_HEAD;
    for page in 0..3 {
        end += write_text(&sys.calc_line(page), &mut out[end..]).unwrap_or(0);
    }
    &out[..end]
}

/// A text with its length before it. `None` if there is no room.
fn write_text(s: &str, out: &mut [u8]) -> Option<usize> {
    out.get_mut(1..=s.len())?.copy_from_slice(s.as_bytes());
    out[0] = s.len() as u8;
    Some(1 + s.len())
}

fn read_text<'b>(b: &mut &'b [u8]) -> Option<&'b str> {
    let (n, rest) = b.split_first()?;
    let (s, rest) = rest.split_at_checked(usize::from(*n))?;
    *b = rest;
    core::str::from_utf8(s).ok()
}

fn read_calc(b: &[u8], sys: &mut impl Rest) {
    let Some((memory, b)) = b.split_first_chunk() else { return };
    let Some((bits, b)) = b.split_first_chunk() else { return };
    let Some((&[radians, places, page, base, width, signed, quantity, unit], mut b)) = b.split_first_chunk() else {
        return;
    };
    let memory = Some(f64::from_le_bytes(*memory)).filter(|m| m.is_finite()).unwrap_or(0.0);
    let (radians, signed, bits) = (radians != 0, signed != 0, u64::from_le_bytes(*bits));
    sys.set_calc(CalcState { memory, radians, places, page, bits, base, width, signed, quantity, unit });
    for page in 0..3 {
        let Some(line) = read_text(&mut b) else { return };
        sys.set_calc_line(page, line);
    }
}

/// The last line first, as many as there is room for.
fn write_tape<'b>(sys: &impl Rest, out: &'b mut [u8; LONG]) -> Option<&'b [u8]> {
    let mut end = 0;
    for (what, v) in (0..).map_while(|i| sys.tape(i)) {
        let Some((to, rest)) = out[end..].split_first_chunk_mut() else { break };
        let Some(n) = write_text(&what, rest) else { break };
        *to = v.to_le_bytes();
        end += 8 + n;
    }
    (end > 0).then_some(&out[..end])
}

fn read_tape(mut b: &[u8], sys: &mut impl Rest) {
    let mut all = [None; 32];
    for to in &mut all {
        let Some((v, rest)) = b.split_first_chunk() else { break };
        b = rest;
        let Some(what) = read_text(&mut b) else { break };
        *to = Some((what, f64::from_le_bytes(*v))).filter(|l| l.1.is_finite());
    }
    all.iter().rev().flatten().for_each(|(what, v)| sys.add_tape(what, *v));
}

fn write_wake<'b>(w: &Wake, out: &'b mut [u8]) -> &'b [u8] {
    out[..2].copy_from_slice(&w.minute.to_le_bytes());
    (out[2], out[3]) = (w.days, w.on.into());
    out[4..8].copy_from_slice(&w.day.to_le_bytes());
    let end = 8 + w.name.len();
    out[8..end].copy_from_slice(w.name.as_bytes());
    &out[..end]
}

fn read_wake(b: &[u8]) -> Option<Wake> {
    let (&[m0, m1, days, on, d0, d1, d2, d3], name) = b.split_first_chunk()?;
    let name = core::str::from_utf8(name).ok()?.into();
    let minute = Some(u16::from_le_bytes([m0, m1])).filter(|m| *m < 24 * 60)?;
    let day = i32::from_le_bytes([d0, d1, d2, d3]);
    Some(Wake { minute, name, days: days & 0x7f, day, on: on != 0, ..Wake::default() })
}

/// Where the snippets begin, behind the hosts.
const SNIPPET: u16 = 0x40;

/// The hosts and the snippets in flash.
pub struct HostStore<F: NorFlash> {
    drawer: Drawer<F>,
}

impl<F: NorFlash> HostStore<F> {
    /// # Errors
    /// Those of the flash.
    pub fn mount(flash: F) -> Result<Self, Error<F>> {
        Drawer::mount(flash).map(|drawer| Self { drawer })
    }

    pub(crate) fn load_snippets(&mut self) -> Snippets {
        let (mut all, mut buf) = (Snippets::default(), [0; 120]);
        for i in 0..SNIPPETS as u16 {
            if let Some(line) = self.drawer.get(SNIPPET + i, &mut buf).and_then(|b| core::str::from_utf8(b).ok()) {
                all.insert(line);
            }
        }
        all
    }

    /// # Errors
    /// As [`save`](Self::save).
    pub(crate) fn save_snippets(&mut self, all: &mut Snippets) -> Result<(), Error<F>> {
        while let Some((i, line)) = all.unsaved() {
            let key = SNIPPET + i as u16;
            match line {
                Some(l) => _ = self.drawer.put(key, l.as_bytes())?,
                None => _ = self.drawer.drop(key)?,
            }
            all.saved(i);
        }
        Ok(())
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
        // As long as a name can be.
        for name in ["Early bus", "", "The early bus to the harbour, from the old mill!"] {
            let w = Wake { minute: 405, name: name.into(), days: 0b11111, day: 20_811, on: true, ..Wake::default() };
            assert_eq!(read_wake(write_wake(&w, &mut [0; 64])), Some(w));
        }
        assert_eq!(read_wake(&[0xff; 20]), None);
        assert_eq!(read_wake(&[1, 2, 3]), None);
    }
}
