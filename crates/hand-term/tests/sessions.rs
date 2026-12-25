//! Recordings of real programs, compared step by step with the screens that
//! tmux made of the same bytes. `tools/sessions.py` makes both files.

mod common;

use common::{Store, screen};

#[test]
fn sessions_look_as_in_tmux() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data");
    let mut seen = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|e| e != "rec") {
            continue;
        }
        seen += 1;
        let name = path.file_stem().unwrap().to_str().unwrap().to_string();
        let (cols, rows) = name.rsplit_once('-').unwrap().1.split_once('x').unwrap();
        let (cols, rows): (usize, usize) = (cols.parse().unwrap(), rows.parse().unwrap());
        let bytes = std::fs::read(&path).unwrap();
        let expected = std::fs::read_to_string(path.with_extension("txt")).unwrap();

        let mut store = Store::new(cols, rows, 100_000);
        let mut term = store.term(cols, rows);
        let mut done = 0;
        let mut lines = expected.lines();
        while let Some(head) = lines.next() {
            let mut head = head.strip_prefix("== ").unwrap().split(' ').map(|n| n.parse::<usize>().unwrap());
            let (end, x, y) = (head.next().unwrap(), head.next().unwrap(), head.next().unwrap());
            let want: Vec<&str> = lines.by_ref().take(rows).collect();
            // Pieces of odd sizes, as a network delivers them.
            bytes[done..end].chunks(37).for_each(|c| term.feed(c));
            done = end;
            let got = screen(&term);
            for (i, (g, w)) in got.iter().zip(&want).enumerate() {
                assert_eq!(g, w, "{name} at byte {end}, row {i}\n{}", got.join("\n"));
            }
            if let Some(c) = term.cursor() {
                // tmux counts a cursor that waits at the end of a row as one further.
                assert_eq!((c.col, c.row), (x.min(cols - 1), y), "{name} at byte {end}: cursor");
            }
        }
    }
    assert!(seen >= 10, "only {seen} recordings");
}
