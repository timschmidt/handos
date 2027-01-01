//! What a firmware says about itself, inside its own image.

/// Whether two sides of the border between HandOS and Rune understand each
/// other: the upper halves of their versions are the same (docs/RUNE-ABI.md).
#[must_use]
pub const fn alike(a: u32, b: u32) -> bool {
    a >> 16 == b >> 16 && a >> 16 != 0
}

const MARK: [u8; 16] = *b"HandOS build is\0";

/// The firmware's own numbers. It must know its build to refuse an older one,
/// and `cargo xtask sign` reads them from the image, so that the signed header
/// cannot say anything else.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    /// The number of the release; 0 for a firmware that is none.
    pub build: u32,
    /// The version of the interface to Rune that it speaks.
    pub interface: u32,
}

impl Stamp {
    pub const LEN: usize = 32;

    /// To be kept in a `static` that the finished image really holds.
    #[must_use]
    pub const fn to_bytes(self) -> [u8; Stamp::LEN] {
        let words = [self.build, self.interface, !self.build, !self.interface];
        let mut b = [0; Stamp::LEN];
        let mut i = 0;
        while i < 16 {
            b[i] = MARK[i];
            b[16 + i] = words[i / 4].to_le_bytes()[i % 4];
            i += 1;
        }
        b
    }

    /// For the tool: the stamp in a firmware image. `None` if there is none, or
    /// two that differ.
    #[must_use]
    pub fn find(image: &[u8]) -> Option<Stamp> {
        let mut all = Stamp::each(image);
        let found = all.next()?;
        all.all(|s| s == found).then_some(found)
    }

    /// Every stamp that is whole in these bytes.
    pub(crate) fn each(bytes: &[u8]) -> impl Iterator<Item = Stamp> {
        bytes.windows(Stamp::LEN).filter(|b| b.starts_with(&MARK)).filter_map(|b| {
            let word = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
            let stamp = Stamp { build: word(16), interface: word(20) };
            (stamp.to_bytes() == *b).then_some(stamp)
        })
    }
}
