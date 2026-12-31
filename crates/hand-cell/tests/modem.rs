//! The driver against a modem that is none, and that has bad days.

#[path = "fake/desk.rs"]
mod desk;
mod fake;

use desk::Bench;
use fake::air::NOON;
use fake::{Card, Fake, Net};
use hand_cell::{Body, Ended, Fate, How, Order, Phase};

/// 31 December 2026, 11:00:00 at Greenwich.
const AT_NOON: u32 = 1_798_714_800;
const SAM: &str = "+491700000001";

fn bench() -> Bench {
    Bench::new(Fake::default())
}

fn phase(p: Phase) -> impl Fn(&desk::Inner) -> bool {
    move |i| i.radio.borrow().phase == p
}

async fn registered(b: &Bench) {
    b.switch(true);
    b.until(30_000, "a network", phase(Phase::Registered)).await;
}

fn text(id: u32, to: &str, text: &str) -> Order {
    Order::Send { id, to: to.try_into().unwrap(), text: text.try_into().unwrap() }
}

fn dial(n: &str) -> Order {
    Order::Dial(n.try_into().unwrap())
}

#[test]
fn it_has_no_power_before_the_owner_wants_it() {
    bench().run(async |b| {
        for o in [dial(SAM), text(1, SAM, "Hello"), Order::Answer] {
            b.order(o);
        }
        b.wait(3_600_000).await;
        assert!(!b.fake().has_power() && b.fake().starts == 0 && b.fake().on_air == 0);
        assert!(b.fake().heard.is_empty());
        b.0.orders.borrow_mut().clear();
        registered(&b).await;
        let r = b.0.radio.borrow().clone();
        assert_eq!((r.operator.as_str(), r.bars, r.roaming), ("Example Tel", Some(3), false));
        b.switch(false);
        b.until(20_000, "off", phase(Phase::Off)).await;
        assert!(!b.fake().has_power() && !b.fake().harmed);
        assert_eq!(b.fake().heard.last().unwrap(), "AT+CPOF");
        b.wait(3_600_000).await;
        assert_eq!(b.fake().starts, 1);
    });
}

#[test]
fn switched_off_again_while_it_still_starts() {
    for after in [0, 100, 250, 5_000, 8_500, 9_000] {
        bench().run(async |b| {
            b.switch(true);
            b.wait(after).await;
            b.switch(false);
            b.until(40_000, "off", phase(Phase::Off)).await;
            assert!(!b.fake().has_power() && !b.fake().harmed, "{after}");
        });
    }
}

#[test]
fn a_text_goes_out_and_arrives() {
    bench().run(async |b| {
        registered(&b).await;
        b.order(text(7, SAM, "Grüße an alle, 5 € {sofort}"));
        b.until(5_000, "sent", |i| i.sent.borrow().last() == Some(&(7, Fate::Sent))).await;
        let s = b.fake().sent[0].clone();
        assert_eq!(
            (s.to.as_str(), s.text.as_str(), s.report, s.part),
            (SAM, "Grüße an alle, 5 € {sofort}", true, None)
        );
        // First it is only on its way.
        b.fake().report(&s, 0x20);
        b.wait(1_000).await;
        assert_eq!(b.0.sent.borrow().len(), 1);
        b.fake().report(&s, 0);
        b.until(1_000, "there", |i| i.sent.borrow().last() == Some(&(7, Fate::Delivered))).await;
        // A second report changes nothing.
        b.fake().report(&s, 0x46);
        b.wait(1_000).await;
        assert_eq!(b.0.sent.borrow().len(), 2);
    });
}

#[test]
fn a_long_text_goes_in_parts() {
    bench().run(async |b| {
        registered(&b).await;
        for (id, long, parts) in [(1, "ab € ".repeat(34), 2), (2, "ж😀".repeat(40), 2), (3, "ő".repeat(120), 2)] {
            b.fake().sent.clear();
            b.order(text(id, "01700000001", &long));
            b.until(9_000, "sent", |i| i.sent.borrow().last() == Some(&(id, Fate::Sent))).await;
            let sent = b.fake().sent.clone();
            assert_eq!(sent.len(), parts);
            assert_eq!(sent.iter().map(|s| s.text.as_str()).collect::<String>(), long);
            let part = |i: usize| sent[i].part.unwrap();
            assert_eq!((part(0).0, part(0).1, part(0).2, part(1).2), (part(1).0, 2, 1, 2));
            // Only when both are there.
            b.fake().report(&sent[1], 0);
            b.wait(1_000).await;
            assert_eq!(b.0.sent.borrow().last(), Some(&(id, Fate::Sent)));
            b.fake().report(&sent[0], 0);
            b.until(1_000, "there", |i| i.sent.borrow().last() == Some(&(id, Fate::Delivered))).await;
        }
    });
}

#[test]
fn a_text_that_may_have_left_is_never_sent_again_by_itself() {
    // It starts anew after the network has it; it never answers; it gives no reason.
    for (n, fate) in [(0, Fate::Perhaps), (1, Fate::Perhaps), (2, Fate::Perhaps), (3, Fate::Later), (4, Fate::Refused)]
    {
        bench().run(async |b| {
            registered(&b).await;
            {
                let f = &mut b.fake().faults;
                match n {
                    0 => f.restart_after_sending = true,
                    1 => f.slow_network = 90_000,
                    2 => f.slow_network = 500,
                    3 => f.refuse = Some(("AT+CMGS", "+CMS ERROR: 331")),
                    _ => f.refuse = Some(("AT+CMGS", "+CMS ERROR: 304")),
                }
            }
            if n == 2 {
                // The answer is lost, and nothing else is.
                b.order(text(5, SAM, "Hello"));
                b.until(5_000, "out", |i| !i.fake.borrow().sent.is_empty()).await;
                b.fake().lose_words();
                b.fake().faults.dumb = true;
                b.wait(61_000).await;
                b.fake().faults.dumb = false;
            } else {
                b.order(text(5, SAM, "Hello"));
            }
            b.until(300_000, "an end", |i| !i.sent.borrow().is_empty()).await;
            assert_eq!(b.0.sent.borrow()[0], (5, fate), "{n}");
            b.fake().faults.slow_network = 0;
            b.wait(600_000).await;
            let out = b.fake().sent.len();
            assert!(out <= usize::from(fate == Fate::Perhaps), "{n}: {out}");
            assert_eq!(b.0.sent.borrow().len(), 1);
        });
    }
}

#[test]
fn a_restart_before_the_message_left_is_no_doubt() {
    bench().run(async |b| {
        registered(&b).await;
        b.fake().faults.restart_at = Some("AT+CMGS");
        b.order(text(5, SAM, "Hello"));
        b.until(60_000, "an end", |i| !i.sent.borrow().is_empty()).await;
        assert_eq!(b.0.sent.borrow()[0], (5, Fate::Later));
        assert!(b.fake().sent.is_empty());
        // It is set up again by itself.
        b.until(60_000, "a network", phase(Phase::Registered)).await;
        b.wait(61_000).await;
        b.order(text(5, SAM, "Hello"));
        b.until(5_000, "sent", |i| i.sent.borrow().last() == Some(&(5, Fate::Sent))).await;
    });
}

#[test]
fn texts_come_in() {
    bench().run(async |b| {
        registered(&b).await;
        b.fake().text_in(SAM, "Hello {you} for 5 €", NOON);
        b.fake().text_in("Example", "Привет 😀", NOON);
        b.until(20_000, "both", |i| i.messages.borrow().len() == 2).await;
        let all = b.0.messages.borrow().clone();
        assert_eq!(all[0], (SAM.into(), AT_NOON, "Hello {you} for 5 €".into(), Body::Whole));
        assert_eq!(all[1], ("Example".into(), AT_NOON, "Привет 😀".into(), Body::Whole));
        b.until(5_000, "an empty store", |i| i.fake.borrow().store.is_empty()).await;
    });
}

#[test]
fn a_text_in_three_parts_and_in_any_order() {
    let long: String = (0..100).map(|i| format!("{i} ")).collect::<String>() + &"x".repeat(100);
    let wide = "Žluťoučký kůň 🐎 ".repeat(10);
    for text in [long, wide] {
        let parts = fake::air::deliver(SAM, &text, NOON, 200);
        assert_eq!(parts.len(), 3);
        for order in [[0, 1, 2], [2, 0, 1], [1, 2, 0], [2, 1, 0]] {
            bench().run(async |b| {
                registered(&b).await;
                for i in order {
                    assert!(b.0.messages.borrow().is_empty());
                    b.fake().message_in(parts[i].clone());
                    // One part comes twice.
                    if i == 1 {
                        b.fake().message_in(parts[i].clone());
                    }
                    b.wait(7_000).await;
                }
                b.until(5_000, "it", |i| i.messages.borrow().len() == 1).await;
                assert_eq!(b.0.messages.borrow()[0].2, text);
                b.wait(60_000).await;
                assert!(b.fake().store.is_empty() && b.0.messages.borrow().len() == 1);
            });
        }
    }
}

#[test]
fn a_part_that_never_comes_is_not_waited_for_for_ever() {
    let text = "0123456789".repeat(30);
    let parts = fake::air::deliver(SAM, &text, NOON, 200);
    bench().run(async |b| {
        registered(&b).await;
        b.fake().message_in(parts[1].clone());
        b.wait(600_000).await;
        assert!(b.0.messages.borrow().is_empty() && b.fake().store.len() == 1);
        // Two days later by the clock of the network.
        b.fake().text_in("+491700000002", "Later", [0x72, 0x10, 0x20, 0x21, 0, 0, 0x40]);
        b.until(20_000, "both", |i| i.messages.borrow().len() == 2).await;
        let all = b.0.messages.borrow().clone();
        assert_eq!(all[0].2, "Later");
        assert_eq!((all[1].2.as_str(), all[1].3), (&*format!("…{}", &text[153..]), Body::Cut));
    });
}

#[test]
fn a_message_stays_in_the_modem_until_it_is_written_down() {
    bench().run(async |b| {
        registered(&b).await;
        b.0.room.set(false);
        b.fake().text_in(SAM, "Hello", NOON);
        b.wait(60_000).await;
        assert_eq!(b.fake().store.len(), 1);
        b.0.room.set(true);
        b.0.kept.set(false);
        b.until(20_000, "it", |i| i.messages.borrow().len() == 1).await;
        b.wait(600_000).await;
        assert!(b.fake().store.len() == 1 && b.0.messages.borrow().len() == 1);
        b.0.kept.set(true);
        b.poke();
        b.until(5_000, "an empty store", |i| i.fake.borrow().store.is_empty()).await;
    });
}

#[test]
fn a_full_store_gets_room() {
    bench().run(async |b| {
        b.fake().places = 5;
        registered(&b).await;
        b.0.room.set(false);
        for i in 0..12 {
            b.fake().text_in(SAM, &format!("Number {i}"), NOON);
        }
        b.wait(10_000).await;
        let there = b.fake().store.len();
        assert_eq!((there, b.fake().waiting.len()), (5, 7));
        b.0.room.set(true);
        b.until(60_000, "all", |i| i.messages.borrow().len() == 12).await;
        assert!(b.fake().waiting.is_empty());
    });
}

#[test]
fn what_cannot_be_deleted_comes_once() {
    bench().run(async |b| {
        registered(&b).await;
        b.fake().faults.sticky = true;
        b.fake().text_in(SAM, "Hello", NOON);
        b.fake().text_in(SAM, "you", NOON);
        b.wait(3_600_000).await;
        assert_eq!(b.0.messages.borrow().len(), 2);
    });
}

#[test]
fn messages_without_a_text() {
    bench().run(async |b| {
        registered(&b).await;
        // Type 0, 9.2.3.9: nobody is told. Then bytes for a program. The service centre has 7 octets, the first one
        // another, the address 8.
        let mut silent = fake::air::deliver(SAM, "ping", NOON, 1).remove(0);
        let mut data = silent.clone();
        assert_eq!(silent[16..18], [0, 0]);
        silent[16] = 0x40;
        data[17] = 0xF5;
        data[25] = 4;
        b.fake().message_in(silent);
        b.fake().message_in(data);
        b.until(20_000, "one", |i| i.messages.borrow().len() == 1).await;
        assert_eq!(b.0.messages.borrow()[0].3, Body::Data);
        b.until(20_000, "an empty store", |i| i.fake.borrow().store.is_empty()).await;
        assert_eq!(b.0.messages.borrow().len(), 1);
    });
}

#[test]
fn a_call_of_ours() {
    bench().run(async |b| {
        registered(&b).await;
        b.order(dial("0170123"));
        b.until(5_000, "it rings there", |i| i.call.borrow().as_ref().is_some_and(|c| c.how == How::Alerting)).await;
        b.fake().they_answer();
        b.until(2_000, "a voice", |i| i.call.borrow().as_ref().is_some_and(|c| c.how == How::Active)).await;
        for o in [Order::Tone('1'), Order::Tone('#'), Order::Tone('x'), Order::Mute(true)] {
            b.order(o);
        }
        b.wait(2_000).await;
        assert!(b.fake().tones == "1#" && b.fake().muted);
        b.wait(60_000).await;
        b.order(Order::HangUp);
        b.until(3_000, "an end", |i| i.call.borrow().is_none()).await;
        assert!(b.fake().calls.is_empty());
        assert_eq!(*b.0.ended.borrow(), [Ended::Over]);
        assert!(b.0.calls.borrow().iter().all(|c| c.number == "0170123"));
    });
}

#[test]
fn a_call_that_does_not_come_about() {
    for (line, why) in [("BUSY", Ended::Busy), ("NO ANSWER", Ended::NoAnswer), ("NO CARRIER", Ended::Over)] {
        bench().run(async |b| {
            registered(&b).await;
            b.order(dial(SAM));
            b.wait(3_000).await;
            b.fake().end(line);
            b.until(3_000, "an end", |i| *i.ended.borrow() == [why]).await;
        });
    }
    bench().run(async |b| {
        // There is no network, and the modem says so.
        b.fake().net = Net::None;
        b.switch(true);
        b.until(30_000, "a SIM", phase(Phase::Searching)).await;
        b.order(dial("112"));
        b.until(3_000, "an end", |i| *i.ended.borrow() == [Ended::Refused]).await;
        assert_eq!(b.fake().heard.iter().filter(|c| *c == "ATD112;").count(), 1, "no number is treated differently");
        // A code would change something for good.
        b.order(dial("**21*0170123#"));
        b.wait(3_000).await;
        assert!(!b.fake().heard.iter().any(|c| c.contains("21*")));
        assert_eq!(b.0.ended.borrow().len(), 2);
    });
}

#[test]
fn somebody_calls() {
    bench().run(async |b| {
        registered(&b).await;
        b.fake().call_in(SAM);
        let rings =
            |i: &desk::Inner| i.call.borrow().as_ref().is_some_and(|c| c.how == How::Ringing && c.number == SAM);
        b.until(300, "it rings", rings).await;
        b.wait(20_000).await;
        b.order(Order::Answer);
        b.until(2_000, "a voice", |i| i.call.borrow().as_ref().is_some_and(|c| c.how == How::Active)).await;
        // A second one hears "busy", and the first notices nothing.
        b.fake().call_in("+491700000002");
        b.until(3_000, "missed", |i| *i.missed.borrow() == ["+491700000002"]).await;
        assert_eq!(b.fake().busy, ["+491700000002"]);
        assert_eq!(b.fake().calls.len(), 1);
        b.fake().end("NO CARRIER");
        b.until(3_000, "an end", |i| i.call.borrow().is_none()).await;
        // Another one gives up.
        b.fake().call_in("");
        b.wait(5_000).await;
        assert!(b.0.call.borrow().as_ref().unwrap().number.is_empty());
        b.fake().end("");
        b.until(9_000, "an end", |i| i.call.borrow().is_none()).await;
        // And one is not wanted.
        b.fake().call_in(SAM);
        b.until(300, "it rings", rings).await;
        b.order(Order::HangUp);
        b.until(3_000, "an end", |i| i.call.borrow().is_none()).await;
        assert!(b.fake().calls.is_empty());
    });
}

#[test]
fn it_rings_while_a_message_is_on_its_way() {
    bench().run(async |b| {
        registered(&b).await;
        b.fake().faults.slow_network = 20_000;
        b.order(text(1, SAM, "Hello"));
        b.until(25_000, "out", |i| !i.fake.borrow().sent.is_empty()).await;
        // The word about it is still to come.
        b.fake().call_in(SAM);
        b.until(300, "it rings", |i| i.call.borrow().is_some()).await;
        assert!(b.0.sent.borrow().is_empty());
        b.until(25_000, "sent", |i| *i.sent.borrow() == [(1, Fate::Sent)]).await;
        assert!(b.0.call.borrow().is_some());
    });
}

#[test]
fn a_call_that_cannot_be_ended_ends_with_the_modem() {
    bench().run(async |b| {
        registered(&b).await;
        b.order(dial(SAM));
        b.wait(3_000).await;
        b.fake().they_answer();
        b.wait(3_000).await;
        // It says yes and goes on; so would a modem that is out of its mind.
        for _ in 0..40 {
            b.fake().faults.refuse = Some(("AT+CHUP", "ERROR"));
            if b.0.call.borrow().is_some() && b.fake().heard.iter().all(|c| c != "AT+CHUP") {
                b.order(Order::HangUp);
            }
            b.wait(200).await;
        }
        b.until(20_000, "an end", |i| i.call.borrow().is_none()).await;
        assert!(b.fake().calls.is_empty() && !b.fake().harmed);
    });
}

#[test]
fn the_pin_is_asked_for_and_never_tried_in_a_circle() {
    let b = Bench::new(Fake::new(Some(Card::with_pin("1234")), Net::Home));
    let pin = |p: &str| Order::Pin(p.try_into().unwrap());
    let tried = |b: &Bench| b.fake().card.as_ref().unwrap().tried.clone();
    b.run(async |b| {
        b.switch(true);
        b.until(30_000, "a question", phase(Phase::Pin(Some(3)))).await;
        b.wait(3_600_000).await;
        assert!(tried(&b).is_empty(), "nobody guesses");
        b.order(pin("1111"));
        b.until(5_000, "one less", phase(Phase::Pin(Some(2)))).await;
        b.wait(3_600_000).await;
        assert_eq!(tried(&b), ["1111"]);
        // What is no PIN is not tried at all.
        b.order(pin("12"));
        b.order(pin("12a4"));
        b.order(pin("1234"));
        b.until(20_000, "a network", phase(Phase::Registered)).await;
        assert_eq!(tried(&b), ["1111", "1234"]);
        // After a start of its own the modem gets the right one again, once.
        b.fake().start();
        b.until(60_000, "it is noticed", |i| i.radio.borrow().phase != Phase::Registered).await;
        b.until(60_000, "a network", phase(Phase::Registered)).await;
        assert_eq!(tried(&b), ["1111", "1234", "1234"]);
        // It is another card meanwhile.
        b.fake().card = Some(Card::with_pin("9999"));
        b.fake().start();
        b.until(60_000, "one less", phase(Phase::Pin(Some(2)))).await;
        for _ in 0..3 {
            b.fake().start();
            b.wait(100_000).await;
        }
        assert_eq!(tried(&b), ["1234"], "wrong once is enough");
        // Not even after switching off and on.
        b.switch(false);
        b.until(20_000, "off", phase(Phase::Off)).await;
        b.switch(true);
        b.wait(100_000).await;
        assert_eq!(tried(&b), ["1234"]);
    });
}

#[test]
fn a_pin_without_an_answer_is_not_sent_twice() {
    let b = Bench::new(Fake::new(Some(Card::with_pin("1234")), Net::Home));
    b.run(async |b| {
        b.switch(true);
        b.until(30_000, "a question", phase(Phase::Pin(Some(3)))).await;
        b.fake().faults.ignore = Some("AT+CPIN=");
        b.order(Order::Pin("1234".try_into().unwrap()));
        b.wait(600_000).await;
        assert_eq!(b.fake().heard.iter().filter(|c| c.starts_with("AT+CPIN=")).count(), 1);
        assert_eq!(b.0.radio.borrow().phase, Phase::Pin(Some(3)));
    });
}

#[test]
fn a_puk() {
    let mut card = Card::with_pin("1234");
    card.pin_left = 1;
    Bench::new(Fake::new(Some(card), Net::Home)).run(async |b| {
        b.switch(true);
        b.until(30_000, "a question", phase(Phase::Pin(Some(1)))).await;
        b.order(Order::Pin("0000".try_into().unwrap()));
        b.until(5_000, "the PUK", phase(Phase::Puk(Some(10)))).await;
        let puk = |puk: &str| Order::Puk { puk: puk.try_into().unwrap(), pin: "4321".try_into().unwrap() };
        b.order(puk("87654321"));
        b.until(5_000, "one less", phase(Phase::Puk(Some(9)))).await;
        b.order(puk("12345678"));
        b.until(20_000, "a network", phase(Phase::Registered)).await;
        assert_eq!(b.fake().card.as_ref().unwrap().pin, Some("4321"));
    });
}

#[test]
fn no_card_and_no_network() {
    Bench::new(Fake::new(None, Net::Home)).run(async |b| {
        b.switch(true);
        b.until(30_000, "that there is none", phase(Phase::NoSim)).await;
        b.fake().card = Some(Card::open());
        b.fake().start();
        b.until(60_000, "a network", phase(Phase::Registered)).await;
        b.fake().net = Net::None;
        b.until(5_000, "it is gone", phase(Phase::Searching)).await;
        b.order(text(1, SAM, "Hello"));
        b.wait(600_000).await;
        assert!(b.0.sent.borrow().is_empty() && b.0.orders.borrow().len() == 1, "it waits");
        b.fake().net = Net::Roaming;
        b.until(20_000, "sent", |i| i.sent.borrow().last() == Some(&(1, Fate::Sent))).await;
        assert!(b.0.radio.borrow().roaming);
    });
    Bench::new(Fake::new(Some(Card::open()), Net::Denied)).run(async |b| {
        b.switch(true);
        b.until(30_000, "that it is not wanted", phase(Phase::Denied)).await;
    });
}

#[test]
fn a_modem_that_says_nothing() {
    bench().run(async |b| {
        b.fake().faults.dumb = true;
        b.switch(true);
        b.until(60_000, "that it fails", phase(Phase::Failed)).await;
        b.wait(3_600_000).await;
        let starts = b.fake().starts;
        assert!((6..=24).contains(&starts), "{starts} starts in an hour");
        assert!(!b.fake().harmed);
        // It has thought better of it.
        b.fake().faults.dumb = false;
        b.until(960_000, "a network", phase(Phase::Registered)).await;
        // In the middle of everything.
        b.fake().faults.dumb = true;
        b.until(60_000, "that it fails", phase(Phase::Failed)).await;
        b.fake().faults.dumb = false;
        b.until(100_000, "a network", phase(Phase::Registered)).await;
        assert!(!b.fake().harmed);
    });
}

/// Whatever the UART does to the lines: everything arrives in the end, once, and nothing is sent twice.
#[test]
fn bad_lines() {
    for n in 0..60 {
        bench().run(async |b| {
            {
                let f = &mut b.fake().faults;
                match n {
                    0..20 => f.lose = 300 + n * 100,
                    20..40 => f.cut = Some((n, "+CTZV: +4,26/12/31,11:00:00")),
                    40..50 => f.babble = true,
                    _ => f.slow = u64::from(n - 49) * 800,
                }
            }
            b.switch(true);
            b.until(3_600_000, "a network", phase(Phase::Registered)).await;
            let long = "All of this has to come. ".repeat(12);
            b.fake().text_in(SAM, &long, NOON);
            b.order(text(1, SAM, "Hello"));
            b.until(3_600_000, "a word", |i| !i.sent.borrow().is_empty()).await;
            let fate = b.0.sent.borrow()[0].1;
            assert!(matches!(fate, Fate::Sent | Fate::Perhaps | Fate::Later), "{n}: {fate:?}");
            b.until(7_200_000, "the message", |i| !i.messages.borrow().is_empty()).await;
            assert_eq!(b.0.messages.borrow()[0].2, long, "{n}");
            b.wait(600_000).await;
            assert!(b.fake().sent.len() <= 1 && !b.fake().harmed);
            if n >= 40 {
                assert_eq!(b.0.messages.borrow().len(), 1);
            }
        });
    }
}

#[test]
fn it_starts_anew_at_any_moment() {
    let commands =
        ["AT+CMEE", "AT+CMGF", "AT+CNMI", "AT+CMGL", "AT+CMGR", "AT+CMGD", "AT+CREG?", "AT+COPS?", "AT+CLCC"];
    for c in commands {
        bench().run(async |b| {
            b.fake().faults.restart_at = Some(c);
            b.switch(true);
            b.wait(40_000).await;
            b.fake().text_in(SAM, "Hello", NOON);
            b.wait(60_000).await;
            b.fake().call_in(SAM);
            b.wait(60_000).await;
            assert!(b.fake().faults.restart_at.is_none(), "{c}");
            assert!((2..=3).contains(&b.fake().starts), "{c}: {}", b.fake().starts);
            b.until(60_000, "a network", phase(Phase::Registered)).await;
            assert!((1..=2).contains(&b.0.messages.borrow().len()), "{c}");
            b.until(10_000, "an empty store", |i| i.fake.borrow().store.is_empty()).await;
        });
    }
}

#[test]
fn the_time_is_a_hint() {
    bench().run(async |b| {
        registered(&b).await;
        // \[AT\] 4.2.12, its own example: the zone, then the time at Greenwich.
        b.fake().say("+CTZV: +32,08/12/09,17:00:00");
        b.until(1_000, "it", |i| i.time.get() == Some((1_228_842_000, 32))).await;
        b.0.time.set(None);
        for bad in
            ["+CTZV: +32", "+CTZV: +32,1", "+CTZV: +99,08/12/09,17:00:00", "+CTZV: +4,08/13/09,17:00:00", "+CTZV:"]
        {
            b.fake().say(bad);
        }
        b.wait(5_000).await;
        assert_eq!(b.0.time.get(), None);
    });
}
