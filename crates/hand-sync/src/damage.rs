//! Any bytes for both sides, for `cargo xtask soak`. Whatever a partner or somebody on the line sends, the device comes
//! back from it, shows nothing that was not agreed to, and still has all that is not the partner's business.
use crate::device::FIRST;
use crate::flash::{Flash, Random, TestEnv};
use crate::link::{self, Link};
use crate::message::{ENTRY, Ids, Reply, Request};
use crate::noise;
use crate::testing::{Cable, Device, End, both, bytes, formatted, run, small};
use crate::*;
use core::future::poll_fn;
use core::task::Poll;
use embassy_futures::select::{Either, select};
use embedded_io_async::{Read, Write};
use hand_pim::record::{Kind, Note};
use hand_pim::store::{Class, MAX_CONTENT};
use std::sync::LazyLock;

const ME: New = New { computer: [5; COMPUTER], name: Name { bytes: [b'w'; 32], len: 9 }, replica: 0 };
const SECRET: &[u8] = b"password";

/// A device that knows [`ME`].
struct Base {
    flash: Flash,
    key: Key,
    note: u32,
    secret: u32,
}

static BASE: LazyLock<Base> = LazyLock::new(|| {
    let mut arena = small();
    let mut d = Device::start(formatted(16), arena.memory(), TestEnv::new());
    let class = Class::new(Kind::NOTE);
    let note = run(d.store.add(class, &note(), &mut d.env)).expect("room");
    let secret = run(d.store.add(Class::new(Kind(5)), SECRET, &mut d.env)).expect("room");
    let code = d.show_code();
    let cable = Cable::new(1 << 16);
    let (us, them) = cable.ends();
    let (mut a, mut b) = (Box::new(Memory::NEW), Box::new(Memory::NEW));
    let r = both(&cable, pair(us, &code, &ME, &bytes(&mut Random(1)), &mut a), serve(them, &mut d, &mut b)).0;
    Base { key: r.expect("a pair").key, note, secret, flash: d.store.into_flash() }
});

fn note() -> Vec<u8> {
    Note { text: "Mine", uid: "" }.encode(&mut [0; 100]).expect("room").to_vec()
}

fn with_device<T>(f: impl FnOnce(&mut Device<'_>) -> T) -> T {
    let mut arena = small();
    let mut d = Device::start(BASE.flash.clone(), arena.memory(), TestEnv::new());
    d.card.files = vec![("a".into(), b"some text".into()), ("b".into(), vec![7; 9000])];
    d.patience = 50;
    let r = f(&mut d);
    // Of the vault nothing was changed, and what was written can be read.
    assert_eq!(run(d.store.read(BASE.secret, &mut [0; 100])).expect("the secret").1, SECRET);
    for r in (0..).map_while(|i| d.store.nth(i)).collect::<Vec<_>>() {
        if !r.deleted && r.kind == Kind::NOTE {
            let mut b = vec![0; MAX_CONTENT];
            Note::decode(run(d.store.read(r.id, &mut b)).expect("a record").1).expect("a note");
        }
    }
    r
}

fn session<T>(d: &mut Device<'_>, f: impl AsyncFnOnce(End) -> T) -> T {
    let cable = Cable::new(1 << 16);
    let (us, them) = cable.ends();
    both(&cable, f(us), serve(them, d, &mut Box::new(Memory::NEW))).0
}

// -- Messages of a partner

/// Each with its length before it.
fn put(out: &mut Vec<u8>, r: &Request<'_>) {
    let mut b = vec![0; link::MESSAGE];
    let n = r.write(&mut b).expect("room");
    out.extend((n as u16).to_le_bytes());
    out.extend(&b[..n]);
}

/// Whole sessions: one for records, one for files in each direction.
pub fn messages() -> Vec<Vec<u8>> {
    let start = |want| Request::Start { want, computer: ME.computer, replica: 0, name: ME.name };
    let count = Count { new: 5, changed: 5, open: 1, delete: 5, get: 5 };
    let agreed = Changes { kinds: [count; KINDS], ..Changes::default() };
    let two = [BASE.note, 1, BASE.secret, 1].map(u32::to_le_bytes).concat();
    let text = note();
    let class = Class::new(Kind::NOTE);
    let record = |id, change| Request::Put(Record { id, change, modified: 5, class, content: &text });
    let all = Offer { count: 2, bytes: 5000, folder: "/Music", replace: None };
    let file = |name, size| Request::File { size, sum: [0; 32], name };
    let names = Names { folder: "/", names: "a\0b" };
    let sessions: [&[Request<'_>]; 5] = [
        &[
            start(Want::Sync),
            Request::List,
            Request::Propose(agreed),
            Request::Get(Ids(&two)),
            record(BASE.note, 1),
            record(0x0100_0001, 0),
            Request::Delete(Ids(&two)),
            Request::Finish { seen: 3 },
        ],
        &[start(Want::Restore), Request::Propose(agreed), record(0x0100_0001, 0), Request::Finish { seen: 1 }],
        &[
            start(Want::Files),
            Request::Offer(all),
            file("new.txt", 4),
            Request::Piece(b"1234"),
            file("other", 9),
            Request::Enough,
        ],
        &[start(Want::Files), Request::Offer(Offer { replace: Some("a\0b"), ..all }), file("c", 0), Request::Enough],
        &[
            start(Want::Fetch),
            Request::Look("/"),
            Request::Fetch(names),
            Request::Open("a"),
            Request::Open("b"),
            Request::Enough,
        ],
    ];
    let mut out: Vec<Vec<u8>> = sessions
        .iter()
        .map(|s| {
            let mut b = Vec::new();
            s.iter().for_each(|r| put(&mut b, r));
            b
        })
        .collect();
    let mut unpair = Vec::new();
    put(&mut unpair, &start(Want::Unpair));
    out.push(unpair);
    out
}

/// A partner that says what it likes, once the session is encrypted.
pub fn message(data: &[u8]) {
    _ = Request::read(data);
    if let Some(Reply::Entries(e)) = Reply::read(data) {
        e.as_chunks::<ENTRY>().0.iter().for_each(|e| _ = Entry::read(e));
    }
    with_device(|d| {
        session(d, async |end| _ = talk(end, data).await);
        // Only what was offered to the owner, and only whole files.
        assert!(d.card.files.iter().all(|f| !f.0.contains('/')));
        d.shown.iter().for_each(|c| _ = format!("{c:?}"));
    });
}

async fn talk(end: End, data: &[u8]) -> Option<()> {
    let m = &mut *Box::new(Memory::NEW);
    let mut link = Link::new(end);
    let mut first = [0; noise::HELLO];
    let begun = noise::begin(&BASE.key, VERSION_NAME, &bytes(&mut Random(3)), &mut first)?;
    let (start, rest) = first.split_at(FIRST);
    link.plain(link::Kind::Hello, &[&[VERSION], start].concat()).await.ok()?;
    link.receive_plain(m, 0).await.ok()?;
    m.text()[..rest.len()].copy_from_slice(rest);
    link.plain_text(m, link::Kind::Rest, rest.len()).await.ok()?;
    let (_, answer) = link.receive_plain(m, noise::ANSWER).await.ok()?;
    let keys = begun.finish(&mut answer.try_into().ok()?)?;
    link.encrypt(keys.send, keys.receive);
    let mut rest = data;
    while let Some((len, more)) = rest.split_first_chunk() {
        let n = usize::from(u16::from_le_bytes(*len)).min(more.len()).min(link::MESSAGE);
        let (now, later) = more.split_at(n);
        m.text()[..n].copy_from_slice(now);
        rest = later;
        link.send(m, n).await.ok()?;
        // To a piece of a file there is no answer, and then it waits for the next one, which may be missing.
        if now.first() != Some(&10) {
            link.receive(m).await.ok()?;
        }
    }
    Some(())
}

// -- Anybody on the line

/// What each side says while they pair, and in a session. The dice are always the same, so the other side takes it
/// again, up to the place with the damage.
pub fn lines() -> Vec<Vec<u8>> {
    let mut all = Vec::new();
    for pairs in [true, false] {
        with_device(|d| {
            let code = d.show_code();
            let cable = Cable::new(1 << 16);
            let (us, them) = cable.ends();
            let (us, them) = (Tap { end: us, heard: Vec::new() }, Tap { end: them, heard: Vec::new() });
            let (mut us, mut them) = (us, them);
            let r = both(&cable, computer(&mut us, pairs, &code), serve(&mut them, d, &mut Box::new(Memory::NEW)));
            assert!(r.0 && r.1.is_ok(), "{r:?}");
            // What the computer hears is for the computer.
            all.push([&[0, u8::from(pairs)], &them.heard[..]].concat());
            all.push([&[1, u8::from(pairs)], &us.heard[..]].concat());
        });
    }
    all
}

struct Tap {
    end: End,
    heard: Vec<u8>,
}

impl embedded_io_async::ErrorType for Tap {
    type Error = embedded_io_async::ErrorKind;
}

impl Read for Tap {
    async fn read(&mut self, to: &mut [u8]) -> Result<usize, Self::Error> {
        let n = self.end.read(to).await?;
        self.heard.extend(&to[..n]);
        Ok(n)
    }
}

impl Write for Tap {
    async fn write(&mut self, b: &[u8]) -> Result<usize, Self::Error> {
        self.end.write(b).await
    }
    async fn flush(&mut self) -> Result<(), Self::Error> {
        self.end.flush().await
    }
}

/// True if it came to its end.
async fn computer<S: Read + Write>(end: S, pairs: bool, code: &str) -> bool {
    let (mut dice, m) = (Random(7), &mut *Box::new(Memory::NEW));
    if pairs {
        return pair(end, code, &ME, &bytes(&mut dice), m).await.is_ok();
    }
    let Ok((mut c, _)) = Client::open(end, &BASE.key, &ME, false, &bytes(&mut dice), m).await else { return false };
    let mut n = 0;
    let listed = c.list(|_| n += 1).await;
    _ = c.get(&[BASE.note], |_, r| _ = r.map(|r| r.content.len())).await;
    _ = c.propose(&Changes::default()).await;
    match listed {
        Ok(l) => c.finish(l.change).await.is_ok(),
        Err(_) => false,
    }
}

async fn turns(mut n: u32) {
    poll_fn(|_| {
        n -= 1;
        if n == 0 { Poll::Ready(()) } else { Poll::Pending }
    })
    .await;
}

/// One side hears this.
pub fn line(data: &[u8]) {
    let [side, pairs, heard @ ..] = data else { return };
    with_device(|d| {
        let code = d.show_code();
        // It hangs up once it has heard nothing for a while, for it may be that both wait.
        let feed = async |mut end: End| {
            _ = end.write_all(heard).await;
            let mut b = [0; 64];
            while matches!(select(end.read(&mut b), turns(50)).await, Either::First(Ok(1..))) {}
        };
        if side % 2 == 1 {
            let cable = Cable::new(1 << 16);
            let (us, them) = cable.ends();
            both(&cable, computer(us, pairs % 2 == 1, &code), async { feed(them).await });
            return;
        }
        session(d, feed);
        // Nobody becomes a partner who does not know the code; the recorded one does.
        let p = run(Partners::load(&mut d.store)).expect("the partners");
        assert!(p.iter().all(|p| p.computer == ME.computer));
    });
}
