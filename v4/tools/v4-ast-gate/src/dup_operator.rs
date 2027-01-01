use std::collections::HashSet;
use std::path::Path;

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use quote::ToTokens;
use syn::visit::{self, Visit};

use crate::common::{has_cfg_test, visit_target_rs_files, Violation};

const BANNED_FN_NAMES: &[&str] = &[
    "find_rule",
    "eval_pla",
    "transition_reduce",
    "lookup_unique",
    "retry_backoff",
];

const MIN_BODY_TOKENS: usize = 12;
const JACCARD_THRESHOLD: f64 = 0.75;

struct FnRecord {
    path: String,
    name: String,
    line: usize,
    shingles: HashSet<String>,
}

pub fn check_dup_operators(root: &Path) -> Vec<Violation> {
    let mut violations = Vec::new();
    let mut records = Vec::new();
    visit_target_rs_files(root, |rel, file| {
        let mut visitor = FnCollector {
            path: rel,
            records: &mut records,
            violations: &mut violations,
        };
        visitor.visit_file(file);
    });
    compare_records(&records, &mut violations);
    violations
}

#[cfg(test)]
fn collect_from_source(
    rel: &str,
    content: &str,
    records: &mut Vec<FnRecord>,
    violations: &mut Vec<Violation>,
) {
    let Ok(file) = syn::parse_file(content) else {
        return;
    };
    let mut visitor = FnCollector {
        path: rel,
        records,
        violations,
    };
    visitor.visit_file(&file);
}

fn compare_records(records: &[FnRecord], violations: &mut Vec<Violation>) {
    for i in 0..records.len() {
        for j in (i + 1)..records.len() {
            let a = &records[i];
            let b = &records[j];
            let sim = jaccard(&a.shingles, &b.shingles);
            if sim >= JACCARD_THRESHOLD {
                violations.push(Violation {
                    check: "dup_operator".to_string(),
                    code: "NEAR_DUPLICATE_OPERATOR".to_string(),
                    path: b.path.clone(),
                    line: b.line,
                    message: format!(
                        "`{}` is near-duplicate of `{}` at {}:{} (jaccard={sim:.3} >= {JACCARD_THRESHOLD})",
                        b.name, a.name, a.path, a.line
                    ),
                });
            }
        }
    }
}

fn jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    let inter = a.intersection(b).count();
    let union = a.len() + b.len() - inter;
    if union == 0 {
        0.0
    } else {
        inter as f64 / union as f64
    }
}

fn flatten_tokens(stream: TokenStream, out: &mut Vec<String>) {
    for tree in stream {
        match tree {
            TokenTree::Group(group) => {
                let (open, close) = match group.delimiter() {
                    Delimiter::Parenthesis => ("(", ")"),
                    Delimiter::Brace => ("{", "}"),
                    Delimiter::Bracket => ("[", "]"),
                    Delimiter::None => ("", ""),
                };
                if !open.is_empty() {
                    out.push(open.to_string());
                }
                flatten_tokens(group.stream(), out);
                if !close.is_empty() {
                    out.push(close.to_string());
                }
            }
            TokenTree::Ident(ident) => out.push(ident.to_string()),
            TokenTree::Punct(punct) => out.push(punct.as_char().to_string()),
            TokenTree::Literal(_) => out.push("LIT".to_string()),
        }
    }
}

fn build_shingles(block: &syn::Block) -> Option<HashSet<String>> {
    let mut tokens = Vec::new();
    flatten_tokens(block.to_token_stream(), &mut tokens);
    if tokens.len() < MIN_BODY_TOKENS {
        return None;
    }
    let shingles = tokens
        .windows(3)
        .map(|w| format!("{}\x1f{}\x1f{}", w[0], w[1], w[2]))
        .collect();
    Some(shingles)
}

struct FnCollector<'a> {
    path: &'a str,
    records: &'a mut Vec<FnRecord>,
    violations: &'a mut Vec<Violation>,
}

impl FnCollector<'_> {
    fn record_fn(&mut self, ident: &syn::Ident, block: &syn::Block) {
        let name = ident.to_string();
        let line = ident.span().start().line;
        if BANNED_FN_NAMES.contains(&name.as_str()) {
            self.violations.push(Violation {
                check: "dup_operator".to_string(),
                code: "BANNED_OPERATOR_REIMPL".to_string(),
                path: self.path.to_string(),
                line,
                message: format!(
                    "local reimplementation `{name}` is banned; reuse `pipeline_runtime::operators`"
                ),
            });
        }
        if let Some(shingles) = build_shingles(block) {
            self.records.push(FnRecord {
                path: self.path.to_string(),
                name,
                line,
                shingles,
            });
        }
    }
}

impl<'ast> Visit<'ast> for FnCollector<'_> {
    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        visit::visit_item_mod(self, node);
    }

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        visit::visit_item_impl(self, node);
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        self.record_fn(&node.sig.ident, &node.block);
        visit::visit_item_fn(self, node);
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        self.record_fn(&node.sig.ident, &node.block);
        visit::visit_impl_item_fn(self, node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catches_banned_find_rule_and_near_duplicate_bodies() {
        let src = r#"
pub fn find_rule(a: i32, b: i32) -> i32 {
    let x = a.saturating_add(b);
    let y = x.saturating_mul(2);
    y.saturating_sub(1)
}

pub fn other_copy(a: i32, b: i32) -> i32 {
    let x = a.saturating_add(b);
    let y = x.saturating_mul(3);
    y.saturating_sub(1)
}
"#;
        let mut records = Vec::new();
        let mut violations = Vec::new();
        collect_from_source("operators/demo/src/lib.rs", src, &mut records, &mut violations);
        compare_records(&records, &mut violations);

        let codes: Vec<&str> = violations.iter().map(|v| v.code.as_str()).collect();
        assert!(codes.contains(&"BANNED_OPERATOR_REIMPL"), "codes={codes:?}");
        assert!(codes.contains(&"NEAR_DUPLICATE_OPERATOR"), "codes={codes:?}");
    }
}
