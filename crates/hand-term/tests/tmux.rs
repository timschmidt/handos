//! Random control sequences, compared with a running tmux.
//!
//! Ignored by default because it needs tmux 3.4 or later:
//! `cargo test -p hand-term --test tmux -- --ignored`. `CASES` sets how many.

mod common;

use std::fmt::Write;
use std::path::PathBuf;
use std::process::Command;

use common::{Rng, Store, screen};
use hand_term::*;

const COLS: usize = 20;
const ROWS: usize = 8;

/// The last three are marked or wide.
const LETTERS: [&str; 16] = ["a", "b", "c", "d", "e", "f", "g", "1", "2", " ", " ", "é", "ü", "e\u{301}", "日", "한"];

struct Tmux(PathBuf);

impl Tmux {
    fn call(&self, args: &[&str]) -> String {
        let out = Command::new("tmux")
            .args(["-u", "-f", "/dev/null", "-S"])
            .arg(self.0.join("socket"))
            .args(args)
            .env("LANG", "C.UTF-8")
            .env_remove("TMUX")
            .output()
            .expect("tmux");
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    }

    /// The screen with colours and attributes, and the cursor.
    fn show(&self, bytes: &[u8]) -> (String, usize, usize) {
        let file = self.0.join("bytes");
        std::fs::write(&file, bytes).unwrap();
        let (file, socket) = (file.display().to_string(), self.0.join("socket").display().to_string());
        let shell = format!("stty raw -echo; cat {file}; tmux -S {socket} wait-for -S done; exec sleep 60");
        self.call(&["respawn-pane", "-k", "-t", "t:0", &shell, ";", "wait-for", "done"]);
        // The signal can overtake the last bytes.
        std::thread::sleep(std::time::Duration::from_millis(15));
        let out = self.call(&[
            "capture-pane",
            "-e",
            "-p",
            "-N",
            "-t",
            "t:0",
            ";",
            "display-message",
            "-p",
            "-t",
            "t:0",
            "#{cursor_x} #{cursor_y}",
        ]);
        let (text, cursor) = out.trim_end_matches('\n').rsplit_once('\n').unwrap();
        let (x, y) = cursor.split_once(' ').unwrap();
        (text.to_string(), x.parse().unwrap(), y.parse().unwrap())
    }
}

impl Drop for Tmux {
    fn drop(&mut self) {
        let _ = Command::new("tmux").arg("-S").arg(self.0.join("socket")).arg("kill-server").output();
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One random piece of output. Left out is what tmux does differently from
/// xterm on purpose; each case is named here.
///
/// `wide` puts in marks and wide characters, and then leaves out inserting,
/// backgrounds and rows that do not wrap, and erases whole rows only: tmux
/// leaves halves of wide characters behind and loses its place for marks.
fn piece(r: &mut Rng, wide: bool, out: &mut String) {
    let letters = if wide { LETTERS.len() } else { LETTERS.len() - 3 };
    let n = r.below(6);
    let (y, x) = (r.below(ROWS + 2), r.below(COLS + 2));
    let what = r.below(34);
    match what {
        15 | 16 if wide => write!(out, "\r\x1b[{}J", 2 * r.below(2)).unwrap(),
        18 | 23 | 24 | 27..=29 if wide => write!(out, "\x1b[{}m", r.below(7)).unwrap(),
        // It scrolls without the background when text wraps.
        0..=3 => {
            out.push_str("\x1b[2G");
            (0..r.below(8)).for_each(|_| out.push_str(LETTERS[r.below(letters)]));
        }
        4..=7 => {
            // It leaves the old character where a wide one did not fit, so clear the way.
            out.push_str(if wide { "\x1b[49m\r\n\x1b[J" } else { "\x1b[49m" });
            // A mark on the last column shows up twice, so none here.
            let letters = |r: &mut Rng| LETTERS[r.below(letters)].trim_end_matches('\u{301}');
            (0..r.below(24)).for_each(|_| out.push_str(letters(r)));
        }
        8 => out.push_str("\r\n"),
        // There, a cursor that waits at the end of a row still waits after moving to another.
        9 => out.push_str("\x1b[4G\n"),
        10 => out.push('\r'),
        // At the first column it goes back to the end of the row above.
        11 => out.push_str("\x1b[4G\u{8}"),
        // No tabs: tmux keeps them as characters of their own.
        12 => out.push_str("\x1b[Z"),
        13 => write!(out, "\x1b[{y};{x}H").unwrap(),
        14 => write!(out, "\x1b[{n}{}", ['A', 'B', 'C', 'D', 'G', 'd'][r.below(6)]).unwrap(),
        15 => write!(out, "\x1b[{}J", r.below(3)).unwrap(),
        // tmux erases nothing from a cursor that waits at the end of a row, so move first.
        16 => write!(out, "\x1b[{}G\x1b[{}K", x.min(COLS - 1), r.below(3)).unwrap(),
        // The standard then moves the cursor to the first column, tmux does not.
        // It also moves lines when the cursor is outside the scroll region.
        17 => {
            let top = 1 + r.below(ROWS - 1);
            let row = if r.below(2) == 0 { 1 } else { top };
            write!(out, "\x1b[?6l\x1b[{top}r\x1b[{}H\x1b[{n}{}\r", row.max(top), ['L', 'M'][r.below(2)]).unwrap();
        }
        // It forgets to clear cells that are inserted right up to the edge.
        // Where it does, the background is not always right.
        18 => match r.below(3) {
            0 => write!(out, "\x1b[49m\x1b[2K\x1b[{}Gab\x1b[2D\x1b[{n}@", x.min(COLS - 7)).unwrap(),
            op => write!(out, "\x1b[{}G\x1b[{n}{}", x.min(COLS - 7), ['P', 'X'][op - 1]).unwrap(),
        },
        19 => write!(out, "\x1b[{n}{}", ['S', 'T'][r.below(2)]).unwrap(),
        // It homes to the first row even in origin mode.
        20 => write!(out, "\x1b[?6l\x1b[{};{}r", r.below(ROWS), 1 + r.below(ROWS)).unwrap(),
        21 => out.push_str("\x1b[?6l\x1b[r"),
        22 => out.push_str(["\x1b[?6h", "\x1b[?6l", "\x1b[?6l"][r.below(3)]),
        // Switched off behind a full row, tmux drops what follows; xterm writes it to the last column.
        23 => out.push_str(["\r\x1b[?7l", "\x1b[?7h", "\x1b[?7h"][r.below(3)]),
        // It overwrites the first character after wrapping, so insert within a row.
        24 => out.push_str("\x1b[4h\x1b[2Gins\x1b[4l"),
        25 => out.push_str(["\x1b[4G\x1bM", "\x1b[4G\x1bD", "\x1bE"][r.below(3)]),
        26 => out.push_str(["\x1b7", "\x1b8"][r.below(2)]),
        27 => write!(
            out,
            "\x1b[{}m",
            [0, 1, 2, 3, 4, 7, 8, 9, 22, 23, 24, 27, 28, 29, 31, 42, 47, 49, 90, 100][r.below(20)]
        )
        .unwrap(),
        28 => write!(out, "\x1b[{};5;{}m", [38, 48][r.below(2)], r.below(256)).unwrap(),
        29 => {
            write!(out, "\x1b[{};2;{};{};{}m", [38, 48][r.below(2)], r.below(256), r.below(256), r.below(256)).unwrap()
        }
        30 => out.push_str(["\x1b(0", "\x1b(B", "\x1b(B"][r.below(3)]),
        // It repeats no further than the end of the row.
        31 => write!(out, "\x1b[5Gq\x1b[{n}b").unwrap(),
        // Both screens share one saved cursor there, and the drawing set stays on.
        // It also restores the cursor when the alternate screen was not on.
        32 => {
            out.push_str("\x1b(B\x1b[m\x1b[?1049h\x1b7");
            if n > 2 {
                out.push_str("\x1b[3;3Halt\x1b[?1049l\x1b[?6l\x1b7");
            }
        }
        _ => write!(out, "\x1b[{n}{}", ['Z', 'E', 'F'][r.below(3)]).unwrap(),
    }
}

fn styles(term: &Terminal) -> Vec<Vec<Style>> {
    let mut row = Row::new();
    (0..ROWS)
        .map(|y| {
            term.row(y, &mut row);
            (0..COLS).map(|x| row.cells().get(x).map_or(Style::PLAIN, |c| c.style())).collect()
        })
        .collect()
}

fn show(s: &[Vec<Style>]) -> String {
    s.iter().map(|r| r.iter().map(|s| format!("{:02x}", s.bits())).collect::<String>() + "\n").collect()
}

#[test]
#[ignore = "needs tmux"]
fn random_output_looks_as_in_tmux() {
    let dir = std::env::temp_dir().join(format!("hand-term-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let tmux = Tmux(dir);
    let (cols, rows) = (COLS.to_string(), ROWS.to_string());
    tmux.call(&[
        "start-server",
        ";",
        "set",
        "-g",
        "status",
        "off",
        ";",
        "set",
        "-g",
        "remain-on-exit",
        "on",
        ";",
        "new-session",
        "-d",
        "-s",
        "t",
        "-x",
        &cols,
        "-y",
        &rows,
        "sleep 60",
    ]);
    let cases = std::env::var("CASES").ok().and_then(|c| c.parse().ok()).unwrap_or(300);
    let first = std::env::var("FIRST").ok().and_then(|c| c.parse().ok()).unwrap_or(0);
    let mut wrong = 0;
    for case in first..first + cases {
        let mut r = Rng(case);
        let mut pieces = Vec::new();
        for _ in 0..10 + r.below(50) {
            let mut p = String::new();
            piece(&mut r, case % 2 == 0, &mut p);
            pieces.push(p);
        }
        let differs = |pieces: &[String]| -> Option<String> {
            let bytes = pieces.concat();
            let (want, x, y) = tmux.show(bytes.as_bytes());
            let mut store = Store::new(COLS, ROWS, 4000);
            let mut term = store.term(COLS, ROWS);
            term.feed(bytes.as_bytes());
            // What tmux shows, with its colours, goes through the same rules.
            let mut store = Store::new(COLS, ROWS, 4000);
            let mut other = store.term(COLS, ROWS);
            // tmux writes line drawing with the second character set.
            other.feed(b"\x1b)0");
            other.feed(want.replace('\n', "\r\n").as_bytes());
            let (got, want) = (screen(&term), screen(&other));
            let c = term.cursor().unwrap();
            if got != want {
                Some(format!("text\n{}\n-- tmux\n{}", got.join("\n"), want.join("\n")))
            } else if (c.col, c.row) != (x.min(COLS - 1), y) {
                Some(format!("cursor {:?}, tmux {:?}", (c.col, c.row), (x, y)))
            } else if styles(&term) != styles(&other) {
                Some(format!(
                    "styles\n{}\n{}\n-- tmux\n{}",
                    got.join("\n"),
                    show(&styles(&term)),
                    show(&styles(&other))
                ))
            } else {
                None
            }
        };
        if differs(&pieces).is_some() {
            // Leave out what does not matter, then show the rest.
            let mut i = 0;
            while i < pieces.len() {
                let p = pieces.remove(i);
                if differs(&pieces).is_none() {
                    pieces.insert(i, p);
                    i += 1;
                }
            }
            if let Some(why) = differs(&pieces) {
                println!("case {case}: {:?}\n{why}\n", pieces.concat());
                wrong += 1;
                if wrong >= 8 {
                    break;
                }
            }
        }
    }
    assert_eq!(wrong, 0, "cases that differ");
}
