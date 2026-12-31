//! Measures speed and scrollback use: `cargo run --release --example speed`.

use std::hint::black_box;
use std::time::Instant;

use hand_term::*;

/// Seconds for one run, the best of several.
fn time(mut f: impl FnMut()) -> f64 {
    let runs = (0..15).map(|_| {
        let start = Instant::now();
        f();
        start.elapsed().as_secs_f64()
    });
    runs.fold(f64::MAX, f64::min)
}

fn main() {
    let data = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/");
    let read = |name: &str| std::fs::read(format!("{data}{name}.rec")).unwrap();
    let source = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/src/term.rs")).unwrap();
    let listing: String = (0..3000)
        .map(|i| {
            format!(
                "-rw-r--r-- 1 pi pi {:>7} Dec {:>2} 10:{:02} \x1b[1;34mlog{i}\x1b[m.csv\r\n",
                i * 37,
                i % 30,
                i % 60
            )
        })
        .collect();
    let texts: [(&str, Vec<u8>); 5] = [
        ("cat source", source.replace('\n', "\r\n").into_bytes()),
        ("ls -l, colours", listing.into_bytes()),
        ("blank lines", b"\r\n".repeat(20_000)),
        ("full lines, dense", "x".repeat(400_000).into_bytes()),
        ("full lines, Greek", "λόγος".repeat(40_000).into_bytes()),
    ];
    for (cols, rows) in [(40, 21), (80, 30)] {
        println!("-- {cols} x {rows}");
        let mut cells = vec![Cell::BLANK; cells_for(80, 40)];
        let mut marks = vec![Marked::FREE; 64];
        let mut history = vec![0; 160 * 1024];
        let memory = Memory { cells: &mut cells, marks: &mut marks, history: &mut history };
        let mut term = Terminal::new(memory, cols, rows).unwrap();
        for (name, bytes) in &texts {
            term.clear_history();
            let t = time(|| term.feed(bytes));
            let (kept, used) = (term.view().1, term.history_bytes());
            println!(
                "{name:<18} {:>6.1} MB/s   {:>5.1} bytes a row, {kept} rows in 160 KiB",
                bytes.len() as f64 / t / 1e6,
                used as f64 / kept as f64
            );
        }
        term.feed(&texts[1].1);
        term.feed(&texts[0].1);
        let rows_before = term.view().1;
        let t = time(|| {
            term.resize(cols - 1, rows).unwrap();
            term.resize(cols, rows).unwrap();
        });
        println!("resize, 160 KiB full: {:.2} ms, {rows_before} rows before, {} after", t * 500.0, term.view().1);
    }
    println!("-- 8 KB of what costs most, and how well it is counted");
    for (cols, rows) in [(40, 21), (80, 28)] {
        let mut cells = vec![Cell::BLANK; cells_for(80, 40)];
        let mut marks = vec![Marked::FREE; 64];
        let mut history = vec![0; 128 * 1024];
        let memory = Memory { cells: &mut cells, marks: &mut marks, history: &mut history };
        let mut term = Terminal::new(memory, cols, rows).unwrap();
        for (state, with) in [
            ("", "A line of text, as programs write it\r\n"),
            ("", "short\r\n"),
            ("", "\n"),
            ("", "λόγος"),
            ("", "日本"),
            ("", "e\u{301}"),
            ("", "x\x1b[65535b"),
            ("", "日\x1b[65535b"),
            ("\x1b[4h", "x\x1b[65535b"),
            ("\x1b[4h", "日\x1b[65535b"),
            ("\x1b[4h", "x\r"),
            ("", "\x1b[65535S"),
            ("\x1b[?1049h", "\x1b[65535S"),
            ("", "\x1b[65535T"),
            ("", "\x1b[65535L"),
            ("", "\x1b[H\x1b[65535@"),
            ("", "\x1b[H\x1b[65535P"),
            ("", "\x1b[H\x1b[J"),
            ("", "\x1b[2J"),
            ("", "\r\x1b[65535I"),
            ("", "\x1b#8"),
        ] {
            term.feed(format!("\x1bc{}{state}\x1b[H", "日x".repeat(2000)).as_bytes());
            let bytes = with.repeat(8192 / with.len());
            let mut spent = 0;
            let t = time(|| {
                let mut work = u32::MAX;
                term.feed_some(bytes.as_bytes(), &mut work);
                spent = u32::MAX - work;
            });
            let what = format!("{state}{with}");
            let ns = t * 1e9 / f64::from(spent);
            println!("{cols:>2} {:<42} {:>8.2} ms {spent:>9} {ns:>5.2} ns each", what.escape_default(), t * 1e3);
        }
    }
    for (name, cols, rows, face) in [
        ("vim-40x21", 40, 21, &F6X12),
        ("htop-80x30", 80, 30, &F4X8),
        ("htop-48x33", 48, 33, &F5X8),
        ("vim-40x21", 30, 16, &F8X16),
    ] {
        let mut cells = vec![Cell::BLANK; cells_for(cols, rows)];
        let mut marks = vec![Marked::FREE; 64];
        let mut history = vec![0; 100_000];
        let memory = Memory { cells: &mut cells, marks: &mut marks, history: &mut history };
        let mut term = Terminal::new(memory, cols, rows).unwrap();
        let bytes = read(name);
        // Not to the end: there the program has cleared its screen.
        term.feed(&bytes[..bytes.len() * 3 / 4]);
        let (w, h) = (cols * face.width, rows * face.height);
        let mut bits = vec![0; w.div_ceil(8) * h];
        let look = Look::new(face, 0, 0);
        let t = time(|| term.draw(Rows::ALL, &look, &mut Bitmap::new(black_box(&mut bits), w, h).unwrap()));
        println!(
            "draw {cols} x {rows} at {} x {}: {:.1} us, {:.0} ns a cell",
            face.width,
            face.height,
            t * 1e6,
            t * 1e9 / (cols * rows) as f64
        );
    }
    println!("Terminal: {} bytes, Row: {}", size_of::<Terminal>(), size_of::<Row>());
    println!("Marked: {} bytes, Cell: {}", size_of::<Marked>(), size_of::<Cell>());
}
