//! From the Markdown of the documents to HTML: anchors as GitHub makes them, links by a function of the caller, keys as
//! keys, wide tables in a box that scrolls.
use super::escape;
use crate::reference::highlight;
use hand_reference::format::mark;
use pulldown_cmark::{BrokenLink, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd, html};
use std::collections::BTreeMap;
use std::fmt::Write as _;

pub struct Link {
    pub to: String,
    /// Of a picture, where it is known.
    pub size: Option<(u32, u32)>,
}

impl Link {
    pub fn to(to: &str) -> Self {
        Self { to: to.into(), size: None }
    }
}

pub struct Done {
    pub html: String,
    pub title: String,
    /// The first paragraph, for those who look for pages.
    pub about: String,
    pub problems: Vec<String>,
}

/// A page with more parts than this gets a list of them.
const PARTS: usize = 5;

/// The keys of the device, as the guide writes them.
fn is_key(text: &str) -> bool {
    let named = ["sym", "alt", "mic", "shift", "space", "Enter", "⏎", "⌫", "⇧", "$"].contains(&text);
    named || text.len() == 1 && text.starts_with(|c: char| c.is_ascii_uppercase())
}

/// The anchor that GitHub gives a heading.
pub fn anchor(text: &str) -> String {
    let small = text.trim().to_lowercase();
    let kept = small.chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c));
    kept.map(|c| if c == ' ' { '-' } else { c }).collect()
}

/// The first heading.
pub fn title(text: &str) -> String {
    text.lines().find_map(|l| l.strip_prefix("# ")).unwrap_or("").replace('`', "")
}

fn options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH
}

/// The words up to the end of a heading, a picture or a paragraph.
fn words(events: &[Event<'_>]) -> String {
    let mut s = String::new();
    for e in events {
        match e {
            Event::End(TagEnd::Heading(_) | TagEnd::Image | TagEnd::Paragraph) => break,
            Event::Text(t) | Event::Code(t) => s += t,
            Event::SoftBreak => s.push(' '),
            _ => {}
        }
    }
    s
}

/// Lines of Rune with its keywords in bold, as the device shows them.
pub fn rune(code: &str) -> String {
    let mut out = String::from("<pre class=\"rune\" tabindex=\"0\"><code>");
    for line in highlight(code.trim_end()) {
        let mut close = "";
        for c in line.chars() {
            let (tag, end) = match c {
                mark::KEYWORD => ("<b>", "</b>"),
                mark::COMMENT => ("<i>", "</i>"),
                mark::LITERAL => ("<span>", "</span>"),
                mark::END => (std::mem::take(&mut close), ""),
                c => {
                    out += &escape(c.encode_utf8(&mut [0; 4]));
                    continue;
                }
            };
            out += tag;
            close = end;
        }
        out.push('\n');
    }
    out + "</code></pre>\n"
}

/// A whole document. `keys`: code that is the name of a key is drawn as one. `link` says where a link or a picture (then
/// the second argument is true) leads; without an answer only the words stay.
pub fn render(text: &str, keys: bool, link: &mut dyn FnMut(&str, bool) -> Option<Link>) -> Done {
    let events: Vec<Event<'_>> = Parser::new_ext(text, options()).collect();
    let mut done = Done { html: String::new(), title: String::new(), about: String::new(), problems: Vec::new() };
    let mut used: BTreeMap<String, usize> = BTreeMap::new();
    let mut parts: Vec<(String, String)> = Vec::new();
    let mut out: Vec<Event<'_>> = Vec::with_capacity(events.len());
    // The list of parts goes before the first of them.
    let mut list_at = None;
    let mut first = None;
    let mut open_links = Vec::new();
    let mut i = 0;
    while i < events.len() {
        match &events[i] {
            Event::Start(Tag::Heading { level, .. }) => {
                let t = words(&events[i + 1..]);
                let name = anchor(&t);
                let n = used.entry(name.clone()).or_insert(0);
                let id = if *n == 0 { name } else { format!("{name}-{n}") };
                *n += 1;
                let tag = format!("<{level} id=\"{}\">", escape(&id));
                match level {
                    HeadingLevel::H1 if done.title.is_empty() => done.title = t,
                    HeadingLevel::H1 => done.problems.push(format!("a second title: {t}")),
                    HeadingLevel::H2 => {
                        list_at.get_or_insert(out.len());
                        parts.push((id, t));
                    }
                    _ => {}
                }
                out.push(Event::Html(tag.into()));
            }
            Event::End(TagEnd::Heading(level)) => out.push(Event::Html(format!("</{level}>\n").into())),
            Event::Start(Tag::Link { dest_url, .. }) => {
                let to = link(dest_url, false);
                open_links.push(to.is_some());
                if let Some(l) = to {
                    out.push(Event::InlineHtml(format!("<a href=\"{}\">", escape(&l.to)).into()));
                }
            }
            Event::End(TagEnd::Link) => {
                if open_links.pop() == Some(true) {
                    out.push(Event::InlineHtml("</a>".into()));
                }
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                let alt = words(&events[i + 1..]);
                while !matches!(events[i], Event::End(TagEnd::Image)) {
                    i += 1;
                }
                if alt.trim().is_empty() {
                    done.problems.push(format!("the picture {dest_url} has no words for those who cannot see it"));
                }
                if let Some(l) = link(dest_url, true) {
                    out.push(Event::InlineHtml(picture(&l, &alt).into()));
                }
            }
            Event::Start(Tag::Table(a)) => {
                let start = "<div class=\"table\" role=\"region\" aria-label=\"Table\" tabindex=\"0\">";
                out.push(Event::Html(start.into()));
                out.push(Event::Start(Tag::Table(a.clone())));
            }
            Event::End(TagEnd::Table) => {
                out.push(Event::End(TagEnd::Table));
                out.push(Event::Html("</div>\n".into()));
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let mut code = String::new();
                while !matches!(events[i], Event::End(TagEnd::CodeBlock)) {
                    if let Event::Text(t) = &events[i] {
                        code += t;
                    }
                    i += 1;
                }
                let is_rune = matches!(kind, CodeBlockKind::Fenced(k) if k.starts_with("rune"));
                let html = if is_rune {
                    rune(&code)
                } else {
                    format!("<pre tabindex=\"0\"><code>{}</code></pre>\n", escape(&code))
                };
                out.push(Event::Html(html.into()));
            }
            Event::Code(t) if keys && is_key(t) => {
                out.push(Event::InlineHtml(format!("<kbd>{}</kbd>", escape(t)).into()));
            }
            Event::Start(Tag::Paragraph) => {
                if first.is_none() && !matches!(events[i + 1], Event::Start(Tag::Image { .. })) {
                    first = Some(words(&events[i + 1..]));
                }
                out.push(events[i].clone());
            }
            // Documents hold no HTML of their own but for remarks.
            Event::Html(t) | Event::InlineHtml(t) => {
                if !t.trim_start().starts_with("<!--") {
                    out.push(Event::Text(t.clone()));
                }
            }
            e => out.push(e.clone()),
        }
        i += 1;
    }
    if parts.len() > PARTS
        && let Some(at) = list_at
    {
        let mut list = String::from("<details class=\"parts\"><summary>On this page</summary>\n<ul>\n");
        for (id, t) in &parts {
            let _ = writeln!(list, "<li><a href=\"#{}\">{}</a></li>", escape(id), escape(t));
        }
        out.insert(at, Event::Html((list + "</ul>\n</details>\n").into()));
    }
    html::push_html(&mut done.html, out.into_iter());
    done.about = short(&first.unwrap_or_default());
    done
}

/// A text for the description of a page: whole words, 160 characters.
pub fn short(text: &str) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= 160 {
        return text;
    }
    let cut: String = text.chars().take(158).collect();
    format!("{}…", cut.rsplit_once(' ').map_or(&*cut, |c| c.0).trim_end_matches([',', ';', ':']))
}

/// Screens of the device keep their size, dot for dot.
fn picture(l: &Link, alt: &str) -> String {
    let screen = l.size.is_some_and(|s| s == (240, 320) || s == (320, 240));
    let class = if screen { "screen" } else { "sheet" };
    let size = l.size.map_or(String::new(), |(w, h)| format!(" width=\"{w}\" height=\"{h}\""));
    let (to, alt) = (escape(&l.to), escape(alt));
    let img = format!("<img class=\"{class}\" src=\"{to}\" alt=\"{alt}\"{size} loading=\"lazy\">");
    // On a phone the words in a sheet get too small: a tap shows it alone, and then it can be made larger.
    if screen { img } else { format!("<a href=\"{to}\">{img}</a>") }
}

/// A piece of the reference: no anchors, headings two steps lower, and names in brackets that may be links. `code` gets
/// the words behind the fence and the lines of an example.
pub fn piece(text: &str, link: &dyn Fn(&str) -> Option<String>, code: &dyn Fn(&str, &str) -> Option<String>) -> String {
    // Rustdoc's [`Vec`]; other words in brackets are only words.
    let named = |l: BrokenLink<'_>| {
        l.reference.starts_with('`').then(|| (l.reference.replace('`', "").into(), String::new().into()))
    };
    let mut out: Vec<Event<'_>> = Vec::new();
    let mut open = Vec::new();
    let mut events = Parser::new_with_broken_link_callback(text, options(), Some(named));
    while let Some(e) = events.next() {
        match e {
            Event::Start(Tag::Heading { .. }) => {
                let end = |e: &Event<'_>| matches!(e, Event::End(TagEnd::Heading(_)));
                let inside: Vec<_> = events.by_ref().take_while(|e| !end(e)).collect();
                let t = words(&inside);
                if !["Examples", "Example"].contains(&&*t) {
                    out.push(Event::Html(format!("<h3>{}</h3>\n", escape(&t)).into()));
                }
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                let web = dest_url.starts_with("https://").then(|| dest_url.to_string());
                let to = link(&dest_url).or(web);
                open.push(to.is_some());
                if let Some(to) = to {
                    out.push(Event::InlineHtml(format!("<a href=\"{}\">", escape(&to)).into()));
                }
            }
            Event::End(TagEnd::Link) => {
                if open.pop() == Some(true) {
                    out.push(Event::InlineHtml("</a>".into()));
                }
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let mut lines = String::new();
                for e in events.by_ref() {
                    match e {
                        Event::Text(t) => lines += &t,
                        _ => break,
                    }
                }
                let kind = match &kind {
                    CodeBlockKind::Fenced(k) => k.to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                if let Some(html) = code(&kind, &lines) {
                    out.push(Event::Html(html.into()));
                }
            }
            Event::Html(t) | Event::InlineHtml(t) => {
                // Rustdoc allows some.
                let fine = ["<sup>", "</sup>", "<sub>", "</sub>", "<i>", "</i>"].contains(&&*t);
                out.push(if fine { Event::InlineHtml(t) } else { Event::Text(t) });
            }
            e => out.push(e),
        }
    }
    let mut html = String::new();
    html::push_html(&mut html, out.into_iter());
    html
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(text: &str) -> Done {
        render(text, true, &mut |d, p| (d != "nowhere").then(|| Link { to: d.into(), size: p.then_some((240, 320)) }))
    }

    #[test]
    fn anchors_are_those_of_github() {
        assert_eq!(anchor("The PIN and the recovery code"), "the-pin-and-the-recovery-code");
        assert_eq!(anchor("3.1 `hand-ui`, new"), "31-hand-ui-new");
        assert_eq!(anchor("Über — alles"), "über--alles");
        let h = html("# A\n\n## Same\n\n## Same\n").html;
        assert!(h.contains("<h2 id=\"same\">") && h.contains("<h2 id=\"same-1\">"), "{h}");
    }

    #[test]
    fn a_document() {
        let d =
            html("# A `b`\n\nOne *two*.\n\n![Home](x.png)\n\nPress `sym`, not `Maps`. [a](b) [c](nowhere)\n\n<script>");
        assert_eq!((&*d.title, &*d.about), ("A b", "One two."));
        let size = "class=\"screen\" src=\"x.png\" alt=\"Home\" width=\"240\" height=\"320\"";
        assert!(d.html.contains(size), "{}", d.html);
        assert!(d.html.contains("<kbd>sym</kbd>, not <code>Maps</code>. <a href=\"b\">a</a> c"), "{}", d.html);
        assert!(d.html.contains("&lt;script&gt;"), "{}", d.html);
        assert!(d.problems.is_empty());
        assert_eq!(html("# A\n\n# B\n\n![](x.png)").problems.len(), 2);
    }

    #[test]
    fn a_long_page_has_a_list_of_its_parts() {
        let text = |n: usize| (0..n).fold(String::from("# A\n\nb\n"), |t, i| format!("{t}\n## P{i}\n\nc\n"));
        assert!(!html(&text(PARTS)).html.contains("<details"));
        let h = html(&text(PARTS + 1)).html;
        assert!(h.find("<details").unwrap() < h.find("<h2").unwrap());
        assert!(h.contains("<a href=\"#p0\">P0</a>"), "{h}");
    }

    #[test]
    fn pieces_of_the_reference() {
        let link = |t: &str| (t == "Vec::len").then(|| "vec.html#len".to_owned());
        let code = |_: &str, c: &str| (!c.contains("skip")).then(|| rune(c));
        let text = "See [`Vec::len`], [`Other`] and [2].\n\n# Examples\n\n```\nlet a = 1;\n```\n\n```\nskip\n```";
        let h = piece(text, &link, &code);
        let see = "See <a href=\"vec.html#len\"><code>Vec::len</code></a>, <code>Other</code> and [2].";
        assert!(h.contains(see), "{h}");
        assert!(h.contains("<b>let</b> a = <span>1</span>;"), "{h}");
        assert!(!h.contains("Examples") && !h.contains("skip"), "{h}");
    }

    #[test]
    fn a_description_ends_with_a_word() {
        let s = short(&"word ".repeat(60));
        assert!(s.ends_with("word…") && s.chars().count() <= 160);
    }
}
