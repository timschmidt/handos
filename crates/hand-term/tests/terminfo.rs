//! The published terminfo entry says what the terminal does: every capability
//! in it is tried, and one that is not known here fails the test.

mod common;

use std::collections::BTreeMap;

use common::{Store, screen};
use hand_term::*;

/// Capabilities of an entry; numbers and flags have an empty value.
fn entry(name: &str) -> BTreeMap<String, String> {
    let text = include_str!("../terminfo/handos.ti");
    let mut caps = BTreeMap::new();
    let mut inside = false;
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        if !line.starts_with('\t') {
            inside = line.starts_with(&format!("{name}|"));
        } else if inside {
            // None of the values contains a comma.
            for cap in line.trim().split(',').map(str::trim).filter(|c| !c.is_empty()) {
                let (name, value) = cap.split_once('=').unwrap_or((cap.split('#').next().unwrap(), ""));
                assert!(caps.insert(name.to_string(), unescape(value)).is_none(), "{name} twice");
            }
        }
    }
    assert!(!caps.is_empty());
    caps
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        out.push(match c {
            '\\' => match it.next().unwrap() {
                'E' => '\x1b',
                'r' => '\r',
                'n' => '\n',
                other => panic!("escape {other}"),
            },
            '^' => match it.next().unwrap() {
                '?' => '\x7f',
                c => (c as u8 & 0x1f) as char,
            },
            // A pause.
            '$' => {
                it.find(|&c| c == '>');
                continue;
            }
            c => c,
        });
    }
    out
}

/// Fill in parameters: the part of the language of terminfo(5) that is used.
fn fill(s: &str, params: &[i32]) -> String {
    let mut p = params.to_vec();
    p.resize(9, 0);
    let mut out = String::new();
    let mut stack: Vec<i32> = Vec::new();
    let c: Vec<char> = s.chars().collect();
    let mut i = 0;
    // Skip to the matching %e or %;, over inner conditions.
    let skip = |mut i: usize, stop_at_else: bool| {
        let mut depth = 0;
        while i + 1 < c.len() {
            if c[i] == '%' {
                match c[i + 1] {
                    '?' => depth += 1,
                    ';' if depth == 0 => return i + 2,
                    ';' => depth -= 1,
                    'e' if depth == 0 && stop_at_else => return i + 2,
                    _ => {}
                }
                i += 1;
            }
            i += 1;
        }
        c.len()
    };
    while i < c.len() {
        if c[i] != '%' {
            out.push(c[i]);
            i += 1;
            continue;
        }
        i += 2;
        match c[i - 1] {
            'i' => (p[0], p[1]) = (p[0] + 1, p[1] + 1),
            'p' => {
                stack.push(p[c[i].to_digit(10).unwrap() as usize - 1]);
                i += 1;
            }
            // Without a %p before, as in u6, the parameters come in order.
            'd' => out += &stack.pop().unwrap_or_else(|| p.remove(0)).to_string(),
            'c' => out.push(stack.pop().unwrap() as u8 as char),
            '{' => {
                let end = i + c[i..].iter().position(|&c| c == '}').unwrap();
                stack.push(c[i..end].iter().collect::<String>().parse().unwrap());
                i = end + 1;
            }
            op @ ('-' | '<' | '=' | '|') => {
                let (b, a) = (stack.pop().unwrap(), stack.pop().unwrap());
                stack.push(match op {
                    '-' => a - b,
                    '<' => (a < b) as i32,
                    '=' => (a == b) as i32,
                    _ => a | b,
                });
            }
            '?' | ';' => {}
            't' if stack.pop().unwrap() != 0 => {}
            't' => i = skip(i, true),
            'e' => i = skip(i, false),
            other => panic!("%{other} in {s:?}"),
        }
    }
    out
}

const START: &str = "\x1b[2J\x1b[Habcdefgh\r\nijklmnop\r\nqrstuvwx\x1b[2;4H";

/// Rows (separated by /) and cursor after some output, from [`START`].
fn after(bytes: &str) -> (String, usize, usize) {
    let mut store = Store::new(12, 4, 2000);
    let mut term = store.term(12, 4);
    term.feed(START.as_bytes());
    term.feed(bytes.as_bytes());
    let c = term.cursor().unwrap_or(Cursor { row: 99, col: 99, shape: CursorShape::Block, blink: false });
    (screen(&term).join("/"), c.col, c.row)
}

/// Style of the first cell written after some output.
fn style(bytes: &str) -> Style {
    let mut store = Store::new(12, 4, 2000);
    let mut term = store.term(12, 4);
    term.feed(format!("{bytes}x").as_bytes());
    let mut row = Row::new();
    term.row(0, &mut row);
    row.cells()[0].style()
}

fn modes(bytes: &str) -> KeyModes {
    let mut store = Store::new(12, 4, 2000);
    let mut term = store.term(12, 4);
    term.feed(bytes.as_bytes());
    term.key_modes()
}

fn key(key: Key, mods: Mods) -> String {
    // Programs that read keys switch the keypad on with smkx.
    let modes = KeyModes { app_cursor: true, app_keypad: true, ..KeyModes::default() };
    String::from_utf8(encode(key, mods, modes).as_slice().to_vec()).unwrap()
}

#[test]
fn every_capability_does_what_it_says() {
    let caps = entry("handos");
    let get = |name: &str| caps[name].as_str();
    let same = "abcdefgh/ijklmnop/qrstuvwx/";
    for (name, value) in &caps {
        let v = value.as_str();
        let f = |p: &[i32]| fill(v, p);
        let is = |bytes: &str, text: &str, col: usize, row: usize| {
            assert_eq!(after(bytes), (text.to_string(), col, row), "{name}");
        };
        let styled = |s: Style| assert_eq!(style(v), s, "{name}");
        let sends = |k: Key, m: Mods| assert_eq!(key(k, m), v, "{name}");
        const NONE: Mods = Mods::NONE;
        const SHIFT: Mods = Mods::SHIFT;
        match name.as_str() {
            // Flags and numbers.
            "am" => is("\x1b[1;12Hxy", "abcdefgh   x/yjklmnop/qrstuvwx/", 1, 1),
            "xenl" => is("\x1b[1;12Hx\r\n-", "abcdefgh   x/-jklmnop/qrstuvwx/", 1, 1),
            "mir" => is("\x1b[4h\x1b[1;1H-", "-abcdefgh/ijklmnop/qrstuvwx/", 1, 0),
            "msgr" => {
                let t = after("\x1b[7m\x1b[1;1Hz");
                assert_eq!(t.0, "zbcdefgh/ijklmnop/qrstuvwx/");
            }
            "bce" => {
                let mut store = Store::new(12, 4, 0);
                let mut term = store.term(12, 4);
                term.feed(b"\x1b[42m\x1b[2J");
                let mut row = Row::new();
                term.row(3, &mut row);
                assert!(row.cells().len() == 12 && row.cells().iter().all(|c| c.style() == Style::INVERSE));
            }
            // A status line, no pad character, default colours, the standard sizes.
            "hs" | "npc" | "AX" | "cols" | "lines" => {}
            "it" => is("\t", same, 8, 1),
            "wsl" => assert!(include_str!("../terminfo/handos.ti").contains(&format!("wsl#{TITLE_MAX}"))),

            "bel" => assert_eq!(v, "\x07"),
            "bold" => styled(Style::BOLD),
            "dim" => styled(Style::DIM),
            "rev" | "smso" => styled(Style::INVERSE),
            "smul" => styled(Style::UNDERLINE),
            "sitm" => styled(Style::ITALIC),
            "smxx" => styled(Style::STRIKE),
            "invis" => styled(Style::HIDDEN),
            "rmso" | "rmul" | "ritm" | "rmxx" | "sgr0" => {
                let on = ["smso", "smul", "sitm", "smxx", "bold"].map(get).concat();
                let off = match name.as_str() {
                    "rmso" => Style::INVERSE,
                    "rmul" => Style::UNDERLINE,
                    "ritm" => Style::ITALIC,
                    "rmxx" => Style::STRIKE,
                    _ => Style::BOLD | Style::INVERSE | Style::UNDERLINE | Style::ITALIC | Style::STRIKE,
                };
                assert_eq!(style(&on).bits() & !off.bits(), style(&(on + v)).bits(), "{name}");
            }
            "sgr" => {
                // standout, underline, reverse, blink, dim, bold, invisible, protected, drawing set
                let all = [Style::INVERSE, Style::UNDERLINE, Style::INVERSE, Style::PLAIN, Style::DIM, Style::BOLD];
                for (i, s) in all.into_iter().enumerate() {
                    let mut p = [0; 9];
                    p[i] = 1;
                    assert_eq!(style(&f(&p)), s, "sgr {i}");
                }
                is(&f(&[0, 0, 0, 0, 0, 0, 0, 0, 1]), same, 3, 1);
                assert_eq!(
                    after(&(f(&[0, 0, 0, 0, 0, 0, 0, 0, 1]) + "q" + &f(&[0]) + "q")).0,
                    "abcdefgh/ijk─qnop/qrstuvwx/"
                );
            }
            "smacs" | "rmacs" => {
                is(&format!("{}qx{}qx", get("smacs"), get("rmacs")), "abcdefgh/ijk─│qxp/qrstuvwx/", 7, 1)
            }
            "acsc" => {
                let letters: String = v.chars().step_by(2).collect();
                let drawn = after(&format!("\x1b[2J\x1b[H{}{letters}", get("smacs"))).0.replace('/', "");
                assert_eq!(drawn, "◆▒°±␋┘┐┌└┼⎺⎻─⎼⎽├┤┴┬│≤≥π≠£·");
            }

            "cr" => is(v, same, 0, 1),
            "home" => is(v, same, 0, 0),
            "clear" => is(v, "///", 0, 0),
            "cup" => is(&f(&[2, 5]), same, 5, 2),
            "hpa" => is(&f(&[6]), same, 6, 1),
            "vpa" => is(&f(&[3]), same, 3, 3),
            "cub1" => is(v, same, 2, 1),
            "cuf1" => is(v, same, 4, 1),
            "cuu1" => is(v, same, 3, 0),
            "cud1" | "ind" => {
                is(v, same, 3, 2);
                is(&format!("\x1b[4;3H{v}"), "ijklmnop/qrstuvwx//", 2, 3);
            }
            "cub" => is(&f(&[2]), same, 1, 1),
            "cuf" => is(&f(&[2]), same, 5, 1),
            "cuu" => is(&f(&[9]), same, 3, 0),
            "cud" => is(&f(&[2]), same, 3, 3),
            "ht" => is(v, same, 8, 1),
            "cbt" => is(&format!("\x1b[10G{v}"), same, 8, 1),
            "hts" => is(&format!("{v}\r\t"), same, 3, 1),
            "tbc" => is(&format!("{v}\t"), same, 11, 1),
            "nel" => is(v, same, 0, 2),
            "ri" => {
                is(v, same, 3, 0);
                is(&format!("\x1b[H{v}"), "/abcdefgh/ijklmnop/qrstuvwx", 0, 0);
            }
            "indn" => is(&f(&[2]), "qrstuvwx///", 3, 1),
            "rin" => is(&f(&[2]), "//abcdefgh/ijklmnop", 3, 1),
            "csr" => is(&(f(&[1, 2]) + "\x1b[3;1H\n"), "abcdefgh/qrstuvwx//", 0, 2),
            "sc" | "rc" => is(&format!("{}\x1b[4;9H{}", get("sc"), get("rc")), same, 3, 1),

            "ed" => is(v, "abcdefgh/ijk//", 3, 1),
            "el" => is(v, "abcdefgh/ijk/qrstuvwx/", 3, 1),
            "el1" => is(v, "abcdefgh/    mnop/qrstuvwx/", 3, 1),
            "ech" => is(&f(&[2]), "abcdefgh/ijk  nop/qrstuvwx/", 3, 1),
            "dch" => is(&f(&[2]), "abcdefgh/ijknop/qrstuvwx/", 3, 1),
            "dch1" => is(v, "abcdefgh/ijkmnop/qrstuvwx/", 3, 1),
            "ich" => is(&f(&[2]), "abcdefgh/ijk  lmnop/qrstuvwx/", 3, 1),
            "dl" => is(&f(&[2]), "abcdefgh///", 0, 1),
            "dl1" => is(v, "abcdefgh/qrstuvwx//", 0, 1),
            "il" => is(&f(&[2]), "abcdefgh///ijklmnop", 0, 1),
            "il1" => is(v, "abcdefgh//ijklmnop/qrstuvwx", 0, 1),
            "rep" => is(&f(&['z' as i32, 4]), "abcdefgh/ijkzzzzp/qrstuvwx/", 7, 1),
            "smir" => is(&format!("{v}z"), "abcdefgh/ijkzlmnop/qrstuvwx/", 4, 1),
            "rmir" => is(&format!("\x1b[4h{v}z"), "abcdefgh/ijkzmnop/qrstuvwx/", 4, 1),
            "rmam" => is(&format!("{v}\x1b[1;12Hxyz"), "abcdefgh   z/ijklmnop/qrstuvwx/", 11, 0),
            "smam" => is(&format!("\x1b[?7l{v}\x1b[1;12Hxy"), "abcdefgh   x/yjklmnop/qrstuvwx/", 1, 1),
            "smcup" | "rmcup" => {
                is(&(get("smcup").to_string() + "\x1b[Hfull"), "full///", 4, 0);
                is(&(get("smcup").to_string() + "\x1b[Hfull" + get("rmcup")), same, 3, 1);
            }
            "civis" => assert_eq!(after(v).1, 99),
            "cnorm" => is(&(get("civis").to_string() + v), same, 3, 1),
            "cvvis" | "Ss" | "Se" => {
                let shape = |bytes: String| {
                    let mut store = Store::new(12, 4, 0);
                    let mut term = store.term(12, 4);
                    term.feed(bytes.as_bytes());
                    term.cursor().map(|c| (c.shape, c.blink)).unwrap()
                };
                match name.as_str() {
                    "cvvis" => assert_eq!(shape(v.into()), (CursorShape::Block, true)),
                    "Ss" => assert_eq!(shape(f(&[5])), (CursorShape::Bar, true)),
                    _ => assert_eq!(shape(fill(get("Ss"), &[4]) + v), (CursorShape::Block, false)),
                }
            }
            "flash" => {
                let mut store = Store::new(12, 4, 0);
                let mut term = store.term(12, 4);
                let (on, off) = v.split_at(v.len() / 2);
                term.feed(on.as_bytes());
                assert!(term.reversed());
                term.feed(off.as_bytes());
                assert!(!term.reversed());
            }
            "rs1" | "rs2" | "is2" => {
                let spoil = "\x1b[?7l\x1b[4h\x1b[1;4m\x1b[?1h\x1b=\x1b[2;3r\x1b[?6h\x1b[?25l\x1b(0";
                assert_eq!(style(&format!("{spoil}{v}\x1b[H")), Style::PLAIN);
                assert_eq!(modes(&format!("{spoil}{v}")), KeyModes::default());
                let t = after(&format!("{spoil}{v}\x1b[2J\x1b[1;12Hqq"));
                assert_eq!(t, ("           q/q//".into(), 1, 1));
            }
            "E3" => {
                let mut store = Store::new(12, 4, 1000);
                let mut term = store.term(12, 4);
                term.feed(b"\n\n\n\n\n\n\n");
                assert!(term.view().1 > 0);
                term.feed(v.as_bytes());
                assert_eq!(term.view().1, 0);
            }
            "tsl" | "fsl" | "dsl" => {
                let mut store = Store::new(12, 4, 0);
                let mut term = store.term(12, 4);
                term.feed(format!("{}title{}", get("tsl"), get("fsl")).as_bytes());
                assert_eq!(term.title(), "title");
                term.feed(get("dsl").as_bytes());
                assert_eq!(term.title(), "");
            }
            "u7" | "u6" | "u9" | "u8" => {
                let mut store = Store::new(12, 4, 0);
                let mut term = store.term(12, 4);
                term.feed(format!("\x1b[3;5H{}{}", get("u7"), get("u9")).as_bytes());
                assert_eq!(term.replies(), (fill(get("u6"), &[2, 4]) + get("u8")).as_bytes());
            }
            "Sync" => {
                let mut store = Store::new(12, 4, 0);
                let mut term = store.term(12, 4);
                term.feed(f(&[1]).as_bytes());
                assert!(term.in_update());
                term.feed(f(&[2]).as_bytes());
                assert!(!term.in_update());
            }

            "smkx" => assert_eq!(modes(v), KeyModes { app_cursor: true, app_keypad: true, ..KeyModes::default() }),
            "rmkx" => assert_eq!(modes(&(get("smkx").to_string() + v)), KeyModes::default()),
            "BE" | "BD" => {
                assert!(modes(get("BE")).bracketed_paste);
                assert!(!modes(&(get("BE").to_string() + get("BD"))).bracketed_paste);
            }
            "PS" | "PE" | "fe" | "fd" | "kxIN" | "kxOUT" => {
                let mut store = Store::new(12, 4, 0);
                let mut term = store.term(12, 4);
                term.feed((get("BE").to_string() + get("fe")).as_bytes());
                let mut sent = Vec::new();
                term.paste("x", |b| sent.extend_from_slice(b));
                assert_eq!(sent, format!("{}x{}", get("PS"), get("PE")).as_bytes());
                assert_eq!((term.focus(true), term.focus(false)), (get("kxIN").as_bytes(), get("kxOUT").as_bytes()));
                term.feed(get("fd").as_bytes());
                assert_eq!(term.focus(true), b"");
            }

            "kbs" => sends(Key::Backspace, NONE),
            "kcbt" => sends(Key::Tab, SHIFT),
            "kcuu1" => sends(Key::Up, NONE),
            "kcud1" => sends(Key::Down, NONE),
            "kcuf1" => sends(Key::Right, NONE),
            "kcub1" => sends(Key::Left, NONE),
            "khome" => sends(Key::Home, NONE),
            "kend" => sends(Key::End, NONE),
            "kich1" => sends(Key::Insert, NONE),
            "kdch1" => sends(Key::Delete, NONE),
            "kpp" => sends(Key::PageUp, NONE),
            "knp" => sends(Key::PageDown, NONE),
            "kent" => sends(Key::KeypadEnter, NONE),
            "kri" => sends(Key::Up, SHIFT),
            "kind" => sends(Key::Down, SHIFT),
            "kRIT" => sends(Key::Right, SHIFT),
            "kLFT" => sends(Key::Left, SHIFT),
            "kHOM" => sends(Key::Home, SHIFT),
            "kEND" => sends(Key::End, SHIFT),
            "kIC" => sends(Key::Insert, SHIFT),
            "kDC" => sends(Key::Delete, SHIFT),
            "kPRV" => sends(Key::PageUp, SHIFT),
            "kNXT" => sends(Key::PageDown, SHIFT),
            _ => match name.strip_prefix("kf").and_then(|n| n.parse().ok()) {
                Some(n @ 1..=12) => sends(Key::F(n), NONE),
                _ => panic!("{name} is not tested"),
            },
        }
    }
}

#[test]
fn colours_become_styles() {
    let caps = entry("handos-256color");
    let mut names: Vec<&str> = caps.keys().map(String::as_str).collect();
    names.sort();
    assert_eq!(names, ["colors", "op", "pairs", "setab", "setaf", "use"]);
    for (color, want) in [(1, Style::BOLD), (2, Style::PLAIN), (8, Style::DIM), (9, Style::BOLD), (196, Style::BOLD)] {
        assert_eq!(style(&fill(&caps["setaf"], &[color])), want, "text {color}");
    }
    for (color, want) in [(0, Style::PLAIN), (4, Style::INVERSE), (12, Style::INVERSE), (240, Style::INVERSE)] {
        assert_eq!(style(&fill(&caps["setab"], &[color])), want, "background {color}");
    }
    assert_eq!(style(&(fill(&caps["setab"], &[4]) + &fill(&caps["setaf"], &[1]) + &caps["op"])), Style::PLAIN);
}

/// The key codes are also those of the entry that is announced.
#[test]
#[ignore = "needs infocmp"]
fn keys_are_those_of_xterm() {
    let out = std::process::Command::new("infocmp").args(["-1", "-x", TERM]).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let mut seen = 0;
    for (name, value) in entry("handos").iter().filter(|(n, _)| n.starts_with('k')) {
        let line = text.lines().find_map(|l| l.trim().strip_prefix(&format!("{name}=")));
        let line = line.unwrap_or_else(|| panic!("{name} is not in {TERM}"));
        assert_eq!(&unescape(line.trim_end_matches(',')), value, "{name}");
        seen += 1;
    }
    assert!(seen > 30);
}
