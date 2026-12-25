//! One-bit pictures and the icon set of the design packet.

use crate::font::take;

/// A picture stored as rows of bits without gaps, the first pixel in the top
/// bit of the first byte. Set bits are drawn, the others are transparent.
#[derive(Clone, Copy, Debug)]
pub struct Image {
    pub w: i32,
    pub h: i32,
    bits: &'static [u8],
}

impl Image {
    /// A picture whose bits start at byte `at` of `data`. Bits beyond the end
    /// of the data are transparent.
    #[must_use]
    pub const fn new(w: i32, h: i32, data: &'static [u8], at: usize) -> Self {
        let bits = if at <= data.len() { data.split_at(at).1 } else { &[] };
        Self { w, h, bits }
    }

    /// Up to 32 pixels of row `y` from column `x`, leftmost in the top bit.
    #[must_use]
    pub fn row(&self, x: i32, y: i32) -> u32 {
        take(self.bits, (y * self.w + x) as usize, self.w - x)
    }
}

/// The packet's icons, 1 bit per pixel.
pub mod icons {
    use super::Image;

    static DATA: &[u8] = include_bytes!("../assets/icons.bin");

    macro_rules! icon {
        ($name:ident, $w:expr, $h:expr, $at:expr) => {
            #[doc = concat!("`", stringify!($name), "`, ", stringify!($w), " × ", stringify!($h), " px.")]
            pub static $name: Image = Image::new($w, $h, DATA, $at);
        };
    }

    include!("icon_list.rs");
}
