//! Finds the keys of a keyboard: its HID service, the report map in it, and the
//! places that send reports with keys.
//!
//! The answers come from outside. Each list has to go on behind where the last
//! one ended, so that every search ends, and nothing is asked for outside of the
//! service.

use crate::guard::{Guard, INPUTS, Lost};
use bt_hci_transport::Transport;
use hand_hid::Map;

/// No attribute is longer.
const MAP: usize = 512;
/// So many places for reports a keyboard may have, of whatever kind.
const PLACES: usize = 16;
/// So many HID services are tried: one keyboard may be several devices.
const SERVICES: usize = 4;

const SERVICE: [u8; 2] = 0x2800u16.to_le_bytes();
const CHARACTERISTIC: [u8; 2] = 0x2803u16.to_le_bytes();
const HID: [u8; 2] = 0x1812u16.to_le_bytes();
const REPORT: u16 = 0x2a4d;
const REPORT_MAP: u16 = 0x2a4b;
const NOTIFY_WHAT: u16 = 0x2902;
const WHICH_REPORT: u16 = 0x2908;
/// Of a characteristic: it tells by itself.
const TELLS: u8 = 0x10;
/// It is an input, and neither lamps nor settings.
const INPUT: u8 = 1;

/// Where the keys come from, and what they mean.
#[derive(Clone, Copy)]
pub struct Plan {
    pub map: Map,
    /// The place, zero for none, and the number of the report in the map.
    pub inputs: [(u16, u8); INPUTS],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Lost,
    /// It said no: the code.
    No(u8),
    /// An answer that is none.
    Nonsense,
    NoKeyboard,
}

impl From<Lost> for Error {
    fn from(_: Lost) -> Self {
        Self::Lost
    }
}

/// A question that begins with `what` and two numbers.
fn question(what: u8, a: u16, b: u16) -> [u8; 5] {
    let ([a, b], [c, d]) = (a.to_le_bytes(), b.to_le_bytes());
    [what, a, b, c, d]
}

fn le(b: &[u8]) -> u16 {
    match *b {
        [a, b, ..] => u16::from_le_bytes([a, b]),
        _ => 0,
    }
}

/// Without an error, what follows the first byte.
fn body(answer: &[u8]) -> Result<&[u8], Error> {
    match answer {
        [1, _, _, _, why] => Err(Error::No(*why)),
        [_, body @ ..] => Ok(body),
        [] => Err(Error::Nonsense),
    }
}

/// There is nothing (more) between those two.
const NOTHING: Error = Error::No(0x0a);

pub async fn find<T: Transport>(guard: &Guard<T>) -> Result<Plan, Error> {
    // Longer answers save questions. If it cannot, it says no.
    guard.ask(&[0x02, crate::guard::LONGEST as u8, 0], |_| ()).await?;
    let mut from = 1;
    for _ in 0..SERVICES {
        let mut ask = [0; 9];
        ask[..5].copy_from_slice(&question(0x06, from, 0xffff));
        ask[5..7].copy_from_slice(&SERVICE);
        ask[7..].copy_from_slice(&HID);
        let first = |a: &[u8]| Ok(body(a)?.first_chunk::<4>().map(|r| (le(r), le(&r[2..]))));
        let (start, end) = match guard.ask(&ask, first).await? {
            Ok(Some((s, e))) if s >= from && e >= s => (s, e),
            Ok(_) => return Err(Error::Nonsense),
            Err(NOTHING) => break,
            Err(e) => return Err(e),
        };
        match service(guard, start, end).await {
            Err(Error::NoKeyboard) => {}
            r => return r,
        }
        match end.checked_add(1) {
            Some(next) => from = next,
            None => break,
        }
    }
    Err(Error::NoKeyboard)
}

/// Its places for reports: where the value is, and where the last thing that
/// belongs to it.
#[derive(Default)]
struct Places {
    all: [(u16, u16); PLACES],
    n: usize,
    /// The last one ends before the next begins, whatever that is.
    open: bool,
    map: Option<u16>,
}

impl Places {
    /// One answer to the question for characteristics from `at` on. Where the
    /// next question begins, if there is more.
    fn read(&mut self, body: &[u8], at: u16, end: u16) -> Result<Option<u16>, Error> {
        let (len, list) = body.split_first().ok_or(Error::Nonsense)?;
        let len = usize::from(*len);
        // The names are 2 or 16 bytes long.
        if (len != 7 && len != 21) || list.len() < len {
            return Err(Error::Nonsense);
        }
        let mut next = at;
        for c in list.chunks_exact(len) {
            let (place, tells, value) = (le(c), c[2] & TELLS != 0, le(&c[3..]));
            if place < next || value <= place || value > end {
                return Err(Error::Nonsense);
            }
            if core::mem::take(&mut self.open) {
                self.all[self.n - 1].1 = place - 1;
            }
            match (len, le(&c[5..])) {
                (7, REPORT_MAP) if self.map.is_none() => self.map = Some(value),
                (7, REPORT) if tells && self.n < PLACES => {
                    self.all[self.n] = (value, end);
                    (self.n, self.open) = (self.n + 1, true);
                }
                _ => {}
            }
            next = value;
            if value == end {
                return Ok(None);
            }
            next += 1;
        }
        Ok(Some(next))
    }
}

async fn service<T: Transport>(guard: &Guard<T>, start: u16, end: u16) -> Result<Plan, Error> {
    let mut places = Places::default();
    let mut at = Some(start);
    while let Some(from) = at {
        let mut ask = [0; 7];
        ask[..5].copy_from_slice(&question(0x08, from, end));
        ask[5..].copy_from_slice(&CHARACTERISTIC);
        at = match guard.ask(&ask, |a| places.read(body(a)?, from, end)).await? {
            Ok(next) => next.filter(|n| *n <= end),
            Err(NOTHING) => None,
            Err(e) => return Err(e),
        };
    }
    let map = read_map(guard, places.map.ok_or(Error::NoKeyboard)?).await?;
    let mut plan = Plan { map, inputs: [(0, 0); INPUTS] };
    let mut n = 0;
    for &(value, last) in places.all.iter().take(places.n) {
        let (switch, which) = about(guard, value, last).await?;
        let id = match which {
            Some(place) => {
                let read = |a: &[u8]| Ok(body(a)?.first_chunk::<2>().copied());
                match guard.ask(&question(0x0a, place, 0)[..3], read).await? {
                    Ok(Some([id, INPUT])) => id,
                    Ok(Some(_)) => continue,
                    Ok(None) => return Err(Error::Nonsense),
                    Err(e) => return Err(e),
                }
            }
            // With one report, some do not say which it is.
            None => 0,
        };
        let known = plan.inputs[..n].iter().any(|i| i.1 == id);
        if let Some(switch) = switch
            && plan.map.reports().any(|r| r == id)
            && !known
            && n < INPUTS
        {
            // It may have something to tell at once.
            guard.open_too(value);
            guard.ask(&question(0x12, switch, 1), |a| body(a).map(drop)).await??;
            plan.inputs[n] = (value, id);
            n += 1;
        }
    }
    if n == 0 { Err(Error::NoKeyboard) } else { Ok(plan) }
}

async fn read_map<T: Transport>(guard: &Guard<T>, place: u16) -> Result<Map, Error> {
    let mut map = [0; MAP];
    let mut len = 0;
    loop {
        let ask = question(if len == 0 { 0x0a } else { 0x0c }, place, len as u16);
        let part = guard.ask(if len == 0 { &ask[..3] } else { &ask }, |a| {
            let part = body(a)?;
            let to = map.get_mut(len..len + part.len()).ok_or(Error::Nonsense)?;
            to.copy_from_slice(part);
            Ok(part.len())
        });
        match part.await? {
            Ok(n) => {
                len += n;
                // A full answer is no shorter than this, whatever was agreed.
                if n < 22 || len == MAP {
                    break;
                }
            }
            // Nothing is there, or it was not long enough to be asked so.
            Err(Error::No(0x07 | 0x0b)) if len > 0 => break,
            Err(e) => return Err(e),
        }
    }
    Map::parse(&map[..len]).map_err(|_| Error::NoKeyboard)
}

/// What belongs to a place: the one that switches its reports on, and the one
/// that says which report it is.
async fn about<T: Transport>(guard: &Guard<T>, value: u16, last: u16) -> Result<(Option<u16>, Option<u16>), Error> {
    let (mut switch, mut which) = (None, None);
    let mut at = value.checked_add(1).filter(|a| *a <= last);
    while let Some(from) = at {
        let read = |a: &[u8]| {
            let (format, list) = body(a)?.split_first().ok_or(Error::Nonsense)?;
            let len = match format {
                1 => 4,
                2 => 18,
                _ => return Err(Error::Nonsense),
            };
            let mut next = from;
            for d in list.chunks_exact(len) {
                let place = le(d);
                if place < next || place > last {
                    return Err(Error::Nonsense);
                }
                match (len, le(&d[2..])) {
                    (4, NOTIFY_WHAT) => switch = Some(place),
                    (4, WHICH_REPORT) => which = Some(place),
                    _ => {}
                }
                if place == last {
                    return Ok(None);
                }
                next = place + 1;
            }
            if next == from { Err(Error::Nonsense) } else { Ok(Some(next)) }
        };
        at = match guard.ask(&question(0x04, from, last), read).await? {
            Ok(next) => next,
            Err(NOTHING) => None,
            Err(e) => return Err(e),
        };
    }
    Ok((switch, which))
}
