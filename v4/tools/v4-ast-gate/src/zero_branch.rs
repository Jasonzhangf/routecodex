use std::path::Path;

use syn::visit::{self, Visit};
use syn::{Expr, ExprMethodCall};

use crate::common::{collect_target_rs_files, has_cfg_test, Allowlist, Violation};

const CIRCUIT_PURE_MARKER: &str = concat!("// @chip:", "circuit-pure");

pub fn check_zero_branch(root: &Path, allowlist: &Allowlist) -> (usize, Vec<Violation>) {
    let files = collect_target_rs_files(root);
    let mut checked = 0usize;
    let mut violations = Vec::new();

    for (rel, path) in files {
        if allowlist.is_allowed(&rel) {
            continue;
        }
        checked += 1;
        let Ok(content) = crate::fs_io::read_text(&path) else {
            violations.push(Violation {
                check: "zero_branch".to_string(),
                code: "READ_ERROR".to_string(),
                path: rel,
                line: 1,
                message: "failed to read Rust source file".to_string(),
            });
            continue;
        };
        check_source(&rel, &content, &mut violations);
    }

    (checked, violations)
}

pub fn check_source(rel: &str, content: &str, violations: &mut Vec<Violation>) {
    if !content.contains(CIRCUIT_PURE_MARKER) {
        violations.push(Violation {
            check: "zero_branch".to_string(),
            code: "MISSING_CIRCUIT_PURE_MARKER".to_string(),
            path: rel.to_string(),
            line: 1,
            message: format!("non-shell source file must contain `{CIRCUIT_PURE_MARKER}`"),
        });
    }

    let file = match syn::parse_file(content) {
        Ok(parsed) => parsed,
        Err(err) => {
            violations.push(Violation {
                check: "zero_branch".to_string(),
                code: "PARSE_ERROR".to_string(),
                path: rel.to_string(),
                line: err.span().start().line,
                message: format!("failed to parse Rust file: {err}"),
            });
            return;
        }
    };

    let mut visitor = ZeroBranchVisitor {
        path: rel,
        violations,
    };
    visitor.visit_file(&file);
}

struct ZeroBranchVisitor<'a> {
    path: &'a str,
    violations: &'a mut Vec<Violation>,
}

impl ZeroBranchVisitor<'_> {
    fn push(&mut self, code: &str, line: usize, message: &str) {
        self.violations.push(Violation {
            check: "zero_branch".to_string(),
            code: code.to_string(),
            path: self.path.to_string(),
            line,
            message: message.to_string(),
        });
    }
}

fn receiver_has_iter(expr: &Expr) -> bool {
    let mut cur = expr;
    loop {
        match cur {
            Expr::MethodCall(call) => {
                let name = call.method.to_string();
                if name == "iter" || name == "iter_mut" || name == "into_iter" {
                    return true;
                }
                cur = &call.receiver;
            }
            Expr::Paren(paren) => cur = &paren.expr,
            Expr::Reference(rf) => cur = &rf.expr,
            _ => return false,
        }
    }
}

impl<'ast> Visit<'ast> for ZeroBranchVisitor<'_> {
    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        visit::visit_item_mod(self, node);
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        visit::visit_item_fn(self, node);
    }

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        visit::visit_item_impl(self, node);
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        visit::visit_impl_item_fn(self, node);
    }

    fn visit_expr_if(&mut self, node: &'ast syn::ExprIf) {
        self.push(
            "HANDWRITTEN_IF",
            node.if_token.span.start().line,
            "handwritten `if` / `if let` is forbidden in circuit-pure code",
        );
        visit::visit_expr_if(self, node);
    }

    fn visit_expr_match(&mut self, node: &'ast syn::ExprMatch) {
        self.push(
            "HANDWRITTEN_MATCH",
            node.match_token.span.start().line,
            "handwritten `match` is forbidden in circuit-pure code",
        );
        visit::visit_expr_match(self, node);
    }

    fn visit_expr_for_loop(&mut self, node: &'ast syn::ExprForLoop) {
        self.push(
            "HANDWRITTEN_FOR",
            node.for_token.span.start().line,
            "handwritten `for` loop is forbidden in circuit-pure code",
        );
        visit::visit_expr_for_loop(self, node);
    }

    fn visit_expr_while(&mut self, node: &'ast syn::ExprWhile) {
        self.push(
            "HANDWRITTEN_WHILE",
            node.while_token.span.start().line,
            "handwritten `while` / `while let` loop is forbidden in circuit-pure code",
        );
        visit::visit_expr_while(self, node);
    }

    fn visit_expr_loop(&mut self, node: &'ast syn::ExprLoop) {
        self.push(
            "HANDWRITTEN_LOOP",
            node.loop_token.span.start().line,
            "handwritten `loop` is forbidden in circuit-pure code",
        );
        visit::visit_expr_loop(self, node);
    }

    fn visit_expr_method_call(&mut self, node: &'ast ExprMethodCall) {
        let method = node.method.to_string();
        if (method == "find" || method == "any" || method == "position")
            && receiver_has_iter(&node.receiver)
        {
            self.push(
                "HANDWRITTEN_ITER_SEARCH",
                node.method.span().start().line,
                &format!("`.iter().{method}(...)` is forbidden in circuit-pure code"),
            );
        }
        visit::visit_expr_method_call(self, node);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catches_if_match_iter_find_and_ignores_cfg_test() {
        let src = format!(
            "{CIRCUIT_PURE_MARKER}\n{}",
            r#"pub fn bad(xs: &[i32]) -> Option<&i32> {
    if xs.is_empty() {
        return None;
    }
    match xs.len() {
        0 => None,
        _ => xs.iter().find(|v| **v == 1),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn ok_in_test() {
        if true {
            let _ = [1].iter().any(|x| *x == 1);
        }
    }
}
"#
        );
        let mut violations = Vec::new();
        check_source("operators/demo/src/lib.rs", &src, &mut violations);
        let codes: Vec<&str> = violations.iter().map(|v| v.code.as_str()).collect();
        assert!(codes.contains(&"HANDWRITTEN_IF"), "codes={codes:?}");
        assert!(codes.contains(&"HANDWRITTEN_MATCH"), "codes={codes:?}");
        assert!(codes.contains(&"HANDWRITTEN_ITER_SEARCH"), "codes={codes:?}");
        assert_eq!(violations.len(), 3, "violations={violations:?}");
    }

    #[test]
    fn flags_missing_circuit_pure_marker() {
        let mut violations = Vec::new();
        check_source("operators/demo/src/lib.rs", "pub fn pure() {}\n", &mut violations);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].code, "MISSING_CIRCUIT_PURE_MARKER");
    }
}
