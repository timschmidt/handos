//! Help for the receiver, so that it needs seconds instead of half a minute for its first fix.
//!
//! * [`time`] and [`position`] from the device's own memory. The time is needed at every start, see [`super`].
//! * **AssistNow Offline**: orbits for up to 5 weeks ahead, as a file of UBX-MGA-ANO messages, one per satellite and
//!   day (MIA manual 3.12.3). u-blox gives them only to holders of a token, by HTTP; four weeks of GPS are about 70 kB.
//!   HandOS keeps the file as it is. At a start, pass it through a [`super::Decoder`] and send what [`for_today`]
//!   accepts, after the time. The first fix then takes about 2 s in good reception (MIA DS table 2).
//!
//! Position and time tell where somebody is. Neither leaves the device through this module, and a request for
//! AssistNow *Offline* contains no position. AssistNow *Online* would.
use super::time::Date;
use super::ubx::{Message, frame};

const MGA: u8 = 0x13;
const ANO: u8 = 0x20;
const INI: u8 = 0x40;

/// Whether this message from an assistance file is orbit data for a day near `today` (within `days` before or after:
/// 0 for a file with data for every day, 1 for every second or third day).
///
/// It is also the gate for the file: everything else in it is refused, so a file cannot change the receiver's settings.
/// Send an accepted message on with [`super::frame`].
#[must_use]
pub fn for_today(message: &Message<'_>, today: Date, days: u32) -> bool {
    // M10 interface 3.13.2: type 0, version 0, satellite, system, year since 2000, month, day.
    let Message::Other { class: MGA, id: ANO, payload } = message else { return false };
    let [0, 0, _, _, year, month, day, ..] = payload else { return false };
    payload.len() == 76
        && Date::new(2000 + u16::from(*year), *month, *day)
            .is_some_and(|date| (date.days() - today.days()).unsigned_abs() <= days)
}

/// The time now, to be sent first (M10 interface 3.13.9.3). `unix_ms` may be wrong by `uncertainty_ms`; be honest: a
/// time that is worse than stated makes the receiver slower than none. `None` outside the years 2024 to 2099.
pub fn time(unix_ms: i64, uncertainty_ms: u32, buffer: &mut [u8; 32]) -> Option<&[u8]> {
    let date = date_of(unix_ms)?;
    let of_day = unix_ms.rem_euclid(86_400_000) as u32;
    let mut p = [0; 24];
    p[0] = 0x10;
    // Valid on receipt. Leap seconds not known: the receiver has its own number.
    p[3] = 0x80;
    p[4..6].copy_from_slice(&date.year.to_le_bytes());
    p[6] = date.month;
    p[7] = date.day;
    p[8] = (of_day / 3_600_000) as u8;
    p[9] = (of_day / 60_000 % 60) as u8;
    p[10] = (of_day / 1000 % 60) as u8;
    p[12..16].copy_from_slice(&(of_day % 1000 * 1_000_000).to_le_bytes());
    // Sending takes 8 ms.
    let uncertainty_ms = uncertainty_ms.saturating_add(10);
    let seconds = u16::try_from(uncertainty_ms / 1000).unwrap_or(u16::MAX);
    p[16..18].copy_from_slice(&seconds.to_le_bytes());
    p[20..24].copy_from_slice(&(uncertainty_ms % 1000 * 1_000_000).to_le_bytes());
    frame(MGA, INI, &p, buffer)
}

/// Where the device probably is, in degrees times 10,000,000 (M10 interface 3.13.9.2). `accuracy_m` must cover how far
/// it may have moved since. `None` for a place that is not on Earth.
pub fn position(
    (latitude_e7, longitude_e7): (i32, i32),
    height_m: i16,
    accuracy_m: u32,
    buffer: &mut [u8; 28],
) -> Option<&[u8]> {
    if latitude_e7.unsigned_abs() > 900_000_000 || longitude_e7.unsigned_abs() > 1_800_000_000 {
        return None;
    }
    let mut p = [0; 20];
    p[0] = 0x01;
    p[4..8].copy_from_slice(&latitude_e7.to_le_bytes());
    p[8..12].copy_from_slice(&longitude_e7.to_le_bytes());
    p[12..16].copy_from_slice(&(i32::from(height_m) * 100).to_le_bytes());
    p[16..20].copy_from_slice(&accuracy_m.saturating_mul(100).to_le_bytes());
    frame(MGA, INI, &p, buffer)
}

/// How far from its last place the device may be by now, for [`position`]: an aeroplane makes 300 m in a second. `None`
/// if that says nothing any more.
#[must_use]
pub fn reach(accuracy_m: u32, age_s: u64) -> Option<u32> {
    const USELESS_M: u32 = 3_000_000;
    let moved = u32::try_from(age_s).ok()?.checked_mul(300)?;
    accuracy_m.checked_add(moved).filter(|r| *r <= USELESS_M)
}

/// The day of a Unix time in milliseconds.
#[must_use]
pub fn date_of(unix_ms: i64) -> Option<Date> {
    let day = i32::try_from(unix_ms.div_euclid(86_400_000)).ok()?;
    let year = u16::try_from(1970 + i64::from(day) * 400 / 146_097).ok()?;
    // The estimate may be one year too high in January or too low in December.
    let year = [year.checked_add(1)?, year, year.checked_sub(1)?]
        .into_iter()
        .find(|y| Date::new(*y, 1, 1).is_some_and(|first| first.days() <= day))?;
    let month = (1..=12).rev().find(|m| Date::new(year, *m, 1).is_some_and(|first| first.days() <= day))?;
    Date::new(year, month, u8::try_from(day - Date::new(year, month, 1)?.days() + 1).ok()?)
}
