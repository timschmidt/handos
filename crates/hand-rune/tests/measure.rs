//! Numbers, not checks: `cargo test --profile rune --test measure -- --ignored
//! --nocapture --test-threads=1`.

use hand_rune::pc::{Stage, run, run_with_stack};
use hand_rune::sample::Hand;
use hand_rune::{Set, Setup};
use std::time::Instant;

fn measure(s: &mut Stage<'_>, source: &str) -> (u32, u32, u32) {
    let mut best = (u32::MAX, 0, 0);
    for _ in 0..5 {
        s.hand.state.clear();
        s.start(source).unwrap();
        assert!(s.until(|s| s.is_over() || s.session.page().is_some()), "{:?}", s.hand.problems);
        let now = s.now();
        s.session.close(now);
        assert!(s.until(|s| s.is_over()));
        let c = s.hand.compiled.unwrap();
        best = (best.0.min(c.took), c.peak, c.kept);
    }
    best
}

#[test]
#[ignore = "only prints"]
fn memory_and_time() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    println!("set  program  lines  ms  peak KB  kept KB");
    for (set, keep) in [(Set::Full, false), (Set::Hand, false), (Set::Hand, true)] {
        run(Setup { set, keep, ..Setup::default() }, Hand::trusting(), |s| {
            let app = |n: &str| std::fs::read_to_string(dir.join(format!("../../apps/{n}/main.rn"))).unwrap();
            let mut all = vec![("nothing", "pub fn main() {}".to_owned())];
            all.extend(["tip", "weather", "mines", "habits", "track"].map(|n| (n, app(n))));
            // One large app, made of the helpers of another.
            let mut large = app("track");
            let helpers = large[large.find("// ---- The statistics").unwrap()..].to_owned();
            for i in 0..3 {
                let mut h = helpers.clone();
                for name in [
                    "empty",
                    "add",
                    "height",
                    "speed",
                    "km",
                    "meters",
                    "kmh",
                    "open_file",
                    "read_gpx",
                    "read_point",
                    "decimal",
                    "between",
                    "seconds",
                ] {
                    h = h.replace(&format!("{name}("), &format!("{name}{i}("));
                }
                large += &h;
            }
            all.push(("large", large));
            for (name, source) in all {
                let (ms, peak, kept) = measure(s, &source);
                println!(
                    "{set:?}{}  {name}  {}  {ms}  {}  {}",
                    if keep { "+keep" } else { "" },
                    source.lines().count(),
                    peak / 1024,
                    kept / 1024
                );
            }
        });
    }
}

/// How long things take next to an empty turn of a loop, of which the device
/// does about 170 000 in a second.
#[test]
#[ignore = "only prints"]
fn speed() {
    run(Setup::default(), Hand::trusting(), |s| {
        let mut time = |body: &str, n: u32| {
            let source = format!(
                "fn f(a) {{ a }}\npub fn main() {{ let o = #{{ a: 1, name: \"Elm\" }}; for i in 0..{n} {{ {body} }} }}"
            );
            let mut best = f64::MAX;
            for _ in 0..5 {
                s.start(&source).unwrap();
                assert!(s.until(|s| s.hand.compiled.is_some()));
                let start = Instant::now();
                assert!(s.until(|s| s.is_over()));
                assert_eq!(s.hand.problems.iter().filter(|p| p.line > 0 && p.text != "Not used").count(), 0);
                best = best.min(start.elapsed().as_secs_f64() / f64::from(n) * 1e9);
                s.hand.compiled = None;
            }
            best
        };
        let turn = time("", 400_000);
        println!("empty turn: {turn:.0} ns");
        for body in [
            "f(i);",
            "let x = #{ a: i };",
            "let x = `number ${i}`;",
            "let x = format!(\"{:.1} km\", 1.5);",
            "let x = \"a\" + \"b\";",
            "let x = ui::row(\"Elm\");",
            "let x = ui::row(o.name).sub(\"a\").ticked(true);",
            "let x = ui::row(o.name).value(i);",
            "let x = ui::row(`${o.name}: ${i}`);",
            "let x = clock::hm(i);",
        ] {
            let t = time(body, 40_000) - turn;
            println!("{:7.1} turns  {body}", t / turn);
        }
    });
}

/// Set `HAND_RUNE_STACK` to bytes: ends well if they are enough.
#[test]
#[ignore = "ends the process if the stack is too small"]
fn stack() {
    let Ok(stack) = std::env::var("HAND_RUNE_STACK") else { return };
    let what = std::env::var("HAND_RUNE_SOURCE").unwrap();
    let source = std::fs::read_to_string(what).unwrap();
    run_with_stack(Setup::default(), Hand::trusting(), stack.parse().unwrap(), |s| {
        s.start(&source).unwrap();
        assert!(s.until(|s| s.is_over() || s.session.page().is_some()));
        let now = s.now();
        s.session.close(now);
        assert!(s.until(|s| s.is_over()));
        println!("{:?}", s.hand.problems.first().map(|p| (p.trouble, p.line, p.text.clone())));
    });
}
