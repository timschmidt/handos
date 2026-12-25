//! What the keys do for somebody who writes Rune.

mod common;

use common::*;
use hand_edit::*;

/// Keys on an empty file and the text they give, with the caret.
#[track_caller]
fn types(keys: &str, want: &str) {
    let mut store = Store::new();
    let mut e = store.with("");
    press(&mut e, keys);
    assert_eq!(shown(&e), want, "{keys:?}");
}

/// The same from a text with the caret in it.
#[track_caller]
fn from(start: &str, keys: &str, want: &str) {
    let mut store = Store::new();
    let at = start.find('‸').unwrap();
    let mut e = store.with(&start.replace('‸', ""));
    e.go_to(at, false);
    press(&mut e, keys);
    assert_eq!(shown(&e), want, "{start:?} {keys:?}");
}

#[test]
fn enter_opens_the_block_that_a_line_needs() {
    types("fn main\n", "fn main() {\n    ‸\n}");
    types("fn view\n", "fn view(s) {\n    ‸\n}");
    types("pub fn add(a, b\n", "pub fn add(a, b) {\n    ‸\n}");
    types("async fn go(s\n", "async fn go(s) {\n    ‸\n}");
    types("struct P\n", "struct P {\n    ‸\n}");
    types("struct P(a, b\n", "struct P(a, b);\n‸");
    types("mod draw\n", "mod draw;\n‸");
    types("impl P\nfn new\n", "impl P {\n    fn new() {\n        ‸\n    }\n}");
    types("impl P\nfn go\n", "impl P {\n    fn go(self) {\n        ‸\n    }\n}");
    let body = |keys: &str, want: &str| from("fn f() {\n    ‸\n}", keys, &format!("fn f() {{\n    {want}\n}}"));
    body("if a > b\n", "if a > b {\n        ‸\n    }");
    body("if a == \"x\n", "if a == \"x\" {\n        ‸\n    }");
    body("while f(x\n", "while f(x) {\n        ‸\n    }");
    body("for i in 0..n\n", "for i in 0..n {\n        ‸\n    }");
    body("loop\n", "loop {\n        ‸\n    }");
    body("match x\n", "match x {\n        ‸\n    }");
    body("let y match x\n", "let y = match x {\n        ‸\n    }");
    body("let f |a, b\n", "let f = |a, b| {\n        ‸\n    }");
    body("run(|x|\n", "run(|x| {\n        ‸\n    })");
    // Not finished: only a new line.
    body("if a &&\n", "if a &&\n        ‸");
    body("if\n", "if\n    ‸");
}

#[test]
fn enter_twice_leaves_the_block() {
    types("fn f\ng()\n\n", "fn f(s) {\n    g()\n}\n\n‸");
    types("fn f\nif a\nb = 1\n\nc = 2\n", "fn f(s) {\n    if a {\n        b = 1;\n    }\n    c = 2;\n    ‸\n}");
    types("fn f\nif a\nb = 1\n\nelse\n", "fn f(s) {\n    if a {\n        b = 1;\n    } else {\n        ‸\n    }\n}");
    types(
        "fn f\nif a\nb = 1\n\nelse if c\n",
        "fn f(s) {\n    if a {\n        b = 1;\n    } else if c {\n        ‸\n    }\n}",
    );
    types("fn f\nrun(|x|\ng(x)\n\n", "fn f(s) {\n    run(|x| {\n        g(x)\n    });\n    ‸\n}");
    types(
        "fn f\nlet y match x\n1 => 2\n\ny\n\n",
        "fn f(s) {\n    let y = match x {\n        1 => 2,\n    };\n    y\n}\n\n‸",
    );
    // A macro may be the value, if it gives one.
    types("fn f\nformat!(\"a\n\n", "fn f(s) {\n    format!(\"a\")\n}\n\n‸");
    types("fn f\nprintln!(\"a\n\n", "fn f(s) {\n    println!(\"a\");\n}\n\n‸");
    // Whoever types the brace gets there as well.
    types("fn f\ng()\n}", "fn f(s) {\n    g()\n}‸");
}

#[test]
fn enter_ends_statements() {
    let body = |keys: &str, want: &str| from("fn f() {\n    ‸\n}", keys, &format!("fn f() {{\n    {want}\n}}"));
    body("let x 1\n", "let x = 1;\n    ‸");
    body("let x = 1;\n", "let x = 1;\n    ‸");
    body("println!(\"hi\n", "println!(\"hi\");\n    ‸");
    body("a.b[0\n", "a.b[0];\n    ‸");
    body("return\n", "return;\n    ‸");
    body("x?\n", "x?;\n    ‸");
    body("let v []\n", "let v = [];\n    ‸");
    body("let v [\n1\n2\n\n", "let v = [\n        1,\n        2,\n    ]‸");
    body("let v [\n1\n\n\n.a\n", "let v = [\n        1,\n    ]\n    .a;\n    ‸");
    body("a = b +\n", "a = b +\n        ‸");
    body("// note\n", "// note\n    ‸");
    body("/// doc\n", "/// doc\n    /// ‸");
    body("/// doc\n\n", "/// doc\n    ‸");
    body("#[test]\n", "#[test]\n    ‸");
    body("if a\nb\n\nc\n", "if a {\n        b\n    }\n    c;\n    ‸");
    from("fn f() {\n    let x = 1‸ // one\n}", "\n", "fn f() {\n    let x = 1\n    ‸// one\n}");
    from("fn f() {\n    let x = 1 // one‸\n}", "\n", "fn f() {\n    let x = 1; // one\n    ‸\n}");
    // In the middle of a line nothing is added.
    from("fn f() {\n    a(b);‸ c(d);\n}", "\n", "fn f() {\n    a(b);\n    ‸c(d);\n}");
    // Lists have commas.
    from("let a = [\n    1‸\n];", "\n", "let a = [\n    1,\n    ‸\n];");
    from("struct P {\n    x‸\n}", "\n", "struct P {\n    x,\n    ‸\n}");
    from("fn f() {\n    #{\n        a: 1‸\n    }\n}", "\n", "fn f() {\n    #{\n        a: 1,\n        ‸\n    }\n}");
    from("fn f() {\n    P {\n        a: 1‸\n    }\n}", "\n", "fn f() {\n    P {\n        a: 1,\n        ‸\n    }\n}");
    from("match x {\n    1 => a(b)‸\n}", "\n", "match x {\n    1 => a(b),\n    ‸\n}");
    types("use std::x\n", "use std::x;\n‸");
    types("const A = 1\n", "const A = 1;\n‸");
}

#[test]
fn a_dot_goes_on_with_the_line_above() {
    from(
        "fn f() {\n    ‸\n}",
        "ui::page(t)\n.button(a\n.menu(b\n\n",
        "fn f() {\n    ui::page(t)\n        .button(a)\n        .menu(b)\n}\n\n‸",
    );
    from("fn f() {\n    ‸\n}", "let a b\n.c\nd", "fn f() {\n    let a = b\n        .c;\n    d‸\n}");
}

#[test]
fn brackets_come_in_pairs() {
    types("f(a", "f(a‸)");
    types("f(a)", "f(a)‸");
    types("f(\"a\")", "f(\"a\")‸");
    types("[[1]]", "[[1]]‸");
    types("f(\x08", "f‸");
    types("`a${b}c`", "`a${b}c`‸");
    types("`$b", "`${b‸}`");
    types("b\"x\"", "b\"x\"‸");
    // Not before a word, not in text.
    from("‸a", "(", "(‸a");
    from("\"‸\"", "(", "\"(‸\"");
    from("// ‸", "(\"", "// (\"‸");
    types("don't", "don't‸");
    // Closing brackets that were there before are not typed over.
    from("f(a‸)", ")", "f(a)‸)");
    from("f(a | ‸b)", "|", "f(a | |‸b)");
    types("a || b", "a || b‸");
    types("f(|x| x", "f(|x| x‸)");
}

#[test]
fn a_selection_is_wrapped_or_replaced() {
    let mut store = Store::new();
    let mut e = store.with("a + b");
    e.select(0..5);
    e.type_char('(').unwrap();
    assert_eq!((text(&e).as_str(), e.selection()), ("(a + b)", 1..6));
    e.type_char('x').unwrap();
    e.type_char('y').unwrap();
    assert_eq!(text(&e), "(xy)");
    e.undo();
    assert_eq!((text(&e).as_str(), e.selection()), ("(a + b)", 1..6));
    e.undo();
    assert_eq!((text(&e).as_str(), e.selection()), ("a + b", 0..5));
}

#[test]
fn space_after_a_new_name_puts_the_equals_sign() {
    types("let a 1", "let a = 1‸");
    types("let a = 1", "let a = 1‸");
    types("let (a, b) c", "let (a, b) = c‸");
    types("let a == 1", "let a = = 1‸");
    types("if a b", "if a b‸");
    types("let a  ", "let a =  ‸");
}

#[test]
fn backspace_knows_what_enter_did() {
    let start = "fn f() {\n    ‸\n}";
    from(start, "a\n\x08", "fn f() {\n    a;\n‸\n}");
    from(start, "a\n\x08\x08", "fn f() {\n    a;‸\n}");
    from(start, "#\x08", start);
    from("        ‸x", "\x08", "    ‸x");
    from("      ‸x", "\x08", "    ‸x");
    from("  ‸x", "\x08", "‸x");
}

#[test]
fn every_part_of_the_help_can_be_switched_off() {
    let mut store = Store::new();
    let mut e = store.with("");
    e.assist = Assist::NONE;
    press(&mut e, "fn f() {\nlet a = [1];\nif x\ny\n\n}");
    assert_eq!(text(&e), "fn f() {\n    let a = [1];\n    if x\n    y\n\n}");
    let mut e = store.with("");
    press(&mut e, "fn f()\na");
    e.new_line().unwrap();
    assert_eq!(shown(&e), "fn f() {\n    a\n    ‸\n}");
}

#[test]
fn one_step_back_is_what_one_expects() {
    let mut store = Store::new();
    let mut e = store.with("");
    press(&mut e, "fn main\nlet total 1\n");
    let mut steps = vec![text(&e)];
    while e.undo() {
        steps.push(text(&e));
    }
    let want = [
        "fn main() {\n    let total = 1;\n    \n}",
        "fn main() {\n    let total = 1\n}",
        "fn main() {\n    let total = \n}",
        "fn main() {\n    let total\n}",
        "fn main() {\n    let \n}",
        "fn main() {\n    \n}",
        "fn main",
        "fn ",
        "",
    ];
    assert_eq!(steps, want);
    assert!(!e.is_modified());
    while e.redo() {}
    assert_eq!(shown(&e), "fn main() {\n    let total = 1;\n    ‸\n}");
}

#[test]
fn lines_are_indented_and_commented() {
    let mut store = Store::new();
    let mut e = store.with("a\n  b\n\nc\n");
    e.select(0..e.text().len());
    e.indent().unwrap();
    assert_eq!(text(&e), "    a\n      b\n\n    c\n");
    e.outdent();
    e.outdent();
    assert_eq!(text(&e), "a\nb\n\nc\n");
    e.undo();
    e.undo();
    e.toggle_comment().unwrap();
    assert_eq!(text(&e), "    // a\n    //   b\n\n    // c\n");
    e.toggle_comment().unwrap();
    assert_eq!(text(&e), "    a\n      b\n\n    c\n");
    let mut e = store.with("    /// d\n    x");
    e.select_all();
    e.toggle_comment().unwrap();
    assert_eq!(text(&e), "    // /// d\n    // x");
    e.toggle_comment().unwrap();
    assert_eq!(text(&e), "    /// d\n    x");
    let mut e = store.with("ab");
    e.go_to(1, false);
    e.indent().unwrap();
    assert_eq!(shown(&e), "    a‸b");
    e.toggle_comment().unwrap();
    assert_eq!(shown(&e), "    // a‸b");
}

#[test]
fn the_caret_moves_by_words_blocks_and_brackets() {
    let mut store = Store::new();
    let mut e = store.with("fn a(b) {\n    let x_1 = \"}\";\n}\n\nfn c() {}\n");
    let mut at = |start: usize, m: Move| {
        e.go_to(start, false);
        e.go(m, false);
        e.caret()
    };
    assert_eq!(at(0, Move::WordRight), 3);
    assert_eq!(at(3, Move::WordRight), 4);
    assert_eq!(at(8, Move::WordRight), 14);
    assert_eq!(at(22, Move::WordLeft), 18);
    assert_eq!(at(20, Move::LineStart), 14);
    assert_eq!(at(14, Move::LineStart), 10);
    assert_eq!(at(0, Move::BlockDown), 31);
    assert_eq!(at(40, Move::BlockUp), 31);
    // The brace in the string does not count.
    assert_eq!(at(8, Move::Bracket), 29);
    assert_eq!(at(29, Move::Bracket), 8);
    assert_eq!(at(4, Move::Bracket), 6);
    assert_eq!(at(20, Move::Bracket), 8);
    e.go_to(19, false);
    e.select_more();
    assert_eq!(e.selection(), 18..21);
    e.select_more();
    assert_eq!(e.selection(), 9..29);
    e.select_more();
    assert_eq!(e.selection(), 8..30);
}

#[test]
fn all_missing_signs_have_a_key() {
    let all: String = ('a'..='z').filter_map(symbol).collect();
    for c in "{}[]|<>=&%~^\\`".chars() {
        assert!(all.contains(c), "{c}");
    }
    let mut keys: Vec<&str> = ('a'..='z').filter_map(symbol).collect();
    let n = keys.len();
    keys.sort();
    keys.dedup();
    assert_eq!(keys.len(), n);
}

#[test]
fn marks_move_with_the_text() {
    let mut store = Store::new();
    let mut e = store.with("let a = b;\nlet c = d;\n");
    e.set_marks([Mark { start: 19, end: 20, tag: 7 }, Mark { start: 8, end: 9, tag: 3 }]);
    e.go_to(0, false);
    e.insert("// x\n").unwrap();
    assert_eq!(e.marks()[0], Mark { start: 24, end: 25, tag: 7 });
    assert_eq!(e.go_next_mark().unwrap().tag, 3);
    assert_eq!(e.go_next_mark().unwrap().tag, 7);
    assert_eq!(e.go_next_mark().unwrap().tag, 3);
    e.select_all();
    e.insert("").unwrap();
    assert_eq!(e.marks()[0], Mark { start: 0, end: 0, tag: 7 });
}

#[test]
fn undo_takes_back_a_key_with_its_help() {
    let one = |keys: &str, before: &str| {
        let mut store = Store::new();
        let mut e = store.with("");
        e.assist.modules = MODULES;
        press(&mut e, keys);
        let all = shown(&e);
        assert!(e.undo());
        assert_eq!(shown(&e), before, "{keys:?}");
        assert!(e.redo());
        assert_eq!(shown(&e), all, "{keys:?}");
    };
    one("f(", "f‸");
    one("let a ", "let a‸");
    one("a$", "a‸");
    one("ui.", "ui‸");
    one("fn a\n", "fn a‸");
    one("f(a", "f(‸)");
    // A comma belongs to the word before it.
    one("f(a,", "f(‸)");
}

#[test]
fn lists_are_left_like_blocks() {
    let body = |keys: &str, want: &str| from("fn f(s) {\n    ‸\n}", keys, &format!("fn f(s) {{\n    {want}\n}}"));
    // The `;` stays once something else is typed below it.
    body("if a\nb(c\n \n", "if a {\n        b(c);\n    }\n    ‸");
    body("if a\nb(c\n\n", "if a {\n        b(c)\n    }\n    ‸");
    body("p(\"T\",[\na\n\n.b(c\n", "p(\"T\", [\n        a,\n    ]).b(c);\n    ‸");
}

#[test]
fn signs_that_the_keyboard_has_stand_for_others() {
    let body = |keys: &str, want: &str| from("fn f(s) {\n    ‸\n}", keys, &format!("fn f(s) {{\n    {want}\n}}"));
    body("a $ 1", "a = 1‸");
    body("a $$ 1", "a == 1‸");
    body("\"$", "\"$‸\"");
    body("`$a", "`${a‸}`");
    body("`${a} b`", "`${a} b`‸");
    body("#a: 1\n", "#{ a: 1 };\n    ‸");
    body("#{ a: 1 }", "#{ a: 1 }‸");
    body("let a #a: 1\n", "let a = #{ a: 1 };\n    ‸");
    body("f(#a: 1\n", "f(#{ a: 1 });\n    ‸");
    body("#[a]\n", "#[a]\n    ‸");
    body("#\n", "#{\n        ‸\n    }");
    body("f(a,b, c", "f(a, b, c‸)");
    body("[a,\n", "[a];\n    ‸");
    body("\"a,b", "\"a,b‸\"");
    types("#[test]\nfn a", "#[test]\nfn a‸");
    types("#!", "#!‸");
    body("for a b\nc.d(a)\n\n", "for a in b {\n        c.d(a);\n    }\n    ‸");
    body("for a in b", "for a in b‸");
    body("for a in in", "for a in in‸");
    body("for a index", "for a in index‸");
}

#[test]
fn a_dot_after_a_module_is_a_path() {
    let mut store = Store::new();
    let mut check = |keys: &str, want: &str| {
        let mut e = store.with("fn f(s, tasks) {\n    \n}\nfn g(clock) {}\n");
        e.assist.modules = MODULES;
        e.go_to(21, false);
        press(&mut e, keys);
        assert_eq!(text(&e).lines().nth(1).unwrap().trim(), want, "{keys}");
    };
    check("ui.page(", "ui::page()");
    check("ui::page(", "ui::page()");
    check("clock.now(", "clock::now()");
    // A variable, and a field.
    check("tasks.len(", "tasks.len()");
    check("s.map.x", "s.map.x");
    check("let map 1; map.x", "let map = 1; map.x");
}

#[test]
fn the_second_level_types_exactly_its_signs() {
    let mut store = Store::new();
    let mut check = |keys: &str, want: &str| {
        let mut e = store.with("fn f() {\n    \n}");
        e.go_to(13, false);
        keys.chars().for_each(|k| e.type_symbol(k).unwrap());
        assert_eq!(shown(&e), format!("fn f() {{\n    {want}\n}}"), "{keys}");
    };
    check("q", "=‸");
    check("g", "==‸");
    check("h", "=>‸");
    check("y", "[‸]");
    check("yu", "[]‸");
    check("b", "(‸)");
    check("n", "#{ ‸ }");
    check("a", "~‸");
    check("d", "\\‸");
}

/// The presses that design/tools/keycount.py finds give the same text here.
#[test]
fn the_presses_of_the_design_give_its_text() {
    let samples = include_str!("keycount.txt");
    let mut wrong = 0;
    // Whoever types quickly gets the same as one who waits for the names.
    let samples = samples.split("\n= ").flat_map(|s| [(s, true), (s, false)]);
    for (sample, waits) in samples.map(|(s, w)| (s.trim_start_matches("= "), w)) {
        let mut lines = sample.lines();
        let (name, keys) = (lines.next().unwrap(), lines.next().unwrap());
        let want: Vec<&str> = lines.map(|l| l.strip_prefix('|').unwrap()).collect();
        let mut store = Store::new();
        let mut e = store.with("");
        e.assist.modules = MODULES;
        let mut c = Completer::new();
        let mut quoted = false;
        for k in keys.chars() {
            match k {
                '\\' if !quoted => {
                    quoted = true;
                    continue;
                }
                '~' => c.enter(&mut e, API).unwrap(),
                '<' if !quoted => e.backspace(),
                k => e.type_char(k).unwrap(),
            }
            quoted = false;
            c.start(&mut e, API);
            while waits && !c.is_done() {
                c.step(&mut e, API, 1000);
            }
        }
        let got = text(&e);
        if got.trim_end() != want.join("\n") {
            wrong += 1;
            for (a, b) in got.lines().zip(&want).filter(|(a, b)| a != *b).take(3) {
                println!("{name}, waits: {waits}\n  {a}\n  {b}");
            }
        }
    }
    assert_eq!(wrong, 0);
}

#[test]
fn tidy_keeps_the_line_breaks() {
    let mut store = Store::new();
    // What is tidy stays as it is: the design's apps.
    for sample in include_str!("keycount.txt").split("\n= ") {
        let want: Vec<&str> = sample.lines().skip(2).map(|l| &l[1..]).collect();
        let want = want.join("\n");
        let mut e = store.with(&want);
        e.tidy().unwrap();
        assert_eq!(text(&e), want);
        // And comes back from a file without any order.
        let flat: Vec<String> = want.lines().map(|l| format!("   {}  ", l.trim_start())).collect();
        let mut e = store.with(&flat.join("\n"));
        e.tidy().unwrap();
        assert_eq!(text(&e), want);
        e.undo();
        assert_eq!(text(&e), flat.join("\n"));
    }
    let mut e = store.with("\n\nfn f() {\nlet s = \"a  \n  b\"; \n\n\n\tlet x = a +\nb;\n/* c\n   d */\n}\n\n\n");
    e.go_to(36, false);
    e.tidy().unwrap();
    assert_eq!(
        shown(&e),
        "fn f() {\n    let s = \"a  \n  b\";\n\n    le‸t x = a +\n        b;\n    /* c\n   d */\n}\n"
    );
    // The caret stays at its letter.
    for at in [2, 4, 7, 8] {
        let mut e = store.with("  é日b  ");
        e.go_to(at, false);
        e.tidy().unwrap();
        assert_eq!(e.caret(), at.min(8) - 2);
    }
}
