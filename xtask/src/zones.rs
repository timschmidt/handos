//! `cargo xtask zones`: the places of the time zone page, from the PC's copy of
//! the tz database (public domain). The rules themselves are `hand-pim`'s, whose
//! `tools/zones.py` takes them from the same copy; a test here compares them
//! with it.
mod cities;

use anyhow::{Context, bail, ensure};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};

const DB: &str = "/usr/share/zoneinfo";
const OUT: &str = "crates/hand-apps/src/zones/table.rs";

pub fn run(args: &[&str]) -> anyhow::Result<()> {
    let made = build()?;
    match args {
        [] => {
            fs::write(out(), &made.text)?;
            println!("{} places in {} countries, {} bytes, tz {}", made.places, made.countries, made.size, version()?);
        }
        ["--check"] => {
            let same = fs::read_to_string(out()).ok().as_ref() == Some(&made.text);
            ensure!(same, "the time zones are out of date: run `cargo xtask zones`");
        }
        _ => bail!("cargo xtask zones [--check]"),
    }
    Ok(())
}

fn out() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(OUT)
}

fn read(name: &str) -> anyhow::Result<String> {
    let path = Path::new(DB).join(name);
    fs::read_to_string(&path).with_context(|| path.display().to_string())
}

fn version() -> anyhow::Result<String> {
    let all = read("tzdata.zi")?;
    Ok(all.lines().next().and_then(|l| l.rsplit(' ').next()).unwrap_or("?").into())
}

struct Made {
    text: String,
    places: usize,
    countries: usize,
    /// Of the table in flash, without the names of the zones, which are there
    /// for events already.
    size: usize,
}

/// "+5955+01045" or "+401243-0740023" in hundredths of a degree.
fn position(s: &str) -> Option<(i32, i32)> {
    let split = s.rfind(['+', '-']).filter(|i| *i > 0)?;
    let one = |s: &str, degrees: usize| {
        let (sign, digits) = (if s.starts_with('-') { -1 } else { 1 }, &s[1..]);
        let (d, rest) = digits.split_at_checked(degrees)?;
        let (m, s) = rest.split_at_checked(2)?;
        let s: i32 = if s.is_empty() { 0 } else { s.parse().ok()? };
        let seconds = d.parse::<i32>().ok()? * 3600 + m.parse::<i32>().ok()? * 60 + s;
        Some((sign * seconds + 18).div_euclid(36))
    };
    Some((one(&s[..split], 2)?, one(&s[split..], 3)?))
}

fn build() -> anyhow::Result<Made> {
    let rows = |text: &str| -> Vec<Vec<String>> {
        let lines = text.lines().filter(|l| !l.starts_with('#') && !l.is_empty());
        lines.map(|l| l.split('\t').map(String::from).collect()).collect()
    };
    let names: BTreeMap<_, _> =
        rows(&read("iso3166.tab")?).into_iter().filter_map(|r| Some((r.first()?.clone(), r.get(1)?.clone()))).collect();
    let numbers: BTreeMap<_, _> = hand_pim::zone::all().map(|(i, name)| (name, i)).collect();
    // The world's own time belongs to no country, and lies nowhere.
    let mut many: BTreeMap<String, usize> = BTreeMap::new();
    let mut all = vec![("UTC".to_string(), String::new(), i32::from(i16::MIN), 0)];
    for r in rows(&read("zone.tab")?) {
        let [code, at, zone, ..] = &r[..] else { bail!("zone.tab: {r:?}") };
        let (lat, lon) = position(at).with_context(|| format!("zone.tab: {at}"))?;
        let country = names.get(code).with_context(|| format!("no country {code}"))?;
        *many.entry(code.clone()).or_default() += 1;
        all.push((zone.clone(), country.clone(), lat, lon));
    }
    let mut countries: Vec<_> = all.iter().map(|p| p.1.clone()).collect();
    countries.sort();
    countries.dedup();
    ensure!(countries.len() <= 256, "a byte does not count that many countries");
    let city = |zone: &str| zone.rsplit('/').next().unwrap_or(zone).to_lowercase();
    all.sort_by_key(|p| (city(&p.0), p.0.clone()));

    let mut text = format!(
        "//! Made by `cargo xtask zones` from tz database {} (public domain). Do not edit.\n\n\
         use super::Place;\n\n/// By the name of the city.\n#[rustfmt::skip]\npub static PLACES: &[Place] = &[\n",
        version()?
    );
    for (zone, country, lat, lon) in &all {
        let number = numbers.get(&zone[..]).with_context(|| {
            format!("{zone} is new: run crates/hand-pim/tools/zones.py first, which gives it a number")
        })?;
        let country = countries.binary_search(country).unwrap_or(0);
        writeln!(text, "    Place {{ zone: {number}, country: {country}, lat: {lat}, lon: {lon} }}, // {zone}")?;
    }
    text += "];\n\n/// One in each line, by their numbers. The first is none.\npub static COUNTRIES: &str = \"\\\n";
    let list = countries.join("\n");
    for c in &countries {
        // A line that begins with the escape keeps the one before it whole.
        writeln!(text, "{}\\n\\", c.replace('"', "\\\""))?;
    }
    text += "\";\n";
    let known = cities(&mut text, &all, &names, &many)?;
    let size = all.len() * 8 + list.len() + 1 + known;
    Ok(Made { text, places: all.len(), countries: countries.len() - 1, size })
}

/// Writes what is known beyond the database, see [`cities`](mod@cities), and
/// says how many bytes that takes.
fn cities(
    text: &mut String,
    all: &[(String, String, i32, i32)],
    names: &BTreeMap<String, String>,
    many: &BTreeMap<String, usize>,
) -> anyhow::Result<usize> {
    let place = |zone: &str| all.iter().position(|p| p.0 == zone).with_context(|| format!("{zone} is no place"));
    // Nobody has a city in the Antarctic.
    for (code, n) in many.iter().filter(|(c, n)| **n > 3 && *c != "AQ") {
        ensure!(cities::COMMON.iter().any(|c| c.0 == code), "{code} has {n} zones: which come first?");
    }
    *text += "\n/// The usual zones of the countries that have several, by their places.\n\
              #[rustfmt::skip]\npub static COMMON: &[u16] = &[\n";
    let mut size = 0;
    for (code, zones) in cities::COMMON {
        write!(text, "   ")?;
        for zone in *zones {
            let i = place(zone)?;
            ensure!(names.get(*code) == Some(&all[i].1), "{zone} is not in {code}");
            write!(text, " {i},")?;
            size += 2;
        }
        writeln!(text, " // {code}")?;
    }
    let mut big = Vec::new();
    for (zone, cities) in cities::BIG {
        let i = place(zone)?;
        for city in *cities {
            ensure!(zone.rsplit('/').next() != Some(*city), "{city} has a zone");
            big.push((*city, i));
        }
    }
    big.sort_unstable();
    *text += "];\n\n/// Big cities without a zone of their own, one in each line.\npub static CITIES: &str = \"\\\n";
    for (city, _) in &big {
        writeln!(text, "{city}\\n\\")?;
        size += city.len() + 1;
    }
    *text += "\";\n\n/// The places whose clocks they have.\n#[rustfmt::skip]\npub static CITY_PLACES: &[u16] = &[\n";
    for part in big.chunks(16) {
        let line: Vec<_> = part.iter().map(|c| format!("{},", c.1)).collect();
        writeln!(text, "    {}", line.join(" "))?;
    }
    *text += "];\n";
    Ok(size + big.len() * 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hand_pim::zone::{Zone, ZoneRule, all};

    /// 2020-01-01, 2027-01-01 and 2038-01-01.
    const FROM: i64 = 1_577_836_800;
    const NOW: i64 = 1_798_761_600;
    const TO: i64 = 2_145_916_800;

    /// These move their clocks for Ramadan, which no yearly rule can say.
    const RAMADAN: [&str; 2] = ["Asia/Gaza", "Asia/Hebron"];

    /// The changes of a zone as (time, seconds east of UTC), the first at the
    /// beginning, from the second part of a TZif file (RFC 9636).
    fn changes(name: &str) -> Vec<(i64, i64)> {
        let b = fs::read(Path::new(DB).join(name)).unwrap();
        let count = |at: usize, i: usize| u32::from_be_bytes(b[at + 20 + 4 * i..][..4].try_into().unwrap()) as usize;
        let sizes = |at| -> [usize; 6] { core::array::from_fn(|i| count(at, i)) };
        assert_eq!(&b[..4], b"TZif");
        let [utc, std, leap, times, types, chars] = sizes(0);
        let second = 44 + times * 5 + types * 6 + chars + leap * 8 + std + utc;
        let [_, _, _, times, types, _] = sizes(second);
        let (at, kinds) = (second + 44, second + 44 + times * 8);
        let offset = |kind: usize| {
            assert!(kind < types);
            i32::from_be_bytes(b[kinds + times + kind * 6..][..4].try_into().unwrap()).into()
        };
        let mut out = vec![(i64::MIN, offset(0))];
        for i in 0..times {
            let t = i64::from_be_bytes(b[at + i * 8..][..8].try_into().unwrap());
            out.push((t, offset(b[kinds + i].into())));
        }
        out
    }

    /// Every hour in which the rule is not what the PC says, first to last.
    fn wrong(rule: &ZoneRule, changes: &[(i64, i64)], from: i64, to: i64) -> Option<(i64, i64)> {
        let mut at = 0;
        let mut found: Option<(i64, i64)> = None;
        // Changes are at full quarters of an hour.
        for t in (from..to).step_by(900) {
            while changes.get(at + 1).is_some_and(|c| c.0 <= t) {
                at += 1;
            }
            if rule.offset_at(t) != changes[at].1 {
                found = Some((found.map_or(t, |f| f.0), t));
            }
        }
        found
    }

    fn has_db() -> bool {
        let there = Path::new(DB).join("tzdata.zi").exists();
        if !there {
            println!("no tz database on this computer: nothing compared");
        }
        there
    }

    /// If this fails after an update of the PC, some country has changed its
    /// clocks: run crates/hand-pim/tools/zones.py, and then `cargo xtask zones`.
    #[test]
    fn all_zones_are_right_from_2020_to_2037() {
        if !has_db() {
            return;
        }
        let mut before = Vec::new();
        for (i, name) in all() {
            let rule = Zone::Named(i).rule(&ZoneRule::UTC);
            let changes = changes(name);
            if RAMADAN.contains(&name) {
                assert!(wrong(&rule, &changes, NOW, TO).is_some(), "{name} is no exception any more");
                continue;
            }
            let later = wrong(&rule, &changes, NOW, TO).map(|w| w.1);
            assert_eq!(later, STILL.iter().find(|z| z.0 == name).map(|z| z.1), "{name}");
            // A rule is that of today: until then the zone had another.
            if let Some((_, last)) = wrong(&rule, &changes, FROM, NOW) {
                before.push((name, last));
            }
        }
        assert_eq!(before, CHANGED);
    }

    #[test]
    fn the_table_is_up_to_date() {
        if has_db() {
            assert!(fs::read_to_string(out()).unwrap() == build().unwrap().text, "run `cargo xtask zones`");
        }
    }

    #[test]
    fn positions() {
        assert_eq!(position("+5955+01045"), Some((5992, 1075)));
        assert_eq!(position("-3352+15113"), Some((-3387, 15122)));
        assert_eq!(position("+404251-0740023"), Some((4071, -7401)));
        assert_eq!(position("5955"), None);
    }

    /// Cuba kept its summer time through the winter of 2026.
    const STILL: [(&str, i64); 1] = [("America/Havana", 1_804_999_500)];

    /// Where the clocks followed other rules after 2020, and the last quarter
    /// of an hour that today's rule has wrong. What is older than that is
    /// shown an hour off; nothing keeps the rules of the past.
    #[rustfmt::skip]
    const CHANGED: &[(&str, i64)] = &[
        ("Africa/Cairo", 1_666_903_500),
        ("Africa/Casablanca", 1_789_865_100),
        ("Africa/El_Aaiun", 1_789_865_100),
        ("Africa/Juba", 1_612_125_900),
        ("America/Asuncion", 1_728_186_300),
        ("America/Bahia_Banderas", 1_667_112_300),
        ("America/Chihuahua", 1_648_975_500),
        ("America/Ciudad_Juarez", 1_669_787_100),
        ("America/Coyhaique", 1_725_767_100),
        ("America/Dawson", 1_583_660_700),
        ("America/Edmonton", 1_772_959_500),
        ("America/Godthab", 1_698_540_300),
        ("America/Havana", 1_798_760_700),
        ("America/Inuvik", 1_772_959_500),
        ("America/Mazatlan", 1_667_115_900),
        ("America/Merida", 1_667_112_300),
        ("America/Mexico_City", 1_667_112_300),
        ("America/Monterrey", 1_667_112_300),
        ("America/Nuuk", 1_698_540_300),
        ("America/Ojinaga", 1_667_717_100),
        ("America/Rainy_River", 1_772_955_900),
        ("America/Santiago", 1_662_867_900),
        ("America/Scoresbysund", 1_711_845_900),
        ("America/Vancouver", 1_772_963_100),
        ("America/Whitehorse", 1_583_660_700),
        ("America/Winnipeg", 1_772_955_900),
        ("America/Yellowknife", 1_772_959_500),
        ("Antarctica/Casey", 1_678_290_300),
        ("Antarctica/Vostok", 1_702_838_700),
        ("Asia/Almaty", 1_709_228_700),
        ("Asia/Amman", 1_645_739_100),
        ("Asia/Damascus", 1_648_158_300),
        ("Asia/Qostanay", 1_709_228_700),
        ("Asia/Tehran", 1_663_787_700),
        ("Canada/Central", 1_772_955_900),
        ("Canada/Mountain", 1_772_959_500),
        ("Canada/Pacific", 1_772_963_100),
        ("Canada/Yukon", 1_583_660_700),
        ("Chile/Continental", 1_662_867_900),
        ("Chile/EasterIsland", 1_662_867_900),
        ("Europe/Chisinau", 1_635_641_100),
        ("Europe/Tiraspol", 1_635_641_100),
        ("Europe/Volgograd", 1_609_019_100),
        ("Mexico/BajaSur", 1_667_115_900),
        ("Mexico/General", 1_667_112_300),
        ("Pacific/Apia", 1_617_457_500),
        ("Pacific/Easter", 1_662_867_900),
        ("Pacific/Fiji", 1_610_804_700),
    ];
}
