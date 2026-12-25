//! Everything a context knows about its items, as plain data.

use std::format;
use std::string::{String, ToString};
use std::vec::Vec;

use crate::compile::meta::{AssociatedKind, DocArgument, DocType, Kind};
use crate::compile::context::ContextMeta;
use crate::hash::Hash;
use crate::Context;

/// One item.
#[derive(Debug, Clone, Default)]
pub struct Entry {
    /// What it is.
    pub kind: &'static str,
    /// Its path.
    pub path: String,
    /// Path of the type or trait it belongs to.
    pub of: String,
    /// The trait through which a type has it.
    pub from_trait: String,
    /// Names of the arguments.
    pub args: Option<Vec<String>>,
    /// What comes back; empty if not known.
    pub returns: String,
    /// For protocols: the name.
    pub protocol: String,
    /// Reason not to use it any more.
    pub deprecated: String,
    /// The text.
    pub docs: Vec<String>,
}

fn path(c: &Context, hash: Hash) -> String {
    c.lookup_meta_by_hash(hash).find_map(|m| m.item.as_ref()).map(|i| i.to_string()).unwrap_or_default()
}

fn ty(c: &Context, t: Hash, generics: &[DocType]) -> String {
    if t == Hash::EMPTY {
        return String::new();
    }
    let p = path(c, t);
    let name = p.rsplit("::").next().unwrap_or("").to_string();
    let g: Vec<String> = generics.iter().map(|g| ty(c, g.base, &g.generics)).collect();
    if g.is_empty() || g.iter().all(|g| g.is_empty()) { name } else { format!("{name}<{}>", g.join(", ")) }
}

fn entry(c: &Context, m: &ContextMeta) -> Option<Entry> {
    let mut e = Entry { path: m.item.as_ref()?.to_string(), ..Entry::default() };
    e.docs = m.docs.lines().iter().map(|l| l.to_string()).collect();
    e.deprecated = m.deprecated.as_deref().unwrap_or("").to_string();
    e.kind = match &m.kind {
        Kind::Type { .. } => "type",
        Kind::Struct { enum_hash, .. } if *enum_hash != Hash::EMPTY => "variant",
        Kind::Struct { .. } => "struct",
        Kind::Enum { .. } => "enum",
        Kind::Macro => "macro",
        Kind::Const => "const",
        Kind::Module => "module",
        Kind::Trait => "trait",
        Kind::Function { associated, trait_hash, signature, container, .. } => {
            let args = |a: &DocArgument| a.name.to_string();
            e.args = signature.arguments.as_deref().map(|a| a.iter().map(args).collect());
            e.returns = ty(c, signature.return_type.base, &signature.return_type.generics);
            e.of = container.map(|h| path(c, h)).unwrap_or_default();
            e.from_trait = trait_hash.map(|h| path(c, h)).unwrap_or_default();
            match associated {
                None => "function",
                Some(AssociatedKind::Instance(_)) => "method",
                Some(AssociatedKind::Protocol(p)) => { e.protocol = p.name.to_string(); "protocol" }
                Some(AssociatedKind::FieldFn(p, f)) => { e.protocol = format!("{} {f}", p.name); "field" }
                Some(AssociatedKind::IndexFn(p, i)) => { e.protocol = format!("{} {i}", p.name); "field" }
            }
        }
        _ => "other",
    };
    Some(e)
}

/// All items.
pub fn entries(c: &Context) -> Vec<Entry> {
    c.iter_meta().filter_map(|m| entry(c, m)).collect()
}
