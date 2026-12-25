//! Categorized official Typst symbol catalog sourced from `codex::SYM`.

use codex::{Def, Module};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct SymbolItem {
    pub name: String,
    pub codepoint: u32,
    pub utf8: String,
    pub category: &'static str,
    pub shorthand: Option<String>,
}

/// Build the flat categorized list of all single-codepoint symbols in `codex::SYM`.
pub fn build_catalog() -> Vec<SymbolItem> {
    let mut items = Vec::new();
    walk_module(codex::SYM, "", &mut items);
    items.sort_by(|a, b| a.category.cmp(b.category).then_with(|| a.name.cmp(&b.name)));
    items
}

fn walk_module(module: Module, prefix: &str, out: &mut Vec<SymbolItem>) {
    for (name, binding) in module.iter() {
        let full = if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}.{name}")
        };
        match binding.def {
            Def::Module(nested) => walk_module(nested, &full, out),
            Def::Symbol(sym) => {
                for (modifiers, value, _deprecation) in sym.variants() {
                    let mut chars = value.chars();
                    let Some(ch) = chars.next() else { continue };
                    if chars.next().is_some() {
                        continue;
                    }
                    let mod_str = modifiers.as_str();
                    let sym_path = if mod_str.is_empty() {
                        full.clone()
                    } else {
                        format!("{full}.{mod_str}")
                    };
                    let category = categorize(&sym_path);
                    let shorthand = known_shorthand(&sym_path).map(str::to_string);
                    out.push(SymbolItem {
                        name: sym_path,
                        codepoint: ch as u32,
                        utf8: ch.to_string(),
                        category,
                        shorthand,
                    });
                }
            }
        }
    }
}

fn categorize(name: &str) -> &'static str {
    let base = name.split('.').next().unwrap_or(name);
    let lower = base.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "alpha"
            | "beta"
            | "gamma"
            | "delta"
            | "epsilon"
            | "zeta"
            | "eta"
            | "theta"
            | "iota"
            | "kappa"
            | "lambda"
            | "mu"
            | "nu"
            | "xi"
            | "omicron"
            | "pi"
            | "rho"
            | "sigma"
            | "tau"
            | "upsilon"
            | "phi"
            | "chi"
            | "psi"
            | "omega"
    ) {
        return "greek";
    }
    if name.starts_with("arrow")
        || name.starts_with("chevron")
        || name.contains("harpoon")
        || name.starts_with("arrows")
    {
        return "arrows";
    }
    if matches!(
        base,
        "plus" | "minus" | "times" | "div" | "dot" | "integral" | "sum" | "product"
            | "diff" | "nabla" | "sqrt" | "cbrt" | "ast" | "star" | "xor" | "and" | "or"
            | "not" | "union" | "sect" | "inter" | "join" | "compose" | "slash"
    ) {
        return "operators";
    }
    if matches!(
        base,
        "eq" | "lt" | "gt" | "approx" | "equiv" | "prop" | "tilde" | "subset" | "supset"
            | "in" | "prec" | "succ" | "perp" | "parallel" | "sim" | "cong" | "asymp"
    ) {
        return "relations";
    }
    if matches!(
        base,
        "forall" | "exists" | "emptyset" | "qed" | "therefore" | "because" | "implies"
            | "iff" | "top" | "bot" | "tack" | "models" | "oo" | "aleph" | "beth"
    ) {
        return "logic";
    }
    "misc"
}

fn known_shorthand(name: &str) -> Option<&'static str> {
    match name {
        "arrow.r" => Some("->"),
        "arrow.l" => Some("<-"),
        "arrow.l.r" => Some("<->"),
        "arrow.r.double" => Some("=>"),
        "arrow.l.r.double" => Some("<=>"),
        "arrow.r.bar" => Some("|->"),
        "lt.eq" => Some("<="),
        "gt.eq" => Some(">="),
        "eq.not" => Some("!="),
        "dots.h" => Some("..."),
        _ => None,
    }
}

pub fn catalog_json() -> String {
    let items = build_catalog();
    serde_json::to_string(&items).unwrap_or_else(|_| "[]".to_string())
}
