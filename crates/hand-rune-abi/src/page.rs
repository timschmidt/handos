//! The description of a page: what `view` gave back, laid out for HandOS.
//!
//! It holds no positions and no fonts: HandOS decides how a part looks, and
//! handles focus, scrolling and typing without asking the program. Only a
//! drawing has coordinates.
//!
//! ```text
//! run u32, shape u32, place u32, seen u32, flags u8, title
//! tabs:   count u8, and if there are any: open u8, a text for each
//! choice: count u16, and if there are any: shown text, a text for each
//! bar:    count u8, a text for each button
//! menu:   count u8, a text for each line
//! parts:  count u16, then each as its length u16, its kind u8, its fields
//! names:  a u32 for each part; since 3.1
//! ```

use crate::bytes::{Reader, Writer};

/// The area of a drawing.
pub const CANVAS: (i32, i32) = (240, 264);

/// Buttons in the bar, lines in a menu, tabs.
pub const BUTTONS_MAX: usize = 3;
pub const MENU_MAX: usize = 6;
pub const TABS_MAX: usize = 5;
pub const PARTS_MAX: usize = 64;
pub const ROWS_MAX: usize = 1000;

/// There is a page below this one.
pub const HAS_BACK: u8 = 1;
/// The program wants keys that nothing takes.
pub const WANTS_KEYS: u8 = 2;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Head<'a> {
    pub run: u32,
    /// The same for two pages if the numbers of their parts, rows and items
    /// mean the same.
    pub shape: u32,
    /// The same for the same page function at the same depth, whatever it
    /// shows: for what the page remembers, such as where a list stands.
    pub place: u32,
    /// The last event that this page takes into account. A field in which
    /// something was typed since keeps its text.
    pub seen: u32,
    pub flags: u8,
    pub title: &'a str,
}

impl Head<'_> {
    pub fn write(&self, w: &mut Writer<'_>) {
        w.u32(self.run).u32(self.shape).u32(self.place).u32(self.seen).u8(self.flags).text(self.title);
    }
}

/// How a text looks.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u8)]
pub enum Style {
    #[default]
    Plain,
    Big,
    Bold,
    Small,
}

/// Several texts in a row.
#[derive(Clone, Copy, Debug, Default)]
pub struct Texts<'a> {
    left: u16,
    r: Reader<'a>,
}

impl<'a> Texts<'a> {
    fn read(count: u16, r: &mut Reader<'a>) -> Option<Self> {
        let t = Self { left: count, r: *r };
        for _ in 0..count {
            r.text()?;
        }
        Some(t)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.left.into()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.left == 0
    }

    #[must_use]
    pub fn get(&self, i: usize) -> Option<&'a str> {
        self.clone().nth(i)
    }
}

impl<'a> Iterator for Texts<'a> {
    type Item = &'a str;
    fn next(&mut self) -> Option<&'a str> {
        self.left = self.left.checked_sub(1)?;
        self.r.text()
    }
}

/// One row of a list.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Row<'a> {
    pub text: &'a str,
    pub sub: &'a str,
    pub value: &'a str,
    /// A number in [`crate::icons::NAMES`], plus 1; 0 for none.
    pub icon: u8,
    pub ticked: Option<bool>,
    pub bold: bool,
}

impl<'a> Row<'a> {
    pub fn write(&self, w: &mut Writer<'_>) {
        let tick = self.ticked.map_or(0, |on| 1 + u8::from(on));
        w.u8(tick | u8::from(self.bold) << 2).u8(self.icon).text(self.text).text(self.sub).text(self.value);
    }

    fn read(r: &mut Reader<'a>) -> Option<Self> {
        let flags = r.u8()?;
        let ticked = match flags & 3 {
            0 => None,
            1 => Some(false),
            2 => Some(true),
            _ => return None,
        };
        let bold = flags & 4 != 0;
        Some(Self { ticked, bold, icon: r.u8()?, text: r.text()?, sub: r.text()?, value: r.text()? })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Rows<'a> {
    left: u16,
    r: Reader<'a>,
}

impl<'a> Iterator for Rows<'a> {
    type Item = Row<'a>;
    fn next(&mut self) -> Option<Row<'a>> {
        self.left = self.left.checked_sub(1)?;
        Row::read(&mut self.r)
    }
}

impl Rows<'_> {
    #[must_use]
    pub fn len(&self) -> usize {
        self.left.into()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.left == 0
    }
}

/// Degrees times ten million, north and east positive.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Place {
    pub lat: i32,
    pub lon: i32,
}

impl Place {
    /// `None` if it is not on Earth.
    #[must_use]
    pub fn from_degrees(lat: f64, lon: f64) -> Option<Self> {
        let good = (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon);
        good.then_some(Self { lat: (lat * 1e7) as i32, lon: (lon * 1e7) as i32 })
    }

    #[must_use]
    pub fn degrees(self) -> (f64, f64) {
        (f64::from(self.lat) / 1e7, f64::from(self.lon) / 1e7)
    }

    pub fn write(self, w: &mut Writer<'_>) {
        w.i32(self.lat).i32(self.lon);
    }

    fn read(r: &mut Reader<'_>) -> Option<Self> {
        let p = Self { lat: r.i32()?, lon: r.i32()? };
        (p.lat.unsigned_abs() <= 900_000_000 && p.lon.unsigned_abs() <= 1_800_000_000).then_some(p)
    }
}

/// A map: `middle` is `None` for the last view.
#[derive(Clone, Copy, Debug, Default)]
pub struct Map<'a> {
    pub middle: Option<Place>,
    /// 0 to leave it to HandOS.
    pub zoom: u8,
    pins: u16,
    points: u16,
    r: Reader<'a>,
}

impl<'a> Map<'a> {
    pub fn pins(&self) -> impl Iterator<Item = (Place, &'a str)> {
        let mut r = self.r;
        (0..self.pins).map_while(move |_| Some((Place::read(&mut r)?, r.text()?)))
    }

    /// The points of the track.
    pub fn track(&self) -> impl Iterator<Item = Place> {
        let mut r = self.r;
        for _ in 0..self.pins {
            _ = Place::read(&mut r);
            _ = r.text();
        }
        (0..self.points).map_while(move |_| Place::read(&mut r))
    }
}

/// One step of a drawing. Coordinates count from the drawing's left top
/// corner and may lie outside.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stroke<'a> {
    Rect([i16; 4]),
    Frame([i16; 4]),
    /// One of five patterns, from 0, white, to 4, black.
    Fill([i16; 4], u8),
    /// From the first point to the second.
    Line([i16; 4]),
    Disc([i16; 3]),
    Ring([i16; 3]),
    Dot([i16; 2]),
    Text([i16; 2], &'a str),
    Icon([i16; 2], u8),
    White,
    Black,
}

impl<'a> Stroke<'a> {
    pub fn write(&self, w: &mut Writer<'_>) {
        let (kind, at): (u8, &[i16]) = match self {
            Stroke::Rect(a) => (0, a),
            Stroke::Frame(a) => (1, a),
            Stroke::Fill(a, _) => (2, a),
            Stroke::Line(a) => (3, a),
            Stroke::Disc(a) => (4, a),
            Stroke::Ring(a) => (5, a),
            Stroke::Dot(a) => (6, a),
            Stroke::Text(a, _) => (7, a),
            Stroke::Icon(a, _) => (8, a),
            Stroke::White => (9, &[]),
            Stroke::Black => (10, &[]),
        };
        w.u8(kind);
        for v in at {
            w.i16(*v);
        }
        match self {
            Stroke::Fill(_, n) | Stroke::Icon(_, n) => _ = w.u8(*n),
            Stroke::Text(_, s) => _ = w.text(s),
            _ => {}
        }
    }

    fn read(r: &mut Reader<'a>) -> Option<Self> {
        fn at<const N: usize>(r: &mut Reader<'_>) -> Option<[i16; N]> {
            let mut a = [0; N];
            for v in &mut a {
                *v = r.i16()?;
            }
            Some(a)
        }
        Some(match r.u8()? {
            0 => Stroke::Rect(at(r)?),
            1 => Stroke::Frame(at(r)?),
            2 => Stroke::Fill(at(r)?, r.u8()?),
            3 => Stroke::Line(at(r)?),
            4 => Stroke::Disc(at(r)?),
            5 => Stroke::Ring(at(r)?),
            6 => Stroke::Dot(at(r)?),
            7 => Stroke::Text(at(r)?, r.text()?),
            8 => Stroke::Icon(at(r)?, r.u8()?),
            9 => Stroke::White,
            10 => Stroke::Black,
            _ => return None,
        })
    }
}

/// The steps of a drawing. It ends early at anything damaged.
#[derive(Clone, Copy, Debug, Default)]
pub struct Strokes<'a>(Reader<'a>);

impl<'a> Iterator for Strokes<'a> {
    type Item = Stroke<'a>;
    fn next(&mut self) -> Option<Stroke<'a>> {
        Stroke::read(&mut self.0)
    }
}

/// A list without its rows.
#[derive(Clone, Copy, Debug, Default)]
pub struct List<'a> {
    pub opens: bool,
    pub ticks: bool,
    /// Lines of a held row's menu.
    pub menu: Texts<'a>,
    pub empty: &'a str,
    pub rows: Rows<'a>,
}

/// One part of a page.
#[derive(Clone, Copy, Debug)]
pub enum Part<'a> {
    Text {
        style: Style,
        text: &'a str,
    },
    Line,
    /// Thousandths.
    Progress(u16),
    Field {
        label: &'a str,
        text: &'a str,
    },
    /// `decimals`: a point may be typed.
    Number {
        label: &'a str,
        text: &'a str,
        decimals: bool,
    },
    Switch {
        label: &'a str,
        on: bool,
    },
    Slider {
        label: &'a str,
        from: i32,
        to: i32,
        value: i32,
    },
    /// `chosen` is `None` if the state holds none of them.
    Pick {
        label: &'a str,
        chosen: Option<u16>,
        values: Texts<'a>,
    },
    List(List<'a>),
    Map(Map<'a>),
    Canvas {
        taps: bool,
        drags: bool,
        strokes: Strokes<'a>,
    },
}

/// Writes a list; `rows` gives how many it wrote.
pub fn write_list(
    w: &mut Writer<'_>,
    (opens, ticks): (bool, bool),
    menu: (u8, impl FnOnce(&mut Writer<'_>)),
    empty: &str,
    rows: impl FnOnce(&mut Writer<'_>) -> u16,
) {
    w.u8(8).u8(u8::from(opens) | u8::from(ticks) << 1).u8(menu.0);
    (menu.1)(w);
    w.text(empty);
    let at = w.at();
    w.u16(0);
    let n = rows(w);
    w.set_u16(at, n);
}

/// Writes a map with `pins` pins and `points` points, written by the
/// functions.
pub fn write_map(
    w: &mut Writer<'_>,
    middle: Option<Place>,
    zoom: u8,
    pins: (u16, impl FnOnce(&mut Writer<'_>)),
    points: (u16, impl FnOnce(&mut Writer<'_>)),
) {
    w.u8(9).bool(middle.is_some());
    middle.unwrap_or_default().write(w);
    w.u8(zoom).u16(pins.0).u16(points.0);
    (pins.1)(w);
    (points.1)(w);
}

/// Writes a drawing.
pub fn write_canvas(w: &mut Writer<'_>, (taps, drags): (bool, bool), strokes: impl FnOnce(&mut Writer<'_>)) {
    w.u8(10).u8(u8::from(taps) | u8::from(drags) << 1);
    strokes(w);
}

impl<'a> Part<'a> {
    /// For all but lists, maps and drawings, which have functions of their
    /// own, and a [`Part::Pick`], whose `values` are written by the caller
    /// after `u16` with their number.
    pub fn write(&self, w: &mut Writer<'_>) {
        match *self {
            Part::Text { style, text } => _ = w.u8(0).u8(style as u8).text(text),
            Part::Line => _ = w.u8(1),
            Part::Progress(n) => _ = w.u8(2).u16(n),
            Part::Field { label, text } => _ = w.u8(3).text(label).text(text),
            Part::Number { label, text, decimals } => _ = w.u8(4).text(label).text(text).bool(decimals),
            Part::Switch { label, on } => _ = w.u8(5).text(label).bool(on),
            Part::Slider { label, from, to, value } => _ = w.u8(6).text(label).i32(from).i32(to).i32(value),
            Part::Pick { label, chosen, .. } => _ = w.u8(7).text(label).u16(chosen.unwrap_or(u16::MAX)),
            Part::List(_) | Part::Map(_) | Part::Canvas { .. } => debug_assert!(false, "has its own function"),
        }
    }

    fn read(b: &'a [u8]) -> Option<Self> {
        let r = &mut Reader::new(b);
        Some(match r.u8()? {
            0 => {
                let style = match r.u8()? {
                    0 => Style::Plain,
                    1 => Style::Big,
                    2 => Style::Bold,
                    3 => Style::Small,
                    _ => return None,
                };
                Part::Text { style, text: r.text()? }
            }
            1 => Part::Line,
            2 => Part::Progress(r.u16()?.min(1000)),
            3 => Part::Field { label: r.text()?, text: r.text()? },
            4 => Part::Number { label: r.text()?, text: r.text()?, decimals: r.bool()? },
            5 => Part::Switch { label: r.text()?, on: r.bool()? },
            6 => {
                let (label, from, to, value) = (r.text()?, r.i32()?, r.i32()?, r.i32()?);
                if from > to {
                    return None;
                }
                Part::Slider { label, from, to, value: value.clamp(from, to) }
            }
            7 => {
                let (label, chosen, n) = (r.text()?, r.u16()?, r.u16()?);
                Part::Pick { label, chosen: (chosen < n).then_some(chosen), values: Texts::read(n, r)? }
            }
            8 => {
                let (flags, n) = (r.u8()?, r.u8()?);
                let menu = Texts::read(n.into(), r)?;
                let empty = r.text()?;
                let rows = Rows { left: r.u16()?, r: *r };
                // Checked once, so that the numbers of the rows are right.
                if rows.count() != usize::from(rows.left) {
                    return None;
                }
                Part::List(List { opens: flags & 1 != 0, ticks: flags & 2 != 0, menu, empty, rows })
            }
            9 => {
                let known = r.bool()?;
                let middle = Place::read(r)?;
                let (zoom, pins, points) = (r.u8()?, r.u16()?, r.u16()?);
                Part::Map(Map { middle: known.then_some(middle), zoom: zoom.min(20), pins, points, r: *r })
            }
            10 => {
                let flags = r.u8()?;
                Part::Canvas { taps: flags & 1 != 0, drags: flags & 2 != 0, strokes: Strokes(*r) }
            }
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Parts<'a> {
    left: u16,
    r: Reader<'a>,
}

impl<'a> Iterator for Parts<'a> {
    type Item = Part<'a>;
    fn next(&mut self) -> Option<Part<'a>> {
        self.left = self.left.checked_sub(1)?;
        Part::read(self.r.bytes()?)
    }
}

/// A whole page.
#[derive(Clone, Copy, Debug, Default)]
pub struct Page<'a> {
    pub head: Head<'a>,
    pub tabs: Texts<'a>,
    /// The open tab.
    pub tab: u8,
    pub choice: Texts<'a>,
    /// What the pop-up in the bar shows.
    pub shown: &'a str,
    pub buttons: Texts<'a>,
    pub menu: Texts<'a>,
    pub parts: Parts<'a>,
    names: &'a [u8],
}

impl<'a> Page<'a> {
    /// The same for a part of two pages if it is the same part, whatever its
    /// number is now: for the caret, the focus, and what is typed. `None` for
    /// a part that does nothing, and from a Rune that does not say it.
    #[must_use]
    pub fn name_of(&self, part: usize) -> Option<u32> {
        self.names.as_chunks().0.get(part).map(|b| u32::from_le_bytes(*b)).filter(|n| *n != 0)
    }

    /// Reads and checks a page. Every part can be read afterwards.
    #[must_use]
    pub fn read(b: &'a [u8]) -> Option<Self> {
        let r = &mut Reader::new(b);
        let (run, shape, place, seen) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
        let head = Head { run, shape, place, seen, flags: r.u8()?, title: r.text()? };
        let mut p = Self { head, ..Self::default() };
        let tabs = r.u8()?;
        if tabs > 0 {
            p.tab = r.u8()?.min(tabs - 1);
            p.tabs = Texts::read(tabs.into(), r)?;
        }
        let choices = r.u16()?;
        if choices > 0 {
            p.shown = r.text()?;
            p.choice = Texts::read(choices, r)?;
        }
        let n = r.u8()?;
        p.buttons = Texts::read(n.into(), r)?;
        let n = r.u8()?;
        p.menu = Texts::read(n.into(), r)?;
        p.parts = Parts { left: r.u16()?, r: *r };
        let sound = tabs as usize <= TABS_MAX
            && p.buttons.len() <= BUTTONS_MAX
            && p.menu.len() <= MENU_MAX
            && usize::from(p.parts.left) <= PARTS_MAX
            && p.parts.count() == usize::from(p.parts.left);
        for _ in 0..p.parts.left {
            r.bytes()?;
        }
        p.names = r.rest();
        sound.then_some(p)
    }
}
