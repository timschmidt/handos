//! `60-calculator`: the keys do the typing, so the screen keeps the tape and
//! the functions. What is typed stays when the app is left.

use super::calc_pages;
use super::parts::choose;
use crate::calc::{Error, Values, calculate, show};
use crate::screen::{Cx, Gone, Message, Nav, Screen};
use crate::services::{CalcState, Pref};
use crate::strings::Strings;
use hand_ui::font::{HEAD, NUM26, NUM56, SMALL, UI, UI_BOLD};
use hand_ui::{Bar, CONTENT, Dir, Ink, Key, Menu, Mode, Rect, Str, TextBuf, Ui};

/// What a key shows and what it writes.
const KEYS: [(&str, &str); 30] = [
    ("sin", "sin("),
    ("cos", "cos("),
    ("tan", "tan("),
    ("x²", "²"),
    ("√", "√("),
    ("ln", "ln("),
    ("log", "log("),
    ("eˣ", "exp("),
    (".", "."),
    ("π", "π"),
    ("(", "("),
    (")", ")"),
    ("AC", ""),
    ("÷", " / "),
    ("×", " × "),
    ("7", "7"),
    ("8", "8"),
    ("9", "9"),
    ("−", " − "),
    ("M+", ""),
    ("4", "4"),
    ("5", "5"),
    ("6", "6"),
    ("+", " + "),
    ("MR", "M"),
    ("1", "1"),
    ("2", "2"),
    ("3", "3"),
    ("=", ""),
    ("0", "0"),
];

/// As in `Strings::calc_pages`: this one, that for whole numbers, and units.
pub const PAGES: usize = 3;
const PLACES: u16 = 3;
const PLACES_FROM: u16 = 30;

/// The choice of the page, at the right end of the bar.
pub fn page_menu(bar: &mut Bar<'_, '_>, cx: &mut Cx<'_>, c: &CalcState) {
    let on = usize::from(c.page) % PAGES;
    if bar.pop(cx.s.calc_pages[on]) {
        choose(cx, 0, cx.s.calc_pages, Some(on));
    }
}

pub fn error_text(s: &'static Strings, e: Error) -> &'static str {
    match e {
        Error::NotUnderstood => s.calc_error[0],
        Error::NotANumber => s.calc_error[1],
        Error::TooLarge => s.calc_error[2],
    }
}

#[derive(Default)]
pub struct Calculator {
    line: Str<64>,
    /// How many lines the tape is scrolled back.
    back: usize,
}

impl Calculator {
    fn write(&mut self, cx: &Cx<'_>, s: &str) {
        // A sign after a result goes on with it.
        if self.line.is_empty()
            && s.trim_start().starts_with(['+', '−', '×', '/', '*', '^', '²'])
            && self.ans(cx).is_some()
        {
            self.line.push_str("ANS");
        }
        self.line.push_str(s);
        self.back = 0;
    }

    fn ans(&self, cx: &Cx<'_>) -> Option<f64> {
        cx.sys.tape(0).map(|t| t.1)
    }

    fn values(&self, cx: &Cx<'_>) -> Values {
        let c = cx.sys.calc();
        Values { ans: self.ans(cx).unwrap_or(0.0), memory: c.memory, radians: c.radians }
    }

    fn equals(&mut self, cx: &mut Cx<'_>) {
        if self.line.trim().is_empty() {
            return;
        }
        match calculate(&self.line, self.values(cx)) {
            Ok(v) => {
                cx.sys.add_tape(self.line.trim(), v);
                calc_pages::take_over(cx, v);
                self.line.clear();
            }
            Err(e) => cx.toast(error_text(cx.s, e)),
        }
    }

    fn erase(&mut self) {
        // What one key wrote goes at once: "sin(", " × ".
        let line = self.line.trim_end();
        let end = KEYS.iter().filter(|k| k.1.trim().len() > 1 && line.ends_with(k.1.trim())).map(|k| k.1.trim().len());
        let last = line.chars().next_back().map_or(0, char::len_utf8);
        let cut = line.len() - end.max().unwrap_or(last).max(last);
        let cut = line.get(..cut).map_or(0, |l| l.trim_end().len());
        self.line.splice(cut..self.line.len(), "");
    }

    fn key(&mut self, cx: &mut Cx<'_>, i: usize) {
        match KEYS.get(i).copied().unwrap_or_default() {
            ("AC", _) => self.line.clear(),
            ("=", _) => self.equals(cx),
            ("M+", _) => {
                self.equals(cx);
                let c = cx.sys.calc();
                let memory = c.memory + self.ans(cx).unwrap_or(0.0);
                cx.sys.set_calc(CalcState { memory, ..c });
            }
            (_, s) => self.write(cx, s),
        }
    }
}

impl Screen for Calculator {
    fn view(&mut self, ui: &mut Ui<'_>, cx: &mut Cx<'_>) -> Nav {
        let s = cx.s;
        let state = cx.sys.calc();
        let comma = cx.sys.pref(Pref::DecimalSign) != 0;
        let show = |v| show(v, state.places, comma);
        ui.title(s.calculator);
        match usize::from(state.page) % PAGES {
            1 => {
                calc_pages::hex(ui, cx);
                return Nav::Stay;
            }
            2 => {
                calc_pages::units(ui, cx);
                return Nav::Stay;
            }
            _ => {}
        }
        self.line = cx.sys.calc_line(0);
        let was = self.line;
        ui.set_mode(Mode::Number);
        match ui.press().map(|p| p.key) {
            Some(Key::Char('=')) | Some(Key::Enter) if !self.line.is_empty() => {
                ui.take();
                self.equals(cx);
            }
            Some(Key::Char(c)) => {
                ui.take();
                let mut b = [0; 4];
                let one = KEYS.iter().find(|k| k.0 == &*c.encode_utf8(&mut b) && k.1.len() > 1).map(|k| k.1);
                match c {
                    '*' => self.write(cx, " × "),
                    '/' => self.write(cx, " / "),
                    '-' => self.write(cx, " − "),
                    '=' => {}
                    c => self.write(cx, one.unwrap_or(c.encode_utf8(&mut [0; 4]))),
                }
            }
            Some(Key::Backspace) if !self.line.is_empty() => {
                ui.take();
                self.erase();
            }
            _ => {}
        }
        let tape = Rect::new(0, CONTENT.y, CONTENT.w, 66);
        match ui.swipe(tape) {
            Some(Dir::Down) if cx.sys.tape(self.back + 3).is_some() => self.back += 1,
            Some(Dir::Up) => self.back = self.back.saturating_sub(1),
            _ => {}
        }
        let shown = (0..3).take_while(|i| cx.sys.tape(self.back + i).is_some()).count();
        for i in 0..shown {
            let Some((what, v)) = cx.sys.tape(self.back + shown - 1 - i) else { continue };
            let y = CONTENT.y + 8 + i as i32 * 18;
            let left = ui.c.label_right(232, y, 224, &show(v), &UI, Ink::Black);
            ui.c.label(8, y + 1, left - 16, &what, &SMALL, Ink::Black);
        }
        ui.c.dots(8, 88, 224, Ink::Black);
        ui.c.label(8, 96, 24, if state.radians { "rad" } else { "deg" }, &SMALL, Ink::Black);
        if state.memory != 0.0 {
            ui.c.label(8, 110, 24, "M", &SMALL, Ink::Black);
        }
        if self.line.is_empty() {
            let v = show(self.ans(cx).unwrap_or(0.0));
            let fits = NUM56.width(&v) <= 200 && v.chars().all(|c| NUM56.has(c));
            let (font, y) = if fits { (&NUM56, 98) } else { (&NUM26, 110) };
            ui.c.text_right(232, y, &v, font, Ink::Black);
        } else {
            // The end of a long line matters most.
            let mut line = self.line.as_str();
            while HEAD.width(line) > 200 {
                line = line.get(line.chars().next().map_or(0, char::len_utf8)..).unwrap_or("");
            }
            ui.c.text_right(232, 112, line, &HEAD, Ink::Black);
        }
        ui.c.fill(Rect::new(0, 146, CONTENT.w, 2), Ink::Black);
        // What hangs down from a large letter stays off the frame.
        let low = 2 * i32::from(ui.c.is_large());
        for (i, (k, _)) in KEYS.iter().enumerate() {
            let n = i as i32;
            let r = Rect::new(4 + n % 5 * 47, 151 + n / 5 * 22 + i32::from(n >= 10), 44, 20);
            // A key is wider than high, and its neighbours touch it.
            let hit = ui.touched(Rect::new(r.x - 2, r.y - 1, 47, 22));
            let on = (*k == "=") != hit.lit;
            let ink = if on { Ink::White } else { Ink::Black };
            ui.c.card(r, 3, 1, Ink::Black, ink.flip());
            let font = if k.as_bytes()[0].is_ascii_digit() { &UI_BOLD } else { &UI };
            ui.c.label_centre(r.x + 22, r.y + 6 - low, 42, k, font, ink);
            if hit.clicked {
                self.key(cx, i);
            }
        }
        let mut bar = ui.bar();
        let copy = bar.left(s.copy);
        if bar.left(s.tape) {
            if cx.sys.tape(0).is_some() {
                cx.sys.clear_tape();
                cx.toast_undo(s.tape_cleared, Gone::Tape);
            }
            self.back = 0;
        }
        page_menu(&mut bar, cx, &state);
        if self.line != was {
            cx.sys.set_calc_line(0, &self.line);
        }
        if copy {
            // All digits, whatever is shown.
            ui.copy(&crate::calc::show(self.ans(cx).unwrap_or(0.0), 0, comma));
        }
        Nav::Stay
    }

    fn menu(&self, cx: &Cx<'_>, m: &mut Menu) {
        if usize::from(cx.sys.calc().page).is_multiple_of(PAGES) {
            m.item(cx.s.degrees, 'D', 0).item(cx.s.radians, 'R', 1).group().item(cx.s.places_menu, 'P', PLACES).item(
                cx.s.clear_memory,
                'M',
                2,
            );
        }
        calc_pages::menu(cx, m);
    }

    fn message(&mut self, cx: &mut Cx<'_>, m: Message) -> Nav {
        let c = cx.sys.calc();
        match m {
            Message::Command(2) => cx.sys.set_calc(CalcState { memory: 0.0, ..c }),
            Message::Command(PLACES) => {
                let on = usize::from(c.places) % cx.s.places.len();
                choose(cx, PLACES_FROM, cx.s.places, Some(on));
            }
            Message::Command(i @ (0 | 1)) => cx.sys.set_calc(CalcState { radians: i == 1, ..c }),
            Message::Chosen(i) if usize::from(i) < PAGES => cx.sys.set_calc(CalcState { page: i as u8, ..c }),
            Message::Chosen(i) if i >= PLACES_FROM => {
                cx.sys.set_calc(CalcState { places: (i - PLACES_FROM) as u8, ..c });
            }
            Message::Command(i) | Message::Chosen(i) => calc_pages::chosen(cx, i),
            _ => {}
        }
        Nav::Stay
    }
}
