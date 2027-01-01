//! Which words the screens have: English, which is part of the program, or
//! those of another language, which somebody has to bring. The tables lie
//! beside Rune in flash, and the memory for one is there only while Rune rests.
//!
//! On the device there is room for one language, and texts of it may be kept
//! anywhere once it was shown. So a second one comes with the next start;
//! English is always there.
use hand_apps::Notice;
use hand_apps::services::{Device, LANGUAGES, Pref, Settings};
use hand_apps::strings::{EN, Strings};

/// The room that the words of a language may take on the device, for ever: the
/// texts and a pointer to each.
pub const ROOM: usize = 96 * 1024;

/// The place in the setting of the language that the owner wants now. The
/// screen reader knows only how English is said, so with it all is English.
pub fn wanted(sys: &(impl Settings + ?Sized)) -> usize {
    if sys.pref(Pref::Speech) != 0 {
        return 0;
    }
    usize::try_from(sys.pref(Pref::Language)).ok().filter(|n| *n <= LANGUAGES.len()).unwrap_or(0)
}

/// See the [module's](self) description.
#[derive(Debug, Default)]
pub struct Tongue {
    /// What was last asked for and answered.
    now: usize,
    here: Option<(usize, &'static Strings)>,
}

impl Tongue {
    pub const NEW: Self = Self { now: 0, here: None };

    /// Follows the setting as far as that goes without loading anything. Gives
    /// the language, as its place in the setting, whose table somebody should
    /// bring: then comes [`Tongue::bring`].
    pub fn follow(&mut self, sys: &mut (impl Settings + Device + ?Sized)) -> (Option<usize>, Option<Notice>) {
        let wanted = wanted(sys);
        if wanted == self.now {
            return (None, None);
        }
        let words = match self.here {
            _ if wanted == 0 => &EN,
            None => return (Some(wanted), None),
            Some((n, w)) if n == wanted => w,
            Some((_, w)) => {
                self.now = wanted;
                return (None, Some(Notice::Told(w.language_later)));
            }
        };
        self.now = wanted;
        sys.set_words(words);
        (None, Some(Notice::Changed))
    }

    /// The words of this language are in memory now, or cannot be had. Then it
    /// is not asked for again, until [`Tongue::retry`].
    pub fn bring(
        &mut self,
        sys: &mut (impl Settings + Device + ?Sized),
        n: usize,
        words: Option<&'static Strings>,
    ) -> Notice {
        self.now = n;
        let Some(w) = words else { return Notice::Refused(EN.language_missing) };
        self.here = Some((n, w));
        sys.set_words(w);
        Notice::Changed
    }

    /// There are other tables now.
    pub fn retry(&mut self) {
        if self.here.is_none() {
            self.now = 0;
        }
    }
}
