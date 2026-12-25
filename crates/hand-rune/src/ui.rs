//! What `view` puts together: pages, lists, rows, parts, maps, drawings.
//! These are ordinary Rune values that count towards the app's memory. When
//! `view` is done, [`write`] turns the page into a message for HandOS, and
//! keeps what belongs to each part: the functions to call and the places in
//! the state.

use crate::api::{Do, fail};
use crate::engine::Shared;
use crate::value::{self, Kind, Text, kind, name, shown, text};
use alloc::string::{String, ToString};
use alloc::{format, vec::Vec};
use hand_rune_abi::bytes::Writer;
use hand_rune_abi::page::{self, Head, Stroke, Style};
use hand_rune_abi::{icons, msg::MESSAGE_MAX};
use rune::runtime::{Dismantle, Handover, Memory, VmError};
use rune::{Any, ContextError, Module, Value};

#[derive(Any)]
#[rune(item = ::ui, dismantle)]
pub(crate) struct Page {
    title: Text,
    parts: Value,
    buttons: Vec<(Text, Value)>,
    menu: Vec<(Text, Value)>,
    choice: Option<(Text, Value)>,
    tabs: Option<(Text, Value)>,
    key: Option<Value>,
    every: Option<(u32, Value)>,
}

impl Page {
    pub fn wants_keys(&self) -> bool {
        self.key.is_some()
    }
}

#[derive(Any)]
#[rune(item = ::ui, dismantle)]
pub(crate) struct List {
    rows: Value,
    open: Option<Value>,
    tick: Option<Value>,
    menu: Vec<(Text, Value)>,
    empty: Text,
}

#[derive(Any)]
#[rune(item = ::ui)]
pub(crate) struct Row {
    text: Text,
    sub: Text,
    value: Text,
    icon: u8,
    ticked: Option<bool>,
    bold: bool,
}

#[derive(Any)]
#[rune(item = ::ui, dismantle)]
pub(crate) struct Part(What);

enum What {
    Text(Style, Text),
    Line,
    Progress(u16),
    Field(Text, Text),
    Number(Text, Text),
    Switch(Text, Text),
    Slider(Text, Text, i32, i32),
    Pick(Text, Text, Value),
}

#[derive(Any)]
#[rune(item = ::ui)]
pub(crate) struct Map {
    middle: Option<page::Place>,
    zoom: u8,
    pins: rune::alloc::Vec<(page::Place, Text)>,
    track: rune::alloc::Vec<page::Place>,
}

#[derive(Any)]
#[rune(item = ::ui, dismantle)]
pub(crate) struct Canvas {
    draw: Value,
    tap: Option<Value>,
    drag: Option<Value>,
}

// A program can put pages into functions into pages without end. Rune takes
// such a chain apart in a loop if each piece hands over what it holds;
// otherwise the stack would have to be as deep as the chain.

fn hand_over<'a>(out: &mut Handover<'_>, all: impl IntoIterator<Item = &'a mut Value>) {
    for v in all {
        out.push(core::mem::replace(v, value::unit()));
    }
}

impl Dismantle for Page {
    fn dismantle(&mut self, out: &mut Handover<'_>) {
        hand_over(out, [&mut self.parts]);
        hand_over(out, self.buttons.iter_mut().chain(&mut self.menu).map(|b| &mut b.1));
        hand_over(out, self.choice.iter_mut().chain(&mut self.tabs).map(|c| &mut c.1));
        hand_over(out, self.key.iter_mut().chain(self.every.iter_mut().map(|e| &mut e.1)));
    }
}

impl Dismantle for List {
    fn dismantle(&mut self, out: &mut Handover<'_>) {
        hand_over(out, [&mut self.rows]);
        hand_over(out, self.open.iter_mut().chain(&mut self.tick));
        hand_over(out, self.menu.iter_mut().map(|m| &mut m.1));
    }
}

impl Dismantle for Part {
    fn dismantle(&mut self, out: &mut Handover<'_>) {
        if let What::Pick(_, _, v) = &mut self.0 {
            hand_over(out, [v]);
        }
    }
}

impl Dismantle for Canvas {
    fn dismantle(&mut self, out: &mut Handover<'_>) {
        hand_over(out, [&mut self.draw]);
        hand_over(out, self.tap.iter_mut().chain(&mut self.drag));
    }
}

/// The steps of a drawing, as they are sent.
#[derive(Any)]
#[rune(item = ::ui)]
pub(crate) struct Ink {
    buf: rune::alloc::Vec<u8>,
}

/// Steps in one drawing, in bytes; about 5000 lines.
const INK_MAX: usize = 48 * 1024;
const PINS_MAX: usize = 500;
const TRACK_MAX: usize = 4000;

pub(crate) fn module() -> Result<Module, ContextError> {
    let mut m = Module::with_crate("ui")?;
    m.ty::<Page>()?;
    m.ty::<List>()?;
    m.ty::<Row>()?;
    m.ty::<Part>()?;
    m.ty::<Map>()?;
    m.ty::<Canvas>()?;
    m.ty::<Ink>()?;
    Ok(m)
}

/// Makes a function one of a type.
pub(crate) fn associate<F>(
    f: rune::module::ModuleRawFunctionBuilder<'_, &'static str, F>,
    of: &str,
) -> Result<(), ContextError>
where
    F: 'static
        + Fn(&mut dyn Memory, rune::runtime::Address, usize, rune::runtime::Output) -> Result<(), VmError>
        + Send
        + Sync,
{
    match of {
        "Page" => f.build_associated::<Page>()?,
        "List" => f.build_associated::<List>()?,
        "Row" => f.build_associated::<Row>()?,
        "Map" => f.build_associated::<Map>()?,
        "Canvas" => f.build_associated::<Canvas>()?,
        "Ink" => f.build_associated::<Ink>()?,
        _ => f.build_associated::<Part>()?,
    };
    Ok(())
}

type Result2 = Result<Value, VmError>;

fn copy(v: &Value) -> Result<Text, VmError> {
    Ok(Text::try_from(shown(v).as_str())?)
}

/// What a program wants to show. Nothing at all is hardly ever meant.
fn seen(v: &Value, of: &str) -> Result<String, VmError> {
    if kind(v) == Kind::Unit {
        return Err(fail(format!(
            "{of} got nothing to show, (). Does a function end with a semicolon, or is there an `if` without `else`? \
             Write \"\" for an empty text"
        )));
    }
    Ok(shown(v))
}

fn seen_text(v: &Value, of: &str) -> Result<Text, VmError> {
    Ok(Text::try_from(seen(v, of)?.as_str())?)
}

fn int(v: &Value) -> i64 {
    v.as_signed().unwrap_or_default()
}

/// Changes a value and gives it back, for one function behind the other.
fn change<T: Any>(a: &[Value], f: impl FnOnce(&mut T) -> Result<(), VmError>) -> Result2 {
    f(&mut *a[0].borrow_mut::<T>()?)?;
    Ok(a[0].clone())
}

fn part(p: What) -> Result2 {
    Ok(Value::new(Part(p))?)
}

fn row(what: &Value) -> Result<Row, VmError> {
    Ok(Row {
        text: seen_text(what, "ui::row")?,
        sub: Text::new(),
        value: Text::new(),
        icon: 0,
        ticked: None,
        bold: false,
    })
}

fn is_part(v: &Value) -> bool {
    v.borrow_ref::<Part>().is_ok()
        || v.borrow_ref::<List>().is_ok()
        || v.borrow_ref::<Map>().is_ok()
        || v.borrow_ref::<Canvas>().is_ok()
}

fn items(v: &Value) -> Result<rune::runtime::BorrowRef<'_, value::List>, VmError> {
    Ok(v.borrow_ref::<value::List>()?)
}

/// The number of an icon, plus 1.
fn icon(v: &Value) -> Result<u8, VmError> {
    let name = text(v).unwrap_or_default();
    match icons::number(&name) {
        Some(n) => Ok(n + 1),
        None => Err(fail(format!("There is no icon \"{name}\". There are: {}", icons::NAMES.join(", ")))),
    }
}

fn new_page(_: &Shared<'_>, a: &[Value]) -> Result2 {
    let parts = items(&a[1])?;
    if parts.len() > page::PARTS_MAX {
        return Err(fail(format!("ui::page: a page can have {} parts; use a list for more", page::PARTS_MAX)));
    }
    if let Some((i, v)) = parts.iter().enumerate().find(|(_, v)| !is_part(v)) {
        let hint = if v.borrow_ref::<Row>().is_ok() { "rows belong in ui::list([...])" } else { "try ui::text(...)" };
        let n = i + 1;
        return Err(fail(format!("ui::page: part {n} is {}, not a part of a page; {hint}", name(v))));
    }
    drop(parts);
    let (title, parts) = (copy(&a[0])?, a[1].clone());
    let (buttons, menu) = (Vec::new(), Vec::new());
    Ok(Value::new(Page { title, parts, buttons, menu, choice: None, tabs: None, key: None, every: None })?)
}

fn new_list(_: &Shared<'_>, a: &[Value]) -> Result2 {
    let rows = items(&a[0])?;
    if rows.len() > page::ROWS_MAX {
        return Err(fail(format!("ui::list: a list can have {} rows", page::ROWS_MAX)));
    }
    if let Some((i, v)) = rows.iter().enumerate().find(|(_, v)| v.borrow_ref::<Row>().is_err()) {
        return Err(fail(format!("ui::list: row {i} is {}; use ui::row(...)", name(v))));
    }
    drop(rows);
    let (rows, empty) = (a[0].clone(), Text::try_from("Nothing here.")?);
    Ok(Value::new(List { rows, open: None, tick: None, menu: Vec::new(), empty })?)
}

fn new_map(_: &Shared<'_>, a: &[Value]) -> Result2 {
    let v = &a[0];
    let middle = match kind(v) {
        Kind::Unit => None,
        Kind::Option => match &*v.borrow_ref::<Option<Value>>()? {
            Some(p) => value::place(p),
            None => None,
        },
        _ => match value::place(v) {
            Some(p) => Some(p),
            None => return Err(fail("ui::map: that is not a place, an object with lat and lon in degrees")),
        },
    };
    Ok(Value::new(Map { middle, zoom: 0, pins: rune::alloc::Vec::new(), track: rune::alloc::Vec::new() })?)
}

fn button(a: &[Value], menu: bool) -> Result2 {
    change(a, |p: &mut Page| {
        let (all, most, what) = if menu {
            (&mut p.menu, page::MENU_MAX, "lines in the menu")
        } else {
            (&mut p.buttons, page::BUTTONS_MAX, "buttons")
        };
        if all.len() >= most {
            return Err(fail(format!("A page can have {most} {what}")));
        }
        all.push((copy(&a[1])?, a[2].clone()));
        Ok(())
    })
}

/// Checks a list of texts to choose from.
fn texts(v: &Value, most: usize, of: &str) -> Result<Value, VmError> {
    let list = items(v)?;
    if let Some(v) = list.iter().find(|v| kind(v) != Kind::Text) {
        return Err(fail(format!("{of}: the list has to hold texts, not {}", name(v))));
    }
    if list.is_empty() || list.len() > most {
        return Err(fail(format!("{of}: the list has to hold 1 to {most} texts")));
    }
    Ok(v.clone())
}

fn style(a: &[Value], new: Style) -> Result2 {
    change(a, |p: &mut Part| match &mut p.0 {
        What::Text(style, _) => {
            *style = new;
            Ok(())
        }
        _ => Err(fail("Only a ui::text can be big, bold or small")),
    })
}

fn stroke<const N: usize>(a: &[Value], f: impl FnOnce([i16; N]) -> Result<Stroke<'static>, VmError>) -> Result2 {
    let mut at = [0; N];
    for (n, v) in at.iter_mut().zip(&a[1..]) {
        *n = int(v).clamp(i16::MIN.into(), i16::MAX.into()) as i16;
    }
    let s = f(at)?;
    ink(a, |w| s.write(w))
}

fn ink(a: &[Value], f: impl FnOnce(&mut Writer<'_>)) -> Result2 {
    let mut b = [0; 640];
    let mut w = Writer::new(&mut b);
    f(&mut w);
    let mut c = a[0].borrow_mut::<Ink>()?;
    let step = w.done().unwrap_or(&[]);
    if c.buf.len() + step.len() > INK_MAX {
        return Err(fail("This drawing has too many steps for one page"));
    }
    c.buf.try_extend_from_slice(step)?;
    Ok(value::unit())
}

use Do::Own;

/// See [`crate::api`].
pub(crate) const API: &[(&str, Do)] = &[
    ("ui::page(title: String, parts: Vec) -> Page", Own(new_page)),
    ("ui::Page::button(text: String, call: fn(s)) -> Page", Own(|_, a| button(a, false))),
    ("ui::Page::menu(text: String, call: fn(s)) -> Page", Own(|_, a| button(a, true))),
    (
        "ui::Page::choice(key: String, values: Vec) -> Page",
        Own(|_, a| {
            let values = texts(&a[2], 100, "Page::choice")?;
            change(a, |p: &mut Page| {
                p.choice = Some((copy(&a[1])?, values));
                Ok(())
            })
        }),
    ),
    (
        "ui::Page::tabs(key: String, texts: Vec) -> Page",
        Own(|_, a| {
            let values = texts(&a[2], page::TABS_MAX, "Page::tabs")?;
            change(a, |p: &mut Page| {
                p.tabs = Some((copy(&a[1])?, values));
                Ok(())
            })
        }),
    ),
    (
        "ui::Page::key(call: fn(s, key)) -> Page",
        Own(|_, a| {
            change(a, |p: &mut Page| {
                p.key = Some(a[1].clone());
                Ok(())
            })
        }),
    ),
    (
        "ui::Page::every(ms: i64, call: fn(s)) -> Page",
        Own(|_, a| {
            change(a, |p: &mut Page| {
                p.every = Some((int(&a[1]).clamp(33, 86_400_000) as u32, a[2].clone()));
                Ok(())
            })
        }),
    ),
    ("ui::list(rows: Vec) -> List", Own(new_list)),
    (
        "ui::List::open(call: fn(s, row)) -> List",
        Own(|_, a| {
            change(a, |l: &mut List| {
                l.open = Some(a[1].clone());
                Ok(())
            })
        }),
    ),
    (
        "ui::List::tick(call: fn(s, row)) -> List",
        Own(|_, a| {
            change(a, |l: &mut List| {
                l.tick = Some(a[1].clone());
                Ok(())
            })
        }),
    ),
    (
        "ui::List::menu(text: String, call: fn(s, row)) -> List",
        Own(|_, a| {
            change(a, |l: &mut List| {
                if l.menu.len() >= page::MENU_MAX {
                    return Err(fail(format!("A row can have {} lines in its menu", page::MENU_MAX)));
                }
                l.menu.push((copy(&a[1])?, a[2].clone()));
                Ok(())
            })
        }),
    ),
    (
        "ui::List::empty(text: String) -> List",
        Own(|_, a| {
            change(a, |l: &mut List| {
                l.empty = copy(&a[1])?;
                Ok(())
            })
        }),
    ),
    ("ui::row(text: any) -> Row", Own(|_, a| Ok(Value::new(row(&a[0])?)?))),
    (
        "ui::Row::sub(text: any) -> Row",
        Own(|_, a| {
            change(a, |r: &mut Row| {
                r.sub = seen_text(&a[1], "Row::sub")?;
                Ok(())
            })
        }),
    ),
    (
        "ui::Row::value(text: any) -> Row",
        Own(|_, a| {
            change(a, |r: &mut Row| {
                r.value = seen_text(&a[1], "Row::value")?;
                Ok(())
            })
        }),
    ),
    (
        "ui::Row::icon(name: String) -> Row",
        Own(|_, a| {
            change(a, |r: &mut Row| {
                r.icon = icon(&a[1])?;
                Ok(())
            })
        }),
    ),
    (
        "ui::Row::ticked(yes: bool) -> Row",
        Own(|_, a| {
            change(a, |r: &mut Row| {
                r.ticked = Some(a[1].as_bool()?);
                Ok(())
            })
        }),
    ),
    (
        "ui::Row::bold() -> Row",
        Own(|_, a| {
            change(a, |r: &mut Row| {
                r.bold = true;
                Ok(())
            })
        }),
    ),
    ("ui::field(label: String, key: String) -> Part", Own(|_, a| part(What::Field(copy(&a[0])?, copy(&a[1])?)))),
    ("ui::number(label: String, key: String) -> Part", Own(|_, a| part(What::Number(copy(&a[0])?, copy(&a[1])?)))),
    ("ui::switch(label: String, key: String) -> Part", Own(|_, a| part(What::Switch(copy(&a[0])?, copy(&a[1])?)))),
    (
        "ui::slider(label: String, key: String, from: i64, to: i64) -> Part",
        Own(|_, a| {
            let [from, to] = [2, 3].map(|i| i32::try_from(int(&a[i])));
            match (from, to) {
                (Ok(from), Ok(to)) if from < to => part(What::Slider(copy(&a[0])?, copy(&a[1])?, from, to)),
                _ => Err(fail("ui::slider: `from` has to be less than `to`")),
            }
        }),
    ),
    (
        "ui::pick(label: String, key: String, values: Vec) -> Part",
        Own(|_, a| part(What::Pick(copy(&a[0])?, copy(&a[1])?, texts(&a[2], 100, "ui::pick")?))),
    ),
    ("ui::text(what: any) -> Part", Own(|_, a| part(What::Text(Style::Plain, seen_text(&a[0], "ui::text")?)))),
    ("ui::Part::big() -> Part", Own(|_, a| style(a, Style::Big))),
    ("ui::Part::bold() -> Part", Own(|_, a| style(a, Style::Bold))),
    ("ui::Part::small() -> Part", Own(|_, a| style(a, Style::Small))),
    ("ui::line() -> Part", Own(|_, _| part(What::Line))),
    (
        "ui::progress(part: number, whole: number) -> Part",
        Own(|_, a| {
            let [n, all] = [0, 1].map(|i| value::number(&a[i]).unwrap_or(0.0));
            part(What::Progress(if all > 0.0 { (n / all * 1000.0).clamp(0.0, 1000.0) as u16 } else { 0 }))
        }),
    ),
    ("ui::map(place: any) -> Map", Own(new_map)),
    (
        "ui::Map::pin(place: Object, text: String) -> Map",
        Own(|_, a| {
            let Some(p) = value::place(&a[1]) else {
                return Err(fail("Map::pin: a place needs lat and lon in degrees"));
            };
            change(a, |m: &mut Map| {
                if m.pins.len() >= PINS_MAX {
                    return Err(fail(format!("A map can have {PINS_MAX} pins")));
                }
                m.pins.try_push((p, copy(&a[2])?))?;
                Ok(())
            })
        }),
    ),
    (
        "ui::Map::track(places: Vec) -> Map",
        Own(|_, a| {
            change(a, |m: &mut Map| {
                let places = items(&a[1])?;
                m.track.clear();
                // Of a long track every n-th place, and always the last.
                let step = places.len().div_ceil(TRACK_MAX).max(1);
                for (i, v) in places.iter().enumerate() {
                    if i % step == 0 || i + 1 == places.len() {
                        let bad = || fail(format!("Map::track: place {i} has no lat and lon in degrees"));
                        m.track.try_push(value::place(v).ok_or_else(bad)?)?;
                    }
                }
                Ok(())
            })
        }),
    ),
    (
        "ui::Map::zoom(n: i64) -> Map",
        Own(|_, a| {
            change(a, |m: &mut Map| {
                m.zoom = int(&a[1]).clamp(1, 20) as u8;
                Ok(())
            })
        }),
    ),
    (
        "ui::canvas(call: fn(s, c)) -> Canvas",
        Own(|_, a| Ok(Value::new(Canvas { draw: a[0].clone(), tap: None, drag: None })?)),
    ),
    (
        "ui::Canvas::tap(call: fn(s, x, y)) -> Canvas",
        Own(|_, a| {
            change(a, |c: &mut Canvas| {
                c.tap = Some(a[1].clone());
                Ok(())
            })
        }),
    ),
    (
        "ui::Canvas::drag(call: fn(s, x, y)) -> Canvas",
        Own(|_, a| {
            change(a, |c: &mut Canvas| {
                c.drag = Some(a[1].clone());
                Ok(())
            })
        }),
    ),
    ("ui::Ink::rect(x: i64, y: i64, w: i64, h: i64)", Own(|_, a| stroke(a, |r| Ok(Stroke::Rect(r))))),
    ("ui::Ink::frame(x: i64, y: i64, w: i64, h: i64)", Own(|_, a| stroke(a, |r| Ok(Stroke::Frame(r))))),
    (
        "ui::Ink::fill(x: i64, y: i64, w: i64, h: i64, fill: i64)",
        Own(|_, a| {
            stroke(a, |[x, y, w, h, n]: [i16; 5]| match u8::try_from(n) {
                Ok(n @ 0..=4) => Ok(Stroke::Fill([x, y, w, h], n)),
                _ => Err(fail("Ink::fill: `fill` has to be from 0, white, to 4, black")),
            })
        }),
    ),
    ("ui::Ink::line(x: i64, y: i64, x2: i64, y2: i64)", Own(|_, a| stroke(a, |r| Ok(Stroke::Line(r))))),
    ("ui::Ink::disc(x: i64, y: i64, r: i64)", Own(|_, a| stroke(a, |r| Ok(Stroke::Disc(r))))),
    ("ui::Ink::ring(x: i64, y: i64, r: i64)", Own(|_, a| stroke(a, |r| Ok(Stroke::Ring(r))))),
    ("ui::Ink::dot(x: i64, y: i64)", Own(|_, a| stroke(a, |r| Ok(Stroke::Dot(r))))),
    (
        "ui::Ink::text(x: i64, y: i64, what: any)",
        Own(|_, a| {
            let [x, y] = [1, 2].map(|i| int(&a[i]).clamp(i16::MIN.into(), i16::MAX.into()) as i16);
            let what = seen(&a[3], "Ink::text")?;
            ink(a, |w| Stroke::Text([x, y], hand_rune_abi::bytes::cut(&what, 200)).write(w))
        }),
    ),
    (
        "ui::Ink::icon(x: i64, y: i64, name: String)",
        Own(|_, a| {
            let n = icon(&a[3])? - 1;
            stroke(&a[..3], |at| Ok(Stroke::Icon(at, n)))
        }),
    ),
    ("ui::Ink::white()", Own(|_, a| stroke::<0>(a, |_| Ok(Stroke::White)))),
    ("ui::Ink::black()", Own(|_, a| stroke::<0>(a, |_| Ok(Stroke::Black)))),
];

// -- the finished page --

/// What belongs to a part that was sent.
pub(crate) enum Bound {
    Nothing,
    /// With the text that the owner saw.
    Field(String, String),
    Number(String, f64),
    Switch(String),
    /// The least and the greatest value.
    Slider(String, i32, i32),
    Pick(String, Vec<String>),
    /// With a number for the content of each row.
    List {
        open: Option<Value>,
        tick: Option<Value>,
        menu: Vec<(Text, Value)>,
        rows: Vec<u32>,
    },
    Map,
    Canvas {
        tap: Option<Value>,
        drag: Option<Value>,
    },
}

/// A page that was sent, from the program's side.
#[derive(Default)]
pub(crate) struct Sent {
    /// Counts the pages of a run.
    pub number: u32,
    /// How many functions had run before it, see `Engine::calls`.
    pub calls: u32,
    pub shape: u32,
    pub place: u32,
    pub tabs: Option<(String, Vec<String>)>,
    pub choice: Option<(String, Vec<String>)>,
    pub buttons: Vec<(Text, Value)>,
    pub menu: Vec<(Text, Value)>,
    pub key: Option<Value>,
    pub every: Option<(u32, Value)>,
    pub parts: Vec<Bound>,
    /// The name of each part, or 0; see [`page::Page::name_of`].
    pub names: Vec<u32>,
}

impl Sent {
    /// The part `i` of an older page, on this one.
    pub fn part_of(&self, old: &Sent, i: usize) -> Option<usize> {
        if old.shape == self.shape {
            return Some(i);
        }
        let name = *old.names.get(i).filter(|n| **n != 0)?;
        let same = |n: &u32| *n == name;
        // Two fields may be for the same place in the state.
        if self.names.get(i).is_some_and(same) { Some(i) } else { self.names.iter().position(same) }
    }
}

/// What was typed into a number field, and the number that it became, so that
/// "1." and an empty field stay as they are while the owner types.
pub(crate) struct Typed {
    pub key: String,
    pub text: String,
    pub value: f64,
}

/// Why a page cannot be shown.
pub(crate) enum Unfit {
    Vm(VmError),
    /// In words.
    App(String),
    /// Something that a drawing function did, already reported.
    Reported,
}

impl<E: Into<VmError>> From<E> for Unfit {
    fn from(e: E) -> Self {
        Unfit::Vm(e.into())
    }
}

/// Runs together what makes up the shape of a page.
#[derive(Clone, Copy)]
struct Mix(u32);

impl Mix {
    fn add(&mut self, b: &[u8]) {
        for b in b {
            self.0 = (self.0 ^ u32::from(*b)).wrapping_mul(0x0100_0193);
        }
        self.0 = (self.0 ^ 0xff).wrapping_mul(0x0100_0193);
    }
}

fn mix(b: &[u8]) -> u32 {
    let mut m = Mix(0x811c_9dc5);
    m.add(b);
    m.0
}

/// A number as a field shows it.
fn figures(v: f64) -> String {
    format!("{v}")
}

/// Writes the page `v` for HandOS. `draw` lets a function draw.
pub(crate) fn write(
    v: &Value,
    head: Head<'_>,
    state: &Value,
    typed: Option<&Typed>,
    w: &mut Writer<'_>,
    draw: &mut dyn FnMut(&Value, Value) -> Result<(), Unfit>,
) -> Result<Sent, Unfit> {
    let Ok(p) = v.borrow_ref::<Page>() else {
        return Err(Unfit::App(format!("`view` has to give a page, like ui::page(\"Title\", []), not {}", name(v))));
    };
    let mut sent = Sent::default();
    let mut shape = Mix(head.place);
    let missing = |key: &str, what: &str| {
        Unfit::App(match value::find(state, key) {
            None => format!("The state has no `{key}`; give it a start value in `start`"),
            Some(v) => format!("`{key}` in the state has to be {what} here, not {}", name(&v)),
        })
    };
    // The head is written once more at the end, when the shape is known.
    let mut head = Head { title: &p.title, ..head };
    let start = w.at();
    head.write(w);

    match &p.tabs {
        Some((key, values)) => {
            let open = value::find(state, key).and_then(|v| v.as_signed().ok());
            let open = open.ok_or_else(|| missing(key, "a whole number"))?;
            let values: Vec<String> = items(values)?.iter().filter_map(text).collect();
            w.u8(values.len() as u8).u8(open.clamp(0, values.len() as i64 - 1) as u8);
            values.iter().for_each(|v| _ = w.text(v));
            shape.add(key.as_bytes());
            sent.tabs = Some((key.as_str().into(), values));
        }
        None => _ = w.u8(0),
    }
    match &p.choice {
        Some((key, values)) => {
            let shown = value::find(state, key).and_then(|v| text(&v));
            let shown = shown.ok_or_else(|| missing(key, "a text"))?;
            let values: Vec<String> = items(values)?.iter().filter_map(text).collect();
            w.u16(values.len() as u16).text(&shown);
            values.iter().for_each(|v| _ = w.text(v));
            shape.add(key.as_bytes());
            sent.choice = Some((key.as_str().into(), values));
        }
        None => _ = w.u16(0),
    }
    for (from, to) in [(&p.buttons, &mut sent.buttons), (&p.menu, &mut sent.menu)] {
        w.u8(from.len() as u8);
        for (text, call) in from {
            w.text(text);
            shape.add(text.as_bytes());
            to.push((Text::try_from(text.as_str())?, call.clone()));
        }
    }
    (sent.key, sent.every) = (p.key.clone(), p.every.clone());

    let parts = items(&p.parts)?;
    w.u16(parts.len() as u16);
    for v in parts.iter() {
        let mut result = Ok(Bound::Nothing);
        w.sized(|w| result = write_part(w, v, state, typed, &mut shape, &missing, draw));
        let bound = result?;
        sent.names.push(name_of(&bound, &sent.parts));
        sent.parts.push(bound);
    }
    sent.names.iter().for_each(|n| _ = w.u32(*n));
    if w.is_full() {
        return Err(Unfit::App(format!("This page is too large: more than {} KB", MESSAGE_MAX / 1024)));
    }
    let end = w.at();
    w.back_to(start);
    (head.shape, sent.shape, sent.place) = (shape.0, shape.0, head.place);
    head.write(w);
    w.forward_to(end);
    Ok(sent)
}

/// Says which part it is, so that it is found again when others come or go:
/// by its place in the state, or as the first, second … list.
fn name_of(b: &Bound, before: &[Bound]) -> u32 {
    let kind = core::mem::discriminant(b);
    let nth = before.iter().filter(|p| core::mem::discriminant(*p) == kind).count().to_string();
    let (kind, of) = match b {
        Bound::Nothing => return 0,
        Bound::Field(key, _) => ("field", key),
        Bound::Number(key, _) => ("number", key),
        Bound::Switch(key) => ("switch", key),
        Bound::Slider(key, ..) => ("slider", key),
        Bound::Pick(key, _) => ("pick", key),
        Bound::List { .. } => ("list", &nth),
        Bound::Map => ("map", &nth),
        Bound::Canvas { .. } => ("canvas", &nth),
    };
    let mut m = Mix(0x811c_9dc5);
    m.add(kind.as_bytes());
    m.add(of.as_bytes());
    m.0.max(1)
}

fn write_part(
    w: &mut Writer<'_>,
    v: &Value,
    state: &Value,
    typed: Option<&Typed>,
    shape: &mut Mix,
    missing: &dyn Fn(&str, &str) -> Unfit,
    draw: &mut dyn FnMut(&Value, Value) -> Result<(), Unfit>,
) -> Result<Bound, Unfit> {
    if let Ok(l) = v.borrow_ref::<List>() {
        shape.add(b"list");
        let rows = items(&l.rows)?;
        let menu = |w: &mut Writer<'_>| l.menu.iter().for_each(|(t, _)| _ = w.text(t));
        let mut marks = Vec::with_capacity(rows.len());
        let flags = (l.open.is_some(), l.tick.is_some());
        page::write_list(w, flags, (l.menu.len() as u8, menu), &l.empty, |w| {
            for r in rows.iter().filter_map(|v| v.borrow_ref::<Row>().ok()) {
                marks.push(mix(r.text.as_bytes()));
                let (text, sub, value) = (&*r.text, &*r.sub, &*r.value);
                page::Row { text, sub, value, icon: r.icon, ticked: r.ticked, bold: r.bold }.write(w);
            }
            marks.len() as u16
        });
        let mut menu = Vec::new();
        for (text, call) in &l.menu {
            menu.push((Text::try_from(text.as_str())?, call.clone()));
        }
        return Ok(Bound::List { open: l.open.clone(), tick: l.tick.clone(), menu, rows: marks });
    }
    if let Ok(m) = v.borrow_ref::<Map>() {
        shape.add(b"map");
        page::write_map(
            w,
            m.middle,
            m.zoom,
            (m.pins.len() as u16, |w| {
                for (p, name) in &m.pins {
                    p.write(w);
                    w.text(name);
                }
            }),
            (m.track.len() as u16, |w| m.track.iter().for_each(|p| p.write(w))),
        );
        return Ok(Bound::Map);
    }
    if let Ok(c) = v.borrow_ref::<Canvas>() {
        shape.add(b"canvas");
        let ink = Value::new(Ink { buf: rune::alloc::Vec::new() })?;
        draw(&c.draw, ink.clone())?;
        let ink = ink.borrow_ref::<Ink>()?;
        page::write_canvas(w, (c.tap.is_some(), c.drag.is_some()), |w| _ = w.raw(&ink.buf));
        return Ok(Bound::Canvas { tap: c.tap.clone(), drag: c.drag.clone() });
    }
    let p = v.borrow_ref::<Part>()?;
    let own = |key: &Text| String::from(key.as_str());
    Ok(match &p.0 {
        What::Text(style, text) => {
            shape.add(b"text");
            page::Part::Text { style: *style, text }.write(w);
            Bound::Nothing
        }
        What::Line => {
            shape.add(b"line");
            page::Part::Line.write(w);
            Bound::Nothing
        }
        What::Progress(n) => {
            shape.add(b"progress");
            page::Part::Progress(*n).write(w);
            Bound::Nothing
        }
        What::Field(label, key) => {
            shape.add(key.as_bytes());
            let now = value::find(state, key).and_then(|v| text(&v)).ok_or_else(|| missing(key, "a text"))?;
            page::Part::Field { label, text: &now }.write(w);
            Bound::Field(own(key), now)
        }
        What::Number(label, key) => {
            shape.add(key.as_bytes());
            let now = value::find(state, key).filter(|v| matches!(kind(v), Kind::Int | Kind::Float));
            let now = now.ok_or_else(|| missing(key, "a number"))?;
            let n = value::number(&now).unwrap_or(0.0);
            let same = typed.filter(|t| t.key == key.as_str() && t.value == n);
            let shown = match same {
                Some(t) => t.text.clone(),
                None => now.as_signed().map_or_else(|_| figures(n), |n| format!("{n}")),
            };
            page::Part::Number { label, text: &shown, decimals: kind(&now) == Kind::Float }.write(w);
            Bound::Number(own(key), n)
        }
        What::Switch(label, key) => {
            shape.add(key.as_bytes());
            let now = value::find(state, key).and_then(|v| v.as_bool().ok());
            page::Part::Switch { label, on: now.ok_or_else(|| missing(key, "true or false"))? }.write(w);
            Bound::Switch(own(key))
        }
        What::Slider(label, key, from, to) => {
            shape.add(key.as_bytes());
            let now = value::find(state, key).and_then(|v| value::whole(&v));
            let now = now.ok_or_else(|| missing(key, "a number"))?;
            let value = now.clamp((*from).into(), (*to).into()) as i32;
            page::Part::Slider { label, from: *from, to: *to, value }.write(w);
            Bound::Slider(own(key), *from, *to)
        }
        What::Pick(label, key, values) => {
            shape.add(key.as_bytes());
            let now = value::find(state, key).and_then(|v| text(&v)).ok_or_else(|| missing(key, "a text"))?;
            let values: Vec<String> = items(values)?.iter().filter_map(text).collect();
            let chosen = values.iter().position(|v| *v == now).map(|i| i as u16);
            page::Part::Pick { label, chosen, values: page::Texts::default() }.write(w);
            w.u16(values.len() as u16);
            values.iter().for_each(|v| _ = w.text(v));
            Bound::Pick(own(key), values)
        }
    })
}
