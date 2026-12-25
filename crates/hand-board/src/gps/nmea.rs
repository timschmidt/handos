//! NMEA sentences, the receiver's default output. HandOS asks for UBX instead, which says how accurate it is; these
//! three are read for the time before the receiver is configured, and for other receivers. Formats: M10 interface 2.7.
use super::time::{Date, Utc};

/// The standard says 82 characters; the receiver may send more with high precision switched on.
pub(super) const MAX_SENTENCE: usize = 120;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NmeaTime {
    pub hour: u8,
    pub minute: u8,
    /// Up to 60.
    pub second: u8,
    pub millisecond: u16,
}

pub type NmeaDate = Date;

/// Positions are in degrees times 10,000,000, north and east positive.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Nmea {
    /// RMC. Date, time and position, each only if the sentence has it. `valid` is the receiver's own word.
    Minimum { valid: bool, date: Option<NmeaDate>, time: Option<NmeaTime>, position: Option<(i32, i32)> },
    /// GGA. `quality` 0 is "no fix". Height above mean sea level.
    Position {
        quality: u8,
        position: Option<(i32, i32)>,
        satellites: u8,
        /// Horizontal dilution of precision, times 100.
        hdop_e2: Option<u32>,
        height_mm: Option<i32>,
    },
    /// GSV, the first of a set: how many satellites of one system are in view.
    InView { system: [u8; 2], count: u8 },
}

/// Whether this is `$...*hh\r\n` with a correct sum.
pub(super) fn is_sentence(data: &[u8]) -> bool {
    let Some(data) = data.strip_prefix(b"$") else { return false };
    let Some((body, [b'*', high, low, b'\r', b'\n'])) = data.split_last_chunk::<5>() else { return false };
    let digit = |c: u8| (c as char).to_digit(16);
    let sum = body.iter().fold(0, |sum, b| sum ^ b);
    let printable = body.iter().all(|b| (0x20..0x7F).contains(b) && *b != b'$' && *b != b'*');
    printable && digit(*high).zip(digit(*low)).is_some_and(|(h, l)| h << 4 | l == u32::from(sum))
}

impl Nmea {
    /// `data` has passed [`is_sentence`].
    pub(super) fn parse(data: &[u8]) -> Option<Self> {
        let body = data.get(1..data.len().checked_sub(5)?)?;
        let mut fields = body.split(|b| *b == b',');
        // Two letters for the system, three for the sentence.
        let [t0, t1, kind @ ..] = fields.next()? else { return None };
        // A sentence that ends early lacks its last fields; they count as empty.
        let mut next = || fields.next().unwrap_or(b"");
        match kind {
            b"RMC" => {
                let (time, status) = (time(next()), next());
                let position = position([next(), next(), next(), next()]);
                let (_speed, _course) = (next(), next());
                let date = date(next());
                Some(Self::Minimum { valid: status == b"A", date, time, position })
            }
            b"GGA" => {
                let _time = next();
                let position = position([next(), next(), next(), next()]);
                let quality = decimal(next(), 0)?;
                let satellites = decimal(next(), 0).unwrap_or(0);
                let hdop = decimal(next(), 2);
                let (height, unit) = (next(), next());
                Some(Self::Position {
                    quality: u8::try_from(quality).ok()?,
                    position,
                    satellites: u8::try_from(satellites).ok()?,
                    hdop_e2: hdop.and_then(|h| u32::try_from(h).ok()),
                    height_mm: decimal(height, 3).filter(|_| unit == b"M").and_then(|h| i32::try_from(h).ok()),
                })
            }
            b"GSV" => {
                let (_sentences, first, count) = (next(), decimal(next(), 0)?, decimal(next(), 0)?);
                (first == 1).then_some(Self::InView { system: [*t0, *t1], count: u8::try_from(count).ok()? })
            }
            _ => None,
        }
    }

    /// The time of an RMC sentence. Without any word about its accuracy: good to a second or so.
    #[must_use]
    pub fn utc(&self) -> Option<Utc> {
        let Self::Minimum { valid: true, date: Some(d), time: Some(t), .. } = self else { return None };
        Utc::new(d.year, [d.month, d.day, t.hour, t.minute, t.second], i32::from(t.millisecond) * 1_000_000)
    }
}

/// A number with up to `places` digits behind the point, times 10 to the power of `places`. Further digits are cut off.
fn decimal(field: &[u8], places: usize) -> Option<i64> {
    let (negative, digits) = match field {
        [b'-', rest @ ..] => (true, rest),
        _ => (false, field),
    };
    let mut parts = digits.splitn(2, |b| *b == b'.');
    let (whole, fraction) = (parts.next()?, parts.next().unwrap_or(b""));
    if whole.is_empty() || whole.len() > 9 || !whole.iter().chain(fraction).all(u8::is_ascii_digit) {
        return None;
    }
    let shown = fraction.iter().copied().chain(core::iter::repeat(b'0')).take(places);
    let value = whole.iter().copied().chain(shown).fold(0, |value, digit| value * 10 + i64::from(digit - b'0'));
    Some(if negative { -value } else { value })
}

fn two(field: &[u8]) -> Option<u8> {
    match field {
        [a @ b'0'..=b'9', b @ b'0'..=b'9'] => Some((a - b'0') * 10 + b - b'0'),
        _ => None,
    }
}

/// `hhmmss.ss`
fn time(field: &[u8]) -> Option<NmeaTime> {
    let (hour, minute, second) = (two(field.get(..2)?)?, two(field.get(2..4)?)?, two(field.get(4..6)?)?);
    let millisecond = match field.get(6..)? {
        [] => 0,
        // As a number without its whole part.
        [b'.', fraction @ ..] if fraction.iter().all(u8::is_ascii_digit) => {
            fraction.iter().chain(b"000").take(3).fold(0, |value, digit| value * 10 + u16::from(digit - b'0'))
        }
        _ => return None,
    };
    (hour < 24 && minute < 60 && second <= 60).then_some(NmeaTime { hour, minute, second, millisecond })
}

/// `ddmmyy`
fn date(field: &[u8]) -> Option<Date> {
    if field.len() != 6 {
        return None;
    }
    Date::new(2000 + u16::from(two(&field[4..])?), two(&field[2..4])?, two(&field[..2])?)
}

/// `ddmm.mmmmm`, N or S, `dddmm.mmmmm`, E or W.
fn position([latitude, north, longitude, east]: [&[u8]; 4]) -> Option<(i32, i32)> {
    let latitude = angle(latitude, 2, 90)?;
    let longitude = angle(longitude, 3, 180)?;
    let sign = |field: &[u8], plus: u8, minus: u8| match field {
        [c] if *c == plus => Some(1),
        [c] if *c == minus => Some(-1),
        _ => None,
    };
    Some((latitude * sign(north, b'N', b'S')?, longitude * sign(east, b'E', b'W')?))
}

fn angle(field: &[u8], degree_digits: usize, limit: i64) -> Option<i32> {
    // Exactly two digits before the point, or the degrees were cut at the wrong place.
    if field.len() < degree_digits + 2 || field.get(degree_digits + 2).is_some_and(|b| *b != b'.') {
        return None;
    }
    let (degrees, minutes) = field.split_at(degree_digits);
    let (degrees, minutes) = (decimal(degrees, 0)?, decimal(minutes, 7)?);
    if degrees < 0 || !(0..600_000_000).contains(&minutes) {
        return None;
    }
    let value = degrees * 10_000_000 + (minutes + 30) / 60;
    (value <= limit * 10_000_000).then_some(value as i32)
}
