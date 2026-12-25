//! The file that ships, read as the device does, and damaged copies of it.
use hand_reference::format::{BLOCK, mark};
use hand_reference::{FILE, Found, Id, Kind, LineKind, Look, Measure, Memory, Page, Reference, Row, Span, Style};
use hand_ui::font::{self as fonts, Font};

/// Columns and fonts as in the reader.
struct Screen(i32);

impl Screen {
    fn font(kind: LineKind, style: Style) -> &'static Font {
        match (kind, style) {
            (LineKind::Heading, _) | (LineKind::Text, Style::Bold) => &fonts::HEAD,
            (LineKind::Code | LineKind::Output | LineKind::Declaration, _) | (_, Style::Code) => &fonts::TERM6,
            _ => &fonts::UI,
        }
    }
}

impl Measure for Screen {
    fn width(&self, _: LineKind) -> i32 {
        self.0
    }

    fn advance(&self, kind: LineKind, style: Style, c: char) -> i32 {
        Self::font(kind, style).advance(c)
    }
}

fn reference() -> Reference<'static> {
    Reference::open(FILE).expect("the file that ships")
}

fn found(query: &str) -> Vec<&'static str> {
    let (r, mut f) = (reference(), Found::new());
    r.search(query, &mut f);
    f.iter().map(|i| r.entry(i).unwrap().name).collect()
}

/// `|` in the line is the cursor.
fn under(line: &str) -> Vec<&'static str> {
    let (r, mut f) = (reference(), Found::new());
    let at = line.find('|').unwrap();
    r.look_up(&line.replace('|', ""), at, &mut f);
    f.iter().map(|i| r.entry(i).unwrap().name).collect()
}

fn completed(before: &str) -> Vec<&'static str> {
    reference().complete(before).map(|e| e.name).collect()
}

fn text(row: &Row<'_>) -> String {
    row.spans().map(|s| s.text).collect()
}

#[test]
fn every_page_opens_and_its_links_lead_somewhere() {
    let (r, mut memory) = (reference(), Memory::new());
    assert!(r.check());
    assert!(FILE.len() <= 400 * 1024, "{}", FILE.len());
    assert_eq!(r.entries().count(), r.len());
    let mut linked = vec![false; r.len()];
    for e in r.entries() {
        let page = r.page(e.id, &mut memory).unwrap_or_else(|_| panic!("{}", e.name));
        assert_eq!(page.entry, e);
        assert!(page.rows(Screen(224)).count() > 0, "{}", e.name);
        for l in page.links() {
            linked[usize::from(l.0)] = true;
        }
        if let Some(p) = e.parent {
            assert!(r.children(p).any(|c| c.id == e.id));
        }
    }
    // Chapters and modules are in the list of contents.
    for e in r.entries().filter(|e| !matches!(e.kind, Kind::Chapter | Kind::Module)) {
        assert!(linked[usize::from(e.id.0)], "nothing leads to {}", e.name);
    }
}

#[test]
fn rows_fit_and_lose_nothing() {
    let (r, mut memory) = (reference(), Memory::new());
    for e in r.entries() {
        let page = r.page(e.id, &mut memory).unwrap();
        let whole: String = page.rows(Screen(i32::MAX)).map(|r| text(&r)).collect();
        for width in [90, 160, 224] {
            let mut cut = String::new();
            for row in page.rows(Screen(width)) {
                let t = text(&row);
                assert!(!t.contains(|c: char| c.is_control()), "{}: {t:?}", e.name);
                // Spaces may hang over at the end.
                let mut left = t.trim_end().chars().count();
                let mut x = 0;
                for s in row.spans() {
                    for c in s.text.chars().take(left) {
                        x += Screen(0).advance(row.kind, s.look.style, c);
                    }
                    left = left.saturating_sub(s.text.chars().count());
                }
                assert!(x <= width, "{} at {width}: {t:?} is {x} wide", e.name);
                cut += &t;
            }
            let without = |t: &str| t.replace(' ', "");
            assert_eq!(without(&cut), without(&whole), "{} at {width}", e.name);
        }
    }
}

#[test]
fn the_fonts_have_every_letter() {
    let (r, mut memory) = (reference(), Memory::new());
    let mut missing = std::collections::BTreeSet::new();
    for e in r.entries() {
        for row in r.page(e.id, &mut memory).unwrap().rows(Screen(224)) {
            for s in row.spans() {
                let font = Screen::font(row.kind, s.look.style);
                missing.extend(s.text.chars().filter(|c| !font.has(*c)).map(|c| (c, e.name)));
            }
        }
    }
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn a_link_goes_on_in_the_next_row() {
    let (r, mut memory) = (reference(), Memory::new());
    let id = r.named("How an app works").unwrap().id;
    let page = r.page(id, &mut memory).unwrap();
    // Spaces may hang over the edge.
    let letters = |width| -> Vec<(char, Look)> {
        let spans = page.rows(Screen(width)).flat_map(|r| r.spans().collect::<Vec<Span<'_>>>());
        spans.flat_map(|s| s.text.chars().filter(|c| *c != ' ').map(move |c| (c, s.look))).collect()
    };
    // One letter in each row: every one keeps its look.
    assert!(page.rows(Screen(1)).all(|r| text(&r).trim().chars().count() <= 1));
    assert!(letters(1) == letters(i32::MAX));
    assert!(letters(1).iter().any(|l| l.1.link.is_some()));
}

#[test]
fn names_topics_and_words_are_found() {
    let first = |q: &str| found(q).first().copied().unwrap_or("nothing");
    for (query, name) in [
        ("ui::list", "ui::list"),
        ("button", "ui::Page::button"),
        ("list.sort", "std::vec::Vec::sort"),
        ("Option::map", "std::option::Option::map"),
        ("println!", "std::io::println"),
        ("vec::push", "std::vec::Vec::push"),
        ("while", "Loops"),
        ("dialog", "ui::ask"),
        ("here", "gps::here"),
        ("gp", "gps"),
        ("STORE", "store"),
    ] {
        // Not always the very first, but at the top.
        let all = found(query);
        assert!(all.iter().take(4).any(|n| *n == name), "{query}: {:?}", &all[..all.len().min(8)]);
    }
    assert_eq!(first("ui::list"), "ui::list");
    // All words of the query, the last one unfinished.
    assert!(found("vibration mot").contains(&"buzz"));
    assert!(found("vibration zebra").is_empty());
    assert!(found("  ").is_empty() && found("::").is_empty() && found("é").len() < 60);
    assert!(found("a").len() == 60);
}

#[test]
fn the_word_under_the_cursor() {
    assert_eq!(under("    let l = ui::li|st(rows);"), ["ui::list"]);
    assert_eq!(under("    let l = u|i::list(rows);"), ["ui"]);
    assert_eq!(under("x.push(Option::ma|p)"), ["std::option::Option::map"]);
    assert_eq!(under("wh|ile n > 0 {"), ["Loops"]);
    assert_eq!(under("print|ln!(\"\")"), ["std::io::println"]);
    let push = under("list.pu|sh(1)");
    assert!(push.contains(&"std::vec::Vec::push") && push.iter().all(|n| n.ends_with("::push")), "{push:?}");
    assert!(under("s.items.iter|().map(f)").iter().any(|n| n.starts_with("std::vec::Vec")));
    assert_eq!(under("Ve|c"), ["std::vec::Vec"]);
    assert!(under("|").is_empty() && under("  |  ").is_empty() && under("zebra|").is_empty() && under("é|").is_empty());
}

#[test]
fn completion_has_arguments_help_and_permission() {
    assert_eq!(completed("  ui::pa"), ["ui::page"]);
    assert!(completed("let t = clock::").contains(&"clock::now"));
    let push = completed("s.names.pu");
    assert!(push.contains(&"std::vec::Vec::push") && push.iter().all(|n| n.contains("::pu")), "{push:?}");
    assert!(completed("clo").contains(&"clock") && completed("prin").contains(&"std::io::println"));
    assert!(completed("").is_empty() && completed("x ").is_empty() && completed("zebra::").is_empty());

    let (r, mut memory, mut out) = (reference(), Memory::new(), [0; 160]);
    let e = r.named("gps::here").unwrap();
    assert_eq!((e.args, e.asks), ("().await -> Result<Place>", "know where you are"));
    assert!(e.is_handos() && e.short() == "here" && e.path() == "gps");
    let help = r.help(e.id, &mut memory, &mut out).unwrap();
    assert_eq!(help, "Finds the place now.");
    assert_eq!(r.help(e.id, &mut memory, &mut [0; 5]), Ok("Finds"));
    // Every function says in a line what it is for.
    for e in r.entries().filter(|e| e.kind != Kind::Chapter) {
        let help = r.help(e.id, &mut memory, &mut out).unwrap();
        assert!(!help.is_empty(), "{} has no line of help", e.name);
        if e.is_handos() && matches!(e.kind, Kind::Function | Kind::Method) {
            assert!(r.page(e.id, &mut memory).unwrap().examples().count() > 0, "{} has no example", e.name);
        }
    }
}

#[test]
fn an_example_becomes_a_program() {
    let (r, mut memory) = (reference(), Memory::new());
    let mut program = |name: &str, n: usize| {
        let id = r.named(name).unwrap().id;
        r.page(id, &mut memory).unwrap().examples().nth(n).unwrap().to_string()
    };
    assert_eq!(program("How an app works", 0).lines().next(), Some("pub fn start() {"));
    assert_eq!(
        program("Variables", 0),
        "pub fn main() {\n    let n = 3;\n    n = n + 1;\n    n += 1;\n    println!(\"{n}\");\n}\n"
    );
    let disc = program("ui::Ink::disc", 0);
    assert!(disc.contains("ui::canvas(draw)") && disc.ends_with("    c.disc(120, 132, 40);\n}\n"));
    // The rows say where each of them starts.
    for e in r.entries() {
        let page = r.page(e.id, &mut memory).unwrap();
        let starts: Vec<usize> = page.rows(Screen(224)).filter_map(|r| r.example).collect();
        assert!(starts.iter().copied().eq(0..page.examples().count()), "{}", e.name);
        assert!(page.examples().all(|x| !x.to_string().contains(|c: char| c.is_control() && c != '\n')));
    }
}

/// Reads everything there is, to see that nothing panics or hangs.
fn use_all(file: &[u8], memory: &mut Memory, found: &mut Found, seed: u32) {
    let Ok(r) = Reference::open(file) else { return };
    let pick = |n: u32| Id((n % (r.len() as u32).max(1)) as u16);
    for i in 0..4 {
        if let Ok(page) = r.page(pick(seed >> i), memory) {
            assert!(page.rows(Screen(100)).count() <= BLOCK * 2);
            page.links().for_each(|l| assert!(r.entry(l).is_none_or(|e| e.id == l)));
            page.examples().take(3).for_each(|e| assert!(e.to_string().len() < 5 * BLOCK));
        }
        let _ = r.help(pick(seed >> i), memory, &mut [0; 40]);
    }
    for q in ["map", "the li", "ui::"] {
        r.search(q, found);
        assert!(found.iter().all(|i| usize::from(i.0) < r.len()));
    }
    r.look_up("a.iter()", 4, found);
    let _ = r.complete("ui::").count();
}

#[test]
fn damage_does_no_harm() {
    let mut seed = 1u32;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let (mut memory, mut found) = (Memory::new(), Found::new());
    for round in 0..600 {
        let mut file = FILE.to_vec();
        for _ in 0..1 + round % 20 {
            // Often in the tables at the start.
            let end = if round % 3 == 0 { 200 } else { file.len() };
            let at = random() as usize % end;
            file[at] = random() as u8;
        }
        if round % 5 == 0 {
            file.truncate(random() as usize % file.len());
        }
        let was_same = file == FILE;
        assert!(Reference::open(&file).is_ok_and(|r| r.check()) == was_same);
        use_all(&file, &mut memory, &mut found, random());
    }
    for len in 0..100 {
        use_all(&FILE[..len], &mut memory, &mut found, 7);
    }
}

#[test]
fn marks_are_no_letters_of_a_page() {
    // The page ends inside a mark, or a link has no number.
    for c in [mark::LINK, mark::BOLD, mark::END] {
        assert!(c.is_control());
    }
    fn is_small<T>(most: usize) -> bool {
        size_of::<T>() <= most
    }
    assert!(is_small::<Memory>(11 * 1024) && is_small::<Found>(6400) && is_small::<Page<'_>>(128));
}

/// Work for one search and one page, for the estimate of the time on the
/// device. By hand: `cargo test --release -p hand-reference -- --ignored --nocapture`
#[test]
#[ignore = "only prints times"]
fn times() {
    let (r, mut found) = (reference(), Found::new());
    let time = |name: &str, f: &mut dyn FnMut()| {
        let once = || {
            let start = std::time::Instant::now();
            f();
            start.elapsed()
        };
        println!("{name}: {:?}", std::iter::repeat_with(once).take(300).min());
    };
    for q in ["m", "map", "the list of a"] {
        time(q, &mut || r.search(q, &mut found));
    }
    time("look up", &mut || r.look_up("a.iter()", 4, &mut found));
    time("all completions", &mut || assert!(r.complete("s.p").count() > 0));
    let long = r.named("std::string::String").unwrap().id;
    time("a page", &mut || {
        let mut memory = Memory::new();
        assert!(r.page(long, &mut memory).unwrap().rows(Screen(224)).count() > 0);
    });
}
