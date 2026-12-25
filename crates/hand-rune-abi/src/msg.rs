//! The messages, and how they are laid out.
//!
//! See `docs/RUNE-ABI.md`. Reading gives `None` for anything damaged.

use crate::bytes::{Reader, Writer};

/// The longest message, and with it the longest source text, saved state and
/// answer.
pub const MESSAGE_MAX: usize = 62 * 1024;
/// Words in each ring of the link, so that the longest message fits: 64 KB.
pub const RING_WORDS: usize = 16 * 1024;
/// The longest source text.
pub const SOURCE_MAX: usize = 32 * 1024;
/// The longest saved state.
pub const STATE_MAX: usize = 28 * 1024;

/// From HandOS to Rune.
pub mod to_rune {
    pub const RUN: u16 = 1;
    pub const EVENT: u16 = 2;
    pub const REPLY: u16 = 3;
    pub const SHOWN: u16 = 4;
    pub const COVER: u16 = 5;
    pub const CLOSE: u16 = 6;
}

/// From Rune to HandOS.
pub mod from_rune {
    pub const READY: u16 = 64;
    pub const PAGE: u16 = 65;
    pub const CALL: u16 = 66;
    pub const PRINT: u16 = 67;
    pub const PROBLEM: u16 = 68;
    pub const STATE: u16 = 69;
    pub const SLOW: u16 = 70;
    pub const COMPILED: u16 = 71;
    pub const ENDED: u16 = 72;
    pub const WAITING: u16 = 73;
}

/// Why a program is started.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum Purpose {
    /// To be used, or as a script if it has `main`.
    #[default]
    Open,
    /// Only `wake(s)`, without a screen.
    Wake,
    /// Only to find errors.
    Check,
    /// To work out [`Run::line`] with the app's functions and a copy of its
    /// state, and print the result. Nothing is kept, and functions that change
    /// something outside are refused.
    Line,
}

/// Starts a program. What ran before has to be closed first.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Run<'a> {
    /// A number of its own for each start, never 0.
    pub run: u32,
    pub purpose: Purpose,
    /// Bytes for the compiler and the app together, without the language.
    pub memory: u32,
    /// Milliseconds that one handler may work before [`from_rune::SLOW`] is
    /// sent, and before the app ends with an error. Waiting does not count.
    pub slow_after: u32,
    pub stop_after: u32,
    /// For random numbers.
    pub seed: u64,
    /// Times as 13:00, not 1:00p.
    pub hours24: bool,
    /// What [`from_rune::STATE`] said last; empty at the first start.
    pub state: &'a [u8],
    /// For error messages.
    pub file: &'a str,
    pub source: &'a str,
    /// For [`Purpose::Line`]: an expression, where `s` is the state.
    pub line: &'a str,
}

impl<'a> Run<'a> {
    pub fn write(&self, w: &mut Writer<'_>) {
        w.u32(self.run).u8(self.purpose as u8).u32(self.memory).u32(self.slow_after).u32(self.stop_after);
        w.u64(self.seed).bool(self.hours24).bytes(self.state).text(self.file).text(self.source).text(self.line);
    }

    #[must_use]
    pub fn read(b: &'a [u8]) -> Option<Self> {
        let r = &mut Reader::new(b);
        Some(Self {
            run: r.u32()?,
            purpose: match r.u8()? {
                0 => Purpose::Open,
                1 => Purpose::Wake,
                2 => Purpose::Check,
                3 => Purpose::Line,
                _ => return None,
            },
            memory: r.u32()?,
            slow_after: r.u32()?,
            stop_after: r.u32()?,
            seed: r.u64()?,
            hours24: r.bool()?,
            state: r.bytes()?,
            file: r.text()?,
            source: r.text()?,
            line: r.text()?,
        })
    }
}

/// What the owner did on a page. Parts, rows and items count from 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act<'a> {
    /// A button of the command bar.
    Button(u8),
    Menu(u8),
    /// The pop-up in the command bar.
    Choice(u16),
    Tab(u8),
    /// A key that nothing took, by its name.
    Key(&'a str),
    Back,
    /// A field or a number, with its whole new text.
    Text(u16, &'a str),
    Switch(u16, bool),
    Slider(u16, i32),
    Pick(u16, u16),
    Open(u16, u16),
    Tick(u16, u16),
    /// Part, row, item of the row's menu.
    RowMenu(u16, u16, u8),
    Tap(u16, i16, i16),
    Drag(u16, i16, i16),
}

/// An event, with the page on which it happened.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Event<'a> {
    pub run: u32,
    /// The page's [`shape`](crate::page::Head::shape). An event for a page
    /// of another shape is thrown away: its numbers could mean another thing.
    pub shape: u32,
    /// Counts up. [`Head::seen`](crate::page::Head::seen) gives it back.
    pub number: u32,
    pub act: Act<'a>,
}

impl<'a> Event<'a> {
    pub fn write(&self, w: &mut Writer<'_>) {
        w.u32(self.run).u32(self.shape).u32(self.number);
        match self.act {
            Act::Button(i) => w.u8(0).u8(i),
            Act::Menu(i) => w.u8(1).u8(i),
            Act::Choice(i) => w.u8(2).u16(i),
            Act::Tab(i) => w.u8(3).u8(i),
            Act::Key(k) => w.u8(4).text(k),
            Act::Back => w.u8(5),
            Act::Text(p, s) => w.u8(6).u16(p).text(s),
            Act::Switch(p, on) => w.u8(7).u16(p).bool(on),
            Act::Slider(p, v) => w.u8(8).u16(p).i32(v),
            Act::Pick(p, i) => w.u8(9).u16(p).u16(i),
            Act::Open(p, row) => w.u8(10).u16(p).u16(row),
            Act::Tick(p, row) => w.u8(11).u16(p).u16(row),
            Act::RowMenu(p, row, i) => w.u8(12).u16(p).u16(row).u8(i),
            Act::Tap(p, x, y) => w.u8(13).u16(p).i16(x).i16(y),
            Act::Drag(p, x, y) => w.u8(14).u16(p).i16(x).i16(y),
        };
    }

    #[must_use]
    pub fn read(b: &'a [u8]) -> Option<Self> {
        let r = &mut Reader::new(b);
        let (run, shape, number) = (r.u32()?, r.u32()?, r.u32()?);
        let act = match r.u8()? {
            0 => Act::Button(r.u8()?),
            1 => Act::Menu(r.u8()?),
            2 => Act::Choice(r.u16()?),
            3 => Act::Tab(r.u8()?),
            4 => Act::Key(r.text()?),
            5 => Act::Back,
            6 => Act::Text(r.u16()?, r.text()?),
            7 => Act::Switch(r.u16()?, r.bool()?),
            8 => Act::Slider(r.u16()?, r.i32()?),
            9 => Act::Pick(r.u16()?, r.u16()?),
            10 => Act::Open(r.u16()?, r.u16()?),
            11 => Act::Tick(r.u16()?, r.u16()?),
            12 => Act::RowMenu(r.u16()?, r.u16()?, r.u8()?),
            13 => Act::Tap(r.u16()?, r.i16()?, r.i16()?),
            14 => Act::Drag(r.u16()?, r.i16()?, r.i16()?),
            _ => return None,
        };
        Some(Self { run, shape, number, act })
    }
}

/// The start of a call; the arguments follow as so many values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CallHead {
    pub run: u32,
    /// Comes back in the reply. 0 for calls that want none.
    pub number: u32,
    pub function: u16,
    pub args: u8,
}

impl CallHead {
    pub fn write(&self, w: &mut Writer<'_>) {
        w.u32(self.run).u32(self.number).u16(self.function).u8(self.args);
    }

    pub fn read(r: &mut Reader<'_>) -> Option<Self> {
        Some(Self { run: r.u32()?, number: r.u32()?, function: r.u16()?, args: r.u8()? })
    }
}

/// What went wrong.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum Trouble {
    /// The compiler does not accept it.
    #[default]
    Compile,
    /// It may be a mistake, but the program runs.
    Warning,
    /// The program did something that is not possible.
    Fault,
    /// Its memory is full.
    Memory,
    /// It used up its instructions.
    Endless,
    /// Functions called each other too deeply.
    Deep,
    /// The owner stopped it.
    Stopped,
    /// A defect in HandOS or Rune, not in the program. Rune has to be
    /// started again.
    Defect,
    /// The app has neither `view` nor `main`, or its state cannot be kept.
    App,
}

impl Trouble {
    #[must_use]
    pub fn from_number(n: u8) -> Option<Self> {
        use Trouble::*;
        [Compile, Warning, Fault, Memory, Endless, Deep, Stopped, Defect, App].get(usize::from(n)).copied()
    }
}

/// [`Problem::file`] for errors in [`Run::line`].
pub const LINE_FILE: &str = ">";

/// One error or warning. Lines and columns count from 1; 0 if unknown.
/// Columns count letters, not bytes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Problem<'a> {
    pub run: u32,
    pub trouble: Trouble,
    pub line: u32,
    pub column: u32,
    /// Letters that it concerns, within the line.
    pub length: u32,
    /// [`LINE_FILE`] if it is in [`Run::line`], not in the app's text.
    pub file: &'a str,
    pub text: &'a str,
    /// How the program got there, the nearest first: lines such as
    /// `called from line 12`.
    pub trace: &'a str,
}

impl<'a> Problem<'a> {
    pub fn write(&self, w: &mut Writer<'_>) {
        w.u32(self.run).u8(self.trouble as u8).u32(self.line).u32(self.column).u32(self.length);
        w.text(self.file).text(self.text).text(self.trace);
    }

    #[must_use]
    pub fn read(b: &'a [u8]) -> Option<Self> {
        let r = &mut Reader::new(b);
        Some(Self {
            run: r.u32()?,
            trouble: Trouble::from_number(r.u8()?)?,
            line: r.u32()?,
            column: r.u32()?,
            length: r.u32()?,
            file: r.text()?,
            text: r.text()?,
            trace: r.text()?,
        })
    }
}

/// The program is compiled and starts.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Compiled {
    pub run: u32,
    /// The permissions that its functions need.
    pub uses: u32,
    /// It has `main` instead of `view`.
    pub script: bool,
    /// It has `wake`.
    pub wakes: bool,
    /// Milliseconds.
    pub took: u32,
    /// The most bytes that the compiler needed, and what the program keeps.
    pub peak: u32,
    pub kept: u32,
}

impl Compiled {
    pub fn write(&self, w: &mut Writer<'_>) {
        w.u32(self.run).u32(self.uses).bool(self.script).bool(self.wakes);
        w.u32(self.took).u32(self.peak).u32(self.kept);
    }

    #[must_use]
    pub fn read(b: &[u8]) -> Option<Self> {
        let r = &mut Reader::new(b);
        Some(Self {
            run: r.u32()?,
            uses: r.u32()?,
            script: r.bool()?,
            wakes: r.bool()?,
            took: r.u32()?,
            peak: r.u32()?,
            kept: r.u32()?,
        })
    }
}
