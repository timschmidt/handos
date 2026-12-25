//! Prints how the real Rune divides source text into tokens.
//!
//! Reads sources from standard input, each as a line with its length in bytes
//! and then the text. For each one it writes a line `highlight` with what
//! `rune::highlight` says, and a line `compile` with the tokens the compiler
//! sees: `class start end;` and so on. A source the lexer refuses ends the
//! `compile` line with `error`.

use std::fmt::Write as _;
use std::io::{BufRead, Read, Write as _};

use rune::ast::Spanned;
use rune::highlight::highlight;
use rune::macros::TokenStream;
use rune::{SourceId, parse};

fn main() {
    let mut input = std::io::stdin().lock();
    let mut out = std::io::stdout().lock();
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line).unwrap() == 0 {
            return;
        }
        let mut text = vec![0; line.trim().parse().unwrap()];
        input.read_exact(&mut text).unwrap();
        let text = String::from_utf8(text).unwrap();
        let mut s = String::from("highlight ");
        for t in highlight(&text).unwrap() {
            write!(s, "{} {} {};", t.class.as_str(), t.span.start, t.span.end).unwrap();
        }
        s.push_str("\ncompile ");
        match parse::parse_all::<TokenStream>(&text, SourceId::new(0), true) {
            Ok(tokens) => {
                for t in &tokens {
                    write!(s, "{} {} {};", name(&t.kind), t.span().start, t.span().end).unwrap();
                }
            }
            Err(_) => s.push_str("error"),
        }
        writeln!(out, "{s}").unwrap();
    }
}

fn name(kind: &rune::ast::Kind) -> String {
    let s = format!("{kind:?}");
    s.split(|c: char| !c.is_alphanumeric()).next().unwrap().to_string()
}
