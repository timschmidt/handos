//! What the screen reader says of a terminal, which is the real one here.

use hand_apps::Narrator;
use hand_apps::services::{Console, Link};
use hand_apps::strings::EN;
use hand_system::remote::{Paper, Remote};
use hand_ui::{Canvas, Panel, Surface, Told, WORDS};

struct Listener<'m> {
    r: Remote<'m>,
    n: Box<Narrator>,
    now: u64,
}

impl<'m> Listener<'m> {
    fn new(paper: &'m mut Paper) -> Self {
        let mut r = Remote::new(paper);
        r.set_link(Link::Open);
        Self { r, n: Box::new(Narrator::new()), now: 1000 }
    }

    /// A pause is written as " | ".
    fn hear(&mut self, asked: Option<bool>) -> String {
        let mut frame = [0; WORDS];
        let mut panel = Panel(&mut frame);
        let mut heard = self.n.listen(&mut panel, self.now);
        if let Some(letters) = asked {
            heard.tell(Told::Speak { letters, secrets: true });
        }
        heard.tell(Told::Layer(1));
        let mut c = Canvas::new(&mut heard);
        self.r.draw_console(&mut c, 30);
        self.now += 1000;
        self.n.say(self.now, &EN).unwrap_or("").replace('\n', " | ")
    }

    fn feed(&mut self, s: &str) -> String {
        self.r.feed(s.as_bytes());
        self.hear(None)
    }
}

#[test]
fn slow_output_is_said_line_by_line() {
    let mut paper = Paper::new();
    let mut l = Listener::new(&mut paper);
    assert_eq!(l.feed("Welcome\r\nattic $ "), "Welcome | attic $");
    // What is typed comes back letter by letter.
    assert_eq!(l.feed("l"), "l");
    assert_eq!(l.feed("s"), "s");
    assert_eq!(l.feed("\x08 \x08"), "s", "deleted");
    assert_eq!(l.feed("s\r\n"), "s");
    assert_eq!(l.feed("one\r\n"), "one");
    assert_eq!(l.feed("two\r\nthree\r\nattic $ "), "two | three | attic $");
    assert_eq!(l.hear(None), "");
    // A line that is written over is another one.
    l.feed("get\r\n10 % done");
    assert_eq!(l.feed("\r20 % done"), "20 % done");
}

/// The rows wander up from now on, so none stays where it was.
#[test]
fn lines_that_scroll_are_said_once() {
    let mut paper = Paper::new();
    let mut l = Listener::new(&mut paper);
    for i in 0..60 {
        assert_eq!(l.feed(&format!("line {i}\r\n")), format!("line {i}"));
    }
    // Faster than anybody listens: how much it was, and the last one.
    let many: String = (0..300).map(|i| format!("row {i}\r\n")).collect();
    assert_eq!(l.feed(&(many + "attic $ ")), "301 lines | attic $");
    // What has gone by is no news, neither there nor on the way back.
    l.r.scroll_console(30);
    assert_eq!(l.hear(None), "");
    assert!(l.hear(Some(false)).contains("row 260 | row 261"));
    l.r.scroll_console(-30);
    assert!(["", "attic $"].contains(&&*l.hear(None)));
}

#[test]
fn the_line_of_the_cursor_is_said_on_request() {
    let mut paper = Paper::new();
    let mut l = Listener::new(&mut paper);
    l.feed("a\r\nb\r\n$ cat Notes");
    assert_eq!(l.hear(Some(false)), "$ cat Notes");
    assert_eq!(l.hear(Some(true)), "$ | space | c | a | t | space | capital N | o | t | e | s");
    assert_eq!(l.hear(None), "");
    l.feed("\r\n");
    assert_eq!(l.hear(Some(false)), "empty line");
}

/// An editor over there moves its cursor, and writes all over the screen.
#[test]
fn a_program_that_fills_the_screen_says_the_line_of_its_cursor() {
    let mut paper = Paper::new();
    let mut l = Listener::new(&mut paper);
    l.feed("$ vi list");
    let first = l.feed("\x1b[?1049h\x1b[2J\x1b[Hbread\r\nmilk\r\n\r\n~\r\n~\x1b[21;1H3 lines\x1b[1;1H");
    assert_eq!(first, "bread");
    assert_eq!(l.feed("\x1b[2;1H"), "milk");
    assert_eq!(l.feed("\x1b[3;1H"), "empty line");
    assert_eq!(l.feed("\x1b7\x1b[21;1H4 lines\x1b8"), "", "elsewhere");
    assert_eq!(l.feed("\x1b[?1049l"), "$ vi list");
}

/// All that a terminal can hold at once: the line with the cursor is there.
#[test]
fn a_full_screen_still_has_the_line_of_the_cursor() {
    let mut paper = Paper::new();
    let mut l = Listener::new(&mut paper);
    l.r.set_wide(true);
    for i in 0..40 {
        l.r.feed(format!("{i:02}{}", "x".repeat(78)).as_bytes());
    }
    l.r.feed(b"\r\n$ here");
    l.hear(None);
    assert_eq!(l.hear(Some(false)), "$ here");
    assert_eq!(l.feed("\r\nnext"), "next");
}
