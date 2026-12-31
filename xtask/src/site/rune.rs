//! The reference of Rune as pages: the same texts that `cargo xtask reference` packs for the device.
//!
//! A chapter is a page, a module of HandOS is one with all its functions, and so is a module of Rune.
use super::markdown::{piece, rune, short};
use super::{Page, escape, read, relative};
use crate::reference::sources::{Origin, PERMISSIONS, Page as Entry};
use crate::reference::{NOT_INSTALLED, Names};
use anyhow::Context;
use hand_reference::Kind;
use std::fmt::Write as _;

const SOURCE: &str = "docs/rune";

/// The file of the repository for each page that has one, for links from the guide.
pub fn places(all: &[Entry]) -> Vec<(String, String)> {
    let chapters = all.iter().filter(|p| p.origin == Origin::Chapter);
    let modules = all.iter().filter(|p| p.origin == Origin::HandOs && p.kind == Kind::Module);
    let chapters = chapters.map(|p| (format!("{SOURCE}/language/{}.md", p.slug), chapter(p)));
    chapters.chain(modules.map(|p| (format!("{SOURCE}/api/{}.md", p.name), functions(&p.name)))).collect()
}

fn chapter(p: &Entry) -> String {
    format!("rune/language/{}.html", p.slug)
}

fn functions(module: &str) -> String {
    format!("rune/functions/{module}.html")
}

/// The page of an entry, and its place there.
fn address(all: &[Entry], p: &Entry) -> (String, String) {
    let module = match p.origin {
        Origin::Chapter => return (chapter(p), String::new()),
        Origin::HandOs => p.name.split("::").next().unwrap_or(""),
        Origin::Rune => home(all, &p.name),
    };
    let page = if p.origin == Origin::HandOs {
        functions(module)
    } else {
        format!("rune/std/{}.html", module.replace("::", "-"))
    };
    let inside = p.name.strip_prefix(module).unwrap_or(&p.name).trim_start_matches("::");
    (page, inside.replace("::", "."))
}

/// The module of Rune in which a name lies, or the name itself if it is one.
fn home<'a>(all: &'a [Entry], name: &'a str) -> &'a str {
    let is_module = |n: &str| all.iter().any(|p| p.origin == Origin::Rune && p.kind == Kind::Module && p.name == n);
    let mut n = name;
    while !is_module(n) {
        match n.rsplit_once("::") {
            Some((above, _)) => n = above,
            None => return "std",
        }
    }
    n
}

pub fn pages(all: &[Entry], problems: &mut Vec<String>) -> anyhow::Result<Vec<Page>> {
    let names = Names::new(all)?;
    let mut out = Vec::new();
    // Chapters, with a way from each to the next.
    let chapters: Vec<&Entry> = all.iter().filter(|p| p.origin == Origin::Chapter).collect();
    for (i, p) in chapters.iter().enumerate() {
        let to = chapter(p);
        let near = |i: usize| chapters.get(i).map(|p| (chapter(p), p.name.clone()));
        let (before, after) = (i.checked_sub(1).and_then(near), near(i + 1));
        let pair = |p: &Option<(String, String)>| p.clone();
        let (before, after) = (pair(&before), pair(&after));
        let turn = super::turn(
            &to,
            before.as_ref().map(|b| (&*b.0, &*b.1)).or(Some(("rune/index.html", "The reference"))),
            after.as_ref().map(|a| (&*a.0, &*a.1)),
        );
        let body = format!("<h1>{}</h1>\n{}{turn}", escape(&p.name), entry(all, &names, p, &to, problems));
        let about = short(&first(p));
        out.push(Page::text(&to, &format!("{SOURCE}/language/{}.md", p.slug), p.name.clone(), about, body));
    }
    for m in all.iter().filter(|p| p.kind == Kind::Module) {
        let (to, _) = address(all, m);
        let inside: Vec<&Entry> =
            all.iter().filter(|p| p.origin == m.origin && p.kind != Kind::Module && address(all, p).0 == to).collect();
        let mut body = format!("<h1><code>{}</code></h1>\n{}", escape(&m.name), entry(all, &names, m, &to, problems));
        if inside.len() > 1 {
            body += "<ul class=\"names\">\n";
            for p in &inside {
                let _ = writeln!(body, "<li><a href=\"#{}\"><code>{}</code></a></li>", address(all, p).1, shown(m, p));
            }
            body += "</ul>\n";
        }
        for p in inside {
            let _ = writeln!(body, "<h2 id=\"{}\"><code>{}</code></h2>", address(all, p).1, escape(&p.name));
            body += &entry(all, &names, p, &to, problems);
        }
        body = format!("<p class=\"above\"><a href=\"../index.html\">The reference</a></p>\n{body}");
        let source = match m.origin {
            Origin::HandOs => format!("{SOURCE}/api/{}.md", m.name),
            _ => format!("{SOURCE}/std.txt"),
        };
        out.push(Page::text(&to, &source, m.name.clone(), short(&first(m)), body));
    }
    out.push(index(all, &chapters)?);
    Ok(out)
}

/// The first sentence of its text, without marks and examples.
fn first(p: &Entry) -> String {
    let mut line = String::new();
    let mut code = false;
    for l in p.text.lines().map(str::trim) {
        let fence = l.starts_with("```");
        code ^= fence;
        if code || fence || l.starts_with(['#', '[']) && line.is_empty() && !l.contains("](") {
            continue;
        }
        // The end of a paragraph, or of the first line of a list.
        if !line.is_empty() && (l.is_empty() || l.starts_with("- ")) {
            break;
        }
        line = format!("{line} {}", l.trim_start_matches("- ")).trim().to_owned();
    }
    // `[words](target)`
    let mut out = String::new();
    let mut rest = line.as_str();
    while let Some((before, after)) = rest.split_once("](") {
        out += before;
        rest = after.split_once(')').map_or("", |r| r.1);
    }
    // Stars are emphasis outside of code, and signs in it.
    let out = (out + rest).replace(['[', ']'], "");
    let parts = out.split('`').enumerate();
    let out: String = parts.map(|(i, t)| if i % 2 == 0 { t.replace('*', "") } else { t.to_owned() }).collect();
    let sentence = out.split_once(". ").map_or(out.as_str(), |s| s.0);
    sentence.trim_end_matches(['.', ':', ' ']).to_owned()
}

/// A name as it stands in the list of its module.
fn shown(module: &Entry, p: &Entry) -> String {
    let inside = p.name.strip_prefix(&module.name).unwrap_or(&p.name).trim_start_matches("::");
    escape(&if p.kind == Kind::Macro { format!("{inside}!") } else { inside.to_owned() })
}

/// How it is written in a program, its text, what it asks for, and what else to read.
fn entry(all: &[Entry], names: &Names<'_>, p: &Entry, page: &str, problems: &mut Vec<String>) -> String {
    let link = |target: &str| {
        let (to, at) = address(all, &all[names.find(target, p)?]);
        Some(match (to == page, at.is_empty()) {
            (true, false) => format!("#{at}"),
            (_, true) => relative(page, &to),
            _ => format!("{}#{at}", relative(page, &to)),
        })
    };
    let last = p.name.rsplit("::").next().unwrap_or(&p.name);
    let mut out = match p.kind {
        Kind::Method => format!(".{last}{}", p.args),
        Kind::Function => format!("{}{}", p.name, p.args),
        Kind::Macro => format!("{last}!( )"),
        _ => String::new(),
    };
    if !out.is_empty() {
        out = format!("<p class=\"declaration\"><code>{}</code></p>\n", escape(&out));
    }
    // Two things that only the reader on the device knows, and words that only say that an example follows.
    let lines = p.text.lines().filter(|l| !["Basic usage:", "Usage:", "For example:"].contains(&l.trim()));
    let text: String =
        lines.map(|l| l.strip_prefix("N: ").map_or(format!("{l}\n"), |note| format!("> {note}\n"))).collect();
    out += &piece(&text, &link, &|kind, code| example(kind, code, p.origin == Origin::Rune));
    if !p.gives.is_empty() && p.result.contains("Object") {
        let _ =
            writeln!(out, "<p>It looks like this:</p>\n<pre tabindex=\"0\"><code>{}</code></pre>", escape(&p.gives));
    }
    if let Some((_, asks)) = PERMISSIONS.iter().find(|a| a.0 == p.asks) {
        let more = link("permissions").unwrap_or_default();
        let _ = writeln!(
            out,
            "<p class=\"note\">HandOS first asks the owner whether the app may {asks}: see <a href=\"{more}\">What an app \
             may do</a>.</p>"
        );
    }
    let mut see = Vec::new();
    for s in p.see.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        match (link(s), names.find(s, p)) {
            (Some(to), Some(n)) => see.push(format!("<a href=\"{to}\">{}</a>", escape(&all[n].name))),
            _ => problems.push(format!("the reference, {}: see {s}?", p.name)),
        }
    }
    if !see.is_empty() {
        let _ = writeln!(out, "<p class=\"see\">See also: {}</p>", see.join(", "));
    }
    out
}

/// An example as HTML; `None` if it is not for people who write apps.
fn example(kind: &str, code: &str, of_rune: bool) -> Option<String> {
    let mut kind = kind.split([',', ' ']).map(str::trim);
    let language = kind.next().unwrap_or("");
    let rest: Vec<&str> = kind.collect();
    if language == "rust" || rest.contains(&"ignore") {
        return None;
    }
    if !["rune", ""].contains(&language) {
        return Some(format!("<pre class=\"output\" tabindex=\"0\"><code>{}</code></pre>\n", escape(code)));
    }
    if of_rune && NOT_INSTALLED.iter().any(|w| code.contains(w)) {
        return None;
    }
    // Rustdoc hides lines that begin with a #.
    let lines = code.lines().map(|l| if l == "#" { "" } else { l.strip_prefix("# ").unwrap_or(l) });
    let code = lines.collect::<Vec<_>>().join("\n");
    let stops = rest.contains(&"fails") || rest.contains(&"should_panic");
    let before = if stops { "<p>This stops with an error:</p>\n" } else { "" };
    Some(format!("{before}{}", rune(code.trim_matches('\n'))))
}

fn index(all: &[Entry], chapters: &[&Entry]) -> anyhow::Result<Page> {
    let out = "rune/index.html";
    let mut body = read("site/pages/rune.html")?;
    let line = |p: &Entry, name: String| {
        let to = relative(out, &address(all, p).0);
        format!("<li><a href=\"{to}\">{name}</a> <span>{}</span></li>\n", escape(&short(&first(p))))
    };
    let modules = |o: Origin| {
        let of = all.iter().filter(move |p| p.kind == Kind::Module && p.origin == o);
        of.map(|p| line(p, format!("<code>{}</code>", escape(&p.name)))).collect::<String>()
    };
    for (mark, list) in [
        ("{{chapters}}", chapters.iter().map(|p| line(p, escape(&p.name))).collect()),
        ("{{functions}}", modules(Origin::HandOs)),
        ("{{std}}", modules(Origin::Rune)),
    ] {
        body.find(mark).with_context(|| format!("no {mark} in site/pages/rune.html"))?;
        body = body.replace(mark, &format!("<ul class=\"rows\">\n{list}</ul>"));
    }
    let about =
        "The language Rune, the functions of HandOS and the standard functions, for apps that you write yourself.";
    Ok(Page::text(out, SOURCE, "Writing apps in Rune".into(), about.into(), body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gate::root;
    use std::collections::BTreeSet;

    #[test]
    fn every_entry_has_one_place() {
        let all = crate::reference::sources::read(&root().join(SOURCE)).unwrap();
        let places: BTreeSet<_> = all.iter().map(|p| address(&all, p)).collect();
        assert_eq!(places.len(), all.len());
        let of = |n: &str| address(&all, all.iter().find(|p| p.name == n || p.slug == n).unwrap());
        assert_eq!(of("gps::here"), ("rune/functions/gps.html".into(), "here".into()));
        assert_eq!(of("std::option::Option::map"), ("rune/std/std-option.html".into(), "Option.map".into()));
        assert_eq!(of("loops").0, "rune/language/loops.html");
        let mut problems = Vec::new();
        let made = pages(&all, &mut problems).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        // What is linked has to be there: every place has its page.
        let made: BTreeSet<_> = made.iter().map(|p| p.out.clone()).collect();
        assert!(places.iter().all(|p| made.contains(&p.0)));
    }

    #[test]
    fn the_first_sentence_has_no_marks() {
        let mut p = crate::reference::sources::read(&root().join(SOURCE)).unwrap().remove(0);
        p.text = "\n```rune main\nlet a = 1;\n```\nA [link](there)\nand `1.5`. More".into();
        assert_eq!(first(&p), "A link and 1.5");
        p.text = "- `*` is *times*\n- `/` divides".into();
        assert_eq!(first(&p), "* is times");
    }
}
