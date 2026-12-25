//! Prints what Rune's modules say about themselves. `cargo xtask reference
//! rune` builds it with a copy of Rune to which `export.rs` was added.
fn main() {
    let context = rune::Context::with_default_modules().expect("the modules");
    let mut all = rune::export::entries(&context);
    // What traits give to a type is described with the trait.
    all.retain(|e| e.from_trait.is_empty() && e.protocol.is_empty() && !e.path.is_empty() && e.path != "{root}");
    all.sort_by(|a, b| (&a.path, a.kind).cmp(&(&b.path, b.kind)));
    all.dedup_by(|a, b| a.path == b.path && a.kind == b.kind);
    for e in all {
        println!("=== {} {}", e.kind, e.path.trim_start_matches("::"));
        if let Some(args) = e.args {
            println!("args {}", args.join(", "));
        }
        if !e.returns.is_empty() && e.returns != "Tuple" {
            println!("gives {}", e.returns);
        }
        if !e.deprecated.is_empty() {
            println!("old {}", e.deprecated);
        }
        for line in e.docs {
            println!("| {}", line.strip_prefix(' ').unwrap_or(&line).trim_end());
        }
    }
}
