//! Text of a fixed largest size.

use core::fmt;
use core::ops::{Deref, Range};

/// Up to `N` bytes of UTF-8. Text that does not fit is cut at a character
/// boundary, never refused: a label that is too long is still a label.
/// Editing goes through [`TextBuf`], which does refuse.
#[derive(Clone, Copy)]
pub struct Str<const N: usize> {
    len: usize,
    bytes: [u8; N],
}

impl<const N: usize> Str<N> {
    #[must_use]
    pub const fn new() -> Self {
        Self { len: 0, bytes: [0; N] }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        self.bytes.get(..self.len).and_then(|b| core::str::from_utf8(b).ok()).unwrap_or("")
    }

    /// Empties it and overwrites what it held, for passwords.
    pub fn wipe(&mut self) {
        (self.bytes, self.len) = ([0; N], 0);
        core::hint::black_box(&mut self.bytes);
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Appends as much of `s` as fits.
    pub fn push_str(&mut self, s: &str) {
        let n = s.floor_char_boundary(N - self.len);
        self.bytes[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
    }

    pub fn push(&mut self, c: char) {
        self.push_str(c.encode_utf8(&mut [0; 4]));
    }

    /// The formatted text; [`text!`](crate::text!) is shorter.
    #[must_use]
    pub fn format(args: fmt::Arguments<'_>) -> Self {
        let mut s = Self::new();
        _ = fmt::write(&mut s, args);
        s
    }
}

impl<const N: usize> Default for Str<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> From<&str> for Str<N> {
    fn from(s: &str) -> Self {
        let mut t = Self::new();
        t.push_str(s);
        t
    }
}

impl<const N: usize> Deref for Str<N> {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl<const N: usize> fmt::Write for Str<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.push_str(s);
        Ok(())
    }
}

impl<const N: usize> fmt::Debug for Str<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl<const N: usize> fmt::Display for Str<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.as_str(), f)
    }
}

impl<const N: usize, T: AsRef<str> + ?Sized> PartialEq<T> for Str<N> {
    fn eq(&self, o: &T) -> bool {
        self.as_str() == o.as_ref()
    }
}

impl<const N: usize> AsRef<str> for Str<N> {
    fn as_ref(&self) -> &str {
        self
    }
}

impl<const N: usize> Eq for Str<N> {}

/// `format!` for a [`Str`] whose size follows from where it goes:
/// `let s: Str<16> = text!("{n} new");`
#[macro_export]
macro_rules! text {
    ($($t:tt)*) => { $crate::Str::format(format_args!($($t)*)) };
}

/// Text that can be edited in place. A field works on any store that
/// implements this; long notes need not live in a [`Str`].
pub trait TextBuf {
    fn text(&self) -> &str;
    /// Replaces the bytes `range` by `with`. Returns false and changes
    /// nothing when it would not fit or `range` does not lie on character
    /// boundaries.
    fn splice(&mut self, range: Range<usize>, with: &str) -> bool;
}

impl<const N: usize> TextBuf for Str<N> {
    fn text(&self) -> &str {
        self
    }

    fn splice(&mut self, r: Range<usize>, with: &str) -> bool {
        splice(&mut self.bytes, &mut self.len, r, with)
    }
}

/// [`TextBuf::splice`] for text kept in `bytes[..len]`.
pub fn splice(bytes: &mut [u8], len: &mut usize, r: Range<usize>, with: &str) -> bool {
    let ok = bytes.get(..*len).is_some_and(|b| core::str::from_utf8(b).is_ok_and(|s| s.get(r.clone()).is_some()));
    let new = len.saturating_sub(r.len()).saturating_add(with.len());
    if !ok || new > bytes.len() {
        return false;
    }
    bytes.copy_within(r.end..*len, r.start + with.len());
    bytes[r.start..r.start + with.len()].copy_from_slice(with.as_bytes());
    *len = new;
    true
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::String;

    #[test]
    fn long_text_is_cut_between_characters() {
        let s = Str::<5>::from("aé€x");
        assert_eq!(s, "aé");
        assert_eq!(text!("{}-{}", 12, "ü") as Str<8>, "12-ü");
    }

    /// Random edits against `String`.
    #[test]
    fn splice_agrees_with_string() {
        let mut seed = 3u32;
        let mut rnd = |n: usize| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as usize % n
        };
        let (mut a, mut b) = (Str::<40>::new(), String::new());
        for _ in 0..20_000 {
            let (x, y) = (rnd(44), rnd(44));
            let r = x.min(y)..x.max(y).min(x.min(y) + 6);
            let with = ["", "a", "€", "éß", "longer text"][rnd(5)];
            let fits = b.get(r.clone()).is_some() && b.len() - r.len() + with.len() <= 40;
            assert_eq!(a.splice(r.clone(), with), fits);
            if fits {
                b.replace_range(r, with);
            }
            assert_eq!(a, b);
        }
    }
}
