//! Both sides against each other, and against sides that do not behave.

use crate::flash::{Random, TestEnv};
use crate::link::Link;
use crate::message::{Ids, Reply, Request};
use crate::testing::*;
use crate::*;
use hand_pim::record::{Kind, Note};
use hand_pim::store::{Class, MAX_CONTENT, PARTNERS_ID, category_id};
use hand_pim::sync::Digest;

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

/// A session that lists, fetches everything and says what it got.
async fn look(end: End, key: &Key, x: &mut Random) -> Result<(Listed, Vec<Entry>, Vec<Vec<u8>>), Error> {
    let mut m = Box::new(Memory::NEW);
    let (mut c, started) = Client::open(end, key, &ME, false, &bytes(x), &mut m).await?;
    assert_eq!(started.replica, 2);
    let mut entries = Vec::new();
    let listed = c.list(|e| entries.push(e)).await?;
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
        assert!(m.0.iter().all(|b| *b == 0));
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

        // Asked for by number, changed or deleted: as if it had never been there.
        let id = hidden[0];
        let change = run(d.store.meta(id)).unwrap().change;
        let (r, _) = session(&mut d, async |end| {
            let mut m = Box::new(Memory::NEW);
            let (mut c, _) = Client::open(end, &key, &ME, false, &bytes(&mut x), &mut m).await?;
            c.get(&[id, 77 << 24], |_, r| assert!(r.is_none())).await?;
            let mut all = Changes::default();
            all.kinds[4] = Count { put: 9, delete: 9, get: 0 };
            c.propose(&all).await?;
            let mut answers = Vec::new();
            for change in [change, 0, u32::MAX] {
                c.delete(&[(id, change)], |_, r| answers.push(r)).await?;
            }
            for change in [change, 0] {
                let text = note("mine");
                c.put(&Record { id, change, modified: 0, class: class(false), content: &text }).await?;
                answers.push(c.stored(id).await?);
            }
            c.finish(0).await?;
            Ok::<_, Error>(answers)
        });
        assert_eq!(r, Ok(vec![None; 5]));
        assert_eq!(run(d.store.read(id, &mut [0; 100])).unwrap().1, note("hidden"));
        heard.push(listed.left_out);
    }
    assert_eq!(heard, [true; 2]);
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
    let (r, _) = both(&cable, pair(us, &code, &ME, &[7; 112], &mut a), serve(them, &mut d, &mut b));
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
    let mut link = Link::new(end);
    let (begun, first) = noise::begin(key, VERSION_NAME, &bytes(x)).unwrap();
    let mut body = vec![VERSION];
    body.extend(first);
    link.plain(link::Kind::Hello, &body).await.unwrap();
    let (_, answer) = link.receive_plain(m).await.unwrap();
    let (send, receive) = begun.finish(answer.try_into().unwrap()).unwrap();
    link.encrypt(send, receive);
    ask(&mut link, m, &Request::Start { want: Want::Sync, computer: ME.computer, replica: 0, name: ME.name }).await;
    link.receive(m).await.unwrap();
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
    agreed.kinds[4] = Count { put: 1, delete: 1, get: 0 };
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

/// Everything a partner could send once the session is open: any bytes, and
/// real requests with damage.
#[test]
fn hostile_messages() {
    let (mut arena, mut x) = (small(), Random(4));
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let id = run(d.store.add(class(false), &note("mine"), &mut d.env)).unwrap();
    let vault = run(d.store.add(Class::new(Kind(5)), b"password", &mut d.env)).unwrap();
    let key = paired(&mut d, &mut x).key;
    let agreed = Changes { kinds: [Count { put: 5, delete: 5, get: 0 }; KINDS], ..Changes::default() };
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
            assert_eq!(link.receive_plain(&mut m).await.err(), Some(Error::Ended(Reason::NotPairing)));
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
                let (mut c, _) = Client::open(us, &key, &ME, false, &[8; 32], &mut memory).await?;
                let mut ids = Vec::new();
                let end = c.list(|e| ids.push(e)).await?;
                c.get(&[ids[0].id, ids[199].id], |_, _| ()).await?;
                let mut all = Changes::default();
                all.kinds[4] = Count { put: 1, delete: 9, get: 0 };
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
            assert_eq!((r, done), (Ok(0), Ok(Done::Synced { written: 1, deleted: 9, dropped: 0 })));
        })
        .unwrap()
        .join()
        .unwrap();
}

/// On a PC, where frames are larger than on the device.
const STACK: usize = 96 << 10;
