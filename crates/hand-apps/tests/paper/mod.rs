//! A screen that knows which text drew which pixel, and what is wrong with a
//! picture: texts that are cut, covered or outside.
#![allow(dead_code)]

use hand_apps::fake::rune::Desk;
use hand_apps::scenes::Stage;
use hand_ui::{Font, Point, Rect, Surface, Told, font};
use std::collections::{BTreeSet, HashMap};

pub static FACES: [&Font; 16] = [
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
pub struct Drawn {
    pub text: String,
    pub at: Rect,
    pub cut: bool,
    pub ink: Vec<Point>,
    pub black: bool,
    /// Pixels that had the text's colour before.
    lost: usize,
}

/// A screen that knows which text drew which pixel.
pub struct Paper {
    size: (i32, i32),
    pub px: Vec<bool>,
    /// What each pixel was before the last change, since the last text.
    before: HashMap<(i32, i32), bool>,
    pub texts: Vec<Drawn>,
    controls: Vec<Rect>,
    /// Look for the pixels of texts, which takes time.
    looks: bool,
}

impl Paper {
    pub fn of(s: &mut Stage) -> Self {
        Self::draw(s, true)
    }

    pub fn draw(s: &mut Stage, looks: bool) -> Self {
        let (px, before) = (vec![false; 240 * 320], HashMap::new());
        let mut p = Self { size: (240, 320), px, before, texts: vec![], controls: vec![], looks };
        s.shell.draw(&mut s.sys, &mut p, s.now);
        p
    }

    pub fn get(&self, p: Point) -> bool {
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

pub fn overlap(a: Rect, b: Rect) -> bool {
    !a.intersect(&b).is_empty()
}

/// Where the capitals of a text are, as far as it is not cut off. What hangs
/// down from others may reach between those of the next line.
pub fn seen(t: &Drawn) -> Rect {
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

/// Something reaches over the left edge of a dialog, where its first button is.
fn reaches_out(p: &Paper) -> bool {
    let at = |x: i32, y: i32| p.get(Point::new(x, y));
    let is_edge = |y: i32| !at(10, y) && !at(11, y) && at(12, y);
    // The top of the black head, above its words.
    let is_head = |y: &i32| (*y..y + 3).all(|y| !at(11, y) && !at(228, y) && (17..223).all(|x| at(x, y)));
    let Some(top) = (0..300).find(is_head).map(|y| y + 8) else { return false };
    // Its lowest line, which is round at the corners.
    let Some(end) = (top..320).find(|y| !at(12, *y) && (17..223).all(|x| at(x, *y))) else { return false };
    (top..end - 6).any(|y| !is_edge(y))
}

/// What is wrong with a picture, in words that name the text.
pub fn faults(p: &Paper, wide: bool) -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    let (w, h) = if wide { (320, 240) } else { (240, 320) };
    if !wide && reaches_out(p) {
        all.insert("outside: a button of the dialog".into());
    }
    for (i, t) in p.texts.iter().enumerate() {
        let name = &t.text;
        if t.text.contains("{}") {
            all.insert(format!("not filled in: {name}"));
        }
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
        let (same, gone): (Vec<Point>, Vec<Point>) = t.ink.iter().partition(|q| p.get(**q) == t.black);
        // Every second pixel is away from what cannot be used now.
        let is_faded =
            |odd: i32| same.iter().all(|q| (q.x + q.y) & 1 == odd) && gone.iter().all(|q| (q.x + q.y) & 1 != odd);
        if !wide && !same.is_empty() && !gone.is_empty() && !is_faded(0) && !is_faded(1) {
            all.insert(format!("covered: {name}"));
        }
    }
    all
}

/// Programs need a desk to run on.
pub fn stage(name: &str) -> Stage {
    let mut s = Stage::new();
    if name.starts_with('r') {
        let memory = Box::leak(Box::new(hand_apps::bench::Memory::new()));
        s.sys.rune.desk = Desk::new(memory).map(|d| Box::leak(Box::new(d)));
    }
    s
}
