//! The functions of HandOS for Rune.
//!
//! Each line of [`API`] is a declaration as in the headings of
//! `docs/rune/api`, and what it does. The declaration says how many arguments
//! a function takes and of what kind, and [`install`] makes the checks and
//! the error messages from it, so that they cannot differ from the
//! description. A test compares both.

use crate::engine::Shared;
use crate::ui;
use crate::value::{self, Kind, kind, name};
use crate::{env, json};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::{format, vec::Vec};
use core::future::poll_fn;
use core::task::Poll;
use hand_map::format::LatLon;
use hand_map::geo::{bearing, distance_mm};
use hand_rune_abi::bytes::{Reader, Writer};
use hand_rune_abi::calls::{Call, Permission};
use hand_rune_abi::value::Item;
use rune::runtime::{Function, Memory, VmError};
use rune::{ContextError, Module, Value};

/// How a function is done.
#[derive(Clone, Copy)]
pub(crate) enum Do {
    /// Here.
    Own(fn(&Shared<'_>, &[Value]) -> Result<Value, VmError>),
    /// HandOS does it.
    Host(Call),
    /// HandOS does it, and gives a list in several pieces.
    Records(Call),
    /// Fetches, and then reads the answer.
    Json,
}

use Do::{Host, Own, Records};

macro_rules! records {
    ($($module:literal $all:ident $find:ident $get:ident $add:ident $change:ident $remove:ident;)*) => {
        &[$(
            (concat!($module, "::all() -> Result<Vec>"), Records(Call::$all)),
            (concat!($module, "::find(text: String) -> Result<Vec>"), Records(Call::$find)),
            (concat!($module, "::get(id: i64) -> Result<Option<Object>>"), Host(Call::$get)),
            (concat!($module, "::add(record: Object) -> Result<i64>"), Host(Call::$add)),
            (concat!($module, "::change(record: Object) -> Result<()>"), Host(Call::$change)),
            (concat!($module, "::remove(id: i64) -> Result<()>"), Host(Call::$remove)),
        )*]
    };
}

type Line = (&'static str, Do);

/// The kinds of records have the same functions.
const RECORDS: &[Line] = records! {
    "calendar" CalendarAll CalendarFind CalendarGet CalendarAdd CalendarChange CalendarRemove;
    "contacts" ContactsAll ContactsFind ContactsGet ContactsAdd ContactsChange ContactsRemove;
    "tasks" TasksAll TasksFind TasksGet TasksAdd TasksChange TasksRemove;
    "notes" NotesAll NotesFind NotesGet NotesAdd NotesChange NotesRemove;
};

/// All others.
const API: &[Line] = &[
    ("calendar::day(day: i64) -> Result<Vec>", Records(Call::CalendarDay)),
    ("buzz::tick()", Own(|s, _| inform(s, Call::BuzzPlay, 1, |w| _ = w.item(Item::List(1)).item(Item::Int(12))))),
    ("buzz::play(times: Vec)", Host(Call::BuzzPlay)),
    ("clip::get() -> Option<String>", Host(Call::ClipGet)),
    ("clip::set(text: String)", Host(Call::ClipSet)),
    ("clock::now() -> i64", Own(|s, _| Ok(s.port.clock().into()))),
    ("clock::today() -> i64", Own(|s, _| Ok(day_of(s.port.clock()).into()))),
    ("clock::parts(time: i64) -> Object", Own(|_, a| parts(int(&a[0])))),
    ("clock::time(year: i64, month: i64, day: i64, hour: i64, minute: i64) -> i64", Own(|_, a| time(a))),
    ("clock::day(time: i64) -> i64", Own(|_, a| Ok(day_of(int(&a[0])).into()))),
    ("clock::hm(time: i64) -> String", Own(|s, a| Ok(Value::try_from(hm(int(&a[0]), s.hours24).as_str())?))),
    ("clock::date(day: i64) -> String", Host(Call::ClockDate)),
    ("clock::length(seconds: i64) -> String", Own(|_, a| Ok(Value::try_from(length(int(&a[0])).as_str())?))),
    ("clock::alarm(time: i64, text: String)", Host(Call::ClockAlarm)),
    ("clock::cancel()", Host(Call::ClockCancel)),
    ("clock::wake(time: i64) -> Result<()>", Host(Call::ClockWake)),
    ("device::battery() -> i64", Host(Call::DeviceBattery)),
    ("device::random(from: i64, to: i64) -> i64", Own(|s, a| Ok(s.random(int(&a[0]), int(&a[1])).into()))),
    ("device::has(part: String) -> bool", Host(Call::DeviceHas)),
    ("async files::open() -> Option<Object>", Host(Call::FilesOpen)),
    ("async files::save(name: String, text: String) -> bool", Host(Call::FilesSave)),
    ("async files::folder() -> Option<Object>", Host(Call::FilesFolder)),
    ("async files::read(name: String) -> Result<String>", Host(Call::FilesRead)),
    ("async gps::here() -> Result<Place>", Host(Call::GpsHere)),
    ("gps::last() -> Option<Place>", Host(Call::GpsLast)),
    ("async http::get(url: String) -> Result<Object>", Host(Call::HttpGet)),
    ("async http::post(url: String, body: String) -> Result<Object>", Host(Call::HttpPost)),
    ("async http::json(url: String) -> Result<any>", Do::Json),
    ("map::show(place: Place, text: String)", Host(Call::MapShow)),
    ("map::far(a: Place, b: Place) -> f64", Own(|_, a| Ok(way(a).0.into()))),
    ("map::bearing(a: Place, b: Place) -> f64", Own(|_, a| Ok(way(a).1.into()))),
    ("async messages::write(to: String, text: String) -> bool", Host(Call::MessagesWrite)),
    ("async mic::record(seconds: i64) -> Result<String>", Host(Call::MicRecord)),
    ("motion::now() -> Object", Host(Call::MotionNow)),
    ("motion::steps() -> i64", Host(Call::MotionSteps)),
    ("nav::open(view: fn(s))", Own(|s, a| s.open(&a[0], None))),
    ("nav::open_with(view: fn(s, value), value: any)", Own(|s, a| s.open(&a[0], Some(&a[1])))),
    ("nav::back()", Own(|s, _| s.back())),
    ("nav::app(name: String)", Host(Call::NavApp)),
    ("sound::beep(hertz: i64, ms: i64)", Host(Call::SoundBeep)),
    ("sound::play(name: String)", Host(Call::SoundPlay)),
    ("store::get(name: String) -> Option<any>", Host(Call::StoreGet)),
    ("store::set(name: String, value: any)", Host(Call::StoreSet)),
    ("store::remove(name: String)", Host(Call::StoreRemove)),
    ("store::names() -> Vec", Host(Call::StoreNames)),
    ("store::read(name: String) -> Option<String>", Host(Call::StoreRead)),
    ("store::write(name: String, text: String)", Host(Call::StoreWrite)),
    ("async ui::ask(question: String, verb: String) -> bool", Host(Call::UiAsk)),
    ("async ui::input(label: String, text: String) -> Option<String>", Host(Call::UiInput)),
    ("ui::toast(text: String)", Host(Call::UiToast)),
    ("ui::banner(text: String)", Host(Call::UiBanner)),
    ("ui::badge(n: i64)", Host(Call::UiBadge)),
];

/// All declarations and the permission that each asks for.
pub fn declarations() -> impl Iterator<Item = (&'static str, Option<Permission>)> {
    let all = API.iter().chain(RECORDS).chain(ui::API);
    all.map(|(line, what)| (*line, asks(*what)))
}

fn asks(what: Do) -> Option<Permission> {
    match what {
        Host(c) | Records(c) => c.asks(),
        Do::Json => Call::HttpGet.asks(),
        Own(_) => None,
    }
}

/// The kind of an argument, by its name in the declaration.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Takes {
    Any,
    Int,
    Number,
    Bool,
    Text,
    List,
    Object,
    Place,
    Function,
}

impl Takes {
    fn of(s: &str) -> Self {
        match s {
            "i64" => Takes::Int,
            "f64" | "number" => Takes::Number,
            "bool" => Takes::Bool,
            "String" => Takes::Text,
            "Vec" => Takes::List,
            "Object" => Takes::Object,
            "Place" => Takes::Place,
            s if s.starts_with("fn") => Takes::Function,
            _ => Takes::Any,
        }
    }

    fn fits(self, v: &Value) -> bool {
        let k = kind(v);
        match self {
            Takes::Any => true,
            Takes::Int => k == Kind::Int,
            Takes::Number => matches!(k, Kind::Int | Kind::Float),
            Takes::Bool => k == Kind::Bool,
            Takes::Text => k == Kind::Text,
            Takes::List => k == Kind::List,
            Takes::Object => k == Kind::Object,
            Takes::Place => value::place(v).is_some(),
            Takes::Function => k == Kind::Function,
        }
    }

    fn words(self) -> &'static str {
        match self {
            Takes::Any => "a value",
            Takes::Int => "a whole number",
            Takes::Number => "a number",
            Takes::Bool => "true or false",
            Takes::Text => "a text",
            Takes::List => "a list",
            Takes::Object => "an object",
            Takes::Place => "a place, an object with lat and lon in degrees",
            Takes::Function => "the name of a function",
        }
    }
}

/// What a function gives, as far as it matters here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Gives {
    /// A refusal becomes an `Err`.
    Result,
    /// A refusal of a permission becomes a `None`.
    Option,
    /// Cancelled is false, and so is a refusal of a permission.
    Bool,
    /// Anything else: a refusal ends the handler and is shown.
    Plain,
}

/// A declaration, taken apart.
pub(crate) struct Declared {
    /// `ui::page`, or `ui::Page::button`.
    pub path: &'static str,
    waits: bool,
    gives: Gives,
    takes: Box<[(&'static str, Takes)]>,
    /// Of drawing functions, which take decimal numbers as well.
    rounds: bool,
}

impl Declared {
    pub fn read(line: &'static str) -> Self {
        let (waits, rest) = line.strip_prefix("async ").map_or((false, line), |r| (true, r));
        let (path, rest) = rest.split_once('(').unwrap_or((rest, ")"));
        let (args, gives) = match rest.rsplit_once(") -> ") {
            Some((args, gives)) => (args, gives),
            None => (rest.strip_suffix(')').unwrap_or(rest), ""),
        };
        let mut takes = Vec::new();
        let (mut start, mut inside) = (0, 0);
        // Commas also stand inside `fn(s, x, y)`.
        for (i, c) in args.char_indices().chain([(args.len(), ',')]) {
            match c {
                '(' => inside += 1,
                ')' => inside -= 1,
                ',' if inside == 0 => {
                    if let Some((name, of)) = args[start..i].split_once(':') {
                        takes.push((name.trim(), Takes::of(of.trim())));
                    }
                    start = i + 1;
                }
                _ => {}
            }
        }
        let gives = match gives {
            "bool" => Gives::Bool,
            g if g.starts_with("Result<") => Gives::Result,
            g if g.starts_with("Option<") => Gives::Option,
            _ => Gives::Plain,
        };
        Self { path, waits, gives, takes: takes.into(), rounds: path.starts_with("ui::Ink::") }
    }

    /// The type and the name of a function that belongs to one.
    pub fn method(&self) -> Option<(&'static str, &'static str)> {
        let (of, name) = self.path.rsplit_once("::")?;
        let of = of.rsplit_once("::")?.1;
        Some((of, name))
    }

    /// Checks the arguments, without the value that a method belongs to.
    fn check(&self, args: &mut [Value]) -> Result<(), VmError> {
        let short = self.path.strip_prefix("ui::Ink").or(self.path.strip_prefix("ui::")).unwrap_or(self.path);
        if args.len() != self.takes.len() {
            let names: Vec<_> = self.takes.iter().map(|t| t.0).collect();
            let (n, names) = (args.len(), names.join(", "));
            return Err(fail(format!("{short}({names}) was called with {n} arguments")));
        }
        for (v, (arg, takes)) in args.iter_mut().zip(&self.takes) {
            if self.rounds
                && *takes == Takes::Int
                && let Ok(f) = v.as_float()
            {
                *v = value::round(f).into();
            }
            if !takes.fits(v) {
                return Err(fail(format!("{short}: `{arg}` has to be {}, not {}", takes.words(), name(v))));
            }
        }
        Ok(())
    }
}

/// An error that stops the program, with the place in it.
pub(crate) fn fail(why: impl Into<String>) -> VmError {
    VmError::panic(why.into())
}

fn int(v: &Value) -> i64 {
    v.as_signed().unwrap_or_default()
}

/// The modules with everything.
pub(crate) fn modules() -> Result<Vec<Module>, ContextError> {
    let mut all: Vec<(&str, Module)> = Vec::new();
    let mut ui = ui::module()?;
    for (line, what) in API.iter().chain(RECORDS).chain(ui::API) {
        let d = Declared::read(line);
        let (module, name) = d.path.split_once("::").unwrap_or(("", d.path));
        if module == "ui" {
            add(&mut ui, d, *what)?;
            continue;
        }
        let i = match all.iter().position(|m| m.0 == module) {
            Some(i) => i,
            None => {
                all.push((module, Module::with_crate(module)?));
                all.len() - 1
            }
        };
        debug_assert!(!name.contains("::"));
        add(&mut all[i].1, d, *what)?;
    }
    Ok(all.into_iter().map(|m| m.1).chain([ui]).collect())
}

fn add(m: &mut Module, d: Declared, what: Do) -> Result<(), ContextError> {
    let method = d.method();
    let name = d.path.rsplit("::").next().unwrap_or(d.path);
    let handler = move |memory: &mut dyn Memory, addr, n, out| {
        let mut args: Vec<Value> = memory.slice_at(addr, n)?.to_vec();
        let own = usize::from(method.is_some()).min(args.len());
        // As a handler, `button("Done", nav::back)`, it gets the state.
        if d.path != "nav::back" {
            d.check(&mut args[own..])?;
        }
        let result = env::shared(|s| perform(s, &d, what, &args));
        let result = result.unwrap_or_else(|| Err(fail("This function needs a running app")))?;
        memory.store(out, result)?;
        Ok(())
    };
    let f = m.raw_function(name, handler);
    match method {
        Some((of, _)) => ui::associate(f, of)?,
        None => _ = f.build()?,
    }
    Ok(())
}

fn perform(s: &Shared<'_>, d: &Declared, what: Do, args: &[Value]) -> Result<Value, VmError> {
    match what {
        Own(f) => f(s, args),
        Records(call) => records(s, d, call, args),
        Host(call) if !replies(call) => inform(s, call, args.len(), |w| _ = write(w, args)),
        Host(call) if d.waits => {
            let sent = arguments(d, args)?;
            later(call, d.gives, false, sent)
        }
        Do::Json => later(Call::HttpGet, d.gives, true, arguments(d, args)?),
        Host(call) => {
            if let Some(why) = forbidden(s, call)? {
                return refused(s, d.gives, &why);
            }
            let sent = arguments(d, args)?;
            let reply = s.ask(call, args.len(), |w| _ = w.raw(&sent))?;
            finish(s, d.gives, false, &reply)
        }
    }
}

/// A call that only tells something. The first of each kind waits for the
/// answer, to learn whether this HandOS can do it; the others do not, so that a
/// game that buzzes is not held up.
fn inform(s: &Shared<'_>, call: Call, args: usize, f: impl FnOnce(&mut Writer<'_>)) -> Result<Value, VmError> {
    let bit = 1u128.checked_shl(call as u32).unwrap_or(0);
    if call == Call::UiToast || s.can.get() & bit != 0 {
        return s.tell(call, args, f);
    }
    let reply = s.ask(call, args, f)?;
    let v = finish(s, Gives::Plain, false, &reply)?;
    s.can.set(s.can.get() | bit);
    Ok(v)
}

/// Calls that only tell something.
fn replies(c: Call) -> bool {
    !matches!(c, Call::UiToast | Call::BuzzPlay | Call::SoundBeep | Call::UiBanner | Call::UiBadge)
}

fn write(w: &mut Writer<'_>, args: &[Value]) -> Result<(), String> {
    args.iter().try_for_each(|a| value::write(w, a))
}

/// The arguments as they are sent. A place is sent as two numbers.
fn arguments(d: &Declared, args: &[Value]) -> Result<Vec<u8>, VmError> {
    let mut buf = alloc::vec![0; hand_rune_abi::msg::MESSAGE_MAX - 64];
    let mut w = Writer::new(&mut buf);
    for (v, (name, takes)) in args.iter().zip(&d.takes) {
        if *takes == Takes::Place
            && let Some(p) = value::place(v)
        {
            let (lat, lon) = p.degrees();
            w.item(Item::Float(lat)).item(Item::Float(lon));
        } else {
            value::write(&mut w, v).map_err(|why| fail(format!("{}: `{name}`: {why}", d.path)))?;
        }
    }
    let Some(len) = w.done().map(<[u8]>::len) else {
        return Err(fail(format!("{}: that is too long", d.path)));
    };
    buf.truncate(len);
    Ok(buf)
}

/// What *permit* is asked: the permission, for what, and for which function.
fn ask_for(w: &mut Writer<'_>, p: Permission, what: &str, call: Call) {
    w.item(Item::Int(p as i64)).item(Item::Text(what)).item(Item::Int(call as i64));
}

/// Why it is not allowed; asks the owner if they never said. This holds up the
/// program, and nothing else.
fn forbidden(s: &Shared<'_>, call: Call) -> Result<Option<String>, VmError> {
    let Some(p) = call.asks() else { return Ok(None) };
    if s.granted.get().has(p) {
        return Ok(None);
    }
    let reply = s.ask(Call::Permit, 3, |w| ask_for(w, p, "", call))?;
    let r = &mut Reader::new(&reply);
    Ok(match (r.item(), r.item()) {
        (Some(Item::Ok), Some(Item::Bool(true))) => {
            s.granted.set(s.granted.get().with(p));
            None
        }
        (Some(Item::Err), Some(Item::Text(why))) => Some(why.into()),
        _ => Some(hand_rune_abi::host::REFUSED.into()),
    })
}

/// What a refusal becomes.
fn refused(s: &Shared<'_>, gives: Gives, why: &str) -> Result<Value, VmError> {
    match gives {
        Gives::Result => Ok(Value::try_from(Err::<Value, Value>(Value::try_from(why)?))?),
        Gives::Option if why == hand_rune_abi::host::REFUSED => Ok(Value::try_from(None::<Value>)?),
        Gives::Bool if why == hand_rune_abi::host::REFUSED => Ok(false.into()),
        _ => Err(s.refuse(why)),
    }
}

/// Makes the value of a function from HandOS's reply, which is always `Ok`
/// or `Err`.
fn finish(s: &Shared<'_>, gives: Gives, json: bool, reply: &[u8]) -> Result<Value, VmError> {
    let r = &mut Reader::new(reply);
    let damaged = || fail("HandOS gave an answer that makes no sense");
    match r.item() {
        Some(Item::Ok) => {}
        Some(Item::Err) => return refused(s, gives, r.string().unwrap_or("That did not work")),
        _ => return Err(damaged()),
    }
    if json {
        let (mut status, mut text) = (0, "");
        let sound = r.record(|key, mut v| match key {
            "status" => status = v.int().unwrap_or(0),
            "text" => text = v.string().unwrap_or(""),
            _ => {}
        });
        sound.ok_or_else(damaged)?;
        if !(200..300).contains(&status) {
            return refused(s, gives, &format!("The server answered with {status}"));
        }
        return match json::read(text) {
            Ok(v) => Ok(Value::try_from(Ok::<Value, Value>(v))?),
            Err(json::Bad::Json(at)) => refused(s, gives, &format!("The answer is not JSON, at byte {at}")),
            Err(json::Bad::Memory(e)) => Err(e.into()),
        };
    }
    let v = value::read(r)?.ok_or_else(damaged)?;
    match gives {
        Gives::Result => Ok(Value::try_from(Ok::<Value, Value>(v))?),
        Gives::Bool => Ok(v.as_bool().unwrap_or(false).into()),
        _ => Ok(v),
    }
}

/// A list of records comes in as many pieces as it needs.
fn records(s: &Shared<'_>, d: &Declared, call: Call, args: &[Value]) -> Result<Value, VmError> {
    if let Some(why) = forbidden(s, call)? {
        return refused(s, d.gives, &why);
    }
    let sent = arguments(d, args)?;
    let mut all = rune::alloc::Vec::new();
    let mut from = 0;
    while from >= 0 {
        let reply = s.ask(call, args.len() + 1, |w| _ = w.item(Item::Int(from)).raw(&sent))?;
        let r = &mut Reader::new(&reply);
        let next = match (r.item(), r.item()) {
            (Some(Item::Ok), Some(Item::Tuple(2))) => r.int(),
            _ => return finish(s, d.gives, false, &reply),
        };
        let list = value::read(r)?;
        let (Some(next), Some(list)) = (next, list) else {
            return Err(fail("HandOS gave a list that makes no sense"));
        };
        let list: value::List = rune::from_value(list)?;
        for v in list.into_inner() {
            all.try_push(v)?;
        }
        // Always ahead, or this has no end.
        from = if next > from { next } else { -1 };
    }
    Ok(Value::try_from(Ok::<Value, Value>(Value::vec(all)?))?)
}

/// A value to wait for with `.await`. It asks for permission first.
fn later(call: Call, gives: Gives, json: bool, sent: Vec<u8>) -> Result<Value, VmError> {
    let args = core::cell::Cell::new(Some(sent));
    // Rune wants functions that could be called from several threads.
    struct Once(core::cell::Cell<Option<Vec<u8>>>);
    // SAFETY: a program and all its values stay on one thread, see `env`.
    unsafe impl Sync for Once {}
    let args = Once(args);
    let f = Function::new(move || {
        let args = &args;
        let sent = args.0.take();
        async move { wait_for(call, gives, json, sent.unwrap_or_default()).await }
    })?;
    f.call::<Value>(())
}

async fn wait_for(call: Call, gives: Gives, json: bool, sent: Vec<u8>) -> Result<Value, VmError> {
    let none = || fail("This function needs a running app");
    let with = |f: &dyn Fn(&Shared<'_>) -> Result<Value, VmError>| env::shared(f).ok_or_else(none)?;
    if let Some(p) = call.asks() {
        let known = p != Permission::Http && env::shared(|s| s.granted.get().has(p)).unwrap_or(false);
        if !known {
            let what = if p == Permission::Http { Reader::new(&sent).string().unwrap_or("") } else { "" };
            let number =
                env::shared(|s| s.send(Call::Permit, true, 3, |w| ask_for(w, p, what, call))).ok_or_else(none)??;
            let reply = answer(number).await;
            let r = &mut Reader::new(&reply);
            match (r.item(), r.item()) {
                (Some(Item::Ok), Some(Item::Bool(true))) => {
                    if p != Permission::Http {
                        _ = env::shared(|s| s.granted.set(s.granted.get().with(p)));
                    }
                }
                (Some(Item::Err), Some(Item::Text(why))) => return with(&|s| refused(s, gives, why)),
                _ => return with(&|s| refused(s, gives, hand_rune_abi::host::REFUSED)),
            }
        }
    }
    let count = {
        let mut r = Reader::new(&sent);
        core::iter::from_fn(|| if r.is_empty() { None } else { r.skip() }).count()
    };
    let number = env::shared(|s| s.send(call, true, count, |w| _ = w.raw(&sent))).ok_or_else(none)??;
    drop(sent);
    let reply = answer(number).await;
    if matches!(call.asks(), Some(Permission::Files | Permission::Messages)) {
        let r = &mut Reader::new(&reply);
        if let (Some(Item::Err), Some(Item::Text(why))) = (r.item(), r.item())
            && why != hand_rune_abi::host::CANNOT
        {
            return with(&|s| not_done(s, gives, why));
        }
    }
    with(&|s| finish(s, gives, json, &reply))
}

/// What the owner would have done was not possible, as with a text that is too
/// long. They read why, and the program goes on as after Cancel.
fn not_done(s: &Shared<'_>, gives: Gives, why: &str) -> Result<Value, VmError> {
    if matches!(gives, Gives::Option | Gives::Bool) && !s.only_reads() {
        s.tell(Call::UiToast, 1, |w| _ = w.item(Item::Text(why)))?;
        return refused(s, gives, hand_rune_abi::host::REFUSED);
    }
    refused(s, gives, why)
}

/// Waits for a reply. The engine looks at every handler whenever one arrives.
async fn answer(number: u32) -> Vec<u8> {
    poll_fn(|cx| env::shared(|s| s.poll_reply(number, cx)).unwrap_or(Poll::Pending)).await
}

// -- time --

const DAY: i64 = 86_400;

pub(crate) fn day_of(time: i64) -> i64 {
    time.div_euclid(DAY)
}

/// Year, month and day of a day since 1970, by the usual way of counting
/// from the first of March in eras of 400 years.
pub(crate) fn date(day: i64) -> (i64, i64, i64) {
    let z = day.saturating_add(719_468);
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month, doy - (153 * mp + 2) / 5 + 1)
}

pub(crate) fn day_number(year: i64, month: i64, day: i64) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

fn parts(time: i64) -> Result<Value, VmError> {
    let (day, s) = (day_of(time), time.rem_euclid(DAY));
    let (year, month, d) = date(day);
    value::object([
        ("year", year.into()),
        ("month", month.into()),
        ("day", d.into()),
        ("hour", (s / 3600).into()),
        ("minute", (s / 60 % 60).into()),
        ("second", (s % 60).into()),
        ("weekday", ((day + 3).rem_euclid(7) + 1).into()),
    ])
}

fn time(a: &[Value]) -> Result<Value, VmError> {
    let [year, month, day, hour, minute] = [0, 1, 2, 3, 4].map(|i| int(&a[i]));
    // A day or an hour too many runs on into the next, which helps with
    // "in 40 days"; a year out of reach is a mistake.
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) {
        return Err(fail(format!("clock::time: there is no month {month} of {year}")));
    }
    if [day, hour, minute].iter().any(|n| n.unsigned_abs() > 10_000_000) {
        return Err(fail("clock::time: that is too far away"));
    }
    Ok((day_number(year, month, 1) * DAY + (day - 1) * DAY + hour * 3600 + minute * 60).into())
}

pub(crate) fn hm(time: i64, hours24: bool) -> String {
    let m = time.rem_euclid(DAY) / 60;
    let (h, m) = (m / 60, m % 60);
    if hours24 {
        format!("{h:02}:{m:02}")
    } else {
        format!("{}:{m:02}{}", (h + 11) % 12 + 1, if h < 12 { 'a' } else { 'p' })
    }
}

fn length(seconds: i64) -> String {
    let (sign, s) = (if seconds < 0 { "-" } else { "" }, seconds.unsigned_abs());
    if s < 3600 {
        format!("{sign}{}:{:02}", s / 60, s % 60)
    } else {
        format!("{sign}{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    }
}

// -- places --

/// Metres, and the direction in degrees, from one place to another.
fn way(a: &[Value]) -> (f64, f64) {
    let (Some(a), Some(b)) = (value::place(&a[0]), value::place(&a[1])) else { return (0.0, 0.0) };
    let [a, b] = [a, b].map(|p| LatLon { lat: p.lat, lon: p.lon });
    (distance_mm(a, b) as f64 / 1000.0, f64::from(bearing(a, b)) / 100.0)
}
