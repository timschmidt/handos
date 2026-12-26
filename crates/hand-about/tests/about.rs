//! The list is complete and can be shown.
use hand_about::{PARTS, page};
use hand_ui::font::{SMALL, UI, UI_BOLD};

const W: i32 = 224;

#[test]
fn every_part_has_a_text_that_the_fonts_can_show() {
    assert!(PARTS.len() > 10);
    assert_eq!((PARTS[0].name, PARTS[0].licence), ("HandOS", "MIT OR Apache-2.0"));
    for p in PARTS {
        assert!(!p.name.is_empty() && !p.licence.is_empty(), "{p:?}");
        assert!(p.text.len() > 200, "{}: no licence text", p.name);
        for c in p.name.chars().chain(p.text.chars()).filter(|c| *c != '\n') {
            assert!(UI.has(c) && SMALL.has(c), "{}: {c:?} is in no font", p.name);
        }
        // What the licences themselves ask to be passed on.
        let must = match p.licence {
            "Apache-2.0" => "TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION",
            "MIT" => "The above copyright notice and this permission notice shall be included",
            "BSD-3-Clause" | "BSD-2-Clause" => "Redistributions in binary form must reproduce the above copyright",
            "OFL-1.1" => "SIL OPEN FONT LICENSE",
            "CDLA-Permissive-2.0" => "makes available the text of this agreement with the shared Data",
            _ => "",
        };
        assert!(p.text.contains(must), "{}: not the text of {}", p.name, p.licence);
        // These two name nobody in their text.
        if !["Apache-2.0", "CDLA-Permissive-2.0"].contains(&p.licence) {
            assert!(p.text.to_lowercase().contains("copyright") || p.text.contains("(c)"), "{}: whose?", p.name);
        }
    }
    let names = PARTS[1..].iter().map(|p| (p.name.to_lowercase(), p.version));
    assert!(names.is_sorted(), "by name");
}

/// The pages of every text follow each other without losing or repeating a
/// word, for several page sizes and fonts.
#[test]
fn pages_hold_the_whole_text() {
    for font in [&UI, &SMALL, &UI_BOLD] {
        for lines in [1, 7, 18, 22, 10_000] {
            // One text for each licence is enough.
            for (i, p) in PARTS.iter().enumerate().filter(|(i, p)| PARTS[..*i].iter().all(|q| q.text != p.text)) {
                let cut = |s: &str| font.break_line(s, W);
                // With one line to a page the longest text has a thousand
                // pages; look at its first ones.
                let count = page(p.text, 0, lines, cut).count;
                let mut at = 0;
                for n in 0..count.min(40) {
                    let g = page(p.text, n, lines, cut);
                    assert_eq!(g.count, count);
                    assert!(p.text[at..g.start].trim().is_empty(), "part {i}, page {n}");
                    let shown = font.lines(p.text[g.start..g.end].trim_end(), W);
                    let (mut k, mut last) = (0, "");
                    for l in shown {
                        assert!(font.width(l.trim_end()) <= W);
                        (k, last) = (k + 1, l);
                    }
                    assert!((1..=lines).contains(&k), "{k} lines, the last {last:?}");
                    at = g.end;
                }
                if count <= 40 {
                    assert!(p.text[at..].trim().is_empty(), "the end is shown");
                }
                assert_eq!(page(p.text, count + 5, lines, cut), page(p.text, count - 1, lines, cut));
            }
        }
    }
}

#[test]
fn odd_texts() {
    let cut = |s: &str| UI.break_line(s, 50);
    for text in
        ["", "\n", "\n\n\n\n\n\n", "a", "wwwwwwwwwwwwwwwwwwwwwwwwwwwwwww", "é é é é é é é é é é é é é é é é é\n"]
    {
        for lines in 0..4 {
            let count = page(text, 0, lines, cut).count;
            for n in 0..count + 2 {
                let g = page(text, n, lines, cut);
                assert!(text.get(g.start..g.end).is_some(), "{text:?} {n} {lines}: {g:?}");
            }
        }
    }
    // A function that does not get on: it ends.
    assert_eq!(page("abc", 3, 2, |_| (0, Some(0))).count, 1);
}
