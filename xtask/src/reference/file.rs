//! Writes the file that `hand_reference::format` describes.
use anyhow::{Context, ensure};
use flate2::{Compress, Compression, FlushCompress};
use hand_reference::format::{BLOCK, HEADER, MAGIC, MAX_PAGES, NONE, VERSION, line, mark};
use hand_reference::{Kind, format};
use std::collections::{BTreeMap, HashMap};

use super::markdown::{Example, Lines, link};
use super::sources::{Origin, PERMISSIONS, Page};

pub struct Made {
    pub file: Vec<u8>,
    pub examples: Vec<Example>,
    /// Name and size of each part.
    parts: Vec<(&'static str, usize)>,
    text: usize,
    links: usize,
    longest: (usize, String),
}

impl Made {
    pub fn report(&self) {
        println!("{} bytes ({} bytes of text, {} links)", self.file.len(), self.text, self.links);
        for (name, size) in &self.parts {
            println!("{size:8} {name}");
        }
        println!("{} examples; the longest page is {} with {}", self.examples.len(), self.longest.1, self.longest.0);
    }
}

/// Finds the page that a link means.
pub(crate) struct Names<'a> {
    pages: &'a [Page],
    exact: HashMap<&'a str, usize>,
}

impl<'a> Names<'a> {
    pub fn new(pages: &'a [Page]) -> anyhow::Result<Self> {
        let mut exact = HashMap::new();
        for (i, p) in pages.iter().enumerate() {
            let name = if p.origin == Origin::Chapter { &p.slug } else { &p.name };
            ensure!(exact.insert(name.as_str(), i).is_none(), "two pages are called {name}");
        }
        Ok(Self { pages, exact })
    }

    pub fn find(&self, target: &str, from: &Page) -> Option<usize> {
        let t = target.trim_start_matches("prim@").trim_start_matches("crate::").trim_end_matches("()");
        let t = t.trim_end_matches('!');
        // Rustdoc's `#method.clamp` on the same page.
        let t = t.strip_prefix("#method.").unwrap_or(t);
        let near = [t.to_owned(), format!("std::{t}"), format!("{}::{t}", from.name), format!("{}::{t}", from.parent)];
        if let Some(i) = near.iter().find_map(|n| self.exact.get(n.as_str())) {
            return Some(*i);
        }
        // `Option::map` for `std::option::Option::map`, if there is only one.
        let end = format!("::{t}");
        let mut all =
            self.pages.iter().enumerate().filter(|p| p.1.origin != Origin::Chapter && p.1.name.ends_with(&end));
        let first = all.next()?.0;
        all.next().is_none().then_some(first)
    }
}

fn number(out: &mut Vec<u8>, mut n: usize) {
    while n > 127 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

fn string(out: &mut Vec<u8>, t: &str) -> anyhow::Result<()> {
    out.extend(u16::try_from(t.len()).context("too long")?.to_le_bytes());
    out.extend(t.as_bytes());
    Ok(())
}

/// DEFLATE as small as it gets. A window of 8 KB is enough by the size of a
/// block, whatever the packer uses.
pub(crate) fn pack(data: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len() + 1024);
    let state = Compress::new(Compression::best(), false).compress_vec(data, &mut out, FlushCompress::Finish)?;
    ensure!(state == flate2::Status::StreamEnd, "a block was not packed");
    Ok(out)
}

fn lay_out(page: &Page, names: &Names<'_>, children: &[usize]) -> anyhow::Result<(String, Vec<Example>)> {
    let resolve = |t: &str| names.find(t, page);
    let mut l = Lines::new(&page.name, &resolve, page.strict);
    l.narrow = page.origin != Origin::Rune;
    let short = page.name.rsplit("::").next().unwrap_or(&page.name);
    match page.kind {
        Kind::Method => l.raw(line::DECLARATION, &format!(".{short}{}", page.args)),
        Kind::Function => l.raw(line::DECLARATION, &format!("{}{}", page.name, page.args)),
        Kind::Macro => l.raw(line::DECLARATION, &format!("{short}!( )")),
        _ => {}
    }
    l.text(&page.text)?;
    if !page.gives.is_empty() && page.result.contains("Object") {
        l.line(line::TEXT, "It looks like this:")?;
        l.raw(line::OUTPUT, &page.gives);
    }
    if let Some((_, asks)) = PERMISSIONS.iter().find(|p| p.0 == page.asks) {
        l.line(
            line::NOTE,
            &format!("HandOS first asks the owner whether the app may {asks}: see [What an app may do](permissions)."),
        )?;
    }
    if !children.is_empty() {
        l.line(line::HEADING, if page.kind == Kind::Module { "Inside" } else { "Functions" })?;
        for &c in children {
            let p = &names.pages[c];
            let short = p.name.rsplit("::").next().unwrap_or(&p.name);
            let shown = match p.kind {
                Kind::Method => format!(".{short}"),
                Kind::Macro => format!("{short}!"),
                _ => short.into(),
            };
            l.raw(line::ITEM, &link(c, &shown));
        }
    }
    let see: Vec<String> = page
        .see
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            let n = names.find(s, page).with_context(|| format!("see {s}?"))?;
            let p = &names.pages[n];
            Ok(link(n, &p.name))
        })
        .collect::<anyhow::Result<_>>()?;
    if !see.is_empty() {
        l.raw(line::SEE, &see.join(", "));
    }
    Ok((l.out, l.examples))
}

/// Words of a page in small letters, and whether each is in a heading or the
/// first text.
fn words(page: &Page, text: &str, into: &mut BTreeMap<String, bool>) {
    let mut seen_text = false;
    let mut add = |t: &str, strong: bool| {
        for w in t.split(|c: char| !c.is_alphanumeric() && c != '_') {
            if (2..=24).contains(&w.len()) && !w.starts_with(|c: char| c.is_ascii_digit()) {
                *into.entry(w.to_ascii_lowercase()).or_default() |= strong;
            }
        }
    };
    add(&page.words, true);
    add(&page.name, true);
    for l in text.lines() {
        let kind = l.as_bytes()[0];
        // Without the page numbers of links, and what only lists other pages.
        if [line::SEE, line::EXAMPLE].contains(&kind)
            || l[1..].starts_with(mark::LINK) && l.matches(mark::END).count() == 1
        {
            continue;
        }
        let mut plain = String::new();
        let mut chars = l[1..].chars();
        while let Some(c) = chars.next() {
            if c == mark::LINK {
                chars.nth(2);
            } else if !c.is_control() {
                plain.push(c);
            }
        }
        add(&plain, kind == line::HEADING || kind == line::TEXT && !seen_text);
        seen_text |= kind == line::TEXT;
    }
}

pub fn build(pages: &[Page]) -> anyhow::Result<Made> {
    ensure!(pages.len() <= MAX_PAGES, "{} pages", pages.len());
    let names = Names::new(pages)?;
    let parents: Vec<Option<usize>> = pages.iter().map(|p| names.exact.get(p.parent.as_str()).copied()).collect();

    let (mut entries, mut texts, mut blocks) = (Vec::new(), Vec::new(), vec![Vec::<u8>::new()]);
    let mut index: BTreeMap<String, Vec<(usize, bool)>> = BTreeMap::new();
    let (mut examples, mut links, mut longest) = (Vec::new(), 0, (0, String::new()));
    for (i, page) in pages.iter().enumerate() {
        let inside: Vec<usize> = (0..pages.len()).filter(|c| parents[*c] == Some(i)).collect();
        let (text, tried) = lay_out(page, &names, &inside).with_context(|| page.name.clone())?;
        ensure!(text.lines().any(|l| !l.starts_with(char::from(line::DECLARATION))), "{} is empty", page.name);
        ensure!(text.len() <= BLOCK, "{} has {} bytes, more than {BLOCK}", page.name, text.len());
        examples.extend(tried);
        links += text.matches(mark::LINK).count();
        longest = longest.max((text.len(), page.name.clone()));

        if blocks.last().is_none_or(|b| b.len() + text.len() > BLOCK) {
            blocks.push(Vec::new());
        }
        let block = blocks.len() - 1;
        let start = blocks[block].len();
        blocks[block].extend(text.as_bytes());

        let kind = Kind::ALL.iter().position(|k| *k == page.kind).context("a new kind")?;
        entries.extend(u32::try_from(texts.len())?.to_le_bytes());
        for n in [block, start, text.len(), parents[i].unwrap_or(NONE.into())] {
            entries.extend(u16::try_from(n)?.to_le_bytes());
        }
        entries.extend([kind as u8, 0, 0, 0]);
        let asks = PERMISSIONS.iter().find(|p| p.0 == page.asks).map_or("", |p| p.1);
        for t in [&page.name, &page.args, &page.words, asks] {
            string(&mut texts, t)?;
        }
        let mut found = BTreeMap::new();
        words(page, &text, &mut found);
        for (w, strong) in found {
            index.entry(w).or_default().push((i, strong));
        }
    }

    let (mut places, mut data) = (Vec::new(), Vec::new());
    for b in &blocks {
        places.extend(u32::try_from(data.len())?.to_le_bytes());
        data.extend(pack(b)?);
    }
    let (mut sorted, mut lists) = (Vec::new(), Vec::new());
    for (w, on) in &index {
        sorted.extend(u32::try_from(lists.len())?.to_le_bytes());
        lists.push(w.len() as u8);
        lists.extend(w.as_bytes());
        number(&mut lists, on.len());
        let mut last = 0;
        for (page, strong) in on {
            number(&mut lists, (page - last) << 1 | usize::from(*strong));
            last = *page;
        }
    }

    let parts = [
        ("entries", entries),
        ("names", texts),
        ("blocks", places),
        ("data", data),
        ("words", sorted),
        ("index", lists),
    ];
    let mut file = Vec::new();
    file.extend(MAGIC);
    file.extend(format::VERSION.to_le_bytes());
    file.extend(u16::try_from(pages.len())?.to_le_bytes());
    file.extend([0; 8]);
    let mut at = HEADER;
    for (_, p) in &parts {
        file.extend(u32::try_from(at)?.to_le_bytes());
        at += p.len();
    }
    parts.iter().for_each(|p| file.extend(&p.1));
    ensure!(VERSION == 1 && file.len() == at && at <= super::LIMIT, "{at} bytes, more than {}", super::LIMIT);
    file[8..12].copy_from_slice(&u32::try_from(at)?.to_le_bytes());
    let mut sum = flate2::Crc::new();
    sum.update(&file[16..]);
    file[12..16].copy_from_slice(&sum.sum().to_le_bytes());
    Ok(Made {
        file,
        examples,
        parts: parts.iter().map(|p| (p.0, p.1.len())).collect(),
        text: blocks.iter().map(Vec::len).sum(),
        links,
        longest,
    })
}
