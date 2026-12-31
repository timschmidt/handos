//! The parts that no other terminal can be asked about, against slow and
//! obvious versions.

mod common;

use common::{Rng, Store, all_lines, all_text, screen, wild};
use hand_term::*;

/// Not only out of sight: a memory that is read later has nothing of it.
#[test]
fn a_wipe_leaves_no_trace() {
    let mut store = Store::new(60, 30, 4000);
    let mut term = store.term(40, 10);
    for i in 0..100 {
        term.feed(format!("line {i} \u{1b}[1me\u{301}\u{1b}[m\r\n").as_bytes());
    }
    term.feed(b"\x1b]2;title\x07\x1b[?1049hhalf of a sequence\x1b[?1000h\x1b[c\x1b[3");
    term.wipe();
    assert_eq!((term.view(), term.title(), term.replies().len(), term.on_alternate()), ((0, 0), "", 0, false));
    term.feed(b"4mx");
    assert_eq!(screen(&term)[0], "4mx", "the sequence is forgotten too");
    term.wipe();
    drop(term);
    assert!(store.cells.iter().all(|c| *c == Cell::BLANK));
    assert!(store.marks.iter().all(|m| *m == Marked::FREE));
    assert!(store.history.iter().all(|b| *b == 0));
}

// -- Wrapping anew

/// Rows that a list of lines takes at a width, and the cursor behind them.
fn wrap(lines: &[String], cols: usize) -> (Vec<String>, usize) {
    let mut rows = Vec::new();
    let mut col = 0;
    for line in lines {
        let mut row = String::new();
        col = 0;
        for c in line.chars() {
            let w = width(c).unwrap() as usize;
            if col + w > cols {
                rows.push(std::mem::take(&mut row));
                col = 0;
            }
            row.push(c);
            col += w;
        }
        rows.push(row);
    }
    let rows = rows.iter().map(|r| r.trim_end().to_string()).collect();
    (rows, col.min(cols - 1))
}

fn random_line(r: &mut Rng) -> String {
    const LETTERS: [&str; 12] = ["a", "b", "c", "dd", "e", "  ", "   ", "é", "o\u{308}", "日", "本", "x"];
    let n = [0, 3, 20, 60, 200][r.below(5)];
    (0..r.below(n + 1)).map(|_| LETTERS[r.below(LETTERS.len())]).collect()
}

#[test]
fn lines_wrap_anew_at_every_width() {
    for case in 0..400 {
        let mut r = Rng(case);
        // In half of the cases old lines have to go.
        let history = if case % 2 == 0 { 60_000 } else { 1500 + r.below(3000) };
        let mut store = Store::new(60, 30, history);
        let (cols, rows) = (2 + r.below(59), 2 + r.below(29));
        let mut term = store.term(cols, rows);
        let mut lines = vec![String::new()];
        for step in 0..12 {
            for _ in 0..r.below(12) {
                let line = random_line(&mut r);
                // Colours take room in the scrollback too.
                let style = ["", "\x1b[1m", "\x1b[7m", "\x1b[m"][r.below(4)];
                term.feed(format!("{style}{line}\x1b[m\r\n").as_bytes());
                lines.last_mut().unwrap().push_str(&line);
                lines.push(String::new());
            }
            let line = random_line(&mut r);
            term.feed(line.as_bytes());
            lines.last_mut().unwrap().push_str(&line);

            let (cols, rows) = (2 + r.below(59), 2 + r.below(29));
            term.resize(cols, rows).unwrap();
            let mut kept = all_lines(&mut term);
            while kept.last().is_some_and(String::is_empty) {
                kept.pop();
            }
            let mut all: Vec<&str> = lines.iter().map(|l| l.trim_end()).collect();
            while all.last() == Some(&"") {
                all.pop();
            }
            assert!(kept.len() <= all.len(), "case {case} step {step}");
            for (i, (k, a)) in kept.iter().zip(&all[all.len() - kept.len()..]).enumerate() {
                // The oldest line may have lost its start.
                assert!(k == a || (i == 0 && a.ends_with(k.as_str())), "case {case} step {step}: {k:?}, not {a:?}");
            }
            if case % 2 != 0 {
                continue;
            }
            let (want, col) = wrap(&lines, cols);
            let got = all_text(&mut term);
            assert_eq!(got[..want.len()], want, "case {case} step {step}");
            assert!(got[want.len()..].iter().all(String::is_empty), "case {case} step {step}");
            let cursor = term.cursor().unwrap();
            assert_eq!((cursor.row, cursor.col), (want.len() + rows - got.len() - 1, col), "case {case} step {step}");
        }
    }
}

#[test]
fn a_resize_keeps_a_cleared_screen_clear_and_a_full_one_full() {
    let mut store = Store::new(40, 20, 20_000);
    let mut term = store.term(20, 10);
    (0..30).for_each(|i| term.feed(format!("line {i}\r\n").as_bytes()));
    term.feed(b"\x1b[H\x1b[2Jprompt");
    term.resize(30, 15).unwrap();
    assert_eq!(screen(&term)[0], "prompt");
    // A full screen takes rows back from the scrollback when it grows.
    (0..30).for_each(|i| term.feed(format!("\r\nnext {i}").as_bytes()));
    term.resize(30, 20).unwrap();
    assert_eq!(screen(&term)[0], "next 10");
    assert_eq!(term.cursor().unwrap().row, 19);
    // It gives up blank rows below the cursor first.
    term.feed(b"\x1b[H\x1b[2J1\r\n2\r\n3");
    term.resize(30, 5).unwrap();
    assert_eq!(screen(&term), ["1", "2", "3", "", ""]);
}

#[test]
fn the_other_screen_survives_a_resize() {
    let mut store = Store::new(40, 20, 20_000);
    let mut term = store.term(20, 10);
    term.feed(b"a line that is longer than twenty columns\r\n$ \x1b[?1049h\x1b[2;3Hfull\x1b[9;1Hbottom");
    term.resize(40, 9).unwrap();
    assert_eq!(screen(&term)[1], "  full");
    assert_eq!(screen(&term)[8], "bottom");
    term.resize(10, 20).unwrap();
    term.feed(b"\x1b[?1049l");
    assert_eq!(screen(&term)[..6], ["a line tha", "t is longe", "r than twe", "nty column", "s", "$"]);
    let c = term.cursor().unwrap();
    assert_eq!((c.col, c.row), (2, 5));
}

// -- Any input

/// Every wide character has both halves.
fn check(term: &Terminal) {
    let (cols, rows) = term.size();
    let mut row = Row::new();
    for y in 0..rows {
        term.row(y, &mut row);
        assert!(row.cells().len() <= cols);
        for x in 0..row.cells().len() {
            if row.cells()[x].is_wide() {
                assert!(row.cells().get(x + 1).is_some_and(|c| c.is_spacer()), "half at {x}, {y}");
            }
            if row.cells()[x].is_spacer() {
                assert!(x > 0 && row.cells()[x - 1].is_wide(), "other half at {x}, {y}");
            }
        }
    }
    if let Some(c) = term.cursor() {
        assert!(c.col < cols && c.row < rows);
    }
}

#[test]
fn no_input_does_harm_and_its_pieces_do_not_matter() {
    for case in 0..1500 {
        let mut r = Rng(case);
        let (cols, rows) = (2 + r.below(40), 2 + r.below(20));
        let history = [0, 3, 100, 5000][r.below(4)];
        let (mut a, mut b) = (Store::new(50, 25, history), Store::new(50, 25, history));
        let marks = [0, 1, 5, 64][r.below(4)];
        a.marks.truncate(marks);
        b.marks.truncate(marks);
        let (mut a, mut b) = (a.term(cols, rows), b.term(cols, rows));
        for _ in 0..40 {
            let mut bytes = Vec::new();
            (0..r.below(8)).for_each(|_| wild(&mut r, &mut bytes));
            a.feed(&bytes);
            let mut rest = &bytes[..];
            while !rest.is_empty() {
                let (now, later) = rest.split_at(1 + r.below(rest.len().min(9)));
                b.feed(now);
                rest = later;
            }
            check(&a);
            assert_eq!(screen(&a), screen(&b), "case {case}: {:?}", String::from_utf8_lossy(&bytes));
            assert_eq!((a.cursor(), a.title(), a.replies()), (b.cursor(), b.title(), b.replies()), "case {case}");
            match r.below(12) {
                0 => {
                    let (cols, rows) = (2 + r.below(49), 2 + r.below(24));
                    a.resize(cols, rows).unwrap();
                    b.resize(cols, rows).unwrap();
                    check(&a);
                }
                1 => {
                    a.scroll_view(r.below(30) as isize - 10);
                    a.select(r.below(rows), r.below(cols), [Unit::Cell, Unit::Word, Unit::Line][r.below(3)]);
                    a.select_to(r.below(rows), r.below(cols));
                    a.copy_selection(&mut String::new()).unwrap();
                    check(&a);
                    a.view_end();
                }
                2 => {
                    a.clear_replies();
                    b.clear_replies();
                }
                _ => {}
            }
        }
    }
}

/// Whoever has little time for it at once sees the same in the end.
#[test]
fn work_can_stop_anywhere() {
    for case in 0..600 {
        let mut r = Rng(case);
        let (cols, rows) = (2 + r.below(40), 2 + r.below(20));
        let (mut a, mut b) = (Store::new(50, 25, 5000), Store::new(50, 25, 5000));
        let (mut a, mut b) = (a.term(cols, rows), b.term(cols, rows));
        for _ in 0..40 {
            let mut bytes = Vec::new();
            (0..r.below(8)).for_each(|_| wild(&mut r, &mut bytes));
            a.feed(&bytes);
            let mut rest = &bytes[..];
            assert_eq!(b.feed_some(rest, &mut 0), 0);
            while !rest.is_empty() {
                let before = 1 + r.below(100) as u32;
                let mut work = before;
                let took = b.feed_some(rest, &mut work);
                // None are taken if a character that was cut in two needs it all.
                assert!(work < before, "it gets on, and each step counts");
                assert!(took == rest.len() || work == 0, "it stops for no other reason");
                rest = &rest[took..];
            }
            assert_eq!(screen(&a), screen(&b), "case {case}: {:?}", String::from_utf8_lossy(&bytes));
            assert_eq!((a.cursor(), a.title(), a.replies()), (b.cursor(), b.title(), b.replies()), "case {case}");
        }
    }
}

/// "Again" writes what the same character written so many times would.
#[test]
fn repeating_is_writing() {
    for case in 0..4000 {
        let mut r = Rng(case);
        let (cols, rows) = (2 + r.below(20), 2 + r.below(6));
        let (mut a, mut b) = (Store::new(50, 25, 5000), Store::new(50, 25, 5000));
        let (mut a, mut b) = (a.term(cols, rows), b.term(cols, rows));
        let mut start = Vec::new();
        (0..r.below(12)).for_each(|_| wild(&mut r, &mut start));
        // Out of whatever has begun, and into insert mode mostly.
        start.extend(b"\x18\x1b(B\x0f");
        start.extend([&b"\x1b[4h"[..], b"\x1b[4h\x1b[?7l", b"\x1b[4h\x1b[?7h", b"\x1b[4l"][r.below(4)]);
        start.extend(format!("\x1b[{};{}H", 1 + r.below(rows), 1 + r.below(cols)).bytes());
        a.feed(&start);
        b.feed(&start);
        let (c, wide) = [("x", 1), ("日", 2), ("ü", 1)][r.below(3)];
        // A screen full at most.
        let n = 1 + r.below(cols / wide * rows);
        a.feed(format!("{c}\x1b[{n}b").as_bytes());
        b.feed(c.repeat(1 + n).as_bytes());
        check(&a);
        let what = format!("case {case}: {n} times {c} in {cols} x {rows}");
        assert_eq!((screen(&a), a.cursor()), (screen(&b), b.cursor()), "{what}");
        assert_eq!(all_lines(&mut a), all_lines(&mut b), "{what}");
    }
}

/// Of no sequence can a parameter make more than some screens full of work.
#[test]
fn no_sequence_costs_more_than_some_screens() {
    let (cols, rows) = (80, 28);
    let states = ["", "\x1b[?1049h", "\x1b[2;27r\x1b[?6h", "\x1b[4h"];
    for (state, c) in states.iter().flat_map(|s| ["x", "日", "e\u{301}"].map(|c| (s, c))) {
        for last in 0x40..0x7f_u8 {
            for mark in ["", "?"] {
                let mut store = Store::new(cols, rows, 20_000);
                let mut term = store.term(cols, rows);
                term.feed(format!("{}{state}\x1b[5;5H{c}", c.repeat(cols * rows)).as_bytes());
                for _ in 0..3 {
                    let mut work = u32::MAX;
                    term.feed_some(format!("\x1b[{mark}65535{}", last as char).as_bytes(), &mut work);
                    let spent = (u32::MAX - work) as usize;
                    assert!(spent <= 8 * cols * rows, "{spent} for {mark}{}, {c}, {state:?}", last as char);
                }
            }
        }
    }
}

/// Damaged recordings: closer to what a broken connection makes.
#[test]
fn damaged_recordings_do_no_harm() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data");
    let files = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
    for path in files.filter(|p| p.extension().is_some_and(|e| e == "rec")) {
        let good = std::fs::read(&path).unwrap();
        for case in 0..60 {
            let mut r = Rng(case);
            let mut bytes = good.clone();
            for _ in 0..1 + r.below(100) {
                let at = r.below(bytes.len());
                match r.below(3) {
                    0 => bytes[at] = r.next() as u8,
                    1 => drop(bytes.drain(at..(at + r.below(40)).min(bytes.len()))),
                    _ => bytes.insert(at, r.next() as u8),
                }
            }
            let mut store = Store::new(80, 33, 3000);
            let mut term = store.term(40 + r.below(41), 10 + r.below(24));
            for piece in bytes.chunks(1000) {
                term.feed(piece);
                check(&term);
            }
        }
    }
}

// -- Damage

#[test]
fn drawing_only_the_damage_gives_the_same_picture() {
    const W: usize = 30 * 4;
    const H: usize = 12 * 8;
    let look = Look::new(&F4X8, 0, 0);
    let mut drawn = 0;
    for case in 0..300 {
        let mut r = Rng(case);
        let mut store = Store::new(30, 12, 2000);
        let mut term = store.term(30, 12);
        let mut kept = vec![0; W / 8 * H];
        for step in 0..60 {
            let mut bytes = Vec::new();
            match r.below(10) {
                0 => term.scroll_view(r.below(20) as isize - 8),
                1 => term.select(r.below(12), r.below(30), [Unit::Cell, Unit::Word, Unit::Line][r.below(3)]),
                2 => term.select_to(r.below(12), r.below(30)),
                3 => term.clear_selection(),
                _ => wild(&mut r, &mut bytes),
            }
            term.feed(&bytes);
            let rows = term.take_damage();
            drawn += rows.iter().count();
            term.draw(rows, &look, &mut Bitmap::new(&mut kept, W, H).unwrap());
            let mut fresh = vec![0; W / 8 * H];
            term.draw(Rows::ALL, &look, &mut Bitmap::new(&mut fresh, W, H).unwrap());
            assert!(kept == fresh, "case {case} step {step}: {:?}", String::from_utf8_lossy(&bytes));
        }
    }
    // Otherwise "everything, always" would pass.
    assert!(drawn < 300 * 60 * 12 / 2, "{drawn} rows drawn");
}

#[test]
fn typing_damages_one_row() {
    let mut store = Store::new(40, 20, 1000);
    let mut term = store.term(40, 20);
    term.feed(b"one\r\ntwo\r\n");
    assert_eq!(term.take_damage(), Rows::range(0, 20));
    assert!(term.take_damage().is_empty());
    term.feed(b"x");
    assert_eq!(term.take_damage(), Rows::range(2, 3));
    // Moving the cursor damages the row it left and the one it went to.
    term.feed(b"\x1b[1;1H");
    assert_eq!(term.take_damage().iter().collect::<Vec<_>>(), [0, 2]);
}

// -- Scrolling back and selecting

fn copied(term: &Terminal) -> String {
    let mut s = String::new();
    term.copy_selection(&mut s).unwrap();
    s
}

#[test]
fn selections_join_wrapped_rows() {
    let mut store = Store::new(20, 8, 4000);
    let mut term = store.term(10, 8);
    term.feed("see /usr/share/terminfo/h for it\r\n  日本語 cafe\u{301}  \r\n\r\nend".as_bytes());
    term.select(1, 2, Unit::Word);
    assert_eq!(copied(&term), "/usr/share/terminfo/h");
    term.select(2, 1, Unit::Line);
    assert_eq!(copied(&term), "see /usr/share/terminfo/h for it");
    term.select(0, 0, Unit::Cell);
    assert_eq!(copied(&term), copied(&term).trim());
    // Both halves of a wide character belong together.
    let rows = screen(&term);
    let y = rows.iter().position(|r| r.contains('日')).unwrap();
    term.select(y, 3, Unit::Cell);
    assert_eq!(copied(&term), "日");
    term.select_to(7, 9);
    assert_eq!(copied(&term), "日本語 cafe\u{301}\n\nend");
    // Backwards.
    term.select(7, 1, Unit::Cell);
    term.select_to(y, 5);
    assert_eq!(copied(&term), "本語 cafe\u{301}\n\nen");
}

#[test]
fn the_view_and_the_selection_stay_on_their_text() {
    let mut store = Store::new(20, 5, 1000);
    let mut term = store.term(20, 5);
    (0..20).for_each(|i| term.feed(format!("line {i}\r\n").as_bytes()));
    term.scroll_view(6);
    let before = screen(&term);
    term.select(2, 0, Unit::Line);
    let text = copied(&term);
    (20..30).for_each(|i| term.feed(format!("line {i}\r\n").as_bytes()));
    assert_eq!((screen(&term), copied(&term)), (before, text));
    assert_eq!(term.selected_cols(2), Some((0, 20)));
    // Until the text itself is dropped.
    (30..200).for_each(|i| term.feed(format!("line {i}\r\n").as_bytes()));
    assert!(!term.has_selection());
    assert_eq!(copied(&term), "");
    // Text that changes under a selection ends it.
    term.view_end();
    term.select(1, 0, Unit::Word);
    term.feed(b"\x1b[5;1Hx");
    assert!(term.has_selection());
    term.feed(b"\x1b[2;1Hx");
    assert!(!term.has_selection());
}

// -- Answers, title, keys

fn answer(bytes: &[u8]) -> String {
    let mut store = Store::new(80, 24, 0);
    let mut term = store.term(80, 24);
    term.feed(bytes);
    String::from_utf8(term.replies().to_vec()).unwrap()
}

#[test]
fn questions_are_answered() {
    assert_eq!(answer(b"\x1b[c"), "\x1b[?62;22c");
    assert_eq!(answer(b"\x1b[>c"), "\x1b[>1;10;0c");
    assert_eq!(answer(b"\x1b[5n"), "\x1b[0n");
    assert_eq!(answer(b"\x1b[3;7H\x1b[6n"), "\x1b[3;7R");
    assert_eq!(answer(b"\x1b[5;10r\x1b[?6h\x1b[2;2H\x1b[6n"), "\x1b[2;2R");
    assert_eq!(answer(b"\x1b[?2026$p\x1b[?25$p\x1b[?9999$p"), "\x1b[?2026;2$y\x1b[?25;1$y\x1b[?9999;0$y");
    assert_eq!(answer(b"\x1b]11;?\x07"), "\x1b]11;rgb:ffff/ffff/ffff\x07");
    assert_eq!(answer(b"\x1b[4 q\x1bP$q q\x1b\\"), "\x1bP1$r4 q\x1b\\");
    assert_eq!(answer(b"\x1b[2;9r\x1bP$qr\x1b\\"), "\x1bP1$r2;9r\x1b\\");
    assert_eq!(answer(b"\x1b[18t"), "\x1b[8;24;80t");
    // Text from outside must never come back as if it were typed.
    assert_eq!(answer(b"\x1b]2;rm -rf\x07\x1b[21t\x1b[20t\x05"), "");
    // Answers that nobody fetches do not pile up, and stay whole.
    let many = answer(&b"\x1b[6n".repeat(1000));
    assert!(many.len() <= REPLY_MAX && many.len().is_multiple_of(6));
}

#[test]
fn titles_are_kept_and_cleaned() {
    let mut store = Store::new(80, 24, 0);
    let mut term = store.term(80, 24);
    term.feed("\x1b]0;vim: a;b \u{202e}naïve\x07\x07".as_bytes());
    assert_eq!(term.title(), "vim: a;b naïve");
    assert_eq!(term.take_events(), Events { bell: true, title: true });
    assert_eq!(term.take_events(), Events::default());
    term.feed(b"\x1b[22;0;0t\x1b]2;other\x1b\\\x1b[23;0;0t");
    assert_eq!(term.title(), "vim: a;b naïve");
    term.feed(format!("\x1b]2;{}\x07", "ü".repeat(60)).as_bytes());
    assert_eq!(term.title(), "ü".repeat(TITLE_MAX / 2));
}

#[test]
fn keys_that_the_keyboard_lacks() {
    let ctrl = |c| encode(Key::Char(c), Mods::CTRL, KeyModes::default()).as_slice().to_vec();
    assert_eq!("c[\\]^_ @?".chars().flat_map(ctrl).collect::<Vec<_>>(), [3, 27, 28, 29, 30, 31, 0, 0, 127]);
    assert_eq!("2345678/".chars().flat_map(ctrl).collect::<Vec<_>>(), [0, 27, 28, 29, 30, 31, 127, 31]);
    let alt = encode(Key::Char('ü'), Mods::ALT, KeyModes::default());
    assert_eq!(alt.as_slice(), "\x1bü".as_bytes());
    assert_eq!(
        "1290-+x".chars().map(Key::function).collect::<Vec<_>>(),
        [Some(Key::F(1)), Some(Key::F(2)), Some(Key::F(9)), Some(Key::F(10)), Some(Key::F(11)), Some(Key::F(12)), None]
    );
}

#[test]
fn pasted_text_cannot_type_commands() {
    let mut store = Store::new(80, 24, 0);
    let mut term = store.term(80, 24);
    let pasted = |term: &Terminal, text: &str| {
        let mut out = Vec::new();
        term.paste(text, |b| out.extend_from_slice(b));
        String::from_utf8(out).unwrap()
    };
    assert_eq!(pasted(&term, "a\nb\r\nc\td\u{9b}é"), "a\rb\rc\tdé");
    term.feed(b"\x1b[?2004h");
    assert_eq!(pasted(&term, "x\x1b[201~\nrm"), "\x1b[200~x[201~\rrm\x1b[201~");
}

/// A character cut in two by the network, with a short one behind it: vte 0.15
/// alone loses the short one.
#[test]
fn cut_characters_lose_nothing() {
    let text = "ø ü日a👍b";
    for cut in 1..text.len() {
        let mut store = Store::new(20, 2, 0);
        let mut term = store.term(20, 2);
        term.feed(&text.as_bytes()[..cut]);
        term.feed(&text.as_bytes()[cut..]);
        assert_eq!(screen(&term)[0], text, "cut at {cut}");
    }
    let mut store = Store::new(20, 2, 0);
    let mut term = store.term(20, 2);
    [&b"a\xe6"[..], b"b\xe6\x97", b"\x1b[1mc\xf0\x9f", b"\xe6\x97", b"\xa5"].iter().for_each(|b| term.feed(b));
    assert_eq!(screen(&term)[0], "a\u{fffd}b\u{fffd}c\u{fffd}日");
}

/// The table for marks is small. When it is full, slots that no screen shows
/// are used again.
#[test]
fn marks_are_reused() {
    let mut store = Store::new(20, 4, 4000);
    store.marks.truncate(20);
    let mut term = store.term(20, 4);
    for i in 0..500u32 {
        let base = char::from_u32('a' as u32 + i % 26).unwrap();
        let mark = char::from_u32(0x300 + i % 40).unwrap();
        term.feed(format!("{base}{mark}{i}\r\n").as_bytes());
        assert_eq!(screen(&term)[if i < 3 { i as usize } else { 2 }], format!("{base}{mark}{i}"));
    }
    // The scrollback has them all.
    assert!(all_text(&mut term).iter().any(|l| l == &format!("a{}260", char::from_u32(0x300 + 20).unwrap())));
}

#[test]
fn sizes_are_checked() {
    let mut store = Store::new(40, 20, 100);
    let mut term = store.term(40, 20);
    for (cols, rows) in [(0, 0), (1, 20), (40, 1), (41, 20), (133, 2), (2, 65)] {
        assert_eq!(term.resize(cols, rows), Err(BadSize));
    }
    assert_eq!(term.resize(20, 40), Ok(()));
}
