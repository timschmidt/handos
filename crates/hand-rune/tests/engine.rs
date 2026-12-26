//! The engine against programs that behave, and against those that do not.

use hand_rune::pc::{Stage, run, run_with_stack};
use hand_rune::sample::{Hand, Report};
use hand_rune::{Set, Setup};
use hand_rune_abi::calls::{Call, Permission, Permissions};
use hand_rune_abi::host::{Asked, CANNOT, Origin, Phase, usual};
use hand_rune_abi::msg::{Act, Purpose, Run, Trouble};
use hand_rune_abi::view::NoMap;
use hand_ui::{Input, Key, Menu, MenuEvent, Panel, Request, Status, TextTools, Ui, UiState, WORDS};
use rune::{ContextError, Module};

/// A module with a function that has a defect.
fn faulty() -> Result<Module, ContextError> {
    let mut m = Module::with_crate("faulty")?;
    m.function("panics", || -> i64 { panic!("a defect in HandOS") }).build()?;
    m.function("has_no_processor", || std::thread::sleep(std::time::Duration::from_millis(100))).build()?;
    Ok(m)
}

fn with<T>(hand: Hand, f: impl FnOnce(&mut Stage<'_>) -> T) -> T {
    run(Setup { extra: Some(faulty), ..Setup::default() }, hand, f)
}

/// Runs a source until it ends by itself.
fn ended(source: &str) -> (Vec<Report>, String) {
    let (problems, printed, _) = ended_after(source);
    (problems, printed)
}

/// Also with the milliseconds that Rune's thread worked for it.
fn ended_after(source: &str) -> (Vec<Report>, String, u64) {
    with(Hand::trusting(), |s| {
        let mut limits = usual(Purpose::Open);
        (limits.slow_after, limits.stop_after) = (300, 1500);
        s.start_as(&limits, source, Hand::all(), Origin::Own).unwrap();
        assert!(s.until_worked(60_000, |s| s.is_over()), "{:?} {}", s.session.phase(), s.text());
        (s.hand.problems.clone(), s.hand.printed.clone(), s.worked())
    })
}

fn problem(source: &str) -> Report {
    let (p, _) = ended(source);
    p.into_iter().find(|p| p.trouble != Trouble::Warning).expect("a problem")
}

const COUNTER: &str = r#"
pub fn start() { #{ n: 0 } }
pub fn view(s) {
    ui::page("Counter", [ui::text(s.n).big()]).button("Count", count).button("Loop", forever)
        .button("Fail", fail)
}
fn count(s) { s.n += 1; }
fn forever(s) { s.n = 1000; loop {} }
fn fail(s) {
    let list = [];
    list[3]
}
"#;

#[test]
fn a_script_prints() {
    let (p, out) = ended("pub fn main() { let a = 6; println!(\"{} {a:?}\", a * 7); print!(\"x\"); dbg!(\"y\"); }");
    assert_eq!(p, []);
    assert_eq!(out, "42 6\nx\"y\"\n");
}

/// The names that need no path, which are set up in our own way.
#[test]
fn the_prelude_is_complete() {
    let source = r#"
        mod inner { pub fn f(n) { if n > 1 { Some(n) } else { None } } }
        fn g(n) { let v = inner::f(n).ok_or("small")?; Ok(v) }
        pub fn main() {
            assert_eq!(g(2), Ok(2));
            assert_ne!(g(1), Ok(1));
            assert!(g(1) is Result);
            let v = Vec::new();
            v.push(String::from("a"));
            let o = Object::new();
            o.insert("k", 1);
            let words = [];
            for (k, n) in o { words.push(format!("{k}{n}")); }
            let t = (1, 'c', 1.5, b"x");
            assert!(t.0 is i64 && t.1 is char && t.2 is f64);
            drop(v);
            println!("{} {}", words[0], stringify!(a + b));
            match g(1) { Err(e) => println!("{e}"), Ok(_) => panic!("no") }
        }"#;
    for set in [Set::Hand, Set::Full] {
        run(Setup { set, ..Setup::default() }, Hand::default(), |s| {
            s.start(source).unwrap();
            assert!(s.until(|s| s.is_over()));
            assert_eq!(s.hand.problems, [], "{set:?}");
            assert_eq!(s.hand.printed, "k1 a + b\nsmall\n", "{set:?}");
        });
    }
}

#[test]
fn an_app_counts_and_remembers() {
    with(Hand::default(), |s| {
        s.start(COUNTER).unwrap();
        assert!(s.until(|s| s.text().contains("0\n")), "{:?}", s.hand.problems);
        // Enter is the first button.
        s.key(Key::Enter);
        assert!(s.until(|s| s.text().contains("\n1\n")));
        s.key(Key::Enter);
        s.key(Key::Enter);
        assert!(s.until(|s| s.text().contains("\n3\n")));
        let now = s.now();
        s.session.close(now);
        assert!(s.until(|s| s.session.phase() == Phase::Ended));
        assert!(!s.hand.state.is_empty());
        s.start(COUNTER).unwrap();
        assert!(s.until(|s| s.text().contains("\n3\n")), "{}", s.text());
        assert_eq!(s.hand.problems, []);
    });
}

/// Its limit is 1500 ms. Here 3000 ms go by, but the program hardly has the
/// processor meanwhile, as on a PC or a device with too much to do.
#[test]
fn time_without_the_processor_does_not_count() {
    let (p, out) = ended("pub fn main() { for _ in 0..30 { faulty::has_no_processor(); } println!(\"done\"); }");
    assert_eq!((p, out.as_str()), (vec![], "done\n"));
}

#[test]
fn endless_loops_end() {
    let p = problem("pub fn main() {\n    let n = 0;\n    loop { n += 1; if n > 5 { n = 0; } }\n}");
    assert_eq!((p.trouble, p.line), (Trouble::Endless, 3), "{p:?}");
    // Inside a native function that calls back, and in one that does not.
    let p = problem("pub fn main() {\n    (0..).iter().map(|n| n + 1).count()\n}");
    assert_eq!((p.trouble, p.line), (Trouble::Endless, 2), "{p:?}");
    let p = problem("pub fn main() {\n    (0..).iter().count()\n}");
    assert_eq!(p.trouble, Trouble::Endless, "{p:?}");
    let p = problem("pub async fn main() {\n    slow().await\n}\nasync fn slow() {\n    while true {}\n}");
    assert_eq!((p.trouble, p.line), (Trouble::Endless, 5), "{p:?}");
}

#[test]
fn a_loop_can_be_stopped_or_waited_for() {
    with(Hand::default(), |s| {
        let mut limits = usual(Purpose::Open);
        (limits.slow_after, limits.stop_after) = (300, u32::MAX);
        s.start_as(&limits, COUNTER, Hand::all(), Origin::Own).unwrap();
        assert!(s.until(|s| s.text().contains("Counter")));
        s.key(Key::Enter);
        assert!(s.until(|s| s.text().contains("\n1\n")));
        s.wait(1200);
        let kept = s.hand.state.clone();
        s.session.event(Act::Button(1));
        assert!(s.until(|s| s.session.phase() == Phase::Slow));
        assert_eq!(
            s.session.slow_line(),
            COUNTER.lines().position(|l| l.starts_with("fn forever")).unwrap() as u32 + 1
        );
        // The interface goes on: the page is there, and Wait asks again later.
        assert!(s.text().contains("Counter"));
        s.session.go_on();
        assert_eq!(s.session.phase(), Phase::Open);
        assert!(s.until(|s| s.session.phase() == Phase::Slow));
        let now = s.now();
        s.session.stop(now);
        assert!(s.until_worked(2000, |s| s.session.phase() == Phase::Ended), "{:?}", s.session.phase());
        // Not an error, and what the loop did to the state is lost.
        assert_eq!(s.hand.problems, []);
        assert_eq!(s.hand.state, kept);
        s.start(COUNTER).unwrap();
        assert!(s.until(|s| s.text().contains("\n1\n")));
    });
}

#[test]
fn a_full_memory_ends_only_the_app() {
    for source in [
        "pub fn main() {\n    let all = [];\n    loop { all.push(`text number ${all.len()}`); }\n}",
        "pub fn main() {\n    let s = \"0123456789\";\n    loop { s += s.clone(); }\n}",
        "pub fn main() {\n    let all = [];\n    loop { all.push(ui::row(\"a longer text for this row\")); }\n}",
    ] {
        with(Hand::default(), |s| {
            s.start(source).unwrap();
            assert!(s.until_worked(60_000, |s| s.is_over()));
            let p = &s.hand.problems[0];
            assert_eq!((p.trouble, p.line), (Trouble::Memory, 3), "{p:?}");
            // The next one runs as if nothing had been.
            s.start(COUNTER).unwrap();
            assert!(s.until(|s| s.text().contains("Counter")));
        });
    }
}

#[test]
fn deep_recursion() {
    let p = problem("pub fn main() {\n    f(1)\n}\nfn f(n) {\n    1 + f(n + 1)\n}");
    assert_eq!((p.trouble, p.line), (Trouble::Deep, 5), "{p:?}");
    assert!(p.trace.starts_with("called from line 5\n"), "{p:?}");
    // Through native functions, which use the thread's own stack.
    let p = problem("pub fn main() {\n    f(1)\n}\nfn f(n) {\n    [n].iter().map(|n| f(n)).collect::<Vec>()\n}");
    assert!(matches!(p.trouble, Trouble::Fault | Trouble::Deep), "{p:?}");
    // A value that nests without end, when it is shown and when it goes.
    let deep = "pub fn main() {\n    let a = [];\n    for i in 0..5000 { a = [a]; }\n    a\n}";
    assert_eq!(ended(deep).0, []);
    let p = problem(&deep.replace("    a\n}", "    println!(\"{a:?}\");\n}"));
    assert_eq!((p.trouble, p.line), (Trouble::Deep, 4), "{p:?}");
}

#[test]
fn deep_texts_do_not_harm_the_compiler() {
    for (open, close) in [("(", ")"), ("[", "]"), ("{", "}"), ("-", ""), ("!", ""), ("if true { ", " }"), ("|a| ", "")]
    {
        for n in [30, 300, 5000] {
            let source = format!("pub fn main() {{ {}1{} }}", open.repeat(n), close.repeat(n));
            if source.len() > hand_rune_abi::msg::SOURCE_MAX {
                continue;
            }
            // Whatever it says, it says it.
            ended(&source);
        }
    }
    let nested = "format!(\"{}\", ".repeat(60) + "1" + &")".repeat(60);
    ended(&format!("pub fn main() {{ {nested} }}"));
}

#[test]
fn a_defect_in_a_native_function() {
    with(Hand::default(), |s| {
        s.start("pub fn main() {\n    inside()\n}\nfn inside() {\n    let a = 1;\n    a + faulty::panics()\n}")
            .unwrap();
        assert!(s.until(|s| s.is_over()));
        let p = &s.hand.problems[0];
        assert_eq!((p.trouble, p.line, p.text.as_str()), (Trouble::Defect, 6, "a defect in HandOS"));
        assert_eq!(p.trace, "called from line 2\n");
        s.start(COUNTER).unwrap();
        assert!(s.until(|s| s.text().contains("Counter")));
    });
}

#[test]
fn errors_say_where() {
    let p = problem("pub fn main() {\n    let a = 1;\n    a.foo()\n}");
    assert_eq!((p.trouble, p.line, p.column), (Trouble::Fault, 3, 5), "{p:?}");
    assert_eq!(p.text, "i64 has no function `foo`");
    let p = problem("pub fn main() {\n    let ä = 1; b\n}");
    assert_eq!((p.trouble, p.line, p.column, p.length), (Trouble::Compile, 2, 16, 1), "{p:?}");
    let p = problem("pub fn main() {\n    foo(\n}");
    assert_eq!(p.trouble, Trouble::Compile);
    let p = problem("pub fn main() {\n    2 * 1.5\n}");
    assert_eq!((p.trouble, p.line), (Trouble::Fault, 2), "{p:?}");
    let p = problem("pub fn main() {\n    ui::page(\"A\")\n}");
    assert_eq!(p.text, "page(title, parts) was called with 1 arguments");
    let p = problem("pub fn main() {\n    ui::page(\"A\", [\"b\"])\n}");
    assert_eq!(p.text, "ui::page: part 1 is a text, not a part of a page; try ui::text(...)");
    let p = problem("pub fn main() {\n    clock::hm(\"now\")\n}");
    assert_eq!((p.line, p.text.as_str()), (2, "clock::hm: `time` has to be a whole number, not a text"));
    let p = problem("pub fn main() {\n    ui::row(\"a\").icon(\"nose\")\n}");
    assert!(p.text.starts_with("There is no icon \"nose\". There are: back, "), "{p:?}");
    let p = problem("fn main() {}");
    assert_eq!((p.trouble, p.text.as_str()), (Trouble::App, "`main` has to be public: write `pub fn main`"));
    let p = problem("pub fn main() { Err(\"no tea\") }");
    assert_eq!((p.trouble, p.text.as_str()), (Trouble::App, "no tea"));
    let p = problem("pub fn view(s) {\n    ui::page(\"A\", [ui::field(\"Name\", \"name\")])\n}");
    assert_eq!(p.text, "The state has no `name`; give it a start value in `start`");
    let p = problem("pub fn start() { #{ f: || 1 } }\npub fn view(s) { 1 }");
    assert_eq!(p.text, "The state cannot be kept: f: is a function, and only plain data can be kept");
    let p = problem("pub fn view(s) { 1 }");
    assert_eq!(p.text, "`view` has to give a page, like ui::page(\"Title\", []), not a whole number");
}

/// `d` calls itself through every function of Rune that takes another one, with
/// more than two elements. Some of them go on after a failure, which would
/// multiply the work with each level.
const THROUGH: [&str; 27] = [
    "[3, 1, 2, 5, 4].sort_by(|a, b| { d(n + 1); a.cmp(b) })",
    "[3, 1, 2].iter().map(|x| d(n + 1)).collect::<Vec>()",
    "[3, 1, 2].iter().map(|x| d(n + 1)).collect::<Tuple>()",
    "[3, 1, 2].iter().map(|x| { d(n + 1); 'a' }).collect::<String>()",
    "[3, 1, 2].iter().map(|x| { d(n + 1); (\"a\", x) }).collect::<Object>()",
    "[3, 1, 2].iter().map(|x| d(n + 1)).count()",
    "[3, 1, 2].iter().map(|x| { d(n + 1); x }).sum::<i64>()",
    "[3, 1, 2].iter().map(|x| { d(n + 1); x }).product::<i64>()",
    "[3, 1, 2].iter().map(|x| d(n + 1)).nth(2)",
    "[3, 1, 2].iter().map(|x| d(n + 1)).rev().skip(1).next()",
    "[3, 1, 2].iter().filter(|x| { d(n + 1); true }).count()",
    "[3, 1, 2].iter().filter_map(|x| { d(n + 1); None }).count()",
    "[3, 1, 2].iter().flat_map(|x| { d(n + 1); [x] }).count()",
    "[3, 1, 2].iter().fold(0, |a, b| { d(n + 1); 0 })",
    "[3, 1, 2].iter().reduce(|a, b| { d(n + 1); 0 })",
    "[3, 1, 2].iter().find(|x| { d(n + 1); false })",
    "[3, 1, 2].iter().any(|x| { d(n + 1); false })",
    "[3, 1, 2].iter().all(|x| { d(n + 1); true })",
    "[0].extend([3, 1, 2].iter().map(|x| d(n + 1)))",
    "\"abcd\".split(|c| { d(n + 1); c == 'b' }).count()",
    "\"abcd\".split_once(|c| { d(n + 1); false })",
    "Some(1).map(|x| d(n + 1))",
    "Some(1).and_then(|x| { d(n + 1); None })",
    "None.unwrap_or_else(|| d(n + 1))",
    "None.ok_or_else(|| d(n + 1))",
    "Ok(1).map(|x| d(n + 1))",
    "Err(1).unwrap_or_else(|x| d(n + 1))",
];

fn through(body: &str, last: &str) -> String {
    let work = format!("let r = {body}; let r2 = {body}; r");
    format!(
        "pub fn start() {{ #{{}} }}\npub fn view(s) {{ ui::page(\"X\", []).button(\"Go\", |s| d(0)) }}\nfn d(n) {{ {last}\n{work} }}"
    )
}

fn no_warnings<'s>(s: &'s Stage<'_>) -> Vec<&'s Report> {
    s.hand.problems.iter().filter(|p| p.trouble != Trouble::Warning).collect()
}

/// Nothing of a condemned program runs on. The usual limits would let it work
/// for 40 seconds.
#[test]
fn a_condemned_program_does_not_run_on() {
    with(Hand::trusting(), |s| {
        for body in THROUGH {
            s.hand.problems.clear();
            s.start(&through(body, "")).unwrap();
            assert!(s.until(|s| s.text().contains("Go")), "{body} {:?}", s.hand.problems);
            s.session.event(Act::Button(0));
            assert!(s.until_worked(3000, |s| s.is_over()), "{body} runs on");
            let p = no_warnings(s);
            assert!(matches!(p[..], [p] if p.trouble == Trouble::Deep && p.line == 4), "{body} {p:?}");
        }
    });
}

/// The same when the end comes by time, by the owner, and by memory, somewhere
/// in the depth; and an error of the program itself is the one that is told.
#[test]
fn other_ends_in_the_depth() {
    let mut limits = usual(Purpose::Open);
    (limits.slow_after, limits.stop_after) = (200, 400);
    with(Hand::trusting(), |s| {
        for body in THROUGH {
            for (last, want) in [
                // Rune forgets the place inside when it ends a function that
                // one of its own has called; line 4 has the call of that one.
                ("if n == 5 { loop {} }", Some(Trouble::Endless)),
                ("if n == 5 { let a = \"0123456789\"; loop { a += a.clone(); } }", Some(Trouble::Memory)),
                ("if n == 5 { [][1]; }", Some(Trouble::Fault)),
                ("if n == 5 { loop {} }", None),
            ] {
                s.hand.problems.clear();
                limits.stop_after = if want.is_some() { 400 } else { u32::MAX };
                s.start_as(&limits, &through(body, last), Hand::all(), Origin::Own).unwrap();
                assert!(s.until(|s| s.text().contains("Go")), "{body} {:?}", s.hand.problems);
                s.session.event(Act::Button(0));
                if want.is_none() {
                    assert!(s.until(|s| s.session.phase() == Phase::Slow));
                    let now = s.now();
                    s.session.close(now);
                    s.session.stop(now);
                }
                assert!(s.until_worked(4000, |s| s.is_over()), "{body} {last} runs on");
                assert_ne!(s.session.phase(), Phase::Dead);
                let got: Vec<_> = no_warnings(s).iter().map(|p| (p.trouble, p.line)).collect();
                assert_eq!(
                    got,
                    want.map(|w| (w, if w == Trouble::Endless { 4 } else { 3 })).into_iter().collect::<Vec<_>>(),
                    "{body} {last}"
                );
            }
        }
    });
}

/// An error of the program itself condemns nothing, and Rune's sort goes on
/// after it: here for many minutes. It can be closed, and it ends by time.
#[test]
fn errors_that_multiply() {
    let source = through(THROUGH[0], "if n == 14 { [][1]; }");
    let mut limits = usual(Purpose::Open);
    limits.slow_after = 300;
    with(Hand::trusting(), |s| {
        for (stop_after, want) in [(u32::MAX, Phase::Ended), (1000, Phase::Failed)] {
            limits.stop_after = stop_after;
            s.start_as(&limits, &source, Hand::all(), Origin::Own).unwrap();
            assert!(s.until(|s| s.text().contains("Go")));
            s.session.event(Act::Button(0));
            assert!(s.until(|s| s.session.phase() == Phase::Slow));
            if want == Phase::Ended {
                let now = s.now();
                s.session.close(now);
            }
            // Closing waits three seconds for the state.
            assert!(s.until_worked(4500, |s| s.is_over()));
            assert_eq!(s.session.phase(), want, "{:?}", s.hand.problems);
        }
    });
}

#[test]
fn a_missing_function_is_named() {
    let p = problem("pub fn main() {\n    (0..5).iter().last()\n}");
    assert_eq!((p.line, p.text.as_str()), (2, "RangeIter has no function `last`"), "{p:?}");
    let p = problem("pub fn main() {\n    \"a\".repeat(3)\n}");
    assert_eq!(p.text, "String has no function `repeat`");
}

/// Long work inside one of Rune's own functions can be ended too.
#[test]
fn long_work_without_instructions() {
    for body in [
        "(0..).iter().count()",
        "(0..).iter().nth(1 << 60)",
        "(0..).iter().skip(1 << 60).next()",
        "(0..).iter().find(|x| false)",
        "(0..).iter().sum::<i64>()",
        "let a = []; for i in 0..20000 { a.push(20000 - i); } loop { a.clone().sort(); }",
        "let a = \"a\"; for i in 0..16 { a += a.clone(); } loop { a.split(\"b\").count(); a.to_uppercase(); }",
        "let a = \"a\"; for i in 0..16 { a += a.clone(); } loop { a.split_once(|c| c == 'b'); }",
        "let a = []; for i in 0..20000 { a.push(i); } let b = a.clone(); loop { a == b; }",
    ] {
        let source = format!("pub fn main() {{\n{body}\n}}");
        let (p, _, worked) = ended_after(&source);
        let p = p.iter().find(|p| p.trouble != Trouble::Warning).expect("a problem");
        assert_eq!(p.trouble, Trouble::Endless, "{body} {p:?}");
        assert!(worked < 8000, "{body} {worked}");
    }
}

/// Constants are worked out while compiling, each with a budget of its own.
#[test]
fn compiling_can_be_ended() {
    let mut source = String::from("const fn f(n) { let i = 0; while i < 40000 { i += 1; } n }\n");
    (0..150).for_each(|i| source += &format!("const C{i} = f({i});\n"));
    source += "pub fn main() { println!(\"done\"); ";
    (0..150).for_each(|i| source += &format!("C{i};"));
    source += "}";
    let mut limits = usual(Purpose::Open);
    (limits.slow_after, limits.stop_after) = (100, 300);
    with(Hand::trusting(), |s| {
        s.start_as(&limits, &source, Hand::all(), Origin::Own).unwrap();
        assert!(s.until_worked(3000, |s| s.is_over()));
        assert!(no_warnings(s).iter().any(|p| p.trouble == Trouble::Endless), "{:?}", s.hand.problems);
        // And by the owner, with room for more.
        limits.stop_after = u32::MAX;
        s.hand.problems.clear();
        s.start_as(&limits, &source, Hand::all(), Origin::Own).unwrap();
        assert!(s.until(|s| s.session.phase() == Phase::Slow));
        assert_eq!(s.session.slow_line(), 0);
        s.session.go_on();
        assert_eq!(s.session.phase(), Phase::Starting);
        let now = s.now();
        s.session.stop(now);
        assert!(s.until_worked(1000, |s| s.is_over()));
        assert_eq!((s.session.phase(), no_warnings(s).len()), (Phase::Ended, 0), "{:?}", s.hand.problems);
    });
}

/// The device has 64 KB of stack. This PC needs twice as much for the same.
#[test]
fn a_small_stack_is_enough() {
    let nested = |make: &str, then: &str| {
        format!("pub fn main() {{\n let a = 1;\n for i in 0..1000 {{ let b = a; a = {make}; }}\n {then}\n}}")
    };
    let calls = |body: &str| format!("pub fn main() {{ f(1); }}\nfn f(n) {{ {body} }}");
    let deep = [
        nested("[b]", "println!(\"{a:?}\")"),
        nested("[b]", "a == a.clone()"),
        nested("#{ b }", "a == a.clone()"),
        calls("[n].iter().map(|n| f(n)).collect::<Vec>()"),
        calls("let v = [2, 1]; v.sort_by(|a, b| { f(n); a.cmp(b) });"),
        calls("Some(n).map(|n| f(n))"),
        calls("1 + f(n)"),
        nested("[1].iter().chain(b)", "a.count()"),
    ];
    // These only have to be taken apart again.
    let harmless = [
        nested("[b]", ""),
        nested("|| b", ""),
        nested("ui::page(\"a\", []).button(\"b\", |s| b)", ""),
        nested("ui::page(\"a\", []).menu(\"b\", |s| b).key(|s, k| b)", ""),
        nested("ui::list([]).menu(\"b\", |s| b).open(|s, i| b)", ""),
        nested("ui::canvas(|c| b).tap(|s, x, y| b)", ""),
    ];
    run_with_stack(Setup::default(), Hand::trusting(), 128 * 1024, |s| {
        for (source, fails) in deep.iter().map(|d| (d, true)).chain(harmless.iter().map(|h| (h, false))) {
            s.hand.problems.clear();
            s.start(source).unwrap();
            assert!(s.until(|s| s.is_over()), "{source}");
            let p: Vec<_> = s.hand.problems.iter().filter(|p| p.trouble != Trouble::Warning).collect();
            assert_eq!(p.len(), usize::from(fails), "{source} {p:?}");
            assert!(p.iter().all(|p| matches!(p.trouble, Trouble::Deep | Trouble::Fault) && p.line > 0), "{p:?}");
        }
    });
}

/// While somebody scrolls, compiling and running wait, and then go on.
#[test]
fn rune_gives_way() {
    let mut limits = usual(Purpose::Open);
    (limits.slow_after, limits.stop_after) = (1200, 1500);
    with(Hand::default(), |s| {
        s.urgent(true);
        s.start_as(&limits, COUNTER, Hand::all(), Origin::Own).unwrap();
        s.wait(300);
        assert_eq!(s.session.phase(), Phase::Starting);
        assert!(s.hand.compiled.is_none());
        s.urgent(false);
        assert!(s.until(|s| s.text().contains("Counter")));
        // In the middle of a loop without end: nothing is counted meanwhile.
        s.session.event(Act::Button(1));
        s.wait(50);
        s.urgent(true);
        s.wait(2500);
        assert_eq!(s.session.phase(), Phase::Open);
        s.urgent(false);
        assert!(s.until(|s| s.session.phase() == Phase::Slow));
        assert!(s.until(|s| s.is_over()));
        assert!(s.hand.problems.iter().any(|p| p.trouble == Trouble::Endless), "{:?}", s.hand.problems);
    });
}

/// `static` items last as long as the app runs, and no longer.
#[test]
fn statics() {
    let source = r#"
static COUNT = 5;
pub fn view(s) { COUNT += 1; ui::page("S", [ui::text(COUNT)]).button("More", |s| COUNT += 10) }
"#;
    with(Hand::default(), |s| {
        for _ in 0..2 {
            s.start(source).unwrap();
            assert!(s.until(|s| s.text().contains("\n6\n")), "{} {:?}", s.text(), s.hand.problems);
            s.session.event(Act::Button(0));
            assert!(s.until(|s| s.text().contains("\n17\n")), "{} {:?}", s.text(), s.hand.problems);
            let now = s.now();
            s.session.close(now);
            assert!(s.until(|s| s.is_over()));
        }
    });
}

#[test]
fn a_function_with_the_name_of_a_module() {
    let p = problem("pub fn main() { tasks() }\nfn tasks() { tasks::all() }");
    let want = "Missing item tasks::all. Your function `tasks` hides the module `tasks`; give it another name";
    assert_eq!((p.trouble, p.line, p.text.as_str()), (Trouble::Compile, 2, want));
}

#[test]
fn printed_lines_know_their_place() {
    let source =
        "fn f() {\n    dbg!(1, 2);\n}\npub fn main() {\n    print!(\"ä\");\n    println!(\"{}\", 7);\n    f();\n}";
    with(Hand::default(), |s| {
        s.start(source).unwrap();
        assert!(s.until(|s| s.is_over()));
        assert_eq!(s.hand.problems, []);
        assert_eq!((s.hand.printed.as_str(), &s.hand.print_lines[..]), ("ä7\n1\n2\n", &[6, 2, 2][..]));
    });
}

#[test]
fn a_line_of_the_owner() {
    with(Hand::trusting(), |s| {
        let mut line = |line: &str| {
            s.hand.printed.clear();
            s.hand.problems.clear();
            s.hand.log.clear();
            let run = Run { line, ..usual(Purpose::Line) };
            s.start_as(&run, LINES, Hand::all(), Origin::Own).unwrap();
            assert!(s.until(|s| s.is_over()));
            assert!(s.hand.state.is_empty());
            (s.hand.printed.clone(), s.hand.problems.iter().find(|p| p.trouble != Trouble::Warning).cloned())
        };
        assert_eq!(line("s.all.len()").0, "3\n");
        assert_eq!(line("double(s.all[1]) + 1").0, "5\n");
        assert_eq!(line("s.all.push(4); s.all").0, "[1, 2, 3, 4]\n");
        assert_eq!(line("s.all").0, "[1, 2, 3]\n");
        assert_eq!(line("tasks::all()?.len()").0, "2\n");
        assert_eq!(line("gps::here().await.is_ok()").0, "true\n");
        let p = line("1 + nothing").1.unwrap();
        assert_eq!((p.file.as_str(), p.trouble, p.line, p.column, p.length), (">", Trouble::Compile, 1, 5, 7), "{p:?}");
        let p = line("s.all[9]").1.unwrap();
        assert_eq!((p.file.as_str(), p.trouble, p.line, p.column), (">", Trouble::Fault, 1, 1), "{p:?}");
        let p = line("fails(s)").1.unwrap();
        assert_eq!((p.file.as_str(), p.trouble, p.line), ("main.rn", Trouble::Fault, 4), "{p:?}");
        assert_eq!(p.trace, "called from here\n");
        for change in [
            "tasks::add(#{ title: \"x\" })",
            "store::set(\"a\", 1)",
            "ui::toast(\"x\")",
            "http::post(\"https://example.org\", \"\").await",
        ] {
            let (out, p) = line(change);
            assert!(p.as_ref().is_some_and(|p| p.text.contains("nothing can be changed")), "{change} {out} {p:?}");
        }
    });
}

const LINES: &str = "pub fn start() { #{ all: [1, 2, 3] } }
pub fn view(s) { ui::page(\"Lines\", []) }
fn double(n) { n * 2 }
fn fails(s) { s.all[9] }
";

/// What a handler gives as `Err` is shown, and the app goes on.
#[test]
fn errors_in_handlers() {
    let source = r#"
pub fn view(s) {
    ui::page("E", []).button("A", |s| Err("No luck")).button("B", number).button("C", |s| Err([1, "a"]))
}
fn number(s) { "x1".parse::<i64>()?; Ok(()) }
"#;
    with(Hand::default(), |s| {
        s.start(source).unwrap();
        assert!(s.until(|s| s.session.page().is_some()));
        for (i, want) in ["No luck", "invalid digit found in string", "[1, \"a\"]"].iter().enumerate() {
            s.session.event(Act::Button(i as u8));
            assert!(s.until(|s| s.toast.as_deref() == Some(want)), "{:?}", s.toast);
        }
        assert_eq!(s.hand.problems, []);
    });
}

#[test]
fn a_state_that_contains_itself() {
    let p = problem("pub fn start() { let s = #{ a: [] }; s.a.push(s.a); s }\npub fn view(s) { ui::page(\"A\", []) }");
    assert_eq!(p.trouble, Trouble::App, "{p:?}");
}

const ASKS: &str = r#"
pub fn start() { #{ said: "nothing" } }
pub fn view(s) { ui::page("Asks", [ui::text(s.said)]).button("Tasks", count).button("Where", here).button("Web", web) }
fn count(s) {
    s.said = match tasks::all() { Ok(t) => `${t.len()} tasks`, Err(e) => e };
}
async fn here(s) { s.said = `${gps::here().await?.lat}`; }
async fn web(s) { s.said = http::get("https://example.org/hello.txt").await?.text; }
"#;

fn asked(s: &Stage<'_>) -> Option<(Permission, String)> {
    match &s.session.question()?.what {
        Asked::Permit { permission, what } => Some((*permission, what.as_str().into())),
        _ => None,
    }
}

/// Every function that HandOS performs. The first give a `Result`.
const HOST: (&[&str], &[&str]) = (
    &[
        "tasks::all()",
        "tasks::find(\"a\")",
        "tasks::get(1)",
        "tasks::add(#{ title: \"x\" })",
        "tasks::change(#{ id: 1, title: \"x\" })",
        "tasks::remove(1)",
        "calendar::day(1)",
        "clock::wake(0)",
        "gps::here().await",
        "http::get(\"https://example.org\").await",
        "http::post(\"https://example.org\", \"\").await",
        "http::json(\"https://example.org\").await",
        "mic::record(1).await",
    ],
    &[
        "buzz::tick()",
        "buzz::play([1])",
        "sound::beep(440, 10)",
        "sound::play(\"a\")",
        "ui::banner(\"x\")",
        "ui::badge(3)",
        "map::show(#{ lat: 1.0, lon: 2.0 }, \"x\")",
        "clock::cancel()",
        "clock::alarm(0, \"x\")",
        "clock::date(1)",
        "clip::set(\"x\")",
        "clip::get()",
        "gps::last()",
        "motion::now()",
        "motion::steps()",
        "device::battery()",
        "device::has(\"gps\")",
        "nav::app(\"x\")",
        "store::get(\"a\")",
        "store::set(\"a\", 1)",
        "store::remove(\"a\")",
        "store::names()",
        "store::read(\"a\")",
        "store::write(\"a\", \"b\")",
        "files::open().await",
        "files::save(\"a\", \"b\").await",
        "messages::write(\"a\", \"b\").await",
        "ui::ask(\"a\", \"b\").await",
        "ui::input(\"a\", \"b\").await",
    ],
);

/// No function fails without a word, and nobody is asked for a permission that
/// would be of no use.
#[test]
fn what_handos_cannot_do_is_told() {
    let all: Vec<_> = HOST.0.iter().map(|c| (c, true)).chain(HOST.1.iter().map(|c| (c, false))).collect();
    with(Hand::default(), |s| {
        s.hand.cannot = Call::ALL.iter().copied().filter(|c| *c != Call::Permit).collect();
        for (call, result) in all {
            let source = format!(
                "pub fn start() {{ #{{ t: \"-\" }} }}\npub fn view(s) {{ ui::page(\"P\", [ui::text(s.t)]).button(\"Go\", go) }}\n\
                 async fn go(s) {{ s.t = \"began\"; let r = {call}; s.t = if r is Result {{ format!(\"{{:?}}\", r) }} else {{ \"went on\" }}; }}"
            );
            s.hand.state.clear();
            s.hand.log.clear();
            s.toast = None;
            s.start(&source).unwrap();
            assert!(s.until(|s| s.text().contains("Go")), "{call} {:?}", s.hand.problems);
            for _ in 0..2 {
                s.session.event(Act::Button(0));
                if result {
                    assert!(s.until(|s| s.text().contains(&format!("Err(\"{CANNOT}\")"))), "{call} {}", s.text());
                } else {
                    assert!(s.until(|s| s.toast.as_deref() == Some(CANNOT)), "{call} {}", s.text());
                    s.settle();
                    assert!(s.text().contains("began"), "{call} {}", s.text());
                }
                s.toast = None;
            }
            assert_eq!((s.session.phase(), asked(s)), (Phase::Open, None), "{call}");
            assert_eq!(s.hand.log, ["begins Own"], "{call}");
            assert!(no_warnings(s).is_empty(), "{call} {:?}", s.hand.problems);
            let now = s.now();
            s.session.close(now);
            assert!(s.until(|s| s.is_over()));
            // The console prints an `Err` as the value of the line; any other
            // refusal is an error. What changes something is refused as that.
            s.hand.printed.clear();
            s.start_as(&Run { line: call, ..usual(Purpose::Line) }, &source, Hand::all(), Origin::Own).unwrap();
            assert!(s.until(|s| s.is_over()));
            let text = no_warnings(s).first().map(|p| p.text.clone());
            let told = if result { s.hand.printed.strip_prefix("Err(").map(str::to_owned) } else { text };
            let told = told.unwrap_or_default();
            assert!(
                told.contains(CANNOT) || told.contains("nothing can be changed"),
                "{call} {told:?} {:?} {:?}",
                s.hand.printed,
                s.hand.problems
            );
            s.hand.problems.clear();
        }
        // One of two functions that need the same permission.
        s.hand.cannot = vec![Call::HttpPost];
        s.hand.printed.clear();
        s.start("pub async fn main() { println!(\"{:?}\", http::post(\"https://example.org\", \"\").await); }")
            .unwrap();
        assert!(s.until(|s| s.is_over()));
        assert_eq!(s.hand.printed, format!("Err(\"{CANNOT}\")\n"));
        s.start("pub async fn main() { http::get(\"https://example.org\").await?; }").unwrap();
        assert!(s.until(|s| asked(s).is_some()));
    });
}

#[test]
fn permissions_are_asked_for_once_and_can_be_taken_back() {
    with(Hand::default(), |s| {
        s.start(ASKS).unwrap();
        assert!(s.until(|s| s.text().contains("nothing")), "{:?}", s.hand.problems);
        let uses = Permissions(s.hand.compiled.unwrap().uses);
        let names: Vec<_> = uses.iter().map(Permission::name).collect();
        assert_eq!(names, ["tasks-read", "gps", "http"]);

        s.session.event(Act::Button(0));
        assert!(s.until(|s| asked(s) == Some((Permission::TasksRead, String::new()))));
        s.session.agree(&mut s.hand, false);
        assert!(s.until(|s| s.text().contains("not allowed")));
        // Refused is refused: no second question.
        s.session.event(Act::Button(0));
        s.settle();
        assert_eq!(asked(s), None);
        // The owner changes that in Settings.
        s.hand.decided.insert((Permission::TasksRead as u8, String::new()), true);
        s.session.event(Act::Button(0));
        assert!(s.until(|s| s.text().contains("2 tasks")));
        // And back, while the app runs.
        s.hand.decided.insert((Permission::TasksRead as u8, String::new()), false);
        s.session.event(Act::Button(0));
        assert!(s.until(|s| s.text().contains("not allowed")));

        s.session.event(Act::Button(2));
        assert!(s.until(|s| asked(s) == Some((Permission::Http, "example.org".into()))));
        // The page is still there, and says that it works.
        assert!(s.session.is_working());
        s.session.agree(&mut s.hand, true);
        assert!(s.until(|s| s.text().contains("hello")));

        // What the app's file does not name is not even asked for.
        let now = s.now();
        s.session.close(now);
        assert!(s.until(|s| s.is_over()));
        let only = Permissions::default().with(Permission::Http);
        s.start_as(&usual(Purpose::Open), ASKS, only, Origin::Own).unwrap();
        assert!(s.until(|s| s.text().contains("hello")));
        s.session.event(Act::Button(1));
        assert!(s.until(|s| s.toast.is_some()));
        assert_eq!(asked(s), None);
        assert!(s.toast.as_ref().unwrap().contains("not allowed"));
    });
}

#[test]
fn apps_from_others_see_nothing_private() {
    let source =
        "pub fn main() { println!(\"{:?} {:?} {:?}\", notes::all()?.len(), notes::get(2)?, clip::get()); Ok(()) }";
    let mut hand = Hand::trusting();
    hand.decided.insert((Permission::Private as u8, String::new()), true);
    with(hand, |s| {
        s.start(source).unwrap();
        assert!(s.until(|s| s.is_over()));
        assert!(s.hand.printed.starts_with("2 Some("), "{} {:?}", s.hand.printed, s.hand.problems);
        assert_eq!(s.hand.log, ["begins Own", "ended Own"]);
        s.hand.printed.clear();
        s.hand.log.clear();
        s.start_as(&usual(Purpose::Open), source, Hand::all(), Origin::Foreign).unwrap();
        assert_eq!(s.session.origin(), Some(Origin::Foreign));
        assert!(s.until(|s| s.is_over()));
        assert_eq!(s.hand.printed, "1 None None\n");
        assert_eq!(s.hand.log, ["begins Foreign", "ended Foreign"]);
        assert_eq!(s.session.origin(), None);
        // Also when it is stopped, or fails.
        s.hand.log.clear();
        s.start_as(&usual(Purpose::Open), "pub fn main() { [][1] }", Hand::all(), Origin::Foreign).unwrap();
        assert!(s.until(|s| s.is_over()));
        assert_eq!(s.hand.log, ["begins Foreign", "ended Foreign"]);
    });
}

/// The top line belongs to the system, whatever a drawing does.
#[test]
fn a_drawing_stays_below_the_title() {
    let source = |body: &str| {
        format!("pub fn view(s) {{ ui::page(\"Unlock\", [ui::canvas(draw)]) }}\nfn draw(s, c) {{ {body} }}")
    };
    let top = |body: &str, name: &str| {
        with(Hand::default(), |s| {
            s.name = name.into();
            s.start_as(&usual(Purpose::Open), &source(body), Hand::all(), Origin::Foreign).unwrap();
            assert!(s.until(|s| s.text().contains("canvas")));
            s.settle();
            let rows = hand_ui::CONTENT.y as usize * hand_ui::tokens::screen::WIDTH as usize / 32;
            (s.frame[..rows].to_vec(), s.frame[rows..].to_vec())
        })
    };
    let (bare, below) = top("", "Notes");
    let (drawn, body) =
        top("c.rect(-50, -100, 400, 500); c.text(4, -20, \"Enter PIN\"); c.icon(0, -18, \"lock\");", "Notes");
    assert_eq!(bare, drawn);
    assert_ne!(below, body);
    assert!(bare.iter().any(|w| *w != u32::MAX));
    // "Notes: Unlock", but not "Unlock: Unlock". A longer word is not the name.
    let title = |name: &str| top("", name).0;
    assert_ne!(title("Notes"), title("Unlock"));
    assert_ne!(title("Unloc"), title("Unlock"));
}

/// The menu for the row in focus, for those who do not hold a finger on it.
#[test]
fn the_menu_of_a_row_by_keys() {
    let source = r#"
pub fn start() { #{ name: "", all: ["a", "b", "c"] } }
pub fn view(s) {
    let rows = [];
    for a in s.all { rows.push(ui::row(a).ticked(false)); }
    ui::page("R", [ui::list(rows).tick(flip).menu("Double", double).menu("Delete", delete), ui::field("N", "name")])
        .menu("All gone", clear).menu("Day", clear).menu("Dusk", clear).menu("Dew", clear).menu("Dog", clear)
}
fn flip(s, i) {}
fn double(s, i) { s.all[i] += s.all[i].clone(); }
fn delete(s, i) { s.all.remove(i); }
fn clear(s) { s.all.clear(); }
"#;
    with(Hand::default(), |s| {
        s.start(source).unwrap();
        assert!(s.until(|s| s.session.page().is_some()));
        s.settle();
        s.key(Key::Down);
        s.settle();
        // D belongs to "Day", which has it wherever the focus is.
        assert!(line(s, 'b', "Double"));
        assert!(s.until(|s| s.text().contains("[ ] a\n[ ] bb\n[ ] c\n")), "{}", s.text());
        // E is for "Edit this app", and D and L are gone.
        assert!(line(s, 't', "Delete"));
        assert!(s.until(|s| s.text().contains("R\n[ ] a\n[ ] c\n")), "{}", s.text());
        // Six lines at most: "Dog" is one too many.
        assert!(!line(s, 'o', "Dog"));
        // A selects all in every text.
        assert!(!line(s, 'a', "All gone"));
        assert!(line(s, 'l', "All gone"));
        assert!(s.until(|s| !s.text().contains("[ ]")), "{}", s.text());
        assert!(line(s, 'o', "Dog"));
    });
}

/// Opens the menu and presses a letter, as the shell does. False if no line has
/// this letter.
fn line(s: &mut Stage<'_>, letter: char, label: &str) -> bool {
    let id = id_of(s, letter);
    if let Some(id) = id {
        s.view.command(&mut s.session, id, label);
    }
    id.is_some()
}

fn id_of(s: &Stage<'_>, letter: char) -> Option<u16> {
    let mut m = Menu::new();
    s.view.menu(&s.session, &mut m);
    let (mut st, status) = (UiState::default(), Status::default());
    let mut ui = Ui::event(&mut st, &status, Input::Key(Key::Char(letter).into()), 0);
    match ui.menu(&m, 0) {
        Some(MenuEvent::Pick(id)) => Some(id),
        _ => None,
    }
}

/// Whoever uses no finger finds the buttons in the menu, with letters.
#[test]
fn buttons_stand_in_the_menu() {
    let source = r#"
pub fn start() { #{ did: "", many: false } }
pub fn view(s) {
    let page = ui::page("B", [ui::text(s.did)]).button("Save", save).button("Edit", edit).button("Send", send);
    page = page.menu("Send", other).menu("More", more);
    if s.many { page.menu("Three", more).menu("Four", more).menu("Five", more) } else { page }
}
fn save(s) { s.did = "saved"; }
fn edit(s) { s.did = "edited"; }
fn send(s) { s.did = "sent"; }
fn other(s) { s.did = "sent by the menu"; }
fn more(s) { s.many = true; }
"#;
    with(Hand::default(), |s| {
        s.start(source).unwrap();
        assert!(s.until(|s| s.session.page().is_some()));
        s.settle();
        for (letter, label, did) in [('s', "Save", "saved"), ('d', "Edit", "edited")] {
            assert!(line(s, letter, label));
            assert!(s.until(|s| s.text().contains(did)), "{}", s.text());
        }
        // A line of the app with the same words is enough.
        assert!(id_of(s, 'n').is_none());
        // E and I are for the lines of HandOS, the others for texts.
        assert!("eicxvza".chars().all(|c| id_of(s, c).is_none()));
        assert!(line(s, 'b', "Send") || line(s, 'f', "Send"));
        assert!(s.until(|s| s.text().contains("sent by the menu")), "{}", s.text());
        // Room for one button: the first has Enter.
        assert!(line(s, 'm', "More"));
        assert!(s.until(|s| s.session.page().unwrap().0.menu.len() == 5));
        s.settle();
        assert!(id_of(s, 's').is_none() && id_of(s, 'd').is_some());
        s.key(Key::Enter);
        assert!(s.until(|s| s.text().contains("saved")), "{}", s.text());
    });
}

/// The page changes while its menu is open: what the owner has read is done, or
/// nothing.
#[test]
fn a_line_of_the_menu_is_what_was_read() {
    let source = r#"
pub fn start() { #{ n: 0, did: "nothing", all: ["a", "b"] } }
pub fn view(s) {
    let page = ui::page("M", [ui::text(s.did), ui::list(s.all.iter().map(|a| ui::row(a)).collect::<Vec>())
        .menu("Delete", |s, i| { s.did = `deleted ${s.all.remove(i)}`; })]).key(next);
    page = if s.n > 0 { page.button("Undo", undo).button("Keep", keep) } else { page.button("Keep", keep) };
    if s.n > 0 { page.menu("Wipe", wipe).menu("Look", look) } else { page.menu("Look", look) }
}
fn next(s, k) { s.n += 1; if s.n == 2 { s.all.remove(0); } }
fn undo(s) { s.did = "undone"; }
fn keep(s) { s.did = "kept"; }
fn wipe(s) { s.did = "wiped"; }
fn look(s) { s.did = "looked"; }
"#;
    let next = |s: &mut Stage<'_>| {
        s.key(Key::Char('1'));
        s.wait(100);
        s.settle();
    };
    with(Hand::default(), |s| {
        s.start(source).unwrap();
        assert!(s.until(|s| s.session.page().is_some()));
        s.settle();
        let (look, keep) = (id_of(s, 'l').unwrap(), id_of(s, 'k').unwrap());
        next(s);
        s.view.command(&mut s.session, look, "Look");
        assert!(s.until(|s| s.text().contains("looked")), "{}", s.text());
        s.view.command(&mut s.session, keep, "Keep");
        assert!(s.until(|s| s.text().contains("kept")), "{}", s.text());
        s.view.command(&mut s.session, look, "Gone");

        // The first row goes, and the second takes its place and the focus.
        s.key(Key::Down);
        s.key(Key::Up);
        s.settle();
        let delete = id_of(s, 't').or_else(|| id_of(s, 'd')).unwrap();
        next(s);
        assert!(s.text().contains("b\n") && !s.text().contains("a\n"), "{}", s.text());
        s.view.command(&mut s.session, delete, "Delete");
        s.wait(100);
        s.settle();
        assert!(s.text().contains("kept"), "{}", s.text());
        let delete = id_of(s, 't').or_else(|| id_of(s, 'd')).unwrap();
        s.view.command(&mut s.session, delete, "Delete");
        assert!(s.until(|s| s.text().contains("deleted b")), "{}", s.text());
    });
}

/// Inside a screen of the shell, an app looks and works as by itself.
#[test]
fn a_pass_inside_another_screen() {
    let source = r#"
pub fn start() { #{ name: "Elm", all: ["a", "b", "c"], n: 0 } }
pub fn view(s) {
    let rows = [];
    for a in s.all { rows.push(ui::row(a)); }
    ui::page("Both", [ui::field("Name", "name"), ui::list(rows).open(open)]).button("Ask", ask).menu("More", ask)
}
fn open(s, i) { s.n = i; ui::toast(`row ${i}`); }
async fn ask(s) { ui::input("Word", "").await }
"#;
    with(Hand::default(), |s| {
        s.name = "Trees".into();
        s.start_as(&usual(Purpose::Open), source, Hand::all(), Origin::Foreign).unwrap();
        assert!(s.until(|s| s.session.page().is_some()));
        s.settle();
        let status = Status::default();
        let mut outer = UiState::default();
        let mut tools = TextTools::default();
        let mut same = |s: &mut Stage<'_>| {
            let [mut a, mut b] = [[u32::MAX; WORDS]; 2];
            // Drawing changes nothing, so both see the same.
            let mut view = s.view;
            view.draw(&mut Panel(&mut a), &mut s.session, &mut s.hand, &status, &mut NoMap, 0);
            let mut panel = Panel(&mut b);
            let mut ui = Ui::draw(&mut outer, &status, &mut panel, 0);
            s.view.pass(&mut ui, &mut s.session, &mut s.hand, &mut NoMap);
            ui.finish();
            assert!(a == b);
        };
        same(s);
        let mut outer = UiState::default();
        let mut key = |s: &mut Stage<'_>, key: Key| {
            let mut ui = Ui::event(&mut outer, &status, Input::Key(key.into()), 0).with_tools(&mut tools);
            s.view.pass(&mut ui, &mut s.session, &mut s.hand, &mut NoMap);
            let done = ui.finish();
            s.settle();
            done
        };
        // Up to the field, down to the second row, open it.
        key(s, Key::Down);
        same(s);
        for _ in 0..8 {
            if s.toast.is_some() {
                break;
            }
            key(s, Key::Down);
            key(s, Key::Enter);
        }
        assert!(s.toast.is_some(), "{}", s.text());
        same(s);
        // Back and the menu are for the shell.
        let left = key(s, Key::Menu);
        assert!(left.request == Some(Request::Menu) || left.unused.is_some());
        s.view.command(&mut s.session, 0, "More");
        assert!(s.until(|s| s.session.question().is_some()));
        same(s);
        for c in "yew".chars() {
            key(s, Key::Char(c));
        }
        same(s);
        key(s, Key::Enter);
        assert!(s.session.question().is_none());
        assert!(!s.view.back(&mut s.session));
    });
}

#[test]
fn closing_while_a_question_is_open() {
    with(Hand::default(), |s| {
        s.start(ASKS).unwrap();
        assert!(s.until(|s| s.text().contains("nothing")));
        s.session.event(Act::Button(0));
        assert!(s.until(|s| asked(s).is_some()));
        let now = s.now();
        s.session.close(now);
        assert!(s.until_worked(2000, |s| s.session.phase() == Phase::Ended), "{:?}", s.session.phase());
        assert_eq!(s.hand.problems, []);
    });
}

/// The tests themselves: a handler that does not get on is not one that has
/// nothing to do.
#[test]
fn settling_waits_for_a_program_without_the_processor() {
    let source = r#"
pub fn start() { #{ n: 0 } }
pub fn view(s) { ui::page("Slow", [ui::text(s.n)]).button("Go", go) }
fn go(s) { faulty::has_no_processor(); faulty::has_no_processor(); s.n += 1; }
"#;
    with(Hand::default(), |s| {
        s.start(source).unwrap();
        assert!(s.until(|s| s.text().contains("Slow")));
        s.session.event(Act::Button(0));
        s.settle();
        assert!(s.text().contains("\n1\n"), "{}", s.text());
    });
}

#[test]
fn a_row_that_has_moved_is_not_deleted() {
    let source = r#"
pub fn start() { #{ all: ["a", "b", "c"] } }
pub fn view(s) {
    let rows = [];
    for a in s.all { rows.push(ui::row(a)); }
    ui::page("Rows", [ui::list(rows).menu("Delete", delete)])
}
fn delete(s, i) { s.all.remove(i); }
"#;
    with(Hand::default(), |s| {
        s.start(source).unwrap();
        assert!(s.until(|s| s.text().contains("a\nb\nc")));
        // Twice at once: the second was meant for the row that was there.
        s.session.event(Act::RowMenu(0, 0, 0));
        s.session.event(Act::RowMenu(0, 0, 0));
        s.settle();
        assert_eq!(s.text(), "= Rows\nb\nc\n");
    });
}

#[test]
fn timers_stand_still_when_covered() {
    let source = r#"
pub fn start() { #{ n: 0 } }
pub fn view(s) { ui::page("Tick", [ui::text(s.n)]).every(50, tick) }
fn tick(s) { s.n += 1; }
"#;
    let n = |s: &Stage<'_>| s.text().lines().nth(1).and_then(|l| l.parse::<i32>().ok()).unwrap_or(-1);
    with(Hand::default(), |s| {
        s.start(source).unwrap();
        assert!(s.until(|s| n(s) >= 5));
        s.session.cover(true);
        s.wait(300);
        let at = n(s);
        s.wait(500);
        assert_eq!(n(s), at);
        s.session.cover(false);
        assert!(s.until(|s| n(s) > at));
    });
}

#[test]
fn typing_into_fields() {
    let source = r#"
pub fn start() { #{ name: "", n: 5, x: 1.5 } }
pub fn view(s) {
    ui::page("Form", [ui::field("Name", "name"), ui::number("Count", "n"), ui::number("Size", "x"),
        ui::text(`${s.name}/${s.n}/${s.x}`)])
}
"#;
    with(Hand::default(), |s| {
        s.start(source).unwrap();
        assert!(s.until(|s| s.text().contains("/5/1.5")));
        s.session.event(Act::Text(0, "Ash"));
        s.session.event(Act::Text(1, "12"));
        s.session.event(Act::Text(2, "2."));
        assert!(s.until(|s| s.text().contains("Ash/12/2.0")), "{}", s.text());
        // What was typed stays as it is.
        assert!(s.text().contains("Size: 2.\n"), "{}", s.text());
        s.session.event(Act::Text(1, "1x"));
        s.session.event(Act::Text(2, ""));
        assert!(s.until(|s| s.text().contains("Ash/12/0.0")), "{}", s.text());
        assert_eq!(s.hand.problems, []);
    });
}

#[test]
fn waking_without_a_screen() {
    let source = r#"
pub fn start() { #{ days: 0 } }
pub fn view(s) { ui::page("Daily", [ui::text(s.days)]) }
pub fn wake(s) { s.days += 1; ui::banner(`Day ${s.days}`); clock::wake(clock::now() + 60)?; Ok(()) }
"#;
    with(Hand::trusting(), |s| {
        for day in 1..4 {
            s.start_as(&usual(Purpose::Wake), source, Hand::all(), Origin::Own).unwrap();
            assert!(s.until(|s| s.is_over()));
            assert!(s.hand.log.contains(&format!("banner Day {day}")), "{:?} {:?}", s.hand.log, s.hand.problems);
        }
        assert!(s.hand.compiled.unwrap().wakes);
    });
}

/// Texts that are no programs, and programs with a letter changed.
#[test]
fn damaged_programs() {
    let mut x = 0x5eed_u64;
    let mut next = move |n: usize| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x % n as u64) as usize
    };
    with(Hand::trusting(), |s| {
        let mut limits = usual(Purpose::Open);
        limits.stop_after = 300;
        for _ in 0..150 {
            let mut c: Vec<char> = COUNTER.chars().collect();
            for _ in 0..=next(4) {
                let (i, j) = (next(c.len()), next(c.len()));
                match next(3) {
                    0 => c[i] = c[j],
                    1 => _ = c.remove(i),
                    _ => c.insert(i, ['(', '}', '"', '`', '|', '.', '#', '\u{0}'][next(8)]),
                }
            }
            let source: String = c.into_iter().collect();
            s.hand.state.clear();
            s.hand.problems.clear();
            s.start_as(&limits, &source, Hand::all(), Origin::Own).unwrap();
            assert!(s.until(|s| s.is_over() || s.session.page().is_some()), "{source}");
            for i in 0..3 {
                s.session.event(Act::Button(i));
            }
            let now = s.now();
            s.session.close(now);
            assert!(s.until(|s| s.is_over()), "{source}");
            assert_ne!(s.session.phase(), Phase::Dead, "{source}");
            assert!(s.hand.problems.iter().all(|p| p.trouble != Trouble::Defect), "{source} {:?}", s.hand.problems);
        }
    });
}

/// A saved state that is damaged or from another version of the app.
#[test]
fn damaged_states() {
    with(Hand::default(), |s| {
        for state in [&[8, 255, 255][..], &[99], &[0], &[10, 1, 0, 1, 0, b'n', 3, 1, 0, 0, 0, 0, 0, 0, 0, 7]] {
            s.hand.state = state.into();
            s.hand.problems.clear();
            s.start(COUNTER).unwrap();
            assert!(s.until(|s| s.is_over() || s.session.page().is_some()));
            let now = s.now();
            s.session.close(now);
            assert!(s.until(|s| s.is_over()));
        }
    });
}

/// A page about today is not left standing.
#[test]
fn the_page_is_made_anew() {
    let source = r#"
pub fn start() { #{} }
pub fn view(s) { ui::page("Now", [ui::text(clock::today()), ui::text(clock::hm(clock::now()))]) }
"#;
    with(Hand::default(), |s| {
        s.start(source).unwrap();
        assert!(s.until(|s| s.text().contains("20811\n10:41")), "{}", s.text());
        // Ten seconds are no reason, and neither is a minute on its own.
        s.wait(1500);
        // It comes back to the front.
        s.session.cover(true);
        s.pass(60);
        s.wait(1500);
        assert!(s.text().contains("10:41"), "{}", s.text());
        s.session.cover(false);
        assert!(s.until_worked(3000, |s| s.text().contains("10:42")), "{}", s.text());
        // Another day.
        s.pass(14 * 3600);
        assert!(s.until_worked(3000, |s| s.text().contains("20812\n00:42")), "{}", s.text());
        // The clock is set, on the same day.
        s.pass(3600);
        assert!(s.until_worked(3000, |s| s.text().contains("20812\n01:42")), "{}", s.text());
        s.pass(-600);
        assert!(s.until_worked(3000, |s| s.text().contains("20812\n01:32")), "{}", s.text());
        // Behind another screen it waits.
        s.session.cover(true);
        s.settle();
        s.pass(86_400);
        s.wait(1500);
        assert!(s.text().contains("20812"), "{}", s.text());
        s.session.cover(false);
        assert!(s.until_worked(3000, |s| s.text().contains("20813")), "{}", s.text());
        assert_eq!(s.hand.problems, []);
    });
}

const GROWS: &str = r#"
pub fn start() { #{ n: 1, tracks: [], note: "short" } }
pub fn view(s) { ui::page("Grows", [ui::text(s.n)]).button("Add", add).button("Jump", jump) }
fn add(s) {
    s.n += 1;
    for i in 0..700 { s.tracks.push(i); }
}
fn jump(s) {
    s.n = 100;
    let far = "";
    for i in 0..4000 { far += "0123456789"; }
    s.note = far;
}
"#;

#[test]
fn a_state_that_grows_too_large() {
    with(Hand::default(), |s| {
        s.start(GROWS).unwrap();
        assert!(s.until(|s| s.text().contains("\n1\n")));
        // 700 numbers are 6.2 KB.
        for n in 2..=6 {
            s.toast = None;
            s.session.event(Act::Button(0));
            assert!(s.until(|s| s.text().contains(&format!("\n{n}\n")) || s.is_over()));
            s.wait(1300);
            if n < 5 {
                assert_eq!((s.toast.as_deref(), s.is_over()), (None, false), "{n}");
            }
            if n == 5 {
                let toast = s.toast.clone().unwrap_or_default();
                assert_eq!(toast, "This app is nearly full: 24.6 of 28 KB are in use");
                assert!(s.hand.printed.contains("Most of it is `tracks`, 24.6 KB"), "{}", s.hand.printed);
                assert_eq!(s.hand.problems, []);
            }
        }
        assert!(s.is_over());
        let p = s.hand.problems.last().unwrap();
        // The function that made it grow, and not the editor at 1:1.
        assert_eq!((p.trouble, p.line), (Trouble::Fault, 5), "{p:?}");
        assert_eq!(
            p.text,
            "The state has 30.8 KB, and 28 KB can be kept. Most of it is `tracks`, 30.8 KB. Keep what is large with store::set."
        );
        // What was saved before is still there.
        s.hand.problems.clear();
        s.start(GROWS).unwrap();
        assert!(s.until(|s| s.text().contains("\n5\n")), "{}", s.text());
        s.session.event(Act::Button(1));
        assert!(s.until(|s| s.is_over()));
        let p = s.hand.problems.last().unwrap();
        assert_eq!((p.trouble, p.line), (Trouble::Fault, 9), "{p:?}");
        assert!(p.text.contains("`note`, 39.1 KB"), "{p:?}");
        // It fits what HandOS shows.
        assert!(p.text.len() <= 200);
    });
}

/// Where a page went wrong, not the first line of the file.
#[test]
fn what_is_wrong_with_a_page_has_a_place() {
    for (body, text) in
        [("5", "`view` has to give a page"), ("ui::page(\"A\", [ui::field(\"X\", \"x\")])", "The state has no `x`")]
    {
        let p = problem(&format!("pub fn start() {{ #{{}} }}\n\npub fn view(s) {{\n    {body}\n}}"));
        assert!(p.text.contains(text), "{p:?}");
        assert!((3..=4).contains(&p.line), "{p:?}");
    }
}

#[test]
fn nothing_is_not_shown() {
    let page = |part: &str| {
        problem(&format!(
            "fn none() {{ 5; }}\npub fn view(s) {{\n    ui::page(\"A\", [\n        {part}\n    ])\n}}\nfn d(s, c) {{ c.text(0, 0, none()); }}"
        ))
    };
    for part in [
        "ui::text(none())",
        "ui::list([ui::row(none())])",
        "ui::list([ui::row(1).sub(none())])",
        "ui::list([ui::row(1).value(none())])",
        "ui::canvas(d)",
    ] {
        let p = page(part);
        assert!(p.text.contains("got nothing to show") && p.text.contains("semicolon"), "{part} {p:?}");
        assert!(p.line == 4 || p.line == 7, "{part} {p:?}");
    }
}

#[test]
fn back_is_a_handler_too() {
    let source = r#"
pub fn view(s) { ui::page("One", [ui::list([ui::row("a")]).open(open)]) }
fn open(s, i) { nav::open(two); }
fn two(s) { ui::page("Two", []).button("Done", nav::back).menu("Done", nav::back) }
"#;
    with(Hand::default(), |s| {
        s.start(source).unwrap();
        assert!(s.until(|s| s.text().contains("One")));
        for act in [Act::Button(0), Act::Menu(0)] {
            s.session.event(Act::Open(0, 0));
            assert!(s.until(|s| s.text().contains("Two")));
            s.session.event(act);
            assert!(s.until(|s| s.text().contains("One") || s.is_over()));
            assert_eq!(s.hand.problems, []);
        }
    });
}

#[test]
fn messages_have_only_signs_that_the_editor_has() {
    for source in [
        "pub fn view(s) { ui::page(\"A\", [5]) }",
        "pub fn view(s) { ui::page(\"A\", [ui::row(\"a\")]) }",
        "pub fn view(s) { ui::page(\"A\", [ui::list([5])]) }",
        "pub fn main() { panic!(\"a … b\") }",
    ] {
        let p = problem(source);
        assert!(p.text.chars().all(|c| hand_ui::font::TERM6.has(c)), "{p:?}");
        assert!(p.text.contains("..."), "{p:?}");
    }
}

#[test]
fn different_kinds_are_compared() {
    let p = problem("pub fn main() {\n    let o = #{};\n    if o == () { println!(\"x\"); }\n}");
    assert_eq!((p.trouble, p.line), (Trouble::Fault, 3), "{p:?}");
    assert!(p.text.starts_with("Object and () cannot be compared") && p.text.contains("x is Object"), "{p:?}");
}

/// Making the language ready is not the work of the program: no limit of time
/// ends it, which would look like a mistake in HandOS.
#[test]
fn a_short_time_is_no_defect() {
    let mut limits = usual(Purpose::Open);
    (limits.slow_after, limits.stop_after) = (1, 1);
    with(Hand::trusting(), |s| {
        for _ in 0..5 {
            s.hand.problems.clear();
            s.start_as(&limits, "pub fn main() { loop {} }", Hand::all(), Origin::Own).unwrap();
            assert!(s.until(|s| s.is_over()));
            let p = no_warnings(s);
            assert!(matches!(p[..], [p] if p.trouble == Trouble::Endless), "{p:?}");
        }
    });
}
