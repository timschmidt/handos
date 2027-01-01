//! Reads the three sources into pages.
use anyhow::{Context, bail, ensure};
use hand_reference::Kind;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// The order in which they are read.
const CHAPTERS: &[&str] = &[
    "app",
    "app-state",
    "limits",
    "permissions",
    "start",
    "variables",
    "numbers",
    "text",
    "format",
    "if",
    "loops",
    "functions",
    "vectors",
    "objects",
    "tuples",
    "option",
    "errors",
    "match",
    "structs",
    "enums",
    "closures",
    "iterators",
    "async",
    "modules",
    "types",
    "operators",
    "mistakes",
    "rust",
    "about",
];
const MODULES: &[&str] = &[
    "ui", "nav", "store", "files", "clock", "calendar", "contacts", "tasks", "notes", "gps", "map", "motion", "device",
    "buzz", "sound", "mic", "clip", "http", "messages",
];

/// Their functions are called on values of other types.
const TRAITS: &[&str] = &[
    "std::clone::Clone",
    "std::cmp::Eq",
    "std::cmp::Ord",
    "std::cmp::PartialEq",
    "std::cmp::PartialOrd",
    "std::iter::DoubleEndedIterator",
    "std::iter::ExactSizeIterator",
    "std::iter::Iterator",
];
/// What they give depends on the call, and Rune names only one of the types.
const GENERIC: &[&str] = &["::collect", "::sum", "::product", "::to", "::Ord::max", "::Ord::min"];
/// For the inside of Rune, for tests on a PC, or no use here.
const LEFT_OUT: &[&str] = &[
    "std::any::Hash",
    "std::hash",
    "std::io::Error",
    "std::macros",
    "std::mem",
    "std::test::Bencher",
    // HandOS does not install these: they need too much memory.
    "std::collections",
    "std::ops::generator",
    "std::stream",
];

/// How the owner is asked.
pub const PERMISSIONS: &[(&str, &str)] = &[
    ("calendar-read", "read your calendar"),
    ("calendar-change", "change your calendar"),
    ("contacts-read", "read your contacts"),
    ("contacts-change", "change your contacts"),
    ("tasks-read", "read your tasks"),
    ("tasks-change", "change your tasks"),
    ("notes-read", "read your notes"),
    ("notes-change", "change your notes"),
    ("gps", "know where you are"),
    ("mic", "use the microphone"),
    ("clip", "read what you copied"),
    ("wake", "run at set times"),
    ("http", "use this web host"),
    ("files", "ask for files of the card"),
    ("messages", "write messages for you to send"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Origin {
    Chapter,
    HandOs,
    Rune,
}

/// One page before it is laid out.
#[derive(Clone, Debug)]
pub struct Page {
    pub origin: Origin,
    pub kind: Kind,
    /// The path, or the title of a chapter.
    pub name: String,
    /// Short name of a chapter for links.
    pub slug: String,
    pub args: String,
    pub words: String,
    pub asks: String,
    pub see: String,
    /// An example of the result.
    pub gives: String,
    /// The type or module it belongs to.
    pub parent: String,
    /// Names and types of the arguments, and the type of the result.
    pub takes: Vec<(String, String)>,
    pub result: String,
    pub is_async: bool,
    /// Links that lead nowhere are mistakes.
    pub strict: bool,
    pub text: String,
}

impl Page {
    fn new(origin: Origin, kind: Kind, name: &str) -> Self {
        Self {
            origin,
            kind,
            name: name.into(),
            slug: String::new(),
            args: String::new(),
            words: String::new(),
            asks: String::new(),
            see: String::new(),
            gives: String::new(),
            parent: name.rsplit_once("::").map_or("", |p| p.0).into(),
            takes: Vec::new(),
            result: String::new(),
            is_async: false,
            strict: origin != Origin::Rune,
            text: String::new(),
        }
    }

    /// Takes the lines like `Words: …` out of a text.
    fn body(&mut self, text: &str) {
        let mut code = false;
        for line in text.lines() {
            code ^= line.starts_with("```");
            let field = line.split_once(": ").filter(|_| !code);
            let slot = match field.map(|f| f.0) {
                Some("Words") => &mut self.words,
                Some("Asks") => &mut self.asks,
                Some("See") => &mut self.see,
                Some("Gives" | "Sample") => &mut self.gives,
                _ => {
                    self.text += line;
                    self.text += "\n";
                    continue;
                }
            };
            *slot = field.map_or("", |f| f.1).trim().into();
        }
    }
}

pub fn read(folder: &Path) -> anyhow::Result<Vec<Page>> {
    let mut pages = Vec::new();
    all_listed(&folder.join("language"), CHAPTERS)?;
    all_listed(&folder.join("api"), MODULES)?;
    for slug in CHAPTERS {
        let text = super::read(&folder.join(format!("language/{slug}.md")))?;
        let (title, text) = text.strip_prefix("# ").and_then(|t| t.split_once('\n')).context("a title")?;
        let mut page = Page::new(Origin::Chapter, Kind::Chapter, title);
        page.slug = (*slug).into();
        page.parent.clear();
        page.body(text);
        pages.push(page);
    }
    for module in MODULES {
        let text = super::read(&folder.join(format!("api/{module}.md")))?;
        pages.extend(api(&text, Origin::HandOs).with_context(|| format!("api/{module}.md"))?);
    }
    let ours = api(&super::read(&folder.join("std.md"))?, Origin::Rune).context("std.md")?;
    pages.extend(rune(&super::read(&folder.join("std.txt"))?, &ours)?);
    Ok(pages)
}

/// Nobody shall write a page that never appears.
fn all_listed(folder: &Path, list: &[&str]) -> anyhow::Result<()> {
    for f in fs::read_dir(folder)? {
        let name = f?.file_name().to_string_lossy().into_owned();
        ensure!(name.strip_suffix(".md").is_some_and(|n| list.contains(&n)), "{name} is not in the list of pages");
    }
    Ok(())
}

/// A module as Markdown: `# name`, then `## declaration` for each function.
fn api(text: &str, origin: Origin) -> anyhow::Result<Vec<Page>> {
    let mut parts: Vec<(&str, String)> = Vec::new();
    let mut code = false;
    for line in text.lines() {
        code ^= line.starts_with("```");
        if !code && (line.starts_with("# ") || line.starts_with("## ")) {
            parts.push((line.trim_start_matches('#').trim(), String::new()));
        } else {
            let last = parts.last_mut().context("a text before the first heading")?;
            last.1 += line;
            last.1 += "\n";
        }
    }
    let mut pages: Vec<Page> = Vec::new();
    for (i, (head, text)) in parts.iter().enumerate() {
        let mut page = if i == 0 {
            Page::new(origin, Kind::Module, head)
        } else {
            declaration(head, origin).with_context(|| (*head).to_owned())?
        };
        page.body(text);
        ensure!(page.asks.is_empty() || PERMISSIONS.iter().any(|p| p.0 == page.asks), "no permission {}", page.asks);
        // The sample of a module is for all of its records.
        if i > 0 && page.gives.is_empty() && page.result.contains("Object") || page.result == "Result<Vec>" {
            page.gives.clone_from(&pages[0].gives);
        }
        pages.push(page);
    }
    if let Some(module) = pages.first_mut() {
        module.gives.clear();
    }
    Ok(pages)
}

/// `async gps::here() -> Result<Place>`
fn declaration(head: &str, origin: Origin) -> anyhow::Result<Page> {
    // Only a text for something that is known already.
    if let Some(name) = head.strip_prefix("type ").or_else(|| head.strip_prefix("text ")) {
        return Ok(Page::new(origin, Kind::Type, name));
    }
    let (is_async, head) = head.strip_prefix("async ").map_or((false, head), |h| (true, h));
    let (name, rest) = head.split_once('(').context("no arguments")?;
    let (args, result) = rest.rsplit_once(" -> ").unwrap_or((rest, ""));
    let args = args.strip_suffix(')').context("no closing bracket")?;
    let owner = name.rsplit("::").nth(1).unwrap_or("");
    let kind = if owner.starts_with(char::is_uppercase) { Kind::Method } else { Kind::Function };
    let mut page = Page::new(origin, kind, name);
    let mut depth = 0;
    let split = args.split(|c| {
        depth += i32::from(c == '(') - i32::from(c == ')');
        c == ',' && depth == 0
    });
    for a in split.map(str::trim).filter(|a| !a.is_empty()) {
        let (n, t) = a.split_once(": ").with_context(|| format!("no type for {a}"))?;
        page.takes.push((n.into(), t.into()));
    }
    page.args = format!("({args})");
    if is_async {
        page.args += ".await";
    }
    if !result.is_empty() {
        page.args += &format!(" -> {result}");
    }
    page.result = result.into();
    page.is_async = is_async;
    Ok(page)
}

/// Rune's documentation. A text of `ours` for the same name replaces it.
fn rune(text: &str, ours: &[Page]) -> anyhow::Result<Vec<Page>> {
    let mut found: BTreeMap<String, Page> = BTreeMap::new();
    let mut words: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for part in text.split("=== ").skip(1) {
        let (head, rest) = part.split_once('\n').context("no text")?;
        let (kind, name) = head.split_once(' ').context("no name")?;
        let mut page = Page::new(Origin::Rune, Kind::Module, name);
        let (mut args, mut gives, mut old) = (None, "", false);
        for line in rest.lines() {
            match line.split_once(' ').unwrap_or((line, "")) {
                ("|", t) => {
                    page.text += t;
                    page.text += "\n";
                }
                ("args", a) => args = Some(a),
                ("gives", g) => gives = g,
                ("old", _) => old = true,
                (w, _) => bail!("{name}: what is {w}?"),
            }
        }
        let inside = |l: &str| name.strip_prefix(l).is_some_and(|r| r.is_empty() || r.starts_with("::"));
        if LEFT_OUT.iter().any(|l| inside(l)) {
            continue;
        }
        // Rune marks the function that it wants to be used as the old one.
        if old && name != "std::string::String::split" {
            continue;
        }
        page.kind = match kind {
            "module" => Kind::Module,
            "type" | "struct" | "enum" => Kind::Type,
            "trait" => Kind::Trait,
            "macro" => Kind::Macro,
            "const" => Kind::Constant,
            // It says neither which is called on a value, nor names that one
            // always in the same way.
            "method" if args.is_some_and(|a| a.starts_with("self") || a.starts_with("this")) => Kind::Method,
            "method" if TRAITS.contains(&&*page.parent) || name == "std::string::String::split_str" => Kind::Method,
            "function" | "method" => Kind::Function,
            "variant" => {
                let short = name.rsplit("::").next().unwrap_or(name).to_owned();
                words.entry(page.parent).or_default().push(short);
                continue;
            }
            // A second name for something else.
            "other" => continue,
            _ => bail!("{name}: what is a {kind}?"),
        };
        if let Some(a) = args {
            let a = if page.kind == Kind::Method { a.split_once(", ").map_or("", |a| a.1) } else { a };
            page.args = format!("({})", a.replace("value1", "other"));
            if !gives.is_empty() && !GENERIC.iter().any(|g| name.ends_with(g)) {
                page.args += &format!(" -> {gives}");
            }
        }
        match found.get_mut(name) {
            None => {
                found.insert(name.into(), page);
            }
            // `i64` is a type and a module, `println` a macro and a function.
            Some(o) if o.kind == Kind::Module || page.kind == Kind::Macro => {
                page.text = if page.kind == Kind::Macro { page.text } else { format!("{}\n{}", page.text, o.text) };
                *o = page;
            }
            Some(o) if page.kind == Kind::Module => o.text += &page.text,
            Some(_) => {}
        }
    }
    for page in ours.iter().skip(1) {
        let old = found.get_mut(&page.name).with_context(|| format!("std.md: Rune has no {}", page.name))?;
        let examples = old.text.split("```rune\n").skip(1).filter_map(|e| e.split_once("```\n"));
        // The first ones are the simple ones.
        let examples: String = examples.take(2).map(|e| format!("\n```rune\n{}```\n", e.0)).collect();
        old.text = if page.text.contains("```") { page.text.clone() } else { format!("{}{examples}", page.text) };
        old.words.clone_from(&page.words);
        // Our own links must lead somewhere.
        old.strict = !old.text.contains("[`");
    }
    for (of, names) in words {
        if let Some(page) = found.get_mut(&of) {
            page.words =
                [&page.words, &names.join(", ")].map(String::as_str).join(", ").trim_matches([',', ' ']).into();
        }
    }
    // Types that only name the result of a function say nothing, unless we have
    // something to say about them.
    let has = |found: &BTreeMap<String, Page>, n: &str| found.values().any(|p| p.parent == n);
    for kind in [Kind::Type, Kind::Module] {
        let empty: Vec<String> = found
            .values()
            .filter(|p| p.kind == kind && !has(&found, &p.name) && !ours.iter().any(|o| o.name == p.name))
            .map(|p| p.name.clone())
            .collect();
        found.retain(|n, _| !empty.contains(n));
    }
    // A module, what is in it, then the modules inside.
    let mut pages: Vec<Page> = found.into_values().collect();
    let owner = |p: &Page| if matches!(p.kind, Kind::Module) { p.name.clone() } else { p.parent.clone() };
    let group = |p: &Page| match p.kind {
        Kind::Module => 0,
        Kind::Type | Kind::Trait => 1,
        Kind::Macro => 2,
        _ => 3,
    };
    pages.sort_by_cached_key(|p| {
        // The functions of a type come after it.
        if p.kind == Kind::Type || p.kind == Kind::Trait {
            (p.name.clone(), 0, String::new())
        } else {
            (owner(p), group(p), p.name.clone())
        }
    });
    Ok(pages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_declaration_is_taken_apart() {
        let p =
            declaration("async ui::Page::on(text: String, call: fn(s, row)) -> Option<Page>", Origin::HandOs).unwrap();
        assert_eq!((p.kind, &*p.name, &*p.parent), (Kind::Method, "ui::Page::on", "ui::Page"));
        assert_eq!(p.args, "(text: String, call: fn(s, row)).await -> Option<Page>");
        assert_eq!(p.takes[1], ("call".into(), "fn(s, row)".into()));
        assert!(p.is_async && p.result == "Option<Page>");
        assert!(declaration("ui::a(b)", Origin::HandOs).is_err(), "an argument without a type");
        assert!(api("text\n# a", Origin::HandOs).is_err());
    }
}
