//! All positions here are made up: a point in the South Pacific, far from any coast.
use std::cell::RefCell;
use std::collections::VecDeque;
use std::convert::Infallible;
use std::future::pending;
use std::rc::Rc;

use embedded_io_async::{ErrorType, Read, Write};
use hand_board::gps::config::{Settings, Tracking};
use hand_board::gps::{
    Clock, Date, Decoder, Error, Fix, Gps, MAX_PAYLOAD, Message, Nmea, Pvt, System, Utc, assist, frame,
};

use crate::block_on;
use crate::sim::{Dice, Time};

/// The receiver's end of the UART: answers settings like the MIA-M10Q (M10 interface 3.9, 3.10.5).
#[derive(Default)]
struct Receiver {
    out: VecDeque<u8>,
    seen: Vec<u8>,
    /// The next so many requests get lost.
    deaf: u32,
    refuses: bool,
    /// Key and value of everything that was set.
    settings: Vec<(u32, u8)>,
}

#[derive(Clone, Default)]
struct Uart(Rc<RefCell<Receiver>>);

impl ErrorType for Uart {
    type Error = Infallible;
}

impl Read for Uart {
    async fn read(&mut self, data: &mut [u8]) -> Result<usize, Infallible> {
        let count = {
            let out = &mut self.0.borrow_mut().out;
            let count = out.len().min(data.len()).min(23);
            data.iter_mut().zip(out.drain(..count)).for_each(|(to, from)| *to = from);
            count
        };
        if count == 0 { pending().await } else { Ok(count) }
    }
}

impl Write for Uart {
    async fn write(&mut self, data: &[u8]) -> Result<usize, Infallible> {
        self.0.borrow_mut().seen.extend(data);
        Ok(data.len())
    }

    async fn flush(&mut self) -> Result<(), Infallible> {
        let mut this = self.0.borrow_mut();
        let seen = std::mem::take(&mut this.seen);
        let [0xB5, 0x62, 0x06, 0x8A, low, high, rest @ ..] = seen.as_slice() else { return Ok(()) };
        if this.deaf > 0 {
            this.deaf -= 1;
            return Ok(());
        }
        let payload = &rest[..usize::from(u16::from_le_bytes([*low, *high]))];
        assert_eq!(payload[..4], [0, 1, 0, 0], "only the RAM layer");
        let settings = payload[4..].chunks(5).map(|e| (u32::from_le_bytes(e[..4].try_into().unwrap()), e[4]));
        let accepted = !this.refuses;
        if accepted {
            this.settings = settings.collect();
        }
        this.out.extend(ubx(0x05, u8::from(accepted), &[0x06, 0x8A]));
        Ok(())
    }
}

/// The sum written the long way round, as in the manual.
fn ubx(class: u8, id: u8, payload: &[u8]) -> Vec<u8> {
    let mut data = vec![class, id];
    data.extend((payload.len() as u16).to_le_bytes());
    data.extend(payload);
    let (mut a, mut b) = (0_u32, 0_u32);
    for byte in &data {
        a = (a + u32::from(*byte)) % 256;
        b = (b + a) % 256;
    }
    [vec![0xB5, 0x62], data, vec![a as u8, b as u8]].concat()
}

fn sentence(body: &str) -> Vec<u8> {
    format!("${body}*{:02X}\r\n", body.bytes().fold(0, |a, b| a ^ b)).into_bytes()
}

/// 48.5° S, 123.25° W; 1 June 2030, 12:34:56.
fn pvt() -> [u8; 92] {
    let mut p = [0; 92];
    p[4..6].copy_from_slice(&2030_u16.to_le_bytes());
    p[6..12].copy_from_slice(&[6, 1, 12, 34, 56, 0b111]);
    p[12..16].copy_from_slice(&25_u32.to_le_bytes());
    p[16..20].copy_from_slice(&(-1500_i32).to_le_bytes());
    p[20..24].copy_from_slice(&[3, 1, 0b1100_0000, 14]);
    p[24..28].copy_from_slice(&(-1_232_500_000_i32).to_le_bytes());
    p[28..32].copy_from_slice(&(-485_000_000_i32).to_le_bytes());
    p[36..40].copy_from_slice(&1234_i32.to_le_bytes());
    p[40..44].copy_from_slice(&2500_u32.to_le_bytes());
    p[44..48].copy_from_slice(&4100_u32.to_le_bytes());
    p[76..78].copy_from_slice(&142_u16.to_le_bytes());
    p
}

fn fix(payload: &[u8; 92]) -> Pvt {
    let mut found = None;
    Decoder::new().take(&ubx(1, 7, payload), |m| {
        if let Message::Fix(pvt) = m {
            found = Some(pvt);
        }
    });
    found.unwrap()
}

fn count(data: &[u8]) -> usize {
    let mut count = 0;
    Decoder::new().take(data, |_| count += 1);
    count
}

/// UBX-MON-VER as a poll is the example that is printed everywhere: B5 62 0A 04 00 00 0E 34.
#[test]
fn frames_have_the_known_sum() {
    let mut buffer = [0; 8];
    assert_eq!(frame(0x0A, 0x04, &[], &mut buffer).unwrap(), [0xB5, 0x62, 0x0A, 0x04, 0, 0, 0x0E, 0x34]);
    assert!(frame(0x0A, 0x04, &[1], &mut buffer).is_none());
    let payload: Vec<u8> = (0..=255).collect();
    let mut buffer = [0; 300];
    assert_eq!(frame(1, 2, &payload, &mut buffer).unwrap(), ubx(1, 2, &payload));
}

#[test]
fn a_fix_has_everything() {
    let p = fix(&pvt());
    assert_eq!((p.fix, p.latitude_e7, p.longitude_e7), (Fix::Full, -485_000_000, -1_232_500_000));
    assert_eq!(
        (p.height_mm, p.accuracy_mm, p.height_accuracy_mm, p.pdop_e2, p.satellites),
        (1234, 2500, 4100, 142, 14)
    );
    // 1 June 2030, 12:34:56 UTC, minus 1.5 us.
    assert_eq!(p.utc, Some(Utc { unix_ns: 1_906_547_696_000_000_000 - 1500 }));
    assert!(p.time_confirmed && p.has_position());
}

#[test]
fn doubt_is_not_hidden() {
    for (byte, value, position, time) in [
        (21, 0, false, true),     // outside the limits
        (78, 1, false, true),     // marked as invalid
        (20, 0, false, true),     // no fix
        (20, 5, false, true),     // time only
        (31, 0x7F, false, true),  // not on Earth
        (11, 0b011, true, false), // seconds not certain
        (11, 0b110, true, false), // date not certain
        (6, 13, true, false),     // no such month
        (10, 60, true, false),    // leap second
    ] {
        let mut payload = pvt();
        payload[byte] = value;
        let p = fix(&payload);
        assert_eq!((p.has_position(), p.utc.is_some()), (position, time), "byte {byte} = {value}");
        // Of the three bits only that of the leap seconds may be missing.
        assert_eq!(p.utc_nearly.is_some(), time || (byte, value) == (11, 0b011), "byte {byte} = {value}");
    }
}

/// 36 km/h are 10 m/s.
#[test]
fn speed_and_course() {
    for (speed, error, course, kmh, degrees) in [
        (10_000, 200, 27_050_000, 360, Some(270)),
        (10_000, 200, -9_000_000, 360, Some(270)),
        (10_000, 200, 36_000_000, 360, Some(0)),
        (10_000, 6_000, 9_000_000, 360, None),
        (1_000, 100, 9_000_000, 36, None),
        (-1_000, 100, 9_000_000, 36, None),
        (i32::MIN, 0, 0, u16::MAX, Some(0)),
    ] {
        let mut p = pvt();
        p[60..64].copy_from_slice(&i32::to_le_bytes(speed));
        p[64..68].copy_from_slice(&i32::to_le_bytes(course));
        p[68..72].copy_from_slice(&u32::to_le_bytes(error));
        let p = fix(&p);
        assert_eq!((p.speed_kmh_e1(), p.course()), (kmh, degrees), "{speed} {error} {course}");
    }
}

#[test]
fn satellites() {
    let mut payload = vec![0, 0, 0, 0, 1, 3, 0, 0];
    payload.extend([0, 12, 41, 60, 10, 1, 0, 0, 1 << 3, 0, 0, 0]);
    payload.extend([2, 7, 0, 0x9C, 0, 0, 0, 0, 0, 0, 0, 0]);
    payload.extend([9, 1, 20, 0xFB, 0x68, 1, 0, 0, 0, 0, 0, 0]);
    let mut list = vec![];
    Decoder::new().take(&ubx(1, 0x35, &payload), |m| {
        let Message::Satellites(s) = m else { panic!("{m:?}") };
        assert_eq!(s.len(), 3);
        list = s.iter().collect();
    });
    assert_eq!((list[0].system, list[0].number, list[0].signal), (System::Gps, 12, 41));
    assert_eq!((list[0].elevation, list[0].azimuth, list[0].used), (Some(60), Some(266), true));
    assert_eq!((list[1].system, list[1].elevation, list[1].azimuth), (System::Galileo, None, None));
    assert_eq!((list[2].system, list[2].elevation, list[2].azimuth), (System::Other(9), Some(-5), Some(360)));
    // The count must fit the length.
    payload[5] = 4;
    Decoder::new().take(&ubx(1, 0x35, &payload), |m| assert!(matches!(m, Message::Other { .. })));
}

#[test]
fn sentences() {
    let read = |body: &str| {
        let mut found = None;
        Decoder::new().take(&sentence(body), |m| {
            if let Message::Nmea(n) = m {
                found = Some(n);
            }
        });
        found
    };
    let rmc = read("GNRMC,123456.25,A,4830.00000,S,12315.00000,W,0.1,,010630,,,A,V").unwrap();
    let Nmea::Minimum { valid: true, position, .. } = rmc else { panic!("{rmc:?}") };
    assert_eq!(position, Some((-485_000_000, -1_232_500_000)));
    assert_eq!(rmc.utc(), Some(Utc { unix_ns: 1_906_547_696_250_000_000 }));

    let empty = read("GNRMC,,V,,,,,,,,,,N,V").unwrap();
    assert_eq!(empty, Nmea::Minimum { valid: false, date: None, time: None, position: None });
    assert_eq!(empty.utc(), None);

    assert_eq!(
        read("GNGGA,123456.00,4830.00000,S,12315.00000,W,1,12,0.98,-1.5,M,-20.0,M,,"),
        Some(Nmea::Position {
            quality: 1,
            position: Some((-485_000_000, -1_232_500_000)),
            satellites: 12,
            hdop_e2: Some(98),
            height_mm: Some(-1500),
        })
    );
    assert_eq!(read("GPGSV,3,1,11,01,02,003,04"), Some(Nmea::InView { system: *b"GP", count: 11 }));
    assert_eq!(read("GPGSV,3,2,11,01,02,003,04"), None);
    // Minutes above 59, degrees above 90, letters where digits belong, no hemisphere.
    for bad in
        ["4860.0,S,12315.0,W", "9100.0,S,12315.0,W", "48x0.0,S,12315.0,W", "4830.0,,12315.0,W", "4830.0,S,2315.0,W"]
    {
        let Some(Nmea::Minimum { position, .. }) = read(&format!("GNRMC,123456,A,{bad},,,010630")) else { panic!() };
        assert_eq!(position, None, "{bad}");
    }
}

/// Garbage before, between and after, in pieces of any size: every good message arrives, once and in order.
#[test]
fn a_stream_in_pieces() {
    let mut dice = Dice(9);
    for _ in 0..300 {
        let (mut stream, mut expected) = (vec![], vec![]);
        for id in 0..20 {
            if dice.below(2) == 0 {
                // Garbage that may begin a message, but does not contain a whole one.
                stream.extend((0..dice.below(6)).map(|_| [0xB5, 0x62, b'$', 0, 7][dice.below(5) as usize]));
            }
            let payload: Vec<u8> = (0..dice.below(40)).map(|_| dice.roll() as u8).collect();
            stream.extend(ubx(0x77, id, &payload));
            expected.push((id, payload));
        }
        // Enough behind the last one that a false start cannot hide it.
        stream.extend([0; MAX_PAYLOAD + 8]);
        let (mut found, mut decoder, mut rest) = (vec![], Decoder::new(), stream.as_slice());
        while !rest.is_empty() {
            let (part, left) = rest.split_at((1 + dice.below(90) as usize).min(rest.len()));
            decoder.take(part, |m| {
                if let Message::Other { class: 0x77, id, payload } = m {
                    found.push((id, payload.to_vec()));
                }
            });
            rest = left;
        }
        assert_eq!(found, expected);
    }
}

#[test]
fn damage_of_every_kind() {
    let mut samples = vec![ubx(1, 7, &pvt()), ubx(5, 1, &[6, 0x8A]), ubx(0x13, 0x60, &[1, 0, 0, 0x20, 0, 0, 0, 0])];
    samples.push(sentence("GNRMC,123456.25,A,4830.00000,S,12315.00000,W,0.1,,010630,,,A,V"));
    samples.push(sentence("GNGGA,123456.00,4830.00000,S,12315.00000,W,1,12,0.98,-1.5,M,-20.0,M,,"));
    for sample in &samples {
        assert_eq!(count(sample), 1);
        hand_testkit::adversarial::prefixes(sample, |part| {
            assert_eq!(count(part), usize::from(part.len() == sample.len()))
        });
        for bit in 0..sample.len() * 8 {
            let mut bad = sample.clone();
            bad[bit / 8] ^= 1 << (bit % 8);
            // A changed case of the sum's letters is the one thing that is still the same sentence.
            let same = sample[0] == b'$' && bad.eq_ignore_ascii_case(sample) && bit / 8 + 4 >= sample.len();
            assert_eq!(count(&bad), usize::from(same), "bit {bit}");
        }
    }
    // Pure noise with many beginnings in it, and sentences with a correct sum around noise.
    let mut dice = Dice(11);
    for _ in 0..3000 {
        let noise: Vec<u8> = (0..dice.below(2000))
            .map(|_| {
                if dice.below(4) == 0 {
                    [0xB5, 0x62, b'$', b'\n', 0, 1][dice.below(6) as usize]
                } else {
                    dice.roll() as u8
                }
            })
            .collect();
        count(&noise);
        let fields: String =
            (0..dice.below(90)).map(|_| b"0123456789.,-NSEWMA"[dice.below(19) as usize] as char).collect();
        for kind in ["GNRMC,", "GNGGA,", "GPGSV,"] {
            count(&sentence(&format!("{kind}{fields}")));
        }
        let mut payload = pvt();
        payload.iter_mut().for_each(|b| *b = if dice.below(3) == 0 { dice.roll() as u8 } else { *b });
        let p = fix(&payload);
        assert!(!p.has_position() || p.latitude_e7.unsigned_abs() <= 900_000_000);
        let _ = Clock::default().time(&p, dice.roll());
    }
}

/// Against counting day by day.
#[test]
fn dates() {
    let leap = |y: u16| y.is_multiple_of(4) && !y.is_multiple_of(100) || y.is_multiple_of(400);
    let mut day = 0;
    for year in 1970..2101_u16 {
        for (month, length) in (1..).zip([31, if leap(year) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31])
        {
            for d in 1..=length {
                let date = Date::new(year, month, d);
                assert_eq!(date.is_some(), (2024..2100).contains(&year));
                if let Some(date) = date {
                    assert_eq!(date.days(), day);
                    assert_eq!(assist::date_of(i64::from(day) * 86_400_000), Some(date));
                    assert_eq!(assist::date_of(i64::from(day) * 86_400_000 + 86_399_999), Some(date));
                }
                day += 1;
            }
            assert!(Date::new(year, month, length + 1).is_none());
        }
    }
    for ms in [i64::MIN, -1, 0, i64::MAX] {
        assert_eq!(assist::date_of(ms), None);
    }
}

#[test]
fn time_comes_with_its_uncertainty() {
    let second = 1_906_547_696_000_000_000;
    let p = fix(&pvt());
    let mut clock = Clock::default();
    // With a pulse 80 ms before the message.
    clock.pulse(5_000_000);
    let sample = clock.time(&p, 5_080_000).unwrap();
    assert_eq!((sample.utc.unix_ns, sample.at_us, sample.uncertainty_ns), (second, 5_000_000, 75 + 20_000));
    // The pulse is used up. Without one, half a second; the truth, 80 ms, lies within.
    let sample = clock.time(&p, 6_080_000).unwrap();
    let truth = second + 80_000_000;
    assert!((sample.utc.unix_ns - truth).unsigned_abs() <= sample.uncertainty_ns);
    assert_eq!(sample.uncertainty_ns, 500_000_075);
    // One that is too old, or in the future, belongs to another second.
    for pulse in [5_000_000, 9_000_000] {
        clock.pulse(pulse);
        assert_eq!(clock.time(&p, 7_080_000).unwrap().at_us, 7_080_000);
    }
    let mut payload = pvt();
    payload[11] = 0b011;
    assert_eq!(clock.time(&fix(&payload), 1), None);
}

#[test]
fn settings_arrive_or_an_error_does() {
    let uart = Uart::default();
    let time = Time::default();
    let mut gps = Gps::new(uart.clone(), time.clone());
    let settings = Settings { tracking: Tracking::Cyclic, satellites_every: 5 };

    // Messages that come in between are not lost.
    uart.0.borrow_mut().out.extend(sentence("GPGSV,3,1,11,01,02,003,04"));
    let mut others = 0;
    block_on(gps.configure(&settings, |_| others += 1)).unwrap();
    assert_eq!(others, 1);
    let set = uart.0.borrow().settings.clone();
    assert!(set.contains(&(0x20D0_0001, 2)) && set.contains(&(0x2091_0016, 5)) && set.contains(&(0x1074_0002, 0)));
    // The size of every value is in its key: 1 is a bit, 2 a byte (M10 interface 4.2).
    assert!(set.iter().all(|(key, value)| key >> 28 == 2 || key >> 28 == 1 && *value < 2));

    // The orbits come in a frame of their own, and nowhere but into its RAM.
    block_on(gps.send(hand_board::gps::config::orbits_ahead(&mut [0; 17]))).unwrap();
    assert_eq!(uart.0.borrow().settings, [(0x1023_0001, 1)]);
    block_on(gps.receive(|m| assert!(matches!(m, Message::Answer { accepted: true, .. })))).unwrap();

    uart.0.borrow_mut().deaf = 2;
    block_on(gps.configure(&settings, |_| {})).unwrap();
    uart.0.borrow_mut().refuses = true;
    assert_eq!(block_on(gps.configure(&settings, |_| {})), Err(Error::Refused));
    uart.0.borrow_mut().deaf = 9;
    let before = time.ms();
    assert_eq!(block_on(gps.configure(&settings, |_| {})), Err(Error::Silent));
    assert!(time.ms() - before < 5000);
}

#[test]
fn receives_what_comes() {
    let uart = Uart::default();
    let mut gps = Gps::new(uart.clone(), Time::default());
    uart.0.borrow_mut().out.extend(ubx(1, 7, &pvt()));
    let mut fixes = 0;
    while fixes == 0 {
        block_on(gps.receive(|m| fixes += usize::from(matches!(m, Message::Fix(_))))).unwrap();
    }
    block_on(gps.sleep()).unwrap();
    block_on(gps.wake()).unwrap();
    assert!(uart.0.borrow().out.is_empty());
}

#[test]
fn assistance() {
    let mut buffer = [0; 32];
    // 1 June 2030, 12:34:56.789, good to 2.5 s.
    let time = assist::time(1_906_547_696_789, 2500, &mut buffer).unwrap();
    assert_eq!(time[..6], [0xB5, 0x62, 0x13, 0x40, 24, 0]);
    assert_eq!(time[6..18], [0x10, 0, 0, 0x80, 0xEE, 0x07, 6, 1, 12, 34, 56, 0]);
    assert_eq!(time[18..22], 789_000_000_u32.to_le_bytes());
    assert_eq!((time[22..24].to_vec(), time[26..30].to_vec()), (vec![2, 0], 510_000_000_u32.to_le_bytes().to_vec()));
    assert_eq!(count(time), 1);
    assert_eq!(assist::time(0, 0, &mut buffer), None);

    let mut buffer = [0; 28];
    // A place from a while ago says less, and after some hours nothing.
    assert_eq!((assist::reach(5, 0), assist::reach(5, 60)), (Some(5), Some(18_005)));
    assert_eq!((assist::reach(5, 10_000), assist::reach(5, u64::MAX), assist::reach(u32::MAX, 1)), (None, None, None));
    let place = assist::position((-485_000_000, -1_232_500_000), 10, 5000, &mut buffer).unwrap();
    assert_eq!(place[6..10], [1, 0, 0, 0]);
    assert_eq!(place[10..14], (-485_000_000_i32).to_le_bytes());
    assert_eq!(place[22..26], 500_000_u32.to_le_bytes());
    assert_eq!(assist::position((900_000_001, 0), 0, 0, &mut buffer), None);

    // A file with three days, one foreign message, and damage.
    let day = |d: u8| {
        let mut p = vec![0; 76];
        p[2..7].copy_from_slice(&[5, 0, 30, 6, d]);
        ubx(0x13, 0x20, &p)
    };
    let mut file = [day(1), day(2), ubx(0x06, 0x8A, &[0, 7, 0, 0, 1, 0, 0x74, 0x10, 0]), day(3), day(2)].concat();
    let last = file.len() - 1;
    file[last] ^= 1;
    let accepted = |days| {
        let mut n = 0;
        let today = Date::new(2030, 6, 2).unwrap();
        Decoder::new().take(&file, |m| n += usize::from(assist::for_today(&m, today, days)));
        n
    };
    assert_eq!((accepted(0), accepted(1)), (1, 3));
}
