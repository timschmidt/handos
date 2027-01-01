//! The lock behind the lock screen.

mod device;

use device::{Parts, System, Unit};
use embedded_storage_async::nor_flash::NorFlash;
use hand_apps::Id;
use hand_apps::services::*;
use hand_pim::record::Kind;
use hand_pim::store::{Class, Env, PARTNERS_ID};
use hand_system::finish;
use hand_ui::Key;
use hand_vault::Block;

const PIN: &str = "2468";
/// The argument of the PIN page before the security settings.
const SECURITY: u32 = 4;

struct Now;
impl Env for Now {
    fn now(&mut self) -> u32 {
        1
    }
    fn random(&mut self, out: &mut [u8]) {
        out.fill(4);
    }
}

fn check(sys: &mut System) {
    let mut blocks = vec![Block::new(); sys.keeper.blocks()];
    sys.check_code(&mut blocks);
    // The painter of maps gets this memory next.
    assert!(blocks.iter().all(|b| b.as_ref().iter().all(|w| *w == 0)), "{:?}", sys.check());
}

/// A device with a PIN, open, and a private note in it.
fn locked_device(p: &Parts) -> Unit {
    let mut u = Unit::start(p, None);
    let sys = &mut u.stage.sys;
    sys.set_code("", LockStyle::Pin, PIN, false);
    check(sys);
    assert_eq!(sys.check(), Check::Right);
    sys.end_check();
    let id = sys.add_note();
    sys.note_text(id).unwrap().splice(0..0, "Where the key is");
    assert!(sys.set_private(Record::Note, id, true));
    u.wait(3000);
    u
}

/// The code was typed, and before it is compared the side key is pressed.
#[test]
fn a_code_opens_nothing_after_the_lock() {
    for what in [Lock::Device, Lock::Vault, Lock::Notes] {
        let p = Parts::new();
        let mut u = locked_device(&p);
        u.stage.keys(&[Key::Lock, Key::Char(' ')]);
        assert_eq!(u.stage.shell.screen(), Id::Pin);
        let sys = &mut u.stage.sys;
        sys.try_code(what, PIN);
        assert!(sys.code_waits());
        sys.close(what);
        assert_eq!((sys.code_waits(), sys.check()), (false, Check::None));
        check(sys);
        assert!(!sys.is_open(what), "{what:?}");

        // The same by the keys.
        u.stage.type_text(PIN);
        u.stage.keys(&[Key::Enter, Key::Lock]);
        check(&mut u.stage.sys);
        u.stage.shell.notify(&mut u.stage.sys, hand_apps::Notice::Changed, u.stage.now);
        assert!(!u.stage.sys.is_open(Lock::Device));
        assert_eq!(u.stage.shell.screen(), Id::Lock);
    }
}

fn try_wrong(u: &mut Unit) {
    // Longer than any wait.
    u.stage.now += 86_400_000;
    u.wait(1);
    u.stage.sys.try_code(Lock::Device, "1111");
    check(&mut u.stage.sys);
    u.stage.sys.end_check();
}

/// The tenth wrong try is written down before the code is compared. Then the
/// power goes.
#[test]
fn a_power_cut_does_not_save_what_ten_wrong_tries_erase() {
    for erases in [false, true] {
        let p = Parts::new();
        let mut u = locked_device(&p);
        // A computer is paired.
        let class = Class { private: true, ..Class::new(Kind::SYSTEM) };
        finish(u.stage.sys.organiser.store().put(PARTNERS_ID, class, b"a key", &mut Now)).unwrap();
        u.stage.sys.close(Lock::Device);
        u.stage.sys.close(Lock::Vault);
        for _ in 0..ERASE_AFTER {
            try_wrong(&mut u);
        }
        assert_eq!((u.stage.sys.notes(), u.stage.sys.tries().wrong), (1, ERASE_AFTER));
        // As it stands in flash if the power goes at the last of them.
        u.stage.sys.rest.set_pref(Pref::EraseVault, erases.into());
        u.stage.sys.set_level(Level::Volume, 10);
        u.stage.sys.keep();
        let mut u = Unit::start(&p, None);
        assert_eq!(u.stage.sys.pref(Pref::EraseVault), erases.into());
        assert_eq!(u.stage.sys.notes(), usize::from(!erases));
        let left = finish(u.stage.sys.organiser.store().meta(PARTNERS_ID)).unwrap();
        assert_eq!((left.deleted, left.trashed), (erases, None), "the keys of computers");
    }
}

/// With a private note, an SSH key and a paired computer, locked, and one wrong
/// try before all of that goes.
fn one_try_left(p: &Parts) -> Unit {
    let mut u = locked_device(p);
    let sys = &mut u.stage.sys;
    sys.make_key("attic").unwrap();
    let class = Class { private: true, ..Class::new(Kind::SYSTEM) };
    finish(sys.organiser.store().put(PARTNERS_ID, class, b"a key", &mut Now)).unwrap();
    sys.set_pref(Pref::EraseVault, 1);
    sys.keep();
    sys.close(Lock::Device);
    sys.close(Lock::Vault);
    for _ in 1..ERASE_AFTER {
        try_wrong(&mut u);
    }
    u
}

fn unlock(u: &mut Unit) {
    u.stage.now += 86_400_000;
    u.wait(1);
    assert_eq!(u.stage.sys.erased(), None, "before the right code");
    u.stage.sys.try_code(Lock::Device, PIN);
    check(&mut u.stage.sys);
    assert_eq!(u.stage.sys.check(), Check::Right);
    u.stage.sys.end_check();
}

/// Entries of the vault, private notes, and whether a computer is paired.
fn there(u: &mut Unit) -> (usize, usize, bool) {
    let sys = &mut u.stage.sys;
    (sys.secrets(2), sys.notes(), !finish(sys.organiser.store().meta(PARTNERS_ID)).unwrap().deleted)
}

fn told(u: &Unit) -> Option<(u16, u16, bool)> {
    u.stage.sys.erased().map(|e| (e.secrets, e.private, e.paired))
}

/// The try is counted, the notice is written, everything is erased, the notice
/// is made final: wherever the power goes, the next start ends it, and what the
/// owner is told is what is gone.
#[test]
fn a_power_cut_anywhere_ends_with_all_erased_and_the_truth_told() {
    let (mut uncounted, mut cuts) = (0, 0);
    for n in 0.. {
        let p = Parts::new();
        let mut u = one_try_left(&p);
        p.cut_after(Some(n));
        try_wrong(&mut u);
        drop(u);
        let cut = p.cut_after(None);
        let mut u = Unit::start(&p, None);
        let counted = u.stage.sys.tries().wrong >= ERASE_AFTER;
        assert!(u.stage.sys.tries().wrong >= ERASE_AFTER - 1);
        unlock(&mut u);
        let all = (1, 1, true);
        if counted {
            assert_eq!((there(&mut u), told(&u)), ((0, 0, false), Some(all)), "after {n} changes");
            // It is told again until it was seen, and never after that.
            u.stage.sys.close(Lock::Device);
            let mut u = Unit::start(&p, None);
            unlock(&mut u);
            assert_eq!(told(&u), Some(all));
            u.stage.sys.confirm_erased();
            let mut u = Unit::start(&p, None);
            unlock(&mut u);
            assert_eq!(told(&u), None);
        } else {
            // This try was never compared.
            assert_eq!((there(&mut u), told(&u)), ((1, 1, true), None), "after {n} changes");
            uncounted += 1;
        }
        cuts += u32::from(cut);
        if !cut {
            break;
        }
    }
    assert!(uncounted > 0 && cuts > uncounted + 4, "{uncounted} of {cuts}");
}

#[test]
fn what_cannot_be_written_down_is_erased_all_the_same() {
    for full in [false, true] {
        let p = Parts::new();
        let mut u = one_try_left(&p);
        if full {
            let mut s = finish(hand_settings::Store::<_, 3, 96>::mount(Full(p.settings()))).unwrap();
            for key in 0xf000.. {
                if finish(s.set(key, &[7; 500])).is_err() && finish(s.set(key, &[7; 1])).is_err() {
                    break;
                }
            }
            drop(u);
            u = Unit::start(&p, None);
        } else {
            p.fail(true, false);
        }
        try_wrong(&mut u);
        assert_eq!(there(&mut u), (0, 0, false), "{full}");
        p.fail(false, false);
        unlock(&mut u);
        assert_eq!(told(&u), Some((1, 1, true)), "as long as the device is on");
        let mut u = Unit::start(&p, None);
        unlock(&mut u);
        assert_eq!((there(&mut u), told(&u)), ((0, 0, false), None));
    }
}

/// Then nothing is erased yet, and nobody is told that it was.
#[test]
fn a_store_that_fails_is_erased_at_the_next_start() {
    let p = Parts::new();
    let mut u = one_try_left(&p);
    p.fail(false, true);
    try_wrong(&mut u);
    p.fail(false, false);
    assert_eq!(told(&u), None);
    let mut u = Unit::start(&p, None);
    unlock(&mut u);
    assert_eq!((there(&mut u), told(&u)), ((0, 0, false), Some((1, 1, true))));
}

/// A deletion is written down too, and there is no room for anything else.
#[test]
fn a_full_store_is_erased_as_well() {
    let p = Parts::new();
    let mut u = one_try_left(&p);
    let text = "x".repeat(4000);
    let mut n = 0;
    while finish(u.stage.sys.organiser.store().put(0x7000_0000 + n, Class::new(Kind::NOTE), text.as_bytes(), &mut Now))
        .is_ok()
    {
        n += 1;
    }
    assert!(n > 500, "{n}");
    try_wrong(&mut u);
    assert_eq!(there(&mut u).0, 0);
    assert!(!there(&mut u).2);
    unlock(&mut u);
    assert_eq!(told(&u), Some((1, 1, true)));
}

/// The settings alone, as `hand-settings` wants to see them.
struct Full<F>(F);

impl<F: NorFlash> hand_settings::Nor for Full<F> {
    type Error = F::Error;
    async fn read(&mut self, off: u32, buf: &mut [u8]) -> Result<(), F::Error> {
        self.0.read(off, buf).await
    }
    async fn program(&mut self, off: u32, data: &[u8]) -> Result<(), F::Error> {
        self.0.write(off, data).await
    }
    async fn erase(&mut self, at: u32) -> Result<(), F::Error> {
        self.0.erase(at, at + hand_settings::SECTOR).await
    }
}

/// A firmware whose memory was full counted every right code as a wrong one,
/// and the tenth would have erased what is locked.
#[test]
fn without_memory_no_code_is_compared_counted_or_set() {
    let p = Parts::new();
    let mut u = Unit::start(&p, None);
    let sys = &mut u.stage.sys;
    let few = &mut vec![Block::new(); sys.keeper.blocks() - 1];
    for recovery in [false, true] {
        sys.set_code("", LockStyle::Pin, PIN, recovery);
        sys.check_code(few);
        assert_eq!((sys.check(), sys.lock_style()), (Check::NoRoom, LockStyle::Off));
        assert!(!sys.confirm_recovery());
        sys.end_check();
    }

    let p = Parts::new();
    let mut u = locked_device(&p);
    u.stage.sys.set_pref(Pref::EraseVault, 1);
    u.stage.sys.close(Lock::Device);
    u.stage.sys.close(Lock::Vault);
    for _ in 0..=ERASE_AFTER {
        u.stage.sys.try_code(Lock::Device, PIN);
        u.stage.sys.check_code(few);
        assert_eq!(u.stage.sys.check(), Check::NoRoom);
        u.stage.sys.end_check();
        u.stage.sys.set_code(PIN, LockStyle::Pin, "1357", false);
        u.stage.sys.check_code(few);
        assert_eq!(u.stage.sys.check(), Check::NoRoom);
        u.stage.sys.end_check();
    }
    let t = u.stage.sys.tries();
    assert_eq!((t.wrong, t.wait, u.stage.sys.notes()), (0, 0, 1));
    assert!(!u.stage.sys.is_open(Lock::Device));

    // With memory again the old code opens it, also after a restart.
    let mut u = Unit::start(&p, None);
    u.stage.sys.try_code(Lock::Device, PIN);
    check(&mut u.stage.sys);
    assert_eq!((u.stage.sys.check(), u.stage.sys.notes()), (Check::Right, 1));
}

/// Whoever switches it on with the count already full would lose everything
/// at the next start. The right code comes first.
#[test]
fn erasing_is_not_switched_on_with_the_count_full() {
    let p = Parts::new();
    let mut u = locked_device(&p);
    for _ in 0..ERASE_AFTER {
        try_wrong(&mut u);
    }
    u.stage.sys.set_pref(Pref::EraseVault, 1);
    assert_eq!(u.stage.sys.pref(Pref::EraseVault), 0);
    u.stage.now += 86_400_000;
    u.wait(1);
    u.stage.sys.try_code(Lock::Device, PIN);
    check(&mut u.stage.sys);
    u.stage.sys.set_pref(Pref::EraseVault, 1);
    assert_eq!((u.stage.sys.pref(Pref::EraseVault), u.stage.sys.notes()), (1, 1));
}

/// Once after each lock, and with every key before the device switches off.
#[test]
fn secrets_are_wiped_after_the_lock() {
    let p = Parts::new();
    let mut u = locked_device(&p);
    let here = 0_u8;
    let bottom = &raw const here as usize - 64 * 1024;
    let sys = &mut u.stage.sys;
    sys.wipe_secrets(bottom, false);
    assert!(!sys.wipe_secrets(bottom, false));
    sys.close(Lock::Vault);
    assert!(sys.wipe_secrets(bottom, false));
    assert!(!sys.wipe_secrets(bottom, false));
    sys.keep();
    assert!(sys.wipe_secrets(bottom, true));
    assert!(!sys.is_open(Lock::Device) && !sys.is_open(Lock::Vault) && !sys.is_open(Lock::Notes));
    // The next start has everything.
    let mut u = Unit::start(&p, None);
    u.stage.sys.try_code(Lock::Device, PIN);
    check(&mut u.stage.sys);
    assert!(u.stage.sys.is_open(Lock::Notes));
    assert_eq!(u.stage.sys.note(0).unwrap().title, "Where the key is");
}

fn right(u: &mut Unit) {
    check(&mut u.stage.sys);
    u.stage.shell.notify(&mut u.stage.sys, hand_apps::Notice::Changed, u.stage.now);
    u.stage.settle();
}

/// Whoever has just typed the code to come to the page of the lock need not
/// type it again there; a little later, or after the lock, they must.
#[test]
fn the_code_is_asked_once_to_change_the_lock() {
    for (wait, locks, asked) in [(5_000, false, false), (61_000, false, true), (5_000, true, true)] {
        let p = Parts::new();
        let mut u = locked_device(&p);
        u.stage.open(Id::Settings, 0);
        u.stage.open(Id::Pin, SECURITY);
        u.stage.type_text(PIN);
        u.stage.keys(&[Key::Enter]);
        right(&mut u);
        assert_eq!(u.stage.shell.screen(), Id::SettingsPage);
        // The first row is the lock.
        u.stage.keys(&[Key::Enter]);
        assert_eq!(u.stage.shell.screen(), Id::LockSetup);
        if locks {
            u.stage.sys.close(Lock::Vault);
        }
        u.wait(wait);
        // "Nothing" is the last of three, and the PIN has the focus.
        u.stage.keys(&[Key::Down, Key::Down, Key::Enter]);
        assert_eq!(u.stage.sys.code_waits(), !asked, "{wait} {locks}");
        if asked {
            assert_eq!(u.stage.sys.lock_style(), LockStyle::Pin);
            u.stage.type_text(PIN);
            u.stage.keys(&[Key::Enter]);
        }
        right(&mut u);
        assert_eq!(u.stage.sys.lock_style(), LockStyle::Off);
    }
}

/// A wrong code opens no page and is held for nothing.
#[test]
fn a_wrong_code_changes_no_lock() {
    let p = Parts::new();
    let mut u = locked_device(&p);
    u.stage.open(Id::Pin, SECURITY);
    u.stage.type_text("1111");
    u.stage.keys(&[Key::Enter]);
    right(&mut u);
    assert!(!u.stage.sys.holds_code());
    let sys = &mut u.stage.sys;
    sys.set_code("", LockStyle::Off, "", false);
    check(sys);
    assert_eq!((sys.check(), sys.lock_style()), (Check::Wrong, LockStyle::Pin));
}

/// The first PIN counts together with its recovery code, once that is on
/// paper. Without it a forgotten PIN would lock its owner out for good.
#[test]
fn the_first_pin_waits_for_its_recovery_code() {
    let p = Parts::new();
    for proven in [false, true] {
        let mut u = Unit::start(&p, None);
        assert_eq!(u.stage.sys.lock_style(), LockStyle::Off);
        // Its last step.
        u.stage.open(Id::Setup, 5);
        u.stage.type_text(PIN);
        u.stage.keys(&[Key::Enter]);
        right(&mut u);
        assert_eq!(u.stage.shell.screen(), Id::Recovery);
        let code = u.stage.sys.recovery();
        assert_eq!(code.len(), 34);
        // After a rest it is still the same.
        u.stage.keys(&[Key::Lock]);
        u.wait(60_000);
        u.stage.keys(&[Key::Char(' ')]);
        assert_eq!((u.stage.shell.screen(), u.stage.sys.recovery()), (Id::Recovery, code));
        u.stage.type_text(if proven { &code[30..] } else { "0000" });
        u.stage.keys(&[Key::Enter]);
        assert_eq!(u.stage.sys.has_recovery(), proven);
        assert_eq!(u.stage.shell.screen(), if proven { Id::Launcher } else { Id::Recovery });
        u.wait(3000);
    }
    let u = Unit::start(&p, None);
    assert_eq!((u.stage.sys.lock_style(), u.stage.sys.has_recovery()), (LockStyle::Pin, true));
    assert!(!u.stage.sys.is_open(Lock::Device));
}

/// The same in the settings: the present PIN counts until the new one's
/// recovery code is on paper, also over a restart.
#[test]
fn another_pin_waits_for_its_recovery_code() {
    for proven in [false, true] {
        let p = Parts::new();
        let mut u = locked_device(&p);
        u.stage.open(Id::LockSetup, 0);
        u.stage.keys(&[Key::Enter]);
        for pin in [PIN, "97531", "97531"] {
            u.stage.type_text(pin);
            u.stage.keys(&[Key::Enter]);
        }
        assert!(!u.stage.sys.code_waits(), "first the question");
        u.stage.keys(&[Key::Enter]);
        right(&mut u);
        assert_eq!(u.stage.shell.screen(), Id::Recovery);
        let code = u.stage.sys.recovery();
        assert_eq!(code.len(), 34);
        if proven {
            u.stage.type_text(&code[30..]);
            u.stage.keys(&[Key::Enter]);
        }
        assert_eq!(u.stage.sys.has_recovery(), proven);
        u.wait(3000);
        drop(u);
        let mut u = Unit::start(&p, None);
        for (pin, opens) in [(PIN, !proven), ("97531", proven)] {
            u.stage.sys.try_code(Lock::Notes, pin);
            check(&mut u.stage.sys);
            assert_eq!(u.stage.sys.check() == Check::Right, opens, "{proven} {pin}");
            u.stage.sys.end_check();
        }
        assert_eq!(u.stage.sys.note(0).unwrap().title, "Where the key is");
    }
}
