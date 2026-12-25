//! How many key presses ten typical functions take on the device's keyboard,
//! at the least: a search over all that somebody who knows the rules could do.
//!
//! `cargo test -p hand-edit --test presses -- --nocapture` prints the table.

mod common;

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use common::*;
use hand_edit::*;

/// Typed with `alt`; `0` is `alt` and `mic`.
const ALT: &str = "#123()_-+@*456/:;'\"789?!,.0";

/// Presses in the ordinary text field, as design/tools/keycount.py counts
/// them: `alt` twice locks it, the other signs are on a sheet two presses away.
fn plain(text: &str) -> usize {
    let (mut off, mut lock) = (0, 2);
    for c in text.chars() {
        let (a, b) = match c {
            c if ALT.contains(c) => (off + 2, lock + 1),
            ' ' | '\n' | '$' => (off + 1, lock + 1),
            'a'..='z' => (off + 1, usize::MAX / 2),
            'A'..='Z' => (off + 2, usize::MAX / 2),
            _ => (off + 3, lock + 3),
        };
        (off, lock) = (a.min(b + 1), b.min(a + 2));
    }
    off
}

/// Presses for a key in the code editor.
fn cost(c: char) -> usize {
    match c {
        'a'..='z' | ' ' | '\n' | '$' | '\x08' => 1,
        _ => 2,
    }
}

/// From design/tools/keycount.py, to compare with its 163.
const TEN: &str = "pub fn view(s) {
    let rows = [];
    for h in s.habits {
        let done = h.last == clock::today();
        rows.push(ui::row(h.name).ticked(done));
    }
    let list = ui::list(rows).tick(flip);
    ui::page(\"Habits\", [list])
        .button(\"Add\", add)
}";

const FUNCTIONS: [(&str, &str); 10] = [
    ("start", "pub fn start() {\n    #{ n: 0 }\n}"),
    ("count", "fn count(s) {\n    s.n += 1;\n}"),
    (
        "view",
        "pub fn view(s) {\n    ui::page(\"Counter\", [ui::text(s.n).big()])\n        .button(\"Count\", count)\n        \
         .button(\"Reset\", reset)\n}",
    ),
    ("streak", "fn streak(h) {\n    if h.last < clock::today() - 1 {\n        return 0;\n    }\n    h.days\n}"),
    (
        "add",
        "async fn add(s) {\n    let name = ui::input(\"New habit\", \"\").await?;\n    \
         s.habits.push(#{ name, days: 0, last: 0 });\n}",
    ),
    (
        "flip",
        "fn flip(s, i) {\n    let h = s.habits[i];\n    if h.last == clock::today() {\n        h.days -= 1;\n    } else {\n        \
         h.days += 1;\n    }\n}",
    ),
    ("sum", "fn sum(list) {\n    let total = 0;\n    for x in list {\n        total += x;\n    }\n    total\n}"),
    (
        "name",
        "fn name(kind) {\n    match kind {\n        0 => \"none\",\n        1 => \"one\",\n        _ => `${kind} pieces`,\n    }\n}",
    ),
    (
        "draw",
        "fn draw(s, c) {\n    c.frame(60, 72, 120, 120);\n    if s.n % 2 == 1 {\n        c.disc(120, 132, 10);\n    }\n}",
    ),
    (
        "main",
        "pub fn main() {\n    let big = [1, 5, 9].iter().filter(|n| n > 3).collect();\n    println!(\"{:?}\", big);\n}",
    ),
];

/// What the typist wants next, if the text before the caret is on the way to
/// the function.
fn next(before: &str, want: &str) -> Option<char> {
    if let Some(rest) = want.strip_prefix(before) {
        return Some(rest.chars().next().unwrap_or('\n'));
    }
    let done = before.trim_end();
    let blank = before[done.len()..].contains('\n');
    // Blanks that will go, or become fewer.
    if let Some(rest) = want.strip_prefix(done)
        && (rest.starts_with('\n') || rest.starts_with([')', ']']))
    {
        return rest
            .trim_start()
            .chars()
            .next()
            .filter(|&c| !blank || c == '}' || c == ')' || c == ']')
            .or((!blank).then_some('\n'));
    }
    // A semicolon that will go: before a dot, and at the end of a block.
    if let Some(rest) = done.strip_suffix(';').and_then(|d| want.strip_prefix(d))
        && blank
        && rest.trim_start().starts_with(['.', '}'])
    {
        return rest.trim_start().chars().next();
    }
    // An `else` that will go up to the brace.
    let (above, line) = before.rsplit_once('\n')?;
    let rest = want.strip_prefix(above.trim_end())?.strip_prefix(" else")?;
    let line = line.trim_start();
    "else".strip_prefix(line)?.chars().next().filter(|_| !rest.is_empty())
}

fn replay<'s>(store: &'s mut Store, around: &str, keys: &str, names: bool) -> Editor<'s> {
    let mut e = store.with(around);
    e.go(Move::End, false);
    e.assist.modules = MODULES;
    for k in keys.chars() {
        if k == '\n' {
            let mut c = Completer::new();
            if names {
                c.start(&mut e, API);
                while !c.is_done() {
                    c.step(&mut e, API, 1 << 16);
                }
            }
            if names { c.enter(&mut e, API).unwrap() } else { e.enter().unwrap() }
        } else if k == '\x08' {
            e.backspace();
        } else {
            e.type_char(k).unwrap();
        }
    }
    e
}

/// The fewest presses, and the keys.
fn code(want: &str, around: &str, names: bool) -> (usize, String) {
    let mut store = Store::sized(4000, 200, 4000, 100);
    let mut queue = BinaryHeap::from([(Reverse(0), String::new())]);
    let mut seen = HashMap::new();
    while let Some((Reverse(n), keys)) = queue.pop() {
        let e = replay(&mut store, around, &keys, names);
        let all = text(&e);
        let now = &all[around.len()..];
        if now.trim_end() == want {
            return (n, keys);
        }
        let Some(caret) = e.caret().checked_sub(around.len()) else { continue };
        if seen.insert((now.to_string(), caret, keys.ends_with('"')), ()).is_some() {
            continue;
        }
        let Some(c) = next(&now[..caret], want) else { continue };
        let mut then = vec![c, '\n'];
        // Signs that stand for others, and a step to the left.
        match c {
            '=' => then.push('$'),
            ':' => then.push('.'),
            _ if now[..caret].ends_with("  ") => then.push('\x08'),
            _ => {}
        }
        then.dedup();
        for k in then {
            queue.push((Reverse(n + cost(k)), format!("{keys}{k}")));
        }
    }
    panic!("no way to {want:?}");
}

#[test]
fn ten_functions_take_few_presses() {
    let mut sums = [0; 4];
    let row = |name: &str, n: [usize; 4]| println!("{name:8}{}", n.map(|n| format!("{n:9}")).concat());
    println!("           signs    plain     help    names");
    for (i, (name, want)) in FUNCTIONS.into_iter().chain([("ten", TEN)]).enumerate() {
        // The other functions are in the file, as they are when one works.
        let around: String = FUNCTIONS.iter().filter(|f| f.0 != name).map(|f| format!("{}\n\n", f.1)).collect();
        let around = if i < FUNCTIONS.len() { around.as_str() } else { "" };
        let (all, keys) = code(want, around, true);
        let n = [want.len(), plain(want), code(want, "", false).0, all];
        row(name, n);
        println!("        {keys:?}");
        if i < FUNCTIONS.len() {
            sums.iter_mut().zip(n).for_each(|(s, n)| *s += n);
        } else {
            assert_eq!(n[1], 333);
        }
    }
    row("all", sums);
    assert!(sums[2] * 100 < sums[1] * 75 && sums[3] * 100 < sums[1] * 60, "{sums:?}");
}
