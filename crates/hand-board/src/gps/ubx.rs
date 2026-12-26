//! Messages from the receiver: framing, and the binary ones.
use super::nmea::{self, Nmea};
use super::time::Utc;

/// Room for the satellite list with 63 entries. The receiver tracks fewer.
pub const MAX_PAYLOAD: usize = 8 + 12 * 63;
/// Marks, class, number, length before the payload, two sum bytes after it.
const OVERHEAD: usize = 8;
const BUFFER: usize = MAX_PAYLOAD + OVERHEAD;

/// The sum over class, number, length and payload (M10 interface 3.4).
fn sum(data: &[u8]) -> [u8; 2] {
    data.iter().fold([0, 0], |[a, b], byte| {
        let a = a.wrapping_add(*byte);
        [a, b.wrapping_add(a)]
    })
}

/// Builds a frame around `payload` in `buffer`, which must have 8 bytes more than that. `None` if it has not.
pub fn frame<'b>(class: u8, id: u8, payload: &[u8], buffer: &'b mut [u8]) -> Option<&'b [u8]> {
    let end = 6 + payload.len();
    let out = buffer.get_mut(..end + 2)?;
    let [low, high] = u16::try_from(payload.len()).ok()?.to_le_bytes();
    out[..6].copy_from_slice(&[0xB5, 0x62, class, id, low, high]);
    out[6..end].copy_from_slice(payload);
    let sum = sum(&out[2..end]);
    out[end..].copy_from_slice(&sum);
    Some(out)
}

/// One message.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Message<'a> {
    Fix(Pvt),
    Satellites(Satellites<'a>),
    /// To a message that asked for something.
    Answer {
        class: u8,
        id: u8,
        accepted: bool,
    },
    /// To an assistance message. `reason` is 0 when it was used; 1 means that the receiver needs the time first
    /// (M10 interface 3.13.1).
    AssistAnswer {
        id: u8,
        reason: u8,
    },
    Nmea(Nmea),
    /// Any other binary message with a correct sum.
    Other {
        class: u8,
        id: u8,
        payload: &'a [u8],
    },
}

/// The kind of fix.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Fix {
    #[default]
    None,
    /// The time only.
    Time,
    /// Without height.
    Flat,
    Full,
}

/// The receiver's solution, once per second: NAV-PVT (M10 interface 3.15.11).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pvt {
    /// `None` until the receiver is sure of date, time and leap seconds.
    pub utc: Option<Utc>,
    /// The same before it is sure of the leap seconds, which may take 12 minutes: good enough for a track, but not
    /// for a clock.
    pub utc_nearly: Option<Utc>,
    /// One standard deviation of the time.
    pub time_accuracy_ns: u32,
    /// The receiver has checked the time against a second source.
    pub time_confirmed: bool,
    /// [`Fix::None`] unless the receiver itself calls the position good.
    pub fix: Fix,
    /// Degrees times 10,000,000, north and east positive. Only meaningful with [`Pvt::has_position`].
    pub latitude_e7: i32,
    pub longitude_e7: i32,
    /// Above mean sea level.
    pub height_mm: i32,
    /// The receiver's estimates of its errors: radius on the ground, and height.
    pub accuracy_mm: u32,
    pub height_accuracy_mm: u32,
    pub speed_mm_s: i32,
    /// Direction of movement in degrees times 100,000 from north. Useless at walking pace.
    pub course_e5: i32,
    pub speed_accuracy_mm_s: u32,
    /// Position dilution of precision, times 100.
    pub pdop_e2: u16,
    pub satellites: u8,
}

impl Pvt {
    pub fn has_position(&self) -> bool {
        matches!(self.fix, Fix::Flat | Fix::Full)
    }

    /// Kilometres per hour, times 10.
    pub fn speed_kmh_e1(&self) -> u16 {
        u16::try_from(u64::from(self.speed_mm_s.unsigned_abs()) * 36 / 1000).unwrap_or(u16::MAX)
    }

    /// The direction of movement in whole degrees from north. `None` at rest, at walking pace, and when the speed is
    /// not much more than its error.
    pub fn course(&self) -> Option<u16> {
        let speed = self.speed_mm_s.unsigned_abs();
        let moves = speed >= 1500 && speed / 2 > self.speed_accuracy_mm_s;
        moves.then_some(self.course_e5.div_euclid(100_000).rem_euclid(360) as u16)
    }

    fn parse(p: &[u8; 92]) -> Self {
        let u4 = |at: usize| u32::from_le_bytes([p[at], p[at + 1], p[at + 2], p[at + 3]]);
        let i4 = |at: usize| u4(at).cast_signed();
        let u2 = |at: usize| u16::from_le_bytes([p[at], p[at + 1]]);
        let (latitude_e7, longitude_e7) = (i4(28), i4(24));
        let on_earth = latitude_e7.unsigned_abs() <= 900_000_000 && longitude_e7.unsigned_abs() <= 1_800_000_000;
        // Bit 0 of `flags`: within the receiver's own limits. Bit 0 of `flags3`: position not valid.
        let good = p[21] & 1 != 0 && u2(78) & 1 == 0 && on_earth;
        let utc = Utc::new(u2(4), [p[6], p[7], p[8], p[9], p[10]], i4(16));
        Self {
            // Date valid, time valid, no doubt about whole seconds. Without the last bit the time looks right and may
            // be wrong by seconds (MIA manual 3.7.3).
            utc: utc.filter(|_| p[11] & 0b111 == 0b111),
            utc_nearly: utc.filter(|_| p[11] & 0b11 == 0b11),
            time_accuracy_ns: u4(12),
            // Bit 5, "confirmation is available", is only for older receivers (M10 interface 3.15.11).
            time_confirmed: p[22] & 0b1100_0000 == 0b1100_0000,
            fix: match p[20] {
                2 if good => Fix::Flat,
                3 | 4 if good => Fix::Full,
                5 => Fix::Time,
                _ => Fix::None,
            },
            latitude_e7,
            longitude_e7,
            height_mm: i4(36),
            accuracy_mm: u4(40),
            height_accuracy_mm: u4(44),
            speed_mm_s: i4(60),
            course_e5: i4(64),
            speed_accuracy_mm_s: u4(68),
            pdop_e2: u2(76),
            satellites: p[23],
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum System {
    Gps,
    Sbas,
    Galileo,
    BeiDou,
    Qzss,
    Glonass,
    Other(u8),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Satellite {
    pub system: System,
    pub number: u8,
    /// Signal strength in dB-Hz. 0: not heard. From some 30 on it is good.
    pub signal: u8,
    /// Degrees above the horizon, and from north. `None` when not known.
    pub elevation: Option<i8>,
    pub azimuth: Option<u16>,
    /// It takes part in the fix.
    pub used: bool,
}

/// The satellites that are heard or expected: NAV-SAT (M10 interface 3.15.13).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Satellites<'a>(&'a [u8]);

impl Satellites<'_> {
    pub fn iter(&self) -> impl Iterator<Item = Satellite> + '_ {
        self.0.as_chunks::<12>().0.iter().map(|s| {
            let elevation = s[3].cast_signed();
            let known = (-90..=90).contains(&elevation);
            let azimuth = u16::from_le_bytes([s[4], s[5]]);
            Satellite {
                // M10 interface 1.5.2.
                system: match s[0] {
                    0 => System::Gps,
                    1 => System::Sbas,
                    2 => System::Galileo,
                    3 => System::BeiDou,
                    5 => System::Qzss,
                    6 => System::Glonass,
                    other => System::Other(other),
                },
                number: s[1],
                signal: s[2],
                elevation: known.then_some(elevation),
                azimuth: (known && azimuth <= 360).then_some(azimuth),
                used: s[8] & 1 << 3 != 0,
            }
        })
    }

    pub fn len(&self) -> usize {
        self.0.len() / 12
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// What the bytes at the start of the buffer are.
enum Found {
    /// Nothing that starts here can be a message.
    Garbage,
    /// Perhaps one that is not complete.
    Wait,
    /// A message of this length.
    Good(usize),
}

/// Cuts a stream of bytes into messages. Damaged ones are dropped, and one that was swallowed by a damaged one before
/// it is found again.
#[derive(Clone, Debug)]
pub struct Decoder {
    buffer: [u8; BUFFER],
    /// The part of the buffer in use.
    from: usize,
    to: usize,
    dropped: u32,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    #[must_use]
    pub const fn new() -> Self {
        Self { buffer: [0; BUFFER], from: 0, to: 0, dropped: 0 }
    }

    /// Bytes that belonged to no message. A few at the start are normal; when it grows, the line is bad.
    pub fn dropped(&self) -> u32 {
        self.dropped
    }

    /// Takes the next bytes and calls `emit` for each message that is complete with them.
    pub fn take(&mut self, mut data: &[u8], mut emit: impl FnMut(Message<'_>)) {
        while !data.is_empty() {
            if self.from > 0 {
                self.buffer.copy_within(self.from..self.to, 0);
                self.to -= self.from;
                self.from = 0;
            }
            // Never zero: a message that would not fit is not waited for.
            let count = data.len().min(BUFFER - self.to);
            self.buffer[self.to..self.to + count].copy_from_slice(&data[..count]);
            self.to += count;
            data = &data[count..];
            loop {
                let rest = &self.buffer[self.from..self.to];
                match look(rest) {
                    Found::Wait => break,
                    Found::Good(length) => {
                        if let Some(message) = understand(&rest[..length]) {
                            emit(message);
                        }
                        self.from += length;
                    }
                    Found::Garbage => {
                        self.from += 1;
                        self.dropped = self.dropped.saturating_add(1);
                    }
                }
            }
        }
    }
}

fn look(data: &[u8]) -> Found {
    match data {
        [] | [0xB5] => Found::Wait,
        [b'$', ..] => match data.iter().take(nmea::MAX_SENTENCE).position(|b| *b == b'\n') {
            Some(end) if nmea::is_sentence(&data[..=end]) => Found::Good(end + 1),
            None if data.len() < nmea::MAX_SENTENCE => Found::Wait,
            _ => Found::Garbage,
        },
        [0xB5, 0x62, rest @ ..] => {
            let [_, _, low, high, ..] = rest else { return Found::Wait };
            let length = usize::from(u16::from_le_bytes([*low, *high]));
            if length > MAX_PAYLOAD {
                return Found::Garbage;
            }
            match data.get(..length + OVERHEAD) {
                None => Found::Wait,
                Some(all) if sum(&all[2..length + 6]) == all[length + 6..] => Found::Good(length + OVERHEAD),
                Some(_) => Found::Garbage,
            }
        }
        _ => Found::Garbage,
    }
}

/// `data` is a whole message with a correct sum.
fn understand(data: &[u8]) -> Option<Message<'_>> {
    if data[0] == b'$' {
        return Nmea::parse(data).map(Message::Nmea);
    }
    let (class, id, payload) = (data[2], data[3], &data[6..data.len() - 2]);
    Some(match (class, id, payload) {
        (0x01, 0x07, _) if let Ok(payload) = payload.try_into() => Message::Fix(Pvt::parse(payload)),
        (0x01, 0x35, [_, _, _, _, 1, count, _, _, list @ ..]) if list.len() == 12 * usize::from(*count) => {
            Message::Satellites(Satellites(list))
        }
        (0x05, answer @ (0 | 1), [class, id]) => Message::Answer { class: *class, id: *id, accepted: answer == 1 },
        (0x13, 0x60, [used, 0, reason, id, _, _, _, _]) => {
            // "Not used" without a reason still must not look like a success.
            Message::AssistAnswer { id: *id, reason: if *used == 1 { 0 } else { (*reason).max(1) } }
        }
        _ => Message::Other { class, id, payload },
    })
}
