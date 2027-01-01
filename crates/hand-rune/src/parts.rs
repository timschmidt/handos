//! Cuts a program into parts that Rune reads one by one.
//!
//! For each text Rune makes a tree in two lists that grow to twice their size.
//! For a program of 480 lines one of them wants 300 KB in one piece, which the
//! device does not have for sure. All sources of a program are one module, so
//! a cut between two items changes nothing but the places in messages, and
//! the engine brings these back.

use alloc::vec::Vec;

/// What an item can begin with. A cut is only made before one of these.
const BEGINS: [&str; 12] =
    ["fn ", "pub ", "async ", "struct ", "enum ", "const ", "use ", "impl ", "mod ", "//", "/*", "#["];

/// Where the parts of a text begin, the first at 0. Each but the last is at
/// least `long` bytes.
pub fn cut(text: &str, long: usize) -> Vec<u32> {
    let all = text.as_bytes();
    let mut starts = Vec::from([0]);
    // Brackets that are open, and in `quoted` how many there were at the begin
    // of each `${` of a template.
    let (mut open, mut quoted) = (0_i32, Vec::new());
    // Whether an item is over, and nothing has come since.
    let mut over = false;
    let mut i = 0;
    while let Some(&b) = all.get(i) {
        let next = all.get(i + 1).copied().unwrap_or(0);
        if over && i > 0 && all[i - 1] == b'\n' && open == 0 {
            let begin = starts.last().map_or(0, |s| *s as usize);
            if i - begin >= long && BEGINS.iter().any(|w| all[i..].starts_with(w.as_bytes())) {
                starts.push(i as u32);
            }
        }
        // A comment belongs to what comes after it.
        over &= b.is_ascii_whitespace();
        match b {
            b'/' if next == b'/' => {
                i += all[i..].iter().position(|b| *b == b'\n').unwrap_or(all.len() - i);
                continue;
            }
            b'/' if next == b'*' => {
                let end = all.get(i + 2..).and_then(|a| a.windows(2).position(|w| w == b"*/"));
                let Some(end) = end else { return starts };
                i += end + 4;
                continue;
            }
            b' ' | b'\t' | b'\r' | b'\n' => {
                i += 1;
                continue;
            }
            _ => {}
        }
        match b {
            b'"' => i = quote(all, i + 1, b'"').0,
            // A label has no quote at its end.
            b'\'' if next == b'\\' => i = quote(all, i + 1, b'\'').0,
            b'\'' => {
                let letter = text.get(i + 1..).and_then(|t| t.chars().next()).map_or(1, char::len_utf8);
                i += if all.get(i + 1 + letter) == Some(&b'\'') { letter + 1 } else { 0 };
            }
            b'`' => {
                let (end, more) = quote(all, i + 1, b'`');
                i = end;
                if more {
                    quoted.push(open);
                    open += 1;
                }
            }
            b'(' | b'[' | b'{' => open += 1,
            b')' | b']' | b'}' => {
                open -= 1;
                if b == b'}' && quoted.last() == Some(&open) {
                    // Back in the template.
                    let (end, more) = quote(all, i + 1, b'`');
                    i = end;
                    if more {
                        open += 1;
                    } else {
                        quoted.pop();
                    }
                } else {
                    over = b == b'}' && open == 0;
                }
            }
            b';' => over = open == 0,
            _ => {}
        }
        i += 1;
    }
    starts
}

/// Where a string ends whose first letter is at `i`. Of a template this can
/// be the `{` of an expression in it; then the other one is true.
fn quote(all: &[u8], mut i: usize, end: u8) -> (usize, bool) {
    while let Some(&b) = all.get(i) {
        match b {
            b'\\' => i += 1,
            b'$' if end == b'`' && all.get(i + 1) == Some(&b'{') => return (i + 1, true),
            _ if b == end => return (i, false),
            _ => {}
        }
        i += 1;
    }
    (i, false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{string::String, vec};

    fn parts(text: &str) -> Vec<&str> {
        let starts = cut(text, 1);
        let ends = starts[1..].iter().copied().chain([text.len() as u32]);
        starts.iter().zip(ends).map(|(a, b)| &text[*a as usize..b as usize]).collect()
    }

    #[test]
    fn cuts_are_between_items() {
        let all = [
            "use hand::ui;\n",
            "// What it is\nconst A = #{ a: 1 };\n\n",
            "pub fn a() {\n    let s = \"}\nfn x() {\";\n}\n",
            "#[test]\nfn b() {\n    `}\nfn y() ${if a { `${1}` } else { \"}`\" }}\nfn z() {`\n}\n",
            "/* }\nfn c() {\n*/\nfn d() { '{'; '\\''; 'é'; 'a: loop { break 'a; } }\n",
            "struct S { a, b }\n",
            "fn e() {}\n",
        ];
        let text: String = all.iter().copied().collect();
        assert_eq!(parts(&text), all);
        let long = cut(&text, 60);
        assert!(long.windows(2).all(|w| w[1] - w[0] >= 60) && long.len() > 2);
    }

    #[test]
    fn what_goes_on_is_not_cut() {
        for text in [
            "const A = {\n1\n}\n+ 2;\n",
            "fn a() {\nfn b() {}\n\nfn c() {\n",
            "const A = [\n1;\n\nfn",
            "\"abc\nfn a",
            "",
        ] {
            assert_eq!(parts(text), vec![text]);
        }
    }

    #[test]
    fn any_text_is_cut_into_itself() {
        let signs = ["{", "}", "`", "${", "\"", "'", "\\", "\n", "fn ", ";", "//", "/*", "*/", "é", " ", "(", ")"];
        let mut seed = 1_u32;
        for _ in 0..20_000 {
            let mut text = String::new();
            for _ in 0..seed % 40 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                text += signs[(seed >> 16) as usize % signs.len()];
            }
            seed = seed.wrapping_add(1).wrapping_mul(1_664_525);
            assert_eq!(parts(&text).concat(), text);
        }
    }
}
