//! Shared by the tests.
#![allow(dead_code)]

use hand_edit::*;

/// Memory for an editor.
pub struct Store {
    text: Vec<u8>,
    lines: Vec<Line>,
    undo: Vec<u8>,
    log: Vec<u8>,
}

impl Store {
    /// As much as planned for the device.
    pub fn new() -> Store {
        Store::sized(128 * 1024, 8192, 48 * 1024, 2048)
    }

    pub fn sized(text: usize, lines: usize, undo: usize, log: usize) -> Store {
        Store { text: vec![0; text], lines: vec![Line::NEW; lines], undo: vec![0; undo], log: vec![0; log] }
    }

    pub fn editor(&mut self) -> Editor<'_> {
        Editor::new(Memory { text: &mut self.text, lines: &mut self.lines, undo: &mut self.undo, log: &mut self.log })
            .unwrap()
    }

    pub fn with(&mut self, text: &str) -> Editor<'_> {
        let mut e = self.editor();
        e.clear();
        e.load(text).unwrap();
        e.set_saved();
        e
    }
}

pub fn text(e: &Editor) -> String {
    e.text().parts(0..e.text().len()).concat()
}

/// The text with a `‸` at the caret.
pub fn shown(e: &Editor) -> String {
    let mut s = text(e);
    s.insert(e.caret(), '‸');
    s
}

/// Presses keys: `\n` is Enter, `\x08` backspace, `←` and `→` the arrows.
pub fn press(e: &mut Editor, keys: &str) {
    for c in keys.chars() {
        match c {
            '\n' => e.enter().unwrap(),
            '\x08' => e.backspace(),
            '←' => e.go(Move::Left, false),
            '→' => e.go(Move::Right, false),
            c => e.type_char(c).unwrap(),
        }
    }
}

pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 16
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    pub fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())]
    }
}

/// Pieces of source, sensible and not.
pub const PIECES: &[&str] = &[
    "fn ",
    "let ",
    "if ",
    "match ",
    "x",
    "name",
    "b",
    "_a1",
    "Self",
    "é",
    "日本",
    "e\u{301}",
    " ",
    "  ",
    "\n",
    "\n",
    "\n    ",
    "\t",
    "{",
    "}",
    "{",
    "}",
    "(",
    ")",
    "[",
    "]",
    "\"",
    "\"",
    "`",
    "`",
    "${",
    "$",
    "}",
    "'",
    "'a'",
    "'\\n'",
    "b'x'",
    "b\"y\"",
    "b'\\''",
    "\\",
    "\\\"",
    "\\`",
    "/*",
    "*/",
    "/* x */",
    "/**/",
    "/***/",
    "//",
    "/// d",
    "//! d",
    "//// n",
    "/** d */",
    "#",
    "#[",
    "#![",
    "#[a(b)]",
    "!",
    "name!(",
    "a!=b",
    "=",
    "==",
    "=>",
    "->",
    "-=",
    "<=",
    ">>=",
    "<<",
    "..",
    "..=",
    "...",
    ".",
    "::",
    ":",
    ";",
    ",",
    "|",
    "||",
    "|x|",
    "&&",
    "&",
    "^=",
    "%",
    "~",
    "@",
    "?",
    "0",
    "1",
    "42",
    "0x1f",
    "0b101",
    "1.5",
    "1.",
    "1..2",
    "1.max",
    "1e9",
    "1e-9",
    "2u8",
    "3.0f64",
    "1_000",
    "😀",
    "\u{7f}",
    "'label ",
    "'outer: loop",
    "return",
    "true",
];

pub fn source(r: &mut Rng, pieces: usize) -> String {
    (0..pieces).map(|_| r.pick(PIECES)).collect()
}

const fn f(path: &'static str, args: &'static str) -> Entry<'static> {
    Entry { path, args, gives: "", help: "", method: false }
}

const fn m(path: &'static str, args: &'static str) -> Entry<'static> {
    Entry { path, args, gives: "", help: "", method: true }
}

pub const MODULES: &[&str] = &[
    "buzz", "calendar", "clip", "clock", "contacts", "device", "files", "gps", "http", "map", "messages", "mic",
    "motion", "nav", "notes", "sound", "store", "tasks", "ui",
];

/// The functions of design/rune-api.md and common ones of Rune, by name: that
/// is the order in which they are offered.
pub const API: &[Entry] = &[
    f("buzz::play", "(times)"),
    f("buzz::tick", "()"),
    f("calendar::add", "(record)"),
    f("calendar::all", "()"),
    f("calendar::change", "(record)"),
    f("calendar::day", "(day)"),
    f("calendar::find", "(text)"),
    f("calendar::get", "(id)"),
    f("calendar::remove", "(id)"),
    f("clip::get", "()"),
    f("clip::set", "(text)"),
    f("clock::alarm", "(time, text)"),
    f("clock::cancel", "()"),
    f("clock::date", "(day)"),
    f("clock::day", "(time)"),
    f("clock::hm", "(time)"),
    f("clock::length", "(seconds)"),
    f("clock::now", "()"),
    f("clock::parts", "(time)"),
    f("clock::time", "(year, month, day, hour, minute)"),
    f("clock::today", "()"),
    f("clock::wake", "(time)"),
    f("contacts::add", "(record)"),
    f("contacts::all", "()"),
    f("contacts::change", "(record)"),
    f("contacts::find", "(text)"),
    f("contacts::get", "(id)"),
    f("contacts::remove", "(id)"),
    f("device::battery", "()"),
    f("device::has", "(part)"),
    f("device::random", "(from, to)"),
    f("files::open", "()"),
    f("files::save", "(name, text)"),
    f("gps::here", "()"),
    f("gps::last", "()"),
    f("http::get", "(url)"),
    f("http::json", "(url)"),
    f("http::post", "(url, body)"),
    f("map::bearing", "(a, b)"),
    f("map::far", "(a, b)"),
    f("map::show", "(place, text)"),
    f("messages::write", "(to, text)"),
    f("mic::record", "(seconds)"),
    f("motion::now", "()"),
    f("motion::steps", "()"),
    f("nav::app", "(name)"),
    f("nav::back", "()"),
    f("nav::open", "(fn)"),
    f("nav::open_with", "(fn, value)"),
    f("notes::add", "(record)"),
    f("notes::all", "()"),
    f("notes::change", "(record)"),
    f("notes::find", "(text)"),
    f("notes::get", "(id)"),
    f("notes::remove", "(id)"),
    f("sound::beep", "(hertz, ms)"),
    f("sound::play", "(name)"),
    f("store::get", "(name)"),
    f("store::names", "()"),
    f("store::read", "(name)"),
    f("store::remove", "(name)"),
    f("store::set", "(name, value)"),
    f("store::write", "(name, text)"),
    f("tasks::add", "(record)"),
    f("tasks::all", "()"),
    f("tasks::change", "(record)"),
    f("tasks::find", "(text)"),
    f("tasks::get", "(id)"),
    f("tasks::remove", "(id)"),
    f("ui::ask", "(question, verb)"),
    f("ui::badge", "(n)"),
    f("ui::banner", "(text)"),
    f("ui::canvas", "(fn)"),
    f("ui::field", "(label, key)"),
    f("ui::input", "(label, text)"),
    f("ui::line", "()"),
    f("ui::list", "(rows)"),
    f("ui::map", "(place)"),
    f("ui::number", "(label, key)"),
    f("ui::page", "(title, parts)"),
    f("ui::pick", "(label, key, values)"),
    f("ui::progress", "(part, whole)"),
    f("ui::row", "(what)"),
    f("ui::slider", "(label, key, from, to)"),
    f("ui::switch", "(label, key)"),
    f("ui::text", "(what)"),
    f("ui::toast", "(text)"),
    m("Iterator::all", "(fn)"),
    m("Iterator::any", "(fn)"),
    m("Text::big", "()"),
    m("Pen::black", "()"),
    m("Row::bold", "()"),
    m("Page::button", "(text, fn)"),
    m("Iterator::chain", "(other)"),
    m("Page::choice", "(key, values)"),
    m("Vec::clear", "()"),
    m("Iterator::collect", "()"),
    m("Object::contains_key", "(key)"),
    m("Iterator::count", "()"),
    m("Pen::disc", "(x, y, r)"),
    m("Pen::dot", "(x, y)"),
    m("Canvas::drag", "(fn)"),
    m("List::empty", "(text)"),
    m("Iterator::enumerate", "()"),
    m("Page::every", "(ms, fn)"),
    m("Vec::extend", "(values)"),
    m("Pen::fill", "(x, y, w, h, fill)"),
    m("Iterator::filter", "(fn)"),
    m("Iterator::find", "(fn)"),
    m("Iterator::fold", "(from, fn)"),
    m("Pen::frame", "(x, y, w, h)"),
    m("Vec::get", "(index)"),
    m("Row::icon", "(name)"),
    m("Pen::icon", "(x, y, name)"),
    m("Vec::insert", "(index, value)"),
    m("Vec::is_empty", "()"),
    m("Option::is_some", "()"),
    m("Vec::iter", "()"),
    m("Page::key", "(fn)"),
    m("Object::keys", "()"),
    m("Vec::len", "()"),
    m("Pen::line", "(x, y, x2, y2)"),
    m("Iterator::map", "(fn)"),
    m("Page::menu", "(text, fn)"),
    m("Iterator::next", "()"),
    m("List::open", "(fn)"),
    m("Map::pin", "(place, text)"),
    m("Vec::pop", "()"),
    m("Vec::push", "(value)"),
    m("Pen::rect", "(x, y, w, h)"),
    m("Vec::remove", "(index)"),
    m("String::replace", "(from, to)"),
    m("Iterator::rev", "()"),
    m("Pen::ring", "(x, y, r)"),
    m("f64::round", "()"),
    m("Iterator::skip", "(n)"),
    m("Text::small", "()"),
    m("Vec::sort", "()"),
    m("String::split", "(by)"),
    m("Row::sub", "(what)"),
    m("Iterator::sum", "()"),
    m("Page::tabs", "(key, texts)"),
    m("Iterator::take", "(n)"),
    m("Canvas::tap", "(fn)"),
    m("Pen::text", "(x, y, what)"),
    m("List::tick", "(fn)"),
    m("Row::ticked", "(yes)"),
    m("Any::to_string", "()"),
    m("Map::track", "(places)"),
    m("String::trim", "()"),
    m("Option::unwrap", "()"),
    m("Option::unwrap_or", "(value)"),
    m("Row::value", "(what)"),
    m("Object::values", "()"),
    m("Pen::white", "()"),
    m("Map::zoom", "(n)"),
    f("dbg!", "(value)"),
    f("format!", "(format, ...)"),
    f("println!", "(format, ...)"),
];
