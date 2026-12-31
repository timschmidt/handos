//! Both sides against each other, and against sides that do not behave.

use crate::flash::{Random, TestEnv};
use crate::link::Link;
use crate::message::{Ids, Reply, Request};
use crate::testing::*;
use crate::*;
use hand_pim::record::{Kind, Note};
use hand_pim::store::{Class, MAX_CONTENT, PARTNERS_ID, category_id};
use hand_pim::sync::Digest;
use std::future::Future;

mod files;

const ME: New = New { computer: [5; COMPUTER], name: Name { bytes: [b'w'; 32], len: 9 }, replica: 0 };

fn note(text: &str) -> Vec<u8> {
    Note { text, uid: "" }.encode(&mut vec![0; text.len() + 40]).unwrap().to_vec()
}

fn class(private: bool) -> Class {
    Class { private, ..Class::new(Kind::NOTE) }
}

/// Pairs and returns the key.
fn paired(d: &mut Device, x: &mut Random) -> Paired {
    let code = d.show_code();
    let cable = Cable::new(1 << 16);
    let (us, them) = cable.ends();
    let (mut a, mut b) = (Box::new(Memory::NEW), Box::new(Memory::NEW));
    let (r, done) = both(&cable, pair(us, &code, &ME, &bytes(x), &mut a), serve(them, d, &mut b));
    assert_eq!(done, Ok(Done::Paired(ME.name)));
    d.pairing = None;
    r.unwrap_or_else(|e| panic!("{e:?}"))
}

fn keep(all: &mut Vec<Entry>, e: Option<Entry>) {
    match e {
        Some(e) => all.push(e),
        None => all.clear(),
    }
}

/// A session that lists, fetches everything and says what it got.
async fn look(end: End, key: &Key, x: &mut Random) -> Result<(Listed, Vec<Entry>, Vec<Vec<u8>>), Error> {
    let mut m = Box::new(Memory::NEW);
    let (mut c, started) = Client::open(end, key, &ME, false, &bytes(x), &mut m).await?;
    assert_eq!(started.replica, 2);
    let mut entries = Vec::new();
    let listed = c.list(|e| keep(&mut entries, e)).await?;
    let mut contents = Vec::new();
    let ids: Vec<u32> = entries.iter().map(|e| e.id).collect();
    c.get(&ids, |_, r| contents.extend(r.map(|r| r.content.to_vec()))).await?;
    c.finish(0).await?;
    Ok((listed, entries, contents))
}

fn session<T>(d: &mut Device, f: impl AsyncFnOnce(End) -> T) -> (T, Result<Done, Error>) {
    let cable = Cable::new(1 << 16);
    let (us, them) = cable.ends();
    both(&cable, f(us), serve(them, d, &mut Box::new(Memory::NEW)))
}

#[test]
fn pairs_lists_and_reads() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let texts = ["first", "second", &"long ".repeat(3000)].map(note);
    let ids = [0, 1, 2].map(|i| run(d.store.add(class(i == 1), &texts[i], &mut d.env)).unwrap());
    // Never to be seen from outside.
    run(d.store.add(Class::new(Kind::PROGRAM), b"program", &mut d.env)).unwrap();
    run(d.store.add(Class::new(Kind(5)), b"password", &mut d.env)).unwrap();
    let key = paired(&mut d, &mut x).key;

    // The smallest buffers on the way are enough.
    for room in [1, 64, 1 << 16] {
        let cable = Cable::new(room).listen();
        let (us, them) = cable.ends();
        let mut m = Box::new(Memory::NEW);
        let (r, done) = both(&cable, look(us, &key, &mut x), serve(them, &mut d, &mut m));
        let (listed, entries, contents) = r.unwrap();
        assert_eq!((done, listed.left_out), (Ok(Done::Looked), false));
        assert_eq!(entries.iter().map(|e| e.id).collect::<Vec<_>>(), ids);
        assert_eq!(contents, texts);
        for (e, t) in entries.iter().zip(&texts) {
            assert_eq!(e.digest, Digest::of(class(e.id == ids[1]), t));
        }
        // Nothing of it can be read on the way, and nothing stays in memory.
        let heard = cable.heard();
        for t in ["first", "second", "long long", "wwwwwwwww"] {
            assert!(!heard.windows(t.len()).any(|w| w == t.as_bytes()));
        }
        assert!(m.bytes.iter().all(|b| *b == 0));
    }
}

/// What is private is not there for a computer that may not have it: neither
/// ids nor how many nor that one was deleted.
#[test]
fn private_records_only_with_leave() {
    let mut heard = Vec::new();
    for many in [1, 7] {
        let (mut arena, mut x) = (small(), Random(1));
        let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
        let open = run(d.store.add(class(false), &note("open"), &mut d.env)).unwrap();
        let hidden: Vec<u32> =
            (0..many).map(|_| run(d.store.add(class(true), &note("hidden"), &mut d.env)).unwrap()).collect();
        if many > 1 {
            run(d.store.delete(hidden[1], &mut d.env)).unwrap();
            run(d.store.trash(hidden[2], &[], &mut d.env)).unwrap();
        }
        let key = paired(&mut d, &mut x).key;
        d.consent = Consent::WithoutPrivate;
        let (r, _) = session(&mut d, async |end| look(end, &key, &mut x).await);
        let (listed, entries, contents) = r.unwrap();
        assert_eq!((listed.left_out, entries.len(), entries[0].id, contents.len()), (true, 1, open, 1));

        // Asked for by number, changed or deleted: as if it had never been
        // there. The same is asked for a number that nothing has.
        let id = hidden[0];
        let change = run(d.store.meta(id)).unwrap().change;
        for restore in [false, true] {
            for over in [change, 0, u32::MAX] {
                let [a, b] = [id, 0x01ab_cdef].map(|id| probe(&mut d, &key, &mut x, id, over, restore));
                assert_eq!(a, b, "{restore} {over}");
                assert!(matches!(a.0[..], [None, None, None] | [None, None]), "{a:?}");
            }
        }
        assert_eq!(run(d.store.read(id, &mut [0; 100])).unwrap().1, note("hidden"));
        heard.push(listed.left_out);
    }
    assert_eq!(heard, [true; 2]);
}

/// Everything that can be asked about one number: what came back, and how the
/// session ended.
fn probe(
    d: &mut Device,
    key: &Key,
    x: &mut Random,
    id: u32,
    over: u32,
    restore: bool,
) -> (Vec<Option<u32>>, Option<Error>, Result<Done, Error>) {
    let mut answers = Vec::new();
    let (r, done) = session(d, async |end| {
        let mut m = Box::new(Memory::NEW);
        let (mut c, _) = Client::open(end, key, &ME, restore, &bytes(x), &mut m).await?;
        c.get(&[id], |_, r| answers.push(r.map(|r| r.change))).await?;
        let mut all = Changes::default();
        all.kinds[4] = Count { new: 9, changed: 9, open: 9, delete: 9, get: 0 };
        c.propose(&all).await?;
        c.delete(&[(id, over)], |_, r| answers.push(r)).await?;
        let text = note("mine");
        c.put(&Record { id, change: over, modified: 0, class: class(false), content: &text }).await?;
        answers.push(c.stored(id).await?);
        c.finish(0).await
    });
    (answers, r.err(), done)
}

#[test]
fn nothing_without_the_owner() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    run(d.store.add(class(false), &note("open"), &mut d.env)).unwrap();
    let key = paired(&mut d, &mut x).key;
    let mut refused = |d: &mut Device, key: &Key, why| {
        let (r, done) = session(d, async |end| look(end, key, &mut x).await);
        assert_eq!((r, done), (Err(Error::Ended(why)), Err(Error::Ended(why))));
    };
    d.consent = Consent::NoAnswer;
    refused(&mut d, &key, Reason::NoAnswer);
    d.consent = Consent::No;
    refused(&mut d, &key, Reason::Refused);
    refused(&mut d, &Key::new([1; 32]), Reason::Unknown);
    d.consent = Consent::WithPrivate;
    d.store.lock();
    refused(&mut d, &key, Reason::Locked);
    refused(&mut d, &Key::new([1; 32]), Reason::Locked);
    run(d.store.unlock(&RECORDS_KEY, &mut d.env)).unwrap();
    let (r, _) = session(&mut d, async |end| look(end, &key, &mut x).await);
    assert!(r.is_ok());

    // Locked in the middle of it.
    d.meanwhile = Some((2, |s, _| s.lock()));
    let (r, _) = session(&mut d, async |end| look(end, &key, &mut x).await);
    assert_eq!(r, Err(Error::Ended(Reason::Locked)));
    run(d.store.unlock(&RECORDS_KEY, &mut d.env)).unwrap();

    // The computer keeps still.
    d.patience = 1;
    let (r, _) = session(&mut d, async |end| look(end, &key, &mut x).await);
    assert!(r.is_err());
    d.patience = u32::MAX;

    // Forgotten, by either side.
    let (r, done) =
        session(&mut d, async |end| Client::unpair(end, &key, &ME, &bytes(&mut x), &mut Box::new(Memory::NEW)).await);
    assert_eq!((r, done), (Ok(()), Ok(Done::Unpaired(ME.name))));
    let (r, _) = session(&mut d, async |end| look(end, &key, &mut x).await);
    assert_eq!(r, Err(Error::Ended(Reason::Unknown)));
    let key = paired(&mut d, &mut x).key;
    assert!(run(Partners::remove(&mut d.store, &ME.computer, &mut d.env)).unwrap());
    let (r, _) = session(&mut d, async |end| look(end, &key, &mut x).await);
    assert_eq!(r, Err(Error::Ended(Reason::Unknown)));
}

#[test]
fn codes() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let mut attempt = |d: &mut Device, code: &str| {
        session(d, async |end| pair(end, code, &ME, &bytes(&mut x), &mut Box::new(Memory::NEW)).await.err())
    };
    // The page is not open.
    assert_eq!(attempt(&mut d, "123456").0, Some(Error::Ended(Reason::NotPairing)));
    // Three tries, each code only once, also if it was the right one.
    let code = d.show_code();
    assert_eq!(attempt(&mut d, "12345x").0, Some(Error::Ended(Reason::WrongCode)));
    assert_eq!(attempt(&mut d, &code).0, Some(Error::Ended(Reason::WrongCode)));
    let code = d.pairing.as_ref().unwrap().code().unwrap().to_owned();
    assert_eq!(attempt(&mut d, "").0, Some(Error::Ended(Reason::WrongCode)));
    assert!(d.pairing.as_ref().unwrap().code().is_none());
    assert_eq!(attempt(&mut d, &code).0, Some(Error::Ended(Reason::NotPairing)));
    assert_eq!(run(Partners::load(&mut d.store)).unwrap().iter().count(), 0);
    // A computer that breaks off after the device's half has used a code too.
    let code = d.show_code();
    let cable = Cable::new(1 << 16).cut_at(3, Last::Lost);
    let (us, them) = cable.ends();
    let (mut a, mut b) = (Box::new(Memory::NEW), Box::new(Memory::NEW));
    let (r, _) = both(&cable, pair(us, &code, &ME, &[7; 176], &mut a), serve(them, &mut d, &mut b));
    assert!(r.is_err() && d.pairing.as_ref().unwrap().code().unwrap() != code);
    // While locked there is no pairing.
    let code = d.show_code();
    d.store.lock();
    assert_eq!(attempt(&mut d, &code).0, Some(Error::Ended(Reason::Locked)));
    run(d.store.unlock(&RECORDS_KEY, &mut d.env)).unwrap();
}

/// Four partners, each with its own number; one that comes again keeps its place.
#[test]
fn partners() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    // Records of a computer that is no partner any more.
    run(d.store.put(2 << 24 | 5, class(false), &note("old"), &mut d.env)).unwrap();
    let mut join = |d: &mut Device, n: u8, replica| {
        let code = d.show_code();
        let me = New { computer: [n; 16], replica, ..ME };
        let (r, _) = session(d, async |end| pair(end, &code, &me, &bytes(&mut x), &mut Box::new(Memory::NEW)).await);
        r.map(|p| p.replica)
    };
    assert_eq!(join(&mut d, 1, 0), Ok(3));
    assert_eq!(join(&mut d, 2, 2), Ok(2));
    assert_eq!(join(&mut d, 3, 2), Ok(4));
    assert_eq!(join(&mut d, 4, 255), Ok(5));
    assert_eq!(join(&mut d, 5, 0), Err(Error::Ended(Reason::TooMany)));
    assert_eq!(join(&mut d, 1, 3), Ok(3));
    let all = run(Partners::load(&mut d.store)).unwrap();
    assert_eq!(all.iter().count(), 4);
    // Sealed, and not in any list; after a restart they are still there.
    assert!(run(d.store.meta(PARTNERS_ID)).unwrap().private);
    assert!((0..).map_while(|i| d.store.nth(i)).all(|r| !r.record || r.id != PARTNERS_ID));
    let flash = d.store.into_flash();
    let key = all.iter().next().unwrap().key().to_vec();
    assert!(!flash.data.windows(32).any(|w| w == key));
    let mut arena = small();
    let mut d = Device::start(flash, arena.memory(), TestEnv::new());
    assert_eq!(run(Partners::load(&mut d.store)).unwrap().iter().count(), 4);
}

/// Opens a session and returns the raw link, for a partner that does as it likes.
async fn raw(end: End, key: &Key, m: &mut Memory, x: &mut Random) -> Link<End> {
    let mut link = nobody_yet(end, key, m, x).await;
    ask(&mut link, m, &Request::Start { want: Want::Sync, computer: ME.computer, replica: 0, name: ME.name }).await;
    link.receive(m).await.unwrap();
    link
}

/// The same before it has said what it wants.
async fn nobody_yet(end: End, key: &Key, m: &mut Memory, x: &mut Random) -> Link<End> {
    let mut link = Link::new(end);
    let mut first = [0; noise::HELLO];
    let begun = noise::begin(key, VERSION_NAME, &bytes(x), &mut first).unwrap();
    let (start, rest) = first.split_at(48);
    link.plain(link::Kind::Hello, &[&[VERSION], start].concat()).await.unwrap();
    assert_eq!(link.receive_plain(m, 0).await.unwrap().0, link::Kind::More);
    m.text()[..rest.len()].copy_from_slice(rest);
    link.plain_text(m, link::Kind::Rest, rest.len()).await.unwrap();
    let (_, answer) = link.receive_plain(m, noise::ANSWER).await.unwrap();
    let keys = begun.finish(&mut answer.try_into().unwrap()).unwrap();
    link.encrypt(keys.send, keys.receive);
    link
}

async fn ask(link: &mut Link<End>, m: &mut Memory, r: &Request<'_>) {
    let n = r.write(m.text()).unwrap();
    _ = link.send(m, n).await;
}

/// A partner whose computer was taken over: it may do what the owner agreed
/// to, and nothing else.
#[test]
fn not_more_than_agreed() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let ids = [0; 3].map(|_| run(d.store.add(class(false), &note("mine"), &mut d.env)).unwrap());
    let program = run(d.store.add(Class::new(Kind::PROGRAM), b"program", &mut d.env)).unwrap();
    let vault = run(d.store.add(Class::new(Kind(5)), b"password", &mut d.env)).unwrap();
    let key = paired(&mut d, &mut x).key;
    let text = note("theirs");
    let put = |id, kind| Record { id, change: 0, modified: 0, class: Class::new(kind), content: &text };
    let two = |ids: [u32; 2], d: &mut Device| -> Vec<u8> {
        ids.iter().flat_map(|id| [*id, run(d.store.meta(*id)).unwrap().change]).flat_map(u32::to_le_bytes).collect()
    };
    let gone = two([ids[0], ids[1]], &mut d);
    let secret = two([program, vault], &mut d);
    let mut agreed = Changes::default();
    agreed.kinds[4] = Count { new: 1, delete: 1, ..Count::default() };
    let new = 2 << 24 | 1;
    let bad: [&[Request]; 12] = [
        // Before the owner has agreed.
        &[Request::Put(put(new, Kind::NOTE))],
        &[Request::Delete(Ids(&gone[..8]))],
        // More, other kinds, a kind that was not ticked.
        &[Request::Propose(agreed), Request::Put(put(new, Kind::NOTE)), Request::Put(put(new + 1, Kind::NOTE))],
        &[Request::Propose(agreed), Request::Delete(Ids(&gone))],
        &[Request::Propose(agreed), Request::Put(put(new, Kind::TASK))],
        &[Request::Propose(agreed), Request::Put(put(new, Kind::PROGRAM))],
        &[Request::Propose(agreed), Request::Put(put(new, Kind(5)))],
        // The store's own records and the list of partners.
        &[Request::Propose(agreed), Request::Put(put(PARTNERS_ID, Kind::NOTE))],
        &[Request::Propose(agreed), Request::Put(put(PARTNERS_ID, Kind::SYSTEM))],
        &[Request::Propose(agreed), Request::Put(put(0, Kind::NOTE))],
        &[Request::Propose(agreed), Request::Put(put(category_id(Kind::NOTE, 1), Kind::NOTE))],
        &[Request::Start { want: Want::Pair, computer: [9; 16], replica: 0, name: ME.name }],
    ];
    for (i, requests) in bad.iter().enumerate() {
        let before = d.store.flash().data.clone();
        let (_, done) = session(&mut d, async |end| {
            let mut m = Box::new(Memory::NEW);
            let mut link = raw(end, &key, &mut m, &mut x).await;
            for r in *requests {
                ask(&mut link, &mut m, r).await;
                if link.receive(&mut m).await.is_err() {
                    return;
                }
            }
        });
        assert!(matches!(done, Err(Error::Ended(Reason::NotAllowed) | Error::Broken)), "{i}: {done:?}");
        for id in [program, vault, ids[2]] {
            assert!(run(d.store.read(id, &mut [0; 100])).is_ok());
        }
        assert_eq!(run(Partners::load(&mut d.store)).unwrap().iter().count(), 1);
        let same = before == d.store.flash().data.clone();
        assert!(same || matches!(i, 2 | 3), "{i}");
        run(d.store.delete(new, &mut d.env)).ok();
    }
    // Asked to delete a program or a password: nothing happens.
    let (_, done) = session(&mut d, async |end| {
        let mut m = Box::new(Memory::NEW);
        let mut link = raw(end, &key, &mut m, &mut x).await;
        ask(&mut link, &mut m, &Request::Propose(agreed)).await;
        link.receive(&mut m).await.unwrap();
        ask(&mut link, &mut m, &Request::Delete(Ids(&secret))).await;
        let n = link.receive(&mut m).await.unwrap();
        let Some(Reply::Deleted(d)) = Reply::read(&m.text()[..n]) else { panic!() };
        assert!(d.iter().all(|d| d.1 == 0));
        ask(&mut link, &mut m, &Request::Finish { seen: 0 }).await;
        link.receive(&mut m).await.unwrap();
    });
    assert_eq!(done, Ok(Done::Looked));
    assert!([program, vault].iter().all(|id| run(d.store.read(*id, &mut [0; 100])).is_ok()));
}

/// Bytes changed on the way, in either direction: the session ends, and
/// neither side takes anything from it.
#[test]
fn damage_on_the_way() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let text = note("mine");
    run(d.store.add(class(false), &text, &mut d.env)).unwrap();
    let key = paired(&mut d, &mut x).key;
    // Record a good session, then play the computer's part of it again.
    let cable = Cable::new(1 << 16).listen();
    let (us, them) = cable.ends();
    let mut m = Box::new(Memory::NEW);
    both(&cable, look(us, &key, &mut x), serve(them, &mut d, &mut m)).0.unwrap();
    let heard = cable.heard();
    let feed = |d: &mut Device, bytes: &[u8]| {
        session(d, async |mut end| {
            use embedded_io_async::{Read, Write};
            _ = end.write_all(bytes).await;
            while end.read(&mut [0; 64]).await.is_ok_and(|n| n > 0) {}
        })
        .1
    };
    d.patience = 50;
    for _ in 0..3 {
        assert!(feed(&mut d, &heard).is_err());
    }
    // Garbage, and garbage that starts like a frame.
    for i in 0..3000 {
        let mut b: Vec<u8> = (0..x.below(300)).map(|_| x.next() as u8).collect();
        if i % 2 == 0 {
            let len = x.below(80) as u8;
            let kind = 1 + x.below(7) as u8;
            b.splice(0..0, [0xf5, kind, len, 0, !(kind ^ len), 1]);
        }
        assert!(feed(&mut d, &b).is_err());
    }
}

/// So many turns of the other side.
async fn turns(mut n: u32) {
    core::future::poll_fn(|_| {
        n -= 1;
        if n == 0 { core::task::Poll::Ready(()) } else { core::task::Poll::Pending }
    })
    .await;
}

/// A request for nothing has no answer, and the device begins to wait anew.
/// `handsync` lives by that while its disk is slow, so it must stay so. One
/// that says nothing more is gone as before.
#[test]
fn a_computer_that_is_still_there() {
    let (mut arena, mut x) = (small(), Random(4));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    run(d.store.add(class(false), &note("mine"), &mut d.env)).unwrap();
    let key = paired(&mut d, &mut x).key;
    d.patience = 30;
    for says in [true, false] {
        let before = d.store.flash().steps;
        let (r, done) = session(&mut d, async |end| {
            let mut m = Box::new(Memory::NEW);
            let (mut c, _) = Client::open(end, &key, &ME, false, &bytes(&mut x), &mut m).await?;
            for _ in 0..5 {
                turns(20).await;
                if says {
                    c.still_here().await?;
                }
            }
            let mut n = 0;
            c.list(|_| n += 1).await?;
            // In the middle too, and several at once.
            c.still_here().await?;
            c.still_here().await?;
            assert_eq!(c.propose(&Changes::default()).await?, 0x1f);
            c.finish(0).await?;
            Ok::<_, Error>(n)
        });
        if says {
            assert_eq!((r, done), (Ok(1), Ok(Done::Looked)));
            assert_eq!(d.store.flash().steps, before);
        } else {
            assert_eq!((r, done), (Err(Error::Cut), Err(Error::Late)));
        }
    }
}

/// Everything a partner could send once the session is open: any bytes, and
/// real requests with damage.
#[test]
fn hostile_messages() {
    let (mut arena, mut x) = (small(), Random(4));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let id = run(d.store.add(class(false), &note("mine"), &mut d.env)).unwrap();
    let vault = run(d.store.add(Class::new(Kind(5)), b"password", &mut d.env)).unwrap();
    let key = paired(&mut d, &mut x).key;
    let agreed =
        Changes { kinds: [Count { new: 5, changed: 5, open: 1, delete: 5, get: 0 }; KINDS], ..Changes::default() };
    let text = note("theirs");
    let r = Record { id, change: 1, modified: 5, class: class(false), content: &text };
    let two = [id.to_le_bytes(), 1u32.to_le_bytes()].concat();
    let real =
        [Request::List, Request::Get(Ids(&two)), Request::Propose(agreed), Request::Put(r), Request::Delete(Ids(&two))];
    d.patience = 50;
    for _ in 0..1500 {
        let mut seed = Random(x.next() | 1);
        _ = session(&mut d, async |end| {
            let mut m = Box::new(Memory::NEW);
            let mut link = raw(end, &key, &mut m, &mut seed).await;
            ask(&mut link, &mut m, &Request::Propose(agreed)).await;
            _ = link.receive(&mut m).await;
            for _ in 0..4 {
                let n = real[seed.below(real.len())].write(m.text()).unwrap();
                let n = if seed.below(4) == 0 { seed.below(200) } else { n };
                for _ in 0..seed.below(4) {
                    let at = seed.below(n);
                    m.text()[at] = seed.next() as u8;
                }
                if link.send(&mut m, n).await.is_err() || link.receive(&mut m).await.is_err() {
                    return;
                }
            }
        });
        assert_eq!(run(d.store.read(vault, &mut [0; 100])).unwrap().1, b"password");
        // What it could write can be read.
        for r in (0..).map_while(|i| d.store.nth(i)).collect::<Vec<_>>() {
            if !r.deleted && r.kind == Kind::NOTE {
                let mut b = vec![0; MAX_CONTENT];
                Note::decode(run(d.store.read(r.id, &mut b)).unwrap().1).unwrap();
            }
        }
    }
    assert_eq!(run(Partners::load(&mut d.store)).unwrap().iter().count(), 1);
}

/// And everything a false device could send.
#[test]
fn hostile_device() {
    let mut x = Random(8);
    for _ in 0..20_000 {
        let b: Vec<u8> = (0..x.below(60)).map(|i| if i == 0 { x.below(13) as u8 } else { x.next() as u8 }).collect();
        if let Some(Reply::Entries(e)) = Reply::read(&b) {
            e.as_chunks::<{ message::ENTRY }>().0.iter().for_each(|e| _ = Entry::read(e));
        }
        _ = Request::read(&b);
    }
}

#[test]
fn names() {
    assert_eq!(Name::new(" work\u{202e}bench\n").as_str(), "workbench");
    assert_eq!(Name::new("\t").as_str(), "Computer");
    // Of music, shorthand and hieroglyphs: signs that nobody sees.
    let unseen = "\u{1d159}\u{1d173}\u{1d17a}\u{1bca0}\u{13430}\u{110bd}\u{2800}\u{e0041}";
    assert!(Name::new(&format!("de{unseen}sk")).is_like(&Name::new("Desk")));
    assert_eq!(Name::new(&"ä".repeat(40)).as_str(), "ä".repeat(16));
}

/// Text from a console before and between the frames is passed over.
#[test]
fn console_text_between_frames() {
    let cable = Cable::new(1 << 16);
    let (mut us, them) = cable.ends();
    let (r, _) = both(
        &cable,
        async {
            use embedded_io_async::Write;
            us.write_all("hand_ok ready äöü €\r\n".as_bytes()).await.unwrap();
            let mut link = Link::new(us);
            link.plain(link::Kind::No, &[3]).await
        },
        async {
            let mut link = Link::new(them);
            let mut m = Box::new(Memory::NEW);
            assert_eq!(link.receive_plain(&mut m, 64).await.err(), Some(Error::Ended(Reason::NotPairing)));
        },
    );
    assert_eq!(r, Ok(()));
}

/// Every kind of job on a thread with little stack; `--nocapture` prints what
/// the device has to keep for the session itself.
#[test]
fn little_stack() {
    let mut arena = small();
    let mut x = Random(1);
    let (mut memory, mut theirs) = (Box::new(Memory::NEW), Box::new(Memory::NEW));
    let (flash, key) = {
        let mut d = Device::start(formatted(60), arena.memory(), TestEnv::new());
        for i in 0..200 {
            run(d.store.add(class(i % 2 == 0), &note(&"text ".repeat(i)), &mut d.env)).unwrap();
        }
        let key = paired(&mut d, &mut x).key;
        (d.store.flash().clone(), key)
    };
    let mut arena = small();
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            let mut d = Device::start(flash, arena.memory(), TestEnv::new());
            let cable = Cable::new(1 << 16);
            let (us, them) = cable.ends();
            let pc = async {
                let (mut c, _) = Client::open(us, &key, &ME, false, &[8; RANDOM], &mut memory).await?;
                let mut ids = Vec::new();
                let end = c.list(|e| keep(&mut ids, e)).await?;
                c.get(&[ids[0].id, ids[199].id], |_, _| ()).await?;
                let mut all = Changes::default();
                all.kinds[4] = Count { new: 1, delete: 9, ..Count::default() };
                assert_eq!(c.propose(&all).await?, 0x1f);
                let text = vec![1; 30_000];
                let r = Record { id: 2 << 24 | 1, change: 0, modified: 0, class: class(true), content: &text };
                c.put(&r).await?;
                assert!(c.stored(r.id).await?.is_some());
                let gone: Vec<_> = ids[..9].iter().map(|e| (e.id, e.change)).collect();
                c.delete(&gone, |_, new| assert!(new.is_some())).await?;
                c.finish(end.change).await
            };
            let device = serve(them, &mut d, &mut theirs);
            println!("the future of `serve`: {} bytes", size_of_val(&device));
            let (r, done) = both(&cable, pc, device);
            assert_eq!((r, done), (Ok(()), Ok(Done::Synced { written: 1, deleted: 9 })));
        })
        .unwrap()
        .join()
        .unwrap();
}

/// On a PC, where frames are larger than on the device. The computer's side is
/// on it too, and its half of ML-KEM.
const STACK: usize = 112 << 10;

/// Pairs one more computer.
fn join(d: &mut Device, x: &mut Random, n: u8, name: &str) -> Key {
    let code = d.show_code();
    let me = New { computer: [n; 16], name: Name::new(name), replica: 0 };
    let (r, _) = session(d, async |end| pair(end, &code, &me, &bytes(x), &mut Box::new(Memory::NEW)).await);
    d.pairing = None;
    r.unwrap_or_else(|e| panic!("{e:?}")).key
}

/// Sends these after one yes to `agreed`, and returns the new counters.
fn send(
    d: &mut Device,
    key: &Key,
    x: &mut Random,
    restore: bool,
    agreed: Count,
    all: &[(u32, u32, Class, &str)],
) -> Result<Vec<Option<u32>>, Error> {
    let changes = Changes { kinds: [agreed; KINDS], ..Changes::default() };
    let (r, _) = session(d, async |end| {
        let mut m = Box::new(Memory::NEW);
        let (mut c, _) = Client::open(end, key, &ME, restore, &bytes(x), &mut m).await?;
        c.propose(&changes).await?;
        let mut answers = Vec::new();
        for (id, change, class, text) in all {
            let text = if class.kind == Kind::SYSTEM { text.as_bytes().to_vec() } else { note(text) };
            c.put(&Record { id: *id, change: *change, modified: 0, class: *class, content: &text }).await?;
            answers.push(c.stored(*id).await?);
        }
        c.finish(0).await?;
        Ok(answers)
    });
    r
}

/// New records only under numbers of the partner's own, none at the end of
/// a range, and afterwards the device still finds numbers for its own.
#[test]
fn numbers_of_new_records() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let key = paired(&mut d, &mut x).key;
    let one = Count { new: 1, ..Count::default() };
    let refused = Err(Error::Ended(Reason::NotAllowed));
    let mut put = |d: &mut Device, id, restore| send(d, &key, &mut x, restore, one, &[(id, 0, class(false), "new")]);
    for id in [0x01ff_fffe, 0x01ff_ffff, 0x0100_0005, 0x0300_0001, 0xff00_0001, 0x02ff_ffff, 0x02ff_0000, 0x00ff_ffff] {
        assert_eq!(put(&mut d, id, false), refused, "{id:x}");
    }
    for id in [0x01ff_fffe, 0x01ff_ffff, 0x02ff_ffff, 0xffff_ffff] {
        assert_eq!(put(&mut d, id, true), refused, "{id:x}");
    }
    for (id, restore) in [(0x0200_0001, false), (0x02fe_ffff, false), (0x0100_0105, true), (0x0700_0001, true)] {
        assert!(matches!(put(&mut d, id, restore), Ok(a) if a[0].is_some()), "{id:x}");
    }
    let id = run(d.store.add(class(false), &note("own"), &mut d.env)).unwrap();
    assert_eq!(id, 0x0100_0106);
}

/// It may call itself what it likes, the owner reads the name from the
/// pairing; and no two have one name.
#[test]
fn nobody_takes_the_name_of_another() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let first = join(&mut d, &mut x, 1, "Desk");
    let second = join(&mut d, &mut x, 2, "de\u{3164}s k");
    join(&mut d, &mut x, 3, &"desk".repeat(8));
    join(&mut d, &mut x, 4, &"desk".repeat(8));
    let names = |d: &mut Device| -> Vec<String> {
        run(Partners::load(&mut d.store)).unwrap().iter().map(|p| p.name.as_str().to_owned()).collect()
    };
    let want = ["Desk", "des k 2", &"desk".repeat(8), &format!("{} 2", &"desk".repeat(8)[..30])];
    assert_eq!(names(&mut d), want);
    let all = Changes { kinds: [Count { new: 1, ..Count::default() }; KINDS], ..Changes::default() };
    for (n, key, calls_itself) in [(2, &second, "Desk"), (1, &first, "Other")] {
        let me = New { computer: [n; 16], name: Name::new(calls_itself), replica: 0 };
        let (r, _) = session(&mut d, async |end| {
            let mut m = Box::new(Memory::NEW);
            let (mut c, _) = Client::open(end, key, &me, false, &bytes(&mut x), &mut m).await?;
            c.propose(&all).await?;
            c.finish(1).await
        });
        assert_eq!(r, Ok(()));
    }
    let asked: Vec<&str> = d.asked.iter().map(|a| &a.0[..]).collect();
    assert_eq!(asked, ["des k 2", "Desk"]);
    assert_eq!(names(&mut d), want);
    // Letters of another script look the same, the day of the pairing does not.
    let all = run(Partners::load(&mut d.store)).unwrap();
    let days: Vec<u32> = all.iter().map(|p| p.paired).collect();
    assert!(days.windows(2).all(|d| d[0] < d[1]) && days[0] > 1_700_000_000, "{days:?}");
}

/// New, changed, made public: none passes for another. And what is replaced
/// lies in the trash.
#[test]
fn each_sort_of_change_by_itself() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let ids = ["one", "two"].map(|t| run(d.store.add(class(t == "two"), &note(t), &mut d.env)).unwrap());
    run(d.store.set_category_name(1, "Work", &mut d.env)).unwrap();
    let key = paired(&mut d, &mut x).key;
    let refused = Err(Error::Ended(Reason::NotAllowed));
    let [new, changed, open] = [
        Count { new: 2, ..Count::default() },
        Count { changed: 2, ..Count::default() },
        Count { open: 2, changed: 2, ..Count::default() },
    ];
    let at = |d: &mut Device, id| run(d.store.meta(id)).unwrap().change;
    let (one, two) = (at(&mut d, ids[0]), at(&mut d, ids[1]));
    let mut put = |d: &mut Device, c, what: (u32, u32, Class, &str)| send(d, &key, &mut x, false, c, &[what]);
    // To empty a record is a change.
    assert_eq!(put(&mut d, new, (ids[0], one, class(false), "")), refused);
    assert_eq!(put(&mut d, changed, (2 << 24 | 1, 0, class(false), "new")), refused);
    assert_eq!(put(&mut d, changed, (ids[1], two, class(false), "two")), refused);
    assert_eq!(d.store.trash_size().records, 0);
    assert!(put(&mut d, changed, (ids[0], one, class(false), "")).unwrap()[0].is_some());
    assert!(put(&mut d, open, (ids[1], two, class(false), "two!")).unwrap()[0].is_some());
    assert!(d.asked.iter().all(|a| a.1));
    let mut kept = Vec::new();
    for l in (0..).map_while(|i| d.store.nth(i)).filter(|l| l.trashed).collect::<Vec<_>>() {
        assert!(l.private, "every copy is sealed");
        kept.push((!l.was_open, run(d.store.read_trash(l.id, &mut [0; 100])).unwrap().1.to_vec()));
    }
    kept.sort();
    assert_eq!(kept, [(false, note("one")), (true, note("two"))]);
    // A name of a category has no place in the trash.
    let name = category_id(Kind::NOTE, 1);
    let system = Class::new(Kind::SYSTEM);
    assert!(put(&mut d, new, (name, 0, system, "Home")).unwrap()[0].is_some());
    assert_eq!(d.store.trash_size().records, 2);

    // No room for old versions: the owner is told, and nothing leaves the trash.
    while d.store.fits(Room { bytes: 3000, ..Room::default() }).is_ok() {
        run(d.store.add(class(false), &note(&"x".repeat(900)), &mut d.env)).unwrap();
    }
    let changes =
        Changes { kinds: [changed; KINDS], old: Room { bytes: 9000, ..Room::default() }, ..Changes::default() };
    let over = at(&mut d, ids[0]);
    let (r, _) = session(&mut d, async |end| {
        let mut m = Box::new(Memory::NEW);
        let (mut c, _) = Client::open(end, &key, &ME, false, &[1; RANDOM], &mut m).await?;
        c.propose(&changes).await?;
        let text = note("short");
        c.put(&Record { id: ids[0], change: over, modified: 0, class: class(false), content: &text }).await?;
        c.stored(ids[0]).await
    });
    assert!(matches!(r, Ok(Some(_))) && !d.asked.last().unwrap().1);
    assert_eq!((d.store.trash_size().records, d.store.dropped()), (2, 0));
}

/// Numbers from outside at the ends of their range.
#[test]
fn extreme_numbers() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let id = run(d.store.add(class(false), &note("mine"), &mut d.env)).unwrap();
    let key = paired(&mut d, &mut x).key;
    const M: u32 = u32::MAX;
    let most = Room { bytes: M, records: M, names: M };
    for room in [most, Room::default()] {
        let changes =
            Changes { kinds: [Count { new: M, changed: M, open: M, delete: M, get: M }; KINDS], room, old: most };
        let over = run(d.store.meta(id)).unwrap().change;
        let (r, done) = session(&mut d, async |end| {
            let mut m = Box::new(Memory::NEW);
            let (mut c, _) = Client::open(end, &key, &ME, false, &bytes(&mut x), &mut m).await?;
            if room == most {
                return c.propose(&changes).await.map(|_| ());
            }
            c.propose(&changes).await?;
            for id in [0, 1, M, M - 1] {
                c.delete(&[(id, M)], |_, r| assert_eq!(r, None)).await?;
                c.get(&[id], |_, r| assert!(r.is_none())).await?;
            }
            let text = note("theirs");
            c.put(&Record { id, change: over, modified: M, class: class(false), content: &text }).await?;
            assert!(c.stored(id).await?.is_some());
            c.finish(M).await
        });
        if room == most {
            assert!(matches!(r, Err(Error::Full { trash: 0, .. })), "{r:?}");
        } else {
            assert_eq!((r, done), (Ok(()), Ok(Done::Synced { written: 1, deleted: 0 })));
        }
    }
    let p = run(Partners::load(&mut d.store)).unwrap().iter().next().unwrap().seen;
    assert!(p <= d.store.change());
}

/// The owner removes a computer on the device while its session is open, or
/// while another one is being paired.
#[test]
fn removed_means_removed() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    for i in 0..5 {
        run(d.store.add(class(false), &note(&i.to_string()), &mut d.env)).unwrap();
    }
    let count = |d: &mut Device| run(Partners::load(&mut d.store)).unwrap().iter().count();
    let key = paired(&mut d, &mut x).key;
    d.meanwhile = Some((2, |s, env| assert!(run(Partners::remove(s, &ME.computer, env)).unwrap())));
    let (r, done) = session(&mut d, async |end| look(end, &key, &mut x).await);
    assert_eq!((r, done), (Err(Error::Ended(Reason::Unknown)), Err(Error::Ended(Reason::Unknown))));

    join(&mut d, &mut x, 1, "one");
    join(&mut d, &mut x, 3, "three");
    d.meanwhile = Some((0, |s, env| assert!(run(Partners::remove(s, &[1; 16], env)).unwrap())));
    join(&mut d, &mut x, 2, "two");
    assert_eq!(count(&mut d), 2);
}

/// Deleting only names of categories is a change too.
#[test]
fn deleted_names_are_counted() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    run(d.store.set_category_name_of(Kind::NOTE, 3, "Home", &mut d.env)).unwrap();
    let id = category_id(Kind::NOTE, 3);
    let over = run(d.store.meta(id)).unwrap().change;
    let key = paired(&mut d, &mut x).key;
    let all = Changes { kinds: [Count { delete: 1, ..Count::default() }; KINDS], ..Changes::default() };
    let (r, done) = session(&mut d, async |end| {
        let mut m = Box::new(Memory::NEW);
        let (mut c, _) = Client::open(end, &key, &ME, false, &bytes(&mut x), &mut m).await?;
        c.propose(&all).await?;
        c.delete(&[(id, over)], |_, r| assert!(r.is_some())).await?;
        c.finish(0).await
    });
    assert_eq!((r, done), (Ok(()), Ok(Done::Synced { written: 0, deleted: 1 })));
}

/// The owner's yes does not hold for ever, nor for any number of questions.
#[test]
fn a_session_has_an_end() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    run(d.store.add(class(false), &note("mine"), &mut d.env)).unwrap();
    let key = paired(&mut d, &mut x).key;
    let too_long = Err(Error::Ended(Reason::TooLong));
    let mut long = |d: &mut Device, what: u32| {
        let (r, done) = session(d, async |end| {
            let mut m = Box::new(Memory::NEW);
            let (mut c, _) = Client::open(end, &key, &ME, false, &bytes(&mut x), &mut m).await?;
            let all = Changes { kinds: [Count { new: 1, ..Count::default() }; KINDS], ..Changes::default() };
            for _ in 0..3000 {
                match what {
                    0 => _ = c.list(|_| ()).await?,
                    1 => _ = c.propose(&all).await?,
                    _ => c.get(&[1; 64], |_, _| ()).await?,
                }
            }
            c.finish(0).await
        });
        assert_eq!(r.map_err(|_| ()), done.map(|_| ()).map_err(|_| ()));
        done.map(|_| ())
    };
    for what in 0..3 {
        assert_eq!(long(&mut d, what), too_long, "{what}");
    }
    assert!(d.shown.len() <= 8);
    // Three requests a minute.
    d.tick = 20;
    assert_eq!(long(&mut d, 2), too_long);
    assert!(d.clock < 2 * 60 * 60, "{}", d.clock);
}

/// A device that never ends its list, with messages that hold nothing; and one
/// that begins anew. `anew`: after so many messages, and how often.
#[test]
fn a_list_without_an_end() {
    let (key, mut x) = (Key::new([3; 32]), Random(1));
    // Of 200 lines each: as many as a device can have.
    let whole = (1 << 16) / 200;
    for (lines, anew, want) in [
        (0, (0, 0), Err(Error::Broken)),
        (200, (0, 0), Err(Error::Broken)),
        (200, (whole, 8), Ok(9)),
        (200, (whole, 9), Err(Error::Ended(Reason::Busy))),
        (0, (0, 100_000), Err(Error::Ended(Reason::Busy))),
    ] {
        let cable = Cable::new(1 << 16);
        let (us, them) = cable.ends();
        let mut n = 0u32;
        let pc = async {
            let mut m = Box::new(Memory::NEW);
            let (mut c, _) = Client::open(us, &key, &ME, false, &bytes(&mut x), &mut m).await?;
            let end = c.list(|e| n = e.map_or(0, |_| n + 1)).await?;
            // Only what came after the last beginning, and with it no line of before.
            assert_eq!(n as usize, if anew.0 > 0 { anew.0 * lines } else { 0 });
            Ok(end)
        };
        let device = async {
            let (mut link, mut m) = (Link::new(them), Box::new(Memory::NEW));
            let mut first = link.receive_plain(&mut m, 64).await.unwrap().1[1..].to_vec();
            link.plain(link::Kind::More, &[]).await.unwrap();
            first.extend(link.receive_plain(&mut m, noise::HELLO).await.unwrap().1);
            let (mut first, mut back) = (first.try_into().unwrap(), [0; noise::ANSWER]);
            let heard = noise::hear(&key, VERSION_NAME, &mut first).unwrap();
            let sealed = noise::sealed(&mut back).unwrap();
            let shared = encapsulate(noise::public(&first).unwrap(), &[7; 32], sealed).unwrap();
            let keys = heard.answer(&[7; 32], &shared, &mut back).unwrap();
            m.text()[..back.len()].copy_from_slice(&back);
            link.plain_text(&mut m, link::Kind::Answer, back.len()).await.unwrap();
            link.encrypt(keys.send, keys.receive);
            link.receive(&mut m).await.unwrap();
            let zone = hand_pim::zone::ZoneRule::UTC;
            let started = Reply::Started(Started { private: true, replica: 2, zone }).write(m.text()).unwrap();
            link.send(&mut m, started).await.unwrap();
            link.receive(&mut m).await.unwrap();
            let entries = vec![1; lines * message::ENTRY];
            if anew.1 > 0 {
                for i in 0..=anew.1 {
                    let begin = (i > 0).then_some(Reply::Anew);
                    let all = (0..anew.0).map(|_| Reply::Entries(&entries));
                    let end = (i == anew.1).then_some(Reply::Listed { left_out: false, change: 9 });
                    for r in begin.into_iter().chain(all).chain(end) {
                        let len = r.write(m.text()).unwrap();
                        if link.send(&mut m, len).await.is_err() {
                            return;
                        }
                    }
                }
                return;
            }
            for _ in 0..1_000_000 {
                let len = Reply::Entries(&entries).write(m.text()).unwrap();
                if link.send(&mut m, len).await.is_err() {
                    return;
                }
            }
            panic!("the computer has read all of it");
        };
        let r = both(&cable, pc, device).0;
        assert_eq!(r.map(|l| l.change), want, "{lines} {anew:?}");
        let times = if anew.0 > 0 { 9 } else { 1 };
        assert!(n as usize <= times * Client::<End>::MOST);
    }
}

/// Nothing stays in the buffer: not while the device waits for the next
/// request, and not when the session is dropped.
#[test]
fn nothing_stays_in_memory() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let id = run(d.store.add(class(false), &note(&"secret ".repeat(3000)), &mut d.env)).unwrap();
    let key = paired(&mut d, &mut x).key;
    let cable = Cable::new(1 << 16);
    let (us, them) = cable.ends();
    let (mut ours, mut theirs) = (Box::new(Memory::NEW), Box::new(Memory::NEW));
    {
        let mut pc = core::pin::pin!(async {
            let (mut c, _) = Client::open(us, &key, &ME, false, &[1; RANDOM], &mut ours).await.unwrap();
            c.get(&[id], |_, r| assert!(r.is_some())).await.unwrap();
            core::future::pending::<()>().await
        });
        let mut device = core::pin::pin!(serve(them, &mut d, &mut theirs));
        let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
        for _ in 0..1000 {
            assert!(pc.as_mut().poll(&mut cx).is_pending() && device.as_mut().poll(&mut cx).is_pending());
        }
    }
    assert!(theirs.bytes.iter().all(|b| *b == 0));
    // Dropped at any point, also in the middle of an answer.
    let mut dropped = 0;
    for steps in (0..3000).step_by(50) {
        let cable = Cable::new(20);
        let (us, them) = cable.ends();
        let mut pc = Box::pin(async {
            let (mut c, _) = Client::open(us, &key, &ME, false, &[1; RANDOM], &mut ours).await?;
            c.get(&[id], |_, _| {}).await
        });
        let mut device = Box::pin(serve(them, &mut d, &mut theirs));
        let mut cx = core::task::Context::from_waker(core::task::Waker::noop());
        let mut goes_on = || pc.as_mut().poll(&mut cx).is_pending() && device.as_mut().poll(&mut cx).is_pending();
        dropped += usize::from((0..steps).all(|_| goes_on()));
        drop(device);
        assert!(theirs.bytes.iter().all(|b| *b == 0), "{steps}");
    }
    assert!(dropped > 10, "{dropped}");

    let cable = Cable::new(1 << 16);
    let (us, _them) = cable.ends();
    let (mut link, mut m) = (Link::new(us), Box::new(Memory::NEW));
    link.encrypt(noise::Cipher::test(1), noise::Cipher::test(2));
    m.text()[..500].fill(7);
    run(link.send(&mut m, 500)).unwrap();
    m.text()[..300].fill(9);
    {
        let mut wait = core::pin::pin!(link.receive(&mut m));
        assert!(wait.as_mut().poll(&mut core::task::Context::from_waker(core::task::Waker::noop())).is_pending());
    }
    assert!(m.bytes.iter().all(|b| *b == 0));
}

/// While the list is on its way, a long note gets shorter, and the last
/// records take the places of its parts. None may be missing: the computer
/// would take it for deleted.
#[test]
fn a_list_while_records_change_places() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(64), arena.memory(), TestEnv::new());
    let mut ids = vec![run(d.store.add(class(false), &note(&"long ".repeat(4000)), &mut d.env)).unwrap()];
    let key = paired(&mut d, &mut x).key;
    ids.extend((0..60).map(|i| run(d.store.add(class(false), &note(&i.to_string()), &mut d.env)).unwrap()));
    for jobs in 1..5 {
        run(d.store.put(ids[0], class(false), &note(&"long ".repeat(4000)), &mut d.env)).unwrap();
        d.meanwhile = Some((jobs, |s, env| {
            let first = (0..).map_while(|i| s.nth(i)).filter(|e| e.record).map(|e| e.id).min().unwrap();
            run(s.put(first, class(false), &note("short"), env)).unwrap();
        }));
        let (r, _) = session(&mut d, async |end| look(end, &key, &mut x).await);
        let mut there: Vec<u32> = r.unwrap().1.iter().map(|e| e.id).collect();
        there.sort_unstable();
        there.dedup();
        assert_eq!(there, ids, "{jobs}");
    }
}

/// What was private and lies in the trash does not come back open without a
/// word, and the computer can see that it was.
#[test]
fn from_the_trash_into_the_open() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let ids = [0, 1, 2].map(|i| run(d.store.add(class(i > 0), &note("mine"), &mut d.env)).unwrap());
    run(d.store.trash(ids[0], &[], &mut d.env)).unwrap();
    run(d.store.trash(ids[1], &[], &mut d.env)).unwrap();
    run(d.store.delete(ids[2], &mut d.env)).unwrap();
    let key = paired(&mut d, &mut x).key;
    let (r, _) = session(&mut d, async |end| look(end, &key, &mut x).await);
    assert_eq!(
        r.unwrap().1.iter().map(|e| (e.deleted, e.private)).collect::<Vec<_>>(),
        [(true, false), (true, true), (true, true)]
    );
    let new = Count { new: 1, ..Count::default() };
    for (i, id) in ids.into_iter().enumerate() {
        let over = run(d.store.meta(id)).unwrap().change;
        let mut put =
            |d: &mut Device, c, private| send(d, &key, &mut x, false, c, &[(id, over, class(private), "back")]);
        if i > 0 {
            assert_eq!(put(&mut d, new, false), Err(Error::Ended(Reason::NotAllowed)), "{i}");
        }
        let r = if i == 1 { put(&mut d, new, true) } else { put(&mut d, Count { open: 1, ..new }, false) };
        assert!(r.unwrap()[0].is_some(), "{i}");
    }
}

/// Old versions of what is public are sealed, but they are no secret: the owner
/// does not hear that something was held back, and a backup can be put back.
#[test]
fn old_versions_are_not_held_back() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let id = run(d.store.add(class(false), &note("mine"), &mut d.env)).unwrap();
    let key = paired(&mut d, &mut x).key;
    d.consent = Consent::WithoutPrivate;
    let over = run(d.store.meta(id)).unwrap().change;
    let one = Count { changed: 1, ..Count::default() };
    let r = send(&mut d, &key, &mut x, false, one, &[(id, over, class(false), "yours")]).unwrap();
    assert!(r[0].is_some());
    let copy = (0..).map_while(|i| d.store.nth(i)).find(|e| e.trashed).unwrap();
    assert!(copy.private && copy.was_open);
    let mut look_at = |d: &mut Device| session(d, async |end| look(end, &key, &mut x).await).0.unwrap();
    let (listed, all, _) = look_at(&mut d);
    assert!(!listed.left_out);
    let line = all.iter().find(|e| e.id == copy.id).unwrap();
    assert_eq!((line.deleted, line.private), (true, false));
    run(d.store.delete(copy.id, &mut d.env)).unwrap();
    let (listed, all, _) = look_at(&mut d);
    assert!(!listed.left_out && all.iter().any(|e| e.id == copy.id && !e.private));
    let one = Count { new: 1, ..Count::default() };
    let all = [(0x0100_0105, 0, class(false), "a")];
    assert!(send(&mut d, &key, &mut x, true, one, &all).unwrap()[0].is_some());
}

/// The owner makes something private after saying yes. From then on, numbers
/// of the device's own range tell nothing.
#[test]
fn closed_while_a_backup_is_put_back() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    run(d.store.add(class(false), &note("mine"), &mut d.env)).unwrap();
    let key = paired(&mut d, &mut x).key;
    d.consent = Consent::WithoutPrivate;
    let one = Count { new: 2, ..Count::default() };
    // Load, Room, and then the first of two.
    d.meanwhile = Some((2, |s, env| {
        let id = (0..).map_while(|i| s.nth(i)).find(|e| e.record && e.kind == Kind::NOTE).unwrap().id;
        run(s.put(id, class(true), &note("mine"), env)).unwrap();
    }));
    let all = [(0x0100_0105, 0, class(false), "a"), (0x0100_0106, 0, class(false), "b")];
    let r = send(&mut d, &key, &mut x, true, one, &all).unwrap();
    assert!(r[0].is_some() && r[1].is_none(), "{r:?}");
}

/// The device knows what was done, also if the cable is pulled then.
#[test]
fn the_device_counts_what_was_done() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let gone = run(d.store.add(class(false), &note("mine"), &mut d.env)).unwrap();
    let key = paired(&mut d, &mut x).key;
    assert_eq!(d.changed, (0, 0));
    let over = run(d.store.meta(gone)).unwrap().change;
    let all = Changes { kinds: [Count { new: 2, delete: 1, ..Count::default() }; KINDS], ..Changes::default() };
    let (_, done) = session(&mut d, async |end| {
        let mut m = Box::new(Memory::NEW);
        let (mut c, _) = Client::open(end, &key, &ME, false, &bytes(&mut x), &mut m).await?;
        c.propose(&all).await?;
        for id in [0x0200_0001, 0x0200_0002] {
            let text = note("new");
            c.put(&Record { id, change: 0, modified: 0, class: class(false), content: &text }).await?;
            c.stored(id).await?;
        }
        // Another version by now: nothing is done and nothing counts.
        c.delete(&[(gone, over + 100)], |_, _| {}).await?;
        c.delete(&[(gone, over)], |_, _| {}).await
    });
    assert_eq!((done, d.changed), (Err(Error::Cut), (2, 1)));
    // For the answer "no room": what the trash holds.
    let most = Changes { room: Room { bytes: u32::MAX, ..Room::default() }, ..all };
    let (r, _) = session(&mut d, async |end| {
        let mut m = Box::new(Memory::NEW);
        let (mut c, _) = Client::open(end, &key, &ME, false, &bytes(&mut x), &mut m).await?;
        c.propose(&most).await
    });
    assert!(matches!(r, Err(Error::Full { trash: 1.., .. })), "{r:?}");
}

/// A computer with an older or newer version hears why it is turned away, both
/// when it pairs and when it is a partner already.
#[test]
fn another_version_is_told() {
    let mut arena = small();
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    for kind in [link::Kind::Hello, link::Kind::Pair] {
        for version in [VERSION - 1, VERSION + 1] {
            _ = d.show_code();
            let (r, done) = session(&mut d, async |end| {
                let (mut link, mut m) = (Link::new(end), Box::new(Memory::NEW));
                link.plain(kind, &[version; 49]).await?;
                link.receive_plain(&mut m, 64).await.map(|_| ())
            });
            assert_eq!((r, done), (Err(Error::Ended(Reason::Version)), Err(Error::Ended(Reason::Version))));
        }
    }
}

/// A device from before version 3, which took no first message but one of 49
/// bytes, and otherwise fell silent.
#[test]
fn an_older_device_is_told_apart() {
    let old = async |end: End| {
        let (mut link, mut m) = (Link::new(end), Box::new(Memory::NEW));
        let (_, body) = link.receive_plain(&mut m, 64).await?;
        assert_eq!((body.len(), body[0]), (49, 3));
        link.plain(link::Kind::No, &[Reason::Version as u8]).await
    };
    for pairs in [true, false] {
        let cable = Cable::new(1 << 16);
        let (us, them) = cable.ends();
        let mut m = Box::new(Memory::NEW);
        let pc = async {
            if pairs {
                pair(us, "123456", &ME, &[7; 176], &mut m).await.err()
            } else {
                Client::open(us, &Key::new([1; 32]), &ME, false, &[7; RANDOM], &mut m).await.err()
            }
        };
        assert_eq!(both(&cable, pc, old(them)), (Some(Error::Ended(Reason::Version)), Ok(())));
    }
}

/// Partners from before version 3 are none any more, and in nobody's way.
#[test]
fn partners_of_the_version_before() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let mine = run(d.store.add(class(false), &note("mine"), &mut d.env)).unwrap();
    // As version 2 wrote one: form, computer, key, number, three times, name.
    let old = [&[2][..], &ME.computer, &[5; 32], &[2], &[0; 12], &[4], b"desk"].concat();
    let private = Class { private: true, ..Class::new(Kind::SYSTEM) };
    run(d.store.put(PARTNERS_ID, private, &old, &mut d.env)).unwrap();
    assert_eq!(run(Partners::load(&mut d.store)).unwrap().iter().count(), 0);
    let (r, _) = session(&mut d, async |end| look(end, &Key::new([5; 32]), &mut x).await);
    assert_eq!(r, Err(Error::Ended(Reason::Unknown)));
    // The same computer pairs again and gets its number back.
    let me = New { replica: 2, ..ME };
    let code = d.show_code();
    let (new, _) = session(&mut d, async |end| pair(end, &code, &me, &bytes(&mut x), &mut Box::new(Memory::NEW)).await);
    let new = new.unwrap();
    assert_eq!(new.replica, 2);
    let (r, _) = session(&mut d, async |end| look(end, &new.key, &mut x).await);
    assert_eq!(r.unwrap().1.len(), 1);
    assert_eq!(run(d.store.read(mine, &mut [0; 100])).unwrap().1, note("mine"));
}

/// Somebody between the two changes one bit, at any place of the messages of
/// ML-KEM or elsewhere: nobody becomes a partner.
#[test]
fn nobody_changes_the_pairing_on_its_way() {
    let mut arena = small();
    let mut d = Device::start(formatted(60), arena.memory(), TestEnv::new());
    d.patience = 50;
    let attempt = |d: &mut Device, cable: Cable| {
        let code = d.show_code();
        let (us, them) = cable.ends();
        let (mut a, mut b) = (Box::new(Memory::NEW), Box::new(Memory::NEW));
        let pc = pair(us, &code, &ME, &[7; 176], &mut a);
        let (r, done) = both(&cable, pc, serve(them, d, &mut b));
        (r.map(|p| p.key), done, cable.sent())
    };
    let (r, done, [to, from]) = attempt(&mut d, Cable::new(1 << 16));
    assert!(r.is_ok() && done.is_ok());
    // What the partners keep is not what the digits gave: that was of use once.
    let kept = run(Partners::load(&mut d.store)).unwrap().iter().next().unwrap().key().clone();
    assert_eq!(kept, r.unwrap());
    run(Partners::remove(&mut d.store, &ME.computer, &mut d.env)).unwrap();
    assert!(to > noise::HELLO && from > noise::ANSWER);
    // The very last message, that it is done, comes when it is.
    let last = from - 5 - 16 - 10;
    for (way, at) in (0..to).step_by(7).map(|i| (0, i)).chain((0..last).step_by(7).map(|i| (1, i))) {
        let (r, _, _) = attempt(&mut d, Cable::new(1 << 16).spoil(way, at));
        assert!(r.is_err(), "{way} {at}");
        let all = run(Partners::load(&mut d.store)).unwrap();
        if all.iter().count() > 0 {
            // Only what the device said at the end was spoiled.
            assert!(way == 1 && at > noise::ANSWER, "{way} {at}");
            run(Partners::remove(&mut d.store, &ME.computer, &mut d.env)).unwrap();
        }
    }
}

/// Without the thread that seals the secret there is no session, and both sides
/// hear so.
#[test]
fn nobody_seals_the_secret() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let key = paired(&mut d, &mut x).key;
    d.no_thread = true;
    let (r, done) = session(&mut d, async |end| look(end, &key, &mut x).await);
    assert_eq!((r, done), (Err(Error::Ended(Reason::Busy)), Err(Error::Ended(Reason::Busy))));
    d.no_thread = false;
    assert!(session(&mut d, async |end| look(end, &key, &mut x).await).0.is_ok());
}

/// Two sessions with the same key say nothing twice, and neither does the key
/// that was kept appear anywhere.
#[test]
fn each_session_has_keys_of_its_own() {
    let (mut arena, mut x) = (small(), Random(1));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let key = paired(&mut d, &mut x).key;
    let mut heard = [(); 2].map(|()| {
        let cable = Cable::new(1 << 16).listen();
        let (us, them) = cable.ends();
        let mut m = Box::new(Memory::NEW);
        both(&cable, look(us, &key, &mut x), serve(them, &mut d, &mut m)).0.unwrap();
        cable.heard()
    });
    let [a, b] = &mut heard;
    assert!(a.windows(16).all(|w| !key.windows(16).any(|k| k == w)));
    let seen: std::collections::HashSet<_> = a.windows(12).collect();
    // The fixed text around them is shorter.
    assert!(b.windows(12).all(|w| !seen.contains(w)));
}
