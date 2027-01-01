//! Conversations against a plain list, with restarts and power cuts.

use crate::messages::*;
use crate::query::{List, Step};
use crate::record::Kind;
use crate::store::*;
use crate::testing::*;
use std::collections::BTreeMap;

type M<'m, 'f> = Messages<'m, &'f mut Flash>;
const KEY: [u8; 32] = [3; 32];

fn formatted(sectors: usize) -> Flash {
    let mut f = Flash::new(sectors);
    run(Store::<&mut Flash>::format(&mut &mut f, &mut Box::new(Work::NEW))).unwrap();
    f
}

fn open<'m, 'f>(flash: &'f mut Flash, arena: &'m mut Small, keep: Keep) -> Result<M<'m, 'f>, Error> {
    let mut m = run(Messages::mount(flash, arena.memory(), keep))?.0;
    run(m.open(&KEY, &mut TestEnv::new()))?;
    Ok(m)
}

const DELIVERIES: [Option<Delivery>; 10] = [
    None,
    Some(Delivery::Waiting),
    Some(Delivery::Sent),
    Some(Delivery::Relayed("Hill repeater")),
    Some(Delivery::Relayed("")),
    Some(Delivery::Delivered),
    Some(Delivery::Failed),
    Some(Delivery::Refused),
    Some(Delivery::Demanding),
    Some(Delivery::Unanswered),
];

fn random_message<'a>(x: &mut Random, text: &'a str) -> Message<'a> {
    let at = x.next() as u32;
    Message {
        chat: x.next() as u32,
        author: [Author::Me, Author::Partner, Author::Claimed("Ana"), Author::Address(&[1, 2, 0, 255])][x.below(4)],
        title: ["", "Hello"][x.below(2)],
        text,
        at,
        sent_at: if x.below(2) == 0 { at.wrapping_sub(x.below(100) as u32) } else { x.next() as u32 },
        rssi_dbm: (x.below(2) == 0).then(|| x.next() as i16),
        snr_quarter_db: (x.below(2) == 0).then(|| x.next() as i8),
        hops: (x.below(2) == 0).then(|| x.next() as u8),
        delivery: DELIVERIES[x.below(10)],
        data: &[7; 40][..x.below(41)],
        picture: &[8; 300][..x.below(2) * x.below(301)],
    }
}

#[test]
fn stored_form() {
    let (mut x, mut b) = (Random(1), [0; 1000]);
    for _ in 0..20_000 {
        let m = random_message(&mut x, "Grüße");
        let stored = m.encode(&mut b).unwrap().to_vec();
        assert_eq!(Message::decode(&stored), Ok(m));
        let c = Chat {
            form: [Form::Person, Form::Channel, Form::Room, Form::Own, Form::Other][x.below(5)],
            network: x.next() as u8,
            address: &[9; 32][..x.below(33)],
            name: ["", "Jörg"][x.below(2)],
            star: x.below(2) == 0,
            read: x.next() as u32,
            notify: x.next() as u8,
            share_position: x.below(2) == 0,
            heard: x.next() as u32,
            draft: ["", "not yet"][x.below(2)],
            data: &[5; 152][..x.below(153)],
        };
        let chat = c.encode(&mut b).unwrap().to_vec();
        assert_eq!(Chat::decode(&chat), Ok(c));
        // Any damage gives an answer, right or wrong, and no panic.
        for mut v in [stored, chat] {
            let (at, n) = (x.below(v.len()), x.below(v.len()));
            v[at] = x.next() as u8;
            v.truncate(n + 1);
            let _ = (Message::decode(&v), Chat::decode(&v));
        }
    }
    // What the most common message costs.
    let m = Message { chat: 1 << 24, text: "ok", at: 1_800_000_000, sent_at: 1_799_999_998, ..Message::default() };
    assert!(m.encode(&mut b).unwrap().len() <= 18);
}

/// Form 1 as it was first written. It must stay readable.
#[test]
fn stored_form_1() {
    let m = Message {
        chat: 0x0100_0002,
        author: Author::Claimed("Ana"),
        title: "T",
        text: "Hi",
        at: 1_800_000_000,
        sent_at: 1_799_999_999,
        rssi_dbm: Some(-97),
        snr_quarter_db: Some(-6),
        hops: Some(2),
        delivery: Some(Delivery::Relayed("R")),
        data: &[1, 2],
        picture: &[],
    };
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(hex(m.encode(&mut [0; 100]).unwrap()), include_str!("../tests/data/message-v1.txt").trim());
    let c = Chat {
        form: Form::Room,
        network: 1,
        address: &[0xaa, 0xbb],
        name: "Hill",
        star: true,
        read: 0x0100_0005,
        notify: 2,
        share_position: true,
        heard: 1_800_000_000,
        draft: "D",
        data: &[3],
    };
    assert_eq!(hex(c.encode(&mut [0; 100]).unwrap()), include_str!("../tests/data/chat-v1.txt").trim());
}

#[derive(Clone, Default, Debug, PartialEq)]
struct Model {
    /// Read up to, star, channel.
    chats: BTreeMap<u32, (u32, bool, bool)>,
    /// Chat, text, ours, waits.
    messages: BTreeMap<u32, (u32, String, bool, bool)>,
}

impl Model {
    fn drop_old(&mut self, new: u32, keep: &Keep) {
        let chat = self.messages[&new].0;
        let of_chat = |m: &Model| m.messages.values().filter(|v| v.0 == chat).count() as u32;
        let stranger = self.chats.get(&chat).is_some_and(|c| !c.1 && !c.2);
        let most = if stranger { keep.of_a_stranger.min(keep.in_one_chat) } else { keep.in_one_chat };
        while of_chat(self) > most {
            let old = self.messages.iter().find(|(id, v)| v.0 == chat && !v.3 && **id != new).map(|(id, _)| *id);
            let Some(old) = old else { break };
            self.messages.remove(&old);
        }
        while self.messages.len() as u32 > keep.messages {
            let may = |id: &u32, v: &(u32, String, bool, bool)| !v.3 && *id != new;
            let star = |c: &u32| self.chats.get(c).is_some_and(|c| c.1);
            if !star(&chat) && of_chat(self) > keep.share {
                let own = self.messages.iter().find(|(id, v)| may(id, v) && v.0 == chat).map(|(id, _)| *id);
                if let Some(own) = own {
                    self.messages.remove(&own);
                    continue;
                }
            }
            let plain = self.messages.iter().find(|(id, v)| may(id, v) && !star(&v.0));
            let Some((&old, _)) = plain.or_else(|| self.messages.iter().find(|(id, v)| may(id, v))) else { break };
            self.messages.remove(&old);
        }
    }
}

fn thread(m: &mut M, chat: u32) -> Vec<u32> {
    let mut ids = [0; 600];
    let mut l: List = M::thread(chat, &mut ids);
    while l.step(m.store()) != Step::Done {}
    l.ids().to_vec()
}

fn check(m: &mut M, model: &Model) {
    let mut b = vec![0; MAX_CONTENT];
    for (id, (chat, text, mine, waits)) in &model.messages {
        let got = run(m.message(*id, &mut b)).unwrap();
        assert_eq!((got.chat, got.text), (*chat, text.as_str()));
        assert_eq!((got.author == Author::Me, got.delivery == Some(Delivery::Waiting)), (*mine, *waits));
    }
    assert_eq!(m.store().count_of(Kind::MESSAGE), model.messages.len());
    let mut lines = [Line::default(); 60];
    let lines = m.overview(&mut lines).to_vec();
    assert_eq!(lines.len(), model.chats.len());
    assert!(lines.is_sorted_by_key(|l| core::cmp::Reverse(l.last)));
    for l in lines {
        let (read, star, _) = model.chats[&l.chat];
        let of: Vec<u32> = model.messages.iter().filter(|(_, v)| v.0 == l.chat).map(|(id, _)| *id).collect();
        let unread = of.iter().filter(|id| **id > read && !model.messages[id].2).count();
        assert_eq!((l.last, l.unread, l.star), (of.last().copied().unwrap_or(0), unread as u32, star));
        assert_eq!(thread(m, l.chat), of);
    }
    let waits: Vec<u32> = model.messages.iter().filter(|(_, v)| v.3).map(|(id, _)| *id).collect();
    assert_eq!(m.waiting(&mut [0; 600]), waits);
}

/// One thing that happens. An error leaves the model as it was.
fn act(m: &mut M, model: &mut Model, x: &mut Random, env: &mut TestEnv) -> Result<(), Error> {
    let mut b = vec![0; 2 * MAX_CONTENT];
    let mut next = model.clone();
    let chats: Vec<u32> = model.chats.keys().copied().collect();
    let ids: Vec<u32> = model.messages.keys().copied().collect();
    let some = |x: &mut Random, v: &[u32]| (!v.is_empty()).then(|| v[x.below(v.len())]);
    let text = format!("<{}>", (0..x.below(150)).map(|_| (b'a' + x.below(26) as u8) as char).collect::<String>());
    match (x.below(20), some(x, &chats), some(x, &ids)) {
        (0, _, _) | (_, None, _) if chats.len() < 40 => {
            let c = Chat {
                name: &text,
                star: x.below(4) == 0,
                form: [Form::Person, Form::Channel, Form::Room][x.below(3)],
                network: 1,
                address: &[chats.len() as u8],
                ..Chat::default()
            };
            let id = run(m.put_chat(None, &c, &mut b, env))?;
            next.chats.insert(id, (0, c.star, c.form == Form::Channel));
        }
        (1 | 2, Some(chat), _) => {
            let last = model.messages.iter().filter(|(_, v)| v.0 == chat).map(|(id, _)| *id).max().unwrap_or(0);
            run(m.mark_read(chat, last, &mut b, env))?;
            let read = &mut next.chats.get_mut(&chat).unwrap().0;
            *read = last.max(*read);
        }
        (3, Some(chat), _) if x.below(4) == 0 => {
            run(m.delete_chat(chat, env))?;
            next.chats.remove(&chat);
            next.messages.retain(|_, v| v.0 != chat);
        }
        (4, _, Some(id)) => {
            run(m.delete(id, env))?;
            next.messages.remove(&id);
        }
        (5..=7, _, Some(id)) if model.messages[&id].2 => {
            let d = DELIVERIES[1 + x.below(9)].unwrap();
            run(m.set_delivery(id, d, &mut b, env))?;
            next.messages.get_mut(&id).unwrap().3 = d == Delivery::Waiting;
        }
        (8, _, _) => {
            run(m.tidy())?;
        }
        (_, Some(chat), _) => {
            let mine = x.below(3) == 0;
            let one = Message {
                chat,
                author: if mine { Author::Me } else { Author::Partner },
                text: &text,
                at: env.0,
                delivery: mine.then_some(if x.below(3) == 0 { Delivery::Waiting } else { Delivery::Sent }),
                ..Message::default()
            };
            let id = run(m.post(&one, &mut b, env))?;
            assert!(ids.last().is_none_or(|l| *l < id));
            next.messages.insert(id, (chat, text.clone(), mine, one.delivery == Some(Delivery::Waiting)));
            next.drop_old(id, &m.keep);
        }
        _ => {}
    }
    *model = next;
    Ok(())
}

#[test]
fn like_a_list() {
    let (mut flash, mut arena, mut env, mut x) = (formatted(40), small(), TestEnv::new(), Random(3));
    let keep = Keep { messages: 200, in_one_chat: 60, of_a_stranger: 20, share: 10, ..Keep::default() };
    let mut model = Model::default();
    for _ in 0..40 {
        let mut m = open(&mut flash, &mut arena, keep).unwrap();
        check(&mut m, &model);
        for _ in 0..100 {
            act(&mut m, &mut model, &mut x, &mut env).unwrap();
        }
        check(&mut m, &model);
        // What was dropped or deleted left no mark, and no numbers came twice.
        assert_eq!((0..).map_while(|n| m.store().nth(n)).filter(|e| e.deleted && e.record).count(), 0);
    }
    assert!(model.messages.len() > 100);
}

/// Whatever one of them sends, the others keep what they have.
#[test]
fn a_flood_pushes_out_only_itself() {
    let (mut flash, mut arena, mut env) = (formatted(40), small(), TestEnv::new());
    let keep = Keep { messages: 200, in_one_chat: 100, share: 50, ..Keep::default() };
    let mut m = open(&mut flash, &mut arena, keep).unwrap();
    let mut b = vec![0; 2 * MAX_CONTENT];
    let mut new = |m: &mut M, form, star| {
        let chat = Chat { form, star, network: 1, ..Chat::default() };
        run(m.put_chat(None, &chat, &mut b, &mut TestEnv::new())).unwrap()
    };
    let quiet = new(&mut m, Form::Channel, false);
    let loud = new(&mut m, Form::Channel, false);
    let stranger = new(&mut m, Form::Person, false);
    let friend = new(&mut m, Form::Person, true);
    let mut b = vec![0; 2 * MAX_CONTENT];
    let mut post = |m: &mut M, chat, n| {
        for _ in 0..n {
            run(m.post(&Message { chat, text: "text", ..Message::default() }, &mut b, &mut env)).unwrap();
        }
    };
    for (chat, n) in [(quiet, 40), (friend, 40), (stranger, 40), (loud, 500)] {
        post(&mut m, chat, n);
    }
    let count = |m: &mut M| [quiet, friend, stranger, loud].map(|c| thread(m, c).len());
    assert_eq!(count(&mut m), [40, 40, 40, 80]);
    // A limit that is new does not take everything at once.
    m.keep.of_a_stranger = 30;
    for left in [39, 38, 37] {
        post(&mut m, stranger, 1);
        assert_eq!(thread(&mut m, stranger).len(), left);
    }
    post(&mut m, stranger, 50);
    post(&mut m, friend, 1);
    assert_eq!(count(&mut m), [40, 41, 30, 80]);
}

#[test]
fn power_cuts() {
    let (mut flash, mut arena, mut env, mut x) = (formatted(12), small(), TestEnv::new(), Random(4));
    let keep = Keep { messages: 60, in_one_chat: 30, of_a_stranger: 12, share: 6, ..Keep::default() };
    let mut model = Model::default();
    {
        let mut m = open(&mut flash, &mut arena, keep).unwrap();
        for _ in 0..500 {
            act(&mut m, &mut model, &mut x, &mut env).unwrap();
        }
    }
    let mut cuts = 0;
    for _ in 0..25 {
        let (before, was, seed) = (flash.clone(), model.clone(), x.clone());
        {
            let mut m = open(&mut flash, &mut arena, keep).unwrap();
            for _ in 0..4 {
                act(&mut m, &mut model, &mut x, &mut env).unwrap();
            }
        }
        for step in before.steps + 1..=flash.steps {
            for tear in TEARS {
                cuts += 1;
                let (mut f, mut model, mut x) = (before.clone(), was.clone(), seed.clone());
                f.cut = Some((step, tear));
                if let Ok(mut m) = open(&mut f, &mut arena, keep) {
                    while act(&mut m, &mut model, &mut x, &mut env).is_ok() && !m.store().flash().off {}
                }
                f.power_on();
                let mut m = open(&mut f, &mut arena, keep).unwrap();
                // One message more, or a few less of the oldest or of one
                // conversation: whatever is there is whole.
                let mut b = vec![0; MAX_CONTENT];
                let ids: Vec<u32> =
                    (0..).map_while(|n| m.store().nth(n)).filter(|e| e.record && !e.deleted).map(|e| e.id).collect();
                let mut new = 0;
                for id in ids {
                    match run(m.message(id, &mut b)) {
                        Ok(got) => match model.messages.get(&id) {
                            Some(v) => assert!(v.1 == got.text && v.0 == got.chat),
                            None => new += 1,
                        },
                        Err(Error::NotFound) => drop(run(m.chat(id, &mut b)).unwrap()),
                        Err(e) => panic!("{e:?}"),
                    }
                }
                assert!(new <= 1);
                // Nothing deleted is left once it has looked, and it goes on.
                let c = Chat { name: "Later", network: 9, ..Chat::default() };
                let chat = run(m.put_chat(None, &c, &mut b, &mut env)).unwrap();
                run(m.post(&Message { chat, text: "yes", ..Message::default() }, &mut b, &mut env)).unwrap();
                assert_eq!(thread(&mut m, chat).len(), 1);
                assert_eq!(run(m.find_chat(9, &[], false, &mut b)), Ok(Some(chat)));
            }
        }
    }
    println!("{cuts} cuts");
    assert!(cuts > 500);
}

#[test]
fn after_a_restart_and_while_locked() {
    let (mut flash, mut arena, mut env) = (formatted(20), small(), TestEnv::new());
    let mut b = vec![0; 2 * MAX_CONTENT];
    let (chat, waiting);
    {
        let mut m = open(&mut flash, &mut arena, Keep::default()).unwrap();
        let own = Chat { form: Form::Own, network: 1, name: "WOMBAT", data: b"SECRETSEED", ..Chat::default() };
        run(m.put_chat(None, &own, &mut b, &mut env)).unwrap();
        let c = Chat { network: 1, address: b"QUOKKA", name: "NUMBAT", draft: "BILBY", ..Chat::default() };
        chat = run(m.put_chat(None, &c, &mut b, &mut env)).unwrap();
        let one = Message { chat, text: "POTOROO", ..Message::default() };
        run(m.post(&one, &mut b, &mut env)).unwrap();
        let mine = Message { author: Author::Me, delivery: Some(Delivery::Waiting), ..one };
        waiting = run(m.post(&mine, &mut b, &mut env)).unwrap();
        m.close();
        assert_eq!(run(m.post(&one, &mut b, &mut env)), Err(Error::Locked));
        assert!(m.overview(&mut [Line::default(); 5]).is_empty() && m.waiting(&mut [0; 5]).is_empty());
        assert!(m.keep.messages > 0 && m.dropped == 0);
    }
    for word in ["WOMBAT", "SECRETSEED", "QUOKKA", "NUMBAT", "BILBY", "POTOROO"] {
        assert!(!flash.data.windows(word.len()).any(|w| w == word.as_bytes()), "{word} is in the clear");
    }
    let (mut m, _) = run(Messages::mount(&mut flash, arena.memory(), Keep::default())).unwrap();
    assert_eq!(run(m.message(waiting, &mut b)).err(), Some(Error::Locked));
    assert_eq!(run(m.open(&[4; 32], &mut env)), Err(Error::WrongKey));
    run(m.open(&KEY, &mut env)).unwrap();
    let (_, own) = run(m.own(1, &mut b)).unwrap().unwrap();
    assert_eq!((own.name, own.data), ("WOMBAT", &b"SECRETSEED"[..]));
    assert_eq!(run(m.own(2, &mut b)), Ok(None));
    assert_eq!(run(m.find_chat(1, b"QUOKKA", false, &mut b)), Ok(Some(chat)));
    assert_eq!(run(m.find_chat(1, b"QUOKKA", true, &mut b)), Ok(None));
    assert_eq!(m.waiting(&mut [0; 5]), [waiting]);
    assert_eq!(m.overview(&mut [Line::default(); 5])[0].unread, 1);
    run(m.set_delivery(waiting, Delivery::Delivered, &mut b, &mut env)).unwrap();
    assert!(m.waiting(&mut [0; 5]).is_empty());
    assert_eq!(run(m.message(waiting, &mut b)).unwrap().text, "POTOROO");
}

/// A full store drops the oldest, but never what waits, and old ones go by date.
#[test]
fn dropping() {
    let (mut flash, mut arena, mut env) = (formatted(12), small(), TestEnv::new());
    let mut b = vec![0; 2 * MAX_CONTENT];
    let mut m = open(&mut flash, &mut arena, Keep::default()).unwrap();
    let mut chats = [0; 2];
    for (i, id) in chats.iter_mut().enumerate() {
        let c = Chat { star: i == 1, address: &[i as u8], ..Chat::default() };
        *id = run(m.put_chat(None, &c, &mut b, &mut env)).unwrap();
    }
    let text = "x".repeat(200);
    let one = |i: u32| Message { chat: chats[(i % 2) as usize], text: &text, at: i * 100, ..Message::default() };
    let first =
        run(m.post(&Message { delivery: Some(Delivery::Waiting), author: Author::Me, ..one(2) }, &mut b, &mut env))
            .unwrap();
    for i in 1..500 {
        run(m.post(&one(i), &mut b, &mut env)).unwrap();
    }
    assert!(m.dropped > 100);
    assert_eq!(m.waiting(&mut [0; 5]), [first]);
    let (plain, star) = (thread(&mut m, chats[0]), thread(&mut m, chats[1]));
    // Those with the star stay until there is nothing else to drop.
    assert!(plain.len() <= 3 && star.len() > 50, "{} {}", plain.len(), star.len());
    let (n, dropped) = (star.len() as u32, m.dropped);
    m.keep.since = 40_000;
    while run(m.expire(&mut b, &mut env)).unwrap() {}
    let left = thread(&mut m, chats[1]);
    assert_eq!(m.dropped - dropped, n - left.len() as u32 + plain.len() as u32 - thread(&mut m, chats[0]).len() as u32);
    assert!(!left.is_empty() && run(m.message(left[0], &mut b)).unwrap().at >= 40_000);
    // Without a rule nothing is too old, and a message without a time stops nothing.
    m.keep.since = 0;
    assert_eq!(run(m.expire(&mut b, &mut env)), Ok(false));
}

/// Long messages of strangers take a part of the store and no more, whoever
/// they say they are. The owner's people and channels lose nothing.
#[test]
fn strangers_have_a_part_of_the_store() {
    let (mut flash, mut arena, mut env) = (formatted(60), small(), TestEnv::new());
    let keep = Keep { bytes_of_a_stranger: 20_000, bytes_of_strangers: 50_000, ..Keep::default() };
    let mut m = open(&mut flash, &mut arena, keep).unwrap();
    let mut b = vec![0; 2 * MAX_CONTENT];
    let mut new = |m: &mut M, form, star| {
        let chat = Chat { form, star, network: 2, ..Chat::default() };
        run(m.put_chat(None, &chat, &mut b, &mut TestEnv::new())).unwrap()
    };
    let (friend, group) = (new(&mut m, Form::Person, true), new(&mut m, Form::Channel, false));
    let crowd: Vec<u32> = (0..6).map(|_| new(&mut m, Form::Person, false)).collect();
    let mut b = vec![0; 2 * MAX_CONTENT];
    let long = "words ".repeat(680);
    let mut post = |m: &mut M, chat, text: &str| {
        run(m.post(&Message { chat, text, ..Message::default() }, &mut b, &mut env)).unwrap()
    };
    for _ in 0..10 {
        post(&mut m, friend, &long);
        post(&mut m, group, "short");
    }
    let mine = post(&mut m, crowd[0], "the first of this one");
    for _ in 0..12 {
        let last = post(&mut m, crowd[0], &long);
        assert_eq!(thread(&mut m, crowd[0]).last(), Some(&last), "the new one stays");
    }
    let one = thread(&mut m, crowd[0]);
    assert!((3..=4).contains(&one.len()) && !one.contains(&mine), "{}", one.len());
    for chat in crowd.iter().cycle().take(60) {
        post(&mut m, *chat, &long);
    }
    let all: usize = crowd.iter().map(|c| thread(&mut m, *c).len()).sum();
    assert!((9..=12).contains(&all), "{all}");
    assert_eq!((thread(&mut m, friend).len(), thread(&mut m, group).len()), (10, 10));
    // The owner's own people have a limit as well, which pushes out nobody else.
    m.keep.bytes_in_one_chat = 100_000;
    (0..40).for_each(|_| _ = post(&mut m, friend, &long));
    assert!((20..25).contains(&thread(&mut m, friend).len()), "{}", thread(&mut m, friend).len());
    assert_eq!(thread(&mut m, group).len(), 10);
}

/// Deleting leaves no mark, so nothing else may bring a message back: not a
/// sector that could not be erased, not a part of a long one.
#[test]
fn deleted_messages_stay_away() {
    let mut b = vec![0; 2 * MAX_CONTENT];
    for stuck in 0..12 {
        let (mut flash, mut arena, mut env) = (formatted(12), small(), TestEnv::new());
        {
            let mut m = open(&mut flash, &mut arena, Keep::default()).unwrap();
            let mut ids = Vec::new();
            m.store().flash_mut().stuck = Some(stuck);
            for i in 0..4000 {
                let one = Message { chat: 5, text: "wombat", ..Message::default() };
                // With a bad sector some may fail.
                if let Ok(id) = run(m.post(&one, &mut b, &mut env)) {
                    ids.push(id);
                }
                // Some stay for long and are moved from sector to sector.
                if i % 3 > 0 && ids.len() > 20 {
                    let _ = run(m.delete(ids.remove(10 + i % 10), &mut env));
                }
                if i % 50 == 0 {
                    while run(m.tidy()).unwrap_or(false) {}
                }
            }
            for id in ids {
                let _ = run(m.delete(id, &mut env));
            }
            assert_eq!(m.store().count_of(Kind::MESSAGE), 0);
        }
        flash.stuck = None;
        let mut m = open(&mut flash, &mut arena, Keep::default()).unwrap();
        assert_eq!(m.store().count_of(Kind::MESSAGE), 0, "sector {stuck}");
    }
    let (mut flash, mut arena, mut env) = (formatted(12), small(), TestEnv::new());
    let written = |f: &Flash| f.data.iter().filter(|b| ![0, 0xff].contains(*b)).count();
    let mut m = open(&mut flash, &mut arena, Keep::default()).unwrap();
    while run(m.tidy()).unwrap() {}
    let before = written(m.store().flash());
    let id = run(m.post(&Message { text: &"long ".repeat(3000), ..Message::default() }, &mut b, &mut env)).unwrap();
    assert!(written(m.store().flash()) > before + 14_000);
    run(m.delete(id, &mut env)).unwrap();
    // Only heads of sectors and the store's own counters are new.
    assert!(written(m.store().flash()) < before + 200);
    // Its number is not given out again, not even after a restart.
    drop(m);
    let mut m = open(&mut flash, &mut arena, Keep::default()).unwrap();
    assert!(run(m.post(&Message::default(), &mut b, &mut env)).unwrap() > id);
}

/// A conversation is gone with the first step, its messages follow one by
/// one, wherever the power is cut, and no mark stays.
#[test]
fn deleting_a_conversation_goes_on_after_a_power_cut() {
    let (mut b, mut env) = (vec![0; 2 * MAX_CONTENT], TestEnv::new());
    let (mut before, mut arena) = (formatted(12), small());
    let mut chats = [0; 2];
    {
        let mut m = open(&mut before, &mut arena, Keep::default()).unwrap();
        for (i, chat) in chats.iter_mut().enumerate() {
            *chat = run(m.put_chat(None, &Chat { address: &[i as u8], ..Chat::default() }, &mut b, &mut env)).unwrap();
        }
        for i in 0..40 {
            run(m.post(&Message { chat: chats[i % 2], text: "wombat", ..Message::default() }, &mut b, &mut env))
                .unwrap();
        }
        while run(m.tidy()).unwrap() {}
    }
    let first = before.steps;
    for cut in 1.. {
        let mut done = false;
        for tear in TEARS {
            let mut flash = before.clone();
            flash.cut = Some((first + cut, tear));
            if let Ok(mut m) = open(&mut flash, &mut arena, Keep::default()) {
                done = run(m.delete_chat(chats[0], &mut env)).is_ok();
            }
            flash.power_on();
            {
                // Before the key is there nobody knows whose messages these are.
                let mut m = run(Messages::mount(&mut flash, arena.memory(), Keep::default())).unwrap().0;
                assert_eq!(run(m.delete_on(&mut env)), Ok(false));
                while run(m.tidy()).unwrap() {}
            }
            let mut m = open(&mut flash, &mut arena, Keep::default()).unwrap();
            let gone = m.overview(&mut [Line::default(); 4]).len() == 1;
            assert!(gone || !done && m.store().count_of(Kind::MESSAGE) == 40, "cut {cut} {tear:?}");
            while run(m.delete_on(&mut env)).unwrap() {}
            while run(m.tidy()).unwrap() {}
            if gone {
                assert_eq!(m.store().count_of(Kind::MESSAGE), 20, "cut {cut} {tear:?}");
                let ids = (0..).map_while(|n| m.store().nth(n)).filter(|l| l.record);
                assert_eq!(ids.filter(|l| l.deleted).count(), 0, "cut {cut} {tear:?}: a mark stays");
            }
        }
        if done {
            assert!(cut > 20, "{cut}");
            break;
        }
    }
}
