use std::path::Path;

use syn::visit::{self, Visit};
use syn::{Attribute, ImplItem, Type, Visibility};

use crate::common::{has_cfg_test, visit_target_rs_files, Violation};

const SEALED_TYPES: &[&str] = &[
    "ConfigManifest",
    "ServerSupervisor",
    "HandoffLease",
    "WsSession",
    "ProviderHealth",
    "ActiveKeySlot",
    "RequestExecution",
    "ProviderAttempt",
    "ResponseDelivery",
    "ErrorSettlement",
    "SealedError06Terminal",
    "DispatchAuth",
    "SealedState",
    "SealedId",
    "ProviderId",
    "ServerId",
    "RequestId",
    "AttemptId",
];

const NO_PUB_NEW_TYPES: &[&str] = &["DispatchAuth", "SealedState"];
const FORBIDDEN_DERIVES: &[&str] = &["Deserialize", "Default"];

pub fn check_sealed_ontology(root: &Path) -> Vec<Violation> {
    let mut violations = Vec::new();
    visit_target_rs_files(root, |rel, file| {
        let mut visitor = SealedVisitor {
            path: rel,
            violations: &mut violations,
        };
        visitor.visit_file(file);
    });
    violations
}

#[cfg(test)]
pub fn check_source(rel: &str, content: &str, violations: &mut Vec<Violation>) {
    let Ok(file) = syn::parse_file(content) else {
        return;
    };
    let mut visitor = SealedVisitor {
        path: rel,
        violations,
    };
    visitor.visit_file(&file);
}

fn type_ident_name(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(tp) => tp.path.segments.last().map(|s| s.ident.to_string()),
        _ => None,
    }
}

fn forbidden_derives(attrs: &[Attribute]) -> Result<Vec<(String, usize)>, (usize, String)> {
    let mut found = Vec::new();
    for attr in attrs {
        if !attr.path().is_ident("derive") {
            continue;
        }
        let paths = attr
            .parse_args_with(
                syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
            )
            .map_err(|err| {
                let line = attr
                    .path()
                    .segments
                    .last()
                    .map(|s| s.ident.span().start().line)
                    .unwrap_or(1);
                (line, format!("failed to parse #[derive(...)]: {err}"))
            })?;
        for path in paths {
            if let Some(seg) = path.segments.last() {
                let name = seg.ident.to_string();
                if FORBIDDEN_DERIVES.contains(&name.as_str()) {
                    found.push((name, seg.ident.span().start().line));
                }
            }
        }
    }
    Ok(found)
}

struct SealedVisitor<'a> {
    path: &'a str,
    violations: &'a mut Vec<Violation>,
}

impl SealedVisitor<'_> {
    fn push(&mut self, code: &str, line: usize, message: String) {
        self.violations.push(Violation {
            check: "sealed_ontology".to_string(),
            code: code.to_string(),
            path: self.path.to_string(),
            line,
            message,
        });
    }

    fn check_derives(&mut self, name: &str, attrs: &[Attribute]) {
        match forbidden_derives(attrs) {
            Ok(derives) => {
                for (derive_name, line) in derives {
                    self.push(
                        "SEALED_FORBIDDEN_DERIVE",
                        line,
                        format!("sealed type `{name}` must not derive `{derive_name}`"),
                    );
                }
            }
            Err((line, message)) => {
                self.push(
                    "SEALED_DERIVE_PARSE_ERROR",
                    line,
                    format!("sealed type `{name}`: {message}"),
                );
            }
        }
    }
}

impl<'ast> Visit<'ast> for SealedVisitor<'_> {
    fn visit_item_mod(&mut self, node: &'ast syn::ItemMod) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        visit::visit_item_mod(self, node);
    }

    fn visit_item_struct(&mut self, node: &'ast syn::ItemStruct) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        let name = node.ident.to_string();
        if SEALED_TYPES.contains(&name.as_str()) {
            self.check_derives(&name, &node.attrs);
            for field in &node.fields {
                if !matches!(field.vis, Visibility::Inherited) {
                    let line = field
                        .ident
                        .as_ref()
                        .map(|id| id.span().start().line)
                        .unwrap_or_else(|| node.ident.span().start().line);
                    let fname = field
                        .ident
                        .as_ref()
                        .map(|id| id.to_string())
                        .unwrap_or_else(|| "<tuple>".to_string());
                    self.push(
                        "SEALED_PUBLIC_FIELD",
                        line,
                        format!("sealed type `{name}` field `{fname}` must be strictly private"),
                    );
                }
            }
        }
        visit::visit_item_struct(self, node);
    }

    fn visit_item_enum(&mut self, node: &'ast syn::ItemEnum) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        let name = node.ident.to_string();
        if SEALED_TYPES.contains(&name.as_str()) {
            self.check_derives(&name, &node.attrs);
        }
        visit::visit_item_enum(self, node);
    }

    fn visit_item_impl(&mut self, node: &'ast syn::ItemImpl) {
        if has_cfg_test(&node.attrs) {
            return;
        }
        let Some(type_name) = type_ident_name(&node.self_ty) else {
            return;
        };
        if !SEALED_TYPES.contains(&type_name.as_str()) {
            return;
        }
        if let Some((_, trait_path, _)) = &node.trait_ {
            if let Some(seg) = trait_path.segments.last() {
                let trait_name = seg.ident.to_string();
                if FORBIDDEN_DERIVES.contains(&trait_name.as_str()) {
                    self.push(
                        "SEALED_FORBIDDEN_IMPL",
                        seg.ident.span().start().line,
                        format!("sealed type `{type_name}` must not implement `{trait_name}`"),
                    );
                }
            }
        }
        if NO_PUB_NEW_TYPES.contains(&type_name.as_str()) {
            for item in &node.items {
                if let ImplItem::Fn(func) = item {
                    if has_cfg_test(&func.attrs) {
                        continue;
                    }
                    if func.sig.ident == "new" && matches!(func.vis, Visibility::Public(_)) {
                        self.push(
                            "SEALED_PUBLIC_NEW",
                            func.sig.ident.span().start().line,
                            format!(
                                "sealed type `{type_name}` must not expose public `fn new` (use owner-only `init` / `issue_dispatch_auth`)"
                            ),
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catches_pub_field_deserialize_default_and_pub_new_on_dispatch_auth() {
        let src = r#"
#[derive(serde::Deserialize, Default)]
pub struct DispatchAuth {
    pub token: u64,
}

impl DispatchAuth {
    pub fn new(token: u64) -> Self {
        Self { token }
    }
}
"#;
        let mut violations = Vec::new();
        check_source("operators/v4-ontology/src/auth.rs", src, &mut violations);
        let codes: Vec<&str> = violations.iter().map(|v| v.code.as_str()).collect();
        assert!(codes.contains(&"SEALED_PUBLIC_FIELD"), "codes={codes:?}");
        assert!(codes.contains(&"SEALED_FORBIDDEN_DERIVE"), "codes={codes:?}");
        assert!(codes.contains(&"SEALED_PUBLIC_NEW"), "codes={codes:?}");
        assert_eq!(violations.len(), 4, "violations={violations:?}");
    }

    #[test]
    fn allows_private_sealed_state_with_init() {
        let src = r#"
pub struct SealedState<S> {
    state: S,
}

impl<S> SealedState<S> {
    pub fn init(state: S) -> Self {
        Self { state }
    }
}
"#;
        let mut violations = Vec::new();
        check_source("operators/v4-ontology/src/state.rs", src, &mut violations);
        assert!(violations.is_empty(), "violations={violations:?}");
    }
}
