//! GPX files (version 1.1; 1.0 differs only in parts that are skipped), read
//! and written as streams, so a day's track needs no more memory than a short
//! one.

use crate::format::LatLon;
use core::fmt::{self, Write};

/// Longest name kept, in bytes.
pub const MAX_TEXT: usize = 96;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Point<'a> {
    pub at: LatLon,
    /// Centimetres above sea level.
    pub height: Option<i32>,
    /// Seconds since 1970.
    pub time: Option<u32>,
    pub name: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event<'a> {
    Waypoint(Point<'a>),
    TrackStart,
    /// The name of the track or route that has started.
    Name(&'a str),
    /// A new, unconnected stretch of the track.
    SegmentStart,
    TrackPoint(Point<'a>),
    RouteStart,
    RoutePoint(Point<'a>),
}

/// A text of limited length; what does not fit is cut at a character.
#[derive(Clone, Copy)]
struct Text<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> Text<N> {
    const EMPTY: Self = Self { bytes: [0; N], len: 0 };

    fn push(&mut self, b: u8) {
        if let Some(slot) = self.bytes.get_mut(self.len) {
            *slot = b;
            self.len += 1;
        }
    }

    fn get(&self) -> &str {
        let b = &self.bytes[..self.len];
        match core::str::from_utf8(b) {
            Ok(s) => s,
            Err(e) => core::str::from_utf8(&b[..e.valid_up_to()]).unwrap_or(""),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Text,
    /// Inside `<…>`; the quote that is open, or 0.
    Tag(u8),
    /// `<!-- … -->`: how many of the closing characters were seen.
    Comment(u8),
    /// `<![CDATA[ … ]]>`
    Raw(u8),
    /// Nested deeper than [`DEEPEST`]: no more is read of this file.
    Over,
}

/// Open tags that are followed. GPX itself needs five, and its extensions a few more.
const DEEPEST: u16 = 256;

#[derive(Clone, Copy, PartialEq)]
enum Holder {
    None,
    Waypoint,
    TrackPoint,
    RoutePoint,
}

/// Reads GPX from pieces of any size.
pub struct Reader {
    state: State,
    /// The tag being read. Long ones are cut: only `lat` and `lon` matter.
    tag: Text<160>,
    text: Text<MAX_TEXT>,
    name: Text<MAX_TEXT>,
    point: Point<'static>,
    /// The point being read has a valid position.
    valid: bool,
    holder: Holder,
    /// Open tags, and those open when the point, track or route began: only
    /// direct children are its own, not those of an extension.
    depth: u16,
    holder_depth: u16,
    list_depth: u16,
}

impl Default for Reader {
    fn default() -> Self {
        Self::new()
    }
}

impl Reader {
    pub const fn new() -> Self {
        Self {
            state: State::Text,
            tag: Text::EMPTY,
            text: Text::EMPTY,
            name: Text::EMPTY,
            point: Point { at: LatLon { lat: 0, lon: 0 }, height: None, time: None, name: "" },
            valid: false,
            holder: Holder::None,
            depth: 0,
            holder_depth: 0,
            list_depth: u16::MAX,
        }
    }

    /// Take the next bytes of the file and call `f` for what they complete.
    pub fn push(&mut self, bytes: &[u8], mut f: impl FnMut(Event<'_>)) {
        for &b in bytes {
            self.byte(b, &mut f);
        }
    }

    fn byte(&mut self, b: u8, f: &mut impl FnMut(Event<'_>)) {
        match self.state {
            State::Text if b == b'<' => {
                self.tag.len = 0;
                self.state = State::Tag(0);
            }
            State::Text => self.text.push(b),
            State::Over => {}
            State::Tag(0) if b == b'>' => {
                self.state = State::Text;
                self.element(f);
            }
            State::Tag(quote) => {
                self.tag.push(b);
                self.state = match &self.tag.bytes[..self.tag.len] {
                    b"!--" => State::Comment(0),
                    b"![CDATA[" => State::Raw(0),
                    // Quotes count only in a real tag.
                    [b'!' | b'?', ..] => State::Tag(0),
                    _ if quote == 0 && matches!(b, b'"' | b'\'') => State::Tag(b),
                    _ if quote == b => State::Tag(0),
                    _ => State::Tag(quote),
                };
            }
            State::Comment(n) => {
                self.state = match (n, b) {
                    (2, b'>') => State::Text,
                    (n, b'-') => State::Comment((n + 1).min(2)),
                    _ => State::Comment(0),
                }
            }
            State::Raw(n) => {
                self.state = match (n, b) {
                    (2, b'>') => {
                        self.text.len = self.text.len.saturating_sub(2);
                        State::Text
                    }
                    (n, b']') => State::Raw((n + 1).min(2)),
                    _ => State::Raw(0),
                };
                if self.state != State::Text {
                    // Protect what looks like an entity from being decoded.
                    if b == b'&' {
                        b"&amp;".iter().for_each(|&c| self.text.push(c));
                    } else {
                        self.text.push(b);
                    }
                }
            }
        }
    }

    fn element(&mut self, f: &mut impl FnMut(Event<'_>)) {
        let tag = self.tag;
        let tag = tag.get();
        if tag.starts_with(['!', '?']) {
            return;
        }
        let (closing, tag) = tag.strip_prefix('/').map_or((false, tag), |t| (true, t));
        let end = tag.find(|c: char| c.is_ascii_whitespace() || c == '/').unwrap_or(tag.len());
        let (name, rest) = tag.split_at(end);
        let name = name.rsplit(':').next().unwrap_or(name);
        if closing {
            self.close(name, f);
            self.depth = self.depth.saturating_sub(1);
        } else if self.depth == DEEPEST {
            self.state = State::Over;
        } else {
            self.depth += 1;
            self.open(name, rest, f);
            // The last character is a slash even if the tag was cut: a cut
            // tag is longer than any that is empty in practice.
            if rest.ends_with('/') {
                self.close(name, f);
                self.depth -= 1;
            }
        }
        self.text.len = 0;
    }

    fn open(&mut self, name: &str, rest: &str, f: &mut impl FnMut(Event<'_>)) {
        let holder = match name {
            "wpt" => Holder::Waypoint,
            "trkpt" => Holder::TrackPoint,
            "rtept" => Holder::RoutePoint,
            "trk" | "rte" => {
                self.list_depth = self.depth;
                return f(if name == "trk" { Event::TrackStart } else { Event::RouteStart });
            }
            "trkseg" => return f(Event::SegmentStart),
            _ => return,
        };
        let degrees = |key| attribute(rest, key).and_then(|v| decimal(v, 7));
        let (lat, lon) = (degrees("lat"), degrees("lon"));
        self.valid = matches!((lat, lon), (Some(a), Some(b)) if a.abs() <= 900_000_000 && b.abs() <= 1_800_000_000);
        let at = LatLon { lat: lat.unwrap_or(0) as i32, lon: lon.unwrap_or(0) as i32 };
        self.point = Point { at, ..Point::default() };
        self.name.len = 0;
        (self.holder, self.holder_depth) = (holder, self.depth);
    }

    fn close(&mut self, name: &str, f: &mut impl FnMut(Event<'_>)) {
        let text = self.text;
        let text = text.get().trim();
        if self.holder != Holder::None {
            if self.depth == self.holder_depth + 1 {
                match name {
                    "ele" => self.point.height = decimal(text, 2).and_then(|v| v.try_into().ok()),
                    "time" => self.point.time = parse_time(text),
                    "name" => self.name = unescape(text),
                    _ => {}
                }
            } else if self.depth == self.holder_depth {
                let point = Point { name: self.name.get(), ..self.point };
                if self.valid {
                    f(match self.holder {
                        Holder::TrackPoint => Event::TrackPoint(point),
                        Holder::RoutePoint => Event::RoutePoint(point),
                        _ => Event::Waypoint(point),
                    });
                }
                self.holder = Holder::None;
            }
        } else if name == "name" && self.list_depth.checked_add(1) == Some(self.depth) {
            f(Event::Name(unescape(text).get()));
        } else if self.depth == self.list_depth {
            self.list_depth = u16::MAX;
        }
    }
}

/// The value of an attribute, in either kind of quotes.
fn attribute<'a>(mut s: &'a str, key: &str) -> Option<&'a str> {
    loop {
        let (name, rest) = s.split_once('=')?;
        let rest = rest.trim_start();
        let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (value, rest) = rest[1..].split_once(quote)?;
        if name.trim() == key {
            return Some(value);
        }
        s = rest;
    }
}

/// A decimal number times `10^places`, rounded.
fn decimal(s: &str, places: u32) -> Option<i64> {
    let s = s.trim();
    // Some programs write tiny numbers with an exponent.
    if let Some((s, e)) = s.split_once(['e', 'E']) {
        let places = places.checked_add_signed(e.parse().ok()?);
        return places.map_or(Some(0), |p| if p <= 9 { decimal(s, p) } else { None });
    }
    let (negative, digits) = s.strip_prefix('-').map_or((false, s.strip_prefix('+').unwrap_or(s)), |s| (true, s));
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if whole.len() + fraction.len() == 0 || whole.len() > 9 {
        return None;
    }
    let mut v: i64 = 0;
    for b in whole.bytes() {
        v = v * 10 + i64::from(b.is_ascii_digit().then(|| b - b'0')?);
    }
    let mut round = 0;
    for i in 0..=places as usize {
        let d = match fraction.as_bytes().get(i) {
            Some(b) if b.is_ascii_digit() => i64::from(b - b'0'),
            Some(_) => return None,
            None => 0,
        };
        if i < places as usize {
            v = v * 10 + d;
        } else {
            round = i64::from(d >= 5);
        }
    }
    Some(if negative { -(v + round) } else { v + round })
}

fn unescape(s: &str) -> Text<MAX_TEXT> {
    let mut out = Text::EMPTY;
    let mut put = |c: char| c.encode_utf8(&mut [0; 4]).bytes().for_each(|b| out.push(b));
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        let entity = rest.strip_prefix('&').and_then(|r| r.split_once(';'));
        let known = entity.and_then(|(e, after)| {
            let c = match e {
                "lt" => '<',
                "gt" => '>',
                "amp" => '&',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    let n = e.strip_prefix('#')?;
                    let code = match n.strip_prefix('x') {
                        Some(h) => u32::from_str_radix(h, 16),
                        None => n.parse(),
                    };
                    char::from_u32(code.ok()?).filter(|c| !c.is_control())?
                }
            };
            Some((c, after))
        });
        let (c, after) = known.unwrap_or((c, &rest[c.len_utf8()..]));
        put(c);
        rest = after;
    }
    out
}

/// Days since 1970 of a date in the Gregorian calendar.
fn days(year: i64, month: i64, day: i64) -> i64 {
    // Years that begin in March put the leap day last.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + (153 * m + 2) / 5 + day - 1 - 719_468
}

/// `2026-12-24T10:41:00Z`, with an optional fraction and time zone, to
/// seconds since 1970.
pub fn parse_time(s: &str) -> Option<u32> {
    let b = s.as_bytes();
    let n = |from: usize, to: usize| -> Option<i64> {
        b.get(from..to)?.iter().try_fold(0, |v, b| Some(v * 10 + i64::from(b.is_ascii_digit().then(|| b - b'0')?)))
    };
    let sep = |i: usize, c: &[u8]| b.get(i).is_some_and(|b| c.contains(b));
    if !(sep(4, b"-") && sep(7, b"-") && sep(10, b"Tt ") && sep(13, b":") && sep(16, b":")) {
        return None;
    }
    let (y, mo, d, h, mi, se) = (n(0, 4)?, n(5, 7)?, n(8, 10)?, n(11, 13)?, n(14, 16)?, n(17, 19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 24 || mi > 59 || se > 60 {
        return None;
    }
    let mut t = days(y, mo, d) * 86_400 + h * 3600 + mi * 60 + se;
    let mut i = 19;
    if sep(i, b".,") {
        i += 1;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
    }
    if sep(i, b"+-") {
        let hours = n(i + 1, i + 3)?;
        let minutes = n(i + 4, i + 6).or_else(|| n(i + 3, i + 5)).unwrap_or(0);
        let offset = hours * 3600 + minutes * 60;
        t += if b[i] == b'+' { -offset } else { offset };
    }
    t.try_into().ok()
}

/// Seconds since 1970 as `2026-12-24T10:41:00Z`.
pub struct Time(pub u32);

impl fmt::Display for Time {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (day, s) = (i64::from(self.0 / 86_400), self.0 % 86_400);
        let mut year = 1970 + day / 366;
        while days(year + 1, 1, 1) <= day {
            year += 1;
        }
        let month = (1..=12).rfind(|&m| days(year, m, 1) <= day).unwrap_or(1);
        let d = day - days(year, month, 1) + 1;
        write!(f, "{year:04}-{month:02}-{d:02}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
    }
}

/// `value / 10^places` as a decimal number.
struct Decimal(i32, usize);

impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ten = 10u32.pow(self.1 as u32);
        let v = self.0.unsigned_abs();
        let sign = if self.0 < 0 { "-" } else { "" };
        write!(f, "{sign}{}.{:0width$}", v / ten, v % ten, width = self.1)
    }
}

struct Escaped<'a>(&'a str);

impl fmt::Display for Escaped<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for c in self.0.chars() {
            match c {
                '<' => f.write_str("&lt;")?,
                '>' => f.write_str("&gt;")?,
                '&' => f.write_str("&amp;")?,
                // XML has no way to write other control characters.
                c if c.is_control() => f.write_char(' ')?,
                c => f.write_char(c)?,
            }
        }
        Ok(())
    }
}

/// Writes GPX piece by piece into any text sink. No single call writes more
/// than 200 bytes plus six times the length of a name. A file cut short after
/// any point is still read by [`Reader`]; other programs want [`Writer::end`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Writer {
    track: bool,
    segment: bool,
}

impl Writer {
    /// Begin the file.
    pub fn start(out: &mut impl Write) -> Result<Self, fmt::Error> {
        out.write_str(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <gpx version=\"1.1\" creator=\"HandOS\" xmlns=\"http://www.topografix.com/GPX/1/1\">\n",
        )?;
        Ok(Self::default())
    }

    /// Waypoints come before tracks.
    pub fn waypoint(&mut self, out: &mut impl Write, p: &Point) -> fmt::Result {
        self.end_track(out)?;
        Self::point(out, "wpt", p)
    }

    pub fn track(&mut self, out: &mut impl Write, name: &str) -> fmt::Result {
        self.end_track(out)?;
        self.track = true;
        out.write_str("<trk>")?;
        if !name.is_empty() {
            write!(out, "<name>{}</name>", Escaped(name))?;
        }
        out.write_char('\n')
    }

    /// Start a new stretch, for example after a pause.
    pub fn segment(&mut self, out: &mut impl Write) -> fmt::Result {
        if !self.track {
            self.track(out, "")?;
        }
        out.write_str(if core::mem::replace(&mut self.segment, true) { "</trkseg><trkseg>\n" } else { "<trkseg>\n" })
    }

    pub fn track_point(&mut self, out: &mut impl Write, p: &Point) -> fmt::Result {
        if !self.segment {
            self.segment(out)?;
        }
        Self::point(out, "trkpt", p)
    }

    pub fn end(&mut self, out: &mut impl Write) -> fmt::Result {
        self.end_track(out)?;
        out.write_str("</gpx>\n")
    }

    fn end_track(&mut self, out: &mut impl Write) -> fmt::Result {
        if core::mem::take(&mut self.segment) {
            out.write_str("</trkseg>\n")?;
        }
        if core::mem::take(&mut self.track) {
            out.write_str("</trk>\n")?;
        }
        Ok(())
    }

    fn point(out: &mut impl Write, tag: &str, p: &Point) -> fmt::Result {
        write!(out, "<{tag} lat=\"{}\" lon=\"{}\">", Decimal(p.at.lat, 7), Decimal(p.at.lon, 7))?;
        if let Some(h) = p.height {
            write!(out, "<ele>{}</ele>", Decimal(h, 2))?;
        }
        if let Some(t) = p.time {
            write!(out, "<time>{}</time>", Time(t))?;
        }
        if !p.name.is_empty() {
            write!(out, "<name>{}</name>", Escaped(p.name))?;
        }
        writeln!(out, "</{tag}>")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(s: &[u8], piece: usize) -> Vec<String> {
        let mut r = Reader::new();
        let mut out = Vec::new();
        s.chunks(piece).for_each(|c| r.push(c, |e| out.push(format!("{e:?}"))));
        out
    }

    const SAMPLE: &str = r#"<?xml version='1.0'?><!-- a > b -- <trk> --->
<gpx version="1.1" xmlns="http://www.topografix.com/GPX/1/1" xmlns:x="http://example.org/a>b">
 <metadata><name>File</name><time>2020-01-01T00:00:00Z</time></metadata>
 <wpt lon='9.5201' lat = "47.14"><ele>455.126</ele><name>Hut &amp; B&#xe4;r &lt;1&gt;</name>
   <extensions><x:name>no</x:name><x:ele>1</x:ele></extensions></wpt>
 <wpt lat="91" lon="0"/><wpt lat="abc" lon="0"/>
 <trk><name><![CDATA[Up & <down>]]></name><trkseg>
  <trkpt lat="-0.00000005" lon="-179.99999994"/>
  <trkpt lat="47" lon="9."><time>2026-12-24T11:41:00.25+01:00</time></trkpt>
 </trkseg><trkseg/></trk><name>stray</name>
 <gpx:rte><gpx:rtept lat="1e-7" lon="+2.5"></gpx:rtept></gpx:rte></gpx>"#;

    #[test]
    fn reads_what_programs_write() {
        let p = |lat, lon| Point { at: LatLon { lat, lon }, ..Default::default() };
        let want = [
            Event::Waypoint(Point { height: Some(45513), name: "Hut & Bär <1>", ..p(471_400_000, 95_201_000) }),
            Event::TrackStart,
            Event::Name("Up & <down>"),
            Event::SegmentStart,
            Event::TrackPoint(p(-1, -1_799_999_999)),
            Event::TrackPoint(Point { time: Some(1_798_108_860), ..p(470_000_000, 90_000_000) }),
            Event::SegmentStart,
            Event::RouteStart,
            Event::RoutePoint(p(1, 25_000_000)),
        ]
        .map(|e| format!("{e:?}"));
        for piece in [1, 2, 3, 7, 64, 10_000] {
            assert_eq!(read(SAMPLE.as_bytes(), piece), want, "in pieces of {piece}");
        }
    }

    #[test]
    fn round_trip() {
        let mut s = String::new();
        let mut w = Writer::start(&mut s).unwrap();
        let a = Point {
            at: LatLon { lat: -5, lon: 1_800_000_000 },
            height: Some(-40_005),
            time: Some(951_782_400),
            name: "a<&>\"é",
        };
        let b = Point { at: LatLon { lat: 471_234_567, lon: -90_000_001 }, ..Default::default() };
        w.waypoint(&mut s, &a).unwrap();
        w.track(&mut s, "Ridge & walk").unwrap();
        w.track_point(&mut s, &b).unwrap();
        w.segment(&mut s).unwrap();
        w.track_point(&mut s, &a).unwrap();
        let cut = s.len();
        w.end(&mut s).unwrap();
        assert!(
            s.contains("lat=\"-0.0000005\" lon=\"180.0000000\"><ele>-400.05</ele><time>2000-02-29T00:00:00Z</time>")
        );
        let want = [
            Event::Waypoint(a),
            Event::TrackStart,
            Event::Name("Ridge & walk"),
            Event::SegmentStart,
            Event::TrackPoint(b),
            Event::SegmentStart,
            Event::TrackPoint(a),
        ]
        .map(|e| format!("{e:?}"));
        assert_eq!(read(s.as_bytes(), 5), want);
        assert_eq!(read(&s.as_bytes()[..cut], 5), want);
    }

    #[test]
    fn times() {
        for (s, t) in [
            ("1970-01-01T00:00:00Z", 0),
            ("2000-03-01T00:00:00Z", 951_868_800),
            ("2024-12-31T23:59:59Z", 1_735_689_599),
            ("2100-03-01T00:00:00Z", 4_107_542_400),
        ] {
            assert_eq!((parse_time(s), Time(t).to_string().as_str()), (Some(t), s));
        }
        assert_eq!(parse_time("2026-12-24T10:41:00-0130"), parse_time("2026-12-24T12:11:00Z"));
        for bad in ["", "2026-12-24", "2026-13-01T00:00:00Z", "1969-12-31T23:59:59Z", "2026-12-24T1é:41:00Z"] {
            assert_eq!(parse_time(bad), None, "{bad}");
        }
    }

    #[test]
    fn deep_nesting_ends_the_reading() {
        let point = "<trkpt lat=\"1\" lon=\"2\"><ele>3</ele></trkpt>";
        for deep in [65_534, 65_535, 65_536, 200_000, 1000] {
            let mut s = "<a>".repeat(deep);
            s += point;
            s += &"</a>".repeat(deep);
            s += point;
            assert!(read(s.as_bytes(), 4096).is_empty(), "{deep}");
        }
        // More than any program nests, and still read.
        let s = "<a>".repeat(50) + point;
        assert_eq!(read(s.as_bytes(), 4096).len(), 1);
    }

    #[test]
    fn damaged_files_never_panic() {
        let mut seed = 9u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            seed >> 16
        };
        for _ in 0..3000 {
            let mut b = SAMPLE.as_bytes().to_vec();
            for _ in 0..next() % 8 {
                let at = next() as usize % b.len();
                match next() % 3 {
                    0 => b[at] = next() as u8,
                    1 => b.truncate(at + 1),
                    _ => {
                        b.remove(at);
                    }
                }
                if b.is_empty() {
                    b.push(b'<');
                }
            }
            read(&b, 11);
        }
    }
}
