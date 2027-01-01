//! Large text on every screen of the packet: nothing is cut, covered or lost
//! that is whole with normal text.

use hand_apps::fake::rune::Desk;
use hand_apps::scenes::{SCENES, Stage};
use hand_apps::services::*;
use hand_apps::{Id, Notice};
use hand_ui::{BAR_TOP, Font, Key, Point, Rect, Surface, Told, font};
use std::collections::{BTreeSet, HashMap};

static FACES: [&Font; 16] = [
    &font::UI,
    &font::UI_BOLD,
    &font::SMALL,
    &font::SMALL_BOLD,
    &font::HEAD,
    &font::LARGE,
    font::LITERATA.of(false, false),
    font::LITERATA.of(true, false),
    font::LITERATA.of(false, true),
    font::LITERATA.of(true, true),
    &font::NUM26,
    &font::NUM56,
    &font::NUM84,
    &font::TERM5,
    &font::TERM6,
    &font::TERM8,
];

/// The pixels of a text that ends in "…" if it was cut.
struct Drawn {
    text: String,
    at: Rect,
    cut: bool,
    ink: Vec<Point>,
    black: bool,
    /// Pixels that had the text's colour before.
    lost: usize,
}

/// A screen that knows which text drew which pixel.
struct Paper {
    size: (i32, i32),
    px: Vec<bool>,
    /// What each pixel was before the last change, since the last text.
    before: HashMap<(i32, i32), bool>,
    texts: Vec<Drawn>,
    controls: Vec<Rect>,
    /// Look for the pixels of texts, which takes time.
    looks: bool,
}

impl Paper {
    fn of(s: &mut Stage) -> Self {
        Self::draw(s, true)
    }

    fn draw(s: &mut Stage, looks: bool) -> Self {
        let (px, before) = (vec![false; 240 * 320], HashMap::new());
        let mut p = Self { size: (240, 320), px, before, texts: vec![], controls: vec![], looks };
        s.shell.draw(&mut s.sys, &mut p, s.now);
        p
    }

    fn get(&self, p: Point) -> bool {
        self.px.get((p.y * 240 + p.x) as usize).copied().unwrap_or(false)
    }

    /// The pixels of `text` in the face that has just drawn it at `at`.
    fn find(&self, at: Rect, text: &str) -> Option<(Vec<Point>, bool, bool)> {
        let drawn = |line: &str| {
            FACES.iter().filter(|f| f.cap == at.h && f.width(line) == at.w).find_map(|f| {
                let mut ink = pixels(f, at.x, at.y, line);
                // Where two letters touch, the second one is on ink.
                let mut times = HashMap::new();
                ink.iter().for_each(|p| *times.entry((p.x, p.y)).or_insert(0) += 1);
                ink.retain(|p| times[&(p.x, p.y)] == 1);
                ink.retain(|p| self.before.contains_key(&(p.x, p.y)));
                let black = ink.iter().filter(|p| self.get(**p)).count();
                (!ink.is_empty() && (black == ink.len() || black == 0)).then_some((ink, black > 0))
            })
        };
        if let Some((ink, black)) = drawn(text) {
            return Some((ink, false, black));
        }
        let ends = text.char_indices().rev().map(|(i, _)| format!("{}…", text[..i].trim_end()));
        ends.into_iter().find_map(|line| drawn(&line)).map(|(ink, black)| (ink, true, black))
    }
}

fn pixels(f: &Font, mut x: i32, y: i32, s: &str) -> Vec<Point> {
    let mut all = vec![];
    for c in s.chars() {
        let g = f.glyph(c);
        for j in 0..g.h {
            for i in 0..g.w {
                if g.row(i, j) >> 31 != 0 {
                    all.push(Point::new(x + g.dx + i, y + g.dy + j));
                }
            }
        }
        x += g.advance;
    }
    all
}

impl Surface for Paper {
    fn size(&self) -> (i32, i32) {
        self.size
    }

    fn write(&mut self, x: i32, y: i32, mask: u32, black: u32) {
        for i in 0..32 {
            if self.looks && mask << i >> 31 != 0 {
                let at = (y * 240 + x + i) as usize;
                self.before.insert((x + i, y), self.px[at]);
                self.px[at] = black << i >> 31 != 0;
            }
        }
    }

    fn read(&self, x: i32, y: i32) -> u32 {
        (0..32).filter(|i| x + i < 240).fold(0, |v, i| v | u32::from(self.get(Point::new(x + i, y))) << (31 - i))
    }

    fn tell(&mut self, what: Told<'_>) {
        match what {
            Told::Text { at, text, .. } => {
                let found = if text.is_empty() || !self.looks { None } else { self.find(at, text) };
                let (ink, cut, black) = found.unwrap_or_default();
                let lost = ink.iter().filter(|p| self.before[&(p.x, p.y)] == black).count();
                self.texts.push(Drawn { text: text.into(), at, cut, ink, black, lost });
            }
            Told::Switch { at, .. } | Told::Level { at, .. } => self.controls.push(at),
            // What lies below is grey now.
            Told::Layer(_) | Told::News => {
                self.texts.clear();
                self.controls.clear();
            }
            _ => return,
        }
        self.before.clear();
    }
}

fn overlap(a: Rect, b: Rect) -> bool {
    !a.intersect(&b).is_empty()
}

/// Where the capitals of a text are, as far as it is not cut off. What hangs
/// down from others may reach between those of the next line.
fn seen(t: &Drawn) -> Rect {
    let edge = |f: fn(&Point) -> i32| (t.ink.iter().map(f).min(), t.ink.iter().map(f).max());
    let ((Some(x), Some(right)), (Some(y), Some(bottom))) = (edge(|p| p.x), edge(|p| p.y)) else {
        return Rect::new(0, 0, 0, 0);
    };
    Rect::new(x, y, right + 1 - x, bottom + 1 - y).intersect(&t.at)
}

/// Bold letters of code are struck twice.
fn is_struck(t: &Drawn, before: &[Drawn]) -> bool {
    let first = |o: &Drawn| o.at.y == t.at.y && (o.at.x - t.at.x).abs() == 1 && starts(o, t);
    fn starts(a: &Drawn, b: &Drawn) -> bool {
        a.text.starts_with(&b.text) || b.text.starts_with(&a.text)
    }
    before.iter().any(first)
}

/// What is wrong with a picture, in words that name the text.
fn faults(p: &Paper, wide: bool) -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    let (w, h) = if wide { (320, 240) } else { (240, 320) };
    for (i, t) in p.texts.iter().enumerate() {
        let name = &t.text;
        if t.cut {
            all.insert(format!("cut: {name}"));
        }
        if t.at.x < 0 || t.at.right() > w || t.at.y < 0 || t.at.bottom() > h {
            all.insert(format!("outside: {name}"));
        }
        let struck = is_struck(t, &p.texts[..i]);
        for o in &p.texts[..i] {
            if overlap(seen(o), seen(t)) && !struck {
                all.insert(format!("over another: {name} / {}", o.text));
            }
        }
        if p.controls.iter().any(|c| overlap(*c, t.at)) {
            all.insert(format!("over a control: {name}"));
        }
        if t.lost > 0 && !struck {
            all.insert(format!("on ink: {name}"));
        }
        // What came later has drawn over it.
        let same = t.ink.iter().filter(|q| p.get(**q) == t.black).count();
        if !wide && same != 0 && same != t.ink.len() {
            all.insert(format!("covered: {name}"));
        }
    }
    all
}

/// Texts that are as small as in `normal` and could be larger where they stand:
/// nothing but paper is in the way, whether they grow to the right, to the left
/// or to both sides.
fn small(p: &Paper, normal: &Paper, wide: bool) -> Vec<String> {
    let (w, h) = if wide { (320, 240) } else { (240, 320) };
    let free = |t: &Drawn, r: Rect| {
        let own = t.at.inset(-1);
        let all = (r.y..r.bottom()).flat_map(|y| (r.x..r.right()).map(move |x| Point::new(x, y)));
        r.x >= 2
            && r.right() <= w - 2
            && r.y >= 0
            && r.bottom() <= h
            && all.filter(|q| !own.contains(*q)).all(|q| p.get(q) != t.black)
    };
    let near = |a: Rect, b: Rect| (a.y - b.y).abs() < 9;
    let as_before = |t: &Drawn| normal.texts.iter().any(|o| o.text == t.text && o.at.h == t.at.h && near(o.at, t.at));
    // Lines of one text have one size, so a short last one says nothing.
    let goes_on = |t: &Drawn| {
        let above = |o: &&Drawn| o.at.x == t.at.x && o.at.h == t.at.h && (8..=17).contains(&(t.at.y - o.at.y));
        p.texts.iter().any(|o| above(&o))
    };
    let mut all = vec![];
    for t in p.texts.iter().filter(|t| as_before(t) && !goes_on(t)) {
        let Some(face) = FACES.iter().find(|f| !t.ink.is_empty() && f.cap == t.at.h && f.width(&t.text) == t.at.w)
        else {
            continue;
        };
        let large = match face.larger() {
            l if !std::ptr::eq(l, *face) => l,
            _ if std::ptr::eq(*face, &raw const font::TERM6) => &font::TERM8,
            _ if std::ptr::eq(*face, font::LITERATA.of(false, false)) => font::LITERATA.of(false, true),
            _ if std::ptr::eq(*face, font::LITERATA.of(true, false)) => font::LITERATA.of(true, true),
            _ => continue,
        };
        let (more, up) = (large.width(&t.text) - t.at.w, (large.cap - t.at.h + 1) / 2);
        let at = |left| Rect::new(t.at.x - left, t.at.y - up, t.at.w + more, large.cap + 2);
        let at = |left| {
            let r: Rect = at(left);
            Rect::new(r.x - 4, r.y - 1, r.w + 8, r.h + 2)
        };
        if [0, more / 2, more].into_iter().any(|left| free(t, at(left))) {
            all.push(format!("{} {:?}", t.text, t.at));
        }
    }
    all
}

#[test]
fn large_text_is_used_where_there_is_room() {
    let mut bad = vec![];
    for (name, scene) in SCENES.into_iter().filter(|s| !s.0.starts_with('l')) {
        let mut s = stage(name);
        scene(&mut s);
        let normal = Paper::of(&mut s);
        sized(&mut s, 1);
        let wide = name.contains("wide") || name.contains("sideways");
        let large = Paper::of(&mut s);
        for t in small(&large, &normal, wide) {
            // The date ends where the day above it does, and the tail of an
            // address says less than what stands before it. The table of a sync
            // with two warnings fills the screen, and a note on a slider ends
            // before the slider.
            let known = [("03b", "24 Dec"), ("31c", "…"), ("64g", ""), ("91", "Also")];
            if !known.iter().any(|k| name.starts_with(k.0) && t.starts_with(k.1)) {
                bad.push(format!("{name}: {t}"));
            }
        }
    }
    assert!(bad.is_empty(), "{} are small\n{}", bad.len(), bad.join("\n"));
}

/// What can be read. Lines break elsewhere, so these are single words.
fn words(p: &Paper) -> BTreeSet<String> {
    p.texts.iter().flat_map(|t| t.text.split_whitespace()).map(String::from).collect()
}

/// Programs need a desk to run on.
fn stage(name: &str) -> Stage {
    let mut s = Stage::new();
    if name.starts_with('r') {
        let memory = Box::leak(Box::new(hand_apps::bench::Memory::new()));
        s.sys.rune.desk = Desk::new(memory).map(|d| Box::leak(Box::new(d)));
    }
    s
}

fn sized(s: &mut Stage, size: i32) {
    s.sys.set_pref(Pref::RowSize, size);
    s.settle();
}

#[test]
fn large_text_hides_nothing() {
    let mut bad = vec![];
    for (name, scene) in SCENES.into_iter().filter(|s| !s.0.starts_with('l')) {
        let mut s = stage(name);
        scene(&mut s);
        let wide = name.contains("wide") || name.contains("sideways");
        let normal = Paper::of(&mut s);
        sized(&mut s, 1);
        let large = Paper::of(&mut s);
        let old = faults(&normal, wide);
        for f in faults(&large, wide).difference(&old) {
            bad.push(format!("{name}: {f}"));
        }
        // What does not fit any more is on the next pages.
        let (wanted, mut found) = (words(&normal), words(&large));
        for k in [[Key::PageUp; 12], [Key::Up; 12], [Key::PageDown; 12], [Key::Down; 12]].concat() {
            if wanted.is_subset(&found) {
                break;
            }
            s.keys(&[k]);
            found.extend(words(&Paper::of(&mut s)));
        }
        for t in wanted.difference(&found) {
            // The rest of the page of a book is on its next one, and the setting
            // itself says something else now. That of a song comes when it is sung. The name of a recording is broken
            // over two lines. A turned terminal says its size. A page of a
            // licence holds less, and a console shows what was said last.
            if !matches!(
                (name, t.as_str()),
                ("72-reader" | "72c-find-in-book" | "93c-licence" | "r11-console" | "70l-lyrics", _)
                    | ("84-display", "Normal")
                    | ("51-terminal-wide", "64" | "27")
                    | ("27c-voice-note", "[REC-20261224-104100.flac]")
            ) {
                bad.push(format!("{name}: gone: {t}"));
            }
        }
    }
    assert!(bad.is_empty(), "{} faults\n{}", bad.len(), bad.join("\n"));
}

/// The packet has no picture of the line that says what protects a connection.
#[test]
fn the_map_server_says_what_protects_it_in_both_sizes() {
    let scene = SCENES.into_iter().find(|s| s.0.starts_with("41b")).unwrap().1;
    for (safe, start) in [(true, "also"), (false, "not")] {
        for size in [0, 1] {
            let mut s = Stage::new();
            scene(&mut s);
            sized(&mut s, size);
            let old = faults(&Paper::of(&mut s), false);
            s.sys.nav.quantum = Some(safe);
            s.settle();
            let p = Paper::of(&mut s);
            let line = p.texts.iter().filter(|t| t.text.contains(start) && t.text.starts_with("Encrypted")).count();
            assert_eq!(line, 1, "{safe} {size}");
            let new: Vec<_> = faults(&p, false).difference(&old).cloned().collect();
            assert!(new.is_empty(), "{safe} {size}: {new:?}");
        }
    }
}

/// What one sees after `act`, always with normal text, and what the bars say,
/// or a dialog that lies over them.
fn after(name: &str, scene: fn(&mut Stage), size: i32, act: impl Fn(&mut Stage)) -> (Vec<u32>, Vec<String>) {
    let mut s = stage(name);
    scene(&mut s);
    sized(&mut s, size);
    act(&mut s);
    sized(&mut s, 0);
    let texts = Paper::draw(&mut s, false).texts;
    let in_bar = |t: &Drawn| !(22..282).contains(&t.at.y);
    let any = texts.iter().any(in_bar);
    let bars = texts.into_iter().filter(|t| in_bar(t) || !any).map(|t| t.text).collect();
    (s.frame().to_vec(), bars)
}

/// Every word can be touched where it is now, and keys lead to the same place.
#[test]
fn a_touch_and_a_key_do_the_same_with_large_text() {
    let (mut bad, mut n) = (vec![], 0);
    let mut try_it = |name: &str, scene, what: String, normal: &dyn Fn(&mut Stage), large: &dyn Fn(&mut Stage)| {
        let (a, b) = (after(name, scene, 0, normal), after(name, scene, 1, large));
        n += 1;
        // A caret between larger letters and the place in a list or a note that
        // was opened may differ, but not what is open. The switch for the size
        // undoes what this test did.
        if a.0 != b.0 && a.1 != b.1 && what != "Rows" && what != "Large text" && name != "93c-licence" {
            bad.push(format!("{name}: {what}"));
        }
    };
    for (name, scene) in SCENES.into_iter().filter(|s| !s.0.starts_with('l')) {
        let [normal, large] = [0, 1].map(|size| {
            let mut s = stage(name);
            scene(&mut s);
            sized(&mut s, size);
            Paper::draw(&mut s, false).texts
        });
        for (i, t) in normal.iter().enumerate() {
            let nth = normal[..i].iter().filter(|o| o.text == t.text).count();
            let Some(l) = large.iter().filter(|o| o.text == t.text).nth(nth) else { continue };
            // What lies beyond the edges of a page cannot be touched.
            let in_page = |t: &Drawn| t.at.y > 22 && (t.at.centre().y < BAR_TOP || t.at.y > BAR_TOP);
            if l.at != t.at && in_page(t) && in_page(l) {
                let tap = |r: Rect| move |s: &mut Stage| s.tap(r.x + r.w / 2, r.y + r.h / 2);
                try_it(name, scene, t.text.clone(), &tap(t.at), &tap(l.at));
            }
        }
        for keys in [&[Key::Enter][..], &[Key::Down, Key::Enter], &[Key::Down, Key::Down, Key::Down, Key::Enter]] {
            // Home has three apps in a row, and a licence has shorter pages.
            let down = keys.len() > 1 && (name.ends_with("launcher") || name == "r20b-theirs");
            if down || name == "93c-licence" {
                continue;
            }
            let press = |s: &mut Stage| s.keys(keys);
            try_it(name, scene, format!("{keys:?}"), &press, &press);
        }
    }
    assert!(bad.is_empty(), "{} of {n} differ\n{}", bad.len(), bad.join("\n"));
}

/// The first text at the left edge below the title that `is` one.
fn first(s: &mut Stage, is: impl Fn(&Drawn) -> bool) -> String {
    let p = Paper::of(s);
    let mut all: Vec<&Drawn> = p.texts.iter().filter(|t| t.at.y >= 22 && t.at.x == 8 && is(t)).collect();
    all.sort_by_key(|t| t.at.y);
    all.first().unwrap().text.clone()
}

#[test]
fn an_open_list_changes_at_once_and_keeps_its_place() {
    let mut s = Stage::new();
    s.open(Id::Licences, 0);
    s.keys(&[Key::PageDown, Key::PageDown, Key::PageDown, Key::Up, Key::Up, Key::Up]);
    s.settle();
    let chosen = |s: &mut Stage| first(s, |t| !t.black);
    let (top, on) = (first(&mut s, |_| true), chosen(&mut s));
    let before = s.frame().to_vec();
    let rows = |s: &mut Stage| Paper::of(s).texts.iter().filter(|t| t.at.x == 8 && t.at.y >= 22).count();
    let count = rows(&mut s);
    s.sys.set_pref(Pref::RowSize, 1);
    // The very next picture.
    assert!(rows(&mut s) < count);
    assert_eq!((first(&mut s, |_| true), chosen(&mut s)), (top, on.clone()));
    sized(&mut s, 0);
    assert!(s.frame()[..] == before[..]);
    // The last row in sight is chosen: it stays in sight.
    s.keys(&[Key::PageDown, Key::PageDown, Key::PageDown]);
    s.settle();
    let on = chosen(&mut s);
    sized(&mut s, 1);
    assert_eq!(chosen(&mut s), on);
}

#[test]
fn a_conversation_and_a_note_keep_their_place() {
    let mut s = Stage::new();
    let at = s.sys.now.moment();
    for i in 0..40 {
        let text = format!("Number {i} {}", "and some more words ".repeat(i % 4));
        s.sys.comms.say(1, &text, at, Delivery::Delivered);
    }
    s.open(Id::Conversation, 1);
    s.keys(&[Key::PageUp; 5]);
    s.settle();
    // The newest one that is in sight.
    let newest = |s: &mut Stage| {
        let p = Paper::of(s);
        let all = p.texts.iter().filter(|t| t.text.starts_with("Number") && t.at.y < 230);
        all.max_by_key(|t| t.at.y).unwrap().text.split(' ').nth(1).unwrap().to_string()
    };
    let was = newest(&mut s);
    assert_ne!(was, "39");
    sized(&mut s, 1);
    assert_eq!(newest(&mut s), was);
    sized(&mut s, 0);
    assert_eq!(newest(&mut s), was);

    let mut s = Stage::new();
    s.open(Id::NoteEdit, 0);
    s.keys(&[Key::Enter]);
    for i in 0..8 {
        s.type_text(&format!("Line {i}"));
        s.keys(&[Key::Enter]);
    }
    s.keys(&[Key::Up; 11]);
    s.settle();
    let top = first(&mut s, |_| true);
    sized(&mut s, 1);
    let now = first(&mut s, |_| true);
    // The line that has the same beginning, or ends behind it.
    let mut words = String::new();
    s.sys.note_text(0).unwrap().text().clone_into(&mut words);
    let (a, b) = (words.find(top.trim()).unwrap(), words.find(now.trim()).unwrap());
    assert!(a > 0 && b <= a && a < b + now.len(), "{top} / {now}");
}

/// A program does not choose the size, so its page follows it.
#[test]
fn a_page_of_a_program_follows_the_size() {
    use hand_rune_abi::link::Link;
    use hand_rune_abi::msg::{Run, from_rune, to_rune};
    use hand_rune_abi::page::{Head, Part, Row, Style, Texts, write_list};
    let mut s = Stage::new();
    let (desk, ring) = Desk::for_rune(Box::leak(Box::new(hand_apps::bench::Memory::new()))).unwrap();
    s.sys.rune.desk = Some(Box::leak(Box::new(desk)));
    let link = Link::join(ring).unwrap();
    s.open(Id::RuneApp, 1);
    let (mut inbox, mut run) = (vec![0; 200_000], 0);
    while let Some((kind, len)) = link.receive(&mut inbox).unwrap() {
        if kind == to_rune::RUN {
            run = Run::read(&inbox[..len]).unwrap().run;
        }
    }
    for list in [true, false] {
        let mut buf = [0; 2000];
        let mut w = hand_rune_abi::bytes::Writer::new(&mut buf);
        Head { run, shape: u32::from(list) + 1, place: 1, seen: 0, flags: 0, title: "Parts" }.write(&mut w);
        w.u8(0).u16(0).u8(1).text("Add").u8(0).u16(if list { 2 } else { 10 });
        let long = "A sentence that is long enough for two lines of it, or for three.";
        let text = |w: &mut hand_rune_abi::bytes::Writer<'_>, style, text| {
            _ = w.sized(|w| Part::Text { style, text }.write(w))
        };
        text(&mut w, Style::Plain, long);
        if list {
            w.sized(|w| {
                write_list(w, (true, true), (0, |_| {}), "None", |w| {
                    for text in ["Walk", "Read", "Sleep", "Eat"] {
                        Row { text, sub: "3 days", ticked: Some(true), value: "7", ..Row::default() }.write(w);
                    }
                    4
                });
            });
        } else {
            text(&mut w, Style::Bold, long);
            text(&mut w, Style::Small, long);
            text(&mut w, Style::Big, "Not a figure");
            text(&mut w, Style::Big, "12:45");
            w.sized(|w| Part::Slider { label: "Tip in per cent", from: 0, to: 30, value: 10 }.write(w));
            w.sized(|w| Part::Field { label: "Name", text: "Something" }.write(w));
            w.sized(|w| Part::Number { label: "Persons", text: "42", decimals: false }.write(w));
            w.sized(|w| Part::Switch { label: "Rounded up", on: true }.write(w));
            w.sized(|w| {
                Part::Pick { label: "Size", chosen: Some(1), values: Texts::default() }.write(w);
                w.u16(2).text("Small").text("Medium");
            });
        }
        link.send(from_rune::PAGE, &[w.done().unwrap()]).unwrap();
        s.sys.poll_rune(s.now);
        s.shell.notify(&mut s.sys, Notice::Changed, s.now);
        let seen = [0, 1].map(|size| {
            sized(&mut s, size);
            let (mut all, mut bad) = (BTreeSet::new(), BTreeSet::new());
            let top = Paper::of(&mut s).texts.iter().find(|t| long.starts_with(&t.text)).unwrap().at.h;
            for _ in 0..12 {
                let p = Paper::of(&mut s);
                all.extend(words(&p));
                // What is half in sight at the edge of a page that moves.
                bad.extend(faults(&p, false).into_iter().filter(|f| f.starts_with("cut") || f.starts_with("over")));
                s.keys(&[Key::Down]);
            }
            assert!(bad.is_empty(), "{size} {bad:?}");
            s.keys(&[Key::Up; 11]);
            (all, top)
        });
        assert_eq!(seen[0].0, seen[1].0);
        assert_eq!((seen[0].1, seen[1].1), (9, 12));
    }
}

/// Two sentences that need two lines each make one paragraph, but what goes on
/// from the heading stays by itself.
#[test]
fn an_empty_page_reads_well() {
    let lines = |name: &str| {
        let mut s = Stage::new();
        s.play(name);
        sized(&mut s, 1);
        let below = |t: &Drawn| (168..282).contains(&t.at.y);
        Paper::of(&mut s).texts.into_iter().filter(below).map(|t| t.text).collect::<Vec<_>>()
    };
    assert_eq!(lines("32d-nobody")[0].trim_end(), "since the last start");
    let alarms = lines("61g-no-alarms");
    assert!(alarms.len() == 3 && alarms.iter().all(|l| l.contains(' ')), "{alarms:?}");
}

/// As long as notes may be (`hand_update::NOTES_MAX`).
const NOTES: &str = "\
Maps load twice as fast, and more of them fit on a card.\n\
An alarm also rings after the battery was empty for a while.\n\
Notes: a word is now found in all of them at once, whichever folder they lie in.\n\
Messages that came while the device was off are shown in the order in which they were sent.\n\
The clock knows the new summer time of two countries. Mended: the page of the walks no longer stops.";

/// What the page of the updates and the questions before formatting say when no
/// screen of the packet shows it: the longest reason, and a card of 2 TB.
#[test]
fn what_is_asked_and_told_about_a_card_is_whole() {
    let yes = [Key::Right, Key::Enter];
    let long = |all: [&'static str; 11]| all.into_iter().max_by_key(|w| w.len()).unwrap();
    let en = &hand_apps::strings::EN;
    let offer = |age, apps_rest| {
        let shows = if apps_rest { Shows::System } else { Shows::Both };
        Offer { version: "10.12.14-beta.3".into(), build: 1, kb: 6_400, age, shows, apps_rest }
    };
    let fresh = Fresh { version: "10.12.14-beta.3".into(), kb: 6_400 };
    let update = |state: UpdateState, keys: &[Key]| {
        let mut s = Stage::new();
        (s.sys.tools.update, s.sys.tools.notes) = (state, NOTES);
        s.open(Id::SettingsPage, 10);
        s.keys(keys);
        s
    };
    let format = |used, keys: &[Key]| {
        let mut s = Stage::new();
        let at = if let Some(kb) = used {
            s.sys.card_space = Space { free: 0, all: kb };
            100
        } else {
            (s.sys.card, s.sys.tools.card_use) = (false, CardUse::Unreadable);
            30
        };
        s.open(Id::SettingsPage, 6);
        s.tap(at, 303);
        s.keys(keys);
        s
    };
    let all = [
        ("failed", update(UpdateState::Failed(long(en.update_failed), true), &[]), en.update_waits),
        ("done", update(UpdateState::Done("10.12.14-beta.3".into()), &[]), en.update_done),
        ("nothing", update(UpdateState::Nothing, &[]), en.update_where),
        ("unreached", update(UpdateState::Unreached(long(en.update_failed)), &[]), en.update_asks),
        ("loading", update(UpdateState::Loading(fresh, 999), &[]), en.update_loads),
        ("online", update(UpdateState::Online(fresh), &[]), NOTES),
        ("older", update(UpdateState::Found(offer(Age::Older, true)), &[]), en.update_older),
        ("install", update(UpdateState::Found(offer(Age::Newer, false)), &[Key::Enter]), en.update_ask),
        ("install older", update(UpdateState::Found(offer(Age::Older, true)), &[Key::Enter]), en.update_ask_older),
        ("format", format(Some(1_987_654_321), &[]), en.format_ask),
        ("erase", format(Some(1_987_654_321), &yes), en.format_used),
        ("erase unknown", format(None, &yes), en.format_unknown),
    ];
    let mut bad = vec![];
    for (name, mut s, says) in all {
        for size in [0, 1] {
            sized(&mut s, size);
            let p = Paper::of(&mut s);
            bad.extend(faults(&p, false).into_iter().map(|f| format!("{name} {size}: {f}")));
            let seen = words(&p);
            let gone: Vec<_> = says.split_whitespace().filter(|w| !seen.contains(*w)).collect();
            if !gone.is_empty() {
                bad.push(format!("{name} {size}: gone: {gone:?}"));
            }
            if name == "erase" && !p.texts.iter().any(|t| t.text.starts_with("2.0 TB ")) {
                bad.push(format!("{size}: how much is on it"));
            }
            if let Some(dir) = std::env::var_os("SHOW_MINE") {
                let file =
                    std::fs::File::create(std::path::Path::new(&dir).join(format!("{name}-{size}.png"))).unwrap();
                let mut e = png::Encoder::new(file, 240, 320);
                e.set_color(png::ColorType::Grayscale);
                let px: Vec<u8> = p.px.iter().map(|b| if *b { 0 } else { 255 }).collect();
                e.write_header().unwrap().write_image_data(&px).unwrap();
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Home has fewer apps in a row then, but what is chosen stays, and in sight.
#[test]
fn home_keeps_the_chosen_app() {
    let mut s = Stage::new();
    s.home();
    s.keys(&[Key::Down; 4]);
    s.settle();
    let chosen = |s: &mut Stage| -> Vec<String> {
        let all = Paper::of(s).texts;
        all.into_iter()
            .filter(|t| !t.black && t.text != "3" && t.at.y >= 22 && t.at.y < BAR_TOP)
            .map(|t| t.text)
            .collect()
    };
    let app = chosen(&mut s);
    assert_eq!(app.len(), 1, "{app:?}");
    for size in [1, 0] {
        sized(&mut s, size);
        assert_eq!(chosen(&mut s), app);
    }
}
