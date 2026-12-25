//! The functions and their descriptions in `docs/rune/api` against each
//! other, in both directions, and every example there on the engine.

use hand_reference::{FILE, Memory, Reference};
use hand_rune::pc::{Stage, run};
use hand_rune::sample::Hand;
use hand_rune::{Setup, declarations};
use hand_rune_abi::calls::Permissions;
use hand_rune_abi::host::Asked;
use hand_rune_abi::msg::{Act, Trouble};
use hand_rune_abi::page::Part;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

struct Entry {
    file: String,
    asks: Option<String>,
    /// How many there are.
    examples: usize,
}

/// All entries, by their declaration.
fn entries() -> BTreeMap<String, Entry> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/rune/api");
    let mut all = BTreeMap::new();
    for f in std::fs::read_dir(dir).unwrap() {
        let path = f.unwrap().path();
        if path.extension().is_none_or(|e| e != "md") {
            continue;
        }
        let file = path.file_stem().unwrap().to_str().unwrap().to_owned();
        let text = std::fs::read_to_string(&path).unwrap();
        let mut now: Option<String> = None;
        for line in text.lines() {
            if let Some(kind) = line.strip_prefix("```") {
                // The end of one has no language.
                if kind.starts_with("rune")
                    && let Some(e) = now.as_ref().and_then(|n: &String| all.get_mut(n))
                {
                    let e: &mut Entry = e;
                    e.examples += 1;
                }
            } else if let Some(head) = line.strip_prefix("## ") {
                now = (!head.starts_with("type ")).then(|| head.trim().to_owned());
                if let Some(n) = &now {
                    let new = Entry { file: file.clone(), asks: None, examples: 0 };
                    assert!(all.insert(n.clone(), new).is_none(), "{n} is there twice");
                }
            } else if let Some(asks) = line.strip_prefix("Asks: ")
                && let Some(e) = now.as_ref().and_then(|n| all.get_mut(n))
            {
                e.asks = Some(asks.trim().to_owned());
            }
        }
    }
    all
}

#[test]
fn every_function_is_described_and_every_description_has_a_function() {
    let described = entries();
    let made: BTreeMap<_, _> = declarations().map(|(line, p)| (line, p.map(|p| p.name().to_owned()))).collect();
    assert_eq!(made.len(), declarations().count(), "a function is there twice");
    let missing: Vec<_> = made.keys().filter(|m| !described.contains_key(**m)).collect();
    let invented: Vec<_> = described.keys().filter(|d| !made.contains_key(d.as_str())).collect();
    assert!(missing.is_empty() && invented.is_empty(), "not described: {missing:#?}\nnot there: {invented:#?}");
    for (line, asks) in &made {
        let e = &described[*line];
        assert_eq!(e.asks, *asks, "permission of {line}");
        assert!(line.trim_start_matches("async ").starts_with(&format!("{}::", e.file)), "{line} is in {}.md", e.file);
        assert!(e.examples > 0, "{line} has no example");
    }
    assert!(made.len() > 100);
}

/// Uses everything that a page offers, once.
fn use_page(s: &mut Stage<'_>) {
    let mut acts = vec![];
    if let Some((p, _)) = s.session.page() {
        acts.extend((0..p.buttons.len()).map(|i| Act::Button(i as u8)));
        acts.extend((0..p.menu.len()).map(|i| Act::Menu(i as u8)));
        acts.extend((0..p.choice.len()).map(|i| Act::Choice(i as u16)));
        acts.extend((0..p.tabs.len()).map(|i| Act::Tab(i as u8)));
        acts.push(Act::Key("a"));
        for (i, part) in p.parts.enumerate() {
            let i = i as u16;
            match part {
                Part::Field { .. } => acts.push(Act::Text(i, "Elm")),
                Part::Number { .. } => acts.push(Act::Text(i, "7")),
                Part::Switch { on, .. } => acts.push(Act::Switch(i, !on)),
                Part::Slider { to, .. } => acts.push(Act::Slider(i, to)),
                Part::Pick { .. } => acts.push(Act::Pick(i, 0)),
                Part::List(l) => {
                    if !l.rows.is_empty() {
                        acts.extend([Act::Tick(i, 0), Act::Open(i, 0)]);
                    }
                    if !l.menu.is_empty() && !l.rows.is_empty() {
                        acts.push(Act::RowMenu(i, 0, 0));
                    }
                }
                Part::Canvas { taps, drags, .. } => {
                    if taps {
                        acts.push(Act::Tap(i, 30, 40));
                    }
                    if drags {
                        acts.push(Act::Drag(i, 31, 42));
                    }
                }
                _ => {}
            }
        }
    }
    for a in acts {
        s.session.event(a);
        s.until_within(400, |s| s.session.question().is_some() || !s.session.is_working());
        answer(s);
        s.settle();
    }
}

/// The owner says yes, and enters a word.
fn answer(s: &mut Stage<'_>) {
    for _ in 0..4 {
        match s.session.question().map(|q| q.what) {
            Some(Asked::Input { .. }) => s.session.enter(Some("Oak")),
            Some(_) => s.session.agree(&mut s.hand, true),
            None => return,
        }
        s.until_within(100, |s| s.session.question().is_some());
    }
}

/// Everything that the reference on the device shows as a program: the
/// chapters about the language, Rune's own functions, and ours.
/// These show how a call fails.
const FAIL: [&str; 4] = [
    "std::bytes::Bytes::remove",
    "std::ops::Range::iter",
    "std::ops::RangeFrom::iter",
    "std::ops::RangeInclusive::iter",
];

#[test]
fn every_example_runs() {
    let r = Reference::open(FILE).unwrap();
    let mut memory = Memory::new();
    let mut all = vec![];
    for e in r.entries() {
        for x in r.page(e.id, &mut memory).unwrap().examples() {
            all.push((e.name, x.to_string()));
        }
    }
    let asks: BTreeMap<_, _> = declarations()
        .filter_map(|(line, p)| Some((line.trim_start_matches("async ").split('(').next()?, p?.name())))
        .collect();
    let mut failed = BTreeSet::new();
    let mut wrong = String::new();
    let mut asked = 0;
    run(Setup::default(), Hand::trusting(), |s| {
        for (path, source) in &all {
            s.hand = Hand::trusting();
            s.start(source).unwrap();
            let begun = s.until(|s| s.is_over() || s.session.page().is_some() || s.session.question().is_some());
            assert!(begun, "{path}: nothing happens");
            if !s.is_over() {
                answer(s);
                use_page(s);
                s.until_within(100, |s| s.is_over());
                let now = s.now();
                s.session.close(now);
                assert!(s.until(|s| s.is_over()), "{path} does not end");
            }
            for p in s.hand.problems.iter().filter(|p| p.trouble != Trouble::Warning) {
                if FAIL.contains(path) {
                    failed.insert(*path);
                    continue;
                }
                wrong += &format!("{path}\n  {:?} at line {}: {}\n", p.trouble, p.line, p.text);
            }
            // The program itself says which permission it needs.
            if let (Some(asks), Some(c)) = (asks.get(path), s.hand.compiled) {
                let names: Vec<_> = Permissions(c.uses).iter().map(|p| p.name()).collect();
                asked += 1;
                if !names.contains(asks) {
                    wrong += &format!("{path}\n  asks for {asks}, but the program says {names:?}\n");
                }
            }
        }
    });
    assert!(wrong.is_empty(), "{wrong}");
    assert_eq!(failed.len(), FAIL.len());
    assert!(all.len() > 500 && asked > 20, "{} {asked}", all.len());
}
