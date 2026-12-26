//! Messages, contacts and who we are, over restarts. Sam answers by himself,
//! see `neighbours.rs`; no radio is involved.

use hand_apps::services::*;
use hand_sim::machine::{Disk, Real, Sim, start};

/// In a box: it is large, and some tests have several on their stack.
fn boot(disk: &Disk) -> Box<Sim<Real>> {
    let mut s = Box::new(Sim::new(start(disk.clone(), Vec::new()).unwrap()));
    s.started();
    s
}

fn chat(s: &Sim<Real>, name: &str) -> Chat {
    let sys = &s.stage.sys;
    (0..sys.chats()).filter_map(|i| sys.chat_row(i)).find(|c| c.name == name).unwrap_or_else(|| panic!("no {name}"))
}

fn node(s: &Sim<Real>, name: &str) -> Option<Node> {
    (0..).map_while(|i| s.stage.sys.node(i)).find(|n| n.name == name)
}

fn say(s: &mut Sim<Real>, chat: u32, text: &str) {
    let d = s.stage.sys.draft(chat).unwrap();
    let len = d.text().len();
    assert!(d.splice(0..len, text));
    s.stage.sys.send(chat);
}

/// The texts, the last one first.
fn texts(s: &Sim<Real>, chat: u32) -> Vec<String> {
    (0..).map_while(|i| s.stage.sys.message(chat, i)).map(|l| l.text.to_string()).collect()
}

/// Sam's place, which may be another one after a restart.
fn sam(s: &Sim<Real>) -> u32 {
    chat(s, "Sam Bright").id
}

/// Sam is known, has got a message and answered.
fn talked(disk: &Disk) -> Box<Sim<Real>> {
    let mut s = boot(disk);
    s.wait(8000);
    let id = node(&s, "Sam Bright").unwrap().chat.unwrap();
    say(&mut s, id, "Are you coming?");
    s.wait(40_000);
    assert_eq!(texts(&s, id), ["Leaving in ten minutes", "Are you coming?"]);
    s
}

/// The inbox, without the places in the table.
fn inbox(s: &Sim<Real>) -> Vec<Chat> {
    let sys = &s.stage.sys;
    (0..sys.chats()).map(|i| Chat { id: 0, ..sys.chat_row(i).unwrap() }).collect()
}

#[test]
fn a_conversation_goes_on_after_a_restart() {
    let disk = Disk::new();
    let mut s = talked(&disk);
    let id = sam(&s);
    let sys = &mut s.stage.sys;
    let me = sys.talk.key().unwrap();
    assert_eq!(sys.message(id, 1).unwrap().delivery, Some(Delivery::Delivered));
    let group = (0..).map_while(|i| sys.channel(i)).find(|c| c.name == "Ridge group").unwrap();
    sys.set_channel(group.id, 2, true);
    assert!(sys.draft(id).unwrap().splice(0..0, "On my w"));
    assert_eq!(sys.unread(), 1);
    let (first, nodes) = (sys.message(id, 0), sys.nodes());
    let before = inbox(&s);
    assert_eq!(before[0].name, "Sam Bright");
    s.wait(1500);
    // Without switching off.
    drop(s);

    let mut s = boot(&disk);
    s.wait(100);
    assert_eq!(inbox(&s), before);
    let id = sam(&s);
    let sys = &mut s.stage.sys;
    assert_eq!(sys.talk.key(), Some(me));
    assert_eq!((sys.nodes(), sys.channels()), (nodes, 2));
    assert_eq!((sys.unread(), sys.unread_from().as_str(), sys.message(id, 0)), (1, "Sam", first));
    assert_eq!(sys.message(id, 1).unwrap().delivery, Some(Delivery::Delivered));
    assert_eq!(sys.draft(id).unwrap().text(), "On my w");
    let g = (0..).map_while(|i| sys.channel(i)).find(|c| c.name == "Ridge group").unwrap();
    assert_eq!((g.notify, g.share_position), (2, true));
    sys.mark_read(id);
    // Sam says the same as before, but not at the same second.
    s.forward(10);
    // Sam still knows us, and we know Sam: the way there is stored too.
    s.wait(8000);
    say(&mut s, id, "Again");
    s.wait(40_000);
    let all = texts(&s, id);
    assert_eq!((all.len(), all[1].as_str()), (4, "Again"));
    s.stage.sys.mark_read(id);
    s.switch_off().unwrap();
    drop(s);
    let s = boot(&disk);
    assert_eq!((texts(&s, sam(&s)), s.stage.sys.unread()), (all, 0));
}

#[test]
fn behind_a_pin_the_mesh_waits_for_the_first_unlocking() {
    let disk = Disk::new();
    let mut s = talked(&disk);
    s.stage.sys.set_code("", LockStyle::Pin, "2468", false);
    s.wait(1500);
    drop(s);
    let mut s = boot(&disk);
    s.wait(8000);
    let sys = &s.stage.sys;
    assert!(sys.talk.key().is_none() && sys.mail_problem().is_none());
    assert_eq!((sys.chats(), sys.nodes(), sys.unread()), (0, 0, 0));
    s.stage.sys.try_code(Lock::Device, "2468");
    s.wait(300);
    assert_eq!(texts(&s, sam(&s)).len(), 2);
    // Locked again, messages still come.
    let id = sam(&s);
    say(&mut s, id, "Hello?");
    s.stage.sys.close(Lock::Device);
    s.stage.sys.close(Lock::Vault);
    s.stage.sys.close(Lock::Notes);
    s.wait(40_000);
    assert_eq!(texts(&s, sam(&s)).len(), 4);
    drop(s);

    // Whoever reads the flash finds nothing.
    let bytes = disk.messages.bytes();
    for word in ["Are you", "Hello?", "Sam Bright", "Ridge", "a made-up secret"] {
        assert!(!bytes.windows(word.len()).any(|w| w == word.as_bytes()), "{word}");
    }
}

#[test]
fn what_was_not_sent_goes_out_later_but_not_days_later() {
    let disk = Disk::new();
    let mut s = talked(&disk);
    let last = |s: &Sim<Real>, text: &str| {
        (0..).map_while(|i| s.stage.sys.message(sam(s), i)).find(|l| l.text == text).unwrap().delivery
    };
    let id = sam(&s);
    say(&mut s, id, "Soon");
    assert_eq!(last(&s, "Soon"), Some(Delivery::Waiting));
    s.switch_off().unwrap();
    drop(s);
    let mut s = boot(&disk);
    s.wait(60_000);
    assert_eq!(last(&s, "Soon"), Some(Delivery::Delivered));

    let id = sam(&s);
    say(&mut s, id, "Late");
    s.switch_off().unwrap();
    drop(s);
    let mut s = Sim::new(start(disk.clone(), Vec::new()).unwrap());
    s.forward(2 * 24 * 60);
    s.wait(3000);
    assert_eq!(last(&s, "Late"), Some(Delivery::Failed));
}

#[test]
fn a_busy_channel_hides_nobody() {
    let disk = Disk::new();
    let mut s = talked(&disk);
    let public = chat(&s, "Public").id;
    // More than memory holds.
    for i in 0..700 {
        say(&mut s, public, &format!("No. {i}"));
        s.beat();
    }
    let check = |s: &Sim<Real>| {
        assert_eq!(chat(s, "Sam Bright").text, "Leaving in ten minutes");
        assert_eq!(texts(s, sam(s)), ["Leaving in ten minutes", "Are you coming?"]);
        let all = texts(s, public);
        assert_eq!(all.len(), 700);
        assert!(all.iter().rev().enumerate().all(|(i, t)| *t == format!("No. {i}")));
    };
    check(&s);
    s.wait(500);
    check(&s);
    drop(s);
    let mut s = boot(&disk);
    check(&s);
    // With one that is not stored yet the count is still right.
    say(&mut s, public, "No. 700");
    assert_eq!(texts(&s, public)[..3], ["No. 700", "No. 699", "No. 698"]);
    assert_eq!(texts(&s, public).len(), 701);
}

#[test]
fn a_channel_that_was_left_is_gone() {
    let disk = Disk::new();
    let mut s = talked(&disk);
    let group = chat(&s, "Ridge group");
    say(&mut s, group.id, "Hello all");
    s.wait(30_000);
    s.stage.sys.new_key(group.channel.unwrap());
    let len = texts(&s, chat(&s, "Ridge group").id).len();
    assert!(len >= 1);
    s.wait(1500);
    drop(s);
    let mut s = boot(&disk);
    let group = chat(&s, "Ridge group");
    assert_eq!(texts(&s, group.id).len(), len);
    s.stage.sys.leave(group.channel.unwrap());
    s.wait(1500);
    drop(s);
    let s = boot(&disk);
    let sys = &s.stage.sys;
    assert!((0..sys.chats()).all(|i| sys.chat_row(i).unwrap().text != "Hello all"));
    assert_eq!(texts(&s, sam(&s)).len(), 2);
}

#[test]
fn a_power_cut_leaves_what_was_there() {
    for steps in (0..120).step_by(3) {
        let disk = Disk::new();
        let mut s = talked(&disk);
        s.wait(1500);
        let me = s.stage.sys.talk.key();
        disk.messages.cut_after(Some(steps));
        for t in ["One", "Two", "Three"] {
            let id = sam(&s);
            say(&mut s, id, t);
            s.wait(200);
        }
        drop(s);
        disk.messages.cut_after(None);
        let s = boot(&disk);
        assert_eq!(s.stage.sys.talk.key(), me, "after {steps}");
        let all = texts(&s, sam(&s));
        let want = ["Three", "Two", "One", "Leaving in ten minutes", "Are you coming?"];
        assert!(all.len() >= 2 && all == want[want.len() - all.len()..], "after {steps}: {all:?}");
    }
}

#[test]
fn a_new_device_that_loses_power_has_one_identity() {
    for steps in 0..80 {
        let disk = Disk::new();
        disk.messages.cut_after(Some(steps));
        drop(start(disk.clone(), Vec::new()));
        disk.messages.cut_after(None);
        let me = boot(&disk).stage.sys.talk.key().unwrap_or_else(|| panic!("after {steps}"));
        let s = boot(&disk);
        assert_eq!(s.stage.sys.talk.key(), Some(me), "after {steps}");
        assert!((0..).map_while(|i| s.stage.sys.channel(i)).filter(|c| c.name == "Public").count() == 1);
    }
}
