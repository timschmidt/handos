//! The licences of everything that cargo may take into a build, in all four workspaces: tools and tests as well, and
//! also what only other systems need. Each must leave us a choice that asks for no more than being named.
use super::outside::{Xtensa, toolchain};
use super::{End, Gate, Log};
use anyhow::Context;
use serde_json::Value;

const FINE: &[&str] = &[
    "MIT",
    "MIT-0",
    "Apache-2.0",
    "Apache-2.0 WITH LLVM-exception",
    "BSD-1-Clause",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "Zlib",
    "0BSD",
    "BSL-1.0",
    "Unlicense",
    "CC0-1.0",
    "Unicode-3.0",
    // Data only: Mozilla's list of certificates.
    "CDLA-Permissive-2.0",
];

pub fn step(gate: &Gate, log: &mut Log) -> anyhow::Result<End> {
    let (mut bad, mut not, mut n) = (Vec::new(), Vec::new(), 0);
    for (folder, needs) in [("", ""), ("crates/hand-rune", "1.100.0"), ("fw", Xtensa::NAME), ("fw-rune", Xtensa::NAME)]
    {
        if !needs.is_empty() && toolchain(needs).is_none() {
            not.push(format!("{folder}: no toolchain {needs}"));
            continue;
        }
        let mut c = gate.program("cargo", folder);
        let out = c.args(["metadata", "--locked", "--format-version", "1"]).output().context("cargo")?;
        if !out.status.success() {
            log.say(&String::from_utf8_lossy(&out.stderr));
            return Ok(End::Failed(format!("{folder}: cargo metadata")));
        }
        let meta: Value = serde_json::from_slice(&out.stdout)?;
        for p in meta["packages"].as_array().context("no packages")? {
            n += 1;
            let licence = p["license"].as_str().unwrap_or("");
            if !allowed(licence) {
                bad.push(format!("{} in {folder}/Cargo.lock: \"{licence}\"", p["name"]));
            }
        }
    }
    bad.iter().for_each(|b| log.say(b));
    Ok(match (bad.is_empty(), not.is_empty()) {
        (false, _) => End::Failed(bad.join("; ")),
        (_, false) => End::Not(not.join("; ")),
        _ => End::Passed(format!("{n} packages")),
    })
}

/// Is there a way through the choices with only fine ones? No text means no permission.
fn allowed(licence: &str) -> bool {
    // An old way to write OR.
    let text = licence.replace('/', " OR ").replace('(', " ( ").replace(')', " ) ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut at = 0;
    either(&words, &mut at) && at == words.len()
}

fn either(w: &[&str], at: &mut usize) -> bool {
    let mut fine = all(w, at);
    while w.get(*at) == Some(&"OR") {
        *at += 1;
        // Both sides must be read, whatever the first one is.
        fine |= all(w, at);
    }
    fine
}

fn all(w: &[&str], at: &mut usize) -> bool {
    let mut fine = one(w, at);
    while w.get(*at) == Some(&"AND") {
        *at += 1;
        fine &= one(w, at);
    }
    fine
}

fn one(w: &[&str], at: &mut usize) -> bool {
    let first = w.get(*at);
    // Behind the end too, so that `allowed` sees that a word is missing.
    *at += 1;
    let Some(first) = first else { return false };
    if *first == "(" {
        let fine = either(w, at);
        let closed = w.get(*at) == Some(&")");
        *at += 1;
        return fine && closed;
    }
    let mut name = (*first).to_owned();
    if w.get(*at) == Some(&"WITH") {
        name = format!("{name} WITH {}", w.get(*at + 1).unwrap_or(&""));
        *at += 2;
    }
    FINE.contains(&name.as_str())
}

#[test]
fn choices() {
    for fine in
        ["MIT", "MIT/Apache-2.0", "MIT OR GPL-3.0", "(MIT OR Apache-2.0) AND Unicode-3.0", "GPL-2.0 OR (MIT AND ISC)"]
    {
        assert!(allowed(fine), "{fine}");
    }
    for bad in ["", "GPL-3.0", "MIT AND GPL-3.0", "LGPL-2.1-or-later", "(MIT", "MIT)", "MIT OR", "MIT ISC", "MPL-2.0"] {
        assert!(!allowed(bad), "{bad}");
    }
}
