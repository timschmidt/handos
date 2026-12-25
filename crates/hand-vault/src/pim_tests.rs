//! Vault entries as records of the real store.

use crate::Error;
use crate::entry::{Entry, Field, Head, HeadBuffer, Kind, List, RECORD_KIND, Role, Row, open_head};
use crate::kdf::Cost;
use crate::keys::Keys;
use crate::lock::{Lock, NewCode, Style};
use crate::testing::{Flash, Shared, TestRandom, run};
use argon2::Block;
use hand_pim::record::Kind as RecordKind;
use hand_pim::store::{Arena, BODY, Class, Env, MAX_CONTENT, Store};
use hand_pim::text::Query;

struct TestEnv(TestRandom);

impl Env for TestEnv {
    fn now(&mut self) -> u32 {
        1_798_000_000
    }
    fn random(&mut self, out: &mut [u8]) {
        crate::Random::fill(&mut self.0, out).unwrap();
    }
}

#[test]
fn in_the_store() {
    let mut random = TestRandom::new();
    let mut keys = Keys::new();
    let mut memory = vec![Block::new(); 8];
    let mut code = NewCode::new(Style::Pin, Cost { kib: 8, passes: 1 }, &mut random).unwrap();
    code.derive(b"2580", b"", &mut memory).unwrap();
    let mut lock = run(Lock::create(Flash::new(4), &mut code, &mut random, 0, &mut keys)).unwrap();

    let mut arena = Box::new(Arena::<400, 512, 32, 4000>::new());
    let mut env = TestEnv(TestRandom::new());
    let mut flash = Shared::new(Flash::new(32));
    run(Store::format(&mut flash, arena.memory().work)).unwrap();
    let (mut store, _) = run(Store::mount(flash.clone(), arena.memory(), 1)).unwrap();
    run(store.unlock(keys.records().unwrap(), &mut env)).unwrap();

    // Not marked private: the store neither needs a key nor gives one away.
    let class = Class::new(RecordKind(RECORD_KIND));
    let (mut buf, mut out) = (vec![0; MAX_CONTENT], vec![0; MAX_CONTENT]);
    let long = "x".repeat(9000);
    let mut ids = vec![];
    for i in 0..60 {
        let title = format!("Entry {i} quokka");
        let kind = if i % 3 == 0 { Kind::SSH_KEY } else { Kind::LOGIN };
        let mut e = Entry::new(&mut buf, &Head::new(kind, &title, "wombat")).unwrap();
        e.push(&Field::new(Role::PASSWORD, &format!("numbat {i}"))).unwrap();
        if i % 20 == 0 {
            e.push(&Field::new(Role::NOTES, &long)).unwrap();
        }
        let sealed = e.seal(&keys, &mut out, &mut random).unwrap();
        ids.push(run(store.add(class, sealed, &mut env)).unwrap());
    }

    keys.lock();
    store.lock();
    let mut first = [0; BODY];
    let (_, bytes, _) = run(store.peek(ids[0], &mut first)).unwrap();
    assert_eq!(open_head(&keys, bytes, &mut HeadBuffer::new()).err(), Some(Error::Locked));

    let mut a = run(lock.begin(1)).unwrap();
    a.derive(b"2580", b"", &mut memory).unwrap();
    run(lock.unlock(&mut a, 1, &mut keys)).unwrap();
    // The same key for private records as before: the store checks it.
    run(store.unlock(keys.records().unwrap(), &mut env)).unwrap();
    let mut rows: Vec<Row> = (0..100).map(|_| Row::EMPTY).collect();
    let mut list = List::new(&mut rows);
    for id in &ids {
        // One read per entry, long or not.
        let (_, bytes, _) = run(store.peek(*id, &mut first)).unwrap();
        let mut b = HeadBuffer::new();
        list.put(*id, &open_head(&keys, bytes, &mut b).unwrap()).unwrap();
    }
    list.sort();
    let query = Query::new("40 quok");
    let hits: Vec<_> = list.find(&query).collect();
    assert_eq!((hits.len(), hits[0].title(), hits[0].subtitle()), (1, "Entry 40 quokka", "wombat"));
    let (_, bytes) = run(store.read(hits[0].id, &mut out)).unwrap();
    let e = Entry::open(&keys, bytes, &mut buf).unwrap();
    assert_eq!(e.find(Role::PASSWORD).unwrap().text(), Some("numbat 40"));
    assert_eq!(e.find(Role::NOTES).unwrap().text(), Some(&*long));
    drop(e);

    // Nothing readable in either flash.
    for data in [flash.0.borrow().data.clone(), lock.release().data] {
        for word in ["quokka", "wombat", "numbat", "2580"] {
            assert!(!data.windows(word.len()).any(|w| w == word.as_bytes()), "{word}");
        }
    }
}
