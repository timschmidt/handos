//! `cargo xtask licences`: the parts of the firmware and their licence texts,
//! as the crate `hand-about` shows them.
//!
//! The packages come from `cargo tree` for the device, so only what is compiled
//! into the firmware counts: no build scripts, macros or test tools. Their
//! licence files are read where cargo keeps the sources. What only the feature
//! `bluetooth` brings in is in the list of a firmware with that alone; the texts
//! are in each. The image with Rune, which is no part of the firmware's file
//! but goes onto each device, is in the same list.
//!
//! The programs on the website have theirs in a file `licences.txt` beside
//! their page.
use anyhow::{Context, bail, ensure};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const TARGET: &str = "xtensa-esp32s3-none-elf";
const OUT: &str = "crates/hand-about";
const APACHE: &str = "Apache-2.0";

/// The programs of a page: its file, and of each the folder of its workspace
/// and the package.
const PAGES: &[(&str, &[(&str, &str)])] = &[
    ("site/try/licences.txt", &[(".", "hand-web"), ("crates/hand-web/rune", "hand-web-rune")]),
    ("site/install/licences.txt", &[(".", "hand-install")]),
];
const WASM: &str = "wasm32-unknown-unknown";

/// What is inside a package but not by its authors, or not under its licence.
/// (Package that contains it, name, licence, text.)
const INSIDE: &[(&str, &str, &str, &str)] = &[
    ("hand-audio", "Opus decoder (libopus)", "BSD-3-Clause", "crates/hand-audio/licenses/opus-BSD-3-Clause.txt"),
    ("hand-audio", "MP3 decoder (mbop3)", APACHE, "crates/hand-audio/licenses/mp3-mbop3-APACHE.txt"),
    ("hand-audio", "Vorbis table (lewton)", APACHE, "LICENSE-APACHE"),
    ("hand-board", "Bosch BHI260AP firmware", "BSD-3-Clause", "crates/hand-board/licenses/bhi260ap-BSD-3-Clause.txt"),
    ("hand-meshcore", "MeshCore", "MIT", "crates/hand-meshcore/LICENSE-MeshCore"),
    (
        "hand-net",
        "Root certificates (Mozilla, webpki-roots)",
        "CDLA-Permissive-2.0",
        "crates/hand-net/licenses/roots-CDLA-Permissive-2.0.txt",
    ),
    ("hand-reference", "Rune documentation", "MIT", "crates/hand-reference/licenses/rune-MIT.txt"),
    ("hand-speech", "CMU Pronouncing Dictionary", "BSD-2-Clause", "crates/hand-speech/data/LICENSE-CMUDICT"),
    ("hand-ui", "DejaVu fonts", "Bitstream-Vera", "crates/hand-ui/assets/LICENSE-DejaVu.txt"),
    ("hand-ui", "Fira Sans", "OFL-1.1", "crates/hand-ui/assets/LICENSE-Fira.txt"),
    ("hand-ui", "Literata", "OFL-1.1", "crates/hand-ui/assets/LICENSE-Literata.txt"),
    ("hand-ui", "Spleen", "BSD-2-Clause", "crates/hand-ui/assets/LICENSE-Spleen.txt"),
];

/// Folders with packages of others that we had to change a little. They are
/// still theirs.
const THEIRS: &[&str] = &["fw/vendor", "crates/hand-ssh/sntrup761"];

/// The terms of 0BSD, as <https://spdx.org/licenses/0BSD.html> has them.
const ZERO_BSD: &str = "\
Permission to use, copy, modify, and/or distribute this software for any purpose with or without fee is hereby granted.

THE SOFTWARE IS PROVIDED \"AS IS\" AND THE AUTHOR DISCLAIMS ALL WARRANTIES WITH REGARD TO THIS SOFTWARE INCLUDING ALL \
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR ANY SPECIAL, DIRECT, \
INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN \
AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE USE OR \
PERFORMANCE OF THIS SOFTWARE.";

struct Part {
    name: String,
    version: String,
    licence: String,
    text: String,
    /// Only with this feature of the firmware.
    only: Option<&'static str>,
}

/// It brings packages of others with it.
const EXTRA: &str = "bluetooth";

pub fn run(args: &[&str]) -> anyhow::Result<()> {
    let check = match args {
        [] => false,
        ["--check"] => true,
        _ => bail!("cargo xtask licences [--check]"),
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().context("no workspace")?;
    let parts = collect(root)?;
    let files = files(&parts)?;
    let out = root.join(OUT);
    let old: BTreeSet<PathBuf> =
        fs::read_dir(out.join("texts")).into_iter().flatten().flatten().map(|e| e.path()).collect();
    let new: BTreeSet<PathBuf> = files.keys().map(|f| out.join(f)).collect();
    let stale: Vec<_> = old.difference(&new).collect();
    let changed: Vec<_> =
        files.iter().filter(|(f, bytes)| fs::read(out.join(f)).ok().as_ref() != Some(bytes)).collect();
    let mut pages = Vec::new();
    for (file, programs) in PAGES {
        let text = page(&of_page(root, programs)?);
        if fs::read_to_string(root.join(file)).ok().as_ref() != Some(&text) {
            pages.push((file, text));
        }
    }
    if check {
        ensure!(
            stale.is_empty() && changed.is_empty() && pages.is_empty(),
            "the licence list is out of date: run `cargo xtask licences`"
        );
    } else {
        fs::create_dir_all(out.join("texts"))?;
        for (f, bytes) in &changed {
            fs::write(out.join(f), bytes).with_context(|| (*f).clone())?;
        }
        for f in stale {
            fs::remove_file(f)?;
        }
        for (file, text) in pages {
            fs::write(root.join(file), text).with_context(|| (*file).to_owned())?;
        }
    }
    let texts = files.iter().filter(|(f, _)| f.starts_with("texts/"));
    let (count, bytes) = texts.fold((0, 0), |(n, sum), (_, t)| (n + 1, sum + t.len()));
    println!("{} parts, {count} texts, {bytes} bytes, {} packed", parts.len(), files[PACKED].len());
    Ok(())
}

/// All texts, as the firmware has them. The single files are for people who
/// read this repository.
const PACKED: &str = "src/texts.bin";
/// A packed block holds so much, as `hand_about::BLOCK`: as far as DEFLATE
/// looks back.
const BLOCK: usize = 32 * 1024;

/// The files of `hand-about`: each text once, all of them packed, and the
/// list.
fn files(parts: &[Part]) -> anyhow::Result<BTreeMap<String, Vec<u8>>> {
    let mut names: HashMap<&str, String> = HashMap::new();
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    // The largest first, each where there is still room.
    let mut texts: Vec<&str> = parts.iter().map(|p| p.text.as_str()).collect();
    texts.sort_by_key(|t| (std::cmp::Reverse(t.len()), *t));
    texts.dedup();
    let mut blocks: Vec<String> = Vec::new();
    let mut places: HashMap<&str, (usize, usize)> = HashMap::new();
    for t in texts {
        ensure!(t.len() <= BLOCK, "a text of {} bytes is too long", t.len());
        let i = blocks.iter().position(|b| b.len() + t.len() <= BLOCK).unwrap_or(blocks.len());
        if i == blocks.len() {
            blocks.push(String::new());
        }
        places.insert(t, (i, blocks[i].len()));
        blocks[i] += t;
    }
    let mut packed = Vec::new();
    let mut ends = Vec::new();
    for b in &blocks {
        packed.extend(crate::reference::pack(b.as_bytes())?);
        ends.push(packed.len());
    }
    let mut list = String::from(
        "// Made by `cargo xtask licences`. Do not edit.\nuse crate::{Part, Place};\n\n\
         /// Where each block of `texts.bin` ends.\n",
    );
    list += &format!("pub(crate) static ENDS: [u16; {}] = {ends:?};\n\n", ends.len());
    list += "#[rustfmt::skip]\npub(crate) static PARTS: &[Part] = &[\n";
    for p in parts {
        names.entry(&p.text).or_insert_with(|| {
            let base = if p.licence == APACHE && !p.text.contains("\n\nNotice\n") { APACHE } else { &p.name };
            let base: String = base
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '.' { c.to_ascii_lowercase() } else { '-' })
                .collect();
            let mut file = format!("texts/{base}.txt");
            let mut n = 2;
            while files.contains_key(&file) {
                file = format!("texts/{base}-{n}.txt");
                n += 1;
            }
            files.insert(file.clone(), p.text.clone().into_bytes());
            file
        });
        let (block, start) = places[p.text.as_str()];
        list += &format!(
            "    {}Part {{ name: {:?}, version: {:?}, licence: {:?}, text: Place({block}, {start}, {}) }},\n",
            p.only.map_or(String::new(), |f| format!("#[cfg(feature = {f:?})] ")),
            p.name,
            p.version,
            p.licence,
            p.text.len()
        );
    }
    list += "];\n";
    files.insert("src/list.rs".into(), list.into_bytes());
    files.insert(PACKED.into(), packed);
    Ok(files)
}

/// The parts of the programs of a page, each once.
fn of_page(root: &Path, programs: &[(&str, &str)]) -> anyhow::Result<Vec<Part>> {
    let mut parts = Vec::new();
    for (folder, package) in programs {
        parts.extend(of_program(root, folder, package, WASM)?);
    }
    parts.extend(core_library(root)?);
    in_order(root, parts)
}

/// The parts of one program in another workspace than the firmware's.
fn of_program(root: &Path, folder: &str, package: &str, target: &str) -> anyhow::Result<Vec<Part>> {
    let manifest = root.join(folder).join("Cargo.toml");
    let place = ["--locked", "--manifest-path", manifest.to_str().context("a strange path")?];
    let which = ["-p", package, "--target", target, "-e", "normal,no-proc-macro", "--prefix", "none", "-f", "{p}"];
    let tree = output(root, "cargo", &[&["tree"][..], &place, &which].concat())?;
    let used = packages_of(&tree);
    let meta = output(root, "cargo", &[&["metadata", "--format-version", "1"][..], &place].concat())?;
    packages(root, &used, &used, &serde_json::from_str(&meta)?)
}

/// A list, and each text once below it.
fn page(parts: &[Part]) -> String {
    let mut out = String::from("The programs of this page contain:\n\n");
    let mut texts: Vec<(&str, Vec<String>)> = Vec::new();
    for p in parts {
        let name = format!("{} {}", p.name, p.version).trim_end().to_owned();
        out += &format!("{name}: {}\n", p.licence);
        match texts.iter_mut().find(|t| t.0 == p.text) {
            Some(t) => t.1.push(name),
            None => texts.push((&p.text, vec![name])),
        }
    }
    for (text, names) in texts {
        out += &format!("\n\n==== {} ====\n\n{text}\n", names.join(", "));
    }
    out
}

/// Runs a program in `fw`, which has its own compiler: this command's own must
/// not be inherited.
fn output(root: &Path, program: &str, args: &[&str]) -> anyhow::Result<String> {
    let out = Command::new(program)
        .args(args)
        .current_dir(root.join("fw"))
        .env_remove("RUSTUP_TOOLCHAIN")
        .env_remove("CARGO")
        .output()
        .with_context(|| format!("cannot run {program}"))?;
    ensure!(out.status.success(), "{program} {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr));
    Ok(String::from_utf8(out.stdout)?)
}

fn collect(root: &Path) -> anyhow::Result<Vec<Part>> {
    const TREE: [&str; 10] =
        ["tree", "--locked", "-e", "normal,no-proc-macro", "--target", TARGET, "--prefix", "none", "-f", "{p}"];
    let plain = output(root, "cargo", &TREE)?;
    let more = output(root, "cargo", &[&TREE[..], &["--features", EXTRA]].concat())?;
    let (plain, used) = (packages_of(&plain), packages_of(&more));
    let meta = output(root, "cargo", &["metadata", "--locked", "--format-version", "1", "--features", EXTRA])?;
    let mut parts = packages(root, &plain, &used, &serde_json::from_str(&meta)?)?;
    parts.extend(of_program(root, "fw-rune", "handos-rune", TARGET)?);
    parts.extend(core_library(root)?);
    parts.push(Part {
        name: "ESP-IDF boot loader".into(),
        version: String::new(),
        licence: APACHE.into(),
        text: tidy(&fs::read_to_string(root.join("LICENSE-APACHE"))?),
        only: None,
    });
    in_order(root, parts)
}

/// Names and versions out of what `cargo tree` prints.
fn packages_of(tree: &str) -> BTreeSet<(&str, &str)> {
    let pair = |l| {
        let mut w = str::split_whitespace(l);
        Some((w.next()?, w.next()?.strip_prefix('v')?))
    };
    tree.lines().filter_map(pair).collect()
}

/// The packages in `used` that are not ours, and what is inside of ours. Those
/// that are not in `plain` come with [`EXTRA`].
fn packages(
    root: &Path,
    plain: &BTreeSet<(&str, &str)>,
    used: &BTreeSet<(&str, &str)>,
    meta: &Value,
) -> anyhow::Result<Vec<Part>> {
    let packages = meta["packages"].as_array().context("cargo metadata: no packages")?;
    let apache = tidy(&fs::read_to_string(root.join("LICENSE-APACHE"))?);
    let mit = fs::read_to_string(root.join("LICENSE-MIT"))?;

    let mut parts = Vec::new();
    for (name, version) in used {
        let only = (!plain.contains(&(*name, *version))).then_some(EXTRA);
        let p = packages.iter().find(|p| p["name"] == *name && p["version"] == *version);
        let p = p.with_context(|| format!("{name} {version} is not in cargo's metadata"))?;
        let folder = Path::new(p["manifest_path"].as_str().context("no path")?).parent().context("no folder")?;
        let licence = p["license"].as_str().unwrap_or("");
        for (_, what, licence, text) in INSIDE.iter().filter(|i| i.0 == *name) {
            let text = tidy(&fs::read_to_string(root.join(text)).with_context(|| (*text).to_owned())?);
            parts.push(Part { name: (*what).into(), version: String::new(), licence: (*licence).into(), text, only });
        }
        let is_ours = ["fw", "fw-rune", "crates"].iter().any(|f| folder.starts_with(root.join(f)));
        if is_ours && !THEIRS.iter().any(|f| folder.starts_with(root.join(f))) {
            // A licence file in our own package stands for somebody's work.
            let known = |f: &Path| INSIDE.iter().any(|i| root.join(i.3) == f);
            let own = licence_files(folder)?;
            if licence.contains("MIT OR Apache-2.0") {
                if let Some(f) = own.iter().find(|f| !known(f)) {
                    bail!("{} is not in the list INSIDE of xtask/src/licences.rs", f.display());
                }
                continue;
            }
        }
        let (licence, text) =
            text_of(p, folder, licence, &apache, &mit).with_context(|| format!("{name} {version}"))?;
        parts.push(Part { name: (*name).into(), version: (*version).into(), licence, text, only });
    }
    Ok(parts)
}

/// Not packages of a lock file, but part of every program.
fn core_library(root: &Path) -> anyhow::Result<[Part; 2]> {
    let sysroot = output(root, "rustc", &["--print", "sysroot"])?;
    let library = Path::new(sysroot.trim()).join("lib/rustlib/src/rust/library");
    let libm = library.join("compiler-builtins/libm/LICENSE.txt");
    let libm = fs::read_to_string(&libm)
        .with_context(|| format!("{}: the compiler's component rust-src is missing", libm.display()))?;
    let apache = tidy(&fs::read_to_string(root.join("LICENSE-APACHE"))?);
    let part = |name: &str, licence: &str, text| Part {
        name: name.into(),
        version: String::new(),
        licence: licence.into(),
        text,
        only: None,
    };
    Ok([part("Rust core library", APACHE, apache), part("Rust libm", "MIT", tidy(&libm))])
}

/// By name and each once, with HandOS itself at the top.
fn in_order(root: &Path, mut parts: Vec<Part>) -> anyhow::Result<Vec<Part>> {
    let apache = tidy(&fs::read_to_string(root.join("LICENSE-APACHE"))?);
    let mit = fs::read_to_string(root.join("LICENSE-MIT"))?;
    // What only some firmware has comes last, so that the rest looks alike in each.
    parts.sort_by_key(|p| (p.only, p.name.to_lowercase(), p.version.clone()));
    let mut seen = BTreeSet::new();
    parts.retain(|p| seen.insert((p.name.clone(), p.version.clone())));
    parts.insert(
        0,
        Part {
            name: "HandOS".into(),
            version: String::new(),
            licence: "MIT OR Apache-2.0".into(),
            text: format!("{}\n\n{apache}", tidy(&mit)),
            only: None,
        },
    );
    Ok(parts)
}

fn licence_files(folder: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut v = Vec::new();
    for e in fs::read_dir(folder)? {
        let path = e?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_uppercase();
        if path.is_file() && ["LICENSE", "LICENCE", "COPYING"].iter().any(|n| name.starts_with(n)) {
            v.push(path);
        }
    }
    v.sort();
    Ok(v)
}

/// The licence that a package is used under, and its text.
fn text_of(p: &Value, folder: &Path, spdx: &str, apache: &str, mit: &str) -> anyhow::Result<(String, String)> {
    // Both count, for example one for the code and one for the tables in it.
    if spdx.contains(" AND ") {
        let mut all: Vec<(String, String)> = Vec::new();
        for part in spdx.split(" AND ") {
            let part = part.strip_prefix('(').and_then(|p| p.strip_suffix(')')).unwrap_or(part);
            all.push(text_of(p, folder, part, apache, mit)?);
        }
        let (names, texts): (Vec<String>, Vec<String>) = all.into_iter().unzip();
        return Ok((names.join(" AND "), texts.join("\n\n")));
    }
    // `A/B` is the old way to write `A OR B`.
    let choice: Vec<&str> = spdx.split(" OR ").flat_map(|s| s.split('/')).map(str::trim).collect();
    ensure!(!spdx.contains(['(', ')']), "decide by hand about the licence {spdx:?}");
    if choice.contains(&APACHE) {
        // Section 4(d): a NOTICE file goes with it.
        let mut text = apache.to_owned();
        for name in ["NOTICE", "NOTICE.txt", "NOTICE.md"] {
            if let Ok(n) = fs::read_to_string(folder.join(name)) {
                text += &format!("\n\nNotice\n\n{}", tidy(&n));
            }
        }
        return Ok((APACHE.into(), text));
    }
    let files = licence_files(folder)?;
    let licence = *choice
        .iter()
        .find(|c| ["MIT", "BSD-3-Clause", "BSD-2-Clause", "ISC", "Zlib", "0BSD", "Unicode-3.0"].contains(c))
        .with_context(|| format!("no accepted licence in {spdx:?}"))?;
    // `LICENSE-MIT` or `LICENSE-MIT.txt` before `LICENSE`, and never the text
    // of another choice. Not by the stem: `LICENSE-Unicode-3.0` has a point.
    let named = |f: &&PathBuf| {
        let name = f.to_string_lossy().to_uppercase();
        let name = [".TXT", ".MD"].iter().find_map(|e| name.strip_suffix(e)).unwrap_or(&name);
        // `LICENSE-UNICODE` is without the version.
        let family = licence.strip_suffix("-3.0").unwrap_or(licence);
        [licence, family].iter().any(|l| name.ends_with(&format!("-{}", l.to_uppercase())))
    };
    let plain = |f: &&PathBuf| f.file_stem().is_some_and(|s| ["LICENSE", "LICENCE", "COPYING"].iter().any(|n| s == *n));
    if let Some(f) = files.iter().find(named).or_else(|| files.iter().find(plain)) {
        return Ok((licence.into(), tidy(&fs::read_to_string(f)?)));
    }
    // It asks for no notice, so the terms and where it comes from are enough.
    if licence == "0BSD" {
        let from = |key: &str| p[key].as_str().unwrap_or("").trim_end_matches(".git");
        let whose = format!("Copyright: the authors of {} {}", from("name"), from("repository"));
        return Ok((licence.into(), format!("{}\n\n{ZERO_BSD}", whose.trim_end())));
    }
    ensure!(licence == "MIT", "it has no licence file");
    // Some packages name the licence and forget the text. The authors stand in
    // for the copyright line, without their addresses.
    let authors: Vec<&str> =
        p["authors"].as_array().into_iter().flatten().filter_map(Value::as_str).map(without_address).collect();
    ensure!(!authors.is_empty(), "it has neither a licence file nor authors");
    let terms = mit.find("Permission is hereby granted").context("LICENSE-MIT has another form")?;
    Ok((licence.into(), tidy(&format!("MIT License\n\nCopyright (c) {}\n\n{}", authors.join(", "), &mit[terms..]))))
}

fn without_address(author: &str) -> &str {
    author.split('<').next().unwrap_or("").trim()
}

/// A text without line breaks inside a paragraph, for a narrow column, and
/// without lines that only decorate.
fn tidy(text: &str) -> String {
    let mut out = String::new();
    let mut before: Option<&str> = None;
    for line in text.lines().map(str::trim) {
        let line = line.trim_start_matches('\u{feff}');
        if !line.is_empty() && line.chars().all(|c| "=-*_#/".contains(c)) {
            before = None;
            continue;
        }
        if line.is_empty() {
            before = None;
            continue;
        }
        // A short line ended on purpose, and an item starts its own.
        let item = line.starts_with(['-', '*', '('])
            || line
                .split_once(['.', ')'])
                .is_some_and(|(n, _)| n.len() <= 2 && n.chars().all(|c| c.is_ascii_alphanumeric()));
        match before {
            None if out.is_empty() => {}
            None => out.push_str("\n\n"),
            Some(b) if b.len() < 50 || item || line.starts_with("Copyright") => out.push('\n'),
            Some(_) => out.push(' '),
        }
        // Several spaces are for a fixed-width page.
        for (i, word) in line.split_whitespace().enumerate() {
            if i > 0 {
                out.push(' ');
            }
            out.push_str(word);
        }
        before = Some(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraphs_become_one_line() {
        let long = "A line that goes on for long enough to be a full one of its paragraph";
        let text = format!("  Title\n  =====\n\n{long}\nand  ends.\n\n\n(a) {long}\n(b) more\nCopyright 1\n----\n");
        assert_eq!(tidy(&text), format!("Title\n\n{long} and ends.\n\n(a) {long}\n(b) more\nCopyright 1"));
    }

    #[test]
    fn a_missing_text_is_written_without_addresses() {
        let p = serde_json::json!({ "name": "x", "authors": ["A Person <a@example.org>", "B"] });
        let empty = std::env::temp_dir().join(format!("handos-licences-{}", std::process::id()));
        fs::create_dir_all(&empty).unwrap();
        let mit = include_str!("../../LICENSE-MIT");
        let got = text_of(&p, &empty, "MIT", "", mit);
        let bare = text_of(&p, &empty, "0BSD", "", mit);
        fs::write(empty.join("LICENSE-0BSD.txt"), "Zero").unwrap();
        let zero = text_of(&p, &empty, "0BSD", "", mit);
        fs::write(empty.join("LICENSE-UNICODE"), "Tables").unwrap();
        let two = text_of(&p, &empty, "(MIT OR Apache-2.0) AND Unicode-3.0", "Code", mit);
        let none = text_of(&serde_json::json!({}), &empty, "MIT", "", mit);
        let gpl = text_of(&p, &empty, "GPL-3.0-only", "", mit);
        let both = text_of(&p, &empty, "MIT AND GPL-2.0", "", mit);
        fs::remove_dir_all(&empty).unwrap();
        let (licence, text) = got.unwrap();
        assert_eq!(licence, "MIT");
        assert!(text.contains("Copyright (c) A Person, B\n\nPermission is") && !text.contains('@'), "{text}");
        assert_eq!(bare.unwrap().1, format!("Copyright: the authors of x\n\n{ZERO_BSD}"));
        assert_eq!(zero.unwrap(), ("0BSD".into(), "Zero".into()));
        assert_eq!(two.unwrap(), ("Apache-2.0 AND Unicode-3.0".into(), "Code\n\nTables".into()));
        assert!(none.is_err() && gpl.is_err() && both.is_err());
    }
}
