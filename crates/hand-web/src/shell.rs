//! What the terminal reaches in a browser: a few commands on the made-up card.
//! HandOS itself has no such shell yet, and its first line says so.

use hand_fs::host::block_on;
use hand_fs::{DirEntry, OpenMode, Volume};
use hand_sim::card::Card;
use hand_sim::local::Local;

type Slot<'a> = Option<&'a mut Volume<'static, Card>>;

const HELLO: &str = "This little shell exists only on this web\r\n\
page. On a device the terminal connects to\r\nyour computers over SSH.\r\n\
Type \x1b[1mhelp\x1b[0m for the commands.\r\n\r\n";
const HELP: &str = "help          this list\r\n\
ls [FOLDER]   what is on the card\r\n\
cat FILE      shows a text\r\n\
echo WORDS    says them again\r\n\
colours       styles that the terminal has\r\n\
clear         an empty screen\r\n\
exit          ends the connection\r\n";
const PROMPT: &str = "\x1b[1mcard\x1b[0m $ ";
/// Of a file, so many bytes are shown at most.
const MOST: usize = 16 * 1024;
/// Letters in a line, and lines that the arrows bring back.
const LINE: usize = 200;
const PAST: usize = 20;

#[derive(Default)]
pub struct Shell {
    /// `None` after its end.
    out: Option<String>,
    line: String,
    past: Vec<String>,
    /// How many lines back the arrows are.
    back: usize,
    /// The beginning of a letter or of a sequence.
    rest: Vec<u8>,
}

/// Starts one.
#[must_use]
pub fn start(_: (usize, usize)) -> Option<Box<dyn Local>> {
    Some(Box::new(Shell { out: Some([HELLO, PROMPT].concat()), ..Shell::default() }))
}

/// Control characters of a file or a name are not for the terminal.
fn clean(text: &str) -> String {
    text.replace("\r\n", "\n").chars().filter(|c| !c.is_control() || "\n\t".contains(*c)).collect::<String>()
}

fn path(of: &str) -> String {
    let of = of.trim().trim_matches('/');
    format!("/{of}")
}

fn list(card: Slot<'_>, folder: &str) -> Result<String, &'static str> {
    let card = card.ok_or("there is no card")?;
    let mut at = block_on(card.open_dir(&path(folder))).map_err(|_| "there is no such folder")?;
    let (mut all, mut e) = (Vec::new(), DirEntry::new());
    while block_on(card.read_dir(&mut at, &mut e)).unwrap_or(false) {
        let name = clean(e.name());
        all.push(if e.is_dir() {
            format!("\x1b[1m{name}/\x1b[0m\n")
        } else {
            format!("{name}  \x1b[2m{}\x1b[0m\n", e.size())
        });
    }
    all.sort();
    Ok(all.concat())
}

fn show(card: Slot<'_>, file: &str) -> Result<String, &'static str> {
    let card = card.ok_or("there is no card")?;
    let mut f = block_on(card.open(&path(file), OpenMode::Read)).map_err(|_| "there is no such file")?;
    let mut b = vec![0; usize::try_from(f.size()).unwrap_or(MOST).min(MOST)];
    let n = block_on(card.read_exact_or_eof(&mut f, &mut b)).map_err(|_| "the card does not answer")?;
    b.truncate(n);
    if b.contains(&0) {
        return Err("this is not a text");
    }
    let mut text = clean(&String::from_utf8_lossy(&b));
    if !text.ends_with('\n') {
        text.push('\n');
    }
    if f.size() > MOST as u64 {
        text.push_str("\x1b[2m(and more)\x1b[0m\n");
    }
    Ok(text)
}

fn colours() -> String {
    let styles =
        [("1", "bold"), ("2", "faint"), ("3", "italic"), ("4", "underlined"), ("7", "reversed"), ("9", "struck")];
    let mut out: String = styles.iter().map(|(n, name)| format!("\x1b[{n}m{name}\x1b[0m ")).collect();
    out.push_str("\nColours, as black and white shows them:\n");
    for first in [40, 100] {
        (first..first + 8).for_each(|c| out.push_str(&format!("\x1b[{c}m {c:3} \x1b[0m")));
        out.push('\n');
    }
    out
}

impl Shell {
    fn say(&mut self, s: &str) {
        if let Some(out) = &mut self.out {
            out.push_str(&s.replace('\n', "\r\n"));
        }
    }

    /// Another line in place of what is typed.
    fn put(&mut self, line: String) {
        self.line = line;
        let shown = format!("\r\x1b[K{PROMPT}{}", self.line);
        self.say(&shown);
    }

    fn run(&mut self, line: &str, card: Slot<'_>) {
        let (word, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let done = match word {
            "" => Ok(String::new()),
            "help" => Ok(HELP.replace("\r\n", "\n")),
            "ls" => list(card, rest),
            "cat" => show(card, rest),
            "echo" => Ok(format!("{}\n", rest.trim())),
            "colours" | "colors" => Ok(colours()),
            "clear" => Ok("\x1b[H\x1b[2J".into()),
            "exit" => return self.out = None,
            _ => Err("there is no such command, see help"),
        };
        match done {
            Ok(s) => self.say(&s),
            Err(e) => self.say(&format!("{}: {e}\n", clean(word))),
        }
    }

    fn arrow(&mut self, up: bool) {
        self.back = if up { (self.back + 1).min(self.past.len()) } else { self.back.saturating_sub(1) };
        let line = self.back.checked_sub(1).map(|b| self.past[self.past.len() - 1 - b].clone());
        self.put(line.unwrap_or_default());
    }

    fn letter(&mut self, c: char, card: Slot<'_>) {
        match c {
            '\r' | '\n' => {
                self.say("\n");
                let line = std::mem::take(&mut self.line);
                self.back = 0;
                if !line.trim().is_empty() && self.past.last() != Some(&line) {
                    self.past.push(line.clone());
                    let over = self.past.len().saturating_sub(PAST);
                    self.past.drain(..over);
                }
                self.run(&line, card);
                self.say(PROMPT);
            }
            '\x7f' | '\x08' => {
                if self.line.pop().is_some() {
                    self.put(self.line.clone());
                }
            }
            // Ctrl-C, Ctrl-L and Ctrl-U; Ctrl-D ends it.
            '\x03' => {
                self.line.clear();
                self.say("^C\n");
                self.say(PROMPT);
            }
            '\x0c' => {
                self.say("\x1b[H\x1b[2J");
                self.put(self.line.clone());
            }
            '\x15' => self.put(String::new()),
            '\x04' if self.line.is_empty() => self.out = None,
            c if !c.is_control() && self.line.chars().count() < LINE => {
                self.line.push(c);
                self.say(c.encode_utf8(&mut [0; 4]));
            }
            _ => {}
        }
    }
}

impl Local for Shell {
    fn read(&mut self) -> Option<Vec<u8>> {
        Some(std::mem::take(self.out.as_mut()?).into_bytes())
    }

    fn write(&mut self, bytes: &[u8], mut card: Slot<'_>) {
        self.rest.extend(bytes);
        while !self.rest.is_empty() {
            if self.rest[0] == 0x1b {
                // Only the arrows are known; ESC [ A or, in another mode, ESC O A.
                let end = self.rest.iter().skip(2).position(|b| (0x40..0x7f).contains(b));
                match (self.rest.get(1), end) {
                    (Some(b'[' | b'O'), Some(i)) => {
                        let last = self.rest[2 + i];
                        self.rest.drain(..3 + i);
                        if let b'A' | b'B' = last {
                            self.arrow(last == b'A');
                        }
                        continue;
                    }
                    (Some(b'[' | b'O'), None) if self.rest.len() < 16 => return,
                    _ => _ = self.rest.remove(0),
                }
                continue;
            }
            let n = match self.rest[0] {
                0..0x80 => 1,
                0xc0..0xe0 => 2,
                0xe0..0xf0 => 3,
                0xf0..0xf8 => 4,
                _ => 1,
            };
            if self.rest.len() < n {
                return;
            }
            let one: Vec<u8> = self.rest.drain(..n).collect();
            if let Some(c) = std::str::from_utf8(&one).ok().and_then(|s| s.chars().next()) {
                self.letter(c, card.as_deref_mut());
            }
        }
    }

    fn resize(&mut self, _: (usize, usize)) {}
}
