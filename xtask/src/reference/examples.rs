//! Runs the examples with the real Rune, in the tool `tests/original` of the
//! crate.
//!
//! The HandOS functions are stand-ins, made from the same declarations as
//! their pages: they check number and types of the arguments, and give a value
//! of the right type back. An app is started and shown, and each of its
//! handlers is called once.
use anyhow::{Context, bail, ensure};
use hand_reference::Kind;
use hand_reference::format::form;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::markdown::Example;
use super::sources::{self, Origin, Page};

const COMPILER: &str = "+1.100.0";
const TOOL: &str = "tests/original";
/// Which examples were run last, in the crate.
pub const MARK: &str = "data/examples.sha256";

const APP: &str = r#"
pub async fn __app() {
    let s = start();
    let i = 0;
    loop {
        __CALLS = [];
        __OPEN = [];
        assert!(view(s) is ui::Page, "view gives no page");
        if i >= __CALLS.len() {
            break;
        }
        __call(__CALLS[i], s).await;
        i += 1;
        // A page that was opened, and its handlers.
        for open in __OPEN {
            let j = 0;
            loop {
                __CALLS = [];
                assert!(__call(open, s).await is ui::Page, "an opened page is no page");
                if j >= __CALLS.len() {
                    break;
                }
                __call(__CALLS[j], s).await;
                j += 1;
            }
        }
    }
    __plain(s);
    if __HAS_WAKE {
        __wake(s);
    }
}

async fn __call(c, s) {
    let (f, a) = c;
    let r = match a {
        [] => f(s),
        [x] => f(s, x),
        [x, y] => f(s, x, y),
    };
    if r is std::future::Future { r.await } else { r }
}

// The state may hold plain data only.
fn __plain(v) {
    match v {
        v if v is Vec => for x in v { __plain(x); },
        v if v is Object => for (_, x) in v { __plain(x); },
        v if v is Tuple => for x in v { __plain(x); },
        v => assert!(v is i64 || v is f64 || v is String || v is bool, "not plain data in the state"),
    }
}
"#;

/// All that decides whether they work.
pub fn mark(examples: &[Example]) -> String {
    let mut sum = Sha256::new();
    for e in examples {
        sum.update(format!("{e:?}\n"));
    }
    sum.finalize().iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// A value of a type, as Rune code.
fn sample(ty: &str, page: &Page) -> String {
    let inner = |outer: &str| ty.strip_prefix(outer).and_then(|t| t.strip_suffix('>'));
    if let Some(t) = inner("Result<") {
        return format!("Ok({})", sample(t, page));
    }
    if let Some(t) = inner("Option<") {
        return format!("Some({})", sample(t, page));
    }
    match ty {
        "Vec" if !page.gives.is_empty() => format!("[{}]", page.gives),
        _ if !page.gives.is_empty() => page.gives.clone(),
        "" | "()" => "()".into(),
        "String" => "\"text\"".into(),
        "i64" => "20811".into(),
        "f64" | "number" => "1.5".into(),
        "bool" => "true".into(),
        "Vec" => "[]".into(),
        "Object" => "#{}".into(),
        "Place" => "#{ lat: 38.89, lon: -77.03 }".into(),
        "any" => "120".into(),
        // One of the types of the module.
        own => format!("{own} {{}}"),
    }
}

/// The HandOS functions in Rune.
fn stand_ins(pages: &[Page]) -> anyhow::Result<String> {
    let mut out = String::from("\nstatic __CALLS = [];\nstatic __OPEN = [];\n");
    let ours = |p: &&Page| p.origin == Origin::HandOs;
    for module in pages.iter().filter(ours).filter(|p| p.kind == Kind::Module) {
        writeln!(out, "mod {} {{", module.name)?;
        let inside = || pages.iter().filter(ours).filter(|p| p.name.starts_with(&format!("{}::", module.name)));
        for f in inside().filter(|p| p.kind == Kind::Function) {
            function(&mut out, f)?;
        }
        for t in inside().filter(|p| p.kind == Kind::Type) {
            let name = t.name.rsplit("::").next().unwrap_or("");
            writeln!(out, "pub struct {name} {{}}\nimpl {name} {{")?;
            for f in pages.iter().filter(|p| p.kind == Kind::Method && p.parent == t.name) {
                function(&mut out, f)?;
            }
            out += "}\n";
        }
        out += "}\n";
    }
    Ok(out)
}

fn function(out: &mut String, page: &Page) -> anyhow::Result<()> {
    let name = page.name.rsplit("::").next().unwrap_or("");
    let method = page.kind == Kind::Method;
    let names: Vec<&str> = method.then_some("self").into_iter().chain(page.takes.iter().map(|t| &*t.0)).collect();
    // Rune allows no `pub` inside of `impl`.
    let public = if method { "" } else { "pub " };
    writeln!(out, "{public}{}fn {name}({}) {{", if page.is_async { "async " } else { "" }, names.join(", "))?;
    for (n, ty) in &page.takes {
        let is = match ty.as_str() {
            "any" => continue,
            "number" => format!("{n} is i64 || {n} is f64"),
            "Place" => format!("{n} is Object && {n}.contains_key(\"lat\") && {n}.contains_key(\"lon\")"),
            "Option<Place>" => format!("{n} is Option"),
            "String" | "i64" | "f64" | "bool" | "Vec" | "Object" => format!("{n} is {ty}"),
            t if t.starts_with("fn(s") => {
                let args = t.trim_start_matches("fn(s").trim_end_matches(')').trim_start_matches(", ");
                let args: Vec<&str> = args.split(", ").filter(|a| !a.is_empty()).collect();
                let args = args.iter().map(|a| {
                    Ok(match *a {
                        "row" => "0",
                        "key" => "\"a\"",
                        "x" | "y" => "10",
                        "c" => "Ink {}",
                        "value" => "value",
                        other => bail!("what is {other} in {t}?"),
                    })
                });
                let args = args.collect::<anyhow::Result<Vec<_>>>()?.join(", ");
                let list = if page.name.starts_with("nav::") { "__OPEN" } else { "__CALLS" };
                writeln!(out, "crate::{list}.push(({n}, [{args}]));")?;
                continue;
            }
            other => bail!("{}: what is the type {other}?", page.name),
        };
        writeln!(out, "assert!({is}, \"{}: {n} is no {ty}\");", page.name)?;
    }
    let own = page.parent.rsplit("::").next().unwrap_or("");
    let gives = if method && page.result == own { "self".into() } else { sample(&page.result, page) };
    writeln!(out, "{gives}\n}}")?;
    Ok(())
}

/// The whole program for an example, and the function to call.
fn program(e: &Example, stand_ins: &str) -> anyhow::Result<(&'static str, String)> {
    let (before, after) = form::around(e.form).unwrap_or(("async fn part() {\n", "}\n"));
    // In HandOS it ignores the state. A function written in Rune, like the one
    // that stands in for it here, cannot.
    let text = e.code.replace(", nav::back)", ", |s| nav::back())");
    let mut code = format!("{before}{text}\n{after}");
    let is_app = code.contains("pub fn view(");
    code += stand_ins;
    if is_app {
        let wakes = e.code.contains("pub fn wake(");
        code += APP;
        writeln!(code, "const __HAS_WAKE = {wakes};\nfn __wake(s) {{ {} }}", if wakes { "wake(s);" } else { "" })?;
    }
    Ok((
        if e.build_only {
            "build"
        } else if is_app {
            "__app"
        } else {
            "main"
        },
        code,
    ))
}

pub fn run(root: &Path, examples: &[Example], only: Option<&str>) -> anyhow::Result<()> {
    let some: Vec<&Example> = examples.iter().filter(|e| only.is_none_or(|n| e.page == n)).collect();
    ensure!(!some.is_empty(), "no examples");
    let stand_ins = stand_ins(&sources::read(&root.join("docs/rune"))?)?;
    let mut input = String::new();
    for e in &some {
        let (call, code) = program(e, &stand_ins)?;
        write!(input, "=== {call}\n{code}")?;
    }
    let mut tool = cargo(root, &root.join(super::CRATE).join(TOOL))
        .args(["run", "--quiet", "--locked", "-j", "4"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("cannot run cargo")?;
    let mut pipe = tool.stdin.take().context("no input")?;
    let feed = std::thread::spawn(move || pipe.write_all(input.as_bytes()));
    let out = tool.wait_with_output()?;
    ensure!(out.status.success(), "the tool in {TOOL} failed");
    feed.join().ok().context("the tool stopped reading")??;
    let out = String::from_utf8(out.stdout)?;
    let answers: Vec<&str> = out.split("=== ").skip(1).collect();
    ensure!(answers.len() == some.len(), "{} answers to {} examples", answers.len(), some.len());

    let (mut bad, mut counts) = (0, [0; 4]);
    for (e, answer) in some.iter().zip(answers) {
        let (state, printed) = answer.split_once('\n').context("half an answer")?;
        let printed = printed.trim_end();
        let why = match (state, e.panics) {
            ("ok", true) => Some("should stop with an error"),
            ("failed", false) => Some("failed"),
            ("ok", false) if e.output.as_ref().is_some_and(|o| o.trim_end() != printed) => {
                Some("prints something else")
            }
            _ => None,
        };
        if let Some(why) = why {
            bad += 1;
            let printed: Vec<&str> = printed.lines().take(25).collect();
            println!("--- {} {why}\n{}\n>>>\n{}", e.page, e.code, printed.join("\n"));
        }
        counts[if e.build_only {
            0
        } else if e.panics {
            1
        } else {
            2
        }] += 1;
        counts[3] += usize::from(e.output.is_some());
    }
    ensure!(bad == 0, "{bad} of {} examples failed", some.len());
    println!(
        "{} examples run, {} of them with checked output; {} stop with an error as they should; {} only compiled",
        counts[2], counts[3], counts[1], counts[0]
    );
    if only.is_none() {
        fs::write(root.join(super::CRATE).join(MARK), mark(examples) + "\n")?;
    }
    Ok(())
}

fn cargo(root: &Path, folder: &Path) -> Command {
    let mut c = Command::new("cargo");
    // This command's own compiler must not be inherited.
    c.env_remove("RUSTUP_TOOLCHAIN").env_remove("CARGO").env("CARGO_TARGET_DIR", root.join("target"));
    c.current_dir(folder).arg(COMPILER);
    c
}

/// Makes `docs/rune/std.txt` with a changed copy of Rune: its documentation
/// can only be reached from inside.
pub fn export(root: &Path) -> anyhow::Result<()> {
    let tool = root.join(super::CRATE).join(TOOL);
    let meta = cargo(root, &tool).args(["metadata", "--locked", "--format-version", "1"]).output()?;
    ensure!(meta.status.success(), "{}", String::from_utf8_lossy(&meta.stderr));
    let meta: serde_json::Value = serde_json::from_slice(&meta.stdout)?;
    let packages = meta["packages"].as_array().context("no packages")?;
    let rune = packages.iter().find(|p| p["name"] == "rune").context("no Rune")?;
    let from = PathBuf::from(rune["manifest_path"].as_str().context("no path")?);
    let from = from.ancestors().nth(3).context("Rune lies elsewhere")?;

    let copy = root.join("target/rune-reference");
    if copy.exists() {
        fs::remove_dir_all(&copy)?;
    }
    fs::create_dir_all(copy.join("rune"))?;
    for name in ["Cargo.toml", "crates"] {
        copy_all(&from.join(name), &copy.join("rune").join(name))?;
    }
    let change = |file: &str, old: &str, new: &str| -> anyhow::Result<()> {
        let path = copy.join("rune/crates/rune").join(file);
        let text = super::read(&path)?;
        ensure!(text.matches(old).count() == 1, "{file}: Rune has changed, look for {old:?}");
        Ok(fs::write(path, text.replace(old, new))?)
    };
    let manifest = super::read(&copy.join("rune/crates/rune/Cargo.toml"))?;
    let doc = manifest.lines().find(|l| l.starts_with("doc = [")).context("no feature doc")?;
    change("Cargo.toml", doc, "doc = [\"alloc\", \"rune-core/doc\"]")?;
    change("src/lib.rs", "pub(crate) mod doc;", "pub mod export;")?;
    let lookup = "    #[cfg(any(feature = \"cli\", feature = \"languageserver\", feature = \"emit\"))]\n    pub(crate) fn lookup_meta_by_hash(";
    change(
        "src/compile/context.rs",
        lookup,
        "    pub(crate) fn iter_meta(&self) -> impl Iterator<Item = &ContextMeta> {\n        self.meta.iter()\n    }\n\n    \
         pub(crate) fn lookup_meta_by_hash(",
    )?;
    fs::copy(tool.join("export.rs"), copy.join("rune/crates/rune/src/export.rs"))?;
    fs::create_dir_all(copy.join("src"))?;
    fs::copy(tool.join("export-main.rs"), copy.join("src/main.rs"))?;
    fs::write(
        copy.join("Cargo.toml"),
        "[package]\nname = \"rune-export\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\n[workspace]\nexclude = [\"rune\"]\n\n\
         [dependencies]\nrune = { path = \"rune/crates/rune\", default-features = false, features = [\"std\", \"doc\"] }\n",
    )?;
    let out = cargo(root, &copy).args(["run", "--quiet", "-j", "4"]).stderr(Stdio::inherit()).output()?;
    ensure!(out.status.success(), "the export failed");
    fs::write(root.join("docs/rune/std.txt"), &out.stdout)?;
    fs::remove_dir_all(&copy)?;
    println!("docs/rune/std.txt: {} bytes. Read the changes, then run `cargo xtask reference`.", out.stdout.len());
    Ok(())
}

fn copy_all(from: &Path, to: &Path) -> anyhow::Result<()> {
    if from.is_dir() {
        fs::create_dir_all(to)?;
        for e in fs::read_dir(from)? {
            let name = e?.file_name();
            copy_all(&from.join(&name), &to.join(&name))?;
        }
    } else {
        fs::copy(from, to).with_context(|| from.display().to_string())?;
    }
    Ok(())
}
