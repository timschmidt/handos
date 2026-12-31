//! Looks for what must not get into the repository: folders of somebody's PC, mail addresses, addresses of network
//! cards and keys. Only files that git has or would take are read. What it finds is named by file and line, and not
//! repeated on the screen.
use super::{End, Gate, Log};
use anyhow::{Context, ensure};
use std::path::PathBuf;
use std::process::Command;

/// Names in home folders that are nobody's.
const HOMES: &[&str] = &["pi", "user", "me", "somebody"];

/// Domains that belong to nobody, or whose "addresses" are names of methods in SSH or of a service.
const DOMAINS: &[&str] = &[
    "example.org",
    "example.com",
    "example.net",
    "openssh.com",
    "libssh.org",
    "matt.ucc.asn.au",
    "lysator.liu.se",
    "users.noreply.github.com",
];

/// Addresses in published examples and in tests, all invented.
const MAILS: &[&str] = &[
    "git@github.com",
    "noreply@anthropic.com",
    "alice@google.com",
    "abc123@google.com",
    "john.doe@email.com",
    "tag@email.com",
    "2btag@email.com",
    "first.last@mail.co.uk",
    "known.org@evil.org",
    // Part of the name of the protocol, which every WireGuard hashes.
    "jason@zx2c4.com",
];

/// Texts of licences name their authors, who published them so.
fn is_licence(path: &str) -> bool {
    path.starts_with("crates/hand-about/texts/") || path.contains("LICEN") || path.contains("/licenses/")
}

/// Private keys that were made for tests.
const TEST_KEYS: &str = "crates/hand-ssh/tests/data/";

impl Gate {
    /// The files that git has or would take, from the top of the repository.
    pub fn files(&self) -> anyhow::Result<Vec<PathBuf>> {
        let mut c = Command::new("git");
        c.args(["ls-files", "-z", "--cached", "--others", "--exclude-standard"]).current_dir(&self.root);
        let out = c.output().context("git")?;
        ensure!(out.status.success(), "git ls-files: {}", String::from_utf8_lossy(&out.stderr));
        let all = String::from_utf8(out.stdout)?;
        // A file may be deleted and git not know it yet.
        Ok(all.split_terminator('\0').map(PathBuf::from).filter(|f| self.root.join(f).is_file()).collect())
    }
}

pub fn step(gate: &Gate, log: &mut Log) -> anyhow::Result<End> {
    // What this PC would give away; none of it is written down here.
    let git = |what: &str| {
        let out = Command::new("git").args(["config", what]).current_dir(&gate.root).output().ok()?;
        String::from_utf8(out.stdout).ok()
    };
    let own = [
        std::env::var("HOME").ok(),
        git("user.email"),
        std::fs::read_to_string("/etc/hostname").ok(),
        std::fs::read_to_string("/etc/machine-id").ok(),
    ];
    let common = ["localhost", "fedora", "debian", "ubuntu", "linux", "/root"];
    let own: Vec<String> = own.into_iter().flatten().map(|s| s.trim().to_lowercase()).collect();
    let own: Vec<String> = own.into_iter().filter(|s| s.len() > 4 && !common.contains(&s.as_str())).collect();
    let files = gate.files()?;
    let mut found = Vec::new();
    for f in &files {
        let path = f.to_string_lossy();
        let data = std::fs::read(gate.root.join(f)).with_context(|| path.clone().into_owned())?;
        for (at, what) in look(&path, &data, &own) {
            let line = 1 + data[..at].iter().filter(|b| **b == b'\n').count();
            found.push(format!("{path}:{line}: {what}"));
        }
    }
    found.iter().for_each(|f| log.say(f));
    Ok(match found.len() {
        0 => End::Passed(format!("{} files", files.len())),
        n => End::Failed(format!("{n} places, the first {}", found[0])),
    })
}

/// What does not belong there, with its place.
fn look(path: &str, data: &[u8], own: &[String]) -> Vec<(usize, &'static str)> {
    let mut all = Vec::new();
    let lower = data.to_ascii_lowercase();
    for o in own {
        all.extend(places(&lower, o.as_bytes()).map(|at| (at, "names this PC or its user")));
    }
    for start in [&b"/home/"[..], b"/users/", b"\\users\\"] {
        for at in places(&lower, start) {
            let name = word(&lower[at + start.len()..], b"._-");
            // "/home/" in the middle of an address or a longer path is another thing.
            let begins = at == 0 || !lower[at - 1].is_ascii_alphanumeric();
            if begins && !name.is_empty() && !HOMES.iter().any(|h| h.as_bytes() == name) {
                all.push((at, "a home folder"));
            }
        }
    }
    let text = !data.contains(&0);
    if !is_licence(path) {
        for at in places(&lower, b"@") {
            let before =
                lower[..at].iter().rev().take_while(|b| b.is_ascii_alphanumeric() || b"._+-".contains(b)).count();
            let domain = word(&lower[at + 1..], b".-");
            let domain = domain.strip_suffix(b".").unwrap_or(domain);
            let (Ok(name), Ok(domain)) = (str::from_utf8(&lower[at - before..at]), str::from_utf8(domain)) else {
                continue;
            };
            // Behind the slashes of a web address it is a user of that server.
            let in_address = lower[..at - before].ends_with(b"//");
            if !in_address && is_mail(name, domain, text) {
                all.push((at, "a mail address"));
            }
        }
    }
    all.extend(cards(&lower).into_iter().map(|at| (at, "the address of a network card")));
    if !path.starts_with(TEST_KEYS) {
        for at in places(data, b"PRIVATE KEY-----") {
            // The words alone are no key: a program that reads keys has them.
            let rest = &data[at + 16..];
            let body = rest.iter().take(200).filter(|b| b.is_ascii_alphanumeric()).count();
            let one_line = rest.first().is_some_and(|b| b"\r\n\\".contains(b));
            if one_line && body > 100 && !rest[..rest.len().min(200)].contains(&b' ') {
                all.push((at, "a private key"));
            }
        }
    }
    let keys: [(&[u8], usize); 8] = [
        (b"AKIA", 16),
        (b"ghp_", 36),
        (b"gho_", 36),
        (b"github_pat_", 40),
        (b"glpat-", 20),
        (b"sk-ant-", 30),
        (b"xoxb-", 20),
        (b"AIza", 35),
    ];
    for (start, len) in keys {
        all.extend(
            places(data, start).filter(|at| word(&data[at + start.len()..], b"_-").len() >= len).map(|a| (a, "a key")),
        );
    }
    all.sort_unstable();
    all
}

fn places<'d>(data: &'d [u8], what: &'d [u8]) -> impl Iterator<Item = usize> + 'd {
    data.windows(what.len()).enumerate().filter(move |(_, w)| *w == what).map(|(at, _)| at)
}

/// Letters, digits and `more` from here on.
fn word<'d>(data: &'d [u8], more: &[u8]) -> &'d [u8] {
    &data[..data.iter().take_while(|b| b.is_ascii_alphanumeric() || more.contains(b)).count()]
}

fn is_mail(name: &str, domain: &str, text: bool) -> bool {
    let end = domain.rsplit('.').next().unwrap_or("");
    if name.is_empty() || !domain.contains('.') || end.len() < 2 || !end.bytes().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    // In sounds and pictures such things come about by chance.
    if !text && (name.len() < 4 || domain.len() < 7 || !["com", "org", "net", "de", "io", "edu"].contains(&end)) {
        return false;
    }
    // Reserved for examples and tests.
    if ["example", "test", "invalid", "localhost", "local"].contains(&end) {
        return false;
    }
    // Pictures in two sizes, "icon@2x.png".
    if ["png", "svg", "rs", "py", "md", "toml"].contains(&end) {
        return false;
    }
    let whole = format!("{name}@{domain}");
    let known = |d: &str| domain == d || domain.strip_suffix(d).is_some_and(|r| r.ends_with('.'));
    !DOMAINS.iter().any(|d| known(d)) && !MAILS.iter().any(|m| whole.ends_with(m))
}

/// Six bytes with colons or hyphens. A longer row is a fingerprint, and one byte six times nobody's.
fn cards(lower: &[u8]) -> Vec<usize> {
    let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    let mut all = Vec::new();
    for (at, w) in lower.windows(17).enumerate() {
        let sep = w[2];
        if !b":-".contains(&sep) || !w.iter().enumerate().all(|(i, b)| if i % 3 == 2 { *b == sep } else { hex(*b) }) {
            continue;
        }
        let near = |b: Option<&u8>| b.is_some_and(|b| hex(*b) || *b == sep || b.is_ascii_alphanumeric());
        if near(lower.get(at + 17)) || at > 0 && near(lower.get(at - 1)) {
            continue;
        }
        let bytes: Vec<_> = w.chunks(3).map(|c| [c[0], c[1]]).collect();
        // All the same, or counted up, as in documentation.
        let doc = [*b"00:11:22:33:44:55", *b"aa:bb:cc:dd:ee:ff", *b"01:23:45:67:89:ab"];
        if !bytes.iter().all(|b| *b == bytes[0]) && !doc.iter().any(|d| d == w) {
            all.push(at);
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Put together here, so that this file does not hold what it looks for.
    fn found(parts: &[&str]) -> Vec<&'static str> {
        look("docs/x.md", parts.concat().as_bytes(), &["workshop-pc".into()]).into_iter().map(|f| f.1).collect()
    }

    #[test]
    fn finds_what_is_private() {
        assert_eq!(found(&["see /ho", "me/walter/x"]), ["a home folder"]);
        assert_eq!(found(&["C:\\Us", "ers\\Walter\\x"]), ["a home folder"]);
        assert_eq!(found(&["write to some.body", "@", "mail-server.de."]), ["a mail address"]);
        assert_eq!(found(&["at 3c:84", ":27:0a:1b:2c now"]), ["the address of a network card"]);
        assert_eq!(found(&["at 3C-84", "-27-0A-1B-2C"]), ["the address of a network card"]);
        assert_eq!(found(&["-----BEGIN PRIVATE", " KEY-----\n", &"MC4CAQAw\n".repeat(20)]), ["a private key"]);
        assert_eq!(found(&["gh", "p_", &"a1B2".repeat(9)]), ["a key"]);
        assert_eq!(found(&["made on Workshop-PC"]), ["names this PC or its user"]);
        // A key in the wrong folder is one, in the folder for tests it is none.
        let key = ["-----BEGIN PRIVATE", " KEY-----\n", &"MC4CAQAw\n".repeat(20)].concat();
        assert!(look("crates/hand-ssh/tests/data/k", key.as_bytes(), &[]).is_empty());
    }

    #[test]
    fn leaves_the_rest_alone() {
        for fine in [
            "/home/pi/.profile",
            "/home/somebody/src/main.rs",
            "https://host.example/home/page",
            "me@example.org, me@build.example.org, a@b.test",
            "chacha20-poly1305@openssh.com",
            "root@10.8.0.5",
            "https://me@tile.host.org/x",
            "@media print; user@host",
            "SHA 00:11:22:33:44:55:66:77",
            "aa:bb:cc:dd:ee:ff and ff:ff:ff:ff:ff:ff",
            "-----BEGIN OPENSSH PRIVATE KEY-----\";\nconst END: &str = 1; and much more text that is no key at all",
            "logo@2x.png",
        ] {
            assert_eq!(found(&[fine]), [""; 0], "{fine}");
        }
    }
}
