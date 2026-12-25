//! Network time: SNTP (RFC 4330 and 5905), and how sure the result is.
//!
//! Answers are not signed, so anybody on the way can shift them. The checks
//! here find old and foreign answers and absurd times, not a skilled liar;
//! asking several servers ([`agree`]) makes it harder. A large change of a
//! clock that was set before is reported ([`Time::surprising`]), so that the
//! app can ask.
//!
//! **Servers.** The owner can set them. The default must be one that allows
//! this use, and that rules out `pool.ntp.org`: its rules for vendors
//! (www.ntppool.org/vendors.html, read 2026-12-25) say never to use its
//! general names as a default in a product; an open source project gets names
//! of its own on request. Until HandOS has some, [`POOL`] is `None` and
//! [`DEFAULT`] is Google's public service, whose FAQ
//! (developers.google.com/time/faq) allows use in products. It spreads leap
//! seconds over a day, so do not mix it with other servers.
//!
//! **Manners** (they come from the pool's rules): ask at most every 30
//! minutes, usually once a day, at a random moment; stop when told to
//! ([`Error::Refused`]); look the name up again for each query.

use embassy_time::{Duration, Instant, with_timeout};
use embedded_nal_async::ConnectedUdp;
use hand_vault::Random;

pub const PORT: u16 = 123;

/// Names from the NTP Pool for HandOS. The owner has to apply for them.
pub const POOL: Option<[&str; 4]> = None;

/// The servers to ask if the owner has not set others.
pub const DEFAULT: [&str; 4] = match POOL {
    Some(names) => names,
    None => ["time1.google.com", "time2.google.com", "time3.google.com", "time4.google.com"],
};

/// 2026-12-01: no real time is before this software.
const EARLIEST: u64 = 1_796_083_200;
/// Seconds from 1900, where NTP counts from, to 1970.
const FROM_1900: u64 = 2_208_988_800;
const PACKET: usize = 48;
/// One answer that took longer says too little.
const MAX_TRIP_US: u64 = 2_000_000;
/// Limit for the server's own doubt, as in RFC 5905 ("MAXDIST" 1.5 s).
const MAX_DOUBT_US: u64 = 1_500_000;
/// How wrong a crystal may run, in millionths; for the age of a measurement.
const DRIFT: u64 = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Timeout,
    /// Sending or receiving failed.
    Socket,
    NoRandom,
    /// Not an answer to our question, or not one that makes sense.
    Nonsense,
    /// The server itself does not know the time.
    NotInStep,
    /// The server asks to leave it alone: do not ask it again today.
    Refused,
    /// The servers contradict each other.
    Disagree,
}

/// The time at one moment of this device's own clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Time {
    /// Microseconds since 1970, UTC.
    pub unix_us: u64,
    /// When that was.
    pub at: Instant,
    /// The true time is at most so far away, if the server is honest.
    pub doubt_us: u64,
}

impl Time {
    pub fn now(&self) -> u64 {
        self.unix_us.saturating_add(self.age())
    }

    fn age(&self) -> u64 {
        Instant::now().saturating_duration_since(self.at).as_micros()
    }

    /// The doubt now: it grows with the age of the measurement.
    pub fn doubt_now(&self) -> u64 {
        self.doubt_us.saturating_add(self.age() / 1_000_000 * DRIFT)
    }

    /// Whether this is far from what a clock says that was set before, with
    /// `doubt_us` for that clock. Ask the owner before believing it: the time
    /// decides which certificates are good.
    pub fn surprising(&self, clock_us: u64, doubt_us: u64) -> bool {
        let allowed = self.doubt_now().saturating_add(doubt_us).saturating_add(60_000_000);
        self.now().abs_diff(clock_us) > allowed
    }
}

fn u32_at(b: &[u8; PACKET], at: usize) -> u32 {
    let mut w = [0; 4];
    w.copy_from_slice(&b[at..at + 4]);
    u32::from_be_bytes(w)
}

fn u64_at(b: &[u8; PACKET], at: usize) -> u64 {
    u64::from(u32_at(b, at)) << 32 | u64::from(u32_at(b, at + 4))
}

/// Microseconds since 1970. The 32 bits of seconds start again in 2036; what
/// would be before this software is after that.
fn to_unix(stamp: u64) -> Option<u64> {
    let mut s = (stamp >> 32).saturating_sub(FROM_1900);
    if s < EARLIEST {
        s = (stamp >> 32) + (1 << 32) - FROM_1900;
    }
    // Nobody will use this in sixty years.
    let us = ((stamp & 0xffff_ffff) * 1_000_000) >> 32;
    (s < EARLIEST + 60 * 365 * 86_400).then_some(s * 1_000_000 + us)
}

/// Seconds in 16.16 to microseconds.
fn short(v: u32) -> u64 {
    (u64::from(v) * 1_000_000) >> 16
}

/// The question. All its fields are empty except a random number where our
/// time would be: the server gives it back, which shows that the answer
/// belongs to this question, and it does not tell the server what our clock
/// says.
fn question(mark: u64) -> [u8; PACKET] {
    let mut b = [0; PACKET];
    // Version 4, from a client.
    b[0] = 4 << 3 | 3;
    b[40..].copy_from_slice(&mark.to_be_bytes());
    b
}

/// The time at the moment the answer arrived, `trip` microseconds after the
/// question, and the doubt.
fn evaluate(answer: &[u8], mark: u64, trip: u64) -> Result<(u64, u64), Error> {
    let b: &[u8; PACKET] = answer.first_chunk().ok_or(Error::Nonsense)?;
    let (leap, version, mode, stratum) = (b[0] >> 6, b[0] >> 3 & 7, b[0] & 7, b[1]);
    if mode != 4 || !(3..=4).contains(&version) || u64_at(b, 24) != mark {
        return Err(Error::Nonsense);
    }
    if stratum == 0 {
        // A "kiss of death": a word instead of a time.
        return Err(match &b[12..16] {
            b"RATE" | b"DENY" | b"RSTR" => Error::Refused,
            _ => Error::NotInStep,
        });
    }
    if stratum > 15 || leap == 3 {
        return Err(Error::NotInStep);
    }
    let (received, sent) = (u64_at(b, 32), u64_at(b, 40));
    let (Some(received), Some(sent)) = (to_unix(received), to_unix(sent)) else { return Err(Error::Nonsense) };
    let held = sent.checked_sub(received).ok_or(Error::Nonsense)?;
    // More time in the server than between question and answer.
    let way = trip.checked_sub(held).ok_or(Error::Nonsense)?;
    let doubt = short(u32_at(b, 4)) / 2 + short(u32_at(b, 8));
    if doubt > MAX_DOUBT_US {
        return Err(Error::NotInStep);
    }
    // The answer was on its way for between none and all of `way`.
    Ok((sent + way / 2, doubt + way / 2 + 1))
}

/// Ask one server over a socket that is connected to its port [`PORT`].
pub async fn ask(socket: &mut impl ConnectedUdp, random: &mut impl Random) -> Result<Time, Error> {
    let mut mark = [0; 8];
    random.fill(&mut mark).map_err(|_| Error::NoRandom)?;
    let mark = u64::from_be_bytes(mark);
    let start = Instant::now();
    socket.send(&question(mark)).await.map_err(|_| Error::Socket)?;
    let limit = Duration::from_micros(MAX_TRIP_US);
    let mut b = [0; PACKET];
    loop {
        let left = limit.checked_sub(start.elapsed()).ok_or(Error::Timeout)?;
        let got = with_timeout(left, socket.receive_into(&mut b)).await.map_err(|_| Error::Timeout)?;
        let n = got.map_err(|_| Error::Socket)?;
        let at = Instant::now();
        let trip = at.saturating_duration_since(start).as_micros();
        match evaluate(&b[..n.min(PACKET)], mark, trip) {
            // Late answers to older questions, and strangers who guess.
            Err(Error::Nonsense) => {}
            Err(e) => return Err(e),
            Ok((unix_us, doubt_us)) => return Ok(Time { unix_us, at, doubt_us }),
        }
    }
}

/// One time out of the answers of several servers: the span in which most of
/// them agree. More than half must, so with two servers both.
pub fn agree(times: &[Time]) -> Result<Time, Error> {
    let at = times.iter().map(|t| t.at).max().ok_or(Error::Timeout)?;
    // All as they were at one moment.
    let span = |t: &Time| {
        let age = at.saturating_duration_since(t.at).as_micros();
        let (mid, doubt) = (t.unix_us.saturating_add(age), t.doubt_us.saturating_add(age / 1_000_000 * DRIFT));
        (mid.saturating_sub(doubt), mid.saturating_add(doubt))
    };
    // The common part starts where one of the spans starts.
    let count = |from: u64| times.iter().map(span).filter(move |s| s.0 <= from && from <= s.1);
    let best = times.iter().map(|t| span(t).0).max_by_key(|from| count(*from).count()).ok_or(Error::Timeout)?;
    if count(best).count() * 2 <= times.len() {
        return Err(Error::Disagree);
    }
    let end = count(best).map(|s| s.1).min().unwrap_or(best);
    let half = (end - best) / 2;
    Ok(Time { unix_us: best + half, at, doubt_us: half + 1 })
}

/// When to ask again, in seconds from now. `failed` counts failures since the
/// last success; `random` spreads the devices over time.
pub fn wait(last: Option<Error>, failed: u32, random: u32) -> u32 {
    const HALF_HOUR: u32 = 1800;
    const DAY: u32 = 86_400;
    let base = match last {
        None => DAY - HALF_HOUR,
        Some(Error::Refused) => DAY,
        // 1, 2, 4, … minutes while a clock is badly needed: other servers of
        // the list each time, so none is asked often.
        Some(_) => (60u32 << failed.clamp(1, 7).saturating_sub(1)).min(2 * HALF_HOUR),
    };
    base + random % (base / 8).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARK: u64 = 0x0123_4567_89ab_cdef;
    /// 2027-01-01 00:00:00.5
    const T: u64 = (1_798_761_600 + FROM_1900) << 32 | 1 << 31;

    fn answer() -> [u8; PACKET] {
        let mut b = [0; PACKET];
        (b[0], b[1]) = (4 << 3 | 4, 2);
        // 1/4 s to the source, 1/16 s of doubt there.
        b[4..8].copy_from_slice(&0x4000u32.to_be_bytes());
        b[8..12].copy_from_slice(&0x1000u32.to_be_bytes());
        b[24..32].copy_from_slice(&MARK.to_be_bytes());
        b[32..40].copy_from_slice(&T.to_be_bytes());
        // Held for 1/8 s.
        b[40..].copy_from_slice(&(T + (1 << 29)).to_be_bytes());
        b
    }

    #[test]
    fn time_and_doubt() {
        // 0.225 s in all, of which 0.1 on the way.
        let (t, doubt) = evaluate(&answer(), MARK, 225_000).unwrap();
        assert_eq!(t, 1_798_761_600_000_000 + 500_000 + 125_000 + 50_000);
        assert_eq!(doubt, 125_000 + 62_500 + 50_000 + 1);
    }

    #[test]
    fn what_is_refused() {
        let with = |at: usize, v: &[u8]| {
            let mut b = answer();
            b[at..at + v.len()].copy_from_slice(v);
            evaluate(&b, MARK, 225_000).unwrap_err()
        };
        assert_eq!(evaluate(&answer()[..47], MARK, 225_000), Err(Error::Nonsense));
        assert_eq!(evaluate(&answer(), MARK + 1, 225_000), Err(Error::Nonsense));
        // Held for longer than the whole trip.
        assert_eq!(evaluate(&answer(), MARK, 124_999), Err(Error::Nonsense));
        // A question, version 7, not in step, no source.
        assert_eq!(with(0, &[4 << 3 | 3]), Error::Nonsense);
        assert_eq!(with(0, &[7 << 3 | 4]), Error::Nonsense);
        assert_eq!(with(0, &[3 << 6 | 4 << 3 | 4]), Error::NotInStep);
        assert_eq!(with(1, &[16]), Error::NotInStep);
        // Two seconds of doubt.
        assert_eq!(with(8, &(2u32 << 16).to_be_bytes()), Error::NotInStep);
        // Before this software, and sent before it was received.
        assert_eq!(with(40, &((1_700_000_000 + FROM_1900) << 32).to_be_bytes()), Error::Nonsense);
        assert_eq!(with(40, &(T - 1_000_000).to_be_bytes()), Error::Nonsense);
        assert_eq!(with(40, &[0; 8]), Error::Nonsense);
        let kiss = |word: &[u8]| {
            let mut b = answer();
            b[1] = 0;
            b[12..16].copy_from_slice(word);
            evaluate(&b, MARK, 225_000).unwrap_err()
        };
        assert_eq!(kiss(b"RATE"), Error::Refused);
        assert_eq!(kiss(b"DENY"), Error::Refused);
        assert_eq!(kiss(b"INIT"), Error::NotInStep);
    }

    #[test]
    fn after_2036() {
        // 2036-02-07 06:28:16, second 0 of the next era, and one before.
        assert_eq!(to_unix(0), Some(2_085_978_496_000_000));
        assert_eq!(to_unix(0xffff_ffff << 32), Some(2_085_978_495_000_000));
        assert_eq!(to_unix((EARLIEST + FROM_1900) << 32), Some(EARLIEST * 1_000_000));
        // What lies before this software would be in the next century.
        assert_eq!(to_unix((EARLIEST + FROM_1900 - 1) << 32), None);
    }

    fn time(unix_us: u64, doubt_us: u64) -> Time {
        Time { unix_us, at: Instant::from_ticks(0), doubt_us }
    }

    #[test]
    fn several_servers() {
        let agreed = |t: &[Time]| agree(t).map(|t| (t.unix_us, t.doubt_us));
        assert_eq!(agreed(&[time(1000, 10)]), Ok((1000, 11)));
        // 990..=1010 and 1000..=1040 share 1000..=1010.
        assert_eq!(agreed(&[time(1000, 10), time(1020, 20)]), Ok((1005, 6)));
        // One liar among three is outvoted, one of two is not.
        assert_eq!(agreed(&[time(9000, 10), time(1000, 10), time(1020, 20)]), Ok((1005, 6)));
        assert_eq!(agreed(&[time(9000, 10), time(1000, 10)]), Err(Error::Disagree));
        assert_eq!(agreed(&[time(9000, 10), time(8000, 1), time(1000, 10), time(1020, 20)]), Err(Error::Disagree));
        assert_eq!(agreed(&[]), Err(Error::Timeout));
        // An older answer counts with its age.
        let late = Time { at: Instant::from_ticks(0) + Duration::from_micros(500), ..time(1500, 10) };
        assert_eq!(agreed(&[late, time(1000, 10)]), Ok((1500, 11)));
    }

    #[test]
    fn manners() {
        for r in [0, 1, u32::MAX, 12_345] {
            assert!((84_000..97_000).contains(&wait(None, 0, r)));
            assert!(wait(Some(Error::Refused), 1, r) >= 86_400);
            assert!((60..70).contains(&wait(Some(Error::Timeout), 1, r)));
            assert!((3600..4100).contains(&wait(Some(Error::Timeout), 50, r)));
        }
        // `0.pool.ntp.org` and `0.us.pool.ntp.org` are not for products.
        assert!(DEFAULT.iter().all(|s| !s.ends_with("pool.ntp.org") || s.contains("handos")));
    }

    #[test]
    fn large_changes() {
        let t = Time { at: Instant::now(), ..time(1_798_761_600_000_000, 50_000) };
        assert!(!t.surprising(1_798_761_600_000_000 + 30_000_000, 0));
        assert!(!t.surprising(1_798_761_600_000_000 + 90_000_000, 40_000_000));
        assert!(t.surprising(1_798_761_600_000_000 - 90_000_000, 0));
    }
}
