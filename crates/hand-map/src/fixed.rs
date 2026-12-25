//! The few functions of trigonometry that positions need, in whole numbers.
//!
//! The device's processor has no hardware for 64-bit floating point, and
//! 32-bit floating point is too coarse for a position on a street map. Values
//! here are `i64` with 60 bits after the point, so they range over ±8 with
//! steps of 1e-18. PC and device get the same last bit.

pub const ONE: i64 = 1 << 60;
pub const PI: i64 = 3_622_009_729_038_561_421;
const LN2: i64 = 799_144_290_325_165_979;

pub fn mul(a: i64, b: i64) -> i64 {
    ((i128::from(a) * i128::from(b) + (1 << 59)) >> 60) as i64
}

/// `a / b`; the caller makes sure that the result is within ±8.
pub fn div(a: i64, b: i64) -> i64 {
    if b == 0 {
        return if a < 0 { i64::MIN } else { i64::MAX };
    }
    ((i128::from(a) << 60) / i128::from(b)) as i64
}

/// Square root of a number with 120 bits after the point.
pub fn sqrt_wide(a: u128) -> i64 {
    a.isqrt() as i64
}

pub fn square_wide(a: i64) -> u128 {
    u128::from(a.unsigned_abs()) * u128::from(a.unsigned_abs())
}

/// Sine and cosine of an angle in radians.
pub fn sin_cos(angle: i64) -> (i64, i64) {
    let quarter = PI / 2;
    let turns = (angle + if angle < 0 { -quarter / 2 } else { quarter / 2 }) / quarter;
    let x = angle - turns * quarter;
    let x2 = mul(x, x);
    // Taylor series from the smallest term; x is at most 0.79.
    let series = |first: i64| {
        let (mut sum, mut k) = (ONE, first);
        while k > 1 {
            sum = ONE - mul(sum, x2) / (k * (k - 1));
            k -= 2;
        }
        sum
    };
    let (s, c) = (mul(x, series(19)), series(18));
    match turns.rem_euclid(4) {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    }
}

/// Sum of `z - z^3/3 + z^5/5 …` (`alternating`), or with all signs positive.
fn odd_series(z: i64, alternating: bool) -> i64 {
    let z2 = if alternating { -mul(z, z) } else { mul(z, z) };
    let (mut power, mut sum, mut k) = (z, z, 3);
    while power != 0 && k < 80 {
        power = mul(power, z2);
        sum += power / k;
        k += 2;
    }
    sum
}

/// Angle of the direction `(x, y)`, from -π to π. Any common scale will do.
pub fn atan2(y: i64, x: i64) -> i64 {
    let (ax, ay) = (x.unsigned_abs(), y.unsigned_abs());
    if ax == 0 && ay == 0 {
        return 0;
    }
    let (low, high) = (ax.min(ay), ax.max(ay));
    let t = ((u128::from(low) << 60) / u128::from(high)) as i64;
    // Above tan(π/8) go through the angle's distance from π/4.
    let a = if t > 477_555_894_427_555_000 {
        PI / 4 + odd_series(div(t - ONE, t + ONE), true)
    } else {
        odd_series(t, true)
    };
    let a = if ay > ax { PI / 2 - a } else { a };
    let a = if x < 0 { PI - a } else { a };
    if y < 0 { -a } else { a }
}

/// Natural logarithm. What would pass the range, stops at -7.9.
pub fn ln(x: i64) -> i64 {
    // e^-7.9
    if x <= ONE / 2697 {
        return -ONE / 10 * 79;
    }
    // x = m * 2^e with m in 1..2.
    let e = 3 - i64::from(x.leading_zeros());
    let m = if e >= 0 { x >> e } else { x << -e };
    e * LN2 + 2 * odd_series(div(m - ONE, m + ONE), false)
}

/// `e^x` for x up to 2.
pub fn exp(x: i64) -> i64 {
    let k = x.div_euclid(LN2);
    let r = x - k * LN2;
    let (mut sum, mut n) = (ONE, 20);
    while n > 0 {
        sum = ONE + mul(sum, r) / n;
        n -= 1;
    }
    match k {
        0..=2 => sum << k,
        -62..0 => sum >> -k,
        _ => 0,
    }
}

/// Inverse hyperbolic tangent, for |x| < 1.
pub fn atanh(x: i64) -> i64 {
    (ln(ONE + x) - ln(ONE - x)) / 2
}

/// Hyperbolic sine and cosine for |x| below 2.
pub fn sinh_cosh(x: i64) -> (i64, i64) {
    let (a, b) = (exp(x), exp(-x));
    ((a - b) / 2, (a + b) / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(v: f64) -> i64 {
        (v * ONE as f64) as i64
    }
    fn f(v: i64) -> f64 {
        v as f64 / ONE as f64
    }

    #[test]
    fn agrees_with_floating_point() {
        for i in -400..=400 {
            let a = f64::from(i) / 64.0;
            let (s, c) = sin_cos(q(a));
            assert!((f(s) - a.sin()).abs() < 1e-15 && (f(c) - a.cos()).abs() < 1e-15, "{a}");
            for j in -7..=7 {
                let b = f64::from(j) / 3.0;
                let want = a.atan2(b);
                assert!((f(atan2(q(a), q(b))) - want).abs() < 1e-15, "{a} {b}");
            }
            let x = f64::from(i) / 401.0;
            // The standard library's own `atanh` is off by 1e-14 near 1.
            let want = ((1.0 + x).ln() - (1.0 - x).ln()) / 2.0;
            assert!((f(atanh(q(x))) - want).abs() < 2e-15, "{x}");
            let y = f64::from(i) / 200.0;
            assert!((f(exp(q(y))) - y.exp()).abs() < 4e-15, "{y}");
            let (sh, ch) = sinh_cosh(q(y));
            assert!((f(sh) - y.sinh()).abs() < 4e-15 && (f(ch) - y.cosh()).abs() < 4e-15);
            if i > 0 {
                let v = f64::from(i) / 60.0;
                assert!((f(ln(q(v))) - v.ln()).abs() < 1e-15, "{v}");
            }
        }
        assert_eq!(atan2(0, 0), 0);
        assert_eq!(sqrt_wide(square_wide(-12345)), 12345);
    }

    #[test]
    fn extremes_do_not_panic() {
        for v in [i64::MIN, i64::MIN + 1, -1, 0, 1, i64::MAX] {
            atan2(v, 1);
            atan2(1, v);
            ln(v);
            div(v, 0);
        }
    }
}
