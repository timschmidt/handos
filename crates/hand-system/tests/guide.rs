//! What can go stale in `docs/guide`: links, pictures, the words of the
//! screens, the letters of the menus, and what it says is not built yet.
//!
//! In the guide **bold** is for words that a screen shows, and for nothing
//! else. A key is in `code`, and a line of a table that begins with
//! `` `sym` `N` `` has the words of the menu behind it.

use hand_apps::Id;
use hand_apps::services::{Action, Device, Feature, Pref, Radio, Request, UsbUse};
use hand_apps::strings::EN;
use hand_system::Bare;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The chapters, by their file names.
fn chapters() -> BTreeMap<String, String> {
    let dir = root().join("docs/guide");
    let all = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
    let all: BTreeMap<_, _> = all
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .map(|p| (p.file_name().unwrap().to_str().unwrap().to_owned(), fs::read_to_string(p).unwrap()))
        .collect();
    assert!(all.len() > 5);
    all
}

/// The texts in quotes of a piece of Rust, as the compiler reads them.
fn quoted(src: &str) -> Vec<String> {
    let (mut all, mut c) = (Vec::new(), src.chars().peekable());
    while let Some(x) = c.next() {
        match x {
            '/' if c.peek() == Some(&'/') => while c.next().is_some_and(|x| x != '\n') {},
            '"' => {
                let mut text = String::new();
                while let Some(x) = c.next().filter(|x| *x != '"') {
                    match x {
                        '\\' => match c.next().unwrap() {
                            'n' => text.push(' '),
                            '\n' => while c.next_if(|x| x.is_whitespace()).is_some() {},
                            x => text.push(x),
                        },
                        x => text.push(x),
                    }
                }
                all.push(text);
            }
            _ => {}
        }
    }
    all
}

/// All words of the screens, by the names of their fields.
fn words() -> BTreeMap<String, Vec<String>> {
    let src = fs::read_to_string(root().join("crates/hand-apps/src/strings.rs")).unwrap();
    let table = &src[src.find("\nstrings! {").unwrap()..src.find("\nfn pick").unwrap()];
    let mut all = BTreeMap::new();
    let is_field = |l: &str| {
        let name = l.strip_prefix("    ").and_then(|l| l.split_once(": ")).map(|l| l.0)?;
        name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_').then(|| name.to_owned())
    };
    let mut from = 0;
    let mut field: Option<String> = None;
    let mut at = 0;
    for line in table.split_inclusive('\n') {
        if let Some(name) = is_field(line) {
            if let Some(f) = field.replace(name) {
                all.insert(f, quoted(&table[from..at]));
            }
            from = at;
        }
        at += line.len();
    }
    all.insert(field.unwrap(), quoted(&table[from..]));
    assert_eq!(all["new_event"], [EN.new_event]);
    assert_eq!(all["sync_begins"], [EN.sync_begins]);
    assert_eq!(all["apps"], EN.apps);
    all
}

/// What the menus of a file with screens say, each with its letter.
fn menus(file: &Path, words: &BTreeMap<String, Vec<String>>) -> BTreeSet<(String, char)> {
    let src = fs::read_to_string(file).unwrap();
    let mut all = BTreeSet::new();
    // `s.views` or `s.shelves[2]`.
    let named = |code: &str| -> Vec<String> {
        let mut out = Vec::new();
        for (i, _) in code.match_indices("s.") {
            let name: String = code[i + 2..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            let Some(texts) = words.get(&name) else { continue };
            let nth = code[i + 2 + name.len()..].strip_prefix('[').and_then(|r| r.split(']').next()?.parse().ok());
            match nth {
                Some(n) => out.extend(texts.get::<usize>(n).cloned()),
                None => out.extend(texts.iter().cloned()),
            }
        }
        out
    };
    for (i, _) in src.match_indices(".item(") {
        let args = &src[i + 6..];
        let mut deep = 0;
        let end = args.find(|c| {
            deep += i32::from("([{".contains(c)) - i32::from(")]}".contains(c));
            deep < 0 || deep == 0 && c == ','
        });
        let (label, rest) = args.split_at(end.unwrap());
        let mut rest = rest.trim_start_matches(',').trim_start().chars();
        if let (Some('\''), Some(letter), Some('\'')) = (rest.next(), rest.next(), rest.next()) {
            all.extend(named(label).into_iter().map(|n| (n, letter)));
        }
    }
    // Conversations are deleted by one of two names, chosen before.
    if file.ends_with("messages.rs") {
        assert!(src.contains(".item(name, 'T', id)"));
        all.extend(named("s.delete_chat s.delete_all_messages").into_iter().map(|n| (n, 'T')));
    }
    for (i, _) in src.match_indices(".iter().zip(['") {
        let start = src[..i].rfind("s.").unwrap();
        let letters = src[i..].split('[').nth(1).unwrap().split(']').next().unwrap();
        let letters = letters.split('\'').skip(1).step_by(2).map(|l| l.chars().next().unwrap());
        all.extend(named(&src[start..i]).into_iter().zip(letters));
    }
    all
}

/// Where the menus of an app are. Other headings may name any.
fn files(heading: &str) -> &'static [&'static str] {
    match heading {
        "Home" => &["launcher"],
        "Calendar" => &["calendar"],
        "Contacts" => &["contacts"],
        "Tasks" => &["tasks"],
        "Notes" => &["notes"],
        "Categories" => &["categories"],
        "Messages" => &["messages", "mesh"],
        "Phone" => &["phone", "messages"],
        "Pictures" => &["pictures"],
        "Maps" => &["maps"],
        "Places and tracks" => &["walks"],
        "Terminal" => &["terminal"],
        "Files" => &["files"],
        "Music" => &["music"],
        "Recorder" => &["recorder"],
        "Reader" => &["books"],
        "Calculator" => &["calculator"],
        "Clock" => &["clock"],
        "Vault" => &["vault"],
        "Trash" => &["trash"],
        "Games" => &["games/play"],
        "Projects" => &["rune"],
        "The editor" => &["code", "rune_app"],
        "Your app in the launcher" => &["rune_app"],
        _ => &[],
    }
}

/// The heading over each line that is not part of a block of code.
fn lines(text: &str) -> impl Iterator<Item = (&str, usize, &str)> {
    let (mut heading, mut code) = ("", false);
    text.lines().enumerate().filter_map(move |(n, l)| {
        if l.starts_with("```") {
            code = !code;
            return None;
        }
        if !code && let Some(h) = l.strip_prefix('#') {
            heading = h.trim_start_matches('#').trim();
        }
        (!code).then_some((heading, n + 1, l))
    })
}

/// What stands between each pair of `mark`, outside of `code` if asked.
fn between<'a>(line: &'a str, mark: &'a str) -> impl Iterator<Item = &'a str> {
    line.split(mark).skip(1).step_by(2)
}

/// As the web pages of the repository make it out of a heading.
fn anchor(heading: &str) -> String {
    let kept = heading.to_lowercase();
    kept.chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c)).map(|c| if c == ' ' { '-' } else { c }).collect()
}

#[test]
fn links_and_pictures_lead_somewhere() {
    let (all, dir) = (chapters(), root().join("docs/guide"));
    let screens = fs::read_to_string(root().join("design/screens/index.json")).unwrap();
    let anchors: BTreeMap<_, BTreeSet<String>> =
        all.iter().map(|(f, t)| (f.as_str(), lines(t).map(|l| anchor(l.0)).collect())).collect();
    let (mut bad, mut linked, mut pictures) = (Vec::new(), BTreeSet::from(["README.md"]), 0);
    for (file, text) in &all {
        for (_, n, line) in lines(text) {
            for (i, _) in line.match_indices("](") {
                let to = line[i + 2..].split(')').next().unwrap();
                let is_picture = line[..i].rfind('[').is_some_and(|b| line[..b].ends_with('!'));
                let mut wrong = |why: &str| bad.push(format!("{file}:{n}: {to}: {why}"));
                if to.starts_with("https://") {
                    continue;
                }
                let (path, place) = to.split_once('#').unwrap_or((to, ""));
                let path = if path.is_empty() { file } else { path };
                if !dir.join(path).is_file() {
                    wrong("no such file");
                } else if is_picture {
                    pictures += 1;
                    // Drawings only, and only those that are drawn anew with
                    // every change of a screen.
                    let id = path.strip_prefix("../../design/screens/").and_then(|p| p.strip_suffix(".png"));
                    let is_sheet = path.starts_with("../../design/sheets/");
                    if !is_sheet && !id.is_some_and(|id| screens.contains(&format!("\"id\": \"{id}\""))) {
                        wrong("not a picture of the design");
                    }
                } else if let Some(there) = anchors.get(path) {
                    linked.insert(all.get_key_value(path).unwrap().0);
                    if !place.is_empty() && !there.contains(place) {
                        wrong("no such heading");
                    }
                } else if !place.is_empty() {
                    let other = fs::read_to_string(dir.join(path)).unwrap();
                    if !path.ends_with(".md") || !lines(&other).any(|l| anchor(l.0) == place) {
                        wrong("no such heading there");
                    }
                }
            }
        }
    }
    bad.extend(all.keys().filter(|f| !linked.contains(f.as_str())).map(|f| format!("nothing leads to {f}")));
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
    assert!(pictures > 20, "{pictures}");
}

#[test]
fn bold_words_stand_on_a_screen() {
    let words: BTreeSet<_> = words().into_values().flatten().collect();
    // One chapter is about a page of the website, not of the device.
    let page =
        ["html", "js"].map(|e| fs::read_to_string(root().join("site/install/install").with_extension(e)).unwrap());
    let on_page = |b: &str| page.iter().any(|p| p.contains(&format!(">{b}<")) || p.contains(&format!("\"{b}\"")));
    let (mut bad, mut count) = (Vec::new(), 0);
    for (file, text) in chapters() {
        for (_, n, line) in lines(&text) {
            assert!(line.matches("**").count() % 2 == 0, "{file}:{n}: a bold text ends in another line");
            for b in between(line, "**") {
                count += 1;
                if !words.contains(b) && !(file == "install.md" && on_page(b)) {
                    bad.push(format!("{file}:{n}: {b}"));
                }
            }
        }
    }
    assert!(bad.is_empty(), "not in strings.rs:\n{}", bad.join("\n"));
    assert!(count > 200, "{count}");
}

#[test]
fn letters_are_those_of_the_menus() {
    let words = words();
    let screens = root().join("crates/hand-apps/src/screens");
    let mut all: BTreeMap<String, _> = BTreeMap::new();
    for f in ["", "games"].iter().flat_map(|d| fs::read_dir(screens.join(d)).unwrap()) {
        let f = f.unwrap().path();
        if f.is_file() {
            let name = f.strip_prefix(&screens).unwrap().with_extension("").to_str().unwrap().replace('\\', "/");
            all.insert(name, menus(&f, &words));
        }
    }
    let text: BTreeSet<_> = EN.text_menu.iter().map(|w| (*w).to_owned()).zip(hand_apps::shell::TEXT_LETTERS).collect();
    assert!(all["calendar"].contains(&("Week".into(), 'W')) && all["notes"].contains(&("Private".into(), 'P')));
    let (mut bad, mut count) = (Vec::new(), 0);
    for (file, chapter) in chapters() {
        for (heading, n, line) in lines(&chapter) {
            let own = files(heading);
            let there: BTreeSet<_> = match own {
                [] => all.values().flatten().chain(&text).collect(),
                own => own.iter().flat_map(|f| &all[*f]).chain(&text).collect(),
            };
            let cells: Vec<_> = line.split('|').map(str::trim).collect();
            for (i, _) in line.match_indices("`sym` `") {
                let key = line[i + 7..].split('`').next().unwrap();
                let mut c = key.chars();
                let (Some(letter), None) = (c.next(), c.next()) else { continue };
                count += 1;
                // The letter belongs to the first bold words behind it, in a
                // table and in a sentence.
                let label = match cells.as_slice() {
                    ["", _, what, ..] => between(what, "**").next(),
                    _ => between(&line[i..], "**").next(),
                };
                if !label.is_some_and(|l| there.contains(&(l.to_owned(), letter))) {
                    bad.push(format!("{file}:{n}: sym {letter}: {}", label.unwrap_or("no words")));
                }
            }
        }
    }
    assert!(bad.is_empty(), "not in the menus:\n{}", bad.join("\n"));
    assert!(count > 40, "{count}");
}

#[test]
fn every_app_has_its_part() {
    let all = chapters();
    let headings: BTreeSet<_> = all.values().flat_map(|t| lines(t)).map(|l| l.0).collect();
    for app in EN.apps.iter().filter(|a| !["Settings", "Rune"].contains(a)) {
        assert!(headings.contains(app), "{app}");
    }
}

/// Whoever builds something takes it out of the list, and whoever hides
/// something puts it there.
#[test]
fn what_is_not_built_is_in_the_list() {
    let mut device = Bare::new(&EN, "");
    device.audio = true;
    // Those of the keys; the screen has none.
    device.lights = true;
    // It listens, and sends nothing.
    device.radios[Radio::Mesh as usize] = Some(false);
    // It has its program, which comes with the Rune image.
    device.motion.works = true;
    // The firmware has this one, and without it there would be no terminal.
    device.radios[Radio::Wifi as usize] = Some(false);
    let mut names = vec![
        (Feature::App(Id::Recorder), EN.recorder),
        (Feature::App(Id::Messages), EN.messages),
        (Feature::Act(Action::Sleep), EN.sleep),
        (Feature::Act(Action::StorageMode), EN.storage_mode),
        (Feature::Usb(UsbUse::CardReader), EN.usb_uses[2].0),
        (Feature::Request(Request::EjectCard), EN.eject),
        (Feature::Request(Request::LookForUpdate), EN.pages[10]),
        (Feature::Request(Request::SaveCrash), EN.save_to_card),
        (Feature::Request(Request::SaveTest), EN.save_to_card),
        // Of the many that only the pictures show, these.
        (Feature::Planned, EN.send_by_mesh),
        // Until the radio of the mesh sends.
        (Feature::Pref(Pref::Region), EN.region_head),
        (Feature::App(Id::MeshRadio), EN.region_head),
        (Feature::App(Id::MeshNode), EN.region_head),
        (Feature::App(Id::MeshLink), EN.region_head),
        (Feature::App(Id::ChannelAdd), EN.region_head),
        (Feature::Pref(Pref::LookForUpdates), EN.updates[0].name),
        (Feature::Pref(Pref::EarlyVersions), EN.updates[1].name),
        // Only a firmware with the feature `bluetooth` has it.
        (Feature::Pref(Pref::KeyLayout), EN.keys[5].name),
    ];
    for id in Id::ALL {
        let known = names.iter().any(|n| n.0 == Feature::App(*id));
        assert!(known || device.built(Feature::App(*id)), "{id:?} is hidden: name it here and in the guide");
    }
    for p in Pref::ALL {
        let known = names.iter().any(|n| n.0 == Feature::Pref(p));
        assert!(known || device.built(Feature::Pref(p)), "{p:?} is hidden: name it here and in the guide");
    }
    let chapter = &chapters()["not-yet.md"];
    let listed: BTreeSet<_> = lines(chapter)
        .filter(|l| l.0 == "What the device does not show yet" && l.2.starts_with('|'))
        .filter_map(|l| l.2.split('|').nth(1))
        .flat_map(|cell| between(cell, "**"))
        .collect();
    names.retain(|n| !device.built(n.0));
    let hidden: BTreeSet<_> = names.iter().map(|n| n.1).collect();
    assert_eq!(listed, hidden, "the guide, and Device::built in bare.rs");
}
