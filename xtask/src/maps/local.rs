//! The folder `maps/` of this working copy, which git ignores: regions come
//! into it from Geofabrik, and go from it to the device.
use super::{build, option};
use crate::gate::root;
use anyhow::{Context, bail, ensure};
use md5::{Digest, Md5};
use sha2::Sha256;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

const INDEX: &str = "https://download.geofabrik.de/index-v1-nogeom.json";
/// A new list comes after so many days.
const INDEX_DAYS: u64 = 30;

/// What can be downloaded.
#[derive(Clone, Debug, PartialEq)]
struct Region {
    /// Such as "us/michigan".
    id: String,
    name: String,
    url: String,
}

fn regions(index: &[u8]) -> anyhow::Result<Vec<Region>> {
    let all: serde_json::Value = serde_json::from_slice(index).context("the list of regions")?;
    let all = all["features"].as_array().context("the list of regions has none")?;
    let region = |f: &serde_json::Value| {
        let p = &f["properties"];
        let text = |v: &serde_json::Value| v.as_str().map(str::to_owned);
        Some(Region { id: text(&p["id"])?, name: text(&p["name"])?, url: text(&p["urls"]["pbf"])? })
    };
    Ok(all.iter().filter_map(region).collect())
}

/// The last part of an id.
fn last(id: &str) -> &str {
    id.rsplit('/').next().unwrap_or(id)
}

/// What the files of a region are called: its short name, if no other has it.
fn stem(all: &[Region], r: &Region) -> String {
    let same = all.iter().filter(|o| last(&o.id) == last(&r.id)).count();
    if same > 1 { r.id.replace('/', "-") } else { last(&r.id).to_owned() }
}

fn similar<'a>(all: &'a [Region], text: &str) -> Vec<&'a Region> {
    let text = text.to_lowercase();
    all.iter().filter(|r| r.id.contains(&text) || r.name.to_lowercase().contains(&text)).collect()
}

fn lines(all: &[&Region]) -> String {
    all.iter().map(|r| format!("  {:<32} {}\n", r.id, r.name)).collect()
}

/// By its id, or by its short or full name if only one has it.
fn region<'a>(all: &'a [Region], text: &str) -> anyhow::Result<&'a Region> {
    let low = text.to_lowercase();
    let same: Vec<_> = all.iter().filter(|r| last(&r.id) == low || r.name.to_lowercase() == low).collect();
    match same[..] {
        [one] => return Ok(one),
        // "us/georgia" can only be the one, "georgia" either.
        _ if low.contains('/') => {
            if let Some(r) = all.iter().find(|r| r.id == low) {
                return Ok(r);
            }
        }
        [] => {}
        _ => bail!("more than one is called {text}. Say which, or its full name as in the list:\n{}", lines(&same)),
    }
    match similar(all, text)[..] {
        [] => bail!("there is no region {text}. `cargo xtask maps regions TEXT` looks for names"),
        ref near => bail!("there is no region {text}. Did you mean one of these?\n{}", lines(near)),
    }
}

/// Only https, also after a redirection.
fn curl(args: &[&str]) -> Command {
    let mut c = Command::new("curl");
    c.args(["--fail", "--location", "--proto", "=https", "--retry", "5", "--connect-timeout", "30"]).args(args);
    c
}

fn text(mut c: Command, what: &str) -> anyhow::Result<String> {
    let out = c.output().context("curl is needed")?;
    ensure!(out.status.success(), "{what}: {}", String::from_utf8_lossy(&out.stderr).trim());
    String::from_utf8(out.stdout).with_context(|| format!("{what}: no text"))
}

fn index(folder: &Path) -> anyhow::Result<Vec<Region>> {
    let path = folder.join("regions.json");
    let age = path.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
    if age.is_none_or(|a| a.as_secs() > INDEX_DAYS * 86_400) {
        // An old list is better than none.
        match text(curl(&["--silent", "--show-error", INDEX]), "the list of regions") {
            Ok(new) => {
                regions(new.as_bytes())?;
                fs::write(&path, new).with_context(|| path.display().to_string())?;
            }
            Err(e) if age.is_none() => return Err(e),
            Err(e) => eprintln!("{e}; the old list is used"),
        }
    }
    regions(&fs::read(&path).with_context(|| path.display().to_string())?)
}

fn sum<D: Digest>(path: &Path) -> anyhow::Result<Vec<u8>> {
    let mut f = File::open(path).with_context(|| path.display().to_string())?;
    let (mut d, mut b) = (D::new(), vec![0; 1 << 20]);
    loop {
        match f.read(&mut b)? {
            0 => return Ok(d.finalize().to_vec()),
            n => d.update(&b[..n]),
        }
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn mb(path: &Path) -> anyhow::Result<u64> {
    Ok(path.metadata()?.len().div_ceil(1_000_000))
}

/// Downloads to `to`. What a break has left is used again, if the server still
/// has the same day's file.
fn download(r: &Region, to: &Path) -> anyhow::Result<()> {
    // Without the redirection there would be another file the next day, and
    // the two halves would not fit.
    let day = text(
        curl(&[
            "--silent",
            "--show-error",
            "--head",
            "--output",
            "/dev/null",
            "--write-out",
            "%{url_effective}",
            &r.url,
        ]),
        &r.url,
    )?;
    let day = day.trim();
    let want = text(curl(&["--silent", "--show-error", &format!("{day}.md5")]), "the checksum")?;
    let want = want.split_whitespace().next().context("the checksum is empty")?.to_lowercase();
    let part = to.with_file_name(format!("{}.part", last(day)));
    println!("{day}");
    let done = curl(&["--progress-bar", "--continue-at", "-", "--output"]).arg(&part).arg(day).status()?;
    let got = || -> anyhow::Result<String> { Ok(hex(&sum::<Md5>(&part)?)) };
    // A part that was whole already makes curl fail too.
    if !done.success() && (!part.exists() || got()? != want) {
        bail!("the download broke off. The same command goes on with it");
    }
    if got()? != want {
        fs::remove_file(&part)?;
        bail!("the file came damaged and was deleted. Please try again");
    }
    fs::rename(&part, to).with_context(|| to.display().to_string())
}

fn folder(args: &[&str]) -> anyhow::Result<PathBuf> {
    let folder = option(args, "--in")?.map_or_else(|| root().join("maps"), PathBuf::from);
    fs::create_dir_all(&folder).with_context(|| folder.display().to_string())?;
    Ok(folder)
}

/// The words before the first option.
fn names<'a>(args: &'a [&'a str]) -> anyhow::Result<&'a [&'a str]> {
    let n = args.iter().position(|a| a.starts_with("--")).unwrap_or(args.len());
    ensure!(n > 0, "say which region, such as michigan");
    Ok(&args[..n])
}

pub fn print_regions(args: &[&str]) -> anyhow::Result<()> {
    let n = args.iter().position(|a| a.starts_with("--")).unwrap_or(args.len());
    print!("{}", lines(&similar(&index(&folder(args)?)?, &args[..n].join(" "))));
    Ok(())
}

pub fn get(args: &[&str]) -> anyhow::Result<()> {
    let folder = folder(args)?;
    let all = index(&folder)?;
    // A wrong name is told before the first hour of downloading.
    let wanted = names(args)?.iter().map(|n| region(&all, n)).collect::<anyhow::Result<Vec<_>>>()?;
    let is_new = args.contains(&"--new");
    for r in wanted {
        let stem = stem(&all, r);
        let (data, map) = (folder.join(format!("{stem}.osm.pbf")), folder.join(format!("{stem}.hmap")));
        if is_new || !data.exists() {
            download(r, &data)?;
        }
        let time = |p: &Path| p.metadata().and_then(|m| m.modified()).ok();
        if time(&map) > time(&data) {
            println!("{} is there already; --new fetches today's data", map.display());
            continue;
        }
        // Whoever stops it has no half of a map that looks like one.
        let part = folder.join(format!("{stem}.hmap.part"));
        build::build(data.to_str().context("the folder's name is no text")?, &part, None, Some(&r.name))?;
        fs::rename(&part, &map)?;
        println!("{}: {} MB, from {} MB of data", map.display(), mb(&map)?, mb(&data)?);
        println!("Next: cargo xtask maps send {stem} [--card FOLDER]");
    }
    Ok(())
}

/// A map by its name here, or a file from anywhere.
fn map_file(folder: &Path, name: &str) -> anyhow::Result<PathBuf> {
    let known = folder.join(format!("{}.hmap", name.to_lowercase().replace('/', "-")));
    let short = folder.join(format!("{}.hmap", last(&name.to_lowercase())));
    let given = PathBuf::from(name);
    let found = [known, short, given].into_iter().find(|p| p.is_file());
    let found = found.with_context(|| format!("there is no map {name} here. First: cargo xtask maps get {name}"))?;
    ensure!(found.extension().is_some_and(|x| x == "hmap"), "{}: no .hmap file", found.display());
    Ok(found)
}

/// Copies to the folder `Maps` of a card, and reads it again.
fn onto_card(file: &Path, card: &Path) -> anyhow::Result<PathBuf> {
    ensure!(card.is_dir(), "{}: there is no such folder. Is the card mounted?", card.display());
    let maps = card.join("Maps");
    fs::create_dir_all(&maps).with_context(|| maps.display().to_string())?;
    let to = maps.join(file.file_name().context("the file has no name")?);
    let part = to.with_extension("hmap.part");
    let copied = (|| -> anyhow::Result<()> {
        let (mut from, mut out) = (File::open(file)?, File::create(&part)?);
        let (len, mut done, mut b) = (from.metadata()?.len().max(1), 0, vec![0; 4 << 20]);
        loop {
            let n = from.read(&mut b)?;
            if n == 0 {
                break;
            }
            out.write_all(&b[..n])?;
            // Otherwise all of it waits in memory, and the numbers say nothing.
            out.sync_data()?;
            done += n as u64;
            eprint!("\r{} %", done * 100 / len);
        }
        eprintln!();
        out.sync_all()?;
        ensure!(sum::<Sha256>(file)? == sum::<Sha256>(&part)?, "the copy is not the same. Is the card all right?");
        Ok(fs::rename(&part, &to)?)
    })();
    if let Err(e) = copied {
        _ = fs::remove_file(&part);
        return Err(e.context(to.display().to_string()));
    }
    Ok(to)
}

pub fn send(args: &[&str]) -> anyhow::Result<()> {
    let folder = folder(args)?;
    let files = names(args)?.iter().map(|n| map_file(&folder, n)).collect::<anyhow::Result<Vec<_>>>()?;
    if let Some(card) = option(args, "--card")? {
        for f in &files {
            println!("{}", onto_card(f, card.as_ref())?.display());
        }
        println!("Unmount the card before you take it out.");
        return Ok(());
    }
    let mut c = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    c.current_dir(root()).args(["run", "--quiet", "--release", "--locked", "-p", "handsync", "--", "put"]);
    for f in &files {
        c.arg(f.canonicalize()?);
    }
    c.args(["--to", "/Maps", "--replace"]);
    for name in ["--port", "--state"] {
        if let Some(v) = option(args, name)? {
            c.args([name, v]);
        }
    }
    ensure!(c.status()?.success(), "it did not get there. With the card in a reader: --card FOLDER");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"{"features": [
        {"properties": {"id": "georgia", "name": "Georgia", "urls": {"pbf": "https://a/georgia-latest.osm.pbf"}}},
        {"properties": {"id": "us/georgia", "name": "Georgia", "urls": {"pbf": "https://a/us/georgia-latest.osm.pbf"}}},
        {"properties": {"id": "us/michigan", "name": "Michigan", "urls": {"pbf": "https://a/michigan-latest.osm.pbf"}}},
        {"properties": {"id": "nothing", "name": "Without a file", "urls": {}}}
    ]}"#;

    #[test]
    fn regions_by_name() {
        let all = regions(LIST.as_bytes()).unwrap();
        assert_eq!(all.len(), 3);
        for name in ["michigan", "Michigan", "us/michigan", "US/Michigan"] {
            assert_eq!(stem(&all, region(&all, name).unwrap()), "michigan", "{name}");
        }
        assert_eq!(stem(&all, region(&all, "us/georgia").unwrap()), "us-georgia");
        let two = region(&all, "georgia").unwrap_err().to_string();
        assert!(two.contains("more than one") && two.contains("us/georgia"), "{two}");
        assert!(region(&all, "michi").unwrap_err().to_string().contains("us/michigan"));
        assert!(region(&all, "atlantis").unwrap_err().to_string().contains("no region"));
    }

    #[test]
    fn a_map_goes_onto_a_card() {
        let dir = std::env::temp_dir().join(format!("handos-maps-{}", std::process::id()));
        let (here, card) = (dir.join("here"), dir.join("card"));
        fs::create_dir_all(&here).unwrap();
        let file = here.join("us-georgia.hmap");
        fs::write(&file, vec![7; 5_000_000]).unwrap();
        // A card that is not there is not made up.
        assert!(onto_card(&file, &card).is_err() && !card.exists());
        fs::create_dir_all(&card).unwrap();
        for name in ["us/georgia", "US-Georgia", file.to_str().unwrap()] {
            assert_eq!(map_file(&here, name).unwrap(), file, "{name}");
        }
        assert!(map_file(&here, "michigan").is_err());
        let to = onto_card(&file, &card).unwrap();
        assert_eq!(to, card.join("Maps/us-georgia.hmap"));
        assert_eq!(fs::read(&to).unwrap(), fs::read(&file).unwrap());
        // A new one takes the place of the old one, and nothing else is left.
        fs::write(&file, b"new").unwrap();
        onto_card(&file, &card).unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"new");
        assert_eq!(fs::read_dir(card.join("Maps")).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// What is downloaded never comes into the repository.
    #[test]
    fn git_ignores_the_folder() {
        let ignored = |name: &str| {
            let c =
                Command::new("git").current_dir(root()).args(["check-ignore", "--quiet", "--no-index", name]).status();
            c.unwrap().success()
        };
        for name in ["michigan.osm.pbf", "michigan.hmap", "a.part", "regions.json", "more/a.txt"] {
            assert!(ignored(&format!("maps/{name}")), "{name}");
        }
        assert!(!ignored("maps/README.md") && !ignored("maps/.gitignore"));
    }
}
