//! Feeds a recording to the terminal and shows the result.
//!
//! ```text
//! replay COLS ROWS [--serve] [--look] [--picture FACE FILE.pbm] < bytes
//! ```
//!
//! Prints the screen as text. `--serve` instead writes the answers of the
//! terminal to standard output as they arise, and the screen to standard error
//! at the end, so that a script can put it behind a real program. `--look`
//! prints the style of every cell too. FACE is the width of the font: 4, 5, 6 or 8.

use std::io::{Read, Write};

use hand_term::*;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |name: &str| args.iter().position(|a| a == name);
    let (cols, rows): (usize, usize) = match args.as_slice() {
        [c, r, ..] => (c.parse().unwrap(), r.parse().unwrap()),
        _ => panic!("replay COLS ROWS [--serve] [--look] [--picture FACE FILE.pbm]"),
    };
    let mut cells = vec![Cell::BLANK; cells_for(cols, rows)];
    let mut marks = vec![Marked::FREE; 128];
    let mut history = vec![0; 1 << 20];
    let memory = Memory { cells: &mut cells, marks: &mut marks, history: &mut history };
    let mut term = Terminal::new(memory, cols, rows).expect("size");

    let mut buf = [0; 4096];
    let (mut input, mut output) = (std::io::stdin().lock(), std::io::stdout().lock());
    loop {
        let n = input.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        term.feed(&buf[..n]);
        if has("--serve").is_some() && !term.replies().is_empty() {
            output.write_all(term.replies()).unwrap();
            output.flush().unwrap();
        }
        term.clear_replies();
    }

    let mut text = String::new();
    let mut row = Row::new();
    for y in 0..rows {
        term.row(y, &mut row);
        let mut line = String::new();
        for (x, c) in row.cells().iter().enumerate().filter(|(_, c)| !c.is_spacer()) {
            line.push(c.ch());
            line.extend(row.marks(x));
        }
        text += line.trim_end();
        text.push('\n');
        if has("--look").is_some() {
            text.extend(row.cells().iter().map(|c| char::from_digit(c.style().bits() as u32 & 15, 16).unwrap()));
            text.push('\n');
        }
    }
    text += &format!("cursor {:?} title {:?} history {}\n", term.cursor(), term.title(), term.view().1);
    if has("--serve").is_some() {
        eprint!("{text}")
    } else {
        output.write_all(text.as_bytes()).unwrap()
    }

    if let Some(i) = has("--picture") {
        let width: usize = args[i + 1].parse().unwrap();
        let face = FACES.into_iter().find(|f| f.width == width).expect("face");
        let (w, h) = (cols * face.width, rows * face.height);
        let mut bits = vec![0; w.div_ceil(8) * h];
        term.draw(Rows::ALL, &Look::new(face, 0, 0), &mut Bitmap::new(&mut bits, w, h).unwrap());
        let mut file = format!("P4 {w} {h}\n").into_bytes();
        file.extend(bits);
        std::fs::write(&args[i + 2], file).unwrap();
    }
}
