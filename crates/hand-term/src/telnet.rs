//! The little that Telnet adds to a plain connection (RFC 854, 855, 857, 858,
//! 1073, 1091): orders between the letters, of which each side says what it
//! can do.
//!
//! [`Telnet`] has no connection of its own. [`Telnet::hear`] takes what the
//! host sent and gives the letters and the answers, [`Telnet::say`] makes keys
//! ready to be sent. Nothing here protects anything: everybody on the way can
//! read and change it all.
//!
//! An order that says nothing new gets no answer, as the RFC wants it, and one
//! that is refused is refused once. So no host can make this side talk for
//! ever.

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const SE: u8 = 240;

const ECHO: u8 = 1;
const GO_AHEAD: u8 = 3;
const TERMINAL: u8 = 24;
const WINDOW: u8 = 31;

/// The longest answer to one byte, and what [`Telnet::resize`] gives at most.
pub const ANSWER_MAX: usize = 32;
/// Of what the host says inside an order, so much is of interest.
const INSIDE: usize = 2;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum At {
    #[default]
    Text,
    /// A zero may follow, which means nothing.
    Return,
    Order,
    /// WILL, WONT, DO or DONT, and now about what.
    About(u8),
    Inside,
    InsideOrder,
}

/// A few bytes to send.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Answer {
    bytes: [u8; ANSWER_MAX],
    len: usize,
}

impl Answer {
    const NONE: Self = Self { bytes: [0; ANSWER_MAX], len: 0 };

    fn of(pieces: &[&[u8]]) -> Self {
        let mut a = Self::NONE;
        for b in pieces.iter().copied().flatten() {
            if let Some(place) = a.bytes.get_mut(a.len) {
                (*place, a.len) = (*b, a.len + 1);
            }
        }
        a
    }
}

impl core::ops::Deref for Answer {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

/// See the [module's](self) description.
#[derive(Clone, Debug)]
pub struct Telnet {
    at: At,
    inside: [u8; INSIDE],
    inside_len: usize,
    /// One bit for each option: what the host does, what this side does, and
    /// what was refused already, for each of the two.
    host: [u32; 8],
    here: [u32; 8],
    no_host: [u32; 8],
    no_here: [u32; 8],
    size: (u16, u16),
}

fn bit(of: u8) -> (usize, u32) {
    (usize::from(of / 32), 1 << (of % 32))
}

fn has(set: &[u32; 8], of: u8) -> bool {
    let (w, b) = bit(of);
    set[w] & b != 0
}

/// Whether that was news.
fn put(set: &mut [u32; 8], of: u8, on: bool) -> bool {
    let (w, b) = bit(of);
    let was = set[w] & b != 0;
    if on {
        set[w] |= b
    } else {
        set[w] &= !b
    }
    was != on
}

impl Telnet {
    /// For a terminal with so many columns and rows.
    #[must_use]
    pub const fn new(size: (u16, u16)) -> Self {
        let none = [0; 8];
        Self {
            at: At::Text,
            inside: [0; INSIDE],
            inside_len: 0,
            host: none,
            here: none,
            no_host: none,
            no_here: none,
            size,
        }
    }

    /// Whether the host shows what is typed. If it does not, this side has to:
    /// see [`echo`].
    #[must_use]
    pub fn host_echoes(&self) -> bool {
        has(&self.host, ECHO)
    }

    /// One byte from the host: a letter of the text, and what is to be sent
    /// back.
    pub fn hear(&mut self, b: u8) -> (Option<u8>, Answer) {
        let none = Answer::NONE;
        let (at, text, answer) = match (self.at, b) {
            (At::Text | At::Return, IAC) => (At::Order, None, none),
            // The end of a line is sent as two: with LF, or with nothing.
            (At::Return, 0) => (At::Text, None, none),
            (At::Text | At::Return, b'\r') => (At::Return, Some(b), none),
            (At::Text | At::Return, _) => (At::Text, Some(b), none),
            (At::Order, IAC) => (At::Text, Some(IAC), none),
            (At::Order, WILL | WONT | DO | DONT) => (At::About(b), None, none),
            (At::Order, SB) => {
                self.inside_len = 0;
                (At::Inside, None, none)
            }
            // All the others were made for printers on a wire.
            (At::Order, _) => (At::Text, None, none),
            (At::About(what), _) => (At::Text, None, self.agree(what, b)),
            (At::Inside, IAC) => (At::InsideOrder, None, none),
            (At::InsideOrder, SE) => (At::Text, None, self.inside_over()),
            (At::Inside | At::InsideOrder, _) => {
                if let Some(place) = self.inside.get_mut(self.inside_len) {
                    *place = b;
                }
                self.inside_len = (self.inside_len + 1).min(INSIDE + 1);
                (At::Inside, None, none)
            }
        };
        self.at = at;
        (text, answer)
    }

    fn agree(&mut self, what: u8, about: u8) -> Answer {
        let on = matches!(what, WILL | DO);
        let (set, refused, can, yes, no) = if matches!(what, WILL | WONT) {
            (&mut self.host, &mut self.no_host, matches!(about, ECHO | GO_AHEAD), DO, DONT)
        } else {
            (&mut self.here, &mut self.no_here, matches!(about, GO_AHEAD | TERMINAL | WINDOW), WILL, WONT)
        };
        if on && !can {
            return if put(refused, about, true) { Answer::of(&[&[IAC, no, about]]) } else { Answer::NONE };
        }
        if !put(set, about, on) {
            return Answer::NONE;
        }
        let said = [IAC, if on { yes } else { no }, about];
        // Whoever wants to know the window wants it now, and after each change.
        let more = if on && about == WINDOW && what == DO { self.window() } else { Answer::NONE };
        Answer::of(&[&said, &more])
    }

    fn inside_over(&mut self) -> Answer {
        // "Send your terminal type": one name, which is the last one too.
        if self.inside_len == 2 && self.inside == [TERMINAL, 1] && has(&self.here, TERMINAL) {
            return Answer::of(&[&[IAC, SB, TERMINAL, 0], crate::TERM.as_bytes(), &[IAC, SE]]);
        }
        Answer::NONE
    }

    fn window(&self) -> Answer {
        let ([a, b], [c, d]) = (self.size.0.to_be_bytes(), self.size.1.to_be_bytes());
        let mut out = Answer::of(&[&[IAC, SB, WINDOW]]);
        for b in [a, b, c, d] {
            let twice: &[u8] = if b == IAC { &[IAC, IAC] } else { &[b] };
            out = Answer::of(&[&out, twice]);
        }
        Answer::of(&[&out, &[IAC, SE]])
    }

    /// The window has another size: what to tell the host, if it wants to know.
    pub fn resize(&mut self, size: (u16, u16)) -> Answer {
        let news = core::mem::replace(&mut self.size, size) != size;
        if news && has(&self.here, WINDOW) { self.window() } else { Answer::NONE }
    }

    /// Makes typed bytes ready to be sent. Returns how many of them `out` had
    /// room for, and how much of it they take.
    pub fn say(typed: &[u8], out: &mut [u8]) -> (usize, usize) {
        let mut n = 0;
        for (i, &b) in typed.iter().enumerate() {
            let as_sent: &[u8] = match b {
                IAC => &[IAC, IAC],
                b'\r' => b"\r\0",
                _ => &[b],
            };
            let Some(place) = out.get_mut(n..n + as_sent.len()) else { return (i, n) };
            place.copy_from_slice(as_sent);
            n += as_sent.len();
        }
        (typed.len(), n)
    }
}

/// What is to be seen of a typed byte where the host shows nothing by itself.
/// Nothing that could give the terminal an order.
#[must_use]
pub fn echo(b: u8) -> &'static [u8] {
    /// All bytes, to lend one of them.
    static ALL: [u8; 256] = {
        let mut all = [0; 256];
        let mut i = 0;
        while i < 256 {
            all[i] = i as u8;
            i += 1;
        }
        all
    };
    match b {
        b'\r' => b"\r\n",
        8 | 0x7f => b"\x08 \x08",
        b' '..=b'~' | 0x80.. => &ALL[usize::from(b)..=usize::from(b)],
        _ => b"",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What is shown of these bytes, and what goes back.
    fn hear(t: &mut Telnet, from: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let (mut text, mut back) = (Vec::new(), Vec::new());
        for b in from {
            let (letter, answer) = t.hear(*b);
            text.extend(letter);
            back.extend_from_slice(&answer);
        }
        (text, back)
    }

    #[test]
    fn a_login_as_a_router_begins_it() {
        let mut t = Telnet::new((40, 21));
        assert!(!t.host_echoes());
        // Terminal type, window, echo, no go-ahead; and the prompt.
        let (text, back) =
            hear(&mut t, b"\xff\xfd\x18\xff\xfd\x1f\xff\xfb\x01\xff\xfb\x03\r\nrouter login: \xff\xfa\x18\x01\xff\xf0");
        assert_eq!(text, b"\r\nrouter login: ");
        let mut want = b"\xff\xfb\x18\xff\xfb\x1f\xff\xfa\x1f\0\x28\0\x15\xff\xf0\xff\xfd\x01\xff\xfd\x03".to_vec();
        want.extend_from_slice(b"\xff\xfa\x18\0xterm-256color\xff\xf0");
        assert_eq!(back, want);
        assert!(t.host_echoes());
        assert_eq!(&*t.resize((80, 28)), b"\xff\xfa\x1f\0\x50\0\x1c\xff\xf0");
        assert_eq!(&*t.resize((80, 28)), b"", "nothing new");
        assert_eq!(&*t.resize((255, 1)), b"\xff\xfa\x1f\0\xff\xff\0\x01\xff\xf0", "255 is sent twice");
    }

    /// Two sides that answer each answer would never stop.
    #[test]
    fn nothing_is_said_twice() {
        let mut t = Telnet::new((40, 21));
        // Encryption, environment, line mode, binary: no.
        for of in [38, 39, 34, 0] {
            assert_eq!(hear(&mut t, &[IAC, DO, of]).1, [IAC, WONT, of]);
            assert_eq!(hear(&mut t, &[IAC, WILL, of]).1, [IAC, DONT, of]);
            for what in [DO, WILL, DONT, WONT] {
                assert_eq!(hear(&mut t, &[IAC, what, of]).1, [], "{what} {of}");
            }
        }
        for _ in 0..3 {
            assert_eq!(hear(&mut t, &[IAC, WILL, ECHO]).1, [IAC, DO, ECHO]);
            assert_eq!(hear(&mut t, &[IAC, WILL, ECHO]).1, []);
            assert_eq!(hear(&mut t, &[IAC, WONT, ECHO]).1, [IAC, DONT, ECHO]);
            assert!(!t.host_echoes());
        }
        // Nobody asked for the type of the terminal before.
        assert_eq!(hear(&mut t, b"\xff\xfa\x18\x01\xff\xf0x"), (b"x".to_vec(), vec![]));
    }

    #[test]
    fn orders_are_no_text_in_any_pieces() {
        let from = b"a\r\0b\r\nc\xff\xffd\xff\xf1e\xff\xfa\x2a long \xff\xff and \r\0 more\xff\xf0f\xff\xf9";
        let mut t = Telnet::new((40, 21));
        assert_eq!(hear(&mut t, from), (b"a\rb\r\nc\xffdef".to_vec(), vec![]));
        for cut in 0..from.len() {
            let mut t = Telnet::new((40, 21));
            let (mut a, b) = (hear(&mut t, &from[..cut]).0, hear(&mut t, &from[cut..]).0);
            a.extend(b);
            assert_eq!(a, b"a\rb\r\nc\xffdef", "{cut}");
        }
    }

    #[test]
    fn keys_are_made_ready() {
        let mut out = [0; 8];
        assert_eq!(Telnet::say(b"ls\r\xff", &mut out), (4, 6));
        assert_eq!(&out[..6], b"ls\r\0\xff\xff");
        // No half of a pair.
        assert_eq!(Telnet::say(b"1234567\rx", &mut out), (7, 7));
        assert_eq!(Telnet::say(b"", &mut out), (0, 0));
        // Every byte comes to the other side as it was.
        let all: Vec<u8> = (0..=255).filter(|b| *b != b'\r').collect();
        let mut out = [0; 600];
        let (took, n) = Telnet::say(&all, &mut out);
        assert_eq!(took, all.len());
        assert_eq!(hear(&mut Telnet::new((1, 1)), &out[..n]), (all, vec![]));
    }

    #[test]
    fn what_is_shown_here_gives_no_orders() {
        for b in 0..=255 {
            let seen = echo(b);
            assert!(!seen.contains(&0x1b) && seen.len() <= 3, "{b}");
        }
        assert_eq!((echo(b'a'), echo(b'\r'), echo(0x1b)), (&b"a"[..], &b"\r\n"[..], &b""[..]));
    }

    /// Whatever comes: no panic, and never much more out than in.
    #[test]
    fn noise_does_no_harm() {
        let mut seed = 1u32;
        let mut t = Telnet::new((40, 21));
        let (mut heard, mut said) = (0, 0);
        for _ in 0..200_000 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            // Mostly bytes that mean something.
            let b = [IAC, WILL, DO, DONT, WONT, SB, SE, (seed >> 8) as u8][(seed >> 24) as usize % 8];
            heard += 1;
            said += t.hear(b).1.len();
        }
        assert!(said < 2 * heard, "{said} of {heard}");
    }
}
