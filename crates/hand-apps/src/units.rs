//! Units of measure, with the ratios that define them.

/// One unit is `ratio.0 / ratio.1` of the quantity's own, from `zero` on.
#[derive(Clone, Copy, Debug)]
pub struct Unit {
    pub sign: &'static str,
    ratio: (f64, f64),
    /// Where its scale begins, in the quantity's own unit. Not 0 for degrees.
    zero: f64,
}

const fn u(sign: &'static str, n: f64, d: f64) -> Unit {
    Unit { sign, ratio: (n, d), zero: 0.0 }
}

/// In the order of `Strings::quantities`.
pub const QUANTITIES: [&[Unit]; 12] = [
    // Length
    &[
        u("m", 1.0, 1.0),
        u("km", 1000.0, 1.0),
        u("cm", 1.0, 100.0),
        u("mm", 1.0, 1000.0),
        u("in", 254.0, 10_000.0),
        u("ft", 3048.0, 10_000.0),
        u("yd", 9144.0, 10_000.0),
        u("mi", 1_609_344.0, 1000.0),
        u("nmi", 1852.0, 1.0),
    ],
    // Mass
    &[
        u("kg", 1.0, 1.0),
        u("g", 1.0, 1000.0),
        u("mg", 1.0, 1_000_000.0),
        u("t", 1000.0, 1.0),
        u("oz", 45_359_237.0, 1_600_000_000.0),
        u("lb", 45_359_237.0, 100_000_000.0),
        u("st", 635_029_318.0, 100_000_000.0),
    ],
    // Temperature
    &[
        Unit { sign: "°C", ratio: (1.0, 1.0), zero: 273.15 },
        Unit { sign: "°F", ratio: (5.0, 9.0), zero: 2298.35 / 9.0 },
        u("K", 1.0, 1.0),
    ],
    // Area
    &[
        u("m²", 1.0, 1.0),
        u("km²", 1_000_000.0, 1.0),
        u("ha", 10_000.0, 1.0),
        u("cm²", 1.0, 10_000.0),
        u("ft²", 9_290_304.0, 100_000_000.0),
        u("ac", 40_468_564_224.0, 10_000_000.0),
        u("mi²", 2_589_988_110_336.0, 1_000_000.0),
    ],
    // Volume
    &[
        u("l", 1.0, 1.0),
        u("ml", 1.0, 1000.0),
        u("m³", 1000.0, 1.0),
        u("gal US", 3_785_411_784.0, 1_000_000_000.0),
        u("gal UK", 454_609.0, 100_000.0),
        u("pt US", 473_176_473.0, 1_000_000_000.0),
        u("pt UK", 56_826_125.0, 100_000_000.0),
        u("cup US", 2_365_882_365.0, 10_000_000_000.0),
        u("fl oz US", 295_735_295_625.0, 10_000_000_000_000.0),
    ],
    // Speed
    &[
        u("m/s", 1.0, 1.0),
        u("km/h", 1000.0, 3600.0),
        u("mph", 44_704.0, 100_000.0),
        u("kn", 1852.0, 3600.0),
        u("ft/s", 3048.0, 10_000.0),
    ],
    // Pressure
    &[
        u("Pa", 1.0, 1.0),
        u("hPa", 100.0, 1.0),
        u("bar", 100_000.0, 1.0),
        u("atm", 101_325.0, 1.0),
        u("psi", 6_894.757_293_168, 1.0),
        u("mmHg", 133.322_387_415, 1.0),
    ],
    // Energy
    &[
        u("J", 1.0, 1.0),
        u("kJ", 1000.0, 1.0),
        u("Wh", 3600.0, 1.0),
        u("kWh", 3_600_000.0, 1.0),
        u("cal", 4184.0, 1000.0),
        u("kcal", 4184.0, 1.0),
        u("BTU", 1_055.055_852_62, 1.0),
    ],
    // Power
    &[
        u("W", 1.0, 1.0),
        u("kW", 1000.0, 1.0),
        // 550 pounds, a foot high, in a second; 75 kilograms, a metre high.
        u("hp", 745.699_871_582_270_2, 1.0),
        u("PS", 73_549_875.0, 100_000.0),
    ],
    // Time
    &[
        u("s", 1.0, 1.0),
        u("min", 60.0, 1.0),
        u("h", 3600.0, 1.0),
        u("d", 86_400.0, 1.0),
        u("wk", 604_800.0, 1.0),
        u("a", 31_557_600.0, 1.0),
    ],
    // Angle
    &[
        u("°", 1.0, 1.0),
        u("′", 1.0, 60.0),
        u("″", 1.0, 3600.0),
        u("rad", 180.0, core::f64::consts::PI),
        u("gon", 9.0, 10.0),
        u("mil", 9.0, 160.0),
    ],
    // Data
    &[
        u("B", 1.0, 1.0),
        u("bit", 1.0, 8.0),
        u("kB", 1e3, 1.0),
        u("MB", 1e6, 1.0),
        u("GB", 1e9, 1.0),
        u("KiB", 1024.0, 1.0),
        u("MiB", 1_048_576.0, 1.0),
        u("GiB", 1_073_741_824.0, 1.0),
    ],
];

/// So much of `from`, in `to`. Both belong to one quantity.
#[must_use]
pub fn convert(v: f64, from: &Unit, to: &Unit) -> f64 {
    if from.sign == to.sign {
        return v;
    }
    // One division at the end: what is a whole number stays one.
    let (n, d) = (from.ratio.0 * to.ratio.1, from.ratio.1 * to.ratio.0);
    let shift = from.zero - to.zero;
    if shift == 0.0 { v * n / d } else { (v * n + shift * from.ratio.1 * to.ratio.1) / d }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn between(v: f64, from: &str, to: &str) -> f64 {
        let find = |s: &str, q: &'static [Unit]| q.iter().find(|u| u.sign == s);
        let q = QUANTITIES.iter().find(|q| find(from, q).is_some()).unwrap();
        convert(v, find(from, q).unwrap(), find(to, q).unwrap())
    }

    /// Out of the definitions, and the tables of NIST SP 811.
    #[test]
    fn known_values() {
        for (v, from, to, want) in [
            (1.0, "mi", "km", 1.609_344),
            (1.0, "in", "mm", 25.4),
            (26.2, "mi", "m", 42_164.812_8),
            (1.0, "lb", "kg", 0.453_592_37),
            (16.0, "oz", "lb", 1.0),
            (14.0, "lb", "st", 1.0),
            (100.0, "°C", "°F", 212.0),
            (-40.0, "°F", "°C", -40.0),
            (0.0, "K", "°C", -273.15),
            (1.0, "ac", "ft²", 43_560.0),
            (640.0, "ac", "mi²", 1.0),
            (1.0, "gal US", "fl oz US", 128.0),
            (8.0, "pt UK", "gal UK", 1.0),
            (100.0, "km/h", "mph", 62.137_119_223_733_4),
            (1.0, "atm", "mmHg", 760.0 / 1.000_000_142_466),
            (1.0, "atm", "psi", 14.695_948_775_5),
            (1.0, "kWh", "kJ", 3600.0),
            (1.0, "hp", "W", 745.699_871_582),
            (180.0, "°", "rad", core::f64::consts::PI),
            (6400.0, "mil", "°", 360.0),
            (1.0, "GiB", "MB", 1_073.741_824),
            (1.0, "kB", "bit", 8000.0),
        ] {
            let got = between(v, from, to);
            assert!((got - want).abs() <= want.abs().max(1e-3) * 1e-9, "{v} {from} is {got} {to}, not {want}");
        }
    }

    #[test]
    fn there_and_back_is_the_same() {
        for q in QUANTITIES {
            for a in q {
                for b in q {
                    for v in [-40.0, 0.0, 1.0, 37.5, 1e9] {
                        let back = convert(convert(v, a, b), b, a);
                        assert!((back - v).abs() <= v.abs().max(300.0) * 1e-12, "{v} {} {}: {back}", a.sign, b.sign);
                    }
                }
            }
            // One name for one unit.
            assert!((1..q.len()).all(|i| q[..i].iter().all(|u| u.sign != q[i].sign)));
        }
    }
}
