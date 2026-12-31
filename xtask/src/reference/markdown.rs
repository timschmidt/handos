//! Turns a small part of Markdown into the lines of a page.
use anyhow::{Context, ensure};
use hand_reference::format::{form, line, mark};
use std::collections::HashMap;
use std::fmt::Write as _;

/// An example, to be tried with the real Rune.
#[derive(Clone, Debug, PartialEq)]
pub struct Example {
    pub page: String,
    pub form: u8,
    pub code: String,
    /// It is only compiled.
    pub build_only: bool,
    /// It must stop with an error.
    pub panics: bool,
    /// What it prints, if the page says so.
    pub output: Option<String>,
}

/// Where a link leads. `None`: nowhere.
pub type Resolve<'a> = dyn Fn(&str) -> Option<usize> + 'a;

pub struct Lines<'a> {
    pub out: String,
    pub examples: Vec<Example>,
    page: &'a str,
    resolve: &'a Resolve<'a>,
    /// Links that lead nowhere are mistakes.
    strict: bool,
    /// Code in it was written for the narrow screen.
    pub narrow: bool,
    /// `[name]: target` at the end of a text.
    targets: HashMap<String, String>,
}

impl<'a> Lines<'a> {
    pub fn new(page: &'a str, resolve: &'a Resolve<'a>, strict: bool) -> Self {
        Self { out: String::new(), examples: Vec::new(), page, resolve, strict, narrow: false, targets: HashMap::new() }
    }

    pub fn line(&mut self, kind: u8, text: &str) -> anyhow::Result<()> {
        ensure!(!text.contains(|c: char| c.is_control()), "a control character in {text:?}");
        let text = self.inline(text)?;
        self.raw(kind, &text);
        Ok(())
    }

    /// A line whose marks are made already.
    pub fn raw(&mut self, kind: u8, text: &str) {
        self.out.push(kind.into());
        self.out += text;
        self.out.push('\n');
    }

    pub fn text(&mut self, text: &str) -> anyhow::Result<()> {
        let is_target = |l: &str| l.starts_with('[') && l.contains("]: ");
        self.targets = text
            .lines()
            .filter(|l| is_target(l))
            .filter_map(|l| l[1..].split_once("]: "))
            .map(|(n, t)| (n.into(), t.split_whitespace().next().unwrap_or("").into()))
            .collect();
        // Paragraph so far.
        let mut open: Option<(u8, String)> = None;
        let mut lines = text.lines().filter(|l| !is_target(l));
        while let Some(l) = lines.next() {
            let t = l.trim();
            let starts = |marks: &[&str]| marks.iter().find_map(|m| t.strip_prefix(m));
            let next = if let Some(info) = t.strip_prefix("```") {
                self.close(&mut open)?;
                let code: Vec<&str> = lines.by_ref().take_while(|l| !l.trim().starts_with("```")).collect();
                self.code(info, &code).with_context(|| code.join("\n"))?;
                continue;
            } else if t.is_empty() {
                self.close(&mut open)?;
                continue;
            } else if t.starts_with('#') && t.trim_start_matches('#').starts_with(' ') {
                self.close(&mut open)?;
                let head = t.trim_start_matches('#').trim();
                if !["Examples", "Example"].contains(&head) {
                    self.line(line::HEADING, head)?;
                }
                continue;
            } else if let Some(t) = starts(&["- ", "* "]) {
                (line::ITEM, t)
            } else if let Some(t) = starts(&["N: ", "> "]).filter(|_| !matches!(open, Some((line::NOTE, _)))) {
                (line::NOTE, t)
            } else if let Some((_, text)) = &mut open {
                text.push(' ');
                *text += t.trim_start_matches("> ");
                continue;
            } else {
                (line::TEXT, t)
            };
            self.close(&mut open)?;
            open = Some((next.0, next.1.into()));
        }
        self.close(&mut open)
    }

    fn close(&mut self, open: &mut Option<(u8, String)>) -> anyhow::Result<()> {
        let Some((kind, text)) = open.take() else { return Ok(()) };
        // Only says that an example follows.
        if ["Basic usage:", "Usage:", "For example:"].contains(&&*text) {
            return Ok(());
        }
        self.line(kind, &text)
    }

    fn code(&mut self, info: &str, code: &[&str]) -> anyhow::Result<()> {
        let mut info = info.split([',', ' ']).map(str::trim);
        let language = info.next().unwrap_or("");
        let info: Vec<&str> = info.collect();
        match language {
            "output" => {
                let last = self.examples.last_mut().filter(|e| e.output.is_none()).context("output of what?")?;
                last.output = Some(code.join("\n"));
                code.iter().for_each(|l| self.raw(line::OUTPUT, l));
            }
            "text" => code.iter().for_each(|l| self.raw(line::OUTPUT, l)),
            // For people who build Rune into a program.
            "rust" => {}
            "rune" | "" if !info.contains(&"ignore") => {
                // Rustdoc hides lines that begin with a #.
                let code: Vec<&str> =
                    code.iter().map(|l| if *l == "#" { "" } else { l.strip_prefix("# ").unwrap_or(l) }).collect();
                // Rust shows off with scripts that our font does not have.
                let shown = |l: &&&str| self.narrow || l.chars().all(|c| hand_ui::font::TERM6.has(c));
                let code: Vec<&str> = code.iter().filter(shown).copied().collect();
                let code = code.join("\n").trim_matches('\n').to_owned();
                if code.is_empty() {
                    return Ok(());
                }
                if let Some(w) = NOT_INSTALLED.iter().find(|w| code.contains(**w)) {
                    ensure!(!self.strict, "{w} is not in HandOS");
                    return Ok(());
                }
                // Their lines would be folded in the reader.
                let long = code.lines().find(|l| self.narrow && l.chars().count() > COLUMNS);
                ensure!(long.is_none(), "more than {COLUMNS} columns: {}", long.unwrap_or(""));
                let is = |f: &str| code.lines().any(|l| l.starts_with(f));
                let form = if info.contains(&"part") {
                    form::PART
                } else if info.contains(&"draw") {
                    form::DRAW
                } else if is("pub fn main(") || is("pub async fn main(") || is("pub fn view(") {
                    form::WHOLE
                } else if code.contains(".await") {
                    form::ASYNC
                } else {
                    form::MAIN
                };
                let panics = info.contains(&"should_panic") || info.contains(&"fails");
                if panics {
                    self.raw(line::TEXT, "This stops with an error:");
                }
                self.raw(line::EXAMPLE, &char::from(form).to_string());
                for l in highlight(&code) {
                    self.raw(line::CODE, &l);
                }
                self.examples.push(Example {
                    page: self.page.into(),
                    form,
                    code,
                    build_only: info.contains(&"no_run") || form == form::PART,
                    panics,
                    output: None,
                });
            }
            _ => {}
        }
        Ok(())
    }

    fn link(&self, text: &str, target: &str) -> anyhow::Result<String> {
        let plain = text.replace('`', "");
        if let Some(n) = (self.resolve)(target) {
            return Ok(link(n, &plain));
        }
        let web = target.starts_with("http");
        ensure!(!self.strict || web, "the link to {target:?} leads nowhere");
        Ok(if text.starts_with('`') { marked(mark::CODE, &plain) } else { plain })
    }

    /// Links, code and emphasis inside a line.
    pub fn inline(&self, text: &str) -> anyhow::Result<String> {
        // Rustdoc allows some HTML.
        const HTML: &[(&str, &str)] = &[
            ("<sup>", "^"),
            ("</sup>", ""),
            ("<sub>", ""),
            ("</sub>", ""),
            ("<i>", ""),
            ("</i>", ""),
            ("&minus;", "-"),
        ];
        let text = HTML.iter().fold(text.to_owned(), |t, (from, to)| t.replace(from, to));
        let mut out = String::new();
        let mut rest = text.as_str();
        while let Some(c) = rest.chars().next() {
            let ticks = rest.bytes().take_while(|b| *b == b'`').count();
            if ticks > 0 {
                let fence = "`".repeat(ticks);
                if let Some((code, after)) = rest[ticks..].split_once(&fence) {
                    let code = if ticks > 1 { code.trim() } else { code };
                    out += &marked(mark::CODE, code);
                    rest = after;
                    continue;
                }
            }
            if c == '['
                && let Some((name, after)) = bracket(rest)
            {
                if let Some((target, after)) = after.strip_prefix('(').and_then(|a| a.split_once(')')) {
                    out += &self.link(name, target)?;
                    rest = after;
                    continue;
                }
                let (key, after) = match after.starts_with('[').then(|| bracket(after)).flatten() {
                    Some((key, after)) => (key, after),
                    None => (name, after),
                };
                let target = self.targets.get(key).map(String::as_str);
                if target.is_some() || name.starts_with('`') {
                    out += &self.link(name, target.unwrap_or(&name.replace('`', "")))?;
                    rest = after;
                    continue;
                }
            }
            let stars = rest.bytes().take_while(|b| *b == b'*').count();
            if (1..3).contains(&stars) && !rest[stars..].starts_with(' ') {
                let end = "*".repeat(stars);
                if let Some((bold, after)) = rest[stars..].split_once(&end) {
                    // There are no marks inside of marks.
                    if bold.contains(['`', '[']) {
                        ensure!(!self.strict, "marks inside of marks: {bold}");
                        out += &self.inline(bold)?;
                    } else {
                        out += &marked(mark::BOLD, bold);
                    }
                    rest = after;
                    continue;
                }
            }
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
        Ok(out)
    }
}

/// `[name]` at the start of a text, and what follows.
fn bracket(text: &str) -> Option<(&str, &str)> {
    let mut depth = 0;
    let end = text.char_indices().find(|(_, c)| {
        depth += i32::from(*c == '[') - i32::from(*c == ']');
        depth == 0
    })?;
    Some((&text[1..end.0], &text[end.0 + 1..]))
}

fn marked(m: char, text: &str) -> String {
    format!("{m}{text}{}", mark::END)
}

pub fn link(page: usize, text: &str) -> String {
    let digit = |shift: usize| char::from(48 + (page >> shift & 63) as u8);
    format!("{}{}{}{}{text}{}", mark::LINK, digit(12), digit(6), digit(0), mark::END)
}

/// Code that the reader shows in one row.
const COLUMNS: usize = 35;

/// Parts of Rune that HandOS does without. Examples in Rune's documentation
/// that use them are left out.
pub(crate) const NOT_INSTALLED: &[&str] =
    &["HashMap", "HashSet", "VecDeque", "yield", "Generator", "std::stream", "std::mem"];

const KEYWORDS: &str = " as async await break const continue crate default else enum false fn for if impl in is let loop \
                        match mod move mut not pub return select self static struct super true use while yield ";

/// Lines of code with marks for keywords, literals and comments.
pub(crate) fn highlight(code: &str) -> Vec<String> {
    let mut out = String::new();
    let mut rest = code;
    while let Some(c) = rest.chars().next() {
        let word = |t: &str| t.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(t.len());
        let (m, len) = if rest.starts_with("//") {
            (mark::COMMENT, rest.find('\n').unwrap_or(rest.len()))
        } else if rest.starts_with("/*") {
            (mark::COMMENT, rest.find("*/").map_or(rest.len(), |n| n + 2))
        } else if ['"', '`'].contains(&c)
            // Not the name of a loop.
            || c == '\'' && (rest[1..].starts_with('\\') || rest.chars().nth(2) == Some('\''))
        {
            (mark::LITERAL, quoted(rest, c))
        } else if c.is_ascii_digit() {
            let mut len = word(rest);
            // `1.5`, but not `1..5` or `1.max(5)`.
            if rest[len..].strip_prefix('.').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())) {
                len += 1 + word(&rest[len + 1..]);
            }
            (mark::LITERAL, len)
        } else if c.is_alphabetic() || c == '_' {
            let len = word(rest);
            let is_keyword = KEYWORDS.contains(&format!(" {} ", &rest[..len]));
            (if is_keyword { mark::KEYWORD } else { mark::END }, len)
        } else {
            (mark::END, c.len_utf8())
        };
        let (text, after) = rest.split_at(len);
        if m == mark::END {
            out += text;
        } else {
            // Each line stands for itself.
            let end = format!("{}\n{m}", mark::END);
            let _ = write!(out, "{m}{}{}", text.replace('\n', &end), mark::END);
        }
        rest = after;
    }
    out.split('\n').map(str::to_owned).collect()
}

/// Length of a text in quotes. Code inside a template belongs to it.
fn quoted(text: &str, quote: char) -> usize {
    let mut escaped = false;
    let end = text.char_indices().skip(1).find(|(_, c)| {
        let end = *c == quote && !escaped;
        escaped = *c == '\\' && !escaped;
        end
    });
    end.map_or(text.len(), |e| e.0 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str, strict: bool) -> anyhow::Result<(String, Vec<Example>)> {
        let resolve = |t: &str| (t == "there").then_some(65);
        let mut l = Lines::new("page", &resolve, strict);
        l.text(text)?;
        let shown = l.out.replace(|c: char| c.is_control() && c != '\n', "|");
        Ok((shown, l.examples))
    }

    #[test]
    fn paragraphs_lists_and_marks() {
        let (t, _) =
            lines("One *two*\nthree `a[0]`.\n\n- [four](there)\n  five\n- 2 * 3\n\n## Six\nN: seven\n", true).unwrap();
        assert_eq!(t, "POne |two| three |a[0]|.\nL|011four| five\nL2 * 3\nHSix\nNseven\n");
        assert!(lines("[a](nowhere)", true).is_err());
        assert_eq!(lines("[`a`](nowhere) [b][x] [c]\n\n[x]: there", false).unwrap().0, "P|a| |011b| [c]\n");
    }

    #[test]
    fn examples_know_their_form() {
        let of = |code: &str| lines(code, true).unwrap().1.remove(0);
        assert_eq!(of("```rune\npub fn main() {}\n```").form, form::WHOLE);
        assert_eq!(of("```rune\nf().await;\n```").form, form::ASYNC);
        assert_eq!(of("```rune,should_panic\n# let a = 1;\na.b();\n```").code, "let a = 1;\na.b();");
        assert_eq!(of("```rune\n1;\n```\n```output\nx\n```").output.as_deref(), Some("x"));
        assert!(lines("```output\nx\n```", true).is_err());
    }

    #[test]
    fn code_is_highlighted_line_by_line() {
        let shown = |t: &str| highlight(t).join("\n").replace(|c: char| c.is_control() && c != '\n', "|");
        assert_eq!(shown("let a = 1.5; // b"), "|let| a = |1.5|; |// b|");
        assert_eq!(shown("0..n.max(1)"), "|0|..n.max(|1|)");
        assert_eq!(shown("`a\n${b}` 'c' \"\\\"\""), "|`a|\n|${b}`| |'c'| |\"\\\"\"|");
    }
}
