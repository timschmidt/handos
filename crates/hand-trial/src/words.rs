//! The last words of a firmware that ends itself, in memory that outlives a restart.
//!
//! Another reset can come at any moment while they are written, such as that of the second watchdog. So each word is
//! one store, and the mark that says that there is something is the last of them.

/// Words of text.
pub const TEXT: usize = 16;
/// Of memory: the mark, the length, the text.
pub const ALL: usize = TEXT + 2;
pub type Bytes = [u8; TEXT * 4];

const MARK: u32 = 0x6c61_7374;

/// The places to be written, in this order, and what goes there. Text that is too long is cut at a character.
pub fn pack(text: &str) -> impl Iterator<Item = (usize, u32)> + '_ {
    let text = &text.as_bytes()[..text.floor_char_boundary(TEXT * 4)];
    let words = text.chunks(4).map(|b| {
        let mut w = [0; 4];
        w[..b.len()].copy_from_slice(b);
        u32::from_le_bytes(w)
    });
    // What stood there before goes first: half of it could be taken for these.
    [(0, 0), (1, text.len() as u32)].into_iter().chain((2..).zip(words)).chain([(0, MARK)])
}

/// What was written there. `None` if nothing was, or not to its end.
#[must_use]
pub fn unpack<'b>(all: &[u32; ALL], to: &'b mut Bytes) -> Option<&'b str> {
    let [MARK, len, words @ ..] = all else { return None };
    to.as_chunks_mut::<4>().0.iter_mut().zip(words).for_each(|(to, w)| *to = w.to_le_bytes());
    core::str::from_utf8(to.get(..*len as usize)?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::String;

    /// Whatever stood there: a reset after any word leaves the old text, none, or the new one.
    #[test]
    fn never_half_a_text() {
        let long = "ä".repeat(40);
        let texts = ["", "x", "panic in build 1234, image 0a1b2c3d", "watchdog", &long];
        for old in texts {
            for new in texts {
                let mut all = [0; ALL];
                pack(old).for_each(|(i, w)| all[i] = w);
                let steps = pack(new).count();
                for (n, (i, w)) in pack(new).enumerate() {
                    all[i] = w;
                    let mut b = [0; TEXT * 4];
                    let want: String = new.chars().take(32).collect();
                    assert_eq!(unpack(&all, &mut b), (n + 1 == steps).then_some(&*want), "{old} {new} {n}");
                }
            }
        }
    }

    #[test]
    fn whatever_is_in_the_memory() {
        let mut b = [0; TEXT * 4];
        assert_eq!(unpack(&[0; ALL], &mut b), None);
        assert_eq!(unpack(&[u32::MAX; ALL], &mut b), None);
        for len in [1, 64, 65, u32::MAX] {
            let mut all = [u32::MAX; ALL];
            (all[0], all[1]) = (MARK, len);
            assert_eq!(unpack(&all, &mut b), None, "{len}");
        }
    }
}
