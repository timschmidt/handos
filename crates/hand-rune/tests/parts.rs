//! Rune reads a program in parts. Nobody may notice: each message is the same
//! as for the whole, and at the same place.

use hand_rune::pc::run;
use hand_rune::sample::{Hand, Report};
use hand_rune::{Set, Setup};
use hand_rune_abi::host::{Origin, usual};
use hand_rune_abi::msg::{Purpose, Trouble};

/// What Rune says about each text, if it only compiles it.
fn said(texts: &[String], part: usize) -> Vec<Vec<Report>> {
    let setup = Setup { set: Set::Hand, keep: true, part, ..Setup::default() };
    run(setup, Hand::trusting(), |s| {
        let check = |text: &String| {
            s.hand.problems.clear();
            s.start_as(&usual(Purpose::Check), text, Hand::all(), Origin::Own).unwrap();
            assert!(s.until(|s| s.is_over()));
            std::mem::take(&mut s.hand.problems)
        };
        texts.iter().map(check).collect()
    })
}

fn sample(name: &str) -> String {
    let apps = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    std::fs::read_to_string(apps.join(name).join("main.rn")).unwrap()
}

/// Each sample with mistakes: a letter or a line less, or a sign too many.
#[test]
fn mistakes_are_found_at_the_same_place() {
    let mut texts = Vec::new();
    let mut seed = 7_usize;
    for name in ["tip", "weather", "mines", "habits", "track", "tables"] {
        let good = sample(name);
        texts.push(good.clone());
        for i in 0..40 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223) % (1 << 31);
            let mut at = (seed >> 8) % good.len();
            while !good.is_char_boundary(at) {
                at -= 1;
            }
            let mut text = good.clone();
            match i % 4 {
                0 => _ = text.remove(at),
                1 => text.insert_str(at, ["}", "(", "\"", "`", ";", " x ", "/*"][i / 4 % 7]),
                2 => text.insert_str(at, "zz"),
                _ => {
                    let from = text[..at].rfind('\n').map_or(0, |n| n + 1);
                    let to = text[at..].find('\n').map_or(text.len(), |n| at + n + 1);
                    text.replace_range(from..to, "");
                }
            }
            texts.push(text);
        }
    }
    let (whole, parts) = (said(&texts, usize::MAX), said(&texts, 1));
    let wrong = whole.iter().filter(|w| !w.is_empty()).count();
    let other: Vec<_> = whole.iter().zip(&parts).filter(|(w, p)| w != p).collect();
    println!("{} texts, {wrong} with messages, {} differ", texts.len(), other.len());
    assert!(wrong > 100 && other.len() < 5);
    for (whole, parts) in other {
        // Which one of two uses is named, and what else follows from a mistake, can differ.
        assert!(whole.iter().any(|w| w.trouble == Trouble::Compile && parts.contains(w)), "{whole:?}\n{parts:?}");
    }
}

/// Also while it runs, with the functions on the way.
#[test]
fn faults_are_found_at_the_same_place() {
    let text = "use std::cmp::min;\n\nconst MOST = 3;\n\n\
                pub fn main() {\n    let a = [1, 2];\n    first(a)\n}\n\n\
                fn first(a) {\n    second(a, min(7, MOST))\n}\n\n\
                fn second(a, i) {\n    let s = `}${ a.len() }`;\n    println!(\"{s}\");\n    a[i]\n}\n";
    let [whole, parts] = [usize::MAX, 1].map(|part| {
        run(Setup { set: Set::Hand, part, ..Setup::default() }, Hand::trusting(), |s| {
            s.start(text).unwrap();
            assert!(s.until(|s| s.is_over()));
            std::mem::take(&mut s.hand.problems)
        })
    });
    assert_eq!(whole, parts);
    assert!(whole.len() == 1 && whole[0].line == 17 && whole[0].trace.contains("from line 11"), "{whole:?}");
}
