//! One serial port for a console and the sync.
//!
//! The console is lines of text, a session is frames of bytes. Both sides say
//! where one ends and the other begins with a [`word`]: 20 bytes, of which the
//! first and the last are in no text, with a number that the computer makes up
//! for each session.
//!
//! ```text
//! computer  Asks  ........ Asks ...... frames ............ End
//! device    text, Ready .. Ready ............ frames, End, text
//! ```
//!
//! The computer repeats `Asks` until it hears `Ready` with its number, and
//! passes over everything else until then. The device is silent from `Ready` to
//! `End`, but for the frames.
//!
//! [`Gate`] is the device's side of that. It takes each byte that comes in and
//! says what it means, so that no byte of a session is ever taken for a
//! command, and no command begins a session:
//!
//! - A line for the console is one of printable ASCII. After any other byte
//!   everything is thrown away until nothing has come for [`QUIET`]: it may be
//!   what is left of a session, and there can be a line of text in it.
//! - A session begins with the first byte of a frame that follows `Asks`. An
//!   `Asks` that nobody goes on after opens nothing, and is over after
//!   [`BEGIN`].
//! - After a session everything is thrown away until nothing has come for
//!   [`QUIET`]: the rest of a frame, or a program that goes on sending.
//! - `Asks` in the middle of a session means that the computer's program has
//!   begun anew, perhaps because it had crashed. The old session is over.

use crate::link::MARK;

/// The length of a [`word`].
pub const LEN: usize = 20;
/// So long may the first frame take after `Ready`, ms.
pub const BEGIN: u64 = 5_000;
/// The port goes back to the console when nothing has come for so long, ms.
pub const QUIET: u64 = 300;
/// The longest command.
pub const LINE: usize = 128;

/// Neither is ever part of UTF-8, and no frame begins with them.
const FIRST: u8 = 0xfe;
const LAST: u8 = 0xfd;
const NAME: &[u8; 10] = b"\xfeHandSync ";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Word {
    /// The computer wants a session.
    Asks = b'?',
    /// The device waits for its first frame.
    Ready = b'!',
    /// The device has no sync now.
    No = b'-',
    /// That was all, from either side.
    End = b'.',
}

/// Hexadecimal digits.
pub type Number = [u8; 8];

/// What a computer calls its session, from any random bytes.
#[must_use]
pub fn number(random: [u8; 4]) -> Number {
    let x = u32::from_le_bytes(random);
    core::array::from_fn(|i| b"0123456789abcdef"[(x >> (4 * i) & 15) as usize])
}

#[must_use]
pub fn word(what: Word, number: &Number) -> [u8; LEN] {
    let mut b = [LAST; LEN];
    b[..10].copy_from_slice(NAME);
    b[10] = what as u8;
    b[11..19].copy_from_slice(number);
    b
}

/// Hears the words in whatever comes.
#[derive(Clone, Debug, Default)]
pub struct Ear {
    got: [u8; LEN],
    len: usize,
}

impl Ear {
    pub fn hear(&mut self, b: u8) -> Option<(Word, Number)> {
        let fits = match self.len {
            i @ 0..10 => b == NAME[i],
            10 => word_of(b).is_some(),
            11..19 => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
            _ => b == LAST,
        };
        if !fits {
            // The first byte stands nowhere else in a word.
            self.len = 0;
            if b != FIRST {
                return None;
            }
        }
        self.got[self.len] = b;
        self.len += 1;
        if self.len < LEN {
            return None;
        }
        self.len = 0;
        let mut number = [0; 8];
        number.copy_from_slice(&self.got[11..19]);
        word_of(self.got[10]).map(|w| (w, number))
    }
}

fn word_of(b: u8) -> Option<Word> {
    [Word::Asks, Word::Ready, Word::No, Word::End].into_iter().find(|w| *w as u8 == b)
}

/// What a byte means to the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    Nothing,
    /// A command is complete: [`Gate::line`].
    Line,
    /// Answer [`Word::Ready`], or [`Word::No`] and call [`Gate::refuse`]. If
    /// there is a session it is over.
    Asks(Number),
    /// A session begins, and this byte is its first one. All that comes from
    /// here on is for the session, until something else than `Nothing` is
    /// heard, or [`Gate::close`] is called.
    Begins(Number),
    /// The computer has ended the session, or has not begun it in time: say
    /// [`Word::End`].
    Ends,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Text,
    /// The console has the port, but what comes is not for it until then.
    Rubbish(u64),
    /// `Ready` was said. Until then.
    Ready(Number, u64),
    Open,
    /// Thrown away until then.
    Closing(u64),
}

/// The device's side: see [the module](self). Times are milliseconds of a clock
/// that never goes back.
#[derive(Clone, Debug)]
pub struct Gate {
    state: State,
    ear: Ear,
    line: [u8; LINE],
    len: usize,
    /// The line is too long.
    bad: bool,
    /// The line is complete, and was not begun anew.
    done: bool,
}

impl Default for Gate {
    fn default() -> Self {
        Self::new()
    }
}

impl Gate {
    #[must_use]
    pub const fn new() -> Self {
        let ear = Ear { got: [0; LEN], len: 0 };
        Gate { state: State::Text, ear, line: [0; LINE], len: 0, bad: false, done: false }
    }

    pub fn hear(&mut self, b: u8, now: u64) -> Heard {
        match self.ear.hear(b) {
            Some((Word::Asks, number)) => {
                self.state = State::Ready(number, now + BEGIN);
                return Heard::Asks(number);
            }
            Some((Word::End, _)) if self.state == State::Open => {
                self.close(now);
                return Heard::Ends;
            }
            _ => {}
        }
        match self.state {
            State::Text => self.text(b, now),
            State::Rubbish(_) => {
                self.state = State::Rubbish(now + QUIET);
                Heard::Nothing
            }
            // Nobody has called `tick`, as something has come all the time.
            State::Ready(_, until) if now >= until => {
                self.close(now);
                Heard::Ends
            }
            State::Ready(number, _) if b == MARK => {
                self.state = State::Open;
                Heard::Begins(number)
            }
            State::Ready(..) | State::Open => Heard::Nothing,
            State::Closing(_) => {
                self.state = State::Closing(now + QUIET);
                Heard::Nothing
            }
        }
    }

    fn text(&mut self, b: u8, now: u64) -> Heard {
        if core::mem::take(&mut self.done) {
            self.forget_line();
        }
        match b {
            b'\n' | b'\r' if self.len > 0 && !self.bad => {
                self.done = true;
                return Heard::Line;
            }
            b'\n' | b'\r' => self.forget_line(),
            b' '..=b'~' | b'\t' if self.len < LINE => {
                self.line[self.len] = b;
                self.len += 1;
            }
            // Not the first part of it: that could be another command.
            b' '..=b'~' | b'\t' => self.bad = true,
            _ => {
                self.forget_line();
                self.state = State::Rubbish(now + QUIET);
            }
        }
        Heard::Nothing
    }

    fn forget_line(&mut self) {
        (self.len, self.bad, self.done) = (0, false, false);
    }

    /// The command after [`Heard::Line`], until the next byte.
    #[must_use]
    pub fn line(&self) -> &str {
        core::str::from_utf8(&self.line[..self.len]).unwrap_or("")
    }

    /// The device has said that it has no sync.
    pub fn refuse(&mut self, now: u64) {
        self.close(now);
    }

    /// The session is over for the device.
    pub fn close(&mut self, now: u64) {
        self.forget_line();
        self.state = State::Closing(now + QUIET);
    }

    /// Whether the port belongs to the console, so that text may go out.
    #[must_use]
    pub fn is_text(&self) -> bool {
        matches!(self.state, State::Text | State::Rubbish(_))
    }

    /// When to call [`Gate::tick`], unless something comes before.
    #[must_use]
    pub fn due(&self) -> Option<u64> {
        match self.state {
            State::Ready(_, until) | State::Closing(until) | State::Rubbish(until) => Some(until),
            State::Text | State::Open => None,
        }
    }

    /// True if nobody went on after `Ready`: say `End`. The port is with the
    /// console again as soon as [`Gate::is_text`] says so.
    pub fn tick(&mut self, now: u64) -> bool {
        match self.state {
            State::Ready(_, until) if now >= until => {
                self.close(now);
                true
            }
            State::Closing(until) | State::Rubbish(until) if now >= until => {
                self.state = State::Text;
                false
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flash::Random;

    const ONE: Number = *b"0123abcd";
    const TWO: Number = *b"99999999";

    /// A gate, and what it has made of what it was given.
    #[derive(Default)]
    struct Desk {
        gate: Gate,
        now: u64,
        lines: Vec<String>,
        asked: Vec<Number>,
        /// What each session was given.
        sessions: Vec<Vec<u8>>,
        ends: usize,
    }

    impl Desk {
        fn give(&mut self, bytes: &[u8]) {
            for b in bytes {
                let was_open = self.gate.state == State::Open;
                match self.gate.hear(*b, self.now) {
                    Heard::Nothing if was_open => self.sessions.last_mut().unwrap().push(*b),
                    Heard::Nothing => {}
                    Heard::Line => self.lines.push(self.gate.line().into()),
                    Heard::Asks(n) => self.asked.push(n),
                    Heard::Begins(_) => self.sessions.push(vec![*b]),
                    Heard::Ends => self.ends += 1,
                }
            }
        }

        fn wait(&mut self, ms: u64) -> bool {
            let mut unused = false;
            for _ in 0..ms {
                self.now += 1;
                if self.gate.due().is_some_and(|d| self.now >= d) {
                    unused |= self.gate.tick(self.now);
                }
            }
            unused
        }
    }

    fn frame(x: &mut Random, len: usize) -> Vec<u8> {
        let mut f = vec![MARK, 6, len as u8, (len >> 8) as u8, 0];
        f.extend((0..len).map(|_| x.next() as u8));
        f
    }

    #[test]
    fn a_session_between_two_commands() {
        let mut d = Desk::default();
        d.give(b"state\r\n\nkey a b\nsta");
        d.give(&word(Word::Asks, &ONE));
        assert_eq!((&d.lines[..], &d.asked[..]), (&["state".into(), "key a b".to_string()][..], &[ONE][..]));
        assert!(!d.gate.is_text());
        // Not a frame, so nothing begins; and no command either.
        d.give(b"\nstart all\n");
        assert!(d.sessions.is_empty());
        let f = frame(&mut Random(1), 300);
        d.give(&f);
        d.give(b"\ninstall\n");
        d.give(&word(Word::End, &ONE));
        assert_eq!((d.sessions.len(), d.ends, d.lines.len()), (1, 1, 2));
        assert!(d.sessions[0].starts_with(&f));
        // Too soon, then again.
        d.give(b"boot\n");
        assert!(!d.wait(QUIET - 1) && !d.gate.is_text());
        d.give(b"boot\n");
        assert!(!d.wait(QUIET - 1) && !d.gate.is_text());
        assert!(!d.wait(1) && d.gate.is_text());
        d.give(b"boot\n");
        assert_eq!(d.lines.last().unwrap(), "boot");
        assert_eq!(d.lines.len(), 3);
    }

    #[test]
    fn nobody_goes_on() {
        let mut d = Desk::default();
        d.give(&word(Word::Asks, &ONE));
        assert!(!d.wait(BEGIN - 1));
        // Another program: it has all the time again.
        d.give(&word(Word::Asks, &TWO));
        assert!(!d.wait(BEGIN - 1) && d.wait(1) && !d.gate.is_text());
        assert!(!d.wait(QUIET) && d.gate.is_text());
        // Or something comes all the time, and it is no frame.
        d.give(&word(Word::Asks, &ONE));
        for _ in 0..BEGIN {
            d.give(b"\n");
            d.now += 1;
        }
        assert_eq!(d.ends, 0);
        d.give(b"\n");
        assert_eq!(core::mem::take(&mut d.ends), 1);
        d.wait(QUIET);
        d.asked.pop();
        // A frame by itself opens nothing.
        d.give(&frame(&mut Random(2), 40));
        assert_eq!((d.sessions.len(), d.asked.len()), (0, 2));
        // Nor does what a device says, or an end without a beginning.
        for w in [Word::Ready, Word::No, Word::End] {
            d.give(&word(w, &ONE));
        }
        assert!(d.gate.is_text() && d.lines.is_empty() && d.ends == 0);
        // Refused: back to the console after the usual time.
        d.give(&word(Word::Asks, &ONE));
        d.gate.refuse(d.now);
        d.wait(QUIET);
        assert!(d.gate.is_text());
    }

    /// The program had crashed in the middle of a frame.
    #[test]
    fn a_new_program_ends_the_old_session() {
        let mut d = Desk::default();
        d.give(&word(Word::Asks, &ONE));
        d.give(&frame(&mut Random(3), 90)[..50]);
        d.give(&word(Word::Asks, &TWO));
        d.give(&frame(&mut Random(4), 20));
        assert_eq!((d.asked.len(), d.sessions.len()), (2, 2));
        assert_eq!(d.sessions[1].len(), 25);
        // The same while the end of an old one is being thrown away.
        d.gate.close(d.now);
        d.give(b"x");
        d.give(&word(Word::Asks, &ONE));
        assert_eq!(d.asked.len(), 3);
    }

    #[test]
    fn only_whole_lines_of_text() {
        let mut d = Desk::default();
        for bad in
            [&b"\x01state\nstate\n"[..], b"state\x80\nstate\n", b"sta\0te\nstate\n", b"caf\xc3\xa9\n", b"\xf5\nstate\n"]
        {
            d.give(bad);
            assert!(!d.wait(QUIET - 1));
            d.give(b"state\n");
            // The console may speak all the same.
            assert!(d.gate.is_text() && !d.wait(QUIET));
        }
        d.give(&[b'x'; LINE + 1]);
        d.give(b"\n");
        assert!(d.lines.is_empty());
        d.give(&[b'x'; LINE]);
        d.give(b"\njoin a b|c\td\n");
        assert_eq!((d.lines.len(), d.lines[0].len(), &d.lines[1][..]), (2, LINE, "join a b|c\td"));
    }

    /// Commands, sessions and rubbish, cut and damaged: each command that comes
    /// out is one that was typed, no session begins without its word, and in the
    /// end the console always works.
    #[test]
    fn mixed_cut_and_damaged() {
        let mut x = Random(77);
        let (mut commands, mut sessions, mut chance) = (0, 0, 0);
        for round in 0..3000 {
            let mut d = Desk::default();
            let mut typed: Vec<String> = Vec::new();
            let mut asked = 0;
            for i in 0..x.next() % 12 {
                let mut piece = match x.next() % 6 {
                    0 | 1 => {
                        typed.push(format!("cmd {round} {i}"));
                        format!("{}\n", typed.last().unwrap()).into_bytes()
                    }
                    2 | 3 => {
                        asked += 1;
                        word(Word::Asks, &number((x.next() as u32).to_le_bytes())).to_vec()
                    }
                    4 => word(Word::End, &ONE).to_vec(),
                    _ => {
                        let len = x.next() as usize % 400;
                        frame(&mut x, len)
                    }
                };
                match x.next() % 6 {
                    0 => piece.truncate(x.next() as usize % piece.len()),
                    1 => {
                        // A command that differs by one letter is another one.
                        let at = x.next() as usize % piece.len();
                        piece[at] ^= 0x80 | x.next() as u8;
                    }
                    2 => _ = piece.drain(..x.next() as usize % piece.len()),
                    _ => {}
                }
                d.give(&piece);
                if x.next().is_multiple_of(4) {
                    d.wait(x.next() % 400);
                }
            }
            // What is cut at its beginning or its end can be typed that way.
            let is_typed = |l: &String| {
                let bits: Vec<&str> = l.split("cmd").collect();
                bits.iter().all(|b| b.len() < 14 && b.bytes().all(|c| c.is_ascii_digit() || b"cmd ".contains(&c)))
            };
            // The end of a frame may begin with a few letters and a new line.
            let (own, other): (Vec<_>, Vec<_>) = d.lines.iter().partition(|l| is_typed(l));
            assert!(other.iter().all(|l| l.len() < 5), "{other:?} of {typed:?}");
            (commands, chance) = (commands + own.len(), chance + other.len());
            assert!(d.asked.len() <= asked && d.sessions.len() <= d.asked.len());
            sessions += d.sessions.len();
            d.wait(BEGIN + QUIET);
            if d.gate.state == State::Open {
                d.gate.close(d.now);
                d.wait(QUIET);
            }
            assert!(d.gate.is_text());
            d.give(b"\nstate\n");
            assert_eq!(d.lines.last().unwrap(), "state");
        }
        assert!(commands > 500 && sessions > 300 && chance < 5, "{commands} {sessions} {chance}");
    }

    /// Words are heard wherever they stand, and only whole.
    #[test]
    fn words_in_noise() {
        let mut x = Random(5);
        for _ in 0..2000 {
            let n = number((x.next() as u32).to_le_bytes());
            let w = word(Word::Ready, &n);
            assert!(!w.contains(&MARK));
            let mut ear = Ear::default();
            let before = x.next() as usize % LEN;
            let mut all: Vec<u8> = (0..x.next() % 40).map(|_| x.next() as u8).collect();
            // Also right after the beginning of another one.
            all.extend(&w[..before]);
            all.extend(w);
            let heard: Vec<_> = all.iter().filter_map(|b| ear.hear(*b)).collect();
            assert_eq!(heard, [(Word::Ready, n)]);
            let at = x.next() as usize % LEN;
            let mut bad = w;
            bad[at] ^= 1 << (x.next() % 8);
            assert!(!bad.iter().filter_map(|b| ear.hear(*b)).any(|h| h == (Word::Ready, n)));
        }
    }
}
