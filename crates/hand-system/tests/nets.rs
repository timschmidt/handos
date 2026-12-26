//! Wi-Fi between the settings and a radio that is played here.

mod device;

use device::{Parts, System, VERSION, build};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embedded_storage_async::nor_flash::ReadNorFlash as _;
use hand_apps::services::*;
use hand_apps::strings::EN;
use hand_net::wifi::Offers;
use hand_pim::zone::Zone;
use hand_system::nets::{Do, FOUND, Line, News, Report, Seen, Ssid, Trouble};
use hand_system::{Bare, finish};
use hand_vault::Block;

const SECRET: &str = "correct horse";
const NOW: i64 = 1_921_200_000;

struct Air {
    sys: System,
    line: Line<CriticalSectionRawMutex>,
    ms: u64,
    watched: bool,
    id: u8,
}

/// What an order is, for comparing.
#[derive(Debug, PartialEq)]
enum Wants {
    Look,
    Join(String, Option<String>),
    Leave,
    Off,
}

fn seen(name: &str, offers: Offers, signal: i8) -> Seen {
    Seen { ssid: Ssid::new(name.as_bytes()).unwrap(), offers, signal }
}

impl Air {
    /// After a start, with Wi-Fi on or off.
    fn start(p: &Parts, on: bool) -> Self {
        let mut sys = build(p, Bare::new(&EN, VERSION));
        sys.rest.radios[Radio::Wifi as usize] = Some(on);
        assert!(sys.open_networks(p.networks()).is_ok());
        Self { sys, line: Line::new(), ms: 1000, watched: false, id: 0 }
    }

    /// Lets time pass, and says what the radio is to do.
    fn wait(&mut self, ms: u64) -> Option<Wants> {
        self.ms += ms;
        self.sys.set_time(NOW + (self.ms / 1000) as i64, Zone::Utc, self.ms);
        self.sys.exchange_nets(&self.line, self.watched);
        let o = self.line.orders.try_receive().ok()?;
        assert!(self.line.orders.try_receive().is_err(), "one at a time");
        self.id = o.id;
        Some(match o.what {
            Do::Look => Wants::Look,
            Do::Leave => Wants::Leave,
            Do::Off => Wants::Off,
            Do::Join(w) => Wants::Join(
                String::from_utf8(w.ssid.bytes().to_vec()).unwrap(),
                w.password.map(|p| p.as_str().to_string()),
            ),
        })
    }

    fn tell(&mut self, news: News) -> Option<Wants> {
        assert!(self.line.reports.try_send(Report { id: self.id, news }).is_ok());
        self.wait(1)
    }

    fn hear(&mut self, list: &[Seen]) -> Option<Wants> {
        let mut all = [None; FOUND];
        all.iter_mut().zip(list).for_each(|(to, s)| *to = Some(*s));
        self.tell(News::Seen(all))
    }

    fn row(&self, name: &str) -> (usize, Network) {
        let rows = (0..self.sys.networks()).map(|i| (i, self.sys.network(i).unwrap()));
        rows.into_iter().find(|n| &*n.1.name == name).unwrap_or_else(|| panic!("no {name}"))
    }

    fn says(&self, name: &str) -> String {
        self.row(name).1.state.to_string()
    }

    fn join(&mut self, name: &str, password: &str) -> Option<Wants> {
        self.sys.join(self.row(name).0, password);
        self.wait(1)
    }

    /// The owner has opened the list, and joined this one.
    fn with_home(p: &Parts) -> Self {
        let mut a = Self::start(p, true);
        a.watched = true;
        assert_eq!(a.wait(1), Some(Wants::Look));
        assert_eq!(a.hear(&[seen("home", Offers::Wpa2, -50)]), None);
        assert_eq!(a.join("home", SECRET), wants_home());
        assert_eq!(a.says("home"), "Joining…");
        assert_eq!(a.tell(News::Joined), None);
        a
    }
}

fn wants_home() -> Option<Wants> {
    Some(Wants::Join("home".into(), Some(SECRET.into())))
}

#[test]
fn nothing_happens_before_somebody_wants_it() {
    let mut a = Air::start(&Parts::new(), false);
    a.watched = true;
    assert_eq!((a.wait(1), a.sys.nets_due()), (None, None), "it is off");
    a.watched = false;
    a.sys.set_radio(Radio::Wifi, true);
    assert_eq!((a.wait(100_000), a.sys.nets_due()), (None, None), "no network is known, and nobody looks");
    a.watched = true;
    assert_eq!(a.wait(1), Some(Wants::Look));
    assert!(!a.sys.networks_known());
    assert_eq!(a.hear(&[]), None);
    assert!(a.sys.networks_known() && a.sys.networks() == 0);
    assert_eq!(a.wait(10_000), Some(Wants::Look));
    assert!(a.sys.networks_known(), "it was looked for once");
    assert_eq!(a.hear(&[seen("cafe", Offers::Open, -40)]), None, "never by itself");
    a.watched = false;
    assert_eq!(a.wait(1), Some(Wants::Off));
}

#[test]
fn a_network_is_joined_again_after_a_restart() {
    let p = Parts::new();
    let a = Air::with_home(&p);
    let (_, n) = a.row("home");
    assert!(n.connected && n.saved && n.locked && n.bars == 4 && &*n.state == "Connected, WPA2");
    assert_eq!(&*a.sys.radio(Radio::Wifi).detail, "home");

    let mut flash = vec![0; p.networks().capacity()];
    finish(p.networks().read(0, &mut flash)).unwrap();
    assert!(flash.windows(4).any(|w| w == b"home"), "the name is not sealed");
    assert!(!flash.windows(4).any(|w| SECRET.as_bytes().windows(4).any(|s| s == w)), "the password is");

    let mut a = Air::start(&p, true);
    assert_eq!(a.wait(1), Some(Wants::Look));
    assert_eq!(a.hear(&[seen("other", Offers::Wpa2, -30), seen("home", Offers::Wpa2, -60)]), wants_home());
    assert_eq!(a.tell(News::Joined), None);
    assert_eq!((a.wait(600_000), a.sys.nets_due()), (None, None), "it stays, and nobody looks around");
    assert_eq!(a.tell(News::Lost), Some(Wants::Look), "at once");
}

#[test]
fn a_wrong_password_is_not_saved() {
    let p = Parts::new();
    let mut a = Air::start(&p, true);
    a.watched = true;
    a.wait(1);
    a.hear(&[seen("home", Offers::Wpa2, -50)]);
    assert_eq!(a.join("home", "short"), None, "that cannot be one");
    assert_eq!(a.says("home"), "Wrong password");
    assert!(a.join("home", "wrong horse").is_some());
    a.tell(News::Failed(Trouble::Password));
    let (_, n) = a.row("home");
    assert!(!n.saved && !n.connected && &*n.state == "Wrong password");
    assert_eq!(Air::start(&p, true).wait(1), None, "nothing is known");
    assert_eq!(a.join("home", SECRET), wants_home());
    a.tell(News::Joined);
    assert!(a.row("home").1.saved);
}

/// While nothing known is around the radio is off, and the pauses grow.
#[test]
fn a_radio_that_finds_nothing_rests() {
    let p = Parts::new();
    drop(Air::with_home(&p));
    let mut a = Air::start(&p, true);
    let mut pauses = vec![];
    for _ in 0..7 {
        assert_eq!(a.wait(1), Some(Wants::Look));
        assert_eq!(a.hear(&[seen("other", Offers::Wpa2, -30)]), Some(Wants::Off));
        let due = a.sys.nets_due().unwrap() - a.ms;
        assert_eq!(a.wait(due - 1), None);
        pauses.push(due.div_ceil(1000));
    }
    assert_eq!(pauses, [30, 60, 120, 240, 480, 480, 480]);
}

/// The owner of the network has changed it.
#[test]
fn a_password_that_does_not_fit_any_more_is_asked_for() {
    let p = Parts::new();
    drop(Air::with_home(&p));
    let mut a = Air::start(&p, true);
    let home = [seen("home", Offers::Wpa2, -50)];
    let mut tries = 0;
    for _ in 0..40 {
        match a.wait(60_000) {
            Some(Wants::Look) => {
                if a.hear(&home) == wants_home() {
                    tries += 1;
                    a.tell(News::Failed(Trouble::Password));
                }
            }
            Some(Wants::Off) | None => {}
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(tries, 2);
    assert!(!a.row("home").1.saved, "the screen asks for a new one");
    assert_eq!(a.join("home", "a new password"), Some(Wants::Join("home".into(), Some("a new password".into()))));
}

#[test]
fn a_forgotten_network_is_left_and_stays_forgotten() {
    let p = Parts::new();
    let mut a = Air::with_home(&p);
    a.sys.forget(a.row("home").0);
    assert_eq!(a.wait(1), Some(Wants::Leave));
    assert_eq!(a.says("home"), "WPA2");
    assert_eq!(a.tell(News::Done), Some(Wants::Look));
    assert_eq!(a.hear(&[seen("home", Offers::Wpa2, -50)]), None);
    let mut a = Air::start(&p, true);
    assert_eq!((a.wait(1), a.sys.networks()), (None, 0));
}

/// One that is not around can be forgotten too.
#[test]
fn saved_networks_are_listed_wherever_the_device_is() {
    let p = Parts::new();
    drop(Air::with_home(&p));
    let mut a = Air::start(&p, true);
    a.watched = true;
    a.wait(1);
    assert_eq!(a.hear(&[seen("other", Offers::Wpa2, -30)]), None);
    let (_, n) = a.row("home");
    assert!(n.saved && n.bars == 0 && &*n.state == "Saved");
}

#[test]
fn an_open_twin_is_not_joined_under_a_known_name() {
    let p = Parts::new();
    drop(Air::with_home(&p));
    let mut a = Air::start(&p, true);
    a.watched = true;
    a.wait(1);
    assert_eq!(a.hear(&[seen("home", Offers::Open, -20)]), None);
    let twin = (0..a.sys.networks()).find(|i| !a.sys.network(*i).unwrap().locked).unwrap();
    a.sys.join(twin, "");
    assert_eq!(a.wait(1), None);
    assert_eq!(&*a.sys.network(twin).unwrap().state, "Forget it first");
}

/// The driver of the radio has no WPA3.
#[test]
fn what_the_radio_cannot_do_is_said() {
    let mut a = Air::start(&Parts::new(), true);
    a.watched = true;
    a.wait(1);
    a.hear(&[
        seen("both", Offers::Wpa2Wpa3, -50),
        seen("new", Offers::Wpa3, -50),
        seen("old", Offers::Broken, -50),
        seen("firm", Offers::Enterprise, -50),
    ]);
    for (name, says) in [("new", "Needs WPA3"), ("old", "Not safe: old"), ("firm", "Needs a login")] {
        assert_eq!((a.says(name).as_str(), a.row(name).1.locked), (says, false), "nobody asks for a password");
        assert_eq!(a.join(name, ""), None);
    }
    assert_eq!(a.says("both"), "Uses WPA2");
    assert_eq!(a.join("both", SECRET), Some(Wants::Join("both".into(), Some(SECRET.into()))));
}

#[test]
fn aeroplane_mode_switches_it_off_and_back_on() {
    let mut a = Air::with_home(&Parts::new());
    a.watched = false;
    a.sys.set_flag(Flag::Aeroplane, true);
    assert_eq!(a.wait(1), Some(Wants::Off));
    assert_eq!(a.tell(News::Done), None);
    assert_eq!(a.wait(1_000_000), None);
    assert_eq!(a.sys.radio(Radio::Wifi).on, Some(false));
    a.sys.set_flag(Flag::Aeroplane, false);
    assert_eq!(a.wait(1), Some(Wants::Look));
}

#[test]
fn nothing_is_joined_before_the_first_unlocking() {
    const PIN: &str = "2468";
    let p = Parts::new();
    let mut a = Air::with_home(&p);
    let check = |sys: &mut System| sys.check_code(&mut vec![Block::new(); sys.keeper.blocks()]);
    a.sys.set_code("", LockStyle::Pin, PIN, false);
    check(&mut a.sys);
    assert_eq!(a.sys.check(), Check::Right);
    drop(a);

    let mut a = Air::start(&p, true);
    assert_eq!((a.wait(100_000), a.sys.nets_due()), (None, None));
    a.sys.try_code(Lock::Device, PIN);
    check(&mut a.sys);
    assert_eq!(a.sys.check(), Check::Right);
    assert_eq!(a.wait(1), Some(Wants::Look));
    // Locked again it goes on.
    a.sys.close(Lock::Device);
    assert_eq!(a.hear(&[seen("home", Offers::Wpa2, -50)]), wants_home());
}

#[test]
fn a_radio_that_does_not_answer_is_started_anew() {
    let mut a = Air::start(&Parts::new(), true);
    a.watched = true;
    assert_eq!(a.wait(1), Some(Wants::Look));
    let late = a.id;
    assert_eq!(a.wait(59_000), None);
    assert_eq!(a.wait(2_000), Some(Wants::Off));
    a.id = late;
    assert_eq!(a.hear(&[seen("cafe", Offers::Open, -40)]), None);
    assert_eq!(a.sys.networks(), 0, "an answer to something else");
    assert_eq!(a.wait(10_000), Some(Wants::Look));
}

/// Somebody is about to touch a row.
#[test]
fn rows_keep_their_places_while_the_list_is_open() {
    let mut a = Air::start(&Parts::new(), true);
    a.watched = true;
    a.wait(1);
    a.hear(&[seen("a", Offers::Open, -40), seen("b", Offers::Open, -60)]);
    assert_eq!(a.wait(10_000), Some(Wants::Look));
    a.hear(&[seen("c", Offers::Open, -30), seen("b", Offers::Open, -40), seen("b", Offers::Open, -90)]);
    let rows: Vec<_> = (0..3).map(|i| a.sys.network(i).unwrap()).map(|n| (n.name.to_string(), n.bars)).collect();
    assert_eq!(rows, [("a".into(), 4), ("b".into(), 4), ("c".into(), 4)]);
}

#[test]
fn names_can_be_any_bytes() {
    let mut a = Air::start(&Parts::new(), true);
    a.watched = true;
    a.wait(1);
    a.hear(&[Seen { ssid: Ssid::new(b"a\n\xff\xc3\xa9").unwrap(), offers: Offers::Open, signal: -40 }]);
    assert_eq!(&*a.sys.network(0).unwrap().name, "a??é");
}
