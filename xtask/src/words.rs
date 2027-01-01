//! `cargo xtask words`: the languages of the screens. English is a list in
//! the source; the others are the files in `languages`, as translators know
//! them. A word that somebody adds to the list stays English in the others
//! until it is translated: that is told here and stops nothing.

use anyhow::{Context, anyhow, bail, ensure};
use hand_languages::make::{ENGLISH, FOLDER, LANGUAGES, Po, Word, english, texts};
use std::fs;
use std::path::{Path, PathBuf};

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap_or(Path::new("."))
}

fn read(path: &Path) -> anyhow::Result<String> {
    fs::read_to_string(path).with_context(|| path.display().to_string())
}

pub fn run(args: &[&str]) -> anyhow::Result<()> {
    match args {
        [] => update(),
        ["--check"] => {
            let (lacks, wrong) = check()?;
            lacks.iter().for_each(|l| println!("warning: {l}"));
            wrong.iter().for_each(|l| println!("wrong: {l}"));
            ensure!(wrong.is_empty(), "{} translations cannot stand for their text", wrong.len());
            Ok(())
        }
        ["--tables", to] => tables(Path::new(to)).map(|_| ()),
        _ => bail!("cargo xtask words [--check | --tables FOLDER]"),
    }
}

/// Its two letters, its file and what is in it.
type Language = (&'static str, PathBuf, Po);

/// The words of the program, and each language.
fn all() -> anyhow::Result<(Vec<Word>, Vec<Language>)> {
    let words = english(&read(&root().join(ENGLISH))?).map_err(|e| anyhow!("{ENGLISH}: {e}"))?;
    let file = |code: &'static str| {
        let path = root().join(FOLDER).join(format!("{code}.po"));
        let po = Po::read(&read(&path)?).map_err(|e| anyhow!("{}: {e}", path.display()))?;
        Ok((code, path, po))
    };
    Ok((words, LANGUAGES.into_iter().map(file).collect::<anyhow::Result<_>>()?))
}

/// Brings the files to the words of the source, and says what they lack.
fn update() -> anyhow::Result<()> {
    let (words, all) = all()?;
    for (code, path, po) in all {
        let new = po.updated(&words);
        fs::write(&path, new.write(&words)).with_context(|| path.display().to_string())?;
        for e in new.entries.iter().filter(|e| e.text.is_empty() || e.is_old) {
            println!("{code}: {} {} {:?}", if e.is_old { "changed:" } else { "new:" }, e.key, e.english);
        }
        println!("{code}: {} texts", new.entries.len());
    }
    Ok(())
}

/// What the languages lack, which is shown in English then; and what they have
/// that cannot stand in the place of the English text.
pub fn check() -> anyhow::Result<(Vec<String>, Vec<String>)> {
    let (words, all) = all()?;
    let (mut lacks, mut wrong) = (Vec::new(), Vec::new());
    for (code, _, po) in &all {
        for w in words.iter().zip(texts(&words, po)).filter(|(_, t)| t.is_none()).map(|(w, _)| w) {
            lacks.push(format!("{code} lacks {} {:?}", w.key(), w.text));
        }
        let bad = |e: &&hand_languages::make::Entry| {
            !e.text.is_empty() && !e.is_old && !hand_words::fits(&e.english, &e.text)
        };
        wrong.extend(po.entries.iter().filter(bad).map(|e| format!("{code}: {} {:?}", e.key, e.text)));
    }
    Ok((lacks, wrong))
}

/// The tables for `tools/rune_image.py`, each as `de.words`.
pub fn tables(to: &Path) -> anyhow::Result<&Path> {
    fs::create_dir_all(to)?;
    for (code, table) in hand_languages::TABLES {
        fs::write(to.join(format!("{code}.words")), table)?;
    }
    Ok(to)
}
