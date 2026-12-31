//! Calls and text messages through the screens of the 4G model, with a modem that is none: see
//! `crates/hand-cell/tests/fake`. Nothing here has ever spoken to a real one.

#[path = "../../hand-cell/tests/fake/desk.rs"]
mod desk;
#[path = "../../hand-cell/tests/fake/mod.rs"]
mod fake;

use desk::Bench;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex as Cs;
use fake::{Card, Fake as Radio4G, Net as Air, air};
use hand_apps::services::*;
use hand_apps::{Id, Notice};
use hand_sim::machine::{Disk, Real, Sim, start};
use hand_system::cell::{Line as Wire, Work, run};
use hand_ui::Key;
use std::pin::Pin;

/// The running time of one start on the clock of the modem, which goes on over restarts.
struct Watch(Bench, u64);

impl hand_ssh::Time for Watch {
    fn now(&self) -> u64 {
        self.0.now() - self.1
    }
    async fn sleep(&self, ms: u64) {
        hand_cell::Clock::sleep(&self.0, ms).await;
    }
}

/// A device that is on, with its modem.
struct Unit {
    s: Box<Sim<Real>>,
    modem: Bench,
    line: &'static Wire<Cs>,
    driver: Pin<Box<dyn Future<Output = ()>>>,
    begin: u64,
    /// What the shell was told.
    told: Vec<Notice>,
}

const PRIYA: &str = "+44 555 0163";
const SAM: &str = "+445550142";

impl Unit {
    /// Starts the device. The modem is as it was before, but without power.
    fn boot(disk: &Disk, modem: &Bench) -> Self {
        let mut s = Box::new(Sim::new(start(disk.clone(), Vec::new()).unwrap()));
        s.stage.sys.rest.modem = true;
        if modem.now() == 0 {
            // The invented one is on. Later the device knows what the owner has chosen.
            s.stage.sys.rest.comms.modem = Modem::Off;
        }
        s.started();
        modem.fake().set_supply(false);
        let line: &'static Wire<Cs> = Box::leak(Box::new(Wire::new()));
        let (begin, work) = (modem.now(), Box::leak(Box::new(Work::new())));
        let watch: &'static Watch = Box::leak(Box::new(Watch(modem.clone(), begin)));
        let driver = Box::pin(run(line, modem.clone(), modem.clone(), watch, work, 9));
        let mut u = Self { s, modem: modem.clone(), line, driver, begin, told: Vec::new() };
        u.wait(100);
        u
    }

    /// One with a contact, where Cellular is on and there is a network.
    fn on_air(disk: &Disk, fake: Radio4G) -> Self {
        let mut u = Self::boot(disk, &Bench::new(fake));
        let id = u.s.stage.sys.add(Record::Contact, Moment::default());
        for (field, text) in [(Field::Given, "Priya"), (Field::Family, "Devi"), (Field::Mobile, PRIYA)] {
            assert!(u.s.stage.sys.text(field, id).unwrap().splice(0..0, text));
        }
        u.wait(3_000);
        u.switch_on();
        u.until(60_000, "a network", |u| u.sys().modem() == Modem::Ready);
        u
    }

    fn sys(&self) -> &Real {
        &self.s.stage.sys
    }

    /// Cellular on, as the owner does it.
    fn switch_on(&mut self) {
        self.s.stage.open(Id::Radios, 0);
        self.s.stage.tap(214, 172);
        self.s.stage.keys(&[Key::Right, Key::Enter]);
        self.wait(100);
    }

    fn carry(&mut self) {
        let s = &mut self.s.stage;
        while let Some(n) = s.sys.exchange_cell(self.line) {
            s.shell.notify(&mut s.sys, n, s.now);
            if n == Notice::Changed {
                break;
            }
            self.told.push(n);
        }
    }

    fn wait(&mut self, ms: u64) {
        let end = self.s.stage.now + ms;
        while self.s.stage.now < end {
            let step = (end - self.s.stage.now).min(50);
            self.carry();
            self.s.wait(step);
            self.modem.go(self.driver.as_mut(), self.begin + self.s.stage.now);
            self.carry();
        }
    }

    fn until(&mut self, ms: u64, what: &str, f: impl Fn(&Self) -> bool) {
        let end = self.s.stage.now + ms;
        while !f(self) {
            assert!(self.s.stage.now < end, "not within {ms} ms: {what}; {:?}", self.modem.fake().heard);
            self.wait(50);
        }
    }

    fn keys(&mut self, keys: &[Key]) {
        self.s.stage.keys(keys);
        self.wait(100);
    }

    fn tap(&mut self, x: i32, y: i32) {
        self.s.stage.tap(x, y);
        self.wait(100);
    }

    fn at(&self) -> Id {
        self.s.stage.shell.screen()
    }

    fn chat(&self, name: &str) -> Option<Chat> {
        (0..self.sys().chats()).filter_map(|i| self.sys().chat_row(i)).find(|c| c.name == name)
    }

    /// The conversation with this name, and its messages, the last one first.
    fn texts(&self, name: &str) -> Vec<(String, Option<Delivery>)> {
        let sys = self.sys();
        let Some(c) = self.chat(name) else { return vec![] };
        assert_eq!(c.net, Net::Sms);
        (0..).map_while(|i| sys.message(c.id, i)).map(|l| (l.text.to_string(), l.delivery)).collect()
    }

    /// From the contact to a message, as the owner does it.
    fn write_to_priya(&mut self, text: &str) {
        self.s.stage.open(Id::Contacts, 0);
        self.keys(&[Key::Enter]);
        assert_eq!(self.at(), Id::ContactCard);
        self.tap(44, 108);
        assert_eq!(self.at(), Id::Conversation);
        self.s.stage.type_text(text);
        // The button beside the field.
        self.s.stage.tap(218, 268);
    }

    /// The battery is taken out.
    fn die(self) -> Bench {
        self.modem
    }
}

fn disk() -> Disk {
    Disk::new()
}

#[test]
fn nothing_is_on_the_air_before_the_owner_says_so() {
    let modem = Bench::new(Radio4G::default());
    let mut u = Unit::boot(&disk(), &modem);
    u.wait(60_000);
    assert!(!modem.fake().has_power() && modem.fake().on_air == 0);
    u.s.stage.open(Id::Radios, 0);
    u.s.stage.tap(214, 172);
    // The question alone does nothing, nor does a no.
    u.wait(5_000);
    u.keys(&[Key::Enter]);
    u.wait(20_000);
    assert!(!modem.fake().has_power() && modem.fake().on_air == 0);
    u.switch_on();
    u.until(60_000, "a network", |u| u.sys().modem() == Modem::Ready);
    assert_eq!(u.sys().radio(Radio::Cellular).detail, "Example Tel");
    // An aeroplane takes the power away, and not in the middle of something.
    u.s.stage.sys.set_flag(Flag::Aeroplane, true);
    u.until(30_000, "it is off", |u| u.line.is_off() && u.sys().modem() == Modem::Off);
    assert!(!modem.fake().has_power() && !modem.fake().harmed);
}

#[test]
fn a_message_to_a_contact() {
    let mut u = Unit::on_air(&disk(), Radio4G::default());
    u.write_to_priya("See you at the hut?");
    u.until(60_000, "it is sent", |u| u.texts("Priya Devi")[0].1 == Some(Delivery::Sent));
    let sent = u.modem.fake().sent.clone();
    assert_eq!((sent.len(), sent[0].to.as_str(), sent[0].text.as_str()), (1, "+445550163", "See you at the hut?"));
    u.modem.fake().report(&sent[0], 0);
    u.until(5_000, "it is there", |u| u.texts("Priya Devi")[0].1 == Some(Delivery::Delivered));
    u.wait(120_000);
    assert_eq!(u.modem.fake().sent.len(), 1);
}

#[test]
fn a_long_one_comes_in_three_parts_and_out_of_order() {
    let mut u = Unit::on_air(&disk(), Radio4G::default());
    let long = "The path over the ridge is closed until noon, so take the one along the lake. ".repeat(5);
    let long = long.trim_end();
    let mut parts = air::deliver("+445550163", long, air::NOON, 7);
    assert_eq!(parts.len(), 3);
    parts.rotate_left(1);
    parts.swap(0, 1);
    for (i, p) in parts.into_iter().enumerate() {
        assert!(u.texts("Priya Devi").is_empty(), "nothing before the last part, {i}");
        u.modem.fake().message_in(p);
        u.wait(5_000);
    }
    u.until(60_000, "the message", |u| u.texts("Priya Devi").len() == 2);
    let mut t: Vec<_> = u.texts("Priya Devi").into_iter().map(|t| t.0).collect();
    t.reverse();
    assert_eq!(t.join(" "), long);
    let banner = |n: &&Notice| matches!(n, Notice::Message { from, .. } if from == "Priya Devi");
    assert_eq!(u.told.iter().filter(banner).count(), 1, "one banner, with the name: {:?}", u.told);
    assert_eq!(u.sys().unread(), 2);
    // Once it is stored the modem need not have it.
    u.until(20_000, "the modem's store is empty", |u| u.modem.fake().store.is_empty());
}

/// A message stays in the modem until the device has it, and is not shown twice if the power goes in between.
#[test]
fn nothing_is_lost_or_doubled_when_the_power_goes() {
    for ms in [0, 50, 100, 200, 500, 1_000, 2_000, 5_000] {
        let disk = disk();
        let mut u = Unit::on_air(&disk, Radio4G::default());
        u.modem.fake().text_in("+445550163", "Snow above the trees", air::NOON);
        u.wait(ms);
        let modem = u.die();
        let mut u = Unit::boot(&disk, &modem);
        u.until(60_000, "the message", |u| u.texts("Priya Devi").len() == 1);
        u.until(20_000, "the modem's store is empty", |u| u.modem.fake().store.is_empty());
        u.wait(400_000);
        assert_eq!(u.texts("Priya Devi").len(), 1, "{ms}");
    }
}

#[test]
fn a_message_waits_for_a_network_and_over_a_restart() {
    let disk = disk();
    let mut u = Unit::on_air(&disk, Radio4G::default());
    u.modem.fake().net = Air::None;
    u.until(90_000, "the network is gone", |u| u.sys().modem() == Modem::Searching);
    // A call says so, a message waits.
    u.s.stage.open(Id::Phone, 0);
    u.s.stage.type_text("5550163");
    u.keys(&[Key::Enter]);
    assert_eq!((u.at(), u.sys().call()), (Id::Phone, None));
    u.write_to_priya("On my way");
    u.wait(30_000);
    assert_eq!(u.texts("Priya Devi")[0].1, Some(Delivery::Waiting));
    let modem = u.die();
    modem.fake().net = Air::Home;
    let mut u = Unit::boot(&disk, &modem);
    assert_eq!(u.texts("Priya Devi")[0].1, Some(Delivery::Waiting));
    assert!(modem.fake().sent.is_empty());
    u.until(90_000, "it is sent", |u| u.texts("Priya Devi")[0].1 == Some(Delivery::Sent));
    u.wait(120_000);
    assert_eq!(modem.fake().sent.len(), 1);
}

/// Whenever the power goes: either it was not sent yet and goes later, or the owner sees that nobody knows.
#[test]
fn a_message_is_never_sent_twice_by_itself() {
    let (mut perhaps, mut later) = (0, 0);
    for ms in (0..160).step_by(20).chain((200..1_500).step_by(200)) {
        let disk = disk();
        let mut u = Unit::on_air(&disk, Radio4G::default());
        u.modem.fake().faults.slow_network = 400;
        u.write_to_priya("On my way");
        u.wait(ms);
        let modem = u.die();
        let before = modem.fake().sent.len();
        let mut u = Unit::boot(&disk, &modem);
        u.wait(80_000);
        let sent = modem.fake().sent.len();
        // In the first moment it may not have been stored at all.
        let Some((_, state)) = u.texts("Priya Devi").first().cloned() else {
            assert_eq!(sent, 0, "{ms}: what was sent is in the list");
            continue;
        };
        match state {
            Some(Delivery::Sent) if before == 0 => later += 1,
            Some(Delivery::Sent) => {}
            Some(Delivery::Perhaps) => {
                assert_eq!(sent, before, "{ms}");
                perhaps += 1;
                if perhaps == 1 {
                    // The owner sends it again.
                    let chat = u.chat("Priya Devi").unwrap().id;
                    u.s.stage.open(Id::Conversation, chat);
                    u.keys(&[Key::Command('R')]);
                    u.until(90_000, "again", |u| u.texts("Priya Devi")[0].1 == Some(Delivery::Sent));
                    assert_eq!(modem.fake().sent.len(), before + 1);
                }
                continue;
            }
            s => panic!("{ms}: {s:?}"),
        }
        assert_eq!(sent, 1, "{ms}");
    }
    assert!(perhaps > 0 && later > 0, "{perhaps} {later}: the test meets both");
}

/// On the device the screens, the store and the modem take their turns in any order. Here chance says which one is
/// next, and when the power goes.
#[test]
fn nothing_is_lost_or_doubled_in_any_order() {
    let (mut perhaps, mut later, mut early) = (0, 0, 0);
    for seed in 0..60_u32 {
        let mut dice = seed.wrapping_mul(0x9E37_79B9) | 1;
        let mut roll = |n: u32| {
            dice ^= dice << 13;
            dice ^= dice >> 17;
            dice ^= dice << 5;
            dice % n
        };
        let disk = disk();
        let mut u = Unit::on_air(&disk, Radio4G::default());
        u.write_to_priya("On my way");
        u.modem.fake().text_in("+445550163", "Snow above the trees", air::NOON);
        for _ in 0..roll(40) {
            match roll(4) {
                0 | 1 => u.carry(),
                2 => u.s.wait(1),
                _ => {
                    let to = u.modem.now() + u64::from(roll(300));
                    u.modem.go(u.driver.as_mut(), to);
                }
            }
        }
        let modem = u.die();
        let before = modem.fake().sent.len();
        let mut u = Unit::boot(&disk, &modem);
        u.wait(80_000);
        let sent = modem.fake().sent.len();
        let texts = u.texts("Priya Devi");
        let of = |own: bool| texts.iter().filter(move |t| t.1.is_some() == own);
        assert_eq!(of(false).count(), 1, "{seed}: what came is there once: {texts:?}");
        assert!(modem.fake().store.is_empty(), "{seed}");
        match of(true).next().map(|t| t.1) {
            // The power went before the screens had told anybody.
            None => {
                assert_eq!(sent, 0, "{seed}: what was sent is in the list");
                early += 1;
            }
            Some(Some(Delivery::Sent)) => {
                assert_eq!(sent, 1, "{seed}");
                later += 1 - before;
            }
            Some(Some(Delivery::Perhaps)) => {
                assert_eq!(sent, before, "{seed}");
                perhaps += 1;
            }
            t => panic!("{seed}: {t:?}"),
        }
    }
    assert!(perhaps > 5 && later > 5 && early > 0, "{perhaps} {later} {early}: the test meets them all");
}

#[test]
fn a_call_from_the_keypad() {
    let mut u = Unit::on_air(&disk(), Radio4G::default());
    u.s.stage.open(Id::Phone, 0);
    u.s.stage.type_text("+445550163");
    u.keys(&[Key::Enter]);
    assert_eq!(u.at(), Id::InCall);
    assert_eq!(u.sys().call().unwrap().who, "Priya Devi");
    u.wait(3_000);
    assert_eq!((u.at(), u.modem.fake().calls.len()), (Id::InCall, 1));
    u.modem.fake().they_answer();
    u.until(5_000, "they speak", |u| u.sys().call().is_some_and(|c| c.seconds.is_some()));
    u.wait(65_000);
    // The keypad, and a 5 on it.
    assert_eq!(u.at(), Id::InCall);
    u.tap(196, 222);
    u.tap(120, 92);
    u.until(3_000, "a tone", |u| u.modem.fake().tones == "5");
    u.tap(120, 264);
    u.until(5_000, "the line is free", |u| u.modem.fake().calls.is_empty() && u.sys().call().is_none());
    let p = u.sys().past_call(0).unwrap();
    assert_eq!((p.who.as_str(), p.kind, p.minutes), ("Priya Devi", CallKind::Out, 2));
    assert!(p.at.is_known());
}

#[test]
fn a_call_while_the_device_is_locked() {
    let disk = disk();
    let mut u = Unit::on_air(&disk, Radio4G::default());
    u.s.stage.sys.set_code("", LockStyle::Pin, "4711", false);
    u.wait(5_000);
    u.s.stage.open(Id::Notes, 0);
    u.keys(&[Key::Lock]);
    assert!(!u.sys().is_open(Lock::Device) && u.at() == Id::Lock);
    u.modem.fake().call_in("+445550163");
    u.until(8_000, "the page of the call", |u| u.at() == Id::InCall);
    assert_eq!(u.told.last(), Some(&Notice::Call));
    assert_eq!(u.sys().call().unwrap().who, "Priya Devi");
    u.wait(1_500);
    u.tap(178, 256);
    u.until(5_000, "they speak", |u| u.sys().call().is_some_and(|c| c.seconds.is_some()));
    u.keys(&[Key::Home, Key::QuickPanel, Key::Menu]);
    assert!(u.at() == Id::InCall && !u.sys().is_open(Lock::Device));
    // They hang up.
    u.modem.fake().end("NO CARRIER");
    u.until(5_000, "the lock again", |u| u.at() == Id::Lock);
    assert!(!u.sys().is_open(Lock::Device));
    assert_eq!((u.sys().past_call(0).unwrap().kind, u.sys().missed_calls()), (CallKind::In, 0));
    // A message is counted there, and kept.
    u.modem.fake().text_in("+445550163", "It is me", air::NOON);
    u.until(20_000, "a message", |u| u.sys().unread() == 1);
    u.until(20_000, "the modem's store is empty", |u| u.modem.fake().store.is_empty());
    assert_eq!(u.at(), Id::Lock);
    // The next one is not taken: the lock says so, also after a restart.
    u.modem.fake().call_in("+445550142");
    u.until(8_000, "the page of the call", |u| u.at() == Id::InCall);
    u.modem.fake().end("NO CARRIER");
    u.until(5_000, "the lock again", |u| u.at() == Id::Lock);
    assert_eq!(u.sys().missed_calls(), 1);
    assert_eq!(u.sys().past_call(0).unwrap().who, "+445550142");
    u.wait(2_000);
    let modem = u.die();
    let mut u = Unit::boot(&disk, &modem);
    u.s.stage.keys(&[Key::Char(' ')]);
    u.s.stage.type_text("4711");
    u.keys(&[Key::Enter]);
    u.wait(5_000);
    assert!(u.sys().is_open(Lock::Device));
    assert_eq!((u.sys().past_calls(), u.sys().missed_calls()), (2, 1));
    assert_eq!(u.texts("Priya Devi")[0].0, "It is me");
    u.s.stage.open(Id::Phone, 1);
    assert_eq!(u.sys().missed_calls(), 0);
}

#[test]
fn a_second_caller_hears_busy_and_is_in_the_list() {
    let mut u = Unit::on_air(&disk(), Radio4G::default());
    u.modem.fake().call_in("+445550163");
    u.until(8_000, "the page of the call", |u| u.at() == Id::InCall);
    u.wait(1_500);
    u.tap(178, 256);
    u.until(5_000, "they speak", |u| u.sys().call().is_some_and(|c| c.seconds.is_some()));
    u.modem.fake().call_in(SAM);
    u.until(8_000, "busy", |u| u.modem.fake().busy.contains(&SAM.to_string()));
    u.until(5_000, "it is told", |u| u.sys().missed_calls() == 1);
    assert_eq!(u.sys().call().unwrap().who, "Priya Devi", "the first one goes on");
}

#[test]
fn the_pin_is_asked_for_and_each_try_is_the_owners() {
    let modem = Bench::new(Radio4G::new(Some(Card::with_pin("2580")), Air::Home));
    let mut u = Unit::boot(&disk(), &modem);
    u.switch_on();
    u.until(60_000, "it wants the PIN", |u| u.sys().modem() == Modem::Pin(Some(3)));
    u.wait(100_000);
    assert!(modem.fake().card.as_ref().unwrap().tried.is_empty(), "nothing is tried by itself");
    for (pin, then) in [("1111", Modem::Pin(Some(2))), ("2580", Modem::Ready)] {
        u.s.stage.open(Id::Phone, 0);
        u.tap(36, 303);
        assert_eq!((pin, u.at(), u.s.stage.shell.sheet()), (pin, Id::Phone, Some(Id::SimPin)));
        u.s.stage.type_text(pin);
        u.keys(&[Key::Enter]);
        u.until(60_000, "the answer", |u| u.sys().modem() == then);
        u.wait(20_000);
    }
    assert_eq!(modem.fake().card.as_ref().unwrap().tried, ["1111", "2580"]);
}

/// Before the first unlocking nothing can be stored: the messages wait in the modem.
#[test]
fn messages_wait_until_the_store_is_open() {
    let disk = disk();
    let mut u = Unit::on_air(&disk, Radio4G::default());
    u.s.stage.sys.set_code("", LockStyle::Pin, "4711", false);
    u.wait(5_000);
    let modem = u.die();
    let mut u = Unit::boot(&disk, &modem);
    u.until(60_000, "a network", |u| u.sys().modem() == Modem::Ready);
    modem.fake().text_in("+445550163", "Are you up?", air::NOON);
    u.wait(30_000);
    assert_eq!((u.sys().unread(), modem.fake().store.len()), (0, 1));
    u.s.stage.keys(&[Key::Char(' ')]);
    u.s.stage.type_text("4711");
    u.keys(&[Key::Enter]);
    u.until(30_000, "the message", |u| u.texts("Priya Devi").len() == 1);
    u.until(20_000, "the modem's store is empty", |u| u.modem.fake().store.is_empty());
}

/// Whoever writes finds a place, and the owner's own conversations stay.
#[test]
fn a_flood_of_senders_pushes_out_only_itself() {
    let disk = disk();
    let mut u = Unit::on_air(&disk, Radio4G::default());
    u.write_to_priya("Hello");
    for i in 0..60 {
        u.modem.fake().text_in(&format!("+44555{i:04}"), "Buy now", air::NOON);
        u.wait(2_000);
    }
    u.until(120_000, "all of them", |u| u.modem.fake().store.is_empty());
    u.wait(5_000);
    // The same after a restart.
    for again in [false, true] {
        if again {
            let modem = u.die();
            u = Unit::boot(&disk, &modem);
        }
        let by_text = (0..u.sys().chats()).filter_map(|i| u.sys().chat_row(i)).filter(|c| c.net == Net::Sms).count();
        assert_eq!(by_text, hand_system::talk::NUMBERS);
        assert_eq!(u.texts("Priya Devi").len(), 1);
        assert_eq!(u.texts("+445550059").len(), 1, "the last one");
        assert!(u.texts("+445550000").is_empty());
    }
}
