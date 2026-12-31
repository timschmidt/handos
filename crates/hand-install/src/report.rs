//! What the page is told, as JSON. Few and simple things, so they are written by hand.
use std::fmt::Write;

use crate::backup::From;
use crate::io::{Progress, Stage};
use crate::look::{Found, Image, Look};
use crate::session::Report;
use crate::signed::Release;
use crate::stop::Stop;

/// A string. Some come from the flash of a device or from a file.
fn quoted(s: &str) -> String {
    let mut out = String::from('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            // Also what would end a script or a tag, whoever puts it where.
            c if c < ' ' || "<>&\u{2028}\u{2029}".contains(c) => _ = write!(out, "\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn image(i: &Image) -> String {
    let build = i.stamp.map_or("null".into(), |s| s.build.to_string());
    let (name, version, date) = (quoted(&i.name), quoted(&i.version), quoted(&i.date));
    format!(r#"{{"name":{name},"version":{version},"date":{date},"build":{build}}}"#)
}

fn look(l: &Look, second: bool) -> String {
    let (kind, running, other) = match &l.found {
        Found::HandOs { running } => ("handos", Some(running), None),
        Found::Trial { running } => ("trial", Some(running), None),
        Found::Unsure => ("unsure", None, None),
        Found::Other(i) => ("other", None, Some(i)),
        Found::Nothing => ("nothing", None, None),
    };
    let maybe = |i: Option<&Image>| i.map_or("null".into(), image);
    let running = running.map_or("null".into(), ToString::to_string);
    let [a, b] = &l.slots;
    let (a, b, other) = (maybe(a.as_ref()), maybe(b.as_ref()), maybe(other));
    format!(r#"{{"kind":"{kind}","running":{running},"slots":[{a},{b}],"other":{other},"second":{second}}}"#)
}

#[must_use]
pub fn stop(s: Stop) -> String {
    format!(r#"{{"stop":"{}","text":{},"needs":{}}}"#, s.name(), quoted(s.text()), s.needs().0)
}

#[must_use]
pub fn outcome(r: &Result<Report, Stop>) -> String {
    match r {
        Ok(Report { look: Some(l), second }) => format!(r#"{{"look":{}}}"#, look(l, *second)),
        Ok(_) => "{}".into(),
        Err(e) => stop(*e),
    }
}

#[must_use]
pub fn release(r: &Release) -> String {
    let has_second = r.rune.is_some();
    format!(r#"{{"version":{},"build":{},"second":{has_second}}}"#, quoted(&r.version), r.build)
}

#[must_use]
pub fn from(f: From) -> &'static str {
    match f {
        From::ThisDevice => r#"{"from":"this"}"#,
        From::AnotherDevice => r#"{"from":"another"}"#,
        From::Unknown => r#"{"from":"unknown"}"#,
    }
}

#[must_use]
pub fn progress(p: &Progress, now: f64) -> String {
    let stage = match p.stage {
        Stage::Connect => "connect",
        Stage::Look => "look",
        Stage::Read => "read",
        Stage::Compare => "compare",
        Stage::Write => "write",
        Stage::Switch => "switch",
    };
    let left = p.left(now).map_or("null".into(), |ms| format!("{:.0}", ms / 1000.0));
    format!(r#"{{"stage":"{stage}","done":{},"total":{},"left":{left}}}"#, p.done, p.total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_from_a_device_stays_text() {
        assert_eq!(quoted("a\"b\\c</script>\n"), r#""a\"b\\c\u003c/script\u003e\u000a""#);
        let i = Image { name: "x".into(), version: "\"1".into(), ..Image::default() };
        let l = Look { found: Found::Other(i), slots: [None, None], boot: [[0; 32]; 2] };
        let want = r#"{"look":{"kind":"other","running":null,"slots":[null,null],"other":{"name":"x","version":"\"1","date":"","build":null},"second":false}}"#;
        assert_eq!(outcome(&Ok(Report { look: Some(l), second: false })), want);
    }
}
