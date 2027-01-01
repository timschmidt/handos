//! JSON for apps in Rune. The reader belongs to a workspace with another compiler, so its source is built in here, on
//! values that are as good as Rune's for a reader: they hold what they are given.
use crate::Target;
use crate::value::Value;
use hand_rune_abi::value::MAX_DEPTH;
use serde_json::Value as Other;

#[path = "../../hand-rune/src/json.rs"]
#[allow(unexpected_cfgs, reason = "its tests need the real Rune")]
mod reader;

// What the reader needs of Rune. To it, this program is the crate `rune`.
pub mod alloc {
    pub use super::value::{Error, Vec};
}
pub mod runtime {
    pub use super::value::Object;
}

pub mod value {
    use std::collections::BTreeMap;

    #[derive(Debug)]
    pub struct Error;

    #[derive(Debug)]
    pub enum Value {
        Unit,
        Bool(bool),
        Int(i64),
        Float(f64),
        Text(String),
        List(std::vec::Vec<Value>),
        Object(BTreeMap<String, Value>),
    }

    pub fn unit() -> Value {
        Value::Unit
    }

    impl Value {
        pub fn vec(v: Vec) -> Result<Self, Error> {
            Ok(Self::List(v.0))
        }
    }

    macro_rules! from {
        ($($t:ty: $f:expr),*) => { $(impl From<$t> for Value {
            fn from(v: $t) -> Self {
                $f(v)
            }
        })* };
    }
    from!(bool: Value::Bool, i64: Value::Int, f64: Value::Float);

    // With Rune these two may find no memory.
    impl TryFrom<Object> for Value {
        type Error = Error;
        fn try_from(o: Object) -> Result<Self, Error> {
            Ok(Self::Object(o.0))
        }
    }

    impl TryFrom<Text> for Value {
        type Error = Error;
        fn try_from(t: Text) -> Result<Self, Error> {
            Ok(Self::Text(t.0))
        }
    }

    pub struct Text(String);

    impl Text {
        pub fn new() -> Self {
            Self(String::new())
        }
        pub fn try_push_str(&mut self, s: &str) -> Result<(), Error> {
            self.0.push_str(s);
            Ok(())
        }
        pub fn try_push(&mut self, c: char) -> Result<(), Error> {
            self.0.push(c);
            Ok(())
        }
    }

    pub struct Vec(std::vec::Vec<Value>);

    impl Vec {
        pub fn new() -> Self {
            Self(std::vec::Vec::new())
        }
        pub fn try_push(&mut self, v: Value) -> Result<(), Error> {
            self.0.push(v);
            Ok(())
        }
    }

    pub struct Object(BTreeMap<String, Value>);

    impl Object {
        pub fn new() -> Self {
            Self(BTreeMap::new())
        }
        pub fn insert(&mut self, k: Text, v: Value) -> Result<(), Error> {
            self.0.insert(k.0, v);
            Ok(())
        }
    }
}

pub fn targets() -> Vec<Target> {
    vec![Target {
        name: "rune-json",
        samples: || {
            [
                r#"{"name":"Pier","at":[51.5,-0.25e1,7],"ok":true,"more":{"a":null,"b":[]}}"#,
                r#"[ "a\n\u00e4\ud83d\ude00\/" , "ä€😀", 9223372036854775807, 1E5, -0, {} ]"#,
                "[[[[[[[[[[[[[[[[1]]]]]]]]]]]]]]]]",
                "false",
            ]
            .map(Into::into)
            .into()
        },
        most: 4 << 10,
        words: &[b"\\u", b"\\ud83d", b"\\ude00", b"\"", b"[", b"{\"a\":", b"e999", b"-", b"0.", b"null", b"[[[[[[[["],
        run: json,
    }]
}

/// The same texts are good, and mean the same, as for `serde_json`.
fn json(data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    let theirs = serde_json::from_str::<Other>(&text);
    match reader::read(&text) {
        // Half of a pair of codes becomes a replacement here.
        Ok(v) => assert!(theirs.is_err() && text.contains("\\u") || same(&v, &theirs.expect("a good text")), "{v:?}"),
        Err(reader::Bad::Json(at)) => {
            assert!(at <= text.len());
            // Deeper than an app can hold, or a number that is not finite.
            assert!(theirs.is_err_and(|_| true) || deep(&text), "refused at {at}: {text}");
        }
        Err(reader::Bad::Memory(_)) => unreachable!("there is room"),
    }
}

fn deep(text: &str) -> bool {
    text.bytes().filter(|b| matches!(b, b'[' | b'{')).count() > MAX_DEPTH as usize
}

fn same(v: &Value, o: &Other) -> bool {
    match (v, o) {
        (Value::Unit, Other::Null) => true,
        (Value::Bool(a), Other::Bool(b)) => a == b,
        (Value::Int(a), Other::Number(n)) => n.as_i64() == Some(*a) || *a == 0 && n.as_f64() == Some(0.0),
        (Value::Float(a), Other::Number(n)) => n.as_f64().is_some_and(|b| (a - b).abs() <= a.abs() * 1e-15),
        (Value::Text(a), Other::String(b)) => a == b,
        (Value::List(a), Other::Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b)),
        (Value::Object(a), Other::Object(b)) => {
            a.len() == b.len() && b.iter().all(|(k, b)| a.get(k).is_some_and(|a| same(a, b)))
        }
        _ => false,
    }
}
