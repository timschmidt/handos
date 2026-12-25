//! The terminal on `hand-term`, and the hosts to use it on.
//!
//! [`Remote`] belongs to the screens and knows no network. Whoever carries
//! the bytes, SSH or a cable, takes a [`Wish`] from [`Remote::take_wish`] and
//! tells with [`Remote::set_link`] how it goes. While the link is open it
//! passes what arrives to [`Remote::feed`] and sends what is in
//! [`Remote::outgoing`].

use hand_apps::services::{Console, Host, HostState, Link};
use hand_term::{
    Cell, CursorLook, F4X8, F6X12, Key as TermKey, Look, Marked, Memory, Mods, Rows, Surface, Terminal, cells_for,
};
use hand_ui::{Canvas, Key, Str};

/// Upright, 6 by 12 pixels each.
pub const UPRIGHT: (usize, usize) = (40, 21);
/// On its side, 4 by 8 pixels each.
pub const WIDE: (usize, usize) = (80, 28);
pub const HOSTS: usize = 16;
/// Characters of a changed key that must be typed.
const PROOF: usize = 6;
/// Bytes that wait to be sent; the largest paste.
const OUT: usize = 4096;
/// Scrollback: some 4000 lines of ordinary text.
const HISTORY: usize = 128 << 10;

/// What the terminal works in, 147 KB. For PSRAM.
pub struct Paper {
    cells: [Cell; cells_for(WIDE.0, WIDE.1)],
    marks: [Marked; 64],
    history: [u8; HISTORY],
}

impl Default for Paper {
    fn default() -> Self {
        Self::new()
    }
}

impl Paper {
    #[must_use]
    pub const fn new() -> Self {
        Self { cells: [Cell::BLANK; cells_for(WIDE.0, WIDE.1)], marks: [Marked::FREE; 64], history: [0; HISTORY] }
    }
}

/// Something for the carrier to do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wish {
    /// Leave whatever there is and go to this host. The size is in
    /// [`Console::console_size`].
    Open(usize),
    /// [`Link::NewKey`] was compared and is right.
    Trust,
    /// The key of [`Link::ChangedKey`] was typed off the screen.
    Replace,
    /// The answer to [`Link::Password`] or [`Link::Question`].
    Answer(Str<64>),
    /// Columns and rows are others now.
    Resize(usize, usize),
    Close,
}

struct Ink<'a, 'b>(&'a mut Canvas<'b>);

impl Surface for Ink<'_, '_> {
    fn cell(&mut self, x: i32, y: i32, width: usize, rows: &[u8]) {
        let mask = u32::MAX << (32 - width.clamp(1, 8));
        for (y, row) in (y..).zip(rows) {
            self.0.bits(x, y, mask, u32::from(*row) << 24);
        }
    }
}

/// See the [module's](self) description.
pub struct Remote<'m> {
    term: Terminal<'m>,
    hosts: [Option<Host>; HOSTS],
    /// The one that the link is or was with.
    host: usize,
    link: Link,
    wide: bool,
    out: [u8; OUT],
    waiting: usize,
    wish: Option<Wish>,
    /// The size to tell after the present wish.
    resized: bool,
}

impl<'m> Remote<'m> {
    #[must_use]
    pub fn new(paper: &'m mut Paper) -> Self {
        let memory = Memory { cells: &mut paper.cells, marks: &mut paper.marks, history: &mut paper.history };
        let Ok(term) = Terminal::new(memory, UPRIGHT.0, UPRIGHT.1) else { unreachable!("the cells are for more") };
        Self {
            term,
            hosts: [None; HOSTS],
            host: 0,
            link: Link::Closed(Str::new()),
            wide: false,
            out: [0; OUT],
            waiting: 0,
            wish: None,
            resized: false,
        }
    }

    /// The hosts in the order of the list; those after [`HOSTS`] are left out.
    pub fn set_hosts(&mut self, all: impl IntoIterator<Item = Host>) {
        self.hosts = [None; HOSTS];
        self.hosts.iter_mut().zip(all).for_each(|(to, h)| *to = Some(h));
    }

    pub fn take_wish(&mut self) -> Option<Wish> {
        let (columns, rows) = self.console_size();
        self.wish.take().or_else(|| core::mem::take(&mut self.resized).then_some(Wish::Resize(columns, rows)))
    }

    /// How the connection goes. The screens should hear of it.
    pub fn set_link(&mut self, link: Link) {
        self.link = link;
    }

    /// Takes in what the host sent, in pieces of any size. True if there is
    /// something else to see.
    pub fn feed(&mut self, bytes: &[u8]) -> bool {
        // The answers to a piece of this size fit in the terminal's buffer
        // unless a host asks without end.
        for piece in bytes.chunks(256) {
            self.term.feed(piece);
            let n = self.term.replies().len();
            // All or nothing, as in `send`.
            if let Some(to) = self.out.get_mut(self.waiting..self.waiting + n) {
                to.copy_from_slice(self.term.replies());
                self.waiting += n;
            }
            self.term.clear_replies();
        }
        // A program in the middle of a new picture says so.
        !self.term.in_update() && !self.term.take_damage().is_empty()
    }

    /// What was typed.
    #[must_use]
    pub fn outgoing(&self) -> &[u8] {
        &self.out[..self.waiting]
    }

    /// The first `n` bytes of [`outgoing`](Self::outgoing) are on their way.
    pub fn sent(&mut self, n: usize) {
        let n = n.min(self.waiting);
        self.out.copy_within(n..self.waiting, 0);
        self.waiting -= n;
    }

    /// Row `y` of the view as text.
    #[must_use]
    pub fn row_text(&self, y: usize) -> Str<320> {
        let mut row = hand_term::Row::default();
        self.term.row(y, &mut row);
        let mut s = Str::new();
        row.cells().iter().filter(|c| !c.is_spacer()).for_each(|c| s.push(c.ch()));
        s
    }

    fn press(&mut self, key: TermKey, mods: Mods) {
        let bytes = self.term.key(key, mods);
        let bytes = bytes.as_slice();
        // All or nothing: half a sequence would be another key.
        if let Some(to) = self.out.get_mut(self.waiting..self.waiting + bytes.len()) {
            to.copy_from_slice(bytes);
            self.waiting += bytes.len();
        }
    }
}

impl Console for Remote<'_> {
    fn host(&self, i: usize) -> Option<Host> {
        let mut h = (*self.hosts.get(i)?)?;
        if i == self.host && self.link == Link::Open {
            h.state = HostState::Connected;
        }
        Some(h)
    }
    fn connect(&mut self, i: usize) {
        if self.hosts.get(i).is_some_and(Option::is_some) {
            // Nothing of the last host stays, not even what was typed there.
            self.term.feed(b"\x1bc");
            self.term.clear_history();
            self.term.clear_replies();
            (self.host, self.waiting, self.link) = (i, 0, Link::Connecting);
            (self.wish, self.resized) = (Some(Wish::Open(i)), false);
        }
    }
    fn link(&self) -> Link {
        self.link
    }
    fn trust_key(&mut self) {
        if matches!(self.link, Link::NewKey { .. }) {
            (self.wish, self.link) = (Some(Wish::Trust), Link::Connecting);
        }
    }
    fn replace_key(&mut self, typed: &str) -> bool {
        let Link::ChangedKey { print, .. } = &self.link else { return false };
        let end = print.len().checked_sub(PROOF).and_then(|n| print.get(n..));
        let same = end == Some(typed.trim());
        if same {
            (self.wish, self.link) = (Some(Wish::Replace), Link::Connecting);
        }
        same
    }
    fn answer_host(&mut self, answer: &str) {
        if matches!(self.link, Link::Password | Link::Question { .. }) {
            (self.wish, self.link) = (Some(Wish::Answer(answer.into())), Link::Connecting);
        }
    }
    fn disconnect(&mut self) {
        (self.wish, self.link) = (Some(Wish::Close), Link::Closed(Str::new()));
    }
    fn name(&self) -> Str<32> {
        let title = self.term.title();
        // Before the shell is open, a title could only be a trick.
        if title.is_empty() || self.link != Link::Open {
            return self.hosts[self.host].map_or(Str::new(), |h| h.name.as_str().into());
        }
        title.into()
    }
    fn set_wide(&mut self, wide: bool) {
        if wide != self.wide {
            self.wide = wide;
            let (columns, rows) = self.console_size();
            // Both sizes fit the memory.
            self.resized = self.term.resize(columns, rows).is_ok();
        }
    }
    fn console_size(&self) -> (usize, usize) {
        if self.wide { WIDE } else { UPRIGHT }
    }
    fn draw_console(&self, c: &mut Canvas<'_>, y: i32) {
        let mut look = Look::new(if self.wide { &F4X8 } else { &F6X12 }, 0, y);
        look.cursor = if self.link == Link::Open { CursorLook::Active } else { CursorLook::Off };
        self.term.draw(Rows::ALL, &look, &mut Ink(c));
    }
    fn type_key(&mut self, k: Key) {
        self.term.view_end();
        let (key, mods) = match k {
            Key::Char(c) => (TermKey::Char(c), Mods::NONE),
            Key::Ctrl(c) => (TermKey::Char(c), Mods::CTRL),
            Key::Enter => (TermKey::Enter, Mods::NONE),
            Key::Backspace => (TermKey::Backspace, Mods::NONE),
            Key::Escape => (TermKey::Escape, Mods::NONE),
            Key::Tab => (TermKey::Tab, Mods::NONE),
            Key::Up => (TermKey::Up, Mods::NONE),
            Key::Down => (TermKey::Down, Mods::NONE),
            Key::Left => (TermKey::Left, Mods::NONE),
            Key::Right => (TermKey::Right, Mods::NONE),
            Key::PageUp => (TermKey::PageUp, Mods::NONE),
            Key::PageDown => (TermKey::PageDown, Mods::NONE),
            _ => return,
        };
        self.press(key, mods);
    }
    fn paste_console(&mut self, text: &str) -> bool {
        self.term.view_end();
        // Counted first, since half a paste could be a dangerous command.
        let mut len = 0;
        self.term.paste(text, |b| len += b.len());
        let fits = self.waiting + len <= OUT;
        if fits {
            let (out, waiting) = (&mut self.out, &mut self.waiting);
            self.term.paste(text, |b| {
                out[*waiting..*waiting + b.len()].copy_from_slice(b);
                *waiting += b.len();
            });
        }
        fits
    }
    fn scroll_console(&mut self, rows: i32) {
        if self.term.on_alternate() {
            // A pager or an editor has no scrollback; it takes arrows, as
            // from the wheel in other terminals.
            let key = if rows > 0 { TermKey::Up } else { TermKey::Down };
            (0..rows.unsigned_abs().min(40)).for_each(|_| self.press(key, Mods::NONE));
        } else {
            self.term.scroll_view(rows as isize);
        }
    }
}
