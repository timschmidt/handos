//! Messages as octets: published examples, and whatever anybody may send.

mod damage;
mod fake;

use fake::air;
use hand_cell::gsm::{Units, put_septet, septets};
use hand_cell::pdu::{MAX, Part, Pdu, Status, Submit, is_number, parse, seconds, unhex};

fn read(hex: &str) -> (Vec<u8>, usize) {
    let mut b = [0; MAX];
    let n = unhex(hex, &mut b).unwrap();
    (b[..n].to_vec(), n - 1 - usize::from(b[0]))
}

fn text(p: &Pdu<'_>) -> String {
    let Pdu::Deliver(d) = p else { panic!("no message") };
    let (mut s, mut u) = (String::new(), Units::default());
    d.letters(&mut u, |c| s.push(c));
    s.extend(u.end());
    s
}

fn submit(to: &str, t: &str, i: u8) -> String {
    let mut out = [0; MAX];
    let n = Submit::new(t).unwrap().write(to, 3, i, false, &mut out).unwrap();
    air::hex(&out[..n])
}

/// The examples in the README of node-sms-pdu (MIT, github.com/futomi/node-sms-pdu). Its messages have no validity,
/// and long ones a type that says so: only these octets differ.
#[test]
fn published_messages_to_send() {
    let with_validity = |hex: &str, first: &str| {
        // Service centre, type, reference, address of 11 digits, PID, alphabet: 26 digits.
        format!("00{first}{}A7{}", &hex[4..26], &hex[26..])
    };
    assert_eq!(
        submit("09012345678", "How are you doing?", 0),
        with_validity("0001000B819010325476F8000012C8F71D14969741F9771D447EA7DDE71F", "11")
    );
    assert_eq!(
        submit("09012345678", "こんにちわ", 0),
        with_validity("0001000B819010325476F800080A30533093306B3061308F", "11")
    );
    let long = "SMS (short message service) is a text messaging service component of most telephone, Internet, and \
                mobile device systems. It uses standardized communication protocols to enable mobile devices to \
                exchange short text messages. An intermediary service can facilitate a text-to-voice conversion to be \
                sent to landlines.";
    assert_eq!(Submit::new(long).unwrap().parts(), 3);
    for (i, begin) in [
        (0, "0041000B819010325476F80000A0050003000301A6CD29083547BFE57450BB"),
        (1, "0041000B819010325476F80000A0050003000302D26F37082E7FD3DFE3377B"),
        (2, "0041000B819010325476F8000010050003000303C26E323BED2ECF5D"),
    ] {
        // Its reference is 0, ours 3.
        let begin = with_validity(begin, "51").replacen("0500030003", "0500030303", 1);
        let ours = submit("09012345678", long, i);
        assert!(ours.starts_with(&begin), "{i}: {ours} {begin}");
        assert!(i < 2 || ours == begin);
    }
}

#[test]
fn published_messages_that_came() {
    // The same README.
    let (b, len) = read("0891180978563412F0040B809010325476F80008022031611463630A30533093306B3061306F");
    let m = parse(&b, len).unwrap();
    assert_eq!(text(&m), "こんにちは");
    let Pdu::Deliver(d) = m else { panic!() };
    // 2020-02-13T16:41:36+09:00.
    assert_eq!((d.from.as_str(), d.sent, d.part), ("09012345678", 1_581_579_696, None));
    // Wikipedia, "GSM 03.40", address examples: a name.
    let (b, len) = read("000414D0C4F23C7D760390EF7619000062211321000040020821");
    let Some(Pdu::Deliver(d)) = parse(&b, len) else { panic!() };
    assert_eq!(d.from, "Design@Home");
    // Wikipedia, "Concatenated SMS": "Hello world" behind the header of a single part.
    let (b, len) = read("0044048121430000622113210000401205 0003CC0101906536FB0DBABFE56C32".replace(' ', "").as_str());
    let m = parse(&b, len).unwrap();
    assert_eq!(text(&m), "Hello world");
    let Pdu::Deliver(d) = m else { panic!() };
    assert_eq!(d.part, None, "one of one is whole");
}

/// The example of 23.040, 9.2.3.11, and those of its table in Wikipedia, "GSM 03.40": the sign of the zone.
#[test]
fn the_time_of_the_service_centre() {
    let at = |t: &str| {
        let (b, len) = read(&format!("00040481214300 00{t}00").replace(' ', ""));
        let Some(Pdu::Deliver(d)) = parse(&b, len) else { panic!() };
        d.sent
    };
    // 2026-12-31 12:00:00 +01:00 and -07:00.
    assert_eq!(at("62211321000040"), 1_798_714_800);
    assert_eq!(at("6221132100008A"), 1_798_743_600);
    // No month 13, no hour 25, no half digits.
    assert_eq!([at("62311321000040"), at("62211352000040"), at("6221A321000040")], [0; 3]);
    assert_eq!(seconds(0, 1, 1, 0, 0, 0, 0), Some(946_684_800));
    assert_eq!(seconds(24, 2, 29, 23, 59, 59, 0), Some(1_709_251_199));
    assert_eq!(seconds(24, 3, 1, 0, 0, 0, 0), Some(1_709_251_200));
    assert_eq!(seconds(99, 12, 31, 0, 0, 0, 0), Some(4_102_358_400));
}

#[test]
fn reports() {
    let sent =
        |to: &str| fake::Sent { at: 0, to: to.into(), text: String::new(), reference: 77, report: true, part: None };
    for (st, status) in [
        (0, Status::Delivered),
        (1, Status::Delivered),
        (0x21, Status::Trying),
        (0x46, Status::Failed),
        (0x61, Status::Failed),
        (0x80, Status::Failed),
    ] {
        let m = air::report(&sent("+491700000001"), st);
        let Some(Pdu::Report(r)) = parse(&m, m.len() - 1) else { panic!() };
        assert_eq!((r.reference, r.to.as_str(), r.status), (77, "+491700000001", status));
    }
}

#[test]
fn how_much_goes_into_one() {
    let parts = |t: &str| Submit::new(t).map(|s| (s.parts(), s.is_wide()));
    assert_eq!(parts(""), None);
    assert_eq!(parts(&"a".repeat(160)), Some((1, false)));
    assert_eq!(parts(&"a".repeat(161)), Some((2, false)));
    assert_eq!(parts(&"€".repeat(80)), Some((1, false)));
    assert_eq!(parts(&"a".repeat(306)), Some((2, false)));
    assert_eq!(parts(&"a".repeat(307)), Some((3, false)));
    assert_eq!(parts(&"ж".repeat(70)), Some((1, true)));
    assert_eq!(parts(&"ж".repeat(71)), Some((2, true)));
    // 67 units hold 33 pairs, and one stays empty.
    assert_eq!(parts(&"😀".repeat(66)), Some((2, true)));
    assert_eq!(parts(&"😀".repeat(67)), Some((3, true)));
    // No escape is parted from its letter: 152, and then one that needs two.
    assert_eq!(parts(&(("a".repeat(152) + "€") + &"a".repeat(152))), Some((3, false)));
    assert_eq!(parts(&"a".repeat(153 * 255 + 1)), None);
}

#[test]
fn whatever_we_write_a_network_can_read() {
    let all: String = (' '..='~').filter(|c| *c != '`').collect();
    for t in ["a", "Hello {you} [x] ~ \\ ^ | €", "ÄÖÜäöüßàèéùìòÇØøÅåΔΦΓΛΩΠΨΣΘΞÆæÉ¤¡¿§£¥_@\n", "日本語 😀", &all]
    {
        for to in ["1", "112", "+491700000001", "01700000001", "12345678901234567890"] {
            let mut b = [0; MAX];
            let n = Submit::new(t).unwrap().write(to, 1, 0, true, &mut b).unwrap();
            let s = air::submit(&b[..n], 5, 0);
            assert_eq!((s.text.as_str(), s.to.as_str(), s.report), (t, to, true));
        }
    }
    for no in ["", "+", "12a", "*100#", "123456789012345678901", "1 2"] {
        assert!(!is_number(no) && Submit::new("a").unwrap().write(no, 1, 0, true, &mut [0; MAX]).is_none());
    }
}

#[test]
fn whatever_a_network_writes_we_can_read() {
    let long = "All of it: äöü €{}[] and more. ".repeat(20);
    let wide = "Всё это 😀 и ещё. ".repeat(20);
    for t in ["a", &long, &wide] {
        let (mut s, mut units) = (String::new(), Units::default());
        let all = air::deliver("+491700000001", t, air::NOON, 9);
        for (i, m) in all.iter().enumerate() {
            let len = m.len() - usize::from(m[0]) - 1;
            let Some(Pdu::Deliver(d)) = parse(m, len) else { panic!() };
            assert!(parse(m, len + 1).is_none() && parse(&m[..m.len() - 1], len).is_none(), "cut");
            let part = Part { reference: 9, of: all.len() as u8, part: i as u8 + 1 };
            assert_eq!(d.part, Some(part).filter(|p| p.of > 1));
            assert_eq!((d.from.as_str(), d.sent), ("+491700000001", 1_798_714_800));
            d.letters(&mut units, |c| s.push(c));
        }
        assert_eq!(s, t);
    }
}

#[test]
fn damaged_headers() {
    // A header longer than the data, one part more than there are, a part 0, no parts.
    for (head, whole) in [("8000CC0101", false), ("050003CC0203", true), ("050003CC0200", true), ("050003CC0000", true)]
    {
        let data = format!("{head}{}", "4100".repeat(5));
        let (b, len) = read(&format!("00440481214300F562211321000040{:02X}{data}", data.len() / 2));
        assert_eq!(parse(&b, len).is_some(), whole, "{head}");
        if let Some(Pdu::Deliver(d)) = parse(&b, len) {
            assert_eq!(d.part, None);
        }
    }
}

#[test]
fn septets_at_the_end_of_a_field() {
    let mut b = [0; 7];
    for i in 0..8 {
        assert!(put_septet(&mut b, i, 0x7F), "{i}");
    }
    assert!(!put_septet(&mut b, 8, 1));
    assert_eq!((b, septets('ç'), septets(' ')), ([0xFF; 7], None, Some((None, 0x20))));
}

#[test]
fn random_damage() {
    let mut seed = 7u32;
    let mut dice = move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        seed >> 8
    };
    let long = "äöü €{}[] 0123456789".repeat(9);
    let mut samples: Vec<Vec<u8>> = air::deliver("Example", &long, air::NOON, 9);
    samples.extend(air::deliver("+491700000001", &"ж😀".repeat(40), air::NOON, 9));
    for _ in 0..60_000 {
        let mut b = samples[dice() as usize % samples.len()].clone();
        for _ in 0..=dice() % 4 {
            let i = dice() as usize % b.len();
            b[i] = dice() as u8;
        }
        b.truncate(dice() as usize % (b.len() + 1) + 1);
        damage::message(&b);
        let line: String = b.iter().map(|b| (b % 96 + 32) as char).collect();
        if dice() % 8 == 0 {
            let at = dice() as usize % damage::TALK.len();
            let mut said = damage::TALK.as_bytes().to_vec();
            said.splice(at..at, line.bytes());
            for _ in 0..dice() % 5 {
                let i = dice() as usize % said.len();
                said[i] = dice() as u8;
            }
            damage::modem(&said);
        }
    }
    damage::modem(damage::TALK.as_bytes());
}
