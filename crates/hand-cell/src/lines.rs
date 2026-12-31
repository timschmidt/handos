//! What comes from the modem, cut into lines.

/// A message has 192 octets at most, which are 384 digits; no other line comes near that.
pub const LONGEST: usize = 400;

/// Collects a line. What is longer than any line that is of use is dropped whole.
pub struct Lines {
    line: [u8; LONGEST],
    len: usize,
    /// How long the last whole one is: it stays until the next byte comes.
    whole: usize,
    /// The line is too long: wait for its end.
    lost: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Got {
    /// See [`Lines::line`].
    Line,
    /// The modem waits for a message, 27.005, 3.5.1: four characters, and no end of a line follows.
    Prompt,
}

impl Default for Lines {
    fn default() -> Self {
        Self::new()
    }
}

impl Lines {
    #[must_use]
    pub const fn new() -> Self {
        Self { line: [0; LONGEST], len: 0, lost: false, whole: 0 }
    }

    /// The line that has just ended, never empty. Bytes that are no ASCII stand as `?`.
    #[must_use]
    pub fn line(&self) -> &str {
        core::str::from_utf8(&self.line[..self.whole]).unwrap_or("").trim()
    }

    /// Whatever began before is not to be ended.
    pub fn clear(&mut self) {
        (self.len, self.lost) = (0, false);
    }

    pub fn put(&mut self, b: u8) -> Option<Got> {
        match b {
            b'\r' | b'\n' => {
                self.whole = core::mem::take(&mut self.len);
                (!core::mem::take(&mut self.lost) && !self.line().is_empty()).then_some(Got::Line)
            }
            // A line of noise may be one zero after the other.
            0 => None,
            b' ' if self.len == 1 && self.line[0] == b'>' && !self.lost => {
                self.len = 0;
                Some(Got::Prompt)
            }
            _ => {
                match self.line.get_mut(self.len) {
                    Some(to) => {
                        *to = if matches!(b, b' '..=b'~') { b } else { b'?' };
                        self.len += 1;
                    }
                    None => self.lost = true,
                }
                None
            }
        }
    }
}

/// What stands behind `name` and its colon.
#[must_use]
pub fn after<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    Some(line.strip_prefix(name)?.strip_prefix(':')?.trim_start())
}

/// The values of an answer: separated by commas, and none inside of quotes counts.
#[derive(Clone)]
pub struct Values<'a>(Option<&'a str>);

#[must_use]
pub fn values(s: &str) -> Values<'_> {
    Values(Some(s))
}

impl<'a> Iterator for Values<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        let s = self.0?;
        let mut quoted = false;
        let end = s.bytes().position(|b| {
            quoted ^= b == b'"';
            b == b',' && !quoted
        });
        let (value, rest) = match end {
            Some(i) => (&s[..i], Some(&s[i + 1..])),
            None => (s, None),
        };
        self.0 = rest;
        let value = value.trim();
        Some(value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value))
    }
}

/// The value at a place, as a number.
#[must_use]
pub fn number(s: &str, at: usize) -> Option<u32> {
    let v = values(s).nth(at)?;
    if v.bytes().all(|b| b.is_ascii_digit()) { v.parse().ok() } else { None }
}
