//! Tests of the messages, the link, and app files, each against something
//! that does not share its code: a second model, known values, or damage.

use hand_rune_abi::bytes::{Reader, Text, Writer, cut};
use hand_rune_abi::calls::{Call, Permission, Permissions};
use hand_rune_abi::host::{Origin, host_of, is_file_name};
use hand_rune_abi::image;
use hand_rune_abi::link::{Link, LinkError, words};
use hand_rune_abi::msg::*;
use hand_rune_abi::package::{self, BadPackage, FILE_MAX, Manifest, Package};
use hand_rune_abi::page::{self, Head, Page, Part, Place, Row, Stroke, Style};
use hand_rune_abi::value::{Item, MAX_DEPTH, is_value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};

/// Marsaglia's xorshift: the same damage every time.
struct Chance(u64);

impl Chance {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    /// Changes, cuts or lengthens `b`.
    fn damage(&mut self, b: &[u8]) -> Vec<u8> {
        let mut b = b.to_vec();
        for _ in 0..=self.below(3) {
            match self.below(4) {
                0 => b.truncate(self.below(b.len() + 1)),
                1 => b.push(self.next() as u8),
                _ if !b.is_empty() => {
                    let i = self.below(b.len());
                    b[i] = self.next() as u8;
                }
                _ => {}
            }
        }
        b
    }
}

fn written(f: impl FnOnce(&mut Writer<'_>)) -> Vec<u8> {
    let mut buf = vec![0; MESSAGE_MAX];
    let mut w = Writer::new(&mut buf);
    f(&mut w);
    w.done().expect("fits").to_vec()
}

#[test]
fn bytes_are_as_written_down() {
    let b = written(|w| _ = w.u8(1).u16(0x0203).u32(0x0405_0607).i32(-2).bool(true).text("é"));
    assert_eq!(b, [1, 3, 2, 7, 6, 5, 4, 0xfe, 0xff, 0xff, 0xff, 1, 2, 0, 0xc3, 0xa9]);
    let mut small = [0; 3];
    let mut w = Writer::new(&mut small);
    assert!(w.u32(1).is_full());
    assert!(w.done().is_none());
    assert_eq!(cut("aé", 2), "a");
    let mut t = Text::<4>::new("abcé");
    assert_eq!(t.as_str(), "abc");
    t.push("dé");
    assert_eq!(t.as_str(), "abcd");
    assert_eq!(Reader::new(&[5, 0, b'a']).text(), None);
    assert_eq!(Reader::new(&[1, 0, 0xff]).text(), None);
}

#[test]
fn a_full_part_leaves_no_trace() {
    let mut buf = [0; 64];
    let mut w = Writer::new(&mut buf);
    w.text("start");
    let at = w.at();
    w.raw(&[1; 100]);
    assert!(w.is_full());
    w.back_to(at);
    assert!(!w.is_full());
    assert_eq!(w.done(), Some(&[5, 0, b's', b't', b'a', b'r', b't'][..]));
}

#[test]
fn values() {
    let b = written(|w| {
        w.item(Item::Record(3)).pair("n", Item::Int(-5)).pair("x", Item::Float(1.5)).text("list");
        w.item(Item::List(2)).item(Item::Some).item(Item::Text("a")).item(Item::None);
    });
    assert!(is_value(&b));
    let mut seen = vec![];
    Reader::new(&b).record(|k, mut r| seen.push((k, r.item()))).unwrap();
    assert_eq!(seen, [("n", Some(Item::Int(-5))), ("x", Some(Item::Float(1.5))), ("list", Some(Item::List(2)))]);
    let deep = |n| written(|w| (0..n).for_each(|_| _ = w.item(Item::Some)));
    let mut b = deep(MAX_DEPTH);
    b.push(0);
    assert!(is_value(&b));
    let mut b = deep(MAX_DEPTH + 1);
    b.push(0);
    assert!(!is_value(&b));
    // Four thousand million nothings do not take for ever: they end at once.
    assert!(!is_value(&[8, 0xff, 0xff]));
}

fn sample_page() -> Vec<u8> {
    written(|w| {
        let head = Head { run: 3, shape: 9, place: 4, seen: 2, flags: page::HAS_BACK, title: "Habits" };
        head.write(w);
        w.u8(2).u8(1).text("Today").text("All");
        w.u16(2).text("New").text("All").text("New");
        w.u8(1).text("Add");
        w.u8(1).text("Start again");
        w.u16(6);
        w.sized(|w| Part::Text { style: Style::Big, text: "12" }.write(w));
        w.sized(|w| Part::Slider { label: "Tip", from: 0, to: 30, value: 10 }.write(w));
        w.sized(|w| {
            Part::Pick { label: "Size", chosen: Some(1), values: page::Texts::default() }.write(w);
            w.u16(2).text("S").text("M");
        });
        w.sized(|w| {
            page::write_list(w, (true, false), (1, |w: &mut Writer<'_>| _ = w.text("Delete")), "None", |w| {
                Row { text: "Walk", sub: "3 days", ticked: Some(true), icon: 4, ..Row::default() }.write(w);
                Row { text: "Read", bold: true, value: "7", ..Row::default() }.write(w);
                2
            });
        });
        w.sized(|w| {
            let p = Place::from_degrees(38.5, -77.25).unwrap();
            page::write_map(
                w,
                Some(p),
                12,
                (1, |w: &mut Writer<'_>| {
                    _ = {
                        p.write(w);
                        w.text("Gate")
                    }
                }),
                (2, |w| {
                    p.write(w);
                    p.write(w);
                }),
            );
        });
        w.sized(|w| {
            page::write_canvas(w, (true, false), |w| {
                Stroke::Fill([1, 2, 3, 4], 3).write(w);
                Stroke::White.write(w);
                Stroke::Text([5, -6], "hi").write(w);
            });
        });
    })
}

/// Reads everything that a page has.
fn walk(b: &[u8]) -> Option<usize> {
    let p = Page::read(b)?;
    let mut n = p.tabs.count() + p.choice.count() + p.buttons.count() + p.menu.count();
    for part in p.parts {
        n += 1 + match part {
            Part::List(l) => l.rows.count() + l.menu.count(),
            Part::Map(m) => m.pins().count() + m.track().count(),
            Part::Canvas { strokes, .. } => strokes.count(),
            Part::Pick { values, .. } => values.count(),
            _ => 0,
        };
    }
    Some(n)
}

#[test]
fn a_page() {
    let b = sample_page();
    let p = Page::read(&b).unwrap();
    assert_eq!((p.head.title, p.head.shape, p.head.place, p.head.seen, p.tab, p.shown), ("Habits", 9, 4, 2, 1, "New"));
    let parts: Vec<_> = p.parts.collect();
    assert!(matches!(parts[1], Part::Slider { value: 10, to: 30, .. }));
    let Part::Pick { chosen: Some(1), values, .. } = parts[2] else { panic!() };
    assert_eq!(values.collect::<Vec<_>>(), ["S", "M"]);
    let Part::List(l) = parts[3] else { panic!() };
    assert_eq!((l.opens, l.ticks, l.empty), (true, false, "None"));
    let rows: Vec<_> = l.rows.collect();
    assert_eq!((rows[0].text, rows[0].ticked, rows[0].icon, rows[1].bold), ("Walk", Some(true), 4, true));
    let Part::Map(m) = parts[4] else { panic!() };
    assert_eq!(m.middle.unwrap().degrees(), (38.5, -77.25));
    assert_eq!((m.pins().next().unwrap().1, m.track().count()), ("Gate", 2));
    let Part::Canvas { taps: true, drags: false, strokes } = parts[5] else { panic!() };
    assert_eq!(
        strokes.collect::<Vec<_>>(),
        [Stroke::Fill([1, 2, 3, 4], 3), Stroke::White, Stroke::Text([5, -6], "hi")]
    );
}

/// The names of parts are at the end since 3.1. A page without them is from an
/// older Rune, and one that breaks off in them has fewer.
#[test]
fn names_of_parts() {
    let old = sample_page();
    assert_eq!(Page::read(&old).unwrap().name_of(0), None);
    let mut b = old.clone();
    for n in [0u32, 7, 8, 0, 0, 9] {
        b.extend(n.to_le_bytes());
    }
    let names = |b: &[u8]| (0..7).map(|i| Page::read(b).unwrap().name_of(i)).collect::<Vec<_>>();
    assert_eq!(names(&b), [None, Some(7), Some(8), None, None, Some(9), None]);
    b.truncate(old.len() + 10);
    assert_eq!(names(&b), [None, Some(7), None, None, None, None, None]);
    assert_eq!(walk(&b), walk(&old));
}

#[test]
fn damaged_messages() {
    let mut c = Chance(0x5eed);
    let page = sample_page();
    let run = Run { run: 1, state: &[0], file: "main.rn", source: "pub fn main() {}", ..Run::default() };
    let run = written(|w| run.write(w));
    let event = written(|w| Event { run: 1, shape: 2, number: 3, act: Act::Text(1, "abc") }.write(w));
    let problem = Problem { run: 1, text: "wrong", trace: "line 3", ..Problem::default() };
    let problem = written(|w| problem.write(w));
    let mut good = 0;
    for _ in 0..60_000 {
        let b = c.damage(&page);
        good += usize::from(walk(&b).is_some());
        _ = Run::read(&c.damage(&run));
        _ = Event::read(&c.damage(&event));
        _ = Problem::read(&c.damage(&problem));
        _ = Compiled::read(&c.damage(&problem));
        _ = is_value(&b);
    }
    // Some damage only changes a letter; most is found.
    assert!((1..55_000).contains(&good), "{good}");
}

#[test]
fn messages_come_back() {
    let r = Run {
        run: 7,
        purpose: Purpose::Wake,
        memory: 1,
        slow_after: 2,
        stop_after: 3,
        seed: 4,
        hours24: true,
        state: &[0],
        file: "main.rn",
        source: "pub fn main() {}",
        line: "1 + 1",
    };
    assert_eq!(Run::read(&written(|w| r.write(w))), Some(r));
    let acts = [
        Act::Button(1),
        Act::Menu(2),
        Act::Choice(300),
        Act::Tab(1),
        Act::Key("page-up"),
        Act::Back,
        Act::Text(3, "é"),
        Act::Switch(1, true),
        Act::Slider(1, -5),
        Act::Pick(1, 2),
        Act::Open(1, 500),
        Act::Tick(1, 2),
        Act::RowMenu(1, 2, 3),
        Act::Tap(1, -2, 3),
        Act::Drag(1, 2, 3),
    ];
    for act in acts {
        let e = Event { run: 1, shape: 2, number: 3, act };
        assert_eq!(Event::read(&written(|w| e.write(w))), Some(e));
    }
    let c = Compiled { run: 1, uses: 5, script: true, wakes: false, took: 9, peak: 10, kept: 11 };
    assert_eq!(Compiled::read(&written(|w| c.write(w))), Some(c));
    let p = Problem {
        run: 1,
        trouble: Trouble::Endless,
        line: 2,
        column: 3,
        length: 4,
        file: "main.rn",
        text: "t",
        trace: "u",
    };
    assert_eq!(Problem::read(&written(|w| p.write(w))), Some(p));
}

fn block(ring: usize) -> Vec<AtomicU32> {
    (0..words(ring)).map(|_| AtomicU32::new(0xdead_beef)).collect()
}

#[test]
fn the_link_against_a_queue() {
    let words = block(64);
    let (hand, rune) = (Link::create(&words).unwrap(), Link::join(&words).unwrap());
    // Just before the counters go round.
    for i in [4, 5, 6, 7] {
        words[i].store(u32::MAX - 100, Ordering::Relaxed);
    }
    let mut c = Chance(77);
    let mut queues = [VecDeque::new(), VecDeque::new()];
    let mut buf = [0; 256];
    let (mut sent, mut full) = (0, 0);
    for _ in 0..200_000 {
        let way = c.below(2);
        let (from, to) = if way == 0 { (&hand, &rune) } else { (&rune, &hand) };
        if c.below(2) == 0 {
            let len = c.below(120);
            let m: Vec<u8> = (0..len).map(|_| c.next() as u8).collect();
            let (a, b) = m.split_at(c.below(len + 1));
            let used: usize = queues[way].iter().map(|(_, m): &(u16, Vec<u8>)| 2 + m.len().div_ceil(4)).sum();
            let fits = used + 2 + len.div_ceil(4) <= 64;
            assert_eq!(from.has_room(len), fits);
            let kind = c.next() as u16;
            assert_eq!(from.send(kind, &[a, b]), if fits { Ok(()) } else { Err(LinkError::Full) });
            if fits {
                sent += 1;
                queues[way].push_back((kind, m));
            } else {
                full += 1;
            }
        } else {
            assert_eq!(to.has_news(), !queues[way].is_empty());
            let got = to.receive(&mut buf).unwrap().map(|(k, n)| (k, buf[..n].to_vec()));
            assert_eq!(got, queues[way].pop_front());
        }
    }
    assert!(sent > 10_000 && full > 1000);
    assert_eq!(hand.send(1, &[&[0; 260]]), Err(LinkError::TooLong));
}

#[test]
fn the_link_between_threads() {
    let words = block(256);
    let hand = Link::create(&words).unwrap();
    std::thread::scope(|s| {
        s.spawn(|| {
            let rune = Link::join(&words).unwrap();
            let mut buf = [0; 512];
            let mut n = 0u32;
            while n < 50_000 {
                let Some((kind, len)) = rune.receive(&mut buf).unwrap() else {
                    std::thread::yield_now();
                    continue;
                };
                assert_eq!(kind, n as u16);
                assert_eq!(len, n as usize % 400);
                assert!(buf[..len].iter().all(|b| *b == n as u8));
                n += 1;
            }
        });
        let mut n = 0u32;
        while n < 50_000 {
            let m = vec![n as u8; n as usize % 400];
            match hand.send(n as u16, &[&m]) {
                Ok(()) => n += 1,
                Err(LinkError::Full) => std::thread::yield_now(),
                Err(e) => panic!("{e:?}"),
            }
        }
    });
}

/// The words of a ring from the counter `at` on, as they lie there.
fn raw(words: &[AtomicU32], at: u32, n: usize) -> Vec<u32> {
    (0..n as u32).map(|i| words[16 + (at.wrapping_add(i) & 63) as usize].load(Ordering::Relaxed)).collect()
}

/// A message that is written into the ring is, word for word, the one that
/// [`Link::send`] makes of a buffer, wherever in the ring it begins. So the
/// other side cannot tell them apart, whatever its version.
#[test]
fn a_composed_message_is_the_same() {
    let (one, two) = (block(64), block(64));
    let (mut hand, other) = (Link::create(&one).unwrap(), Link::create(&two).unwrap());
    let (rune, twin) = (Link::join(&one).unwrap(), Link::join(&two).unwrap());
    for w in [&one, &two] {
        // Just before the counters go round.
        w[4].store(u32::MAX - 1000, Ordering::Relaxed);
        w[5].store(u32::MAX - 1000, Ordering::Relaxed);
    }
    let mut c = Chance(5);
    let (mut buf, mut buf2) = ([0; 256], [0; 256]);
    // Sent, full, too long, exactly full, round the end of the ring.
    let mut seen = [0; 5];
    for _ in 0..200_000 {
        if c.below(3) == 0 {
            let got = rune.receive(&mut buf).unwrap();
            assert_eq!(got, twin.receive(&mut buf2).unwrap());
            assert!(got.is_none_or(|(_, n)| buf[..n] == buf2[..n]));
            continue;
        }
        let kind = c.next() as u16;
        let written = one[4].load(Ordering::Relaxed);
        let left = 64 - written.wrapping_sub(one[5].load(Ordering::Relaxed)) as usize;
        let mut m: Vec<u8> = vec![];
        let mut message = hand.compose(248);
        let w = &mut message.writer;
        let len = if c.below(4) == 0 { left.saturating_sub(2) * 4 } else { c.below(300) };
        while m.len() < len {
            let piece: Vec<u8> = (0..(1 + c.below(9)).min(len - m.len())).map(|_| c.next() as u8).collect();
            w.raw(&piece);
            m.extend(&piece);
            // Sometimes there is more, which is taken back.
            if c.below(8) == 0 && !w.is_full() {
                let at = w.at();
                w.raw(&vec![0xee; c.below(200)]);
                w.back_to(at);
            }
            if c.below(8) == 0 && m.len() >= 2 && !w.is_full() {
                let (at, v) = (c.below(m.len() - 1), c.next() as u16);
                w.set_u16(at, v);
                m[at..at + 2].copy_from_slice(&v.to_le_bytes());
            }
            // Nothing can be seen of it.
            assert_eq!(one[4].load(Ordering::Relaxed), written);
        }
        let sent = message.send(kind);
        let need = 2 + m.len().div_ceil(4);
        if m.len() > 248 {
            assert_eq!(sent, Err(LinkError::TooLong));
            seen[2] += 1;
            continue;
        }
        assert_eq!(sent, other.send(kind, &[&m]));
        assert_eq!(one[4].load(Ordering::Relaxed), two[4].load(Ordering::Relaxed));
        if sent.is_ok() {
            assert_eq!(raw(&one, written, need), raw(&two, written, need));
            seen[0] += 1;
            seen[3] += usize::from(need == left);
            seen[4] += usize::from(written as usize % 64 + need > 64);
        } else {
            assert_eq!((sent, need > left), (Err(LinkError::Full), true));
            seen[1] += 1;
        }
    }
    assert!(seen.iter().all(|n| *n > 1000), "{seen:?}");
}

#[test]
fn a_message_as_large_as_the_room() {
    let words = block(64);
    let (mut hand, rune) = (Link::create(&words).unwrap(), Link::join(&words).unwrap());
    let mut buf = [0; 256];
    hand.send(1, &[&[1; 40]]).unwrap();
    // 64 words, 12 are taken, and two are for the kind and the length.
    for (len, good) in [(201, false), (200, true)] {
        let mut m = hand.compose(256);
        m.writer.raw(&vec![7; len]);
        assert!(!m.writer.is_full());
        assert_eq!(m.send(2), if good { Ok(()) } else { Err(LinkError::Full) });
    }
    assert_eq!(rune.receive(&mut buf), Ok(Some((1, 40))));
    assert_eq!(rune.receive(&mut buf), Ok(Some((2, 200))));
    assert_eq!((rune.receive(&mut buf), &buf[..200]), (Ok(None), &[7; 200][..]));
    // The other side reads on while the message is written.
    hand.send(1, &[&[1; 40]]).unwrap();
    let mut m = hand.compose(256);
    m.writer.raw(&[7; 100]);
    assert_eq!(rune.receive(&mut buf), Ok(Some((1, 40))));
    m.writer.raw(&[8; 148]);
    assert_eq!(m.send(3), Ok(()));
    assert_eq!(rune.receive(&mut buf), Ok(Some((3, 248))));
    assert_eq!((&buf[..100], &buf[100..248]), (&[7; 100][..], &[8; 148][..]));
    // Larger than the ring, whatever is free.
    let mut m = hand.compose(1000);
    m.writer.raw(&[7; 249]);
    assert_eq!(m.send(3), Err(LinkError::TooLong));
}

/// What is not sent leaves nothing, neither for the other side nor in the ring.
#[test]
fn what_is_not_sent_is_wiped() {
    let words = block(64);
    let (mut hand, rune) = (Link::create(&words).unwrap(), Link::join(&words).unwrap());
    words[16..80].iter().for_each(|w| w.store(0, Ordering::Relaxed));
    let is_clean = || words[16..80].iter().all(|w| w.load(Ordering::Relaxed) == 0);
    hand.compose(256).writer.raw(b"a private note");
    assert!(!rune.has_news() && is_clean());
    // Not even the part that fitted.
    let mut m = hand.compose(4000);
    m.writer.raw(&[9; 200]).raw(&[9; 200]);
    assert_eq!(m.send(1), Err(LinkError::TooLong));
    assert!(!rune.has_news() && is_clean());
    // Taken back, and something shorter is sent in its place.
    let mut m = hand.compose(100);
    m.writer.u8(1).raw(&[9; 90]).raw(&[9; 90]);
    assert!(m.writer.is_full());
    m.writer.back_to(1);
    m.writer.u8(2);
    m.send(5).unwrap();
    let mut buf = [0; 8];
    assert_eq!((rune.receive(&mut buf), &buf[..2]), (Ok(Some((5, 2))), &[1, 2][..]));
    assert_eq!(raw(&words, 0, 64), [&[5, 2, 0x201][..], &[0; 61]].concat());
}

/// The other side ends while a message is written, or its counters are
/// nonsense: the message is refused or stays unread, and a new link in the same
/// words begins with nothing.
#[test]
fn the_other_side_ends_meanwhile() {
    let words = block(64);
    let mut buf = [0; 256];
    let mut hand = Link::create(&words).unwrap();
    let mut m = hand.compose(248);
    m.writer.raw(&[3; 50]);
    // Nobody reads any more.
    m.writer.raw(&[3; 50]);
    m.send(1).unwrap();
    let mut m = hand.compose(248);
    m.writer.raw(&[4; 200]);
    assert_eq!(m.send(1), Err(LinkError::Full));
    // Between the start of a message and its end it writes rubbish.
    let before = raw(&words, 0, 27);
    for bad in [1, 5000, u32::MAX - 64] {
        let mut m = hand.compose(248);
        m.writer.raw(&[5; 60]);
        words[5].store(words[4].load(Ordering::Relaxed).wrapping_add(bad), Ordering::Relaxed);
        m.writer.raw(&[5; 180]);
        assert!(m.send(1).is_err(), "{bad}");
        assert_eq!(hand.compose(248).send(1), Err(LinkError::Broken), "{bad}");
        words[5].store(0, Ordering::Relaxed);
    }
    // What was sent before is as it was.
    assert_eq!(raw(&words, 0, 27), before);
    let mut hand = Link::create(&words).unwrap();
    let rune = Link::join(&words).unwrap();
    assert_eq!(rune.receive(&mut buf), Ok(None));
    let mut m = hand.compose(248);
    m.writer.raw(&[6; 248]);
    m.send(9).unwrap();
    assert_eq!((rune.receive(&mut buf), &buf[..248]), (Ok(Some((9, 248))), &[6; 248][..]));
}

#[test]
fn composing_between_threads() {
    let words = block(64);
    let mut hand = Link::create(&words).unwrap();
    std::thread::scope(|s| {
        s.spawn(|| {
            let rune = Link::join(&words).unwrap();
            let mut buf = [0; 256];
            let mut n = 0u32;
            while n < 50_000 {
                let Some((kind, len)) = rune.receive(&mut buf).unwrap() else {
                    std::thread::yield_now();
                    continue;
                };
                assert_eq!((kind, len), (n as u16, n as usize % 249));
                assert!(buf[..len].iter().enumerate().all(|(i, b)| *b == (n as usize + i) as u8));
                n += 1;
            }
        });
        let mut n = 0u32;
        while n < 50_000 {
            let mut m = hand.compose(248);
            for i in 0..n as usize % 249 {
                m.writer.u8((n as usize + i) as u8);
            }
            match m.send(n as u16) {
                Ok(()) => n += 1,
                Err(LinkError::Full) => std::thread::yield_now(),
                Err(e) => panic!("{e:?}"),
            }
        }
    });
}

#[test]
fn a_broken_partner_does_no_harm() {
    let words = block(64);
    let mut c = Chance(9);
    let mut buf = [0; 128];
    for _ in 0..100_000 {
        let hand = Link::create(&words).unwrap();
        let rune = Link::join(&words).unwrap();
        rune.send(1, &[b"hello"]).unwrap();
        let i = c.below(words.len());
        words[i].store(c.next() as u32, Ordering::Relaxed);
        for _ in 0..4 {
            _ = hand.receive(&mut buf);
            _ = hand.send(2, &[b"answer"]);
            _ = rune.receive(&mut buf);
        }
        _ = Link::join(&words);
    }
    let old = block(64);
    assert!(Link::join(&old).is_err());
    Link::create(&old).unwrap();
    old[1].store(hand_rune_abi::VERSION + (1 << 16), Ordering::Relaxed);
    assert_eq!(Link::join(&old).err(), Some(LinkError::Unknown));
    old[1].store(hand_rune_abi::VERSION + 1, Ordering::Relaxed);
    assert!(Link::join(&old).is_ok());
}

#[test]
fn calls_have_their_numbers() {
    // Of the interface: these must never change.
    for (call, n) in [
        (Call::CalendarAll, 1),
        (Call::NotesRemove, 25),
        (Call::StoreWrite, 35),
        (Call::FilesOpen, 40),
        (Call::FilesSave, 41),
        (Call::FilesFolder, 42),
        (Call::FilesRead, 43),
        (Call::ClockWake, 53),
        (Call::GpsHere, 60),
        (Call::MicRecord, 70),
        (Call::ClipSet, 72),
        (Call::HttpPost, 81),
        (Call::MessagesWrite, 90),
        (Call::NavApp, 105),
        (Call::Permit, 120),
    ] {
        assert_eq!(call as u16, n);
        assert_eq!(Call::from_number(n), Some(call));
    }
    assert_eq!(Call::from_number(0), None);
    assert_eq!(Call::HttpGet.asks(), Some(Permission::Http));
    assert!(Call::HttpGet.waits() && !Call::ClipGet.waits());
    assert_eq!(Call::UiToast.asks(), None);
    assert_eq!((Permission::Files as u8, Permission::Messages as u8), (14, 15));
    assert_eq!((Call::FilesRead.asks(), Call::MicRecord.asks()), (Some(Permission::Files), Some(Permission::Mic)));
    assert_eq!(Call::MessagesWrite.asks(), Some(Permission::Messages));
    for p in Permission::ALL {
        assert_eq!(Permission::named(p.name()), Some(p));
        assert_eq!(Permission::from_number(p as u8), Some(p));
    }
    // Nothing of what apps must never reach.
    for c in Call::ALL {
        let name = format!("{c:?}").to_lowercase();
        for no in ["vault", "key", "password", "radio", "lora", "charge", "firmware", "send"] {
            assert!(!name.contains(no), "{name}");
        }
    }
}

#[test]
fn hosts() {
    assert_eq!(host_of("https://example.org/a?b"), Some("example.org"));
    assert_eq!(host_of("https://example.org:8443/"), Some("example.org"));
    for bad in [
        "http://example.org",
        "https://",
        "https://user@example.org/",
        "https://example.org\\@evil.example/",
        "https://exa mple.org",
        "https://EXAMPLE.org",
        "https://ex\u{e4}mple.org",
        "https://example.org:99999/",
        "https://example.org\r\nHost: x",
        "file:///etc",
    ] {
        assert_eq!(host_of(bad), None, "{bad}");
    }
    assert!(is_file_name("log-1.txt"));
    for bad in ["", ".", "..", "../x", "a/b", "a\\b", ".hidden", "a.", "a b", &"x".repeat(41)] {
        assert!(!is_file_name(bad), "{bad}");
    }
}

fn manifest() -> Manifest {
    Manifest {
        id: "habits".into(),
        name: "Habits".into(),
        category: "Tools".into(),
        version: 3,
        uses: Permissions::default().with(Permission::Gps).with(Permission::Http),
    }
}

#[test]
fn packages() {
    let mut icon = [0; package::ICON_BYTES];
    (icon[0], icon[127]) = (0x80, 0x0f);
    let source = "// My habits\npub fn main() {}\n";
    let p = Package { manifest: manifest(), icon: Some(icon), source };
    let mut file = String::new();
    p.write(&mut file).unwrap();
    assert!(file.starts_with("// HandOS app 1\n"), "{file}");
    // It is still a program that Rune reads: the head is comments.
    assert!(file.lines().take_while(|l| !l.is_empty()).all(|l| l.starts_with("// ")));
    let q = package::read(file.as_bytes()).unwrap();
    assert_eq!((q.manifest.id.as_str(), q.manifest.version, q.source), ("habits", 3, source));
    assert_eq!(q.icon, Some(icon));
    assert_eq!(q.manifest.uses, p.manifest.uses);

    // The same through a mail program that changes the ends of lines.
    let dos = file.replace('\n', "\r\n");
    assert!(package::read(dos.as_bytes()).is_ok());

    // A changed letter in the program is found.
    let changed = file.replace("My habits", "My hobits");
    assert_eq!(package::read(changed.as_bytes()).err(), Some(BadPackage::Damaged));
    assert_eq!(package::read(b"pub fn main() {}").err(), Some(BadPackage::NotAnApp));
    // So is any part that is missing, and any one byte.
    let start = file.find("\n\n").unwrap() + 2;
    assert!((0..file.len()).all(|n| package::read(&file.as_bytes()[..n]).is_err()));
    for i in start..file.len() {
        let mut b = file.clone().into_bytes();
        b[i] ^= 1;
        assert!(package::read(&b).is_err(), "{i}");
    }
    // What runs has to be what is read.
    for c in ['\u{200b}', '\u{202e}', '\u{ad}', '\u{3164}', '\u{e0041}', '\u{8}'] {
        let hidden = Package { source: &format!("let a{c} = 1;"), ..p };
        let mut file = String::new();
        hidden.write(&mut file).unwrap();
        assert_eq!(package::read(file.as_bytes()).err(), Some(BadPackage::Hidden), "{c:?}");
    }

    let mut txt = String::new();
    package::write_app_txt(&p.manifest, &mut txt).unwrap();
    let q = package::read_folder(txt.as_bytes(), Some(&icon), source.as_bytes()).unwrap();
    assert_eq!((q.manifest.name.as_str(), q.source), ("Habits", source));
    assert!(package::read_folder(txt.as_bytes(), Some(&icon[1..]), source.as_bytes()).is_err());
    let long = vec![b' '; SOURCE_MAX + 1];
    assert!(package::read_folder(txt.as_bytes(), None, &long).is_err());

    // From the definition of CRC-32.
    assert_eq!(package::crc32(b"123456789"), 0xcbf4_3926);
    assert_eq!(package::id_of("My Habits!").as_str(), "my-habits");
}

#[test]
fn damaged_packages() {
    let p = Package { manifest: manifest(), icon: Some([7; package::ICON_BYTES]), source: "pub fn main() {}\n" };
    let mut file = String::new();
    p.write(&mut file).unwrap();
    let mut c = Chance(4242);
    let mut good = 0;
    for _ in 0..60_000 {
        let b = c.damage(file.as_bytes());
        if let Ok(p) = package::read(&b) {
            good += 1;
            assert!(package::is_id(p.manifest.id.as_str()));
            assert!(!p.manifest.name.as_str().is_empty());
            assert!(!p.manifest.name.as_str().chars().any(char::is_control));
        }
    }
    assert!(good < 6000, "{good}");
    assert!(package::read(&vec![b'a'; FILE_MAX + 1]).is_err());
    // A name that would look like another one, or end the line.
    for name in ["Hab\u{202e}its", "\u{200b}", ""] {
        let p = Package { manifest: Manifest { name: name.into(), ..manifest() }, ..p };
        let mut file = String::new();
        p.write(&mut file).unwrap();
        assert!(package::read(file.as_bytes()).is_err(), "{name:?}");
    }
}

/// An app's file cannot say that it is the owner's own.
#[test]
fn origin_is_not_in_the_file() {
    let p = Package { manifest: manifest(), icon: None, source: "pub fn main() {}\n" };
    let mut file = String::new();
    p.write(&mut file).unwrap();
    let claims = file.replace("// id:", "// origin: own\n// made: here\n// id:");
    let q = package::read(claims.as_bytes()).unwrap();
    assert_eq!(q.manifest, p.manifest);
    assert_eq!(Origin::default(), Origin::Foreign);
}

/// The names stand for the pictures of the design packet.
#[cfg(feature = "view")]
#[test]
fn icons() {
    use hand_rune_abi::{icons, view::picture};
    for (i, name) in icons::NAMES.iter().enumerate() {
        assert_eq!(icons::number(name), Some(i as u8));
        assert!(picture(i as u8).is_some(), "{name}");
    }
    assert!(picture(icons::NAMES.len() as u8).is_none());
    assert!(std::ptr::eq(picture(icons::number("trash").unwrap()).unwrap(), &hand_ui::icons::TRASH));
    assert!(std::ptr::eq(picture(icons::number("place").unwrap()).unwrap(), &hand_ui::icons::PIN));
    assert!(std::ptr::eq(picture(icons::number("repeat").unwrap()).unwrap(), &hand_ui::icons::REPEAT));
}

/// An older image has code where a newer one says where its reference is.
#[test]
fn the_reference_is_found_only_where_there_is_one() {
    let image = |version: u32, from: u32, len: u32| {
        let head = [image::MAGIC, version, 0, 0, 0, 0, 0, from, len].map(u32::to_le_bytes).concat();
        [&head[..], b"the reference"].concat()
    };
    let now = hand_rune_abi::VERSION;
    let good = image(now, 36, 13);
    assert_eq!(image::reference(&good), Some(&b"the reference"[..]));
    // It may have learned something since.
    assert!(image::reference(&image(now + 1, 36, 13)).is_some());
    for (version, from, len) in [
        (3 << 16 | 1, 36, 13),
        (3 << 16, 36, 13),
        (2 << 16 | 2, 36, 13),
        (4 << 16 | 2, 36, 13),
        (now, 36, 14),
        (now, 36, 0),
        (now, 50, 1),
        (now, u32::MAX, u32::MAX),
        (now, 36, u32::MAX),
    ] {
        assert_eq!(image::reference(&image(version, from, len)), None, "{version:#x} {from} {len}");
    }
    let mut other = good.clone();
    other[0] ^= 1;
    assert_eq!(image::reference(&other), None);
    for n in 0..good.len() {
        assert_eq!(image::reference(&good[..n]), None);
    }
}

/// Names, places and sums, and nothing outside of the image.
#[test]
fn pieces_are_found_by_name() {
    let line = |name: &str, from: u32, len: u32, sum: u32| {
        let mut l = [0; 28];
        l[..name.len()].copy_from_slice(name.as_bytes());
        l[16..].copy_from_slice(&[from, len, sum].map(u32::to_le_bytes).concat());
        l
    };
    // 52 bytes of head, 4 lines, and the bytes.
    let image = |version: u32, from: u32, count: u32| {
        let head = [image::MAGIC, version, 0, 0, 0, 0, 0, 0, 0, 0, 0, from, count].map(u32::to_le_bytes).concat();
        let list = [line("read", 164, 3, 7), line("read-bold", 167, 2, 8), line("sixteen-letters!", 169, 1, 9)];
        [&head[..], &list.concat(), &line("outside", 169, 2, 1), b"abcdef"].concat()
    };
    let now = hand_rune_abi::VERSION;
    let good = image(now, 52, 4);
    assert_eq!(image::piece(&good, "read"), Some((&b"abc"[..], 7)));
    assert_eq!(image::piece(&good, "read-bold"), Some((&b"de"[..], 8)));
    assert_eq!(image::piece(&good, "sixteen-letters!"), Some((&b"f"[..], 9)));
    for name in ["rea", "read-", "outside", "nothing"] {
        assert_eq!(image::piece(&good, name), None, "{name}");
    }
    for (version, from, count) in [(3 << 16 | 3, 52, 4), (4 << 16 | 4, 52, 4), (now, 52, 5), (now, u32::MAX, u32::MAX)]
    {
        assert_eq!(image::piece(&image(version, from, count), "read"), None, "{version:#x} {from} {count}");
    }
    for n in 0..good.len() {
        _ = image::piece(&good[..n], "read");
    }
}

/// So does an image from before the motion sensor's program came into it.
#[test]
fn the_sensor_has_its_own_part() {
    let image = |version: u32, from: u32, len: u32| {
        let head = [image::MAGIC, version, 0, 0, 0, 0, 0, 44, 5, from, len].map(u32::to_le_bytes).concat();
        [&head[..], b"pagesprogram"].concat()
    };
    let now = hand_rune_abi::VERSION;
    let good = image(now, 49, 7);
    assert_eq!((image::reference(&good), image::sensor(&good)), (Some(&b"pages"[..]), Some(&b"program"[..])));
    for (version, from, len) in [(3 << 16 | 2, 49, 7), (4 << 16 | 3, 49, 7), (now, 49, 8), (now, 49, 0)] {
        assert_eq!(image::sensor(&image(version, from, len)), None, "{version:#x} {from} {len}");
    }
}
