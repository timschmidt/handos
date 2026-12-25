//! Turns the whole numbers of `design/tokens.toml` into constants, one module
//! per section. The file is ours and simple, so a line scanner is enough; an
//! entry it cannot read stops the build.
use std::{env, fmt::Write, fs, path::Path};

fn main() {
    let src = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../design/tokens.toml");
    println!("cargo:rerun-if-changed={}", src.display());
    println!("cargo:rerun-if-changed=build.rs");
    let text = fs::read_to_string(&src).unwrap_or_else(|e| panic!("{}: {e}", src.display()));
    let (mut out, mut section) = (String::new(), String::new());
    for (n, line) in text.lines().enumerate() {
        let (code, note) = line.split_once('#').unwrap_or((line, ""));
        let code = code.trim();
        if let Some(s) = code.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if !section.is_empty() {
                out += "}\n";
            }
            section = s.to_string();
            writeln!(out, "/// Section `[{s}]`.\npub mod {s} {{").unwrap();
        } else if let Some((key, value)) = code.split_once('=') {
            let (key, value) = (key.trim(), value.trim());
            if value.starts_with('"') {
                continue; // what a fill is for: documentation only
            }
            let v: i64 = value.parse().unwrap_or_else(|_| panic!("tokens.toml line {}: {line}", n + 1));
            // Times are compared with the clock, sizes with coordinates.
            let ty = if section == "motion" { "u64" } else { "i32" };
            let note = note.trim();
            let note = if note.is_empty() { format!("`{key}`") } else { note.to_string() };
            writeln!(out, "    /// {note}\n    pub const {}: {ty} = {v};", key.to_uppercase()).unwrap();
        } else if !code.is_empty() {
            panic!("tokens.toml line {}: {line}", n + 1);
        }
    }
    out += "}\n";
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("tokens.rs"), out).unwrap();
}
