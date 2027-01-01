use hand_radio::airtime::{Airtime, Hold, RECORD_LEN};
use hand_radio::region::{EU_BANDS, Refusal, Rule};
use hand_radio::{AntennaFitted, Bandwidth, Coding, Link, Region, SYNC_PRIVATE, Spreading};

fn link(khz: u32, bandwidth: Bandwidth) -> Link {
    let (spreading, coding) = (Spreading::Sf7, Coding::Of5);
    Link { frequency_hz: khz * 1000, bandwidth, spreading, coding, preamble: 8, sync_word: SYNC_PRIVATE }
}

/// Known values: The Things Network's airtime table for LoRaWAN packets with 10 bytes of data (23 with overhead).
#[test]
fn airtime_matches_published_tables() {
    let l = link(868_100, Bandwidth::Khz125);
    for (spreading, us) in [
        (Spreading::Sf7, 61_696),
        (Spreading::Sf8, 113_152),
        (Spreading::Sf9, 205_824),
        (Spreading::Sf10, 370_688),
        (Spreading::Sf11, 823_296),
        (Spreading::Sf12, 1_482_752),
    ] {
        assert_eq!(Link { spreading, ..l }.airtime_us(23), us);
    }
}

#[test]
fn whole_signal_must_lie_inside_the_band() {
    let antenna = AntennaFitted::confirmed_by_owner(215);
    let ok = |region: Region, khz, bw| region.grant(&link(khz, bw), antenna, 22).is_ok();
    assert!(ok(Region::Us902, 902_250, Bandwidth::Khz500));
    assert!(!ok(Region::Us902, 902_249, Bandwidth::Khz500));
    assert!(!ok(Region::Us902, 927_751, Bandwidth::Khz500));
    assert!(!ok(Region::Us902, 868_100, Bandwidth::Khz125));
    // Alarm bands between the rows of the table, the edge at 868.6, and a signal over two rows.
    for khz in [868_650, 869_300, 869_680, 868_580, 865_000, 862_900, 870_010] {
        assert_eq!(Region::Eu863.grant(&link(khz, Bandwidth::Khz62), antenna, 0), Err(Refusal::OutsideBand), "{khz}");
    }
    assert!(!ok(Region::Eu863, 869_525, Bandwidth::Khz500), "wider than the band");
}

#[test]
fn eu_power_is_relative_to_a_dipole() {
    let grant = |khz, gain| {
        Region::Eu863.grant(&link(khz, Bandwidth::Khz62), AntennaFitted::confirmed_by_owner(gain), 22).unwrap()
    };
    // 25 mW are 13.97 dBm, 500 mW are 26.98 dBm and more than the chip has.
    assert_eq!(grant(868_100, 215).power_dbm, 13);
    assert_eq!(grant(868_100, 515).power_dbm, 10);
    assert_eq!(grant(869_618, 215).power_dbm, 22);
    assert_eq!(grant(869_618, 815).power_dbm, 20);
    assert_eq!(grant(869_618, 215).rule, Rule::Eu(4));
    let shares: Vec<_> = EU_BANDS.iter().map(|b| b.duty_permille).collect();
    assert_eq!(shares, [1, 10, 10, 1, 100, 10]);
}

/// 50 mV/m at 3 m into free space: E = sqrt(30 P) / d.
#[test]
fn us_narrow_limit_follows_from_the_field_strength() {
    let watts = (0.05f64 * 3.0).powi(2) / 30.0;
    let dbm = 10.0 * (watts * 1000.0).log10();
    assert!((dbm - -1.25).abs() < 0.01, "{dbm}");
    for bw in [Bandwidth::Khz62, Bandwidth::Khz125, Bandwidth::Khz250] {
        for gain in [-300i16, 0, 215, 500] {
            let grant = Region::Us902.grant(&link(910_525, bw), AntennaFitted::confirmed_by_owner(gain), 22).unwrap();
            let radiated = grant.power_dbm as f64 + gain as f64 / 100.0;
            assert!(radiated <= dbm + 0.01 && radiated > dbm - 1.01, "{bw:?} {gain}: {radiated}");
        }
    }
}

const LIMIT: u32 = 36_000;
const BAND: u8 = 2;

fn paid(mut a: Airtime, ms: u32, now: u64) -> Airtime {
    let r = a.record(BAND, ms, now);
    a.stored(&r);
    a
}

#[test]
fn airtime_must_be_stored_before_it_is_used() {
    let mut a = Airtime::never_used();
    assert_eq!(a.check(BAND, 100, 0), Err(Hold::StoreFirst));
    let record = a.record(BAND, 100, 0);
    assert_eq!(a.check(BAND, 100, 0), Err(Hold::StoreFirst), "made but not stored");
    a.stored(&record);
    assert_eq!(a.check(BAND, 100, 0), Ok(()));
    assert_eq!(a.check(BAND, LIMIT + 1, 0), Err(Hold::Never));
    assert_eq!(a.check(200, 1, 0), Err(Hold::Never));
    // What was paid for counts as used after a restart, and only on that band.
    let mut b = Airtime::restore(&record.bytes, None, 1000);
    assert_eq!(b.left_ms(BAND, 1000), LIMIT - LIMIT / 8);
    assert_eq!(b.left_ms(4, 1000), 360_000);
    assert_eq!(b.check(BAND, 100, 1000), Err(Hold::StoreFirst));
}

#[test]
fn time_that_passed_while_off_counts_if_known() {
    let mut a = paid(Airtime::never_used(), LIMIT, 0);
    let record = a.record(BAND, 0, 0).bytes;
    let minutes = |m: u64| m * 60_000;
    assert_eq!(Airtime::restore(&record, None, 0).left_ms(BAND, 0), 0);
    // The advance may have been used at the last moment before the device went off, so it stays for a full hour.
    let mut late = Airtime::restore(&record, Some(minutes(600)), 0);
    assert_eq!(late.left_ms(BAND, minutes(59)), 0);
    assert_eq!(late.left_ms(BAND, minutes(65)), LIMIT);
}

#[test]
fn damaged_records_count_as_used_up() {
    let good = Airtime::never_used().record(BAND, 100, 0).bytes;
    let mut seed = 7u32;
    for i in 0..RECORD_LEN * 8 {
        let mut bad = good;
        bad[i / 8] ^= 1 << (i % 8);
        assert_eq!(Airtime::restore(&bad, Some(u64::MAX), 0).left_ms(BAND, 0), 0);
    }
    for len in 0..RECORD_LEN + 9 {
        let noise: Vec<u8> = (0..len)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            })
            .collect();
        let mut a = Airtime::restore(&noise, None, u64::MAX / 2);
        assert_eq!(a.left_ms(BAND, u64::MAX / 2), 0);
        assert!(matches!(a.check(BAND, 1, u64::MAX / 2), Err(Hold::Wait(_))));
        a.left_ms(BAND, u64::MAX);
    }
}

/// Item 58 of the Australian class licence, and never more than the chip has.
#[test]
fn australian_power_counts_the_antenna_and_the_density() {
    let grant = |khz, bw, gain| Region::Anz915.grant(&link(khz, bw), AntennaFitted::confirmed_by_owner(gain), 22);
    assert_eq!(grant(916_575, Bandwidth::Khz62, 215).unwrap().power_dbm, 22);
    for (bw, khz) in [(Bandwidth::Khz62, 62.5), (Bandwidth::Khz125, 125.0), (Bandwidth::Khz250, 250.0)] {
        for gain in [0i16, 215, 500, 900, 1500] {
            let got = grant(920_000, bw, gain).unwrap();
            let radiated = got.power_dbm as f64 + gain as f64 / 100.0;
            // 1 W in all, and 25 mW in 3 kHz with 2 dB to spare.
            let most = f64::min(30.0, 10.0 * (25.0 * khz / 3.0f64).log10() - 2.0);
            assert!(radiated <= most + 0.01 && got.rule == Rule::AuDigital, "{bw:?} {gain}: {radiated} of {most}");
        }
    }
    for khz in [915_031, 927_970, 868_100, 910_525] {
        assert_eq!(grant(khz, Bandwidth::Khz62, 215), Err(Refusal::OutsideBand), "{khz}");
    }
    assert!(grant(915_032, Bandwidth::Khz62, 215).is_ok());
}

/// Whatever is asked for, no region gives more than its table says, and nothing outside of its bands.
#[test]
fn no_region_gives_more_than_it_has() {
    let bands: [(Region, &[(u32, u32)]); 3] = [
        (Region::Us902, &[(902_000, 928_000)]),
        (Region::Anz915, &[(915_000, 928_000)]),
        (
            Region::Eu863,
            &[
                (863_000, 865_000),
                (865_000, 868_000),
                (868_000, 868_600),
                (868_700, 869_200),
                (869_400, 869_650),
                (869_700, 870_000),
            ],
        ),
    ];
    for (region, bands) in bands {
        let mut given = 0;
        for khz in (850_000..940_000).step_by(37) {
            for bw in [Bandwidth::Khz62, Bandwidth::Khz125, Bandwidth::Khz250, Bandwidth::Khz500] {
                let half = bw.hz().div_ceil(2);
                let inside = bands.iter().any(|(a, b)| khz * 1000 - half >= a * 1000 && khz * 1000 + half <= b * 1000);
                for wish in [-9, 0, 14, 22, i8::MAX] {
                    let got = region.grant(&link(khz, bw), AntennaFitted::confirmed_by_owner(215), wish);
                    assert_eq!(got.is_ok(), inside, "{region:?} {khz} {bw:?}");
                    if let Ok(g) = got {
                        given += 1;
                        assert!(g.power_dbm <= wish.max(-9) && g.power_dbm <= 22);
                    }
                }
            }
        }
        assert!(given > 100);
    }
}
