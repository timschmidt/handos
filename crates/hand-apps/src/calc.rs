//! The calculator's arithmetic: reads a line as it is written on paper.

use hand_ui::{Str, TextBuf, text};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    NotUnderstood,
    /// Division by zero, the root of a negative number.
    NotANumber,
    TooLarge,
}

/// What names stand for.
#[derive(Clone, Copy, Debug)]
pub struct Values {
    pub ans: f64,
    pub memory: f64,
    pub radians: bool,
}

/// Brackets and functions inside each other. Each costs stack.
const DEPTH: u8 = 16;

struct Reader<'a> {
    rest: &'a str,
    values: Values,
    depth: u8,
}

/// Calculates `line`. Known are `+ − × ÷ ^ ² %`, brackets, `sin cos tan
/// asin acos atan ln log exp √ π`, `ANS` and `M`. A sign between a number
/// and a bracket or a name may be left out.
pub fn calculate(line: &str, values: Values) -> Result<f64, Error> {
    let mut r = Reader { rest: line, values, depth: 0 };
    let v = r.sum()?;
    if r.peek().is_some() {
        return Err(Error::NotUnderstood);
    }
    match v {
        v if v.is_nan() => Err(Error::NotANumber),
        v if v.is_infinite() => Err(Error::TooLarge),
        v => Ok(v),
    }
}

impl Reader<'_> {
    fn peek(&mut self) -> Option<char> {
        self.rest = self.rest.trim_start();
        self.rest.chars().next()
    }

    fn skip(&mut self, c: char) {
        self.rest = self.rest.strip_prefix(c).unwrap_or(self.rest);
    }

    fn take(&mut self, any: &[char]) -> Option<char> {
        let c = self.peek().filter(|c| any.contains(c))?;
        self.skip(c);
        Some(c)
    }

    fn sum(&mut self) -> Result<f64, Error> {
        let mut v = self.product()?;
        while let Some(op) = self.take(&['+', '-', '−']) {
            let w = self.product()?;
            v = if op == '+' { v + w } else { v - w };
        }
        Ok(v)
    }

    fn product(&mut self) -> Result<f64, Error> {
        let mut v = self.signed()?;
        loop {
            if let Some(op) = self.take(&['*', '×', '/', '÷', ':']) {
                let w = self.signed()?;
                if op == '*' || op == '×' {
                    v *= w;
                } else if w == 0.0 {
                    return Err(Error::NotANumber);
                } else {
                    v /= w;
                }
            } else if self.peek().is_some_and(|c| c == '(' || c == '√' || c == 'π' || c.is_ascii_alphabetic()) {
                v *= self.power()?;
            } else {
                return Ok(v);
            }
        }
    }

    /// −3² is −9, as in books.
    fn signed(&mut self) -> Result<f64, Error> {
        let mut minus = false;
        while let Some(c) = self.take(&['+', '-', '−']) {
            minus ^= c != '+';
        }
        self.power().map(|v| if minus { -v } else { v })
    }

    fn power(&mut self) -> Result<f64, Error> {
        let mut v = self.value()?;
        while let Some(c) = self.take(&['²', '%']) {
            v = if c == '²' { v * v } else { v / 100.0 };
        }
        if self.take(&['^']).is_some() {
            // From the right: 2^3^2 is 2^9.
            self.deeper()?;
            let w = self.signed()?;
            self.depth -= 1;
            v = libm::pow(v, w);
        }
        Ok(v)
    }

    fn deeper(&mut self) -> Result<(), Error> {
        self.depth += 1;
        if self.depth > DEPTH { Err(Error::NotUnderstood) } else { Ok(()) }
    }

    fn value(&mut self) -> Result<f64, Error> {
        match self.peek() {
            Some('(') => {
                self.skip('(');
                self.deeper()?;
                let v = self.sum()?;
                self.depth -= 1;
                // The last bracket may be missing.
                if self.take(&[')']).is_none() && self.peek().is_some() {
                    return Err(Error::NotUnderstood);
                }
                Ok(v)
            }
            Some('√') => {
                self.skip('√');
                self.deeper()?;
                let v = self.value()?;
                self.depth -= 1;
                Ok(libm::sqrt(v))
            }
            Some('π') => {
                self.skip('π');
                Ok(core::f64::consts::PI)
            }
            Some(c) if c.is_ascii_digit() || c == '.' || c == ',' => self.number(),
            Some(c) if c.is_ascii_alphabetic() => self.name(),
            _ => Err(Error::NotUnderstood),
        }
    }

    fn number(&mut self) -> Result<f64, Error> {
        let mut digits: Str<48> = Str::new();
        let mut chars = self.rest.char_indices().peekable();
        let mut end = self.rest.len();
        while let Some((i, c)) = chars.next() {
            match c {
                '0'..='9' => digits.push(c),
                '.' | ',' => digits.push('.'),
                // Only an exponent if a number follows: 2exp(1) is a product.
                'E' | 'e' => {
                    let sign = chars.peek().map(|n| n.1).filter(|c| "+-−".contains(*c));
                    let after = self.rest.get(i + 1 + sign.map_or(0, char::len_utf8)..).unwrap_or("");
                    if !after.starts_with(|c: char| c.is_ascii_digit()) {
                        end = i;
                        break;
                    }
                    digits.push('e');
                    if sign.is_some() {
                        chars.next();
                        digits.push(if sign == Some('+') { '+' } else { '-' });
                    }
                }
                _ => {
                    end = i;
                    break;
                }
            }
        }
        if digits.len() == 48 {
            return Err(Error::NotUnderstood);
        }
        self.rest = self.rest.get(end..).unwrap_or("");
        digits.parse().map_err(|_| Error::NotUnderstood)
    }

    fn name(&mut self) -> Result<f64, Error> {
        let end = self.rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(self.rest.len());
        let (name, rest) = self.rest.split_at(end);
        let is = |s: &str| name.eq_ignore_ascii_case(s);
        self.rest = rest;
        match () {
            () if is("ans") => return Ok(self.values.ans),
            () if is("m") => return Ok(self.values.memory),
            () if is("pi") => return Ok(core::f64::consts::PI),
            () => {}
        }
        self.deeper()?;
        let v = self.value()?;
        self.depth -= 1;
        let turn = if self.values.radians { 1.0 } else { core::f64::consts::PI / 180.0 };
        Ok(match () {
            // Exact where the angle is: the sine of 180° is 0.
            () if is("sin") => exact(libm::sin(v * turn)),
            () if is("cos") => exact(libm::cos(v * turn)),
            () if is("tan") => {
                let c = exact(libm::cos(v * turn));
                if c == 0.0 { f64::NAN } else { exact(libm::sin(v * turn)) / c }
            }
            () if is("asin") => libm::asin(v) / turn,
            () if is("acos") => libm::acos(v) / turn,
            () if is("atan") => libm::atan(v) / turn,
            () if is("ln") && v > 0.0 => libm::log(v),
            () if is("log") && v > 0.0 => libm::log10(v),
            () if is("ln") || is("log") => f64::NAN,
            () if is("exp") => libm::exp(v),
            () => return Err(Error::NotUnderstood),
        })
    }
}

fn exact(v: f64) -> f64 {
    if v.abs() < 1e-15 { 0.0 } else { v }
}

fn trim_zeros(s: &str) -> &str {
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { s }
}

/// Writes a result. `places` is an index into `Strings::places`.
#[must_use]
pub fn show(v: f64, places: u8, comma: bool) -> Str<24> {
    let e: Str<32> = text!("{v:.9e}");
    let (mantissa, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let fixed = match places {
        1 => Some(2),
        2 => Some(4),
        _ => None,
    };
    let mut s: Str<24> = match fixed {
        Some(p) if exp < 12 && (v == 0.0 || exp >= -(p as i32)) => text!("{v:.p$}"),
        _ if places == 3 && v != 0.0 => {
            let group = exp.div_euclid(3) * 3;
            let m: Str<24> = text!("{:.4}", v / libm::pow(10.0, group.into()));
            text!("{}E{group}", trim_zeros(&m))
        }
        _ if (-5..10).contains(&exp) => {
            let m: Str<24> = text!("{v:.*}", (9 - exp).max(0) as usize);
            trim_zeros(&m).into()
        }
        _ => text!("{}E{exp}", trim_zeros(mantissa)),
    };
    for (i, c) in s.clone().char_indices().rev() {
        match c {
            '-' => _ = s.splice(i..i + 1, "−"),
            '.' if comma => _ = s.splice(i..i + 1, ","),
            _ => {}
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calc(s: &str) -> Result<f64, Error> {
        calculate(s, Values { ans: 7.0, memory: 3.0, radians: false })
    }

    /// Against Rust's own arithmetic, written beside each line.
    #[test]
    fn reads_what_is_written() {
        for (s, want) in [
            ("1+2*3", 7.0),
            ("(1+2)*3", 9.0),
            ("2 − 3 − 4", -5.0),
            ("16 ÷ 4 ÷ 2", 2.0),
            ("−3²", -9.0),
            ("(−3)²", 9.0),
            ("2^3^2", 512.0),
            ("2^−1", 0.5),
            ("2(3+4)", 14.0),
            ("2π", 2.0 * core::f64::consts::PI),
            ("√16", 4.0),
            ("√(9+16", 5.0),
            ("2√9", 6.0),
            ("sin 30", 0.5),
            ("sin(180)", 0.0),
            ("cos 90", 0.0),
            ("tan 45", 1.0),
            ("atan 1", 45.0),
            ("ln exp 2", 2.0),
            ("log 1000", 3.0),
            ("1.5E3", 1500.0),
            ("1,5", 1.5),
            ("868E3", 868_000.0),
            ("2e-3", 0.002),
            ("2E−3", 0.002),
            ("2exp(0)", 2.0),
            ("ANS / 2", 3.5),
            ("3M", 9.0),
            ("200 × 15%", 30.0),
            ("--4", 4.0),
        ] {
            let got = calc(s).unwrap_or_else(|e| panic!("{s}: {e:?}"));
            assert!((got - want).abs() < 1e-12, "{s}: {got}");
        }
    }

    #[test]
    fn refuses_what_makes_no_sense() {
        for s in ["", "1+", "*3", "1 2", ")", "()", "foo(1)", "1..2", "2)", "sin", "^2"] {
            assert_eq!(calc(s), Err(Error::NotUnderstood), "{s}");
        }
        for s in ["1/0", "√(−1)", "ln 0", "tan 90", "asin 2"] {
            assert_eq!(calc(s), Err(Error::NotANumber), "{s}");
        }
        assert_eq!(calc("10^400"), Err(Error::TooLarge));
        let mut deep: Str<64> = Str::new();
        (0..60).for_each(|_| deep.push('('));
        assert_eq!(calc(&deep), Err(Error::NotUnderstood));
    }

    /// Any order of keys ends with a number or an error.
    #[test]
    fn random_lines_do_no_harm() {
        let parts =
            ["1", "2.5", "(", ")", "+", "−", "×", "÷", "^", "²", "√", "sin", "ln", "E", "ANS", "π", " ", "%", "é"];
        let mut seed = 1u32;
        for _ in 0..40_000 {
            let mut s: Str<64> = Str::new();
            for _ in 0..seed % 14 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                s.push_str(parts[(seed >> 8) as usize % parts.len()]);
            }
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            if let Ok(v) = calc(&s) {
                assert!(v.is_finite());
                (0..4).for_each(|p| assert!(!show(v, p, false).is_empty()));
            }
        }
    }

    #[test]
    fn results_are_short_and_true() {
        for (v, places, want) in [
            (83.755_381, 1, "83.76"),
            (2.0 / 3.0, 0, "0.6666666667"),
            (0.1 + 0.2, 0, "0.3"),
            (-5.0, 0, "−5"),
            (1e10, 0, "1E10"),
            (9_999_999_999.0, 0, "9999999999"),
            (1.25e-7, 0, "1.25E−7"),
            (0.001, 1, "0.001"),
            (0.0, 2, "0.0000"),
            (47_000.0, 3, "47E3"),
            (0.000_22, 3, "220E−6"),
            (0.0, 3, "0"),
            (120_000.0, 0, "120000"),
        ] {
            assert_eq!(show(v, places, false), want);
        }
        assert_eq!(show(-1.5, 1, true), "−1,50");
    }
}
