//! Text messages as the network carries them, 3GPP TS 23.040. Numbers of sections are those of this document.

use crate::Who;
use crate::gsm::{self, Septets, Units};

/// Longer than any message with its service centre in front: 12 octets and, for a report with everything in it, 173.
pub const MAX: usize = 192;
/// Octets of user data, 9.2.3.24.
const USER: usize = 140;
/// The part header that we write: its length, and the element of 9.2.3.24.1.
const HEAD: usize = 6;

/// Which part of a longer message this is, 9.2.3.24.1 and 9.2.3.24.8.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub reference: u16,
    pub of: u8,
    /// From 1.
    pub part: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alphabet {
    Gsm,
    Ucs2,
    /// Bytes for a program, or a compressed text: nothing to read.
    Data,
}

/// SMS-DELIVER, 9.2.2.1.
#[derive(Clone, Debug)]
pub struct Deliver<'a> {
    pub from: Who,
    /// By the clock of the service centre, in seconds since 1970. 0 if it makes no sense.
    pub sent: u32,
    pub alphabet: Alphabet,
    pub part: Option<Part>,
    /// "Type 0": whoever gets it shall confirm and discard it, 9.2.3.9.
    pub silent: bool,
    /// The user data without its header, from the septet or octet `first` on, of `units` in all.
    data: &'a [u8],
    first: usize,
    units: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Delivered,
    /// The service centre goes on trying.
    Trying,
    Failed,
}

/// SMS-STATUS-REPORT, 9.2.2.3.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub reference: u8,
    pub to: Who,
    pub status: Status,
}

#[derive(Clone, Debug)]
pub enum Pdu<'a> {
    Deliver(Deliver<'a>),
    Report(Report),
    /// Something of our own that lies in the store.
    Other,
}

/// Bytes from their hexadecimal digits. `None` if it is anything else, or too long.
#[must_use]
pub fn unhex(line: &str, out: &mut [u8; MAX]) -> Option<usize> {
    let (pairs, rest) = line.trim().as_bytes().as_chunks::<2>();
    if !rest.is_empty() || pairs.is_empty() || pairs.len() > MAX {
        return None;
    }
    for (b, [h, l]) in out.iter_mut().zip(pairs) {
        let digit = |c: u8| (c as char).to_digit(16);
        *b = (digit(*h)? << 4 | digit(*l)?) as u8;
    }
    Some(pairs.len())
}

struct In<'a>(&'a [u8]);

impl<'a> In<'a> {
    fn byte(&mut self) -> Option<u8> {
        let (b, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(*b)
    }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (b, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(b)
    }
    /// An address, 9.1.2.5: how many useful half octets, the type, and these.
    fn address(&mut self) -> Option<Who> {
        let (n, kind) = (usize::from(self.byte()?), self.byte()?);
        // At most 10 octets.
        if n > 20 {
            return None;
        }
        let b = self.take(n.div_ceil(2))?;
        let mut who = Who::new();
        match kind >> 4 & 7 {
            // A name, in septets.
            5 => {
                let mut letters = Septets::default();
                for i in 0..n * 4 / 7 {
                    if let Some(c) = gsm::septet(b, i).and_then(|s| letters.next(s)) {
                        _ = who.push(c);
                    }
                }
                Some(who.trim_end().try_into().unwrap_or_default())
            }
            kind => {
                if kind == 1 {
                    _ = who.push('+');
                }
                for i in 0..n {
                    let d = b[i / 2] >> (i % 2 * 4) & 15;
                    // 24.008, table 10.5.118: what is behind the ten digits.
                    _ = who.push(char::from(*b"0123456789*#abc".get(usize::from(d))?));
                }
                Some(who)
            }
        }
    }
    /// 9.2.3.11. The outer `None`: it is cut off.
    fn time(&mut self) -> Option<Option<u32>> {
        let b = self.take(7)?;
        Some(time(b))
    }
}

/// Two digits, the low half first.
fn two(b: u8) -> Option<u32> {
    let (tens, ones) = (u32::from(b & 15), u32::from(b >> 4));
    (tens < 10 && ones < 10).then_some(tens * 10 + ones)
}

fn time(b: &[u8]) -> Option<u32> {
    let mut f = [0; 6];
    for (f, b) in f.iter_mut().zip(b) {
        *f = two(*b)?;
    }
    let zone = *b.get(6)?;
    // Quarters of an hour; bit 3 is the sign.
    let quarters = i32::try_from(two(zone & !8)?).ok()?;
    let [year, month, day, hour, minute, second] = f;
    seconds(year, month, day, hour, minute, second, if zone & 8 != 0 { -quarters } else { quarters })
}

/// Seconds since 1970 of a local time with two digits of the year, so many quarters of an hour east of Greenwich.
#[must_use]
pub fn seconds(year: u32, month: u32, day: u32, hour: u32, minute: u32, second: u32, quarters: i32) -> Option<u32> {
    let ok = year < 100 && (1..=12).contains(&month) && (1..=31).contains(&day);
    if !ok || hour > 23 || minute > 59 || second > 60 || quarters.abs() > 56 {
        return None;
    }
    // Days since 1 March 2000, with years that begin in March. Up to 2100 every fourth one is long.
    let y = i64::from(year) - i64::from(month < 3);
    let m = (month + 9) % 12;
    let days = y * 365 + y.div_euclid(4) + i64::from((m * 153 + 2) / 5 + day) - 1;
    let local = (days + 11_017) * 86_400 + i64::from(hour * 3600 + minute * 60 + second);
    u32::try_from(local - i64::from(quarters) * 900).ok()
}

/// 23.038, section 4.
fn alphabet(dcs: u8) -> Alphabet {
    let by_two_bits = |bits: u8| match bits & 3 {
        0 | 3 => Alphabet::Gsm,
        1 => Alphabet::Data,
        _ => Alphabet::Ucs2,
    };
    match dcs >> 4 {
        // Compressed.
        0..=7 if dcs & 0x20 != 0 => Alphabet::Data,
        0..=7 => by_two_bits(dcs >> 2),
        // Something waits: a voice message, a fax.
        0xE => Alphabet::Ucs2,
        0xF if dcs & 4 != 0 => Alphabet::Data,
        // Reserved groups are to be taken for the plain alphabet.
        _ => Alphabet::Gsm,
    }
}

/// A message as a store of the modem gives it: the service centre, then a message of `len` octets, which is the number
/// that stands before it (27.005, 3.1). `None` if it does not fit that number or makes no sense.
#[must_use]
pub fn parse(all: &[u8], len: usize) -> Option<Pdu<'_>> {
    let mut i = In(all);
    let centre = i.byte()?;
    i.take(centre.into())?;
    if i.0.len() != len {
        return None;
    }
    let first = i.byte()?;
    let headed = first & 0x40 != 0;
    match first & 3 {
        0 => {
            let from = i.address()?;
            let (pid, dcs) = (i.byte()?, i.byte()?);
            let sent = i.time()?.unwrap_or(0);
            let (alphabet, units) = (alphabet(dcs), usize::from(i.byte()?));
            let octets = if alphabet == Alphabet::Gsm { (units * 7).div_ceil(8) } else { units };
            // Some modems fill the field up.
            let data = i.0.get(..octets)?;
            if octets > USER {
                return None;
            }
            let (part, first) = match headed {
                false => (None, 0),
                true => header(data, alphabet)?,
            };
            let silent = pid == 0x40;
            Some(Pdu::Deliver(Deliver { from, sent, alphabet, part, silent, data, first, units }))
        }
        2 => {
            let (reference, to) = (i.byte()?, i.address()?);
            i.time()?;
            i.time()?;
            let status = match i.byte()? {
                0..=0x1F => Status::Delivered,
                0x20..=0x3F => Status::Trying,
                _ => Status::Failed,
            };
            Some(Pdu::Report(Report { reference, to, status }))
        }
        _ => Some(Pdu::Other),
    }
}

/// The header of the user data, 9.2.3.24: which part it is, and the first unit behind it.
fn header(data: &[u8], alphabet: Alphabet) -> Option<(Option<Part>, usize)> {
    let len = usize::from(*data.first()?);
    let mut i = In(data.get(1..=len)?);
    let mut part = None;
    while let (Some(id), Some(n)) = (i.byte(), i.byte()) {
        let Some(b) = i.take(n.into()) else { break };
        let p = match (id, b) {
            (0, &[r, of, part]) => Part { reference: r.into(), of, part },
            (8, &[r, s, of, part]) => Part { reference: u16::from_be_bytes([r, s]), of, part },
            _ => continue,
        };
        // Others are to be ignored, and the last one counts.
        if p.part != 0 && p.part <= p.of {
            part = Some(p);
        }
    }
    let octets = len + 1;
    let first = if alphabet == Alphabet::Gsm { (octets * 8).div_ceil(7) } else { octets };
    Some((part.filter(|p| p.of > 1), first))
}

impl Deliver<'_> {
    /// The letters of this part. `units` goes from one part to the next, see [`Units`].
    pub fn letters(&self, units: &mut Units, mut f: impl FnMut(char)) {
        match self.alphabet {
            Alphabet::Gsm => {
                let mut letters = Septets::default();
                for s in (self.first..self.units).map_while(|i| gsm::septet(self.data, i)) {
                    letters.next(s).into_iter().for_each(&mut f);
                }
            }
            Alphabet::Ucs2 => {
                let data = self.data.get(self.first..).unwrap_or(&[]);
                for u in data.as_chunks::<2>().0 {
                    units.next(u16::from_be_bytes(*u)).into_iter().flatten().for_each(&mut f);
                }
            }
            Alphabet::Data => {}
        }
    }
}

/// Whether this can be called or written to: digits, perhaps with a plus in front.
#[must_use]
pub fn is_number(s: &str) -> bool {
    let digits = s.strip_prefix('+').unwrap_or(s);
    (1..=20).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit())
}

/// A text of ours, cut into as many messages as it needs.
#[derive(Clone, Copy, Debug)]
pub struct Submit<'t> {
    text: &'t str,
    ucs2: bool,
    of: u8,
}

/// Septets or units of 16 bits.
fn cost(c: char, ucs2: bool) -> usize {
    match gsm::septets(c) {
        _ if ucs2 => c.len_utf16(),
        Some((None, _)) => 1,
        _ => 2,
    }
}

impl<'t> Submit<'t> {
    /// `None` if it is empty or needs more than 255 messages.
    #[must_use]
    pub fn new(text: &'t str) -> Option<Self> {
        let ucs2 = text.chars().any(|c| gsm::septets(c).is_none());
        let all: usize = text.chars().map(|c| cost(c, ucs2)).sum();
        let mut s = Self { text, ucs2, of: 1 };
        if all == 0 {
            return None;
        }
        if all > if ucs2 { 70 } else { 160 } {
            let (mut rest, mut n) = (text, 0u8);
            while !rest.is_empty() {
                rest = &rest[s.cut(rest)..];
                n = n.checked_add(1)?;
            }
            s.of = n;
        }
        Some(s)
    }

    #[must_use]
    pub fn parts(&self) -> u8 {
        self.of
    }

    /// Whether one letter was not in the small alphabet, so that a message holds less than half as many.
    #[must_use]
    pub fn is_wide(&self) -> bool {
        self.ucs2
    }

    /// How much of a text goes into one part of several. No letter is split, also not one of two units.
    fn cut(&self, text: &str) -> usize {
        let mut room: usize = if self.ucs2 { 67 } else { 153 };
        let fits = |(_, c): &(usize, char)| {
            let left = room.checked_sub(cost(*c, self.ucs2));
            room = left.unwrap_or(0);
            left.is_some()
        };
        text.char_indices().take_while(fits).last().map_or(0, |(i, c)| i + c.len_utf8())
    }

    /// Part `i`, from 0.
    fn part(&self, i: u8) -> &'t str {
        if self.of == 1 {
            return self.text;
        }
        let mut rest = self.text;
        for _ in 0..i {
            rest = &rest[self.cut(rest)..];
        }
        &rest[..self.cut(rest)]
    }

    /// SMS-SUBMIT, 9.2.2.2, with the service centre of the SIM in front of it. The octets of all; the number that the
    /// modem wants to know leaves out the first. `None` for a number that is none.
    #[must_use]
    pub fn write(&self, to: &str, reference: u8, i: u8, report: bool, out: &mut [u8; MAX]) -> Option<usize> {
        let digits = to.strip_prefix('+').unwrap_or(to);
        if !is_number(to) || i >= self.of {
            return None;
        }
        out.fill(0);
        let headed = self.of > 1;
        // The type, a validity as one number, whether a report is wanted, whether there is a header.
        out[1] = 1 | 2 << 3 | u8::from(report) << 5 | u8::from(headed) << 6;
        // The modem gives the reference itself: out[2] stays 0.
        out[3] = digits.len() as u8;
        out[4] = if to.starts_with('+') { 0x91 } else { 0x81 };
        let number = &mut out[5..5 + digits.len().div_ceil(2)];
        number.fill(0xF0);
        for (i, d) in digits.bytes().map(|d| d - b'0').enumerate() {
            let b = &mut number[i / 2];
            *b = if i % 2 == 0 { *b & 0xF0 | d } else { *b & 0x0F | d << 4 };
        }
        let at = 5 + digits.len().div_ceil(2);
        out[at + 1] = if self.ucs2 { 8 } else { 0 };
        // One day, 9.2.3.12.1: 12 hours and 24 half hours.
        out[at + 2] = 167;
        let (data, text) = (at + 4, self.part(i));
        if headed {
            out[data..data + HEAD].copy_from_slice(&[5, 0, 3, reference, self.of, i + 1]);
        }
        let head = if headed { HEAD } else { 0 };
        let (units, octets) = if self.ucs2 {
            let mut n = head;
            for u in text.encode_utf16() {
                out.get_mut(data + n..data + n + 2)?.copy_from_slice(&u.to_be_bytes());
                n += 2;
            }
            (n, n)
        } else {
            let mut n = (head * 8).div_ceil(7);
            for c in text.chars() {
                let (escape, s) = gsm::septets(c)?;
                for s in escape.into_iter().chain([s]) {
                    gsm::put_septet(&mut out[data..], n, s).then_some(())?;
                    n += 1;
                }
            }
            (n, (n * 7).div_ceil(8))
        };
        out[at + 3] = u8::try_from(units).ok()?;
        Some(data + octets)
    }
}
