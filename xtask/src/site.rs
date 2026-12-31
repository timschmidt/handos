//! `cargo xtask site`: the project's website, from `site/`, the guide, the notes for developers, the reference of Rune
//! and the design packet, into `target/site`.
//!
//! The idea, and parts of `markdown.rs` and `check.rs`, are from the same owner's Orpheus (`xtask/src/site.rs` there,
//! MIT OR Apache-2.0). Every link is relative, so that the site works below any address and from a folder; only the
//! page for what is not found has whole addresses, as it is served at any depth.
//!
//! The pages Try and Install get their content from `site/try/try.html` and `site/install/install.html`: parts of a
//! page, without head and body. What lies beside them is copied to `try/` and `install/`, where these two pages lie
//! as well. `cargo xtask web` and `cargo xtask install-page` put their programs into `try/pkg` and `install/pkg`; these
//! stay when the site is built again. With `--whole` it is a mistake if one of them is missing.
mod check;
mod markdown;
mod pictures;
mod rune;

use crate::gate::{root, target};
use anyhow::{Context, bail, ensure};
use markdown::Link;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Where the owner publishes it. Only what a page says about itself to others has this address, no link.
const BASE: &str = "https://timschmidt.github.io/handos/";
/// The folder there, for the page of what is not found.
const FOLDER: &str = "/handos/";
const REPO: &str = "https://github.com/timschmidt/handos";
/// Home with all that it loads.
const HOME_BYTES: u64 = 500_000;
/// What other commands put into the finished site.
const KEEP: &[&str] = &["try/pkg", "install/pkg", "install/release"];

const NAV: &[(&str, &str)] = &[
    ("index.html", "Home"),
    ("try/index.html", "Try it"),
    ("install/index.html", "Install"),
    ("guide/index.html", "Guide"),
    ("dev/index.html", "Developers"),
    ("hardware.html", "Hardware"),
    ("changes.html", "Changes"),
];

/// Documents of the repository, and the pages that they become. The guide comes on top.
const DOCUMENTS: &[(&str, &str)] = &[
    ("site/pages/developers.md", "dev/index.html"),
    ("docs/WORKING.md", "dev/working.html"),
    ("docs/PLAN.md", "dev/plan.html"),
    ("docs/STATUS.md", "dev/status.html"),
    ("docs/MAP-FORMAT.md", "dev/map-format.html"),
    ("docs/RUNE-ABI.md", "dev/rune-abi.html"),
    ("docs/RNS-NOTES.md", "dev/rns-notes.html"),
    ("docs/VENDORED.md", "dev/vendored.html"),
    ("design/README.md", "dev/design.html"),
    ("site/pages/hardware.md", "hardware.html"),
    ("site/pages/changes.md", "changes.html"),
];

/// What a page may load. Everything else is forbidden: other sites, scripts and styles in the page itself.
const STRICT: &str = "default-src 'none'; img-src 'self'; style-src 'self'; base-uri 'none'; form-action 'none'";
/// The program for the browser: compiled code, a worker, pictures and sounds that it makes itself.
const TRY: &str = "default-src 'none'; img-src 'self' data: blob:; media-src 'self' blob:; style-src 'self'; \
                   script-src 'self' 'wasm-unsafe-eval'; worker-src 'self' blob:; connect-src 'self'; \
                   base-uri 'none'; form-action 'none'";
/// The installer checks signatures in compiled code.
pub const INSTALL: &str = "default-src 'none'; img-src 'self' data:; style-src 'self'; \
                       script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'; base-uri 'none'; form-action 'none'";

/// A finished page but for its frame.
struct Page {
    /// Where it lies in the site, with `/`.
    out: String,
    title: String,
    description: String,
    /// The file that it was made from, in the repository.
    source: String,
    /// `home`, `text` or `wide`.
    class: &'static str,
    csp: &'static str,
    /// Lines for the head.
    head: String,
    body: String,
}

impl Page {
    fn text(out: &str, source: &str, title: String, description: String, body: String) -> Self {
        let (out, source) = (out.into(), source.into());
        Self { out, title, description, source, class: "text", csp: STRICT, head: String::new(), body }
    }
}

/// What came out, for the last line of the command and for the gate.
struct Built {
    pages: usize,
    /// Pages with a stand-in, and programs that others have not built.
    missing: Vec<&'static str>,
    /// Said, and no mistake.
    remark: Option<String>,
    problems: Vec<String>,
}

pub fn run(args: &[&str]) -> anyhow::Result<()> {
    let (check, whole) = match args {
        [] => (false, false),
        ["--check"] => (true, false),
        ["--check", "--whole"] => (true, true),
        _ => bail!("cargo xtask site [--check [--whole]]"),
    };
    let out = target().join("site");
    let built = build(&out)?;
    for m in &built.missing {
        println!("not in this build: {m}");
    }
    built.remark.iter().for_each(|r| println!("{r}"));
    ensure!(!whole || built.missing.is_empty(), "the site is not whole");
    let mut bad = built.problems;
    let mut home = String::new();
    if check {
        bad.extend(check::all(&out)?);
        home = format!(", Home loads {} KB", check::home_bytes(&out)?.div_ceil(1000));
    }
    ensure!(bad.is_empty(), "the site has {} mistakes:\n  {}", bad.len(), bad.join("\n  "));
    println!("{} pages in {}{home}", built.pages, out.display());
    println!("to look at it: python3 -m http.server --bind 127.0.0.1 --directory {} 8000", out.display());
    Ok(())
}

/// For the gate: builds it at a place of its own, and says what is wrong and what there is to say.
pub fn checked(out: &Path) -> anyhow::Result<(Vec<String>, String)> {
    let built = build(out)?;
    let mut bad = built.problems;
    bad.extend(check::all(out)?);
    let mut remark = format!("{} pages, Home loads {} KB", built.pages, check::home_bytes(out)?.div_ceil(1000));
    if !built.missing.is_empty() {
        let _ = write!(remark, ", without {}", built.missing.join(" and "));
    }
    if let Some(r) = built.remark {
        let _ = write!(remark, ". {r}");
    }
    Ok((bad, remark))
}

fn read(path: &str) -> anyhow::Result<String> {
    fs::read_to_string(root().join(path)).with_context(|| path.to_owned())
}

fn write(out: &Path, name: &str, data: impl AsRef<[u8]>) -> anyhow::Result<()> {
    let to = out.join(name);
    fs::create_dir_all(to.parent().context("no folder")?)?;
    fs::write(&to, data).with_context(|| to.display().to_string())
}

fn copy_all(from: &Path, to: &Path, but: &str) -> anyhow::Result<()> {
    fs::create_dir_all(to)?;
    for e in fs::read_dir(from).with_context(|| from.display().to_string())? {
        let e = e?;
        let (from, to) = (e.path(), to.join(e.file_name()));
        if e.file_name().to_string_lossy().starts_with('.') || e.file_name() == but {
            continue;
        } else if from.is_dir() {
            copy_all(&from, &to, but)?;
        } else {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// From one page of the site to a file of it.
fn relative(from: &str, to: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (from.split('/').collect(), to.split('/').collect());
    let same = a[..a.len() - 1].iter().zip(&b[..b.len() - 1]).take_while(|(x, y)| x == y).count();
    format!("{}{}", "../".repeat(a.len() - 1 - same), b[same..].join("/"))
}

/// Takes `.` and `..` out of a path. `None` if it leaves the top.
fn plain(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => out.pop().then_some(())?,
            Component::Normal(s) => out.push(s),
            _ => return None,
        }
    }
    Some(out)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Which file of the repository became which page, and which pictures the pages need.
struct Links {
    pages: BTreeMap<String, String>,
    pictures: BTreeMap<String, String>,
    problems: Vec<String>,
}

impl Links {
    /// Where a link in the document `source` leads that becomes the page `out`.
    fn find(&mut self, source: &str, out: &str, dest: &str, picture: bool) -> Link {
        if dest.contains("://") || dest.starts_with('#') {
            return Link::to(dest);
        }
        let (path, anchor) = dest.split_once('#').map_or((dest, String::new()), |(p, a)| (p, format!("#{a}")));
        let place = Path::new(source).parent().unwrap_or(Path::new("")).join(path);
        let Some(file) = plain(&place).filter(|f| root().join(f).exists()) else {
            self.problems.push(format!("{source}: the link to {dest} leads nowhere"));
            return Link::to(dest);
        };
        let name = file.to_string_lossy().into_owned();
        if picture {
            let to = format!("pictures/{}", file.file_name().unwrap_or_default().to_string_lossy());
            let size = pictures::size(&root().join(&file));
            if let Some(old) = self.pictures.insert(to.clone(), name.clone()).filter(|o| *o != name) {
                self.problems.push(format!("{source}: two pictures want to be {to}: {old} and {name}"));
            }
            return Link { to: relative(out, &to), size };
        }
        let page = self.pages.get(&name).or_else(|| self.pages.get(&format!("{name}/README.md")));
        Link::to(&match page {
            Some(p) => format!("{}{anchor}", relative(out, p)),
            None => {
                let kind = if root().join(&file).is_dir() { "tree" } else { "blob" };
                format!("{REPO}/{kind}/main/{name}{anchor}")
            }
        })
    }
}

/// The chapters of the guide in the order in which its first page names them.
fn chapters() -> anyhow::Result<Vec<String>> {
    let first = read("docs/guide/README.md")?;
    let mut all: Vec<String> = Vec::new();
    for part in first.split("](").skip(1) {
        let name = part.split([')', '#']).next().unwrap_or("");
        if !name.contains('/') && name.ends_with(".md") && !all.iter().any(|a| a == name) {
            all.push(name.to_owned());
        }
    }
    for e in fs::read_dir(root().join("docs/guide"))? {
        let name = e?.file_name().to_string_lossy().into_owned();
        let known = name == "README.md" || all.contains(&name) || !name.ends_with(".md");
        ensure!(known, "docs/guide/README.md does not lead to {name}");
    }
    Ok(all)
}

fn page_name(file: &str) -> String {
    format!("{}.html", file.trim_end_matches(".md"))
}

/// The links to the page before and the one behind: address and title.
fn turn(out: &str, before: Option<(&str, &str)>, after: Option<(&str, &str)>) -> String {
    let mut s = String::from("<nav class=\"turn\" aria-label=\"Previous and next page\">");
    for (class, word, page) in [("before", "Before", before), ("after", "Next", after)] {
        if let Some((to, title)) = page {
            let (to, title) = (relative(out, to), escape(title));
            let _ = write!(s, "<a class=\"{class}\" href=\"{to}\"><small>{word}</small> {title}</a>");
        }
    }
    s + "</nav>\n"
}

fn build(out: &Path) -> anyhow::Result<Built> {
    clear(out)?;
    let guide = chapters()?;
    let mut links = Links { pages: BTreeMap::new(), pictures: BTreeMap::new(), problems: Vec::new() };
    let known = DOCUMENTS.iter().copied().chain([
        ("docs/guide/README.md", "guide/index.html"),
        ("docs/rune/README.md", "rune/index.html"),
        ("docs/rune", "rune/index.html"),
    ]);
    links.pages.extend(known.map(|(from, to)| (from.to_owned(), to.to_owned())));
    links.pages.extend(guide.iter().map(|c| (format!("docs/guide/{c}"), format!("guide/{}", page_name(c)))));
    let reference = crate::reference::sources::read(&root().join("docs/rune"))?;
    links.pages.extend(rune::places(&reference));

    let mut pages = vec![home()?];
    let mut missing = Vec::new();
    for (name, title, about, csp, program) in [
        (
            "try",
            "Try it",
            "HandOS in the browser: the same programs as on the device, without its radios.",
            TRY,
            "the program of Try it (cargo xtask web)",
        ),
        (
            "install",
            "Install",
            "Put HandOS on a T-Deck Pro from the browser, or by the command line.",
            INSTALL,
            "the program of Install (cargo xtask install-page)",
        ),
    ] {
        let (page, there) = part(out, name, title, about, csp)?;
        pages.push(page);
        if !there {
            missing.push(title);
        } else if !out.join(name).join("pkg").is_dir() {
            missing.push(program);
        }
    }

    let mut order = vec![("docs/guide/README.md".to_owned(), "guide/index.html".to_owned(), "The guide".to_owned())];
    for c in &guide {
        let source = format!("docs/guide/{c}");
        let title = markdown::title(&read(&source)?);
        order.push((source, format!("guide/{}", page_name(c)), title));
    }
    let near = |i: usize| order.get(i).map(|(_, to, title)| (to.as_str(), title.as_str()));
    let mut documents: Vec<(&str, &str, String)> = Vec::new();
    for (i, (source, to, _)) in order.iter().enumerate() {
        documents.push((source, to, turn(to, i.checked_sub(1).and_then(near), near(i + 1))));
    }
    documents.extend(DOCUMENTS.iter().map(|(from, to)| (*from, *to, String::new())));
    for (source, to, end) in documents {
        let text = read(source)?;
        let keys = source.starts_with("docs/guide");
        let done = markdown::render(&text, keys, &mut |dest, picture| Some(links.find(source, to, dest, picture)));
        links.problems.extend(done.problems.iter().map(|p| format!("{source}: {p}")));
        ensure!(!done.title.is_empty(), "{source} has no title");
        pages.push(Page::text(to, source, done.title, done.about, done.html + &end));
    }
    pages.extend(rune::pages(&reference, &mut links.problems)?);

    let frame = read("site/frame.html")?;
    for p in &pages {
        write(out, &p.out, framed(&frame, p, ""))?;
    }
    write(out, "404.html", framed(&frame, &lost(), FOLDER))?;
    for s in home_screens(&pages[0].body) {
        links.pictures.insert(format!("pictures/{s}"), format!("design/screens/{s}"));
    }
    for (to, from) in &links.pictures {
        write(out, to, fs::read(root().join(from)).with_context(|| from.clone())?)?;
    }
    write(out, "style.css", read("site/style.css")?)?;
    pictures::write_all(out)?;
    // Tells GitHub that nothing is left to be made of it.
    write(out, ".nojekyll", "")?;
    Ok(Built { pages: pages.len() + 1, missing, remark: behind()?, problems: links.problems })
}

/// STATUS is written for those who work on HandOS, and most of its sentences say nothing to a visitor. So Changes is
/// written by hand, and here it is noticed when that was forgotten.
fn behind() -> anyhow::Result<Option<String>> {
    let day = |file: &str| Ok::<_, anyhow::Error>(newest(&read(file)?).to_owned());
    let (status, changes) = (day("docs/STATUS.md")?, day("site/pages/changes.md")?);
    Ok((changes < status).then(|| format!("site/pages/changes.md ends at {changes}, docs/STATUS.md at {status}")))
}

/// The day of the first entry.
fn newest(text: &str) -> &str {
    text.lines().find_map(|l| l.strip_prefix("## ")).unwrap_or("")
}

/// Empties the folder of an earlier run, but for what others have put there. It never touches a folder that is not one.
fn clear(out: &Path) -> anyhow::Result<()> {
    fn sweep(dir: &Path, kept: &[PathBuf]) -> anyhow::Result<()> {
        for e in fs::read_dir(dir)? {
            let p = e?.path();
            if kept.contains(&p) {
                continue;
            } else if p.is_dir() && kept.iter().any(|k| k.starts_with(&p)) {
                sweep(&p, kept)?;
            } else if p.is_dir() {
                fs::remove_dir_all(&p)?;
            } else {
                fs::remove_file(&p)?;
            }
        }
        Ok(())
    }
    fs::create_dir_all(out)?;
    // Before the first run only the programs of the others can be there.
    let ours = out.join(".nojekyll").exists() || fs::read_dir(out)?.flatten().all(|e| e.path().is_dir());
    ensure!(ours, "{} is there and is no site", out.display());
    let kept: Vec<PathBuf> = KEEP.iter().map(|k| out.join(k)).filter(|k| k.exists()).collect();
    sweep(out, &kept)
}

/// `<!-- name: value -->` in a page of `site/pages`.
fn remark(text: &str, name: &str) -> anyhow::Result<String> {
    let start = format!("<!-- {name}: ");
    let found = text.split_once(&start).and_then(|t| t.1.split_once(" -->"));
    Ok(found.with_context(|| format!("no {name} in the page"))?.0.into())
}

/// Home is written as HTML, with the icons of the packet: `{{icon calendar}}`.
fn home() -> anyhow::Result<Page> {
    let source = "site/pages/home.html";
    let text = read(source)?;
    let (title, description) = (remark(&text, "title")?, remark(&text, "about")?);
    let mut parts = text.split("{{icon ");
    let mut body = parts.next().unwrap_or("").to_owned();
    for p in parts {
        let (name, rest) = p.split_once("}}").context("an icon without an end")?;
        body += &pictures::icon(name)?;
        body += rest;
    }
    Ok(Page { class: "home", ..Page::text("index.html", source, title, description, body) })
}

fn home_screens(body: &str) -> Vec<&str> {
    body.split("src=\"pictures/").skip(1).filter_map(|s| s.split('"').next()).collect()
}

/// A page whose content somebody else makes, or its stand-in.
fn part(out: &Path, name: &str, title: &str, about: &str, csp: &'static str) -> anyhow::Result<(Page, bool)> {
    let folder = format!("site/{name}");
    let mut source = format!("{folder}/{name}.html");
    let there = root().join(&source).is_file();
    let mut head = String::new();
    if there {
        copy_all(&root().join(&folder), &out.join(name), &format!("{name}.html"))?;
        if root().join(format!("{folder}/{name}.css")).is_file() {
            let _ = writeln!(head, "<link rel=\"stylesheet\" href=\"{name}.css\">");
        }
        if root().join(format!("{folder}/{name}.js")).is_file() {
            let _ = writeln!(head, "<script type=\"module\" src=\"{name}.js\"></script>");
        }
    } else {
        source = format!("site/pages/no-{name}.html");
    }
    let body = read(&source)?;
    ensure!(!body.contains("<html") && !body.contains("<body"), "{source} is to be the inside of a page only");
    let body = if body.contains("<h1") { body } else { format!("<h1>{title}</h1>\n{body}") };
    let page = Page::text(&format!("{name}/index.html"), &source, title.into(), about.into(), body);
    Ok((Page { class: "wide", csp: if there { csp } else { STRICT }, head, ..page }, there))
}

fn lost() -> Page {
    let body = format!(
        "<h1>Nothing here</h1>\n<p>This page does not exist, or not any more.</p>\n\
         <p class=\"buttons\"><a class=\"button first\" href=\"{FOLDER}index.html\">Home</a>\n\
         <a class=\"button\" href=\"{FOLDER}guide/index.html\">Guide</a></p>\n"
    );
    Page::text("404.html", "xtask/src/site.rs", "Nothing here".into(), "This page does not exist.".into(), body)
}

/// Puts a page into the frame. `top` stands before every address of the frame, for the page of what is not found.
fn framed(frame: &str, page: &Page, top: &str) -> String {
    let to = |file: &str| if top.is_empty() { relative(&page.out, file) } else { format!("{top}{file}") };
    let folder = |p: &str| p.split_once('/').map(|p| p.0.to_owned());
    let mut nav = String::new();
    for (file, name) in NAV {
        let here = match folder(&page.out).as_deref() {
            // The reference of Rune belongs to the developers.
            Some("rune") => *file == "dev/index.html",
            Some(f) => folder(file).as_deref() == Some(f),
            None => *file == page.out,
        };
        let mark = match (here, *file == page.out) {
            (true, true) => " aria-current=\"page\"",
            (true, false) => " aria-current=\"true\"",
            _ => "",
        };
        let _ = writeln!(nav, "<li><a href=\"{}\"{mark}>{name}</a></li>", to(file));
    }
    let title = if page.out == "index.html" { page.title.clone() } else { format!("{} · HandOS", page.title) };
    let address = page.out.strip_suffix("index.html").unwrap_or(&page.out);
    let mut out = frame.to_owned();
    for (name, value) in [
        ("title", escape(&title)),
        ("about", escape(&page.description)),
        ("csp", page.csp.into()),
        ("address", format!("{BASE}{address}")),
        ("card", format!("{BASE}art/card.png")),
        ("style", to("style.css")),
        ("icon", to("art/icon.svg")),
        ("icon-png", to("art/icon-32.png")),
        ("icon-large", to("art/icon-180.png")),
        ("home", to("index.html")),
        ("mark", pictures::mark()),
        ("head", page.head.clone()),
        ("class", page.class.into()),
        ("nav", nav),
        ("source", format!("{REPO}/blob/main/{}", page.source)),
        ("repo", REPO.into()),
        // Last, so that nothing in a text is taken for a name.
        ("body", page.body.trim().into()),
    ] {
        out = out.replace(&format!("{{{{{name}}}}}"), &value);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_from_page_to_page() {
        assert_eq!(relative("index.html", "guide/lock.html"), "guide/lock.html");
        assert_eq!(relative("guide/lock.html", "guide/maps.html"), "maps.html");
        assert_eq!(relative("guide/lock.html", "index.html"), "../index.html");
        assert_eq!(relative("rune/std/a.html", "rune/language/if.html"), "../language/if.html");
        assert_eq!(plain(Path::new("docs/guide/../../design/a.png")), Some("design/a.png".into()));
        assert_eq!(plain(Path::new("docs/../../a")), None);
    }

    #[test]
    fn links_out_of_documents() {
        let mut l = Links { pages: BTreeMap::new(), pictures: BTreeMap::new(), problems: Vec::new() };
        l.pages.insert("docs/guide/lock.md".into(), "guide/lock.html".into());
        let mut to = |dest: &str, picture| l.find("docs/guide/maps.md", "guide/maps.html", dest, picture).to;
        assert_eq!(to("lock.md#the-recovery-code", false), "lock.html#the-recovery-code");
        assert_eq!(to("../../fw/src", false), format!("{REPO}/tree/main/fw/src"));
        assert_eq!(to("https://example.org/", false), "https://example.org/");
        assert_eq!(to("../../design/screens/40-map.png", true), "../pictures/40-map.png");
        to("no-such.md", false);
        to("../../../outside.md", false);
        assert_eq!(l.problems.len(), 2, "{:?}", l.problems);
    }

    /// Others build into the same folder, and nobody's files shall go because of a wrong path.
    #[test]
    fn clearing_keeps_what_others_made() {
        let dir = std::env::temp_dir().join(format!("handos-site-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        write(&dir, "try/pkg/a.wasm", "x").unwrap();
        write(&dir, "try/index.html", "old").unwrap();
        write(&dir, "guide/index.html", "old").unwrap();
        clear(&dir).unwrap();
        assert!(dir.join("try/pkg/a.wasm").is_file());
        assert!(!dir.join("try/index.html").exists() && !dir.join("guide").exists());
        write(&dir, "somebody.txt", "mine").unwrap();
        assert!(clear(&dir).is_err() && dir.join("somebody.txt").is_file());
        fs::remove_dir_all(dir).unwrap();
    }
}
