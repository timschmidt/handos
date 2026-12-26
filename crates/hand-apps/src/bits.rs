//! Whole numbers as a computer keeps them: hexadecimal, decimal, octal and
//! binary, in words of 8 to 64 bits, with the operators for single bits.

use crate::calc::Error;
use core::fmt::Write as _;
use hand_ui::Str;

/// In the order of `Strings::bases`.
pub const BASES: [u32; 4] = [16, 10, 8, 2];
/// In the order of the words offered.
pub const WIDTHS: [u32; 4] = [8, 16, 32, 64];

/// How many bits a number has, and whether the first one is its sign.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Word {
    pub bits: u32,
    pub signed: bool,
}

impl Word {
    /// Cuts off what a word has no room for.
    #[must_use]
    pub fn cut(self, v: u64) -> u64 {
        v & (u64::MAX >> (64 - self.bits.clamp(1, 64)))
    }

    /// With its sign, if it has one.
    #[must_use]
    pub fn value(self, v: u64) -> i128 {
        let v = self.cut(v);
        if self.signed && v >> (self.bits - 1) & 1 == 1 { i128::from(v) - (1 << self.bits) } else { v.into() }
    }

    /// The bits of a number, if it is whole and there is room for it.
    #[must_use]
    pub fn whole(self, v: f64) -> Option<u64> {
        let i = v as i128;
        let bits = self.cut(i as u64);
        (i as f64 == v && self.value(bits) == i).then_some(bits)
    }
}

/// Brackets and signs inside each other. Each costs stack.
const DEPTH: u8 = 16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Token {
    Number(u64),
    Op(Op),
    Open,
    Close,
    End,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Op {
    Or,
    Xor,
    And,
    Left,
    Right,
    Plus,
    Minus,
    Times,
    Over,
    Rest,
    Not,
}

impl Op {
    /// What binds closer has more, as in C.
    fn rank(self) -> u8 {
        match self {
            Self::Or => 1,
            Self::Xor => 2,
            Self::And => 3,
            Self::Left | Self::Right => 4,
            Self::Plus | Self::Minus => 5,
            Self::Times | Self::Over | Self::Rest => 6,
            Self::Not => 0,
        }
    }
}

struct Reader<'a> {
    rest: &'a str,
    base: u32,
    word: Word,
    ans: u64,
    depth: u8,
}

/// Calculates `line`, in which numbers are written in `base`, or after `0x`,
/// `0o` or `0b` in another one. Known are `+ − × ÷ %`, `& | ^ ~ << >>`, the
/// words `and or xor not mod shl shr`, brackets and `ANS`. What a word has no
/// room for is lost, as in a computer.
pub fn calculate(line: &str, base: u32, word: Word, ans: u64) -> Result<u64, Error> {
    let mut r = Reader { rest: line, base, word, ans, depth: 0 };
    let v = r.sum(1)?;
    if r.next()? == Token::End { Ok(v) } else { Err(Error::NotUnderstood) }
}

impl Reader<'_> {
    fn next(&mut self) -> Result<Token, Error> {
        self.rest = self.rest.trim_start();
        let Some(c) = self.rest.chars().next() else { return Ok(Token::End) };
        if c.is_ascii_alphanumeric() {
            let end = self.rest.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(self.rest.len());
            let (word, rest) = self.rest.split_at(end);
            self.rest = rest;
            return self.word(word);
        }
        let two = self.rest.get(..2).unwrap_or("");
        let (op, len) = match c {
            '(' => (Token::Open, 1),
            ')' => (Token::Close, 1),
            '+' => (Token::Op(Op::Plus), 1),
            '-' | '−' => (Token::Op(Op::Minus), c.len_utf8()),
            '*' | '×' => (Token::Op(Op::Times), c.len_utf8()),
            '/' | '÷' => (Token::Op(Op::Over), c.len_utf8()),
            '%' => (Token::Op(Op::Rest), 1),
            '&' => (Token::Op(Op::And), 1),
            '|' => (Token::Op(Op::Or), 1),
            '^' => (Token::Op(Op::Xor), 1),
            '~' => (Token::Op(Op::Not), 1),
            '<' if two == "<<" => (Token::Op(Op::Left), 2),
            '>' if two == ">>" => (Token::Op(Op::Right), 2),
            _ => return Err(Error::NotUnderstood),
        };
        self.rest = self.rest.get(len..).unwrap_or("");
        Ok(op)
    }

    fn word(&self, s: &str) -> Result<Token, Error> {
        // First, since `AND` begins like a hexadecimal number.
        const WORDS: [(&str, Op); 7] = [
            ("and", Op::And),
            ("or", Op::Or),
            ("xor", Op::Xor),
            ("not", Op::Not),
            ("mod", Op::Rest),
            ("shl", Op::Left),
            ("shr", Op::Right),
        ];
        if let Some((_, op)) = WORDS.iter().find(|w| w.0.eq_ignore_ascii_case(s)) {
            return Ok(Token::Op(*op));
        }
        if s.eq_ignore_ascii_case("ans") {
            return Ok(Token::Number(self.word.cut(self.ans)));
        }
        let (digits, base) = match s.as_bytes() {
            [b'0', b'x' | b'X', ..] => (&s[2..], 16),
            [b'0', b'o' | b'O', ..] => (&s[2..], 8),
            // In a hexadecimal number this b is a digit.
            [b'0', b'b' | b'B', _, ..] if self.base != 16 => (&s[2..], 2),
            _ => (s, self.base),
        };
        if digits.is_empty() || !digits.chars().all(|c| c.is_digit(base)) {
            return Err(Error::NotUnderstood);
        }
        match u64::from_str_radix(digits, base) {
            Ok(v) if self.word.cut(v) == v => Ok(Token::Number(v)),
            _ => Err(Error::TooLarge),
        }
    }

    /// The next one, left where it is.
    fn peek(&mut self) -> Result<Token, Error> {
        let rest = self.rest;
        let t = self.next();
        self.rest = rest;
        t
    }

    fn deeper(&mut self) -> Result<(), Error> {
        self.depth += 1;
        if self.depth > DEPTH { Err(Error::NotUnderstood) } else { Ok(()) }
    }

    /// Operators of this rank and above.
    fn sum(&mut self, rank: u8) -> Result<u64, Error> {
        let mut v = self.value()?;
        while let Token::Op(op) = self.peek()? {
            if op.rank() < rank || op == Op::Not {
                break;
            }
            _ = self.next()?;
            let w = self.sum(op.rank() + 1)?;
            v = self.join(v, op, w)?;
        }
        Ok(v)
    }

    fn value(&mut self) -> Result<u64, Error> {
        let v = match self.next()? {
            Token::Number(v) => v,
            Token::Open => {
                self.deeper()?;
                let v = self.sum(1)?;
                self.depth -= 1;
                // The last bracket may be missing.
                match self.peek()? {
                    Token::Close => _ = self.next()?,
                    Token::End => {}
                    _ => return Err(Error::NotUnderstood),
                }
                v
            }
            Token::Op(op @ (Op::Not | Op::Minus | Op::Plus)) => {
                self.deeper()?;
                let v = self.value()?;
                self.depth -= 1;
                match op {
                    Op::Not => !v,
                    Op::Minus => v.wrapping_neg(),
                    _ => v,
                }
            }
            _ => return Err(Error::NotUnderstood),
        };
        Ok(self.word.cut(v))
    }

    fn join(&self, v: u64, op: Op, w: u64) -> Result<u64, Error> {
        let (a, b) = (self.word.value(v), self.word.value(w));
        let far = w >= self.word.bits.into();
        let out = match op {
            Op::Or => v | w,
            Op::Xor => v ^ w,
            Op::And => v & w,
            Op::Left => {
                if far {
                    0
                } else {
                    v << w
                }
            }
            // A negative number stays one.
            Op::Right => (a >> w.min(127)) as u64,
            Op::Plus => v.wrapping_add(w),
            Op::Minus => v.wrapping_sub(w),
            Op::Times => v.wrapping_mul(w),
            Op::Over | Op::Rest if b == 0 => return Err(Error::NotANumber),
            Op::Over => (a / b) as u64,
            Op::Rest => (a % b) as u64,
            Op::Not => return Err(Error::NotUnderstood),
        };
        Ok(self.word.cut(out))
    }
}

/// Writes a number, without what tells its base.
#[must_use]
pub fn show(v: u64, base: u32, word: Word) -> Str<72> {
    let (mut out, v) = (Str::new(), if base == 10 { word.value(v) } else { word.cut(v).into() });
    _ = match base {
        16 => write!(out, "{v:X}"),
        8 => write!(out, "{v:o}"),
        2 => write!(out, "{v:b}"),
        _ if v < 0 => write!(out, "−{}", -v),
        _ => write!(out, "{v}"),
    };
    out
}

#[cfg(test)]
mod tests {
    extern crate std;

    #[test]
    fn only_a_whole_number_with_room_is_taken_over() {
        let word = |bits, signed| Word { bits, signed };
        for (v, w, want) in [
            (84.0, word(32, true), Some(84)),
            (-1.0, word(8, true), Some(0xff)),
            (-1.0, word(8, false), None),
            (255.0, word(8, false), Some(255)),
            (255.0, word(8, true), None),
            (-128.0, word(8, true), Some(0x80)),
            (0.5, word(64, true), None),
            (1e30, word(64, false), None),
            (18_446_744_073_709_551_616.0, word(64, false), None),
            (f64::MAX, word(64, true), None),
            (f64::NAN, word(64, true), None),
            (f64::INFINITY, word(64, true), None),
        ] {
            assert_eq!(w.whole(v), want, "{v} {w:?}");
        }
    }

    use super::*;
    use proptest::prelude::*;
    use std::format;
    use std::string::ToString;

    const W: Word = Word { bits: 32, signed: true };

    fn hex(s: &str) -> Result<u64, Error> {
        calculate(s, 16, W, 0x2A)
    }

    #[test]
    fn numbers_and_names() {
        for (line, v) in [
            ("FF", 0xFF),
            ("ff and F0", 0xF0),
            ("add", 0xADD),
            ("0b1", 0xB1),
            ("0x10 | 1", 0x11),
            ("0o17", 0xF),
            ("~0", 0xFFFF_FFFF),
            ("not 0 xor 1", 0xFFFF_FFFE),
            ("−1", 0xFFFF_FFFF),
            ("1 << 4 + 1", 0x20),
            ("6 & 3 | 8 ^ 1", 0xB),
            ("(1 + 2) × (3", 9),
            ("ANS mod 5", 2),
            ("−8 >> 1", 0xFFFF_FFFC),
            ("−7 ÷ 2", 0xFFFF_FFFD),
            ("1 << 20", 0),
            ("FFFFFFFF + 1", 0),
        ] {
            assert_eq!(hex(line), Ok(v), "{line}");
        }
        assert_eq!(calculate("0b101 + 1", 10, W, 0), Ok(6));
        assert_eq!(calculate("100000000", 16, W, 0), Err(Error::TooLarge));
        assert_eq!(calculate("256", 10, Word { bits: 8, signed: false }, 0), Err(Error::TooLarge));
        for bad in ["", "G", "1 1", "(", ")", "1 +", "1 ~ 2", "0x", "< 1", "1 < 2", "é", "&", "1 and"] {
            assert_eq!(hex(bad), Err(Error::NotUnderstood), "{bad:?}");
        }
        assert_eq!((hex("1 ÷ 0"), hex("1 % 0")), (Err(Error::NotANumber), Err(Error::NotANumber)));
        assert_eq!(hex(&"(".repeat(60)), Err(Error::NotUnderstood));
        assert_eq!(hex(&"~".repeat(60)), Err(Error::NotUnderstood));
    }

    #[test]
    fn the_same_bits_in_every_base() {
        let v = 0xFFFF_FF80;
        assert_eq!([16, 10, 8].map(|b| show(v, b, W).to_string()), ["FFFFFF80", "−128", "37777777600"]);
        assert_eq!(show(v, 10, Word { signed: false, ..W }), "4294967168");
        assert_eq!(show(u64::MAX, 2, Word { bits: 64, signed: true }).len(), 64);
        assert_eq!(show(1 << 63, 10, Word { bits: 64, signed: true }), "−9223372036854775808");
    }

    proptest! {
        /// Against 128 bits, in which nothing is lost.
        #[test]
        fn it_calculates_like_a_wider_machine(a: u64, b: u64, k in 0..4_usize, signed: bool, op in 0..10_usize) {
            let word = Word { bits: WIDTHS[k], signed };
            let (a, b) = (word.cut(a), word.cut(b) >> if op > 7 { word.bits - 7 } else { 0 });
            let (x, y) = (word.value(a), word.value(b));
            let sign = ["+", "−", "×", "÷", "%", "&", "|", "^", "<<", ">>"][op];
            let want = match op {
                0 => Some(x + y),
                1 => Some(x - y),
                2 => Some(x.wrapping_mul(y)),
                3 => x.checked_div(y),
                4 => x.checked_rem(y),
                5 => Some(x & y),
                6 => Some(x | y),
                7 => Some(x ^ y),
                8 => Some(if b < 64 { x << b } else { 0 }),
                _ => Some(x >> b.min(127)),
            };
            for base in BASES {
                let line = format!("{} {sign} {}", show(a, base, word), show(b, base, word));
                let got = calculate(&line, base, word, 0);
                prop_assert_eq!(got, want.map(|v| word.cut(v as u64)).ok_or(Error::NotANumber), "{}", line);
            }
        }

        #[test]
        fn noise_does_no_harm(line in ".{0,64}", k in 0..4_usize, signed: bool) {
            _ = calculate(&line, BASES[k], Word { bits: WIDTHS[k], signed }, 7);
        }
    }
}
