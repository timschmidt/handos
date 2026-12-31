//! What must be right in the finished site: links and anchors, words for pictures, names that are there once, nothing
//! from elsewhere, nothing that the page's own rules forbid, colours that can be read, and the size of Home.
use super::{FOLDER, HOME_BYTES, plain};
use anyhow::Context;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// A tag with its attributes, the entities in them replaced.
#[derive(Debug, PartialEq)]
struct Tag {
    name: String,
    attributes: Vec<(String, String)>,
}

impl Tag {
    fn get(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|a| a.0 == name).map(|a| a.1.as_str())
    }
}

/// The tags of a page, without what stands in remarks, scripts and styles. Enough for what this tool and people write;
/// it is no judge of HTML.
fn tags(html: &str) -> Vec<Tag> {
    let mut all = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        rest = &rest[at + 1..];
        if let Some(r) = rest.strip_prefix("!--") {
            rest = r.split_once("-->").map_or("", |r| r.1);
            continue;
        }
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        }
        let end = |s: &str, stop: &[char]| s.find(|c: char| c.is_whitespace() || stop.contains(&c)).unwrap_or(s.len());
        let n = end(rest, &['>', '/']);
        let mut tag = Tag { name: rest[..n].to_ascii_lowercase(), attributes: Vec::new() };
        rest = rest[n..].trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        while !rest.is_empty() && !rest.starts_with('>') {
            let n = end(rest, &['>', '=', '/']).max(1);
            let name = rest[..rest.ceil_char_boundary(n)].to_ascii_lowercase();
            rest = rest[rest.ceil_char_boundary(n)..].trim_start();
            let mut value = "";
            if let Some(r) = rest.strip_prefix('=') {
                let r = r.trim_start();
                (value, rest) = match r.chars().next() {
                    Some(q @ ('"' | '\'')) => r[1..].split_once(q).unwrap_or((&r[1..], "")),
                    _ => r.split_at(end(r, &['>'])),
                };
            }
            let value = value.replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
            tag.attributes.push((name, value));
            rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        }
        if ["script", "style"].contains(&&*tag.name) {
            rest = rest.find(&format!("</{}", tag.name)).map_or("", |at| &rest[at..]);
        }
        all.push(tag);
    }
    all
}

fn files(dir: &Path, all: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    for e in fs::read_dir(dir).with_context(|| dir.display().to_string())? {
        let p = e?.path();
        if p.is_dir() { files(&p, all)? } else { all.push(p) }
    }
    Ok(())
}

/// Every mistake, with its page.
pub fn all(site: &Path) -> anyhow::Result<Vec<String>> {
    let mut every = Vec::new();
    files(site, &mut every)?;
    every.sort();
    let name = |p: &Path| p.strip_prefix(site).unwrap_or(p).to_string_lossy().into_owned();
    let mut pages = BTreeMap::new();
    let mut bad = Vec::new();
    for f in &every {
        let ending = f.extension().and_then(|e| e.to_str()).unwrap_or("");
        if ending == "html" {
            pages.insert(name(f), tags(&fs::read_to_string(f)?));
        } else if ending == "css" {
            let css = fs::read_to_string(f)?;
            if css.contains("@import")
                || css.contains("url(http")
                || css.contains("url(\"http")
                || css.contains("//cdn")
            {
                bad.push(format!("{}: loads something from elsewhere", name(f)));
            }
        }
    }
    let ids: BTreeMap<&str, BTreeSet<&str>> = pages
        .iter()
        .map(|(p, tags)| (p.as_str(), tags.iter().filter_map(|t| t.get("id")).collect::<BTreeSet<_>>()))
        .collect();
    let there: BTreeSet<String> = every.iter().map(|f| name(f)).collect();
    for (page, tags) in &pages {
        let mut say = |what: String| bad.push(format!("{page}: {what}"));
        one(tags, &mut say);
        for t in tags {
            for a in ["href", "src"] {
                let Some(to) = t.get(a) else { continue };
                if let Err(why) = leads(page, to, &there, &ids) {
                    say(format!("{to}: {why}"));
                }
            }
        }
    }
    match fs::read_to_string(site.join("style.css")) {
        Ok(css) => bad.extend(colours(&css)),
        Err(_) => bad.push("there is no style.css".into()),
    }
    let home = home_bytes(site)?;
    if home > HOME_BYTES {
        bad.push(format!("Home loads {home} bytes, more than {HOME_BYTES}"));
    }
    Ok(bad)
}

fn from_elsewhere(to: &str) -> bool {
    to.contains("://") || to.starts_with("//")
}

/// What can be seen in a page alone.
fn one(tags: &[Tag], say: &mut dyn FnMut(String)) {
    let count = |n: &str| tags.iter().filter(|t| t.name == n).count();
    for n in ["h1", "title", "main"] {
        if count(n) != 1 {
            say(format!("{} times <{n}>, not once", count(n)));
        }
    }
    if tags.iter().find(|t| t.name == "html").and_then(|t| t.get("lang")).is_none() {
        say("does not say its language".into());
    }
    let rules = tags.iter().find(|t| t.get("http-equiv") == Some("Content-Security-Policy"));
    if rules.and_then(|t| t.get("content")).is_none_or(|c| !c.starts_with("default-src 'none'")) {
        say("has no Content-Security-Policy that begins with nothing".into());
    }
    let mut seen = BTreeSet::new();
    for t in tags {
        if let Some(id) = t.get("id")
            && !seen.insert(id)
        {
            say(format!("the id {id} is there twice"));
        }
        if t.name == "img" && t.get("alt").is_none() {
            say(format!("the picture {} has no alt", t.get("src").unwrap_or("?")));
        }
        // These load at once; a link to another page may lead anywhere.
        let loaded = match t.name.as_str() {
            "a" | "area" => None,
            "link" => t.get("href").filter(|_| t.get("rel") != Some("canonical")),
            _ => t.get("src").or(t.get("srcset")).or(t.get("poster")).or(t.get("data")),
        };
        if let Some(to) = loaded.filter(|to| from_elsewhere(to)) {
            say(format!("{to} is loaded from elsewhere"));
        }
        if t.get("action").is_some() {
            say("a form that sends something".into());
        }
        // The rules of the page would switch these off without a word.
        if t.get("style").is_some() || t.name == "style" {
            say(format!("a style inside of the page, at <{}>", t.name));
        }
        if t.name == "script" && t.get("src").is_none() || t.attributes.iter().any(|a| a.0.starts_with("on")) {
            say(format!("a script inside of the page, at <{}>", t.name));
        }
    }
}

/// Follows a link as a browser does.
fn leads(
    page: &str,
    to: &str,
    there: &BTreeSet<String>,
    ids: &BTreeMap<&str, BTreeSet<&str>>,
) -> Result<(), &'static str> {
    if from_elsewhere(to) || ["mailto:", "data:", "blob:"].iter().any(|s| to.starts_with(s)) {
        return Ok(());
    }
    let (path, anchor) = to.split_once('#').unwrap_or((to, ""));
    let path = path.split('?').next().unwrap_or("");
    let target = match path.strip_prefix(FOLDER) {
        Some(whole) if page == "404.html" => whole.to_owned(),
        _ if path.starts_with('/') => return Err("not relative"),
        _ if path.is_empty() => page.to_owned(),
        _ => {
            let place = Path::new(page).parent().unwrap_or(Path::new("")).join(path);
            plain(&place).ok_or("leaves the site")?.to_string_lossy().into_owned()
        }
    };
    if !there.contains(&target) {
        // Also for a folder: from a disk no index.html is found by itself.
        return Err("is not there");
    }
    let anchors = ids.get(target.as_str());
    if !anchor.is_empty() && anchors.is_some_and(|a| !a.contains(anchor)) {
        return Err("no such place on that page");
    }
    Ok(())
}

/// Home and everything that it loads.
pub fn home_bytes(site: &Path) -> anyhow::Result<u64> {
    let html = fs::read_to_string(site.join("index.html"))?;
    let mut parts = BTreeSet::new();
    for t in tags(&html).iter().filter(|t| t.name != "a") {
        parts.extend(
            [t.get("src"), t.get("href")].into_iter().flatten().filter(|p| !from_elsewhere(p)).map(str::to_owned),
        );
    }
    let sizes = parts.iter().filter_map(|p| fs::metadata(site.join(p)).ok()).map(|m| m.len());
    Ok(html.len() as u64 + sizes.sum::<u64>())
}

/// The pairs of colours that carry words, after WCAG 2.2, 1.4.3: 4.5 to 1.
fn colours(css: &str) -> Vec<String> {
    let mut bad = Vec::new();
    // The first `:root` is the light one, the second, inside of the question for darkness, the dark one.
    let blocks: Vec<&str> = css.split(":root").skip(1).filter_map(|b| b.split('}').next()).collect();
    if blocks.len() != 2 {
        return vec![format!("style.css: {} times :root, not twice", blocks.len())];
    }
    for (name, block) in ["light", "dark"].iter().zip(blocks) {
        let colour = |v: &str| {
            let hex = block.split_once(&format!("{v}: #"))?.1.get(..6)?;
            let part = |i: usize| {
                let c = f64::from(u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()?) / 255.0;
                Some(if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) })
            };
            Some(0.2126 * part(0)? + 0.7152 * part(2)? + 0.0722 * part(4)?)
        };
        for (a, b, least) in [
            ("--ink", "--paper", 7.0),
            ("--ink", "--soft", 7.0),
            ("--muted", "--paper", 4.5),
            ("--muted", "--soft", 4.5),
            ("--accent", "--paper", 4.5),
            ("--accent", "--soft", 4.5),
        ] {
            let Some((x, y)) = colour(a).zip(colour(b)) else {
                bad.push(format!("style.css, {name}: no {a} or no {b}"));
                continue;
            };
            let ratio = (x.max(y) + 0.05) / (x.min(y) + 0.05);
            if ratio < least {
                bad.push(format!("style.css, {name}: {a} on {b} has {ratio:.1} to 1, less than {least}"));
            }
        }
    }
    bad
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_read() {
        let t =
            tags("<!-- <a> --><p class=a id='b'>x < y</p><img src=\"a>b&amp;c\" alt><script>if(a<b){}</script><br/>");
        let names: Vec<&str> = t.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["p", "img", "script", "br"]);
        assert_eq!((t[0].get("class"), t[0].get("id")), (Some("a"), Some("b")));
        assert_eq!((t[1].get("src"), t[1].get("alt")), (Some("a>b&c"), Some("")));
        // Whatever comes in, it ends.
        for damaged in ["<", "<a", "<a =", "<a b=\"", "<a é", "<a é=ü", "<!--", "<script>"] {
            tags(damaged);
        }
    }

    const HEAD: &str = "<html lang=en><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'\">\
                        <title>t</title><main><h1>h</h1>";

    fn wrong(body: &str) -> Vec<String> {
        let mut bad = Vec::new();
        one(&tags(&format!("{HEAD}{body}")), &mut |w| bad.push(w));
        bad
    }

    #[test]
    fn mistakes_in_a_page_are_found() {
        assert!(wrong("<img src=a alt=b><a href=https://example.org/>x</a>").is_empty());
        for body in [
            "<img src=a>",
            "<i id=a></i><b id=a></b>",
            "<h1>again</h1>",
            "<img src=https://example.org/a.png alt=a>",
            "<script src=//example.org/a.js></script>",
            "<link rel=stylesheet href=https://example.org/a.css>",
            "<p style=\"color:red\">",
            "<button onclick=a()>",
            "<script>a()</script>",
            "<form action=x>",
        ] {
            assert_eq!(wrong(body).len(), 1, "{body}: {:?}", wrong(body));
        }
        let mut bad = Vec::new();
        one(&tags("<p>"), &mut |w| bad.push(w));
        assert_eq!(bad.len(), 5, "{bad:?}");
    }

    #[test]
    fn links_are_followed() {
        let there = ["index.html", "a/index.html", "a/b.html", "404.html"].map(str::to_owned).into();
        let ids = BTreeMap::from([("a/b.html", BTreeSet::from(["x"])), ("index.html", BTreeSet::new())]);
        let ok = |from: &str, to: &str| leads(from, to, &there, &ids).is_ok();
        assert!(ok("a/index.html", "b.html#x") && ok("a/b.html", "#x") && ok("a/b.html", "../index.html?q#"));
        assert!(ok("404.html", "/handos/a/b.html#x") && ok("index.html", "https://example.org/nothing"));
        for (from, to) in [
            ("index.html", "a/b.html#y"),
            ("index.html", "a/"),
            ("index.html", "c.html"),
            ("index.html", "../index.html"),
            ("index.html", "/handos/index.html"),
        ] {
            assert!(!ok(from, to), "{to}");
        }
    }

    #[test]
    fn colours_are_measured() {
        let block = |ink: &str, muted: &str| {
            format!(
                ":root{{ --ink: #{ink}; --paper: #ffffff; --soft: #ffffff; --muted: #{muted}; --accent: #000000; }}"
            )
        };
        assert!(colours(&(block("000000", "767676") + &block("000000", "767676"))).is_empty());
        let bad = colours(&(block("000000", "777777") + &block("767676", "767676")));
        assert_eq!(bad.len(), 4, "{bad:?}");
        assert_eq!(colours("").len(), 1);
    }
}
