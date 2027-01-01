//! Makes the tables of `languages/*.po`. Whatever is not translated stays
//! English, so a new word never stops a build; `cargo xtask words` lists them.
#[allow(dead_code)]
#[path = "src/make.rs"]
mod make;

use std::path::Path;
use std::{env, fs};

fn main() {
    println!("cargo::rerun-if-changed=src/make.rs");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = env::var("OUT_DIR").expect("cargo sets it");
    println!("cargo::rerun-if-changed={}", root.join(make::ENGLISH).display());
    let read = |p: &Path| fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    let words = make::english(&read(&root.join(make::ENGLISH))).unwrap_or_else(|e| panic!("{}: {e}", make::ENGLISH));
    for code in make::LANGUAGES {
        let file = root.join(make::FOLDER).join(format!("{code}.po"));
        println!("cargo::rerun-if-changed={}", file.display());
        let po = make::Po::read(&read(&file)).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        fs::write(Path::new(&out).join(format!("{code}.words")), make::table(code, &words, &po)).expect("a table");
    }
}
