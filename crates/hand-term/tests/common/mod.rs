//! Helpers shared by the tests.
#![allow(dead_code)]

use hand_term::*;

/// Memory for one terminal.
pub struct Store {
    pub cells: Vec<Cell>,
    pub marks: Vec<Marked>,
    pub history: Vec<u8>,
}

impl Store {
    pub fn new(cols: usize, rows: usize, history: usize) -> Store {
        Store {
            cells: vec![Cell::BLANK; cells_for(cols, rows)],
            marks: vec![Marked::FREE; 64],
            history: vec![0; history],
        }
    }

    pub fn term(&mut self, cols: usize, rows: usize) -> Terminal<'_> {
        let memory = Memory { cells: &mut self.cells, marks: &mut self.marks, history: &mut self.history };
        Terminal::new(memory, cols, rows).unwrap()
    }
}

/// Text of a row, without blanks at the end.
pub fn text(row: &Row) -> String {
    full_text(row).trim_end().to_string()
}

pub fn full_text(row: &Row) -> String {
    let mut s = String::new();
    for (x, c) in row.cells().iter().enumerate().filter(|(_, c)| !c.is_spacer()) {
        s.push(c.ch());
        s.extend(row.marks(x));
    }
    s
}

pub fn screen(term: &Terminal) -> Vec<String> {
    let mut row = Row::new();
    (0..term.size().1)
        .map(|y| {
            term.row(y, &mut row);
            text(&row)
        })
        .collect()
}

/// All rows, scrollback first.
pub fn all_rows(term: &mut Terminal) -> Vec<Row> {
    let (_, most) = term.view();
    let rows = term.size().1;
    let mut out = Vec::new();
    let mut at = most + rows;
    while at > 0 {
        // From the oldest on, a screen at a time.
        term.view_end();
        term.scroll_view(at as isize - rows as isize);
        let first = rows - rows.min(at);
        for y in first..rows {
            let mut row = Row::new();
            term.row(y, &mut row);
            out.push(row);
        }
        at -= rows.min(at);
    }
    term.view_end();
    out
}

pub fn all_text(term: &mut Terminal) -> Vec<String> {
    all_rows(term).iter().map(text).collect()
}

/// The lines, with the rows they were wrapped over joined.
pub fn all_lines(term: &mut Terminal) -> Vec<String> {
    let mut lines = vec![String::new()];
    for row in all_rows(term) {
        lines.last_mut().unwrap().push_str(&full_text(&row));
        if !row.wrapped() {
            lines.push(String::new());
        }
    }
    lines.iter().map(|l| l.trim_end().to_string()).collect()
}

/// A small generator, so that a failure can be repeated from its number.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ z >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ z >> 31
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Output with everything in it, sensible or not.
pub fn wild(r: &mut Rng, out: &mut Vec<u8>) {
    const TEXT: [&str; 10] =
        ["a", "xyz", " ", "日本", "e\u{301}\u{302}\u{303}\u{304}", "ü", "한", "\u{200d}", "👍🏽", "─"];
    let mut number = || match r.below(8) {
        0 => String::new(),
        1 => "0".into(),
        2 => "65535".into(),
        3 => "999999999999".into(),
        _ => (r.below(100)).to_string(),
    };
    let params = [number(), number(), number()];
    match r.below(12) {
        0..=3 => (0..r.below(30)).for_each(|_| out.extend(TEXT[r.below(TEXT.len())].bytes())),
        4 => out.extend(b"\r\n"),
        5 => out.push(r.below(32) as u8),
        6 => (0..r.below(6)).for_each(|_| out.push(r.next() as u8)),
        7 | 8 => {
            let last = b"@ABCDEFGHIJKLMPSTXZ`abcdefghlmnpqrstu"[r.below(37)];
            let mark = ["", "", "", "?", ">", "!", " ", "$"][r.below(8)];
            out.extend(format!("\x1b[{mark}{}", params[..1 + r.below(3)].join([";", ":"][r.below(2)])).bytes());
            out.push(last);
        }
        9 => {
            let modes = [1, 5, 6, 7, 12, 25, 47, 66, 1004, 1047, 1048, 1049, 2004, 2026];
            out.extend(format!("\x1b[?{}{}", modes[r.below(14)], ["h", "l"][r.below(2)]).bytes());
        }
        10 => {
            out.push(0x1b);
            out.extend([&b"7"[..], b"8", b"D", b"E", b"M", b"H", b"c", b"(0", b"(B", b")0", b"#8"][r.below(11)]);
        }
        _ => {
            let texts =
                ["\x1b]2;t;i日\x07", "\x1b]11;?\x1b\\", "\x1bP$q q\x1b\\", "\x1bP$qxxxxxx\x1b\\", "\x1b]0;", "\x1bP"];
            out.extend(texts[r.below(6)].bytes());
        }
    }
}
