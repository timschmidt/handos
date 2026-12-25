//! Unpacks bzip2, which senders of resources use. The format is described
//! publicly; this reader keeps to what is needed: one pass over data that is
//! completely in memory, with the caller's working space.
//!
//! The format allows blocks of 900 kB, but a block is never larger than what
//! was packed, give or take the first run-length step, so the working space
//! follows the size of the data and not the format's limit.

use crate::Error;

const MAX_BITS: usize = 20;
/// Symbols: 256 bytes, two run symbols, end.
const MAX_SYMBOLS: usize = 258;

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn bit(&mut self) -> Result<u32, Error> {
        let b = self.data.get(self.at / 8).ok_or(Error::Malformed)?;
        let v = b >> (7 - self.at % 8) & 1;
        self.at += 1;
        Ok(v.into())
    }

    fn get(&mut self, n: u32) -> Result<u32, Error> {
        (0..n).try_fold(0, |v, _| Ok(v << 1 | self.bit()?))
    }
}

/// One Huffman code, as counts and first codes per length.
#[derive(Clone, Copy)]
struct Code {
    count: [u16; MAX_BITS + 1],
    symbols: [u16; MAX_SYMBOLS],
}

impl Code {
    const EMPTY: Self = Self { count: [0; MAX_BITS + 1], symbols: [0; MAX_SYMBOLS] };

    fn read(bits: &mut Bits, alphabet: usize) -> Result<Self, Error> {
        let mut len = bits.get(5)?;
        let mut lengths = [0u8; MAX_SYMBOLS];
        for l in &mut lengths[..alphabet] {
            loop {
                if !(1..=MAX_BITS as u32).contains(&len) {
                    return Err(Error::Malformed);
                }
                if bits.bit()? == 0 {
                    break;
                }
                len = if bits.bit()? == 0 { len + 1 } else { len - 1 };
            }
            *l = len as u8;
        }
        let mut code = Self::EMPTY;
        let mut n = 0;
        for length in 1..=MAX_BITS {
            for (s, _) in lengths[..alphabet].iter().enumerate().filter(|(_, l)| **l as usize == length) {
                code.symbols[n] = s as u16;
                code.count[length] += 1;
                n += 1;
            }
        }
        Ok(code)
    }

    fn next(&self, bits: &mut Bits) -> Result<usize, Error> {
        // Codes of each length are consecutive numbers, so counting finds the symbol.
        let (mut code, mut first, mut index) = (0u32, 0u32, 0u32);
        for &count in &self.count[1..] {
            code = code << 1 | bits.bit()?;
            if code.wrapping_sub(first) < u32::from(count) {
                return Ok(self.symbols[(index + code - first) as usize].into());
            }
            index += u32::from(count);
            first = (first + u32::from(count)) << 1;
        }
        Err(Error::Malformed)
    }
}

/// Unpacks `data` into `out` and returns the length. `work` needs a number for
/// each byte of the largest block; as many as `out` has bytes is always enough
/// for data without long runs, five for every four with them.
pub fn unpack(data: &[u8], work: &mut [u32], out: &mut [u8]) -> Result<usize, Error> {
    let mut bits = Bits { data, at: 0 };
    if bits.get(24)? != 0x42_5a68 || !(0x31..=0x39).contains(&bits.get(8)?) {
        return Err(Error::Malformed);
    }
    let mut len = 0;
    loop {
        match (bits.get(24)?, bits.get(24)?) {
            // The block and end marks are the digits of pi and of its root.
            (0x31_4159, 0x26_5359) => len = block(&mut bits, work, out, len)?,
            (0x17_7245, 0x38_5090) => return Ok(len),
            _ => return Err(Error::Malformed),
        }
    }
}

fn block(bits: &mut Bits, work: &mut [u32], out: &mut [u8], mut len: usize) -> Result<usize, Error> {
    // Checksum: not used, since a resource carries a stronger one of the whole.
    bits.get(32)?;
    if bits.bit()? != 0 {
        return Err(Error::Unsupported);
    }
    let start = bits.get(24)? as usize;

    // Which byte values occur, as a two-level bit map.
    let mut order = [0u8; 256];
    let mut used = 0;
    let groups = bits.get(16)?;
    for g in (0..16).filter(|g| groups >> (15 - g) & 1 == 1) {
        let set = bits.get(16)?;
        for i in (0..16).filter(|i| set >> (15 - i) & 1 == 1) {
            order[used] = (g * 16 + i) as u8;
            used += 1;
        }
    }
    let alphabet = used + 2;
    let end = alphabet - 1;
    let tables = bits.get(3)? as usize;
    let selectors = bits.get(15)?;
    if used == 0 || !(2..=6).contains(&tables) || selectors == 0 {
        return Err(Error::Malformed);
    }
    // The selectors are read where they stand, group by group, instead of being stored.
    let mut selector_bits = Bits { ..*bits };
    for _ in 0..selectors {
        while bits.bit()? == 1 {}
    }
    let mut codes = [Code::EMPTY; 6];
    for c in &mut codes[..tables] {
        *c = Code::read(bits, alphabet)?;
    }

    // Symbols to bytes: runs of the front byte, and move-to-front positions.
    let mut recent: [u8; 6] = [0, 1, 2, 3, 4, 5];
    let mut counts = [0u32; 256];
    let (mut n, mut run, mut weight) = (0usize, 0usize, 1usize);
    let (mut left, mut groups_left) = (0, selectors);
    loop {
        if left == 0 {
            groups_left = groups_left.checked_sub(1).ok_or(Error::Malformed)?;
            let mut j = 0;
            while selector_bits.bit()? == 1 {
                j += 1;
            }
            if j >= tables {
                return Err(Error::Malformed);
            }
            recent[..=j].rotate_right(1);
            left = 50;
        }
        left -= 1;
        let s = codes[recent[0] as usize].next(bits)?;
        if s <= 1 {
            // The run's length is written in digits 1 and 2, lowest first.
            run += weight << s;
            weight *= 2;
            if run > work.len() {
                return Err(Error::Full);
            }
            continue;
        }
        if run > 0 {
            let b = order[0];
            work.get_mut(n..n + run).ok_or(Error::Full)?.fill(b.into());
            counts[b as usize] += run as u32;
            n += run;
            (run, weight) = (0, 1);
        }
        if s == end {
            break;
        }
        order[..s].rotate_right(1);
        let b = order[0];
        *work.get_mut(n).ok_or(Error::Full)? = b.into();
        counts[b as usize] += 1;
        n += 1;
    }
    if start >= n || n > 1 << 24 {
        return Err(Error::Malformed);
    }

    // Undo the sorting: the upper 24 bits link each byte to the one after it.
    let mut sum = 0;
    for c in &mut counts {
        sum += core::mem::replace(c, sum);
    }
    for i in 0..n {
        let c = &mut counts[(work[i] & 0xff) as usize];
        work[*c as usize] |= (i as u32) << 8;
        *c += 1;
    }

    // Undo the first run-length step: four equal bytes are followed by a count of more.
    let mut at = work[start] >> 8;
    let (mut last, mut same) = (None, 0);
    for _ in 0..n {
        let e = work[at as usize];
        at = e >> 8;
        let b = e as u8;
        if same == 4 {
            let (v, more) = (last.unwrap_or(0), b as usize);
            out.get_mut(len..len + more).ok_or(Error::Full)?.fill(v);
            len += more;
            (last, same) = (None, 0);
            continue;
        }
        same = if last == Some(b) { same + 1 } else { 1 };
        last = Some(b);
        *out.get_mut(len).ok_or(Error::Full)? = b;
        len += 1;
    }
    Ok(len)
}
