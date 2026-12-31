//! Bluetooth keyboards between the settings and a radio that is played here.

mod device;

use device::{Parts, System, VERSION, build};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embedded_storage_async::nor_flash::ReadNorFlash as _;
use hand_apps::Notice;
use hand_apps::services::*;
use hand_apps::strings::EN;
use hand_blue::line::{Bonds, FOUND, Found, Line, News, Order, Trouble};
use hand_blue::{Address, Bond};
use hand_pim::zone::Zone;
use hand_system::keyboards::{Now, TIRED_MS};
use hand_system::{Bare, finish};
use hand_vault::Block;

const NOW: i64 = 1_921_200_000;
const KEY: [u8; 16] = *b"a key of 16 byte";

struct Air {
    sys: System,
    line: Line<CriticalSectionRawMutex>,
    ms: u64,
    used: u64,
    watched: bool,
    plugged: bool,
    notice: Option<Notice>,
}

/// What an order is, for comparing.
#[derive(Debug, PartialEq)]
enum Wants {
    /// With our address, and so many bonds.
    On(Address, usize),
    Off,
    Look,
    Calm,
    Pair(Address),
    Answer(bool),
    Cancel,
    Bonds(Vec<Address>),
}

fn addr(n: u8) -> Address {
    Address { bytes: [n, 0, 0, 0, 0, 0xc0], random: true }
}

fn bond(n: u8, checked: bool) -> Bond {
    Bond { name: name(n), address: addr(n), identity: Some([n; 16]), key: KEY, checked }
}

fn name(n: u8) -> hand_blue::Name {
    format!("Board {n}").as_str().into()
}

fn addresses(b: &Bonds) -> Vec<Address> {
    b.iter().flatten().map(|b| b.address).collect()
}

impl Air {
    fn start(p: &Parts, on: bool) -> Self {
        let mut sys = build(p, Bare::new(&EN, VERSION));
        sys.rest.radios[Radio::Bluetooth as usize] = Some(on);
        assert!(sys.open_keyboards(p.keyboards()).is_ok());
        Self { sys, line: Line::new(), ms: 1000, used: 1000, watched: false, plugged: false, notice: None }
    }

    /// Lets time pass, and says what the radio is to do.
    fn wait(&mut self, ms: u64) -> Vec<Wants> {
        self.ms += ms;
        self.sys.set_time(NOW + (self.ms / 1000) as i64, Zone::Utc, self.ms);
        let now = Now { ms: self.ms, watched: self.watched, used: self.used, plugged: self.plugged };
        self.notice = self.sys.exchange_keyboards(&self.line, now);
        let mut all = Vec::new();
        while let Ok(o) = self.line.orders.try_receive() {
            all.push(match o {
                Order::On { own, bonds } => Wants::On(own, addresses(&bonds).len()),
                Order::Off => Wants::Off,
                Order::Look => Wants::Look,
                Order::Calm => Wants::Calm,
                Order::Pair(f) => Wants::Pair(f.address),
                Order::Answer(y) => Wants::Answer(y),
                Order::Cancel => Wants::Cancel,
                Order::Bonds(b) => Wants::Bonds(addresses(&b)),
            });
        }
        all
    }

    fn tell(&mut self, news: News) -> Vec<Wants> {
        assert!(self.line.news.try_send(news).is_ok());
        self.wait(1)
    }

    /// Our own address, as the order to switch on tells it.
    fn begins(&mut self) -> Address {
        match self.wait(1)[..] {
            [Wants::On(own, _)] => own,
            ref other => panic!("{other:?}"),
        }
    }

    fn sees(&mut self, which: &[u8]) {
        let mut all = [None; FOUND];
        for (to, n) in all.iter_mut().zip(which) {
            *to = Some(Found { address: addr(*n), name: name(*n), signal: -50 });
        }
        assert_eq!(self.tell(News::Seen(all)), []);
    }

    fn row(&self, n: u8) -> Keyboard {
        let mut rows = (0..self.sys.keyboards()).map(|i| self.sys.keyboard(i).unwrap());
        rows.find(|k| &*k.name == name(n).as_str()).unwrap_or_else(|| panic!("no {n}"))
    }

    /// The page is open, and the owner has found this one and wants it.
    fn calls(&mut self, n: u8) {
        self.watched = true;
        self.sees(&[n]);
        self.sys.pair_keyboard(self.row(n).id);
        assert_eq!(self.wait(1), [Wants::Pair(addr(n))]);
        assert_eq!(self.step(), Some(KeyboardStep::Calls));
    }

    fn step(&self) -> Option<KeyboardStep> {
        self.sys.keyboard_step().map(|s| s.1)
    }

    /// Paired with a passkey.
    fn with_board(p: &Parts) -> Self {
        let mut a = Self::start(p, true);
        a.watched = true;
        a.begins();
        assert_eq!(a.tell(News::On), []);
        a.calls(1);
        assert_eq!(a.tell(News::Passkey(12_345)), []);
        assert_eq!(a.step(), Some(KeyboardStep::Passkey(12_345)));
        assert_eq!(a.tell(News::Paired(bond(1, true))), [Wants::Bonds(vec![addr(1)])]);
        assert_eq!(a.step(), Some(KeyboardStep::Done));
        a.sys.end_keyboard_step();
        a
    }

    fn check_code(&mut self) {
        let mut memory = vec![Block::new(); self.sys.keeper.blocks()];
        self.sys.check_code(&mut memory);
        assert_eq!(self.sys.check(), Check::Right);
    }
}

#[test]
fn the_radio_stays_off_until_somebody_needs_it() {
    let mut a = Air::start(&Parts::new(), false);
    a.watched = true;
    assert_eq!((a.wait(1), a.sys.keyboards_due()), (vec![], None), "it is off");
    a.watched = false;
    a.sys.set_radio(Radio::Bluetooth, true);
    assert_eq!((a.wait(1), a.sys.keyboards_due()), (vec![], None), "nothing is paired, and nobody looks");
    assert_eq!(&*a.sys.radio(Radio::Bluetooth).detail, "No keyboard paired");
    a.watched = true;
    a.begins();
    assert_eq!(a.tell(News::On), []);
    assert_eq!(a.sys.keyboard_search(), Search::Never);
    a.sys.look_for_keyboards();
    assert_eq!(a.wait(1), [Wants::Look]);
    a.sees(&[1, 2]);
    assert_eq!(a.sys.keyboards(), 2);
    a.watched = false;
    assert_eq!(a.wait(1), [Wants::Off]);
    assert_eq!(a.sys.keyboards(), 0, "nobody keeps who was around");
    assert_eq!(a.wait(100_000), [], "it was told once");
}

#[test]
fn a_paired_keyboard_outlives_a_restart_and_its_key_is_sealed() {
    let p = Parts::new();
    let mut a = Air::with_board(&p);
    let row = a.row(1);
    assert!(row.paired && row.connected && &*row.state == "Connected");
    assert_eq!(&*a.sys.radio(Radio::Bluetooth).detail, "Board 1");
    a.watched = false;
    assert_eq!(a.wait(1), [], "it goes on without the page");
    assert!(!a.sys.not_kept());

    let mut flash = vec![0; p.keyboards().capacity()];
    finish(p.keyboards().read(0, &mut flash)).unwrap();
    assert!(flash.windows(7).any(|w| w == b"Board 1"), "the name is not sealed");
    assert!(!flash.windows(4).any(|w| KEY.windows(4).any(|s| s == w)), "the key is");
    assert!(!flash.windows(4).any(|w| w == [1; 4]), "and what it is known by");

    let mut a = Air::start(&p, true);
    assert!(matches!(a.wait(1)[..], [Wants::On(_, 1)]));
    a.tell(News::On);
    assert_eq!(&*a.row(1).state, "Paired");
    a.tell(News::Back(addr(1)));
    assert_eq!(&*a.row(1).state, "Connected");
    a.tell(News::Lost);
    assert!(!a.row(1).connected);
}

/// Its keys would be there otherwise for whoever has the device.
#[test]
fn no_keyboard_before_the_first_unlocking() {
    const PIN: &str = "2468";
    let p = Parts::new();
    let mut a = Air::with_board(&p);
    a.sys.set_code("", LockStyle::Pin, PIN, false);
    a.check_code();
    drop(a);

    let mut a = Air::start(&p, true);
    assert_eq!((a.wait(100_000), a.sys.keyboards(), a.sys.keyboards_due()), (vec![], 0, None));
    a.sys.try_code(Lock::Device, PIN);
    a.check_code();
    a.used = a.ms;
    assert!(matches!(a.wait(1)[..], [Wants::On(_, 1)]));
    a.tell(News::On);
    a.tell(News::Back(addr(1)));
    // Locked again it stays: it can type the code.
    a.sys.close(Lock::Device);
    assert_eq!(a.wait(1), []);
    assert!(a.row(1).connected);
}

#[test]
fn a_bond_of_another_lock_is_gone() {
    let p = Parts::new();
    drop(Air::with_board(&p));
    // The same flash, but the lock was made anew.
    let q = Parts::new();
    let mut a = Air::start(&q, true);
    a.sys = build(&q, Bare::new(&EN, VERSION));
    a.sys.rest.radios[Radio::Bluetooth as usize] = Some(true);
    assert!(a.sys.open_keyboards(p.keyboards()).is_ok());
    assert_eq!((a.wait(1), a.sys.keyboards()), (vec![], 0));
    drop(a);
    let mut a = Air::start(&p, true);
    assert_eq!((a.wait(1), a.sys.keyboards()), (vec![], 0), "it was removed");
}

#[test]
fn unchecked_only_after_a_yes() {
    let p = Parts::new();
    let mut a = Air::start(&p, true);
    a.watched = true;
    a.begins();
    a.tell(News::On);
    // The radio says that it is paired, but nobody was asked.
    a.calls(2);
    assert_eq!(a.tell(News::Paired(bond(2, false))), [Wants::Bonds(vec![])], "it has to go");
    assert_eq!(a.step(), Some(KeyboardStep::Failed(KeyboardTrouble::Refused)));
    a.sys.end_keyboard_step();
    // Nor one that nobody called.
    assert_eq!(a.tell(News::Paired(bond(3, true))), [Wants::Bonds(vec![])]);

    a.calls(2);
    a.sys.trust_keyboard();
    assert_eq!(a.wait(1), [], "there is no question yet");
    a.tell(News::Unchecked);
    assert_eq!(a.step(), Some(KeyboardStep::Unchecked));
    a.sys.trust_keyboard();
    assert_eq!(a.wait(1), [Wants::Answer(true)]);
    assert_eq!(a.tell(News::Paired(bond(2, false))), [Wants::Bonds(vec![addr(2)])]);
    assert_eq!(&*a.row(2).state, "Connected, not checked");

    // Who leaves the page has not said yes.
    a.calls(4);
    a.tell(News::Unchecked);
    a.watched = false;
    assert_eq!(a.wait(1), [Wants::Cancel]);
    assert_eq!(a.step(), None);
}

#[test]
fn four_and_no_more() {
    let p = Parts::new();
    let mut a = Air::with_board(&p);
    for n in 2..=4 {
        a.tell(News::Lost);
        a.calls(n);
        a.tell(News::Paired(bond(n, true)));
        a.sys.end_keyboard_step();
    }
    a.tell(News::Lost);
    a.sees(&[1, 5]);
    assert_eq!(a.sys.keyboards(), 5, "one that is paired is not listed twice");
    a.sys.pair_keyboard(a.row(5).id);
    assert_eq!(a.wait(1), []);
    assert_eq!(a.step(), Some(KeyboardStep::Failed(KeyboardTrouble::Full)));
    a.sys.end_keyboard_step();
    a.sys.forget_keyboard(a.row(2).id);
    assert_eq!(a.wait(1), [Wants::Bonds(vec![addr(1), addr(3), addr(4)])]);
    let mut a = Air::start(&p, true);
    assert!(matches!(a.wait(1)[..], [Wants::On(_, 3)]));
}

/// Whoever knew the device by its address does not know it any more.
#[test]
fn the_address_changes_once_all_are_forgotten() {
    let p = Parts::new();
    drop(Air::with_board(&p));
    let mut a = Air::start(&p, true);
    let own = a.begins();
    assert_eq!(own.bytes[5] & 0xc0, 0xc0, "a random one that stays");
    a.tell(News::On);
    a.watched = true;
    a.wait(1);
    a.tell(News::Back(addr(1)));
    a.sys.forget_keyboard(a.row(1).id);
    assert_eq!(a.wait(1), [Wants::Off]);
    assert_eq!(a.sys.keyboards(), 0);
    let mut wants = a.tell(News::Off(true));
    while wants.is_empty() {
        assert!(a.sys.keyboards_due().is_some(), "it comes again by itself");
        wants = a.wait(50);
    }
    let [Wants::On(other, 0)] = wants[..] else { panic!("{wants:?}") };
    assert_ne!(other, own);
    drop(a);
    let mut a = Air::start(&p, true);
    a.watched = true;
    assert_eq!(a.begins(), other, "that stays now");
}

#[test]
fn aeroplane_mode_and_the_saver_end_it() {
    for saver in [false, true] {
        let mut a = Air::with_board(&Parts::new());
        a.watched = false;
        a.wait(1);
        let set = |a: &mut Air, on| {
            if saver {
                a.sys.set_flag(Flag::Saver, on);
            } else {
                a.sys.set_flag(Flag::Aeroplane, on);
            }
        };
        set(&mut a, true);
        assert_eq!(a.wait(1), [Wants::Off]);
        assert_eq!(a.tell(News::Off(true)), []);
        assert!(!a.row(1).connected);
        assert_eq!(a.wait(1_000), []);
        set(&mut a, false);
        a.used = a.ms;
        assert!(matches!(a.wait(1)[..], [Wants::On(_, 1)]));
    }
}

#[test]
fn it_stops_on_battery_when_nobody_types() {
    let mut a = Air::with_board(&Parts::new());
    a.watched = false;
    a.wait(1);
    let due = a.sys.keyboards_due().unwrap();
    assert_eq!(due, a.used + TIRED_MS);
    assert_eq!(a.wait(due - a.ms - 1), []);
    assert_eq!(a.wait(1), [Wants::Off]);
    assert_eq!(&*a.sys.radio(Radio::Bluetooth).detail, "Stopped to save battery");
    a.tell(News::Off(true));
    assert_eq!((a.wait(100_000), a.sys.keyboards_due()), (vec![], None));
    a.used = a.ms;
    assert!(matches!(a.wait(1)[..], [Wants::On(_, 1)]));
    a.tell(News::On);
    // With a cable it stays.
    a.plugged = true;
    assert_eq!((a.wait(10 * TIRED_MS), a.sys.keyboards_due()), (vec![], None));
}

#[test]
fn the_owner_hears_of_a_rest_only_if_a_keyboard_was_there() {
    let mut a = Air::with_board(&Parts::new());
    a.tell(News::Lost);
    a.tell(News::Rests);
    assert_eq!(a.notice, Some(Notice::Told(EN.keyboard_rests)));
    assert_eq!(&*a.sys.radio(Radio::Bluetooth).detail, "Waits: others need its memory");
    assert_eq!(a.sys.keyboard_search(), Search::Cannot);
    a.tell(News::On);
    a.tell(News::Rests);
    assert_eq!(a.notice, Some(Notice::Changed), "none was connected");
    a.tell(News::On);
    a.tell(News::Back(addr(1)));
    a.tell(News::Lost);
    a.wait(60_000);
    a.used = a.ms;
    a.tell(News::Rests);
    assert_eq!(a.notice, Some(Notice::Changed), "it went long ago, by itself");
}

/// Nobody tries for ever; whoever opens the page or switches it on does again.
#[test]
fn a_radio_that_does_not_start_is_left_alone() {
    let mut a = Air::with_board(&Parts::new());
    a.watched = false;
    a.wait(1);
    assert_eq!(a.tell(News::Off(false)), []);
    assert_eq!(a.wait(10_000), []);
    assert_eq!(&*a.sys.radio(Radio::Bluetooth).detail, "Does not start");
    a.watched = true;
    assert!(matches!(a.wait(1)[..], [Wants::On(_, 1)]));
    a.tell(News::Off(false));
    a.watched = false;
    a.sys.set_radio(Radio::Bluetooth, false);
    a.wait(1);
    a.sys.set_radio(Radio::Bluetooth, true);
    assert!(matches!(a.wait(1)[..], [Wants::On(_, 1)]));
}

#[test]
fn a_paired_one_that_does_not_know_us_any_more() {
    let mut a = Air::with_board(&Parts::new());
    a.tell(News::Lost);
    assert!(!a.row(1).again);
    a.tell(News::Unusable(addr(1), Trouble::Forgotten));
    assert_eq!(&*a.row(1).state, "Pair it again");
    assert!(a.row(1).again);
    a.tell(News::Back(addr(1)));
    assert_eq!(&*a.row(1).state, "Connected");
    assert!(!a.row(1).again);
    // What the row says can be done right there. This one has another address
    // each day, so it has to be looked for.
    a.tell(News::Lost);
    a.tell(News::Unusable(addr(1), Trouble::Forgotten));
    a.sys.pair_keyboard(a.row(1).id);
    assert_eq!(a.wait(1), [Wants::Look]);
    assert_eq!(a.step(), None);
    a.tell(News::Looked);
    // One that keeps its address is called at once, and if that goes wrong
    // nothing is lost.
    let plain = Bond { identity: None, ..bond(2, true) };
    a.calls(2);
    a.tell(News::Paired(plain));
    a.sys.end_keyboard_step();
    a.tell(News::Lost);
    a.tell(News::Unusable(addr(2), Trouble::Forgotten));
    for well in [false, true] {
        a.sys.pair_keyboard(a.row(2).id);
        assert_eq!(a.wait(1), [Wants::Pair(addr(2))]);
        assert_eq!(a.sys.keyboards(), 2);
        if well {
            a.tell(News::Paired(plain));
            assert_eq!(a.step(), Some(KeyboardStep::Done));
        } else {
            a.tell(News::Failed(Trouble::Gone));
            assert_eq!(a.step(), Some(KeyboardStep::Failed(KeyboardTrouble::Gone)));
        }
        a.sys.end_keyboard_step();
    }
    assert_eq!((a.sys.keyboards(), &*a.row(2).state), (2, "Connected"));
}

/// A flash that takes nothing: the keyboard works, and the owner hears that it
/// will be forgotten.
#[test]
fn what_cannot_be_kept_is_told() {
    let p = Parts::new();
    let mut a = Air::start(&p, true);
    a.watched = true;
    a.begins();
    a.tell(News::On);
    a.calls(1);
    p.cut_after(Some(0));
    a.tell(News::Paired(bond(1, true)));
    assert!(a.row(1).connected);
    assert!(a.sys.not_kept());
}
