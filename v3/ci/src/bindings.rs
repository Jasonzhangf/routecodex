// Resolve V3 verification-map identities before the Node verifier runs its
// independent assertions against the plan and the actual Cargo transcript.
use serde_json::{json, Value};
use table_engine::{decide, find_rule, Mode};

fn records(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

pub fn plan(input: Value) -> Result<Value, String> {
    let features = records(&input["verification"]);
    let runner = find_rule(features, |row| row["feature_id"] == input["runner"])?;
    let evidence = runner
        .map(|row| records(&row["behavior_evidence"]))
        .unwrap_or_default();
    let scenarios = decide(
        records(&input["scenarios"]),
        Mode::All,
        |_| true,
        |scenario| {
            let row = find_rule(evidence, |row| row["case"] == scenario[0])?;
            Ok(json!([scenario[0], scenario[1], row]))
        },
    )
    .map_err(|error| format!("installed_consumer behavior_evidence: {error}"))?;

    let anchors = records(&input["anchors"]);
    let bindings = decide(
        anchors,
        Mode::All,
        |_| true,
        |anchor| {
            let feature = find_rule(features, |row| row["feature_id"] == anchor[0])?;
            let candidates = feature
                .map(|row| records(&row["candidate_test_bindings"]))
                .unwrap_or_default();
            let binding = find_rule(candidates, |row| row["node"] == anchor[1])?;
            Ok(json!([
                anchor,
                binding,
                feature.map(|row| &row["required_gates"])
            ]))
        },
    )
    .map_err(|error| format!("candidate_test_bindings: {error}"))?;

    let tests = match input["flag"].as_str() {
        Some("--cargo-report") => {
            let key = input["node"].as_str().ok_or("missing Cargo binding")?;
            let row = find_rule(&bindings, |row| row[0][1] == key)?
                .ok_or_else(|| format!("unknown Cargo binding {key}"))?;
            let target = row[0][2] == "public_blackbox";
            records(&row[1]["tests"])
                .iter()
                .map(|name| {
                    let name = name.as_str().ok_or("invalid Cargo test name")?;
                    if target {
                        Ok(name
                            .split_once("::")
                            .ok_or("missing Server target")?
                            .1
                            .to_owned())
                    } else {
                        Ok(name.to_owned())
                    }
                })
                .collect::<Result<Vec<_>, &'static str>>()?
        }
        Some("--cargo-scope") => {
            let args: Vec<_> = input["node"]
                .as_str()
                .ok_or("missing Cargo package selection")?
                .split_whitespace()
                .collect();
            let workspace = args.contains(&"--workspace");
            let packages: Vec<_> = args
                .windows(2)
                .filter(|pair| pair[0] == "-p")
                .map(|pair| pair[1])
                .collect();
            if !workspace && packages.is_empty() {
                return Err("missing Cargo package selection".into());
            }
            // An unrelated package has no obligations in this map. It still
            // needs positive libtest evidence from the actual invocation.
            let mut tests = vec![];
            for row in &bindings {
                let package = row[1]["cargo_package"]
                    .as_str()
                    .ok_or("missing Cargo package")?;
                let excluded = args.windows(2).any(|pair| pair == ["--exclude", package]);
                let rules = [
                    (excluded, false),
                    (workspace, true),
                    (packages.contains(&package), true),
                    (true, false),
                ];
                let plans = decide(
                    &rules,
                    Mode::Ordered,
                    |r| r.0,
                    |r| {
                        if !r.1 {
                            return Ok(Vec::new());
                        }
                        records(&row[1]["tests"])
                            .iter()
                            .map(|name| {
                                let name = name.as_str().ok_or("invalid Cargo test name")?;
                                Ok(format!("crates/{package}/Cargo.toml::{name}"))
                            })
                            .collect()
                    },
                )?;
                tests.extend(plans.into_iter().flatten());
            }
            tests
        }
        _ => vec![],
    };
    Ok(json!({"scenarios": scenarios, "bindings": bindings, "tests": tests}))
}
