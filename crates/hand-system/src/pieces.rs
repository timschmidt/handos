//! What lies beside Rune in its flash image, as the firmware has no room for
//! it: the letters of books, and the words that speech has to know.
//!
//! The image can be missing, damaged, of an older or a newer HandOS, or just be
//! written by an update. Each piece has a sum of its own, and everybody can do
//! without: books get the letters of the interface, and speech has its rules.
//!
//! Everything here points into that image. Whoever writes it takes all of it
//! back first: [`Joined::set_pieces`](crate::joined::Joined::set_pieces) with
//! [`Pieces::NONE`], and the lexicon from the voice.
use hand_books::zip::crc32;
use hand_speech::lexicon::Lexicon;
use hand_ui::font::{Faces, LITERATA};

/// See the [module's](self) description.
#[derive(Clone, Copy, Debug)]
pub struct Pieces {
    pub faces: Option<Faces>,
    pub lexicon: Option<Lexicon<'static>>,
}

/// The names of the faces, in the order of [`Faces::open`].
const FACES: [&str; 4] = ["read", "read-bold", "read-large", "read-large-bold"];

/// The words of a language, packed, if this image has them.
#[must_use]
pub fn words<'a>(image: &'a [u8], code: &str) -> Option<&'a [u8]> {
    let name: hand_ui::Str<16> = hand_ui::text!("words-{code}");
    hand_rune_abi::image::piece(image, &name).filter(|(bytes, sum)| crc32(0, bytes) == *sum).map(|p| p.0)
}

impl Pieces {
    /// Without an image.
    pub const NONE: Self = Self { faces: None, lexicon: None };

    /// What is sound in this image. It reads each piece once.
    #[must_use]
    pub fn open(image: &'static [u8]) -> Self {
        let piece = |name| hand_rune_abi::image::piece(image, name).filter(|(bytes, sum)| crc32(0, bytes) == *sum);
        let [a, b, c, d] = FACES.map(piece);
        let faces = || Faces::open([a?, b?, c?, d?]);
        Self { faces: faces(), lexicon: piece("lexicon").and_then(|p| Lexicon::new(p.0)) }
    }

    /// For a program that has them in itself. Nothing of it may be in the
    /// firmware.
    #[must_use]
    pub fn built_in() -> Self {
        Self { faces: Some(LITERATA), lexicon: Some(Lexicon::builtin()) }
    }
}
