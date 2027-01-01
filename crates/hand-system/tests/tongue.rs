//! Which language the screens have while settings change, and when a table has
//! to be brought.
use hand_apps::Notice;
use hand_apps::fake::Fake;
use hand_apps::services::*;
use hand_apps::strings::EN;
use hand_sim::languages::words;
use hand_system::tongue::Tongue;

/// The places of German and French in the setting.
const DE: usize = 1;
const FR: usize = 2;

fn want(sys: &mut Fake, language: usize) {
    sys.set_pref(Pref::Language, language as i32);
}

fn shows(sys: &Fake, language: usize) -> bool {
    std::ptr::eq(sys.words(), words(language))
}

#[test]
fn whoever_keeps_english_brings_nothing() {
    let (mut sys, mut t) = (Fake::default(), Tongue::NEW);
    assert_eq!(t.follow(&mut sys), (None, None));
    sys.set_pref(Pref::Language, 99);
    assert_eq!(t.follow(&mut sys), (None, None));
    assert!(shows(&sys, 0));
}

#[test]
fn one_language_is_brought_once() {
    let (mut sys, mut t) = (Fake::default(), Tongue::NEW);
    want(&mut sys, DE);
    assert_eq!(t.follow(&mut sys), (Some(DE), None));
    // Until somebody has done it.
    assert_eq!(t.follow(&mut sys), (Some(DE), None));
    assert_eq!(t.bring(&mut sys, DE, Some(words(DE))), Notice::Changed);
    assert!(shows(&sys, DE));
    for (next, says) in [(0, Notice::Changed), (DE, Notice::Changed)] {
        want(&mut sys, next);
        assert_eq!(t.follow(&mut sys), (None, Some(says)));
        assert!(shows(&sys, next));
        assert_eq!(t.follow(&mut sys), (None, None));
    }
    // There is room for one. The other comes with the next start, and until
    // then the first one stays, in which this is said.
    want(&mut sys, FR);
    assert_eq!(t.follow(&mut sys), (None, Some(Notice::Told(words(DE).language_later))));
    assert!(shows(&sys, DE));
    assert_eq!(t.follow(&mut sys), (None, None));
    let mut t = Tongue::NEW;
    assert_eq!(t.follow(&mut sys), (Some(FR), None));
}

#[test]
fn without_a_table_it_stays_english_and_asks_again_after_an_update() {
    let (mut sys, mut t) = (Fake::default(), Tongue::NEW);
    want(&mut sys, FR);
    assert_eq!(t.follow(&mut sys), (Some(FR), None));
    assert_eq!(t.bring(&mut sys, FR, None), Notice::Refused(EN.language_missing));
    assert!(shows(&sys, 0));
    assert_eq!(t.follow(&mut sys), (None, None), "it would be tried for ever");
    t.retry();
    assert_eq!(t.follow(&mut sys), (Some(FR), None));
    _ = t.bring(&mut sys, FR, Some(words(FR)));
    // One that is there stays through the next update.
    t.retry();
    assert_eq!(t.follow(&mut sys), (None, None));
    assert!(shows(&sys, FR));
}

/// It knows only how English is said.
#[test]
fn the_screen_reader_has_english() {
    let (mut sys, mut t) = (Fake::default(), Tongue::NEW);
    want(&mut sys, DE);
    sys.set_pref(Pref::Speech, 1);
    assert_eq!(t.follow(&mut sys), (None, None));
    sys.set_pref(Pref::Speech, 0);
    assert_eq!(t.follow(&mut sys), (Some(DE), None));
    _ = t.bring(&mut sys, DE, Some(words(DE)));
    sys.set_pref(Pref::Speech, 1);
    assert_eq!(t.follow(&mut sys), (None, Some(Notice::Changed)));
    assert!(shows(&sys, 0));
    sys.set_pref(Pref::Speech, 0);
    assert_eq!(t.follow(&mut sys), (None, Some(Notice::Changed)));
    assert!(shows(&sys, DE));
}
