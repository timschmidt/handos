//! `60b-calculator-hex` and `60c-calculator-units`: the other two pages of the
//! calculator.

use super::calculator::{PAGES, error_text, page_menu};
use super::parts::choose;
use crate::bits::{self, BASES, WIDTHS, Word};
use crate::calc::{Values, calculate, show};
use crate::screen::Cx;
use crate::services::{CalcState, Pref};
use crate::units::{QUANTITIES, Unit, convert};
use hand_ui::font::{HEAD, SMALL, SMALL_BOLD, UI, UI_BOLD};
use hand_ui::{BAR_TOP, CONTENT, Dir, Ink, Key, ListState, Menu, Mode, Rect, Str, TextBuf, Ui, icons};

/// What a key shows and what it writes.
const KEYS: [(&str, &str); 30] = [
    ("A", "A"),
    ("B", "B"),
    ("C", "C"),
    ("D", "D"),
    ("E", "E"),
    ("F", "F"),
    ("&", " & "),
    ("|", " | "),
    ("^", " ^ "),
    ("~", "~"),
    ("(", "("),
    (")", ")"),
    ("<<", " << "),
    (">>", " >> "),
    ("AC", ""),
    ("7", "7"),
    ("8", "8"),
    ("9", "9"),
    ("÷", " ÷ "),
    ("×", " × "),
    ("4", "4"),
    ("5", "5"),
    ("6", "6"),
    ("−", " − "),
    ("+", " + "),
    ("1", "1"),
    ("2", "2"),
    ("3", "3"),
    ("0", "0"),
    ("=", ""),
];

/// Of the numbers in each base, the top and the height.
const ROWS: [(i32, i32); 4] = [(24, 20), (44, 20), (64, 20), (84, 28)];

const LINE: u8 = 1;
const VALUE: u8 = 2;
/// What a choice begins with, after the pages.
const WIDTH_FROM: u16 = 10;
const SIGNED: u16 = 100;
const UNSIGNED: u16 = 101;

fn word(c: &CalcState) -> Word {
    Word { bits: WIDTHS[usize::from(c.width) % WIDTHS.len()], signed: c.signed }
}

/// A result of the first page is the last one of this page too, if a word can
/// hold it.
pub fn take_over(cx: &mut Cx<'_>, v: f64) {
    let c = cx.sys.calc();
    if let Some(bits) = word(&c).whole(v) {
        cx.sys.set_calc(CalcState { bits, ..c });
    }
}

fn write(line: &mut Str<64>, s: &str) {
    // A sign after a result goes on with it.
    if line.is_empty() && s.trim_start().starts_with(['+', '−', '×', '÷', '&', '|', '^', '<', '>', '%']) {
        line.push_str("ANS");
    }
    line.push_str(s);
}

fn erase(line: &mut Str<64>) {
    // What one key wrote goes at once: " << ".
    let left = line.trim_end();
    let cut = ["<<", ">>", "ANS"].iter().find_map(|w| left.strip_suffix(w));
    let cut = cut
        .unwrap_or_else(|| left.get(..left.len() - left.chars().next_back().map_or(0, char::len_utf8)).unwrap_or(""));
    let end = cut.trim_end().len();
    _ = line.splice(end..line.len(), "");
}

/// Whole numbers in four bases at once.
pub fn hex(ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
    let s = cx.s;
    let mut state = cx.sys.calc();
    let base = BASES[usize::from(state.base) % BASES.len()];
    let mut line = cx.sys.calc_line(LINE);
    let was = line;
    let mut done = false;
    ui.set_mode(Mode::Number);
    match ui.press().map(|p| p.key) {
        Some(Key::Enter | Key::Char('=')) if !line.is_empty() => {
            ui.take();
            done = true;
        }
        Some(Key::Char(c)) if c != '=' => {
            ui.take();
            let mut b = [0; 4];
            write(
                &mut line,
                match c {
                    '*' => " × ",
                    '/' => " ÷ ",
                    '-' => " − ",
                    '&' | '|' | '^' | '+' | '%' => KEYS.iter().find(|k| k.0.starts_with(c)).map_or(" % ", |k| k.1),
                    // Digits of these bases are written large.
                    c if base == 16 && c.is_ascii_hexdigit() => c.to_ascii_uppercase().encode_utf8(&mut b),
                    c => c.encode_utf8(&mut b),
                },
            );
        }
        Some(Key::Backspace) if !line.is_empty() => {
            ui.take();
            erase(&mut line);
        }
        _ => {}
    }
    for (i, (k, w)) in KEYS.iter().enumerate() {
        let r = key_place(i);
        let hit = ui.touched(Rect::new(r.x - 2, r.y - 1, 47, 22));
        let on = (*k == "=") != hit.lit;
        let ink = if on { Ink::White } else { Ink::Black };
        ui.c.card(r, 3, 1, Ink::Black, ink.flip());
        let digit = k.chars().next().and_then(|c| c.to_digit(16)).filter(|_| k.len() == 1);
        let font = if digit.is_some() { &UI_BOLD } else { &UI };
        ui.c.label_centre(r.x + 22, r.y + 6 - 2 * i32::from(ui.c.is_large()), 42, k, font, ink);
        // In octal there is no 9.
        if digit.is_some_and(|d| d >= base) {
            ui.c.fade(r);
        } else if hit.clicked {
            match *k {
                "AC" => line.clear(),
                "=" => done = !line.is_empty(),
                _ => write(&mut line, w),
            }
        }
    }
    // What is typed shows in every base at once.
    let now = calculate_line(&line, base, &state);
    if done {
        match now {
            Ok(v) => {
                state.bits = v;
                cx.sys.set_calc(state);
                line.clear();
            }
            Err(e) => cx.toast(error_text(cx.s, e)),
        }
    }
    let shown = now.unwrap_or(state.bits);
    for (i, (y, h)) in ROWS.into_iter().enumerate() {
        let r = Rect::new(0, y, CONTENT.w, h);
        let on = i == usize::from(state.base) % BASES.len();
        if on {
            ui.c.fill(Rect::new(4, y + 2, 28, 15), Ink::Black);
        }
        let ink = if on { Ink::White } else { Ink::Black };
        ui.c.label_centre(18, y + 5, 32, s.bases[i], &SMALL_BOLD, ink);
        let text = bits::show(shown, BASES[i], word(&state));
        if BASES[i] == 2 {
            draw_bits(ui, &text, y);
        } else {
            ui.c.label_right(232, y + 5, 192, &text, if on { &UI_BOLD } else { &UI }, Ink::Black);
        }
        if ui.touched(r).clicked && !on {
            // The line is in the old base.
            if let Ok(v) = now {
                state.bits = v;
            }
            line.clear();
            state.base = i as u8;
            cx.sys.set_calc(state);
        }
    }
    ui.c.dots(8, 114, 224, Ink::Black);
    ui.c.label(8, 128, 224, if state.signed { s.signed } else { s.unsigned }, &SMALL, Ink::Black);
    // Zeros beside the name of a result look like a fault.
    let idle = if state.bits == 0 { "" } else { "ANS" };
    draw_line(ui, if line.is_empty() { idle } else { &line }, 122, 170);
    ui.c.fill(Rect::new(0, 146, CONTENT.w, 2), Ink::Black);
    if line != was {
        cx.sys.set_calc_line(LINE, &line);
    }
    let mut bar = ui.bar();
    let copy = bar.left(s.copy);
    page_menu(&mut bar, cx, &state);
    let width = usize::from(state.width) % WIDTHS.len();
    if bar.pop(s.widths[width]) {
        choose(cx, WIDTH_FROM, s.widths, Some(width));
    }
    if copy {
        ui.copy(&bits::show(shown, base, word(&state)));
    }
}

fn calculate_line(line: &str, base: u32, c: &CalcState) -> Result<u64, crate::calc::Error> {
    if line.is_empty() { Ok(c.bits) } else { bits::calculate(line, base, word(c), c.bits) }
}

fn key_place(i: usize) -> Rect {
    let n = i as i32;
    Rect::new(4 + n % 5 * 47, 151 + n / 5 * 22 + i32::from(n >= 10), 44, 20)
}

/// Two lines of 32 bits, in groups of four.
fn draw_bits(ui: &mut Ui<'_>, text: &str, y: i32) {
    for (i, bit) in text.bytes().rev().enumerate() {
        let (i, row) = (i as i32 % 32, i as i32 / 32);
        let x = 226 - i * 6 - i / 4 * 2;
        let y = y + 5 + if text.len() > 32 { 11 - 11 * row } else { 0 };
        ui.c.text(x, y, if bit == b'1' { "1" } else { "0" }, &SMALL, Ink::Black);
    }
}

/// The end of a long line matters most.
fn draw_line(ui: &mut Ui<'_>, line: &str, y: i32, room: i32) {
    let mut line = line;
    while HEAD.width(line) > room {
        line = line.get(line.chars().next().map_or(0, char::len_utf8)..).unwrap_or("");
    }
    ui.c.text_right(232, y, line, &HEAD, Ink::Black);
}

const UNIT_ROW: i32 = 22;
const UNITS: Rect = Rect::new(0, 78, CONTENT.w, BAR_TOP - 78);

fn quantity(c: &CalcState) -> (&'static [Unit], usize) {
    let all = QUANTITIES[usize::from(c.quantity) % QUANTITIES.len()];
    (all, usize::from(c.unit).min(all.len() - 1))
}

/// One value in every unit of its kind. The chosen row is the one that is
/// typed in.
pub fn units(ui: &mut Ui<'_>, cx: &mut Cx<'_>) {
    let s = cx.s;
    let mut state = cx.sys.calc();
    let comma = cx.sys.pref(Pref::DecimalSign) != 0;
    let mut line = cx.sys.calc_line(VALUE);
    let was = line;
    match ui.press().map(|p| p.key) {
        Some(Key::Char(c)) if c != ' ' && c != '=' => {
            ui.take();
            let mut b = [0; 4];
            line.push_str(match c {
                '*' => " × ",
                '/' => " / ",
                '-' => "−",
                c => c.encode_utf8(&mut b),
            });
        }
        Some(Key::Backspace) if !line.is_empty() => {
            ui.take();
            erase(&mut line);
        }
        _ => {}
    }
    if line != was {
        cx.sys.set_calc_line(VALUE, &line);
    }
    let (all, from) = quantity(&state);
    let values = Values { ans: cx.sys.tape(0).map_or(0.0, |t| t.1), memory: state.memory, radians: state.radians };
    // Nothing typed is one of them.
    let value = if line.is_empty() { Ok(1.0) } else { calculate(&line, values) };
    let top = Rect::new(0, CONTENT.y, CONTENT.w, UNITS.y - CONTENT.y);
    let swipe = ui.swipe(top);
    let kinds = QUANTITIES.len();
    let at = usize::from(state.quantity) % kinds;
    let (left, right) = (ui.touched(Rect { w: 60, ..top }).clicked, ui.touched(Rect { x: 180, w: 60, ..top }).clicked);
    let next = if right || swipe == Some(Dir::Left) || ui.key(Key::Right) {
        (at + 1) % kinds
    } else if left || swipe == Some(Dir::Right) || ui.key(Key::Left) {
        (at + kinds - 1) % kinds
    } else {
        at
    };
    let mut list = ListState::default();
    list.select(from);
    _ = ui.list(UNITS, UNIT_ROW, all.len(), &mut list, |c, r, i, sel| {
        let chosen = i == from;
        if chosen {
            c.fill(r, Ink::Black);
        }
        let ink = if chosen { Ink::White } else { Ink::Black };
        c.label(8, r.y + 6, 60, all[i].sign, if chosen { &UI_BOLD } else { &UI }, ink);
        let v = value.map_or("–".into(), |v| show(convert(v, &all[from], &all[i]), 0, comma));
        c.label_right(232, r.y + 6, 150, &v, if chosen { &UI_BOLD } else { &UI }, ink);
        if !chosen && !sel {
            c.dots(8, r.bottom() - 1, 224, Ink::Black);
        }
    });
    ui.set_mode(Mode::Number);
    if next != at {
        (state.quantity, state.unit) = (next as u8, 0);
        cx.sys.set_calc(state);
    } else if list.sel() != from {
        state.unit = list.sel() as u8;
        cx.sys.set_calc(state);
    }
    ui.c.image(8, 30, &icons::BACK, Ink::Black);
    ui.c.image(216, 30, &icons::FORWARD, Ink::Black);
    ui.c.label_centre(120, 33, 232, s.quantities[at], &UI_BOLD, Ink::Black);
    let end = ui.c.label_right(232, 54, 224, all[from].sign, &UI_BOLD, Ink::Black);
    let mut text = if line.is_empty() { "1" } else { line.as_str() };
    while HEAD.width(text) > end - 14 {
        text = text.get(text.chars().next().map_or(0, char::len_utf8)..).unwrap_or("");
    }
    ui.c.text_right(end - 6, 50, text, &HEAD, Ink::Black);
    ui.c.fill(Rect::new(0, UNITS.y - 2, CONTENT.w, 2), Ink::Black);
    let mut bar = ui.bar();
    let copy = bar.left(s.copy);
    page_menu(&mut bar, cx, &state);
    if copy && let Ok(v) = value {
        ui.copy(&show(v, 0, comma));
    }
}

pub fn menu(cx: &Cx<'_>, m: &mut Menu) {
    let c = cx.sys.calc();
    if usize::from(c.page) == PAGES - 2 {
        m.group().item(cx.s.signed, 'S', SIGNED).item(cx.s.unsigned, 'U', UNSIGNED);
    }
}

/// An answer to a menu or a list of these pages.
pub fn chosen(cx: &mut Cx<'_>, i: u16) {
    let mut c = cx.sys.calc();
    match i {
        SIGNED | UNSIGNED => c.signed = i == SIGNED,
        _ => c.width = i.saturating_sub(WIDTH_FROM) as u8,
    }
    c.bits = word(&c).cut(c.bits);
    cx.sys.set_calc(c);
}
