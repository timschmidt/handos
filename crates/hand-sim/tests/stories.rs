//! Whole stories through the real services: only keys, touches, time and the
//! power switch, and what the screens then show.

use hand_apps::Id;
use hand_apps::services::{Agenda, Console, Contacts, Delivery, Link, MeshNet, Messages, Notes};
use hand_sim::flash::Flash;
use hand_sim::machine::{Machine, Real, STORE, Sim, start};
use hand_sim::{script, village};
use hand_ui::{Key, Switch};

/// Thursday 24 December 2026, the day that the simulator starts on.
const TODAY: i32 = 20_811;

fn boot(flash: &Flash) -> Sim<Real> {
    let mut s = Sim::new(start(flash.clone(), vec![village::build()]).unwrap());
    s.started();
    s
}

fn play(s: &mut Sim<Real>, script: &str) {
    script::run(s, script, 1).unwrap();
}

#[test]
fn make_an_event_restart_and_find_it() {
    let flash = Flash::new(STORE);
    let mut s = boot(&flash);
    // The calendar's New makes an event at the next hour; its title is typed.
    play(&mut s, "open calendar; tap 30 303");
    assert_eq!(s.stage.shell.screen(), Id::EventEdit);
    s.stage.type_text("Dentist, bring the X-ray");
    s.wait(1500);
    drop(s);

    let mut s = boot(&flash);
    play(&mut s, "open find; type dent");
    s.wait(200);
    s.stage.keys(&[Key::Down, Key::Enter]);
    s.stage.settle();
    assert_eq!(s.stage.shell.screen(), Id::EventEdit);
    let e = s.stage.sys.event(TODAY, 0).unwrap();
    assert_eq!(e.title, "Dentist, bring the X-ray");
    assert_eq!((e.from, e.to), (660, 720));
}

#[test]
fn write_a_note_pull_the_power_and_read_it() {
    let flash = Flash::new(STORE);
    let mut s = boot(&flash);
    play(&mut s, "open notes; tap 30 303");
    assert_eq!(s.stage.shell.screen(), Id::NoteEdit);
    s.stage.type_text("Hut rules");
    s.stage.keys(&[Key::Enter]);
    s.stage.type_text("Boots off");
    s.wait(1500);
    // More is typed, and the power goes in the middle of storing it.
    s.stage.type_text(", last out closes the gas");
    flash.cut_after(Some(3));
    s.wait(1500);
    drop(s);
    flash.cut_after(None);

    let mut s = boot(&flash);
    play(&mut s, "open notes; key enter");
    assert_eq!(s.stage.shell.screen(), Id::NoteEdit);
    let id = s.stage.sys.note(0).unwrap().id;
    assert_eq!(s.stage.sys.note_text(id).unwrap().text(), "Hut rules\nBoots off");
}

#[test]
fn an_alarm_rings_from_the_real_calendar() {
    let mut s = boot(&Flash::new(STORE));
    play(&mut s, "open calendar; tap 30 303; type Lunch");
    let id = s.stage.sys.event(TODAY, 0).unwrap().id;
    let t = s.stage.sys.times(id).unwrap();
    s.stage.sys.set_times(id, hand_apps::services::Times { alarm: Some(10), ..t });
    s.forward(8);
    assert_eq!(s.stage.shell.screen(), Id::EventEdit);
    s.forward(1);
    assert_eq!(s.stage.shell.screen(), Id::Alarm);
}

#[test]
fn a_private_note_needs_the_pin_after_locking() {
    let flash = Flash::new(STORE);
    let mut s = boot(&flash);
    s.stage.sys.fake().tools.pin = "2468".into();
    play(&mut s, "open notes; tap 30 303; type The gate code is 2491");
    let id = s.stage.sys.note(0).unwrap().id;
    // The menu asks for the PIN first, then the second time it does it.
    play(&mut s, "open pin 2; type 2468; key enter");
    assert!(s.stage.sys.set_private(id, true));
    // The side key locks the device, and with it the notes.
    s.stage.switch(Switch::Side);
    s.stage.settle();
    assert!(s.stage.sys.note(0).unwrap().title.is_empty());
    assert!(s.stage.sys.note_text(id).is_none());
    drop(s);
    let mut s = boot(&flash);
    s.stage.sys.fake().tools.pin = "2468".into();
    assert!(s.stage.sys.note(0).unwrap().title.is_empty());
    play(&mut s, "open notes; key enter; type 2468; key enter");
    assert_eq!(s.stage.sys.note_text(id).unwrap().text(), "The gate code is 2491");
}

#[test]
fn a_contact_is_made_and_looked_up() {
    let flash = Flash::new(STORE);
    let mut s = boot(&flash);
    for name in ["Sam", "Priya", "Fox"] {
        play(&mut s, "open contacts; tap 30 303");
        assert_eq!(s.stage.shell.screen(), Id::ContactEdit);
        s.stage.type_text(name);
    }
    drop(s);
    // The last one was typed less than a second ago: that much is lost.
    let mut s = boot(&flash);
    play(&mut s, "open contacts; type pri");
    assert_eq!(s.stage.sys.contacts(), 1);
    assert_eq!(s.stage.sys.contact_row(0).unwrap().name, "Priya");
}

/// Only a test that says so starts a program.
#[test]
fn a_shell_answers_and_its_end_is_told() {
    let mut all = start(Flash::new(STORE), Vec::new()).unwrap();
    all.1.allow_shell(&mut all.0, "/bin/sh".into());
    let mut s = Sim::new(all);
    s.started();
    let rows =
        |s: &Sim<Real>| (0..28).map(|y| s.stage.sys.console.row_text(y).trim_end().to_string()).collect::<Vec<_>>();
    // Real time passes for the other process, so this waits for it.
    let until = |s: &mut Sim<Real>, what: &str| {
        for _ in 0..500 {
            s.wait(100);
            if rows(s).iter().any(|r| r == what) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("no {what:?} in {:#?}", rows(s));
    };
    script::run(&mut s, "open hosts; key enter; wait 200", 1).unwrap();
    assert_eq!(s.stage.shell.screen(), Id::Terminal);
    s.stage.type_text("PS1=; echo $((6*7)); stty size");
    s.stage.keys(&[Key::Enter]);
    until(&mut s, "42");
    until(&mut s, "21 40");
    // On its side there is more room, and the program hears of it.
    s.stage.keys(&[Key::Command('W')]);
    s.wait(200);
    s.stage.type_text("stty size");
    s.stage.keys(&[Key::Enter]);
    until(&mut s, "28 80");
    // Ctrl-C stops what runs.
    s.stage.type_text("sleep 1000");
    s.stage.keys(&[Key::Enter]);
    s.wait(300);
    s.stage.keys(&[Key::Ctrl('c')]);
    s.stage.type_text("echo back");
    s.stage.keys(&[Key::Enter]);
    until(&mut s, "back");
    s.stage.type_text("exit");
    s.stage.keys(&[Key::Enter]);
    for _ in 0..500 {
        s.wait(100);
        if matches!(s.stage.sys.console.link(), Link::Closed(_)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    s.stage.keys(&[Key::Enter]);
    assert_eq!(s.stage.shell.screen(), Id::Hosts);
}

/// Messages with somebody who answers, through the mesh's own protocol.
#[test]
fn a_message_is_relayed_delivered_and_answered() {
    let mut s = boot(&Flash::new(STORE));
    // Sam's advert comes over the ridge.
    s.wait(10_000);
    let sam = (0..).map_while(|i| s.stage.sys.node(i)).find(|n| n.name == "Sam Bright").unwrap();
    assert!(sam.heard == 0 && sam.chat.is_some());
    let chat = sam.chat.unwrap();
    s.stage.open(Id::Conversation, chat);
    s.stage.type_text("Are you up yet?");
    // What the button does; a tap here would let seconds pass unseen, and
    // what passed while typing has to reach the air first.
    s.wait(100);
    s.stage.sys.send(chat);
    let state = |s: &Sim<Real>| s.stage.sys.message(chat, 0).and_then(|m| m.delivery);
    let mut seen = Vec::new();
    for _ in 0..80 {
        if let Some(d) = state(&s)
            && seen.last() != Some(&d)
        {
            seen.push(d);
        }
        s.wait(100);
    }
    let ridge = Delivery::Relayed("Ridge Repeater".into());
    assert_eq!(seen, [Delivery::Waiting, Delivery::Sent, ridge, Delivery::Delivered]);
    // Meanwhile we are elsewhere, and a banner tells of the answer.
    s.stage.open(Id::Launcher, 0);
    s.wait(20_000);
    assert_eq!((s.stage.sys.unread(), s.stage.sys.unread_from().as_str()), (1, "Sam"));
    let answer = s.stage.sys.message(chat, 0).unwrap();
    assert_eq!((answer.text.as_str(), answer.hops, answer.delivery), ("Leaving in ten minutes", Some(1), None));
    s.stage.open(Id::Conversation, chat);
    assert_eq!(s.stage.sys.unread(), 0);
}

#[test]
fn a_message_to_somebody_out_of_reach_fails_in_the_end() {
    let mut s = boot(&Flash::new(STORE));
    s.wait(10_000);
    let kestrel = (0..).map_while(|i| s.stage.sys.node(i)).find(|n| n.name == "Kestrel").unwrap();
    let chat = kestrel.chat.unwrap();
    s.stage.open(Id::Conversation, chat);
    s.stage.type_text("Hello?");
    s.stage.tap(218, 267);
    s.wait(120_000);
    assert_eq!(s.stage.sys.message(chat, 0).unwrap().delivery, Some(Delivery::Failed));
    assert_eq!(s.stage.sys.message(chat, 1), None);
}

#[test]
fn a_group_hears_and_the_mesh_stays_silent_when_off() {
    let mut s = boot(&Flash::new(STORE));
    s.wait(10_000);
    let group = s.stage.sys.channel(1).unwrap();
    assert_eq!((group.name.as_str(), group.public), ("Ridge group", false));
    s.stage.sys.draft(group.chat).unwrap().splice(0..0, "On my way");
    s.stage.sys.send(group.chat);
    s.wait(30_000);
    let last = s.stage.sys.message(group.chat, 0).unwrap();
    assert_eq!((last.author.as_str(), last.delivery), ("Sam Bright", None));
    assert!(matches!(s.stage.sys.message(group.chat, 1).unwrap().delivery, Some(Delivery::Relayed(_))));
    // No region, no radio: it says so at once instead of waiting for ever.
    s.stage.sys.rest.mesh = false;
    s.wait(1000);
    s.stage.sys.draft(group.chat).unwrap().splice(0..0, "Unheard");
    s.stage.sys.send(group.chat);
    assert_eq!(s.stage.sys.message(group.chat, 0).unwrap().delivery, Some(Delivery::Failed));
}
