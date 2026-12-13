#[path = "../src/cases.rs"]
mod cases;
use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn public_case_plan_preserves_order_and_rejects_unrunnable_tables() {
    let cases = [
        ("declared-order", json!(["b", "a"]), None, Ok(json!([0, 1]))),
        ("one", json!(["b", "a"]), Some("a"), Ok(json!([1]))),
        ("absent", json!(["b"]), Some("a"), Err("unknown case: a")),
        ("empty", json!([]), None, Err("empty case table")),
        ("blank-id", json!([" "]), None, Err("invalid case id")),
        (
            "ambiguous",
            json!(["a", "a"]),
            Some("a"),
            Err("duplicate case id"),
        ),
        (
            "duplicate-outside-selection",
            json!(["a", "b", "b"]),
            Some("a"),
            Err("duplicate case id"),
        ),
    ];
    for (id, ids, requested, expected) in cases::planned_cases(&cases, |r| r.0) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_routecodex-ci"))
            .arg("cases")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let input = json!({"ids": ids, "requested": requested});
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.to_string().as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.success(), expected.is_ok(), "{id}: {error}");
        match expected {
            Ok(plan) => assert_eq!(
                &serde_json::from_slice::<Value>(&output.stdout).unwrap(),
                plan,
                "{id}"
            ),
            Err(reason) => assert!(
                output.stdout.is_empty() && error.contains(reason),
                "{id}: {error}"
            ),
        }
    }
}
