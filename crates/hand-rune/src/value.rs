//! Between Rune's values and the plain data of `hand_rune_abi::value`.

use alloc::string::String;
use alloc::{format, vec::Vec};
use hand_rune_abi::bytes::{Reader, Writer};
use hand_rune_abi::page::Place;
use hand_rune_abi::value::{Item, MAX_DEPTH};
use rune::runtime::{Bytes, Function, Object, OwnedTuple, VmError};
use rune::{ToValue, TypeHash, Value};

pub(crate) type Text = rune::alloc::String;
pub(crate) type List = rune::runtime::Vec;

/// What a value is, without its content.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    Unit,
    Bool,
    Int,
    Float,
    Char,
    Text,
    Bytes,
    List,
    Tuple,
    Object,
    Option,
    Result,
    Function,
    Other,
}

pub(crate) fn kind(v: &Value) -> Kind {
    let hash = v.type_hash();
    let is = |h: rune::Hash| h == hash;
    if is(i64::HASH) {
        Kind::Int
    } else if is(f64::HASH) {
        Kind::Float
    } else if is(Text::HASH) {
        Kind::Text
    } else if is(bool::HASH) {
        Kind::Bool
    } else if is(Object::HASH) {
        Kind::Object
    } else if is(List::HASH) {
        Kind::List
    } else if is(Function::HASH) {
        Kind::Function
    } else if is(Option::<Value>::HASH) {
        Kind::Option
    } else if is(Result::<Value, Value>::HASH) {
        Kind::Result
    } else if is(OwnedTuple::HASH) {
        if v.borrow_tuple_ref().is_ok_and(|t| t.is_empty()) { Kind::Unit } else { Kind::Tuple }
    } else if is(<()>::HASH) {
        Kind::Unit
    } else if is(char::HASH) {
        Kind::Char
    } else if is(Bytes::HASH) {
        Kind::Bytes
    } else {
        Kind::Other
    }
}

/// For error messages.
pub(crate) fn name(v: &Value) -> String {
    match kind(v) {
        Kind::Unit => "nothing".into(),
        Kind::Bool => "true or false".into(),
        Kind::Int => "a whole number".into(),
        Kind::Float => "a decimal number".into(),
        Kind::Char => "a letter".into(),
        Kind::Text => "a text".into(),
        Kind::Bytes => "bytes".into(),
        Kind::List => "a list".into(),
        Kind::Tuple => "a tuple".into(),
        Kind::Object => "an object".into(),
        Kind::Option => "an Option".into(),
        Kind::Result => "a Result".into(),
        Kind::Function => "a function".into(),
        Kind::Other => format!("{}", v.type_info()),
    }
}

/// `()`.
pub(crate) fn unit() -> Value {
    ().to_value().unwrap_or_else(|_| Value::empty())
}

pub(crate) fn text(v: &Value) -> Option<String> {
    v.borrow_string_ref().ok().map(|s| String::from(&*s))
}

/// Any value as a text on the screen: as `{}` prints it, or `{:?}` where Rune
/// has no other form.
pub(crate) fn shown(v: &Value) -> String {
    match kind(v) {
        Kind::Text => text(v).unwrap_or_default(),
        Kind::Char => v.as_char().map(String::from).unwrap_or_default(),
        Kind::Unit => String::new(),
        _ => format!("{v:?}"),
    }
}

pub(crate) fn number(v: &Value) -> Option<f64> {
    v.as_float().ok().or_else(|| v.as_signed().ok().map(|n| n as f64))
}

/// A whole number, also from a decimal one, which is rounded.
pub(crate) fn whole(v: &Value) -> Option<i64> {
    v.as_signed().ok().or_else(|| v.as_float().ok().map(round))
}

pub(crate) fn round(v: f64) -> i64 {
    (if v < 0.0 { v - 0.5 } else { v + 0.5 }) as i64
}

/// The place in an object with `lat` and `lon`.
pub(crate) fn place(v: &Value) -> Option<Place> {
    let o = v.borrow_ref::<Object>().ok()?;
    Place::from_degrees(number(o.get("lat")?)?, number(o.get("lon")?)?)
}

/// Writes plain data.
///
/// # Errors
///
/// In words, with the path to what is not plain data.
pub(crate) fn write(w: &mut Writer<'_>, v: &Value) -> Result<(), String> {
    write_at(w, v, 0).map_err(|(mut path, why)| {
        path.reverse();
        if path.is_empty() { why } else { format!("{}: {why}", path.join(".")) }
    })
}

fn write_at(w: &mut Writer<'_>, v: &Value, depth: u32) -> Result<(), (Vec<String>, String)> {
    let plain = |why: String| (Vec::new(), why);
    let busy = |_| plain("is in use".into());
    if depth > MAX_DEPTH {
        return Err(plain("nests too deeply, or contains itself".into()));
    }
    let count = |n: usize| u16::try_from(n).map_err(|_| plain("has too many entries".into()));
    let inside = |w: &mut Writer<'_>, key: &dyn Fn() -> String, v: &Value| {
        write_at(w, v, depth + 1).map_err(|(mut path, why)| {
            path.push(key());
            (path, why)
        })
    };
    match kind(v) {
        Kind::Unit => _ = w.item(Item::Unit),
        Kind::Bool => _ = w.item(Item::Bool(v.as_bool().unwrap_or_default())),
        Kind::Int => _ = w.item(Item::Int(v.as_signed().unwrap_or_default())),
        Kind::Float => _ = w.item(Item::Float(v.as_float().unwrap_or_default())),
        Kind::Char => _ = w.item(Item::Char(v.as_char().unwrap_or_default())),
        Kind::Text => _ = w.item(Item::Text(&v.borrow_string_ref().map_err(|_| plain("is in use".into()))?)),
        Kind::Bytes => _ = w.item(Item::Bytes(&v.borrow_ref::<Bytes>().map_err(busy)?)),
        Kind::List => {
            let list = v.borrow_ref::<List>().map_err(busy)?;
            w.item(Item::List(count(list.len())?));
            for (i, v) in list.iter().enumerate() {
                inside(w, &|| format!("{i}"), v)?;
            }
        }
        Kind::Tuple => {
            let t = v.borrow_tuple_ref().map_err(busy)?;
            w.item(Item::Tuple(count(t.len())?));
            for (i, v) in t.iter().enumerate() {
                inside(w, &|| format!("{i}"), v)?;
            }
        }
        Kind::Object => {
            let o = v.borrow_ref::<Object>().map_err(busy)?;
            w.item(Item::Record(count(o.len())?));
            for (key, v) in o.iter() {
                w.text(key);
                inside(w, &|| key.as_str().into(), v)?;
            }
        }
        Kind::Option => match &*v.borrow_ref::<Option<Value>>().map_err(busy)? {
            Some(v) => {
                w.item(Item::Some);
                write_at(w, v, depth + 1)?;
            }
            None => _ = w.item(Item::None),
        },
        Kind::Result => {
            let r = v.borrow_ref::<Result<Value, Value>>().map_err(busy)?;
            let (tag, v) = match &*r {
                Ok(v) => (Item::Ok, v),
                Err(v) => (Item::Err, v),
            };
            w.item(tag);
            write_at(w, v, depth + 1)?;
        }
        Kind::Function | Kind::Other => {
            return Err(plain(format!("is {}, and only plain data can be kept", name(v))));
        }
    }
    Ok(())
}

/// Reads plain data. `Ok(None)` if it is damaged, an error if the memory does
/// not suffice.
pub(crate) fn read(r: &mut Reader<'_>) -> Result<Option<Value>, rune::alloc::Error> {
    read_at(r, 0)
}

fn read_at(r: &mut Reader<'_>, depth: u32) -> Result<Option<Value>, rune::alloc::Error> {
    macro_rules! some {
        ($e:expr) => {
            match $e {
                Some(v) => v,
                None => return Ok(None),
            }
        };
    }
    if depth > MAX_DEPTH {
        return Ok(None);
    }
    Ok(Some(match some!(r.item()) {
        Item::Unit => unit(),
        Item::Bool(v) => v.into(),
        Item::Int(v) => v.into(),
        Item::Float(v) => v.into(),
        Item::Char(v) => v.into(),
        Item::Text(s) => Value::try_from(s)?,
        Item::Bytes(b) => Value::try_from(Bytes::from_slice(b)?)?,
        tag @ (Item::List(n) | Item::Tuple(n)) => {
            // Not `n` at once: a damaged count must not take the memory.
            let mut v = rune::alloc::Vec::new();
            for _ in 0..n {
                v.try_push(some!(read_at(r, depth + 1)?))?;
            }
            if matches!(tag, Item::List(_)) { Value::vec(v)? } else { Value::tuple(v)? }
        }
        Item::Record(n) => {
            let mut o = Object::new();
            for _ in 0..n {
                let key = Text::try_from(some!(r.text()))?;
                o.insert(key, some!(read_at(r, depth + 1)?))?;
            }
            Value::try_from(o)?
        }
        Item::None => Value::try_from(None::<Value>)?,
        Item::Some => Value::try_from(Some(some!(read_at(r, depth + 1)?)))?,
        Item::Ok => Value::try_from(Ok::<Value, Value>(some!(read_at(r, depth + 1)?)))?,
        Item::Err => Value::try_from(Err::<Value, Value>(some!(read_at(r, depth + 1)?)))?,
    }))
}

/// An object of `N` numbers or texts.
pub(crate) fn object<const N: usize>(pairs: [(&str, Value); N]) -> Result<Value, VmError> {
    let mut o = Object::new();
    for (k, v) in pairs {
        o.insert(Text::try_from(k)?, v)?;
    }
    Ok(Value::try_from(o)?)
}

/// What `key` names in the state: `bill`, or `habits.3.name`.
pub(crate) fn find(state: &Value, key: &str) -> Option<Value> {
    key.split('.').try_fold(state.clone(), |v, step| match kind(&v) {
        Kind::Object => v.borrow_ref::<Object>().ok()?.get(step).cloned(),
        Kind::List => v.borrow_ref::<List>().ok()?.get(step.parse::<usize>().ok()?).cloned(),
        _ => None,
    })
}

/// Puts a value there. False if there is no such place.
pub(crate) fn put(state: &Value, key: &str, new: Value) -> Result<bool, VmError> {
    let (parent, last) = match key.rsplit_once('.') {
        Some((path, last)) => (find(state, path), last),
        None => (Some(state.clone()), key),
    };
    let Some(parent) = parent else { return Ok(false) };
    Ok(match kind(&parent) {
        Kind::Object => {
            parent.borrow_mut::<Object>()?.insert(Text::try_from(last)?, new)?;
            true
        }
        Kind::List => match last.parse::<usize>().ok() {
            Some(i) => parent.borrow_mut::<List>()?.get_mut(i).map(|v| *v = new).is_some(),
            None => false,
        },
        _ => false,
    })
}
