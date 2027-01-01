//! A radio that hears the mesh and never sends, as the firmware has it.

mod device;

use device::{Parts, Unit};
use hand_apps::Id;
use hand_apps::screen::Notice;
use hand_apps::services::*;
use hand_meshcore::model::{Kind, Signal};
use hand_meshcore::{Channel, ChannelId, Config, Contact, ContactId, Identity, MAX_PACKET, Now, Reach, Timing};
use hand_ui::Key;

/// November 2030.
const NOW: u32 = 1_921_200_000;
const SIGNAL: Signal = Signal { rssi_dbm: -90, snr_quarter_db: 20 };

type Peer = hand_meshcore::Node<fn(&mut [u8]), 4, 2, 8, 4>;

fn peer(name: &str) -> Peer {
    let config = Config { silent: false, ..Config::new(name, Timing { empty_us: 60_000, full_us: 1_000_000 }) };
    let mut p = Peer::new(Identity::from_seed(&[9; 32]).unwrap(), config, device::random);
    p.add_channel(Channel::new("Public", &Channel::PUBLIC_KEY));
    p
}

/// What `f` makes the peer send, at so many seconds.
fn packet(p: &mut Peer, secs: u32, f: impl FnOnce(&mut Peer, Now)) -> Vec<u8> {
    let mut buf = [0; MAX_PACKET];
    let start = Now { ms: u64::from(secs) * 1000, unix: NOW + secs };
    f(p, start);
    for ms in (start.ms..).step_by(50) {
        let now = Now { ms, ..start };
        if let Some(n) = p.outgoing(now, &mut buf) {
            p.sent(now, 1000);
            return buf[..n].to_vec();
        }
    }
    unreachable!()
}

/// With the radio there and on. It may send only if asked for.
fn unit(p: &Parts, sends: bool) -> Unit {
    let mut u = Unit::start(p, Some(NOW.into()));
    u.stage.sys.rest.radios[Radio::Mesh as usize] = Some(true);
    u.stage.sys.rest.mesh_sends = sends;
    u
}

/// As the firmware does it. The notice, if it is worth one.
fn hear(u: &mut Unit, raw: &[u8]) -> Option<Notice> {
    let n = u.stage.sys.talk.receive(raw, SIGNAL);
    if let Some(n) = n {
        u.stage.shell.notify(&mut u.stage.sys, n, u.stage.now);
    }
    while u.stage.sys.talk.tick().is_some() {}
    assert_eq!(u.stage.sys.talk.outgoing(&mut [0; MAX_PACKET]), None, "nothing is ever sent");
    n
}

#[test]
fn nodes_nearby_appear() {
    let mut u = unit(&Parts::new(), false);
    assert_eq!(u.stage.sys.radio(Radio::Mesh).detail.as_str(), "Only listens");
    let advert = packet(&mut peer("Ridge"), 5, |p, now| p.advertise(now, Reach::Everyone, None).unwrap());
    assert_eq!(hear(&mut u, &advert), Some(Notice::Changed));
    let n = u.stage.sys.node(0).unwrap();
    assert_eq!((n.name.as_str(), n.stranger, u.stage.sys.nodes()), ("Ridge", true, 1));
    // They have a page, although nobody can be written to.
    u.stage.open(Id::Radios, 0);
    u.stage.keys(&[Key::Down, Key::Down, Key::Down, Key::Enter]);
    u.stage.settle();
    assert_eq!(u.stage.shell.screen(), Id::Nodes);
    // Opening one leads nowhere, and neither do the letters of the buttons that are not there.
    let chats = u.stage.sys.chats();
    u.stage.keys(&[Key::Enter, Key::Char('m'), Key::Char('t'), Key::Right, Key::Enter]);
    u.stage.settle();
    assert_eq!((u.stage.shell.screen(), u.stage.sys.chats()), (Id::Nodes, chats));
}

/// Somebody who knows our key writes to us, and somebody to everybody. Neither gets an answer, and nobody is led to
/// an app that is not there. The words wait for it.
#[test]
fn a_message_is_kept_without_an_answer() {
    let parts = Parts::new();
    let mut u = unit(&parts, false);
    let mut p = peer("Ridge");
    let advert = packet(&mut p, 5, |p, now| p.advertise(now, Reach::Everyone, None).unwrap());
    hear(&mut u, &advert);
    p.add_contact(Contact::new(u.stage.sys.talk.key().unwrap(), "Us", Kind::Person));
    u.stage.home();
    u.stage.settle();
    let before = *u.stage.frame();
    let all = [
        packet(&mut p, 10, |p, now| _ = p.send_text(now, ContactId(0), "Are you there?").unwrap()),
        packet(&mut p, 60, |p, now| _ = p.send_to_channel(now, ChannelId(0), "Hello all").unwrap()),
    ];
    for raw in &all {
        assert!(matches!(hear(&mut u, raw), Some(Notice::Message { .. })));
        u.stage.settle();
        assert!(*u.stage.frame() == before, "no banner, no badge and no sign");
    }
    assert_eq!((u.stage.sys.unread(), unread(&u.stage.sys)), (2, 0));
    u.wait(10_000);
    // Until a radio may send. Then they are there, also after a restart.
    let mut u = unit(&parts, true);
    assert_eq!(unread(&u.stage.sys), 2);
    u.stage.sys.rest.mesh_sends = false;
    assert_eq!(unread(&u.stage.sys), 0);
}

/// The mesh has no clock of its own: the system's is told to it.
#[test]
fn what_was_heard_has_a_time_and_what_was_deleted_goes() {
    let parts = Parts::new();
    let mut u = unit(&parts, false);
    let mut p = peer("Ridge");
    let advert = packet(&mut p, 5, |p, now| p.advertise(now, Reach::Everyone, None).unwrap());
    u.wait(120_000);
    hear(&mut u, &advert);
    p.add_contact(Contact::new(u.stage.sys.talk.key().unwrap(), "Us", Kind::Person));
    hear(&mut u, &packet(&mut p, 10, |p, now| _ = p.send_text(now, ContactId(0), "Are you there?").unwrap()));
    let id = u.stage.sys.node(0).unwrap().chat.unwrap();
    let today = (NOW / 86_400) as i32;
    assert_eq!(u.stage.sys.message(id, 0).unwrap().at, Moment { day: today, minute: (NOW % 86_400 / 60) as u16 + 2 });
    u.wait(300_000);
    assert_eq!(u.stage.sys.node(0).unwrap().heard, Some(5));
    u.stage.sys.delete_chat(id);
    u.wait(20_000);
    while u.stage.sys.talk.tick().is_some() {}
    assert!(!u.stage.sys.restore_chat(), "it is too late for that");
}

/// What is about sending needs a radio that does, not only one that is there.
#[test]
fn a_radio_that_only_listens_offers_nothing_to_send() {
    let all = [Feature::App(Id::Messages), Feature::Pref(Pref::Region)];
    let hears = [Feature::App(Id::Nodes), Feature::App(Id::Channel)];
    let mut u = Unit::start(&Parts::new(), None);
    for (there, sends) in [(false, false), (false, true), (true, false), (true, true)] {
        u.stage.sys.rest.radios[Radio::Mesh as usize] = there.then_some(false);
        u.stage.sys.rest.mesh_sends = sends;
        for wifi in [false, true] {
            u.stage.sys.rest.radios[Radio::Wifi as usize] = wifi.then_some(false);
            // Messages may go another way, and then the app is there.
            for (f, want) in all.into_iter().zip([there && sends || wifi, there && sends]) {
                assert_eq!(u.stage.sys.built(f), want, "{f:?}");
            }
            for (f, want) in hears.into_iter().zip([there || wifi, there]) {
                assert_eq!(u.stage.sys.built(f), want, "{f:?}");
            }
        }
    }
    // A chip that does not work is not said to listen.
    u.stage.sys.rest.radios[Radio::Mesh as usize] = Some(true);
    (u.stage.sys.rest.mesh_sends, u.stage.sys.rest.mesh_fails) = (false, true);
    assert_eq!(u.stage.sys.radio(Radio::Mesh).detail.as_str(), "The chip does not answer");
    u.stage.sys.set_flag(Flag::Aeroplane, true);
    assert_eq!(u.stage.sys.radio(Radio::Mesh).detail.as_str(), "Off in aeroplane mode");
}
