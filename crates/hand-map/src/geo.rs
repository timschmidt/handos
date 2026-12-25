//! Positions: map pixels, distance and bearing, UTM and MGRS.
//!
//! Everything is computed in whole numbers (see [`crate::fixed`]), on the
//! WGS 84 ellipsoid where it matters.

use crate::fixed::{ONE, PI, atan2, atanh, div, exp, mul, sin_cos, sinh_cosh, sqrt_wide, square_wide};
use crate::format::{LatLon, MAX_ZOOM};
use core::fmt;

/// A position in the Web Mercator square, from its north-west corner. The
/// world is 2^32 wide and high, so a step is at most 9.3 mm.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct World {
    pub x: u32,
    pub y: u32,
}

/// Where Web Mercator ends, north and south.
pub const MAX_LAT: i32 = 850_511_287;
/// Zoom at which a pixel is one step of [`World`].
const DEEPEST: u8 = 24;

/// 1e-7 degrees to radians. Files can say more than half a turn; it counts as that.
fn radians(e7: i32) -> i64 {
    let e7 = e7.clamp(-1_800_000_000, 1_800_000_000);
    (i128::from(e7) * i128::from(PI) / 1_800_000_000) as i64
}

/// Radians to 1e-7 degrees, rounded.
fn e7(radians: i64) -> i32 {
    let half = if radians < 0 { -i128::from(PI) / 2 } else { i128::from(PI) / 2 };
    ((i128::from(radians) * 1_800_000_000 + half) / i128::from(PI)) as i32
}

impl World {
    pub fn new(at: LatLon) -> Self {
        let x = ((i64::from(at.lon) + 1_800_000_000).rem_euclid(3_600_000_000) as u64) << 32;
        let (s, _) = sin_cos(radians(at.lat.clamp(-MAX_LAT, MAX_LAT)));
        // atanh(s) runs from -π to π over the height of the square.
        let y = (1 << 31) - (i128::from(atanh(s)) << 31) / i128::from(PI);
        // 180° east wraps to 180° west, the same line.
        Self { x: (x / 3_600_000_000) as u32, y: y.clamp(0, u32::MAX.into()) as u32 }
    }

    pub fn lat_lon(self) -> LatLon {
        let lon = ((u64::from(self.x) * 3_600_000_000 + (1 << 31)) >> 32) as i64;
        let y = (((1 << 31) - i128::from(self.y)) * i128::from(PI)) >> 31;
        // The latitude is 2 atan(tanh(y / 2)), and tanh(v) = (1 - e) / (1 + e) with e = exp(-2v).
        let e = exp(-(y.unsigned_abs() as i64));
        let lat = e7(2 * atan2(ONE - e, ONE + e));
        LatLon { lat: if y < 0 { -lat } else { lat }, lon: (lon - 1_800_000_000) as i32 }
    }

    /// Pixels from the north-west corner of the world, with 256-pixel tiles.
    pub fn pixel(self, zoom: u8) -> (i32, i32) {
        let shift = DEEPEST - zoom.min(MAX_ZOOM);
        ((self.x >> shift) as i32, (self.y >> shift) as i32)
    }

    /// The middle of a pixel. Pixels beyond the edge wrap around in x and
    /// stop in y.
    pub fn from_pixel(x: i32, y: i32, zoom: u8) -> Self {
        let shift = DEEPEST - zoom.min(MAX_ZOOM);
        let y = ((i64::from(y) << shift) + (1 << shift >> 1)).clamp(0, u32::MAX.into());
        Self { x: ((i64::from(x) << shift) + (1 << shift >> 1)) as u32, y: y as u32 }
    }
}

/// Millimetres on the ground across one pixel.
pub fn pixel_size(lat: i32, zoom: u8) -> u32 {
    let (_, c) = sin_cos(radians(lat.clamp(-MAX_LAT, MAX_LAT)));
    // The equator is 40 075 016 686 mm.
    ((i128::from(c) * 40_075_016_686) >> (68 + u32::from(zoom.min(MAX_ZOOM)))) as u32
}

/// The longest round distance (1, 2 or 5 times a power of ten, in metres)
/// that is at most `max` pixels wide, and its width in pixels.
pub fn scale_bar(lat: i32, zoom: u8, max: u32) -> (u32, u32) {
    let size = u64::from(pixel_size(lat, zoom).max(1));
    let (mut best, mut ten) = ((1, (1000 / size) as u32), 1u64);
    while ten < 100_000_000 {
        for m in [1, 2, 5] {
            let px = (m * ten * 1000 + size / 2) / size;
            if px <= u64::from(max) {
                best = ((m * ten) as u32, px as u32);
            }
        }
        ten *= 10;
    }
    best
}

const EQUATOR_MM: i128 = 6_378_137_000;
/// Flattening of the ellipsoid, and its first eccentricity.
const F: i64 = 3_865_527_516_262_548;
const E: i64 = 94_331_104_611_989_929;

/// Millimetres between two places along the ellipsoid (Lambert's formula).
/// Within 10 m or 0.01 % of the exact value, except for places on almost
/// opposite sides of the world, where it is within 0.6 %.
pub fn distance_mm(a: LatLon, b: LatLon) -> u64 {
    // Latitudes on the auxiliary sphere.
    let reduced = |lat: i32| {
        let (s, c) = sin_cos(radians(lat));
        atan2(mul(ONE - F, s), c)
    };
    let (b1, b2) = (reduced(a.lat), reduced(b.lat));
    let (sq, cq) = sin_cos((b2 - b1) / 2);
    let (sp, cp) = sin_cos((b1 + b2) / 2);
    let mut dl = (i64::from(b.lon) - i64::from(a.lon)).abs();
    if dl > 1_800_000_000 {
        dl = 3_600_000_000 - dl;
    }
    let (sl, _) = sin_cos((i128::from(dl) * i128::from(PI) / 3_600_000_000) as i64);
    let cc = mul(sin_cos(b1).1, sin_cos(b2).1).max(0);
    // Haversine, with 120 bits after the point so that a metre is exact.
    let h = square_wide(sq) + (square_wide(sl) >> 60) * cc as u128;
    let one = 1u128 << 120;
    let h = h.min(one);
    if h == 0 {
        return 0;
    }
    let angle = 2 * atan2(sqrt_wide(h), sqrt_wide(one - h));
    let (sin, _) = sin_cos(angle);
    let ratio = |a: u128, b: u128| if b >> 64 == 0 { (a << 60) / b } else { a / (b >> 60) } as i64;
    let mut angle_on_ellipsoid = angle;
    // cos² of half the angle; near zero the two places are opposite.
    if one - h > one >> 14 {
        let x = mul((angle - sin) / 2, ratio(square_wide(mul(sp, cq)), one - h));
        let y = mul((angle + sin) / 2, ratio(square_wide(mul(cp, sq)), h));
        angle_on_ellipsoid -= mul(F, x + y);
    }
    ((i128::from(angle_on_ellipsoid) * EQUATOR_MM) >> 60) as u64
}

/// Direction from `a` to `b` in 1/100 degree clockwise from north, along the
/// great circle; 0 for equal places.
pub fn bearing(a: LatLon, b: LatLon) -> u16 {
    let (s1, _) = sin_cos(radians(a.lat));
    let (_, c2) = sin_cos(radians(b.lat));
    let dl = (i64::from(b.lon) - i64::from(a.lon) + 1_800_000_000).rem_euclid(3_600_000_000) - 1_800_000_000;
    let (sl, _) = sin_cos((i128::from(dl) * i128::from(PI) / 1_800_000_000) as i64);
    let (sh, _) = sin_cos((i128::from(dl) * i128::from(PI) / 3_600_000_000) as i64);
    // cos(dl) = 1 - 2 sin²(dl / 2) keeps short distances exact.
    let (sd, _) = sin_cos(radians(b.lat) - radians(a.lat));
    let north = sd + 2 * mul(mul(s1, c2), mul(sh, sh));
    let v = (i128::from(atan2(mul(sl, c2), north)) * 18_000 * 2 / i128::from(PI)) as i32;
    // `v` is in 1/200 degree: round to the nearest hundredth.
    ((v + 72_000 + 1) / 2 % 36_000) as u16
}

/// A position in the Universal Transverse Mercator grid. Centimetres.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Utm {
    /// 1 to 60.
    pub zone: u8,
    pub north: bool,
    pub easting: u32,
    pub northing: u32,
}

/// Rectifying radius times 0.9996, in centimetres with 20 bits after the point.
const K0A: i128 = 667_408_365_378_872;
/// Krüger's series to the fourth order: forward, back, and conformal to
/// geodetic latitude.
const ALPHA: [i64; 4] = [965_839_031_098_180, 877_203_522_015, 1_380_782_607, 2_817_021];
const BETA: [i64; 4] = [965_839_427_045_671, 68_090_040_283, 192_940_132, 249_923];
const DELTA: [i64; 4] = [3_869_840_370_074_163, 7_576_853_804_045, 20_345_103_124, 62_263_319];

/// `(sum c sin(2jx) cosh(2jy), sum c cos(2jx) sinh(2jy))`
fn series(c: &[i64; 4], x: i64, y: i64) -> (i64, i64) {
    let (mut a, mut b) = (0, 0);
    for (j, &c) in (1..).zip(c) {
        // 8x can pass the range of a number; whole turns do not matter.
        let angle = (i128::from(x) * 2 * j % (2 * i128::from(PI))) as i64;
        let ((s, co), (sh, ch)) = (sin_cos(angle), sinh_cosh((2 * y * j as i64).clamp(-2 * ONE, 2 * ONE)));
        a += mul(c, mul(s, ch));
        b += mul(c, mul(co, sh));
    }
    (a, b)
}

const FALSE_EAST: i64 = 50_000_000;
const FALSE_NORTH: i64 = 1_000_000_000;

impl Utm {
    /// `None` beyond 84° north and 80° south, where UTM is not defined.
    pub fn new(at: LatLon) -> Option<Self> {
        if !(-800_000_000..=840_000_000).contains(&at.lat) {
            return None;
        }
        Some(Self::in_zone(at, zone(at)))
    }

    fn in_zone(at: LatLon, zone: u8) -> Self {
        let middle = (i64::from(zone) * 6 - 183) * 10_000_000;
        let dl = (i64::from(at.lon) - middle + 1_800_000_000).rem_euclid(3_600_000_000) - 1_800_000_000;
        let (s, _) = sin_cos(radians(at.lat));
        // Conformal latitude, as its sine and cosine.
        let psi = atanh(s) - mul(E, atanh(mul(E, s)));
        let e = exp(-psi.abs());
        let e2 = mul(e, e);
        let (sin, cos) = (div(ONE - e2, ONE + e2), div(2 * e, ONE + e2));
        let (sl, cl) = sin_cos((i128::from(dl) * i128::from(PI) / 1_800_000_000) as i64);
        let xi = atan2(if psi < 0 { -sin } else { sin }, mul(cos, cl));
        let eta = atanh(mul(cos, sl));
        let (dx, dy) = series(&ALPHA, xi, eta);
        let cm = |v: i64| ((i128::from(v) * K0A + (1 << 79)) >> 80) as i64;
        let north = at.lat >= 0;
        Self {
            zone,
            north,
            easting: (cm(eta + dy) + FALSE_EAST) as u32,
            northing: (cm(xi + dx) + if north { 0 } else { FALSE_NORTH }) as u32,
        }
    }

    /// `None` if the numbers are outside the grid.
    pub fn lat_lon(self) -> Option<LatLon> {
        if !(1..=60).contains(&self.zone) || self.northing > FALSE_NORTH as u32 || self.easting > 100_000_000 {
            return None;
        }
        let y = i64::from(self.northing) - if self.north { 0 } else { FALSE_NORTH };
        let unit = |cm: i64| ((i128::from(cm) << 80) / K0A) as i64;
        let (xi, eta) = (unit(y), unit(i64::from(self.easting) - FALSE_EAST));
        let (dx, dy) = series(&BETA, xi, eta);
        let (xi, eta) = (xi - dx, eta - dy);
        let ((s, c), (sh, _)) = (sin_cos(xi), sinh_cosh(eta));
        let chi = atan2(s, sqrt_wide(square_wide(sh) + square_wide(c)));
        let lat = chi + series(&DELTA, chi, 0).0;
        let lon = i64::from(e7(atan2(sh, c))) + (i64::from(self.zone) * 6 - 183) * 10_000_000;
        let lon = (lon + 1_800_000_000).rem_euclid(3_600_000_000) - 1_800_000_000;
        Some(LatLon { lat: e7(lat), lon: lon as i32 })
    }
}

/// UTM zone, with the exceptions for Norway and Svalbard.
fn zone(at: LatLon) -> u8 {
    const D: i32 = 10_000_000;
    // 180° east belongs to the first zone.
    let lon = if at.lon.unsigned_abs() >= 1_800_000_000 { -180 * D } else { at.lon };
    let plain = (lon.div_euclid(6 * D) + 31) as u8;
    match at.lat {
        l if (56 * D..64 * D).contains(&l) && (3 * D..12 * D).contains(&lon) => 32,
        l if l >= 72 * D && (0..42 * D).contains(&lon) => match lon / D {
            0..9 => 31,
            9..21 => 33,
            21..33 => 35,
            _ => 37,
        },
        _ => plain,
    }
}

const BANDS: &[u8; 20] = b"CDEFGHJKLMNPQRSTUVWX";
const COLUMNS: &[u8; 24] = b"ABCDEFGHJKLMNPQRSTUVWXYZ";
const ROWS: &[u8; 20] = b"ABCDEFGHJKLMNPQRSTUV";
/// 100 km and the 2000 km after which row letters repeat, in centimetres.
const SQUARE: u32 = 10_000_000;
const CYCLE: u32 = 20 * SQUARE;

/// Latitude band, 0 for C to 19 for X, which is 12° high.
fn band(lat: i32) -> usize {
    ((lat + 800_000_000) / 80_000_000).clamp(0, 19) as usize
}

/// A military grid reference such as `18SUJ2338306519`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Mgrs {
    text: [u8; 15],
    len: u8,
}

impl Mgrs {
    /// `digits` for each of easting and northing: 5 is a metre, 0 a square of
    /// 100 km. The reference names the square that holds the place, so digits
    /// are cut, not rounded.
    pub fn new(at: LatLon, digits: u8) -> Option<Self> {
        let u = Utm::new(at)?;
        let mut m = Self { text: [0; 15], len: 0 };
        let mut put = |b: u8| {
            m.text[usize::from(m.len)] = b;
            m.len += 1;
        };
        put(b'0' + u.zone / 10);
        put(b'0' + u.zone % 10);
        put(BANDS[band(at.lat)]);
        let set = usize::from(u.zone - 1);
        // Eastings start at 100 km, so the first column is 1.
        put(COLUMNS[(set % 3 * 8 + (u.easting / SQUARE) as usize + 23) % 24]);
        put(ROWS[((u.northing / SQUARE) as usize + set % 2 * 5) % 20]);
        for v in [u.easting, u.northing] {
            let mut unit = SQUARE / 10;
            for _ in 0..digits.min(5) {
                put(b'0' + (v / unit % 10) as u8);
                unit /= 10;
            }
        }
        Some(m)
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.text[..usize::from(self.len)]).unwrap_or("")
    }

    /// Read a reference, with or without spaces, in either case. Returns the
    /// middle of the square it names.
    pub fn parse(text: &str) -> Option<LatLon> {
        let mut s = [0u8; 15];
        let mut n = 0;
        for b in text.bytes().filter(|b| !b.is_ascii_whitespace()) {
            *s.get_mut(n)? = b.to_ascii_uppercase();
            n += 1;
        }
        let s = &s[..n];
        let zone_len = s.iter().take_while(|b| b.is_ascii_digit()).count();
        if !(1..=2).contains(&zone_len) {
            return None;
        }
        let zone = s[..zone_len].iter().fold(0, |v, b| v * 10 + (b - b'0'));
        let (letters, digits) = s[zone_len..].split_at_checked(3)?;
        if !(1..=60).contains(&zone) || !digits.len().is_multiple_of(2) || !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let find = |set: &[u8], b: u8| set.iter().position(|&c| c == b);
        let band_no = find(BANDS, letters[0])?;
        let set = usize::from(zone - 1);
        let column = (find(COLUMNS, letters[1])? + 24 - set % 3 * 8) % 24 + 1;
        if column > 8 {
            return None;
        }
        let row = (find(ROWS, letters[2])? + 20 - set % 2 * 5) % 20;
        let (e, n) = digits.split_at(digits.len() / 2);
        let number = |d: &[u8]| {
            let (v, unit) = d.iter().fold((0, SQUARE), |(v, u), b| (v + u32::from(b - b'0') * (u / 10), u / 10));
            v + unit / 2
        };
        let easting = column as u32 * SQUARE + number(e);
        let low = row as u32 * SQUARE + number(n);
        // The row letters repeat every 2000 km; the band says which one.
        let mut best: Option<(i32, LatLon)> = None;
        for cycle in 0..5 {
            let u = Utm { zone, north: band_no >= 10, easting, northing: low + cycle * CYCLE };
            let Some(at) = u.lat_lon() else { continue };
            let south = band_no as i32 * 80_000_000 - 800_000_000;
            let north = if band_no == 19 { 840_000_000 } else { south + 80_000_000 };
            let off = (south - at.lat).max(at.lat - north).max(0);
            if best.is_none_or(|b| off < b.0) {
                best = Some((off, at));
            }
        }
        // Squares that a band's edge cuts belong to both bands.
        best.filter(|b| b.0 < 10_000_000).map(|b| b.1)
    }
}

impl fmt::Display for Mgrs {
    /// With spaces: `18S UJ 23383 06519`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = self.as_str();
        let (e, n) = s[5..].split_at((s.len() - 5) / 2);
        write!(f, "{} {}", &s[..3], &s[3..5])?;
        if e.is_empty() { Ok(()) } else { write!(f, " {e} {n}") }
    }
}

impl fmt::Debug for Mgrs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // From PROJ 9 (UTM, geodesic distance, great-circle bearing) and GEOTRANS (MGRS): lat, lon, zone, easting
    // and northing in cm, reference.
    const GRID: &[(i32, i32, u8, i64, i64, &str)] = &[
        (388895000, -770353000, 18, 32347806, 430648324, "18SUJ2347806483"),
        (471400000, 95200000, 32, 53942988, 522085315, "32TNT3942920853"),
        (0, 0, 31, 16602144, 0, "31NAA6602100000"),
        (-1, -1, 30, 83397855, 999999999, "30MZE3397899999"),
        (603900000, 53200000, 32, 29723022, 670051018, "32VKN9723000510"),
        (782200000, 156500000, 33, 51481353, 868300415, "33XWG1481383004"),
        (-338568000, 1512153000, 56, 33490057, 625228875, "56HLH3490052288"),
        (-799999000, -1799999000, 1, 44186915, 111692629, "01CDM4186916926"),
        (839999000, 1799999000, 60, 53499407, 932899397, "60XWU3499428993"),
        (725000000, 419000000, 37, 59729972, 804705376, "37XEA9729947053"),
        (639999000, 119999000, 32, 64669086, 710045569, "32VPS4669000455"),
        (-548000000, -683000000, 19, 54500005, 392723938, "19FEV4500027239"),
        (-412881133, -1428602277, 7, 34423165, 542758998, "07GCQ4423127589"),
        (-150464482, -1242099825, 10, 36993755, 833618006, "10LCJ6993736180"),
        (-690915243, -354272348, 25, 40334991, 233351967, "25DDD0334933519"),
        (705446271, 1081628465, 49, 39456683, 782907236, "49WCU9456629072"),
        (454866668, -1001058568, 14, 41358264, 503760995, "14TMR1358237609"),
        (80155213, -803942484, 17, 56675201, 88606296, "17PNJ6675286062"),
        (-516830172, -1417740147, 7, 44648936, 427393297, "07FDC4648973932"),
        (-448383291, 1538912273, 56, 57043962, 503462263, "56GNR7043934622"),
        (559428880, 1103948448, 49, 46220241, 619988858, "49UDB6220299888"),
        (512734455, -1103631775, 12, 54442221, 568042637, "12UWB4442280426"),
        (-291846070, 457112169, 38, 56914997, 677135194, "38JNN6914971351"),
        (400307323, 1276734089, 52, 38681160, 443201111, "52TCK8681132011"),
        (643283232, -1487814291, 6, 41389895, 713480748, "06WVS1389834807"),
        (193597089, 618125243, 41, 37528231, 214105770, "41QLB7528241057"),
        (29764192, -1159955373, 11, 61162750, 32903753, "11NPD1162729037"),
        (-23315864, -1478353654, 6, 40711789, 974226067, "06MVC0711742260"),
        (732724917, 1315743013, 52, 58267872, 813265657, "52XEG8267832656"),
        (98127746, -719115338, 19, 18059763, 108609629, "19PAL8059786096"),
        (690547275, 260520486, 35, 46218298, 766075670, "35WMS6218260756"),
        (647000273, 1252958718, 51, 60945964, 717700696, "51WXM0945977006"),
        (33730696, -309794245, 25, 72449908, 37306284, "25NGD2449973062"),
        (182216454, -248245138, 26, 73005801, 201607399, "26QQF3005816073"),
        (-535434206, -701598253, 19, 42314604, 406664995, "19FDA2314666649"),
        (532651403, -1644341511, 3, 53774111, 590191522, "03UWV3774101915"),
        (-724031922, 454862684, 38, 51640803, 196602749, "38CNE1640866027"),
        (-340089533, 124638462, 33, 26578741, 623395085, "33HTC6578733950"),
        (-27166259, -565764244, 21, 54708117, 969972071, "21MWS4708199720"),
        (835537354, -1095935420, 12, 51762750, 927848962, "12XWT1762778489"),
    ];
    // lat, lon, lat, lon, distance in mm, bearing in 1/100 degree.
    const LINES: &[(i32, i32, i32, i32, i64, i32)] = &[
        (388895000, -770353000, 388895000, -770352000, 8676, 9000),
        (388895000, -770353000, 388896000, -770353000, 11101, 0),
        (100000000, 1799999000, 100001000, -1799999000, 24560, 6308),
        (-139528550, -1070385782, -140878582, -1071255863, 17647826, 21201),
        (395108290, -645591948, 396062533, -646533696, 13332294, 32276),
        (-701423613, -976070015, -697693269, -984555734, 52785194, 32166),
        (-270292807, -1160857103, -270598813, -1160725052, 3634994, 15898),
        (633484447, 1637055354, 643611697, 1626444831, 124368696, 33569),
        (-337605651, 1677624325, -340894324, 1693900518, 154855030, 10414),
        (192816754, 1144540083, 192791394, 1144535492, 284841, 18970),
        (-581699798, -426115315, -647480937, -617424398, 1248159791, 22609),
        (-728324491, -1189558642, -733937878, -1198132154, 68538169, 20352),
        (-644636459, 1734295138, -644761852, 1734105959, 1668092, 21302),
        (-711567000, -1192787023, -715266074, -1197634254, 44758202, 20252),
        (-14931815, -903388855, -246782630, -885440204, 2572564674, 17587),
        (438067400, -326443568, 426038053, -466079527, 1141263037, 26809),
        (-143004018, -1667270935, -143108282, -1667109488, 2089215, 12368),
        (529675391, -5113010, 529674657, -5113779, 9665, 21225),
        (-467095211, -966720045, -510614020, -1021222220, 627330148, 21745),
        (684853081, 235239121, 630388964, 460280031, 1186790934, 10989),
        (246357547, 1047087802, 246215048, 1036931947, 102841340, 26933),
        (-462525929, 1345702419, -387072837, 1316662197, 871334399, 34316),
        (251054400, 1078216774, 253206277, 1078408320, 23915675, 460),
        (247571502, 669455466, 247596784, 669482750, 393173, 4442),
        (-680991091, 1695917799, -615375965, 1518403865, 1109076589, 30268),
    ];

    fn at(lat: i32, lon: i32) -> LatLon {
        LatLon { lat, lon }
    }

    #[test]
    fn utm_and_mgrs_match_proj_and_geotrans() {
        for &(lat, lon, zone, e, n, text) in GRID {
            let p = at(lat, lon);
            let u = Utm::new(p).unwrap();
            assert_eq!((u.zone, u.north), (zone, lat >= 0));
            assert!((i64::from(u.easting) - e).abs() <= 1 && (i64::from(u.northing) - n).abs() <= 1, "{u:?} {e} {n}");
            let back = u.lat_lon().unwrap();
            assert!(distance_mm(back, p) <= 20, "{back:?} {p:?}");
            let m = Mgrs::new(p, 5).unwrap();
            assert_eq!(m.as_str(), text);
            for digits in 0..=5 {
                let m = Mgrs::new(p, digits).unwrap();
                let back = Mgrs::parse(m.as_str()).unwrap();
                let half_diagonal = 100_000_000u64 / 10u64.pow(digits.into()) * 71 / 100;
                assert!(distance_mm(back, p) <= half_diagonal * 101 / 100 + 20, "{m} {digits} {back:?} {p:?}");
            }
        }
        assert_eq!(Utm::new(at(841_000_000, 0)), None);
        assert_eq!(Utm::new(at(-801_000_000, 0)), None);
        assert_eq!(Mgrs::new(at(388_895_000, -770_353_000), 4).unwrap().to_string(), "18S UJ 2347 0648");
    }

    #[test]
    fn mgrs_reads_what_people_type() {
        let a = Mgrs::parse("18S UJ 23478 06483").unwrap();
        assert_eq!(Mgrs::parse("18suj2347806483"), Some(a));
        assert_eq!(Mgrs::parse("4QFJ12345678"), Mgrs::parse("04Q FJ 1234 5678"));
        for bad in
            ["", "18", "18S", "18SU", "18SUJ1", "61SUJ", "00SUJ", "18IUJ", "18SAJ", "18SUJ123456789012", "18SUJ12é4"]
        {
            assert_eq!(Mgrs::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn distances_and_bearings_match_proj() {
        for &(a, b, c, d, mm, dir) in LINES {
            let (p, q) = (at(a, b), at(c, d));
            let got = distance_mm(p, q);
            assert_eq!(got, distance_mm(q, p));
            assert!(got.abs_diff(mm as u64) <= 1 + mm as u64 / 50_000, "{p:?} {q:?}: {got}, not {mm}");
            // Positions have steps of 1 cm, so short lines have coarse directions.
            let slack = 1 + 100_000 / mm.max(1) as i32;
            let off = (i32::from(bearing(p, q)) - dir + 18_000).rem_euclid(36_000) - 18_000;
            assert!(off.abs() <= slack, "{p:?} {q:?}: off {off}");
        }
        assert_eq!((distance_mm(at(5, 5), at(5, 5)), bearing(at(5, 5), at(5, 5))), (0, 0));
        // Pole to pole is 20 003.93 km; opposite places on the equator are as far apart.
        assert!(distance_mm(at(900_000_000, 0), at(-900_000_000, 0)).abs_diff(20_003_931_459) < 120_000_000);
        assert!(distance_mm(at(0, 0), at(0, 1_800_000_000)).abs_diff(20_003_931_459) < 120_000_000);
    }

    #[test]
    fn pixels_match_the_formula() {
        let mut s = 7u32;
        let mut next = |range: i32| {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (((i64::from(s) * i64::from(range)) >> 31) - i64::from(range)) as i32
        };
        for _ in 0..3000 {
            let p = at(next(MAX_LAT), next(1_800_000_000));
            let w = World::new(p);
            let (lat, lon) = (f64::from(p.lat) / 1e7, f64::from(p.lon) / 1e7);
            let y = 0.5 - lat.to_radians().sin().atanh() / (2.0 * core::f64::consts::PI);
            assert!((f64::from(w.x) - (lon / 360.0 + 0.5) * 4_294_967_296.0).abs() <= 1.01);
            assert!((f64::from(w.y) - y * 4_294_967_296.0).abs() <= 1.01, "{p:?}");
            // Back to within one step of either grid.
            let b = w.lat_lon();
            assert!((b.lat - p.lat).abs() <= 1 && (b.lon - p.lon).abs() <= 1, "{b:?} {p:?}");
            for zoom in [0, 6, 13, 19] {
                let (x, y) = w.pixel(zoom);
                assert_eq!(World::from_pixel(x, y, zoom).pixel(zoom), (x, y));
            }
        }
        assert_eq!(World::new(at(0, 0)), World { x: 1 << 31, y: 1 << 31 });
        // The end of the map is not exact in 1e-7 degrees: 12 steps are 0.1 m.
        assert_eq!(World::new(at(900_000_000, 1_800_000_000)), World { x: 0, y: 12 });
        assert_eq!(World::from_pixel(-1, -5, 3).pixel(3), (2047, 0));
        assert_eq!(World::from_pixel(5, 99_999, 3).pixel(3), (5, 2047));
    }

    #[test]
    fn scales() {
        // 156 543.03 m per pixel at the equator at zoom 0.
        assert_eq!(pixel_size(0, 0), 156_543_033);
        assert_eq!(pixel_size(600_000_000, 10), 76_437);
        // 7.43 m per pixel in Washington at zoom 14.
        assert_eq!(scale_bar(388_895_000, 14, 60), (200, 27));
        assert_eq!(scale_bar(388_895_000, 14, 70), (500, 67));
        for zoom in 0..=19 {
            let (m, px) = scale_bar(470_000_000, zoom, 60);
            assert!((12..=60).contains(&px) && m > 0, "{zoom}: {m} {px}");
        }
    }

    /// Positions come out of files; none may be too much.
    #[test]
    fn any_position_is_computed_with() {
        let edges =
            [i32::MIN, -1_800_000_001, -1_800_000_000, -900_000_001, -1, 0, 5, 900_000_001, 1_800_000_000, i32::MAX];
        let all: Vec<LatLon> =
            edges.iter().flat_map(|&lat| edges.iter().map(move |&lon| LatLon { lat, lon })).collect();
        for &a in &all {
            let _ = World::new(a).lat_lon();
            let _ = (Utm::new(a), Mgrs::new(a, 5));
            for zoom in [0, 24, 255] {
                let (x, y) = World::new(a).pixel(zoom);
                let _ = (World::from_pixel(x, y, zoom), World::from_pixel(a.lat, a.lon, zoom));
                let _ = (pixel_size(a.lat, zoom), scale_bar(a.lat, zoom, 80));
            }
            for &b in &all {
                let _ = (distance_mm(a, b), bearing(a, b));
            }
        }
    }
}
