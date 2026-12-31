//! The report map (HID 1.11, 6.2.2): items of one to five bytes that describe
//! each bit of each report. Of all that only the keys are kept.

use crate::Keys;

/// Longer ones are refused: the largest that a keyboard is known to need is a
/// fifth of it, and it has to be fetched over the air.
pub const MAX_MAP: usize = 1024;
/// Bytes of a report without its number. Longer than any that fits a packet.
pub const MAX_REPORT: usize = 64;
/// Reports of one keyboard that carry keys.
pub const MAX_REPORTS: usize = 4;
const MAX_FIELDS: usize = 24;
const MAX_IDS: usize = 16;
/// Pushed states of the global items.
const MAX_STACK: usize = 4;
/// Keys named one by one in front of a field.
const MAX_USAGES: usize = 16;

const PAGE_KEYS: u16 = 7;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// Longer than [`MAX_MAP`], or more in it than there is room for.
    TooLong,
    /// An item is cut off, or closes what was never opened.
    Damaged,
    /// Whatever it is, it has no keys.
    NoKeys,
}

/// Bits of a report that say something about keys.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Field {
    report: u8,
    /// The first bit.
    at: u16,
    /// Bits of each value, 1 to 16.
    size: u8,
    count: u16,
    /// The key of the first bit, or of the value `low`.
    first: u8,
    /// One bit for each key; otherwise each value is the number of a key.
    each: bool,
    low: u16,
    high: u16,
}

/// Where in the reports the keys are.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Map {
    fields: [Field; MAX_FIELDS],
    len: u8,
    ids: [u8; MAX_REPORTS],
    reports: u8,
}

#[derive(Clone, Copy, Default)]
struct Global {
    page: u16,
    low: i32,
    high: i32,
    /// As it stands there: 255 in one byte is meant so by half of all
    /// keyboards, although it reads as -1.
    high_raw: u32,
    size: u32,
    count: u32,
    id: u8,
}

/// The usages in front of a field.
#[derive(Clone, Copy, Default)]
struct Local {
    named: [u8; MAX_USAGES],
    len: usize,
    /// More were named than there is room for, or others than keys.
    odd: bool,
    min: Option<u32>,
    max: Option<u32>,
}

impl Local {
    fn name(&mut self, usage: u32, len: usize, page: u16) {
        let Some(key) = key_of(usage, len, page) else {
            self.odd = true;
            return;
        };
        match self.named.get_mut(self.len) {
            Some(n) => (*n, self.len) = (key, self.len + 1),
            None => self.odd = true,
        }
    }
}

/// A usage in four bytes has its own page in the upper two.
fn key_of(usage: u32, len: usize, page: u16) -> Option<u8> {
    let page = if len == 4 { (usage >> 16) as u16 } else { page };
    u8::try_from(usage & 0xffff).ok().filter(|_| page == PAGE_KEYS)
}

impl Map {
    /// # Errors
    /// See [`Error`]. A map that has more than keys is fine.
    pub fn parse(map: &[u8]) -> Result<Self, Error> {
        if map.len() > MAX_MAP {
            return Err(Error::TooLong);
        }
        let mut out = Self::default();
        let (mut global, mut local) = (Global::default(), Local::default());
        let (mut stack, mut pushed) = ([Global::default(); MAX_STACK], 0usize);
        // How many bits each report has so far, by its number.
        let mut ends = [(0u8, 0u32); MAX_IDS];
        let mut known = 0usize;
        let mut depth = 0u32;
        let mut rest = map;
        while let Some((&head, more)) = rest.split_first() {
            if head == 0xfe {
                // A long item: its length, its number, and then data. None is defined.
                let len = usize::from(*more.first().ok_or(Error::Damaged)?);
                rest = more.get(2 + len..).ok_or(Error::Damaged)?;
                continue;
            }
            let len = [0, 1, 2, 4][usize::from(head & 3)];
            let (data, more) = more.split_at_checked(len).ok_or(Error::Damaged)?;
            rest = more;
            let raw = data.iter().rev().fold(0u32, |v, b| v << 8 | u32::from(*b));
            let signed = match len {
                1 => i32::from(raw as u8 as i8),
                2 => i32::from(raw as u16 as i16),
                _ => raw as i32,
            };
            match head & 0xfc {
                // Main items: input, output, feature.
                0x80 => {
                    let i = match ends[..known].iter().position(|e| e.0 == global.id) {
                        Some(i) => i,
                        None => {
                            *ends.get_mut(known).ok_or(Error::TooLong)? = (global.id, 0);
                            known += 1;
                            known - 1
                        }
                    };
                    let at = ends[i].1;
                    let bits = global.size.checked_mul(global.count).ok_or(Error::TooLong)?;
                    let end = at.checked_add(bits).ok_or(Error::TooLong)?;
                    if end > MAX_REPORT as u32 * 8 {
                        return Err(Error::TooLong);
                    }
                    ends[i].1 = end;
                    // Constant bits only fill up.
                    if raw & 1 == 0 {
                        out.add(&global, &local, raw & 2 != 0, at as u16)?;
                    }
                    local = Local::default();
                }
                // What goes to the keyboard has places of its own.
                0x90 | 0xb0 => local = Local::default(),
                0xa0 => (depth, local) = (depth + 1, Local::default()),
                0xc0 => (depth, local) = (depth.checked_sub(1).ok_or(Error::Damaged)?, Local::default()),
                // Global items.
                0x04 => global.page = raw as u16,
                0x14 => global.low = signed,
                0x24 => (global.high, global.high_raw) = (signed, raw),
                0x74 => global.size = raw,
                0x84 => global.id = u8::try_from(raw).ok().filter(|i| *i != 0).ok_or(Error::Damaged)?,
                0x94 => global.count = raw,
                0xa4 => {
                    *stack.get_mut(pushed).ok_or(Error::TooLong)? = global;
                    pushed += 1;
                }
                0xb4 => {
                    pushed = pushed.checked_sub(1).ok_or(Error::Damaged)?;
                    global = stack[pushed];
                }
                // Local items.
                0x08 => local.name(raw, len, global.page),
                0x18 => local.min = key_of(raw, len, global.page).map(u32::from),
                0x28 => local.max = key_of(raw, len, global.page).map(u32::from).or(Some(0xff)),
                // Units, strings, and what is reserved.
                _ => {}
            }
        }
        if depth != 0 {
            return Err(Error::Damaged);
        }
        if out.len == 0 { Err(Error::NoKeys) } else { Ok(out) }
    }

    fn add(&mut self, g: &Global, l: &Local, each: bool, at: u16) -> Result<(), Error> {
        // Other pages can have named keys in the long form, but no keyboard does.
        if g.page != PAGE_KEYS || g.count == 0 || !(1..=16).contains(&g.size) {
            return Ok(());
        }
        // Both fit: the report has at most 512 bits.
        let (size, count) = (g.size as u8, g.count as u16);
        let field = Field { report: g.id, at, size, count, each, ..Field::default() };
        if !each {
            let low = u16::try_from(g.low).unwrap_or(0);
            let high = if g.high < g.low { g.high_raw } else { g.high as u32 };
            let high = u16::try_from(high).unwrap_or(u16::MAX);
            // A list of single names has not been seen, and would need a table.
            let first = l.min.unwrap_or(0) as u8;
            return if l.len > 0 { Ok(()) } else { self.push(Field { first, low, high, ..field }) };
        }
        if let Some(first) = l.min {
            let keys = l.max.unwrap_or(0xff).saturating_sub(first) + 1;
            return self.push(Field { first: first as u8, count: count.min(keys as u16), ..field });
        }
        if l.odd {
            return Ok(());
        }
        for (i, key) in l.named[..l.len].iter().enumerate().take(usize::from(count)) {
            self.push(Field { first: *key, count: 1, at: at + i as u16 * u16::from(size), ..field })?;
        }
        Ok(())
    }

    fn push(&mut self, f: Field) -> Result<(), Error> {
        if !self.reports().any(|r| r == f.report) {
            *self.ids.get_mut(usize::from(self.reports)).ok_or(Error::TooLong)? = f.report;
            self.reports += 1;
        }
        *self.fields.get_mut(usize::from(self.len)).ok_or(Error::TooLong)? = f;
        self.len += 1;
        Ok(())
    }

    /// The numbers of the reports that carry keys; 0 for one without a number.
    /// Nothing else has to be asked for.
    pub fn reports(&self) -> impl Iterator<Item = u8> {
        self.ids.into_iter().take(self.reports.into())
    }

    /// The keys that are down by this report, which comes without its number.
    /// `None` if it says nothing about them: more were pressed than the
    /// keyboard can tell apart, or it is shorter than its map says.
    #[must_use]
    pub fn read(&self, report: u8, data: &[u8]) -> Option<Keys> {
        let mut keys = Keys::default();
        let mut found = false;
        for f in self.fields.iter().take(self.len.into()).filter(|f| f.report == report) {
            found = true;
            for i in 0..f.count {
                let value = bits(data, usize::from(f.at) + usize::from(i) * usize::from(f.size), f.size)?;
                let key = if f.each {
                    (value != 0).then(|| u16::from(f.first) + i)
                } else {
                    let there = (f.low..=f.high).contains(&value);
                    there.then(|| u16::from(f.first).saturating_add(value - f.low))
                };
                match key.map(u8::try_from) {
                    // 1 to 3 are no keys but faults: too many at once.
                    Some(Ok(1..=3)) => return None,
                    Some(Ok(k)) if k != 0 => keys.set(k, true),
                    _ => {}
                }
            }
        }
        found.then_some(keys)
    }
}

/// `size` bits from bit `at`, the lowest first.
fn bits(data: &[u8], at: usize, size: u8) -> Option<u16> {
    // At most three bytes.
    let bytes = data.get(at / 8..(at + usize::from(size)).div_ceil(8))?;
    let all = bytes.iter().rev().fold(0u32, |v, b| v << 8 | u32::from(*b));
    Some((all >> (at % 8) & ((1 << size) - 1)) as u16)
}
