//! Random work, compared with a slow and obvious second version: a string, and
//! a copy of it for every step to undo.

mod common;

use common::*;
use hand_edit::lex::{Class, Lexer};
use hand_edit::*;
use hand_term::{Grid, MAX_ROWS, Row};

/// How many rounds; set `ROUNDS` for a longer run.
fn rounds(n: usize) -> usize {
    std::env::var("ROUNDS").ok().and_then(|s| s.parse().ok()).unwrap_or(n)
}

#[derive(Clone)]
struct Model {
    text: String,
    anchor: usize,
    caret: usize,
}

impl Model {
    fn selection(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn insert(&mut self, s: &str) {
        let r = self.selection();
        self.text.replace_range(r.clone(), s);
        (self.anchor, self.caret) = (r.start + s.len(), r.start + s.len());
    }

    fn starts(&self) -> Vec<usize> {
        std::iter::once(0).chain(self.text.match_indices('\n').map(|m| m.0 + 1)).collect()
    }

    fn go(&mut self, m: Move, select: bool) {
        let t = &self.text;
        let r = self.selection();
        let line = t[..self.caret].rfind('\n').map_or(0, |i| i + 1);
        let end = t[self.caret..].find('\n').map_or(t.len(), |i| self.caret + i);
        let word = |c: char| c == '_' || c.is_alphanumeric();
        let to = match m {
            Move::Left if !select && !r.is_empty() => r.start,
            Move::Right if !select && !r.is_empty() => r.end,
            Move::Left => t[..self.caret].char_indices().last().map_or(0, |c| c.0),
            Move::Right => t[self.caret..].chars().next().map_or(self.caret, |c| self.caret + c.len_utf8()),
            Move::LineEnd => end,
            Move::LineStart => {
                let first = line + t[line..end].len() - t[line..end].trim_start_matches([' ', '\t']).len();
                if first == self.caret { line } else { first }
            }
            Move::Start => 0,
            Move::End => t.len(),
            Move::WordRight => {
                let rest = &t[self.caret..];
                let c = rest.chars().next().unwrap_or(' ');
                let same = |d: char| !d.is_whitespace() && word(d) == word(c);
                let after = rest.trim_start_matches(same).trim_start();
                t.len() - after.len()
            }
            Move::WordLeft => {
                let before = t[..self.caret].trim_end();
                match before.chars().last() {
                    None => 0,
                    Some(c) => before.trim_end_matches(|d: char| !d.is_whitespace() && word(d) == word(c)).len(),
                }
            }
            _ => unreachable!(),
        };
        self.caret = to;
        if !select {
            self.anchor = to;
        }
    }
}

/// Tokens of the whole text, line by line.
fn tokens(e: &Editor) -> Vec<(Class, usize, usize)> {
    (0..e.text().lines()).flat_map(|l| Lexer::line(e.text(), l)).map(|t| (t.class, t.start, t.end)).collect()
}

#[track_caller]
fn check(e: &Editor, m: &Model) {
    assert_eq!(text(e), m.text);
    assert_eq!((e.caret(), e.selection()), (m.caret, m.selection()));
    let starts = m.starts();
    assert_eq!(e.text().lines(), starts.len());
    for (i, &s) in starts.iter().enumerate() {
        assert_eq!(e.text().start(i), s);
        assert_eq!(e.text().end(i), starts.get(i + 1).map_or(m.text.len(), |s| s - 1));
        assert_eq!(e.text().line_of(s), i);
        assert_eq!(e.text().line_of(e.text().end(i)), i);
    }
}

/// The highlighting is what it would be for a text that was just loaded.
fn check_tokens(e: &mut Editor) {
    while !e.work(100) {}
    let mut store = Store::new();
    let mut fresh = store.with(&text(e));
    while !fresh.work(1 << 20) {}
    assert_eq!(tokens(e), tokens(&fresh), "{:?}", text(e));
}

#[test]
fn commands_do_what_the_model_does() {
    use Move::*;
    let moves = [Left, Right, WordLeft, WordRight, LineStart, LineEnd, Start, End];
    let mut r = Rng(1);
    for round in 0..rounds(150) {
        // Often with too little memory for everything.
        let small = round % 3 == 2;
        let (bytes, lines, undo) = if small { (600, 40, 700) } else { (60_000, 9000, 400_000) };
        let mut store = Store::sized(bytes, lines, undo, 64);
        let mut e = store.with("");
        let mut m = Model { text: String::new(), anchor: 0, caret: 0 };
        // Before and after each step.
        let (mut past, mut future) = (Vec::<(Model, Model)>::new(), Vec::<(Model, Model)>::new());
        for _ in 0..200 {
            let before = m.clone();
            let n = r.below(12);
            let s = source(&mut r, n);
            let mut changes = true;
            let what = r.below(16);
            let done = match what {
                0..=4 => {
                    m.insert(&s);
                    e.insert(&s)
                }
                5 => {
                    let (a, b) = (e.text().floor(r.below(m.text.len() + 1)), e.text().floor(r.below(m.text.len() + 1)));
                    let (a, b) = (a.min(b), a.max(b));
                    m.text.replace_range(a..b, &s);
                    (m.caret, m.anchor) = (a + s.len(), a + s.len());
                    e.replace(a..b, &s)
                }
                6 | 7 => {
                    // Keys of one kind are one step, which the model does not
                    // know: end each.
                    if m.selection().is_empty() {
                        m.go(if n.is_multiple_of(2) { Right } else { WordLeft }, true);
                    }
                    m.insert("");
                    if n.is_multiple_of(2) {
                        e.delete()
                    } else {
                        e.delete_word_left()
                    }
                    e.pause();
                    Ok(())
                }
                8 | 9 if r.below(4) == 0 => {
                    changes = false;
                    let can = !past.is_empty();
                    let undone = e.undo();
                    if let Some(p) = past.pop().filter(|_| undone) {
                        m = p.0.clone();
                        future.push(p);
                    } else {
                        // Only a small memory forgets.
                        assert!(small || !can);
                        past.clear();
                    }
                    Ok(())
                }
                10 if r.below(3) == 0 => {
                    changes = false;
                    let can = e.redo();
                    assert_eq!(can, !future.is_empty());
                    if let Some(f) = future.pop() {
                        m = f.1.clone();
                        past.push(f);
                    }
                    Ok(())
                }
                11 => {
                    changes = false;
                    let at = e.text().floor(r.below(m.text.len() + 1));
                    let select = n.is_multiple_of(2);
                    m.caret = at;
                    if !select {
                        m.anchor = at;
                    }
                    e.go_to(at, select);
                    Ok(())
                }
                _ => {
                    changes = false;
                    let way = r.pick(&moves);
                    m.go(way, n.is_multiple_of(3));
                    e.go(way, n.is_multiple_of(3));
                    Ok(())
                }
            };
            if done.is_err() {
                assert!(small);
                // Nothing at all happened.
                m = before.clone();
            }
            if changes && before.text == m.text && text(&e) == m.text {
                // Whether that was a step is not told apart here.
                check(&e, &m);
                e.clear();
                e.load(&m.text).unwrap();
                e.go_to(m.anchor, false);
                e.go_to(m.caret, true);
                past.clear();
                future.clear();
            } else if changes {
                past.push((before.clone(), m.clone()));
                future.clear();
            }
            if (e.caret(), e.selection()) != (m.caret, m.selection()) {
                println!("{what} {n} {round}, before {} {}, past {}", before.anchor, before.caret, past.len());
            }
            check(&e, &m);
            e.work(r.below(40));
        }
        check_tokens(&mut e);
    }
}

/// Presses any keys at all, with all the help switched on.
#[allow(clippy::unit_arg)]
fn any_key(e: &mut Editor, v: &View, r: &mut Rng) {
    use Move::*;
    // A full memory refuses, which is fine.
    _ = match r.below(40) {
        0..=14 => {
            let s = r.pick(PIECES);
            s.chars().try_for_each(|c| e.type_char(c))
        }
        15 => e.type_symbol((b'a' + r.below(26) as u8) as char),
        16..=20 => e.enter(),
        21 => e.new_line(),
        22..=25 => Ok(e.backspace()),
        26 => Ok(e.delete()),
        27 => Ok(e.delete_lines()),
        28 => e.indent(),
        29 => Ok(e.outdent()),
        30 => e.toggle_comment(),
        31 => Ok(e.select_more()),
        32 => {
            let n = r.below(9);
            let s = source(r, n);
            e.insert(&s)
        }
        33 => Ok(v.go(e, r.below(9) as isize - 4, r.below(4) == 0)),
        34 => {
            let at = r.below(e.text().len() + 2);
            Ok(e.go_to(at, r.below(3) == 0))
        }
        35 => e.replace_all(r.pick(PIECES), r.pick(PIECES), Find::default()).map(|_| ()),
        36 => {
            let mut c = Completer::new();
            c.start(e, TABLE);
            c.step(e, TABLE, r.below(500));
            let n = r.below(3);
            c.accept(e, TABLE, n)
        }
        37 => {
            call(e, TABLE);
            if r.below(2) == 0 { e.tidy() } else { next_argument(e, TABLE).map(|_| ()) }
        }
        _ => {
            let ways = [Left, Right, Up, Down, WordLeft, WordRight, LineStart, LineEnd, BlockUp, BlockDown, Bracket];
            Ok(e.go(r.pick(&ways), r.below(3) == 0))
        }
    };
}

const fn entry(path: &'static str, args: &'static str, method: bool) -> Entry<'static> {
    Entry { path, args, gives: "", help: "", method }
}

const TABLE: &[Entry] = &[
    entry("name", "()", false),
    entry("name::b", "(x)", false),
    entry("Vec::push", "(value)", true),
    entry("println!", "(...)", false),
];

#[test]
fn all_keys_can_be_undone_and_redone() {
    let mut r = Rng(2);
    for round in 0..rounds(150) {
        let mut store = Store::sized(60_000, 9000, 900_000, 64);
        let n = r.below(60);
        let start = source(&mut r, n);
        let mut e = store.with(&start);
        let v = View::new(30, 10);
        for _ in 0..80 {
            any_key(&mut e, &v, &mut r);
            e.work(r.below(60));
        }
        // This may type the last key again without help. From there on undo
        // and redo are exact.
        e.undo();
        if e.can_redo() {
            e.redo();
        }
        let end = (text(&e), e.is_modified());
        check_tokens(&mut e);
        let mut back = 0;
        while e.undo() {
            back += 1;
            assert!(e.can_redo());
        }
        assert_eq!(text(&e), start, "round {round}");
        assert!(!e.is_modified());
        check_tokens(&mut e);
        let mut on = 0;
        while e.redo() {
            on += 1;
        }
        assert_eq!((on, text(&e), e.is_modified()), (back, end.0, end.1));
    }
}

#[test]
fn a_full_memory_does_no_harm() {
    let mut r = Rng(3);
    for _ in 0..rounds(150) {
        let sizes = (300 + r.below(600), 5 + r.below(30), r.below(400), r.below(100));
        let mut store = Store::sized(sizes.0, sizes.1, sizes.2, sizes.3);
        let mut e = store.with("");
        let v = View::new(12, 5);
        for _ in 0..200 {
            any_key(&mut e, &v, &mut r);
            if r.below(20) == 0 {
                e.undo();
            }
            assert!(e.text().len() <= sizes.0 && e.text().lines() <= sizes.1);
            assert_eq!(e.caret(), e.text().floor(e.caret()));
            assert_eq!(e.selection().start, e.text().floor(e.selection().start));
        }
        check_tokens(&mut e);
    }
}

/// The rows of a frame as text with styles.
fn picture(v: &View, e: &Editor) -> Vec<Vec<(char, u8)>> {
    let f = v.frame(e);
    let mut row = Row::new();
    let (cols, rows) = f.size();
    let picture = (0..rows).map(|y| {
        f.row(y, &mut row);
        assert!(row.cells().len() <= cols, "{:?}", row.cells());
        let mut cells: Vec<(char, u8)> = row.cells().iter().map(|c| (c.ch(), c.style().bits())).collect();
        if let Some(c) = f.cursor().filter(|c| c.row == y) {
            assert!(c.col < cols, "{c:?} {:?} {:?}", row.cells().iter().map(|c| c.ch()).collect::<String>(), v.wrap);
            cells.push(('‸', c.col as u8));
        }
        for x in 0..cells.len() {
            cells.extend(row.marks(x).map(|m| (m, x as u8)));
        }
        cells
    });
    picture.collect()
}

#[test]
fn drawing_only_changed_rows_gives_the_whole_picture() {
    let mut r = Rng(4);
    for round in 0..rounds(200) {
        let mut store = Store::sized(60_000, 9000, 9000, 64);
        let n = r.below(400);
        let start = source(&mut r, n);
        let mut e = store.with(&start);
        let (cols, rows) = (r.pick(&[8, 13, 30, 40, 48, 80]), 1 + r.below(30));
        let mut v = View::new(cols, rows);
        v.wrap = round % 3 > 0;
        v.numbers = round % 2 > 0;
        let mut seen = vec![Vec::new(); MAX_ROWS];
        for _ in 0..80 {
            if r.below(4) == 0 {
                v.scroll(&e, r.below(20) as isize - 10);
            } else {
                any_key(&mut e, &v, &mut r);
            }
            let changed = v.update(&mut e);
            let now = picture(&v, &e);
            for (y, row) in now.iter().enumerate() {
                if changed.contains(y) {
                    seen[y] = row.clone();
                }
                assert_eq!(&seen[y], row, "row {y}, wrap {}", v.wrap);
            }
            // Work that waited can change the look, never the place.
            if !e.work(r.below(300)) || r.below(2) == 0 {
                let changed = v.update(&mut e);
                let now = picture(&v, &e);
                (0..rows).filter(|&y| changed.contains(y)).for_each(|y| seen[y] = now[y].clone());
            }
            check_places(&v, &e, rows);
        }
    }
}

/// The rows hold the text without gaps, and the caret is where it belongs.
fn check_places(v: &View, e: &Editor, rows: usize) {
    let places: Vec<_> = (0..rows).map_while(|y| v.bytes(y)).collect();
    for w in places.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        assert!(b.start == a.end || b.start == a.end + 1 && e.text().byte(a.end) == b'\n', "{places:?}");
        assert!(b.start > a.start || a.is_empty());
    }
    if let Some(c) = v.frame(e).cursor() {
        let row = &places[c.row];
        assert!(row.start <= e.caret() && e.caret() <= row.end);
        assert_eq!(e.caret(), e.text().floor(e.caret()));
        // Marks above a letter take no column of their own.
        if e.text().char_at(e.caret()) != Some('\u{301}') {
            let at = v.at(e, c.col, c.row);
            let marks = e.text().parts(e.caret().min(at)..at).concat();
            assert!(at >= e.caret() && marks.chars().skip(1).all(|c| c == '\u{301}'), "{at} {}", e.caret());
        }
    }
}

#[test]
fn the_caret_is_always_to_be_seen() {
    let mut r = Rng(5);
    for _ in 0..rounds(100) {
        let mut store = Store::new();
        let n = r.below(900);
        let mut e = store.with(&source(&mut r, n));
        let mut v = View::new(r.pick(&[10, 30, 40]), 1 + r.below(24));
        v.wrap = r.below(3) > 0;
        for _ in 0..100 {
            any_key(&mut e, &v, &mut r);
            v.update(&mut e);
            assert!(v.frame(&e).cursor().is_some());
        }
    }
}

#[test]
fn a_key_redraws_one_row() {
    let mut store = Store::new();
    let body = "    let a = b(c) + 1; // d\n".repeat(200);
    let mut e = store.with(&format!("fn f() {{\n{body}}}\n"));
    let mut v = View::new(40, 21);
    e.go_line(100, 22);
    v.update(&mut e);
    for c in "xyz + 12".chars() {
        e.type_char(c).unwrap();
        assert_eq!(v.update(&mut e).iter().count(), 1, "{c}");
    }
    e.backspace();
    assert_eq!(v.update(&mut e).iter().count(), 1);
    e.go(Move::Down, false);
    assert_eq!(v.update(&mut e).iter().count(), 2);
    // Another look is another picture.
    v.style = |_| hand_term::Style::BOLD;
    assert_eq!(v.update(&mut e).iter().count(), 21);
}

#[test]
fn up_and_down_undo_each_other() {
    let mut r = Rng(6);
    for _ in 0..rounds(200) {
        let mut store = Store::new();
        let n = r.below(300);
        let mut e = store.with(&(source(&mut r, n) + "\n"));
        let v = View::new(30, 10);
        let mut rows = Vec::new();
        // All rows from the top, then the same ones back.
        for _ in 0..2000 {
            rows.push(e.caret());
            v.go(&mut e, 1, false);
            if e.caret() == e.text().len() {
                break;
            }
            assert!(e.caret() > *rows.last().unwrap());
        }
        while let Some(at) = rows.pop() {
            v.go(&mut e, -1, false);
            assert_eq!(e.caret(), at);
        }
    }
}

#[test]
fn finding_and_replacing_agree_with_the_standard_library() {
    let mut r = Rng(7);
    let case = Find { case: true, word: false };
    for _ in 0..rounds(400) {
        let mut store = Store::sized(30_000, 3000, 60_000, 0);
        let n = r.below(200);
        let s = source(&mut r, n);
        let mut e = store.with(&s);
        // The gap somewhere inside.
        e.go_to(r.below(s.len() + 1), false);
        e.work(1 << 20);
        let (what, new) = (r.pick(PIECES), r.pick(PIECES));
        let want: Vec<usize> = s.match_indices(what).map(|m| m.0).collect();
        let mut got = Vec::new();
        let mut at = 0;
        while let Some(f) = e.find(what, at, case) {
            got.push(f.start);
            at = f.end;
        }
        assert_eq!(got, want);
        assert_eq!(e.count(what, case, usize::MAX), want.len());
        assert_eq!(e.find_back(what, s.len(), case).map(|f| f.start), s.rfind(what));
        // Without regard to size, for ASCII.
        let small = e.count(what, Find::default(), usize::MAX);
        if s.is_ascii() {
            assert_eq!(small, s.to_lowercase().matches(&what.to_lowercase()).count());
        }
        assert_eq!(e.replace_all(what, new, case), Ok(want.len()));
        assert_eq!(text(&e), s.replace(what, new));
        if !want.is_empty() {
            assert!(e.undo());
        }
        assert_eq!(text(&e), s);
    }
}

#[test]
fn whole_words_and_the_other_direction() {
    let mut store = Store::new();
    let mut e = store.with("list lister List\nlist");
    let word = Find { case: false, word: true };
    assert_eq!(e.count("list", word, 99), 3);
    assert!(e.find_next("list", word));
    assert_eq!(e.selection(), 0..4);
    assert!(e.find_next("list", word));
    assert_eq!(e.selection(), 12..16);
    assert!(e.find_previous("list", word));
    assert_eq!(e.selection(), 0..4);
    assert!(e.find_previous("list", word));
    assert_eq!(e.selection(), 17..21);
    assert_eq!(e.replace_next("list", "row", word), Ok(true));
    assert_eq!((text(&e).as_str(), e.selection()), ("list lister List\nrow", 0..4));
    assert!(!e.find_next("nothing", word));
}
