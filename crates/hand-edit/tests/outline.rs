//! Outline and completion.

mod common;

use common::*;
use hand_edit::*;

fn outline(e: &mut Editor) -> Vec<(Sort, u8, u32, String)> {
    let mut items = [Item::NONE; 64];
    let mut o = Outline::new();
    while !o.step(e, &mut items, 50) {}
    let name = |i: &Item| e.text().parts(i.range()).concat();
    items[..o.count()].iter().map(|i| (i.sort, i.depth, i.line, name(i))).collect()
}

#[test]
fn the_outline_lists_what_is_declared() {
    let mut store = Store::new();
    let mut e = store.with(
        "// fn no\nconst MAX = 3;\npub struct P { x, y }\n\nimpl P {\n    pub fn new() {\n        #{ s: \"fn no\" }\n    }\n\n    \
         async fn go(self) {}\n}\n\nenum E {\n    A,\n}\n\nmod m {\n    fn inner() {}\n}\npub async fn main() { let f = |x| x; }\n",
    );
    let got = outline(&mut e);
    let want = [
        (Sort::Const, 0, 1, "MAX"),
        (Sort::Struct, 0, 2, "P"),
        (Sort::Impl, 0, 4, "P"),
        (Sort::Fn, 1, 5, "new"),
        (Sort::Fn, 1, 9, "go"),
        (Sort::Enum, 0, 12, "E"),
        (Sort::Mod, 0, 16, "m"),
        (Sort::Fn, 1, 17, "inner"),
        (Sort::Fn, 0, 19, "main"),
    ];
    assert_eq!(got, want.map(|w| (w.0, w.1, w.2, w.3.to_string())));
}

#[test]
fn broken_code_has_an_outline_too() {
    let mut store = Store::new();
    let mut e = store.with("fn a( {\n    if x {\n        y(\n\nfn b) }}}\n    let\nfn\nfn c() {\nstruct\n  D\nfn d");
    let names: Vec<_> = outline(&mut e).into_iter().map(|i| (i.1, i.3)).collect();
    assert_eq!(names, ["a", "b", "c", "d"].map(|n| (0, n.to_string())));
}

const fn f(path: &'static str, args: &'static str, gives: &'static str) -> Entry<'static> {
    Entry { path, args, gives, help: "", method: false }
}

const fn m(path: &'static str, args: &'static str, gives: &'static str) -> Entry<'static> {
    Entry { path, args, gives, help: "", method: true }
}

const TABLE: &[Entry] = &[
    f("ui::page", "(title, parts)", "Page"),
    f("ui::list", "(rows)", "List"),
    f("ui::text", "(what)", "Text"),
    f("ui::line", "()", "Part"),
    f("clock::now", "()", "i64"),
    f("clock::today", "()", "i64"),
    f("println!", "(format, ...)", ""),
    // As it comes from the reference: Rune does not say what a macro takes.
    f("format!", "()", ""),
    f("assert_eq!", "()", ""),
    f("line!", "()", ""),
    f("std::cmp::min", "(a, b)", ""),
    m("Row::bold", "()", "Row"),
    m("Page::button", "(label, fn)", "Page"),
    m("List::empty", "(text)", "List"),
    m("Vec::push", "(value)", ""),
    m("Vec::len", "()", "i64"),
    m("String::len", "()", "i64"),
    m("String::push_str", "(text)", ""),
];

/// The choices at the `‸`, all of the text looked at.
fn choices(at: &str) -> Vec<String> {
    let mut store = Store::new();
    let mut e = store.with(&at.replace('‸', ""));
    e.go_to(at.find('‸').unwrap(), false);
    let mut c = Completer::new();
    c.start(&mut e, TABLE);
    while !c.is_done() {
        c.step(&mut e, TABLE, 30);
    }
    c.choices().iter().map(|c| c.name(&e, TABLE, &mut [0; complete::NAME_MAX]).to_string()).collect()
}

#[track_caller]
fn first(at: &str, want: &[&str]) {
    let got = choices(at);
    assert!(got.len() >= want.len() && got.iter().zip(want).all(|(a, b)| a == b), "{at:?}: {got:?}, not {want:?}");
}

#[test]
fn the_nearest_words_come_first() {
    first("fn f(total) {\n    let tone = 1;\n    to‸\n}", &["tone", "total"]);
    first("fn f(total) {\n    to‸\n}\nfn tower() {}\nfn top() {}", &["total", "tower", "top"]);
    first("fn f(s) {\n    for item in s {\n        it‸\n    }\n}", &["item"]);
    first("fn streak(h) {}\nfn f() {\n    st‸\n}", &["streak", "static", "struct", "std"]);
    first("fn f() {\n    re‸\n}", &["return"]);
    first("fn f(Row) {\n    r‸\n}", &["return", "Row"]);
    // Rune's unused words are not offered.
    assert_eq!(choices("fn f() {\n    ma‸\n}"), ["match"]);
}

#[test]
fn nothing_is_offered_for_new_names_and_whole_words() {
    let s = "fn total(tone) {}\nfn f() {\n    ‸\n}";
    for keys in ["let to‸", "for to‸ in a", "g(|to‸|", "g(|a, to‸", "total‸", "struct to‸", "to‸ne"] {
        assert_eq!(choices(&s.replace('‸', keys)), [""; 0], "{keys}");
    }
    assert_eq!(choices("fn total() {}\nfn a(to‸)"), [""; 0]);
    first(&s.replace('‸', "g(|a| to‸"), &["tone", "total"]);
}

#[test]
fn a_path_offers_what_it_holds() {
    first("fn f() { ui::‸ }", &["page", "list", "text", "line"]);
    first("fn f() { ui::l‸ }", &["list", "line"]);
    first("fn f() { std::‸ }", &["cmp"]);
    first("fn f() { std::cmp::‸ }", &["min"]);
    first("enum Color { Red, Green(x), }\nfn f() { Color::‸ }", &["Red", "Green"]);
    first("fn f() { P::‸ }\nimpl P {\n    fn new() { let no = 1; }\n    fn go(self) {}\n}", &["new", "go"]);
    // A name alone finds the path.
    first("fn f() { tod‸ }", &["clock::today"]);
}

#[test]
fn a_dot_offers_methods_and_fields() {
    first("fn f() {\n    let v = [];\n    v.‸\n}", &["push", "len"]);
    first("fn f() {\n    let v = \"x\";\n    v.p‸\n}", &["push_str"]);
    first("fn f() {\n    let l = ui::list(rows);\n    l.‸\n}", &["empty"]);
    // What a call gives, also at the end of the line above.
    first("fn f() { ui::page(a, b).b‸ }", &["button", "bold"]);
    first("fn f() {\n    ui::page(a, [b(c)])\n        .button(d, e)\n        .‸\n}", &["button"]);
    first("fn f(s) {\n    s.n‸\n}\nfn g(s) {\n    s.name = 1;\n}", &["name"]);
    first("fn f(s) { s.d‸ }\nfn g() { #{ days: 1 } }", &["days"]);
    first("impl P {\n    fn grow(self, n) {}\n}\nfn f(p) { p.g‸ }", &["grow"]);
    assert!(!choices("fn f(s) { let days = 1; s.d‸ }").contains(&"days".to_string()));
}

#[test]
fn nothing_is_offered_inside_text() {
    for at in
        ["fn f() { \"to‸\" }", "// to‸", "/* re‸ */", "fn f() { `re‸` }", "fn f() { 12‸ }", "fn f() { ‸ }", "fn re‸"]
    {
        assert_eq!(choices(at), [""; 0], "{at}");
    }
    first("fn f(name) { `${na‸}` }", &["name"]);
}

#[test]
fn a_choice_brings_its_brackets() {
    let accept = |at: &str| {
        let mut store = Store::new();
        let mut e = store.with(&at.replace('‸', ""));
        e.go_to(at.find('‸').unwrap(), false);
        let mut c = Completer::new();
        c.start(&mut e, TABLE);
        c.step(&mut e, TABLE, 1 << 20);
        c.accept(&mut e, TABLE, 0).unwrap();
        let s = shown(&e);
        assert!(e.undo());
        assert_eq!(shown(&e), at);
        s
    };
    assert_eq!(accept("fn f() { pri‸ }"), "fn f() { println!(\"‸\") }");
    assert_eq!(accept("fn f() { form‸ }"), "fn f() { format!(\"‸\") }");
    assert_eq!(accept("fn f() { assert_‸ }"), "fn f() { assert_eq!(‸) }");
    assert_eq!(accept("fn f() { lin‸ }"), "fn f() { line!()‸ }");
    assert_eq!(accept("fn f() { clock::n‸ }"), "fn f() { clock::now()‸ }");
    assert_eq!(accept("fn f() { clock::n‸(1) }"), "fn f() { clock::now‸(1) }");
    assert_eq!(accept("fn go(x) {}\nfn f() { g‸ }"), "fn go(x) {}\nfn f() { go(‸) }");
    assert_eq!(accept("fn go() {}\nfn f() { g‸ }"), "fn go() {}\nfn f() { go()‸ }");
}

#[test]
fn the_call_around_the_caret_is_known() {
    let mut store = Store::new();
    let s = "fn f() {\n    ui::page(\"a, b\", [1, 2,\n        x.push(3), y])\n}";
    let mut e = store.with(s);
    let mut at = |what: &str, n: usize| {
        e.go_to(s.find(what).unwrap() + n, false);
        call(&e, TABLE).map(|c| (s[c.name].to_string(), c.arg, c.entry.map(|i| TABLE[i].path)))
    };
    assert_eq!(at("\"a", 0), Some(("ui::page".into(), 0, Some("ui::page"))));
    assert_eq!(at("[1", 0), Some(("ui::page".into(), 1, Some("ui::page"))));
    assert_eq!(at("3)", 0), Some(("push".into(), 0, Some("Vec::push"))));
    // Inside a list there is no call to show.
    assert_eq!(at("2,", 0), None);
}

#[test]
fn after_fn_comes_what_is_used_and_not_written() {
    let s =
        "fn start() {}\nfn view(s) {\n    ui::page(t).button(\"Add\", add).menu(\"All\", all)\n}\nfn all(s) {}\nfn ‸";
    first(&s.replace('‸', "a‸"), &["add"]);
    assert!(!choices(&s.replace('‸', "a‸")).contains(&"all".to_string()));
    assert_eq!(choices(s), [""; 0]);
}

#[test]
fn enter_takes_a_name_goes_to_the_next_argument_or_ends_the_line() {
    let run = |keys: &str| {
        let mut store = Store::new();
        let mut e = store.with("fn add(s) {}\nfn f(s) {\n    \n}");
        e.assist.modules = MODULES;
        e.go_to(27, false);
        let mut c = Completer::new();
        for k in keys.chars() {
            if k == '\n' {
                c.enter(&mut e, API).unwrap();
            } else {
                e.type_char(k).unwrap();
            }
            c.start(&mut e, API);
            c.step(&mut e, API, 1 << 20);
        }
        let s = shown(&e);
        s[23..s.len() - 2].to_string()
    };
    assert_eq!(run("clo\n"), "    clock::‸");
    assert_eq!(run("ui.pag\n"), "    ui::page(\"‸\")");
    assert_eq!(run("ui.pag\nHi\n"), "    ui::page(\"Hi\", [‸])");
    assert_eq!(run("ui.pag\nHi\n\n"), "    ui::page(\"Hi\", [\n        ‸\n    ])");
    assert_eq!(run("ui.pag\nHi\ns.x1\n"), "    ui::page(\"Hi\", [s.x1]);\n    ‸");
    // A handler is a name, anything else a call.
    assert_eq!(run("x.butto\nAdd\nad\n"), "    x.button(\"Add\", add‸)");
    // Whoever types what comes along anyway does not get it twice.
    assert_eq!(run("ad\n(1)"), "    add(1)‸");
    assert_eq!(run("ui.toas\n\"Hi\""), "    ui::toast(\"Hi\"‸)");
    // A name without its module is offered, but only taken by hand.
    assert_eq!(run("toas\n"), "    toas;\n    ‸");
    assert_eq!(run("ad\n"), "    add(‸)");
    assert_eq!(run("clock.to\n\n"), "    clock::today();\n    ‸");
    // The word is complete.
    assert_eq!(run("add\n"), "    add;\n    ‸");
    // A name further up than the first look: a quick Enter waits for it.
    let mut store = Store::new();
    let mut e = store.with(&format!("let zebra = 1;\n{}", "// nothing here\n".repeat(150)));
    e.go(Move::End, false);
    press(&mut e, "ze");
    let mut c = Completer::new();
    c.start(&mut e, API);
    assert!(c.choices().is_empty());
    c.enter(&mut e, API).unwrap();
    assert!(shown(&e).ends_with("\nzebra‸"));
}
