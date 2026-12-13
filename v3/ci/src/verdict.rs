use serde_json::{json, Value};
use table_engine::{decide, decide_json, Mode};

const FAILURE: &str =
    "Correct the reported plan, job or case failures and rerun the affected checks.";
const BLOCKED: &str =
    "Restore the missing runner capability or artifact and rerun the installed matrix.";

fn ordered(facts: Value, rules: Value) -> Result<Value, String> {
    let request = json!({"mode":"ordered", "facts":facts, "rules":rules});
    serde_json::from_str(&decide_json(&request.to_string())?).map_err(|e| e.to_string())
}

pub(crate) fn job(input: Value) -> Result<Value, String> {
    let required = input["required"]
        .as_bool()
        .ok_or("expected required flag")?;
    ordered(
        json!({"required":required, "result":input["result"].as_str()}),
        json!([
            {"when":{"result":"success"}, "plan":"PASS"},
            {"when":{"required":false,"result":"skipped"}, "plan":"SKIPPED_OUT_OF_SCOPE"},
            {"when":{}, "plan":"FAIL"}
        ]),
    )
}

pub(crate) fn matrix_exit(input: Value) -> Result<Value, String> {
    let mut facts = input;
    let object = facts.as_object_mut().ok_or("expected matrix facts")?;
    let entries = object.remove("entries").ok_or("missing matrix entries")?;
    let cases = object.remove("cases").ok_or("missing matrix cases")?;
    let rows = entries.as_array().or_else(|| cases.as_array());
    let mut skipped = false;
    let mut rejected = false;
    for row in rows.into_iter().flatten() {
        let action = ordered(
            row.clone(),
            json!([
                {"when":{"classification":"capability","raw":"not_run"},"plan":"skip"},
                {"when":{"classification":"capability","raw":"skipped"},"plan":"skip"},
                {"when":{"classification":"capability","raw":"pending"},"plan":"skip"},
                {"when":{"status":"passed"},"plan":"pass"},
                {"when":{},"plan":"reject"}
            ]),
        )?;
        skipped |= action == "skip";
        rejected |= action == "reject";
    }
    facts["hasEntries"] = json!(entries.is_array());
    facts["skipped"] = json!(skipped);
    facts["rejected"] = json!(rejected);
    ordered(
        facts,
        json!([
            {"when":{"halted":false,"failed":false,"infra":false,"runner":false,
                     "clean":true,"passed":true,"status":"passed"},"plan":0},
            {"when":{"hasEntries":false,"duplicates":true},"plan":1},
            {"when":{"halted":false,"failed":false,"infra":false,"runner":false,"clean":true,
                     "passed":true,"allowCapabilitySkips":true,"skipped":true,"rejected":false},"plan":0},
            {"when":{},"plan":1}
        ]),
    )
}

const MATRIX: &[&str] = &["v3_protocol_matrix", "full_ci"];
const FAST: &[&str] = &["v3", "full_ci"];
const INSTALL: &[&str] = &["v3_build", "v3_lifecycle_install"];
const OTHER: &[&str] = &[
    "changed",
    "v3_architecture",
    "v3_provider",
    "v3_session",
    "v3_debug",
    "v3_router",
    "v3_tool",
    "v3_rust",
    "v3_dagpipe",
    "v3_red_fixtures",
    "v3_test_run_host",
];

fn scope(outputs: &Value) -> Result<(Vec<&'static str>, Vec<&'static str>), String> {
    let mut invalid = Vec::new();
    let mut enabled = Vec::new();
    for &key in FAST.iter().chain(INSTALL).chain(MATRIX).chain(OTHER) {
        if enabled.contains(&key) || invalid.contains(&key) {
            continue;
        }
        let flag = ordered(
            json!({"value":outputs[key].as_str()}),
            json!([
                {"when":{"value":"true"}, "plan":"enable"},
                {"when":{"value":"false"}, "plan":"omit"},
                {"when":{}, "plan":"invalid"}
            ]),
        )?;
        match flag.as_str() {
            Some("enable") => enabled.push(key),
            Some("invalid") => invalid.push(key),
            Some("omit") => (),
            _ => return Err("invalid scope action".into()),
        }
    }
    for key in ["v3_test_args", "v3_requirement_scripts"] {
        let text = outputs[key].as_str();
        let check = ordered(
            json!({"key":key, "blank":text.is_none_or(|s| s.trim().is_empty()),
                "value":text, "host":enabled.contains(&"v3_test_run_host"),
                "full":enabled.contains(&"full_ci")}),
            json!([
                {"when":{"blank":true}, "plan":"invalid"},
                {"when":{"key":"v3_test_args","value":"host-only","host":false}, "plan":"invalid"},
                {"when":{"key":"v3_test_args","value":"host-only","full":true}, "plan":"invalid"},
                {"when":{}, "plan":"accept"}
            ]),
        )?;
        if check == "invalid" {
            invalid.push(key);
        }
    }
    Ok((invalid, enabled))
}

fn matrix(data: &Value) -> Result<Value, String> {
    let header = ordered(
        json!({"error":data.get("error").is_some(),"code":data["code"].as_str(),
            "count":data["count"],"unique":data["unique"],"names":data["names"],
            "cases":data["cases"],"entries":data["entries"]}),
        json!([
            {"when":{"error":true,"code":"ENOENT"},"plan":{"verdict":"BLOCKED","error":data["error"]}},
            {"when":{"error":true},"plan":{"verdict":"FAIL","error":data["error"]}},
            {"when":{"count":0},"plan":{"verdict":"FAIL","error":"Invalid or empty manifest case list"}},
            {"when":{"unique":false},"plan":{"verdict":"FAIL","error":"Invalid or empty manifest case list"}},
            {"when":{"names":false},"plan":{"verdict":"FAIL","error":"Invalid or empty manifest case list"}},
            {"when":{"cases":true,"entries":true},"plan":"inspect"},
            {"when":{},"plan":{"verdict":"FAIL","error":"Missing matrix cases or entries","missing":data["ids"]}}
        ]),
    )?;
    if header != "inspect" {
        return Ok(header);
    }

    let groups = data["groups"].as_array().ok_or("expected case groups")?;
    let mut gaps = Vec::new();
    let mut blocked = false;
    for group in groups {
        let cases = group["cases"].as_array().ok_or("expected cases")?;
        let attempts = group["attempts"].as_array().ok_or("expected attempts")?;
        let rows = || cases.iter().chain(attempts);
        let action = ordered(
            json!({"cases":cases.len(),"status":group["cases"][0]["status"].as_str(),
                "attempts":attempts.len(),"countMatches": group["duplicate_count"] == attempts.len(),
                "allPassed":attempts.iter().all(|row| row["status"] == "passed"),
                "infra":rows().any(|row| row["status"] == "infra_failure"),
                "capability":rows().any(|row| row["status"] == "not_run" && row["classification"] == "capability")}),
            json!([
                {"when":{"infra":true},"plan":"block"},
                {"when":{"capability":true},"plan":"block"},
                {"when":{"attempts":0},"plan":"gap"},
                {"when":{"cases":1,"status":"passed","countMatches":true,"allPassed":true},"plan":"pass"},
                {"when":{},"plan":"gap"}
            ]),
        )?;
        match action.as_str() {
            Some("pass") => continue,
            Some("block") => blocked = true,
            Some("gap") => (),
            _ => return Err("invalid case action".into()),
        }
        gaps.push(json!({"case_id":group["case_id"],"cases":cases,"attempts":attempts}));
    }

    // Every report contributes its coverage, plus any diagnostics in display order.
    let checks = [
        (
            true,
            json!({"required":groups.len(),"passed":groups.len()-gaps.len(),"gaps":gaps}),
        ),
        (
            data["unexpected"].as_array().is_some_and(|v| !v.is_empty()),
            json!({"unexpected":data["unexpected"]}),
        ),
        (
            data["harness"] != true || data["schema"] != true || data["binary"] != "installed",
            json!("Expected installed matrix report for this harness"),
        ),
        (!data["halt"].is_null(), data["halt"].clone()),
        (data["clean"] == false, json!("Matrix cleanup incomplete")),
        (data["status"] != "passed", data["statusMessage"].clone()),
    ];
    let mut actions = decide(
        &checks,
        Mode::All,
        |(include, _)| *include,
        |(_, message)| Ok(message.clone()),
    )?
    .into_iter();
    let mut coverage = actions.next().ok_or("missing matrix coverage")?;
    let errors: Vec<_> = actions.collect();
    let verdict = ordered(
        json!({"blocked":blocked, "complete":data["complete"], "status":data["status"].as_str(),
            "gaps":gaps.len(),"errors":errors.len()}),
        json!([
            {"when":{"complete":false},"plan":"BLOCKED"},
            {"when":{"status":"infra_failed"},"plan":"BLOCKED"},
            {"when":{"blocked":true},"plan":"BLOCKED"},
            {"when":{"gaps":0,"errors":0},"plan":"PASS"},
            {"when":{},"plan":"FAIL"}
        ]),
    )?;
    coverage["verdict"] = verdict;
    coverage["errors"] = Value::Array(errors);
    Ok(coverage)
}

pub(crate) fn plan(input: Value) -> Result<Value, String> {
    let needs = input.get("needs").ok_or("expected workflow needs")?;
    let outputs = needs["scope"]["outputs"]
        .as_object()
        .map_or_else(|| json!({}), |values| Value::Object(values.clone()));
    let (invalid, enabled) = scope(&outputs)?;
    let selection = ordered(
        json!({"matrix":enabled.contains(&MATRIX[0]), "full":enabled.contains(&MATRIX[1]),
            "provided":input.get("matrix").is_some()}),
        json!([
            {"when":{"matrix":false,"full":false},"plan":{"verdict":"SKIPPED_OUT_OF_SCOPE"}},
            {"when":{"provided":false},"plan":{"readMatrix":true}},
            {"when":{"provided":true},"plan":"inspect"}
        ]),
    )?;
    let report = match selection {
        action if action["readMatrix"] == true => return Ok(action),
        action if action == "inspect" => matrix(&input["matrix"])?,
        verdict => verdict,
    };

    let mut jobs = json!({});
    let mut failed = false;
    let test = [INSTALL, MATRIX].concat();
    let triggers = [
        ("scope", &[][..]),
        ("repo-sanity", &[][..]),
        ("v3-fast-gates", FAST),
        ("test", test.as_slice()),
    ];
    for (name, keys) in decide(&triggers, Mode::All, |_| true, |row| Ok(*row))? {
        let result = &needs[name]["result"];
        let result = if result.is_null() {
            json!("missing")
        } else {
            result.clone()
        };
        let mut reasons = Vec::new();
        for key in keys {
            let action = ordered(
                json!({"enabled":enabled.contains(key)}),
                json!([
                    {"when":{"enabled":true},"plan":[key]},
                    {"when":{"enabled":false},"plan":[]}
                ]),
            )?;
            reasons.extend_from_slice(action.as_array().ok_or("expected trigger list")?);
        }
        let requirement = ordered(
            json!({"keys":keys.len(),"reasons":reasons.len(),"invalid":invalid.len(),
                "scope":needs["scope"]["result"].as_str()}),
            json!([
                {"when":{"keys":0},"plan":{"required":true,"reasons":["always"]}},
                {"when":{"reasons":0,"invalid":0,"scope":"success"},"plan":{"required":false,"reasons":[]}},
                {"when":{},"plan":{"required":true,"reasons":reasons}}
            ]),
        )?;
        let verdict = job(json!({"required":requirement["required"],"result":result}))?;
        let independent = ordered(
            json!({"name":name,"result":result.as_str(),"verdict":verdict,"matrix":report["verdict"]}),
            json!([
                {"when":{"name":"test","result":"failure","matrix":"BLOCKED"},"plan":false},
                {"when":{"verdict":"FAIL"},"plan":true},
                {"when":{},"plan":false}
            ]),
        )?;
        failed |= independent.as_bool().ok_or("expected job contribution")?;
        jobs[name] = json!({"result":result,"reasons":requirement["reasons"],"verdict":verdict});
    }

    let mut outcome = ordered(
        json!({"invalid":invalid.len(),"failed":failed,"matrix":report["verdict"]}),
        json!([
            {"when":{"invalid":0,"failed":false,"matrix":"BLOCKED"},"plan":{"verdict":"BLOCKED","exitCode":1,"recovery":BLOCKED}},
            {"when":{"invalid":0,"failed":false,"matrix":"PASS"},"plan":{"verdict":"PASS","exitCode":0}},
            {"when":{"invalid":0,"failed":false,"matrix":"SKIPPED_OUT_OF_SCOPE"},"plan":{"verdict":"PASS","exitCode":0}},
            {"when":{},"plan":{"verdict":"FAIL","exitCode":1,"recovery":FAILURE}}
        ]),
    )?;
    let exit = outcome
        .as_object_mut()
        .and_then(|o| o.remove("exitCode"))
        .ok_or("missing exit code")?;
    outcome["invalid"] = json!(invalid);
    outcome["outputs"] = outputs;
    outcome["jobs"] = jobs;
    outcome["matrix"] = report;
    Ok(json!({"receipt":outcome,"exitCode":exit}))
}
