//! Files for the card.

use super::*;
use sha2::{Digest as _, Sha256};

fn sum(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}

fn offer(files: &[(&str, &[u8])]) -> Offer<'static> {
    let bytes = files.iter().map(|f| f.1.len() as u64).sum();
    Offer { count: files.len() as u32, bytes, folder: "/Music" }
}

/// One file, as `handsync` sends it.
async fn send_one(to: &mut Files<'_, End>, name: &str, all: &[u8]) -> Result<Way, Error> {
    let Way::At(from) = to.file(name, all.len() as u64, &sum(all)).await? else { panic!("left") };
    let mut pieces = all[from as usize..].chunks(PIECE);
    let (mut open, mut way) = (0, Way::At(from));
    to.piece(pieces.next().unwrap_or(&[])).await?;
    open += 1;
    while open > 0 {
        while open < Files::<End>::AHEAD
            && let Some(p) = pieces.next()
        {
            to.piece(p).await?;
            open += 1;
        }
        way = to.way().await?;
        open -= 1;
    }
    Ok(way)
}

async fn put(end: End, key: &Key, x: &mut Random, files: &[(&str, &[u8])]) -> Result<Vec<Way>, Error> {
    let mut m = Box::new(Memory::NEW);
    let mut c = Files::open(end, key, &ME, &bytes(x), &mut m).await?;
    c.offer(&offer(files)).await?;
    let mut ways = Vec::new();
    for (name, all) in files {
        ways.push(send_one(&mut c, name, all).await?);
    }
    c.finish().await?;
    Ok(ways)
}

fn device(arena: &mut Small) -> (Device<'_>, Random, Key) {
    let mut x = Random(1);
    let mut d = Device::start(formatted(32), arena.memory(), TestEnv::new());
    let key = paired(&mut d, &mut x).key;
    (d, x, key)
}

#[test]
fn files_come_whole() {
    let mut arena = small();
    let (mut d, mut x, key) = device(&mut arena);
    let long: Vec<u8> = (0..100_000u32).map(|i| (i.wrapping_mul(i) >> 7) as u8).collect();
    let all: [(&str, &[u8]); 4] = [("a", b"some words"), ("empty", b""), ("long", &long), ("even", &long[..2 * PIECE])];
    // The answers to all pieces that are ahead have to fit.
    for room in [300, 1 << 20] {
        d.card = Card::default();
        let cable = Cable::new(room).listen();
        let (us, them) = cable.ends();
        let mut m = Box::new(Memory::NEW);
        let (r, done) = both(&cable, put(us, &key, &mut x, &all), serve(them, &mut d, &mut m));
        assert_eq!(r, Ok(vec![Way::Kept; 4]));
        let bytes = offer(&all).bytes;
        assert_eq!(done, Ok(Done::Took { files: 4, bytes }));
        assert_eq!(d.card.asked, [(4, bytes, "/Music".to_owned())]);
        assert!(d.card.files.iter().map(|f| (f.0.as_str(), &f.1[..])).eq(all));
        assert!(!cable.heard().windows(10).any(|w| w == b"some words"));
        assert!(m.bytes.iter().all(|b| *b == 0));
    }
}

/// The line is cut, or the device stops, at every place: what is there then is
/// whole, and the owner was asked before anything came.
#[test]
fn cut_anywhere() {
    let mut arena = small();
    let (mut d, mut x, key) = device(&mut arena);
    let long = vec![7; 3 * PIECE + 5];
    let all: [(&str, &[u8]); 3] = [("a", b"some words"), ("long", &long), ("empty", b"")];
    let mut whole = false;
    for frame in 1.. {
        for last in [Last::Lost, Last::Half, Last::Arrives] {
            d.card = Card::default();
            let cable = Cable::new(1 << 20).cut_at(frame, last);
            let (us, them) = cable.ends();
            let (r, done) = both(&cable, put(us, &key, &mut x, &all), serve(them, &mut d, &mut Box::new(Memory::NEW)));
            whole = cable.frames() < frame;
            let there = d.card.files.len();
            assert!(d.card.files.iter().map(|f| (f.0.as_str(), &f.1[..])).eq(all[..there].iter().copied()));
            assert!(there == 0 || d.card.asked.len() == 1);
            assert!(whole || done.is_err() || there == 3, "{frame} {last:?}");
            assert_eq!(whole, r.is_ok() && done.is_ok() && frame > cable.frames());
        }
        if whole {
            break;
        }
    }
}

#[test]
fn the_owner_and_the_card_decide() {
    let mut arena = small();
    let (mut d, mut x, key) = device(&mut arena);
    let long = vec![7; 20 * PIECE];
    let all: [(&str, &[u8]); 2] = [("a", b"some words"), ("long", &long)];
    for why in [Reason::Refused, Reason::NoCard, Reason::CardFull] {
        d.card = Card { no: Some(why), ..Card::default() };
        let (r, done) = session(&mut d, async |end| put(end, &key, &mut x, &all).await);
        assert_eq!((r, done), (Err(Error::Ended(why)), Err(Error::Ended(why))));
        assert!(d.card.files.is_empty() && d.card.open.is_none());
    }
    // In the middle, with pieces on their way: the computer still hears why.
    for why in [Reason::Stopped, Reason::CardFull, Reason::Card, Reason::NoCard] {
        for room in [300, 1 << 20] {
            d.card = Card { fails: Some((5 * PIECE as u64, why)), ..Card::default() };
            let cable = Cable::new(room);
            let (us, them) = cable.ends();
            let (r, done) = both(&cable, put(us, &key, &mut x, &all), serve(them, &mut d, &mut Box::new(Memory::NEW)));
            assert_eq!((r, done), (Err(Error::Ended(why)), Err(Error::Ended(why))), "{room}");
            assert_eq!(d.card.files.len(), 1);
        }
    }
}

/// What is wrong with one file does not keep the next one away.
#[test]
fn one_is_left_and_the_next_comes() {
    let mut arena = small();
    let (mut d, mut x, key) = device(&mut arena);
    d.card.files.push(("old".into(), b"stays".to_vec()));
    let (r, done) = session(&mut d, async |end| {
        let mut m = Box::new(Memory::NEW);
        let mut c = Files::open(end, &key, &ME, &bytes(&mut x), &mut m).await?;
        c.offer(&Offer { count: 4, bytes: 20, folder: "/" }).await?;
        assert_eq!(c.file("old", 3, &sum(b"new")).await?, Way::Left(Reason::Exists));
        assert_eq!(c.file("a/b", 3, &sum(b"new")).await?, Way::Left(Reason::Path));
        assert_eq!(c.file("changed", 3, &sum(b"new")).await?, Way::At(0));
        c.piece(b"now").await?;
        assert_eq!(c.way().await?, Way::Left(Reason::Damaged));
        assert_eq!(send_one(&mut c, "good", b"good").await?, Way::Kept);
        c.finish().await
    });
    assert_eq!((r, done), (Ok(()), Ok(Done::Took { files: 1, bytes: 4 })));
    assert_eq!(d.card.files, [("old".into(), b"stays".to_vec()), ("good".into(), b"good".to_vec())]);
}

/// More files or bytes than the owner was told, and pieces out of turn.
#[test]
fn not_more_files_than_agreed() {
    let mut arena = small();
    let (mut d, mut x, key) = device(&mut arena);
    let me = Request::Start { want: Want::Files, computer: ME.computer, replica: 0, name: ME.name };
    let all = Request::Offer(Offer { count: 2, bytes: 10, folder: "/" });
    let file = |size| Request::File { size, sum: [0; 32], name: "a" };
    let (long, note) = (vec![0; PIECE + 1], Request::Get(Ids(&[0; 8])));
    let no = |why| Err(Error::Ended(why));
    let cases: [(&[Request], _); 14] = [
        (&[file(11)], no(Reason::NotAllowed)),
        (&[file(u64::MAX)], no(Reason::NotAllowed)),
        (&[file(6), Request::Piece(b"123456"), file(5)], no(Reason::NotAllowed)),
        (&[file(0), Request::Piece(b""), file(0), Request::Piece(b""), file(0)], no(Reason::NotAllowed)),
        (&[file(3), Request::Piece(b"1234")], Err(Error::Broken)),
        (&[file(3), Request::Piece(b"")], Err(Error::Broken)),
        (&[file(3), Request::Piece(&long)], Err(Error::Broken)),
        (&[file(3), file(3)], Err(Error::Broken)),
        (&[file(3), Request::Enough], Err(Error::Broken)),
        (&[Request::Piece(b"1")], Err(Error::Broken)),
        (&[all], Err(Error::Broken)),
        // Nothing of the store is to be had here.
        (&[Request::List], Err(Error::Broken)),
        (&[note], Err(Error::Broken)),
        (&[Request::Finish { seen: 0 }], Err(Error::Broken)),
    ];
    for (requests, end) in cases {
        d.card = Card::default();
        let ((), done) = session(&mut d, async |us| {
            let mut m = Box::new(Memory::NEW);
            let mut link = nobody_yet(us, &key, &mut m, &mut x).await;
            for r in [me, all].iter().chain(requests) {
                ask(&mut link, &mut m, r).await;
                _ = link.receive(&mut m).await;
            }
        });
        assert_eq!(done, end, "{requests:?}");
        assert!(d.card.files.is_empty());
    }
    // And a sync takes no files.
    let me = Request::Start { want: Want::Sync, computer: ME.computer, replica: 0, name: ME.name };
    for r in [all, file(1), Request::Piece(b"1"), Request::Enough] {
        d.card = Card::default();
        let ((), done) = session(&mut d, async |us| {
            let mut m = Box::new(Memory::NEW);
            let mut link = nobody_yet(us, &key, &mut m, &mut x).await;
            for r in [me, r] {
                ask(&mut link, &mut m, &r).await;
                _ = link.receive(&mut m).await;
            }
        });
        assert_eq!((done, d.card.asked.len()), (Err(Error::Broken), 0));
    }
}

/// A wish that this version does not know is told, and one that an old device
/// did not know looks the same to the computer.
#[test]
fn unknown_wishes() {
    let mut arena = small();
    let (mut d, mut x, key) = device(&mut arena);
    let me = Request::Start { want: Want::Other, computer: ME.computer, replica: 0, name: ME.name };
    let (told, done) = session(&mut d, async |us| {
        let mut m = Box::new(Memory::NEW);
        let mut link = nobody_yet(us, &key, &mut m, &mut x).await;
        ask(&mut link, &mut m, &me).await;
        let len = link.receive(&mut m).await.unwrap();
        matches!(Reply::read(&m.text()[..len]), Some(Reply::End(Reason::Other)))
    });
    assert_eq!((told, done), (true, Err(Error::Ended(Reason::Other))));
    let (r, _) = session(&mut d, async |us| put(us, &key, &mut x, &[]).await);
    assert_eq!(r, Ok(Vec::new()));
    // After two frames of the handshake and the wish.
    let cable = Cable::new(1 << 16).cut_at(4, Last::Lost);
    let (us, them) = cable.ends();
    let (r, _) = both(&cable, put(us, &key, &mut x, &[]), serve(them, &mut d, &mut Box::new(Memory::NEW)));
    assert_eq!(r, Err(Error::Ended(Reason::Other)));
}
