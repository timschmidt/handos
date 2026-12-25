//! Which parts of Rune's own library an app finds.
//!
//! The numbers are bytes on a 64-bit PC, for the whole context while
//! compiling. The device needs about 60 % of that.

use crate::api;
use crate::value::{Kind, kind};
use alloc::vec::Vec;
use rune::macros::{FormatArgs, MacroContext, TokenStream, quote};
use rune::modules as m;
use rune::runtime::{Address, Memory, Output, VmError};
use rune::{Context, ContextError, Item, ItemBuf, Module, Value};

/// A choice of modules.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Set {
    /// Everything that Rune has.
    #[cfg(feature = "full")]
    Full,
    /// Without `HashMap`, `HashSet`, `VecDeque`, generators and streams.
    /// Objects and lists do their work.
    #[default]
    Hand,
}

/// Makes the context for compiling and running.
pub(crate) fn context(set: Set, extra: Option<fn() -> Result<Module, ContextError>>) -> Result<Context, ContextError> {
    let mut c = match set {
        #[cfg(feature = "full")]
        Set::Full => Context::with_config(false)?,
        Set::Hand => {
            let mut c = Context::new();
            type Make = fn() -> Result<Module, ContextError>;
            // In Rune's own order: later ones use types of earlier ones.
            let all: [Make; 26] = [
                m::iter::module,
                m::core::module,
                m::cmp::module,
                m::any::module,
                m::clone::module,
                m::num::module,
                m::hash::module,
                m::string::module,
                m::bytes::module,
                m::char::module,
                m::f64::module,
                m::f64::consts::module,
                m::tuple::module,
                m::fmt::module,
                m::future::module,
                m::i64::module,
                m::u64::module,
                m::macros::module,
                m::macros::builtin::module,
                m::mem::module,
                m::object::module,
                m::ops::module,
                m::option::module,
                m::result::module,
                m::test::module,
                m::vec::module,
            ];
            for make in all {
                c.install(make()?)?;
            }
            c.install(m::slice::module()?)?;
            for m in prelude()? {
                c.install(m)?;
            }
            c
        }
    };
    c.install(output(set)?)?;
    c.install(numbers()?)?;
    for m in api::modules()? {
        c.install(m)?;
    }
    if let Some(make) = extra {
        c.install(make()?)?;
    }
    Ok(c)
}

/// The names that need no path. Rune only sets them up together with all its
/// modules. So here each is a crate that is another name for the thing: names
/// of crates are known in every module of a program, and come after its own.
fn prelude() -> Result<Vec<Module>, ContextError> {
    const NAMES: &[(&str, &[&str])] = &[
        ("Type", &["any", "Type"]),
        ("assert_eq", &["test", "assert_eq"]),
        ("assert_ne", &["test", "assert_ne"]),
        ("assert", &["test", "assert"]),
        ("bool", &["bool"]),
        ("u8", &["u8"]),
        ("f64", &["f64"]),
        ("i64", &["i64"]),
        ("u64", &["u64"]),
        ("char", &["char"]),
        ("dbg", &["io", "dbg"]),
        ("drop", &["mem", "drop"]),
        ("clone", &["clone", "clone"]),
        ("Err", &["result", "Result", "Err"]),
        ("file", &["macros", "builtin", "file"]),
        ("format", &["fmt", "format"]),
        ("is_readable", &["is_readable"]),
        ("is_writable", &["is_writable"]),
        ("line", &["macros", "builtin", "line"]),
        ("None", &["option", "Option", "None"]),
        ("Tuple", &["tuple", "Tuple"]),
        ("Object", &["object", "Object"]),
        ("Ok", &["result", "Result", "Ok"]),
        ("Option", &["option", "Option"]),
        ("panic", &["panic"]),
        ("print", &["io", "print"]),
        ("println", &["io", "println"]),
        ("Result", &["result", "Result"]),
        ("Some", &["option", "Option", "Some"]),
        ("String", &["string", "String"]),
        ("stringify", &["stringify"]),
        ("Vec", &["vec", "Vec"]),
        ("Bytes", &["bytes", "Bytes"]),
    ];
    let make = |(name, path): &(&str, &[&str])| {
        let to = ItemBuf::with_crate_item("std", path.iter().copied())?;
        let to: &Item = &to;
        let mut m = Module::with_crate(name)?;
        m.reexport([""; 0], to)?;
        Ok(m)
    };
    NAMES.iter().map(make).collect()
}

type One = (&'static str, fn(f64) -> f64);
type Two = (&'static str, fn(f64, f64) -> f64);

/// The functions of decimal numbers that Rune leaves out without `std`, under
/// its own names and with the same meaning.
fn numbers() -> Result<Module, ContextError> {
    const ONE: &[One] = &[
        ("abs", libm::fabs),
        ("acos", libm::acos),
        ("asin", libm::asin),
        ("atan", libm::atan),
        ("cbrt", libm::cbrt),
        ("ceil", libm::ceil),
        ("cos", libm::cos),
        ("exp", libm::exp),
        ("exp2", libm::exp2),
        ("floor", libm::floor),
        ("ln", libm::log),
        ("log10", libm::log10),
        ("log2", libm::log2),
        ("round", libm::round),
        ("sin", libm::sin),
        ("sqrt", libm::sqrt),
        ("tan", libm::tan),
    ];
    const TWO: &[Two] = &[
        ("atan2", libm::atan2),
        ("div_euclid", |a, b| {
            let q = libm::trunc(a / b);
            match a % b {
                r if r < 0.0 && b > 0.0 => q - 1.0,
                r if r < 0.0 => q + 1.0,
                _ => q,
            }
        }),
        ("log", |a, base| libm::log(a) / libm::log(base)),
        ("powf", libm::pow),
        ("rem_euclid", |a, b| {
            let r = a % b;
            if r < 0.0 { r + libm::fabs(b) } else { r }
        }),
    ];
    let mut m = Module::with_crate_item("std", ["f64"])?;
    for (name, f) in ONE {
        let f = *f;
        m.associated_function(*name, move |a: f64| f(a))?;
    }
    for (name, f) in TWO {
        let f = *f;
        m.associated_function(*name, move |a: f64, b: f64| f(a, b))?;
    }
    m.associated_function("powi", |a: f64, n: i64| libm::pow(a, n as f64))?;
    // The one of Rust panics if the limits are the wrong way round.
    m.associated_function("clamp", |a: f64, low: f64, high: f64| {
        if low <= high {
            Ok(a.clamp(low, high))
        } else {
            Err(VmError::panic("clamp: the first limit is the larger one"))
        }
    })?;
    Ok(m)
}

/// `print!`, `println!` and `dbg!` end here. The macros are like Rune's, but
/// also tell where they stand.
fn output(set: Set) -> Result<Module, ContextError> {
    type Handler = fn(&mut dyn Memory, Address, usize, Output) -> Result<(), VmError>;
    type Macro = fn(&mut MacroContext<'_, '_, '_>, &TokenStream) -> rune::compile::Result<TokenStream>;
    fn print(memory: &mut dyn Memory, addr: Address, n: usize, out: Output, end: bool) -> Result<(), VmError> {
        let args = memory.slice_at(addr, n)?;
        let (at, args) = place(args);
        let texts: Vec<_> = args.iter().map(crate::value::shown).collect();
        crate::env::shared(|s| s.print(&texts.join(" "), end, at));
        memory.store(out, ())?;
        Ok(())
    }
    /// The macros put a place before the text.
    fn place(args: &[Value]) -> (Option<usize>, &[Value]) {
        match args {
            [at, rest @ ..] if !rest.is_empty() && kind(at) == Kind::Int => (at.as_integer::<usize>().ok(), rest),
            _ => (None, args),
        }
    }
    let mut m = Module::with_crate_item("std", ["io"])?;
    let all: [(&str, Handler); 3] = [
        ("print", |m, a, n, o| print(m, a, n, o, false)),
        ("println", |m, a, n, o| print(m, a, n, o, true)),
        ("dbg", |memory, addr, n, out| {
            let (at, args) = place(memory.slice_at(addr, n)?);
            for v in args {
                let text = alloc::format!("{v:?}");
                crate::env::shared(|s| s.print(&text, true, at));
            }
            memory.store(out, ())?;
            Ok(())
        }),
    ];
    for (name, handler) in all {
        m.raw_function(name, handler).build()?;
    }
    // The full set has Rune's own.
    if set == Set::Hand {
        let all: [(&str, Macro); 3] = [
            ("print", |cx, stream| {
                let at = here(cx)?;
                let text = FormatArgs::parse(cx, stream)?;
                let text = text.expand(cx)?;
                Ok(quote!(::std::io::print(#at, #text)).into_token_stream(cx)?)
            }),
            ("println", |cx, stream| {
                let at = here(cx)?;
                let text = FormatArgs::parse(cx, stream)?;
                let text = text.expand(cx)?;
                Ok(quote!(::std::io::println(#at, #text)).into_token_stream(cx)?)
            }),
            ("dbg", |cx, stream| {
                let at = here(cx)?;
                Ok(quote!(::std::io::dbg(#at, #stream)).into_token_stream(cx)?)
            }),
        ];
        for (name, f) in all {
            m.macro_(name, f)?;
        }
    }
    Ok(m)
}

/// Where the macro stands, as a number for the program.
fn here(cx: &mut MacroContext<'_, '_, '_>) -> rune::compile::Result<rune::ast::Lit> {
    let at = cx.macro_span().start.into_usize();
    Ok(cx.lit(at as i64)?)
}
