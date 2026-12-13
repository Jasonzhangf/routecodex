use super::*;
use crate::cases::planned_cases;
use serde_json::json;

#[test]
fn member_edges_select_tests_and_only_propagate_build_inputs() {
    let normal = json!({"path":"/v3/crates/leaf", "rename":"alias", "kind":null});
    let dev = json!({"path":"/v3/crates/leaf", "kind":"dev"});
    let build = json!({"path":"/v3/crates/leaf", "kind":"build"});
    let via = json!({"path":"/v3/crates/mid", "kind":null});
    let cycle = json!({"path":"/v3/crates/top", "kind":"dev"});
    let leaf = Path::new("crates/leaf/src/lib.rs");
    let mid = Path::new("crates/mid/tests/example.rs");
    let rows = [
        (
            "cargo-dev-edge",
            vec![leaf],
            json!([]),
            json!([dev]),
            json!([via]),
            Ok("a b"),
        ),
        (
            "cargo-build-edge",
            vec![leaf],
            json!([]),
            json!([build]),
            json!([via]),
            Ok("a b c"),
        ),
        (
            "cargo-mixed-edge",
            vec![leaf],
            json!([]),
            json!([dev, normal]),
            json!([via]),
            Ok("a b c"),
        ),
        (
            "cargo-shared-cycle",
            vec![leaf],
            json!([cycle]),
            json!([normal]),
            json!([via, normal]),
            Ok("a b c"),
        ),
        (
            "cargo-many-seeds",
            vec![mid, leaf],
            json!([]),
            json!([dev]),
            json!([via]),
            Ok("a b c"),
        ),
        (
            "cargo-registry",
            vec![leaf],
            json!([]),
            json!([{"name":"a","kind":null,"source":"registry+external"}]),
            json!([via]),
            Ok("a"),
        ),
        (
            "cargo-bad-path",
            vec![leaf],
            json!([]),
            json!([{"path":"/v3/crates/missing","kind":null}]),
            json!([]),
            Err("/v3/crates/missing"),
        ),
        (
            "cargo-bad-kind",
            vec![leaf],
            json!([]),
            json!([{"path":"/v3/crates/leaf","kind":"unknown"}]),
            json!([]),
            Err("unknown"),
        ),
    ];
    for (id, changed, leaf_deps, mid_deps, top_deps, expected) in planned_cases(&rows, |r| r.0) {
        let metadata = json!({
            "workspace_root":"/v3",
            "workspace_members":["id-b","id-c","id-a"],
            "packages":[
                {"id":"id-b","name":"b","manifest_path":"/v3/crates/mid/Cargo.toml","dependencies":mid_deps},
                {"id":"id-c","name":"c","manifest_path":"/v3/crates/top/Cargo.toml","dependencies":top_deps},
                {"id":"id-a","name":"a","manifest_path":"/v3/crates/leaf/Cargo.toml","dependencies":leaf_deps}
            ]
        });
        let result = affected(&metadata, changed);
        match *expected {
            Ok(names) => assert_eq!(
                result.map(|m| m.into_keys().collect::<Vec<_>>().join(" ")),
                Ok(names.to_owned()),
                "{id}"
            ),
            Err(detail) => assert!(
                matches!(&result, Err(e) if e.contains(detail)),
                "{id}: expected {detail}, got {result:?}"
            ),
        }
    }
}
