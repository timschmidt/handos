//! The languages of the screens. On the device their tables lie in flash and
//! one of them is unpacked when it is wanted; here they are part of the
//! program, and each stays once it was shown.
use hand_apps::services::{Device, LANGUAGES, Settings};
use hand_apps::strings::{EN, Strings};
use hand_system::tongue;
use std::sync::OnceLock;

/// The words of a language, by its place in the setting.
///
/// # Panics
/// If a table was made from other English words than these.
#[must_use]
pub fn words(n: usize) -> &'static Strings {
    static ALL: [OnceLock<&'static Strings>; LANGUAGES.len()] = [const { OnceLock::new() }; LANGUAGES.len()];
    let Some((all, code)) = n.checked_sub(1).and_then(|i| Some((ALL.get(i)?, LANGUAGES[i]))) else { return &EN };
    all.get_or_init(|| {
        let table = hand_languages::table(code).expect("each has a table");
        let form = hand_words::Table::open(table).expect("a table");
        let room = Box::leak(vec![0; hand_words::needs::<Strings>(&form)].into_boxed_slice());
        hand_words::load(table, &EN, room, &mut vec![0; hand_words::SCRATCH]).expect("of these words")
    })
}

/// Gives the screens the language that the owner wants. True if they have
/// another one now.
pub fn follow(sys: &mut (impl Settings + Device + ?Sized)) -> bool {
    let words = words(tongue::wanted(sys));
    let is_new = !std::ptr::eq(words, sys.words());
    if is_new {
        sys.set_words(words);
    }
    is_new
}
