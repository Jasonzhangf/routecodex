//! 请求/响应流水线的六张阶段表（请求 inbound/process/outbound，响应
//! inbound/process/outbound）。
//!
//! 骨架只负责：按协议筛选规则、解析路径、执行表里声明的纯算子、把结果写入
//! 目标路径。结构复杂、需要请求上下文的转换通过 `operator` 行交给阶段所有者
//! 注册的实现；表本身仍然是字段归属、顺序与目标路径的唯一真源。

use crate::protocol_tables::{map_value as table_map_value, V3TableDirection, V3TableKind};
use routecodex_v3_config::table_fsm;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3Stage {
    RequestInbound,
    RequestProcess,
    RequestOutbound,
    ResponseInbound,
    ResponseProcess,
    ResponseOutbound,
}

impl V3Stage {
    pub fn table_id(self) -> &'static str {
        match self {
            Self::RequestInbound => "request_inbound_stage_map",
            Self::RequestProcess => "request_process_stage_map",
            Self::RequestOutbound => "request_outbound_stage_map",
            Self::ResponseInbound => "response_inbound_stage_map",
            Self::ResponseProcess => "response_process_stage_map",
            Self::ResponseOutbound => "response_outbound_stage_map",
        }
    }

    fn is_process(self) -> bool {
        matches!(self, Self::RequestProcess | Self::ResponseProcess)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum V3StageOp {
    Copy,
    CopyIfAbsent,
    Preserve,
    Rename,
    RenameIfAbsent,
    Const(Value),
    CopyOrConst(Value),
    ContextCopy(String),
    ContextCopyIfPresent(String),
    ContextMerge(String),
    ScratchCopy(String),
    MapValue {
        kind: V3TableKind,
        direction: V3TableDirection,
    },
    Operator(String),
    Drop,
}

#[derive(Debug, Clone)]
pub struct V3StageRule {
    pub protocol: String,
    pub source: String,
    pub target: String,
    pub op: V3StageOp,
}

impl V3StageRule {
    fn matches_protocol(&self, protocol: &str) -> bool {
        self.protocol == "*" || self.protocol == protocol
    }
}

/// 由阶段所有者提供的结构转换算子。静态字段移动由阶段表骨架完成；只有需要
/// 读取请求上下文、数组元素或外部绑定的结构转换才进入这里。
pub trait V3StageOperator {
    fn apply(
        &self,
        operator: &str,
        root: &Value,
        source: Option<&Value>,
        output: &mut Map<String, Value>,
        scratch: &mut BTreeMap<String, Value>,
    ) -> Result<(), String>;
}

impl V3StageOperator for () {
    fn apply(
        &self,
        operator: &str,
        _root: &Value,
        _source: Option<&Value>,
        _output: &mut Map<String, Value>,
        _scratch: &mut BTreeMap<String, Value>,
    ) -> Result<(), String> {
        Err(format!(
            "stage operator '{operator}' requires an owning stage operator implementation"
        ))
    }
}

#[derive(Debug)]
pub struct V3StageTables {
    tables: BTreeMap<&'static str, BTreeMap<String, Vec<V3StageRule>>>,
}

const TABLE_SOURCES: &[(&str, &str)] = &[
    (
        "request_inbound_stage_map",
        include_str!("../../routecodex-v3-runtime/tables/request_inbound_stage_map.json"),
    ),
    (
        "request_process_stage_map",
        include_str!("../../routecodex-v3-runtime/tables/request_process_stage_map.json"),
    ),
    (
        "request_outbound_stage_map",
        include_str!("../../routecodex-v3-runtime/tables/request_outbound_stage_map.json"),
    ),
    (
        "response_inbound_stage_map",
        include_str!("../../routecodex-v3-runtime/tables/response_inbound_stage_map.json"),
    ),
    (
        "response_process_stage_map",
        include_str!("../../routecodex-v3-runtime/tables/response_process_stage_map.json"),
    ),
    (
        "response_outbound_stage_map",
        include_str!("../../routecodex-v3-runtime/tables/response_outbound_stage_map.json"),
    ),
];

static STAGE_TABLES: OnceLock<Result<V3StageTables, String>> = OnceLock::new();

pub fn stage_tables() -> Result<&'static V3StageTables, String> {
    match STAGE_TABLES.get_or_init(load_stage_tables) {
        Ok(tables) => Ok(tables),
        Err(error) => Err(error.clone()),
    }
}

fn load_stage_tables() -> Result<V3StageTables, String> {
    let mut tables = BTreeMap::new();
    for (table_id, source) in TABLE_SOURCES {
        let parsed: Value = serde_json::from_str(source)
            .map_err(|error| format!("stage table '{table_id}' is not valid JSON: {error}"))?;
        let declared_id = parsed
            .get("table_id")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("stage table '{table_id}' missing 'table_id'"))?;
        if declared_id != *table_id {
            return Err(format!(
                "stage table '{table_id}' declares mismatched table_id '{declared_id}'"
            ));
        }
        let kind = parsed
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("stage table '{table_id}' missing 'kind'"))?;
        if kind != "stage_conversion_map" {
            return Err(format!(
                "stage table '{table_id}' has unsupported kind '{kind}'"
            ));
        }
        let protocols = parsed
            .get("protocols")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("stage table '{table_id}' missing 'protocols' array"))?;
        let mut known_protocols = Vec::new();
        for protocol in protocols {
            let name = protocol.as_str().ok_or_else(|| {
                format!("stage table '{table_id}' protocols entry is not a string")
            })?;
            if name.is_empty() {
                return Err(format!(
                    "stage table '{table_id}' declares an empty protocol"
                ));
            }
            if known_protocols.iter().any(|known: &String| known == name) {
                return Err(format!(
                    "stage table '{table_id}' declares duplicate protocol '{name}'"
                ));
            }
            known_protocols.push(name.to_string());
        }
        let rules = parsed
            .get("rules")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("stage table '{table_id}' missing 'rules' array"))?;
        let mut parsed_rules = Vec::with_capacity(rules.len());
        for (index, rule) in rules.iter().enumerate() {
            parsed_rules.push(parse_rule(table_id, index, rule, &known_protocols)?);
        }
        let mut by_protocol = BTreeMap::new();
        for protocol in &known_protocols {
            let rows = parsed_rules
                .iter()
                .filter(|rule| rule.matches_protocol(protocol))
                .cloned()
                .collect::<Vec<_>>();
            by_protocol.insert(protocol.clone(), rows);
        }
        tables.insert(*table_id, by_protocol);
    }
    Ok(V3StageTables { tables })
}

fn parse_rule(
    table_id: &str,
    index: usize,
    rule: &Value,
    known_protocols: &[String],
) -> Result<V3StageRule, String> {
    let protocol = rule
        .get("protocol")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("stage table '{table_id}' rules[{index}] missing 'protocol'"))?;
    if protocol != "*" && !known_protocols.iter().any(|known| known == protocol) {
        return Err(format!(
            "stage table '{table_id}' rules[{index}] uses undeclared protocol '{protocol}'"
        ));
    }
    let source = rule
        .get("source")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("stage table '{table_id}' rules[{index}] missing 'source'"))?;
    let op_name = rule
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("stage table '{table_id}' rules[{index}] missing 'op'"))?;
    let target = rule.get("target").and_then(Value::as_str).unwrap_or("");
    let op = match op_name {
        "copy" => V3StageOp::Copy,
        "copy_if_absent" => V3StageOp::CopyIfAbsent,
        "preserve" => V3StageOp::Preserve,
        "rename" => V3StageOp::Rename,
        "rename_if_absent" => V3StageOp::RenameIfAbsent,
        "const" => V3StageOp::Const(rule.get("value").cloned().ok_or_else(|| {
            format!("stage table '{table_id}' rules[{index}] const missing 'value'")
        })?),
        "copy_or_const" => V3StageOp::CopyOrConst(rule.get("value").cloned().ok_or_else(|| {
            format!("stage table '{table_id}' rules[{index}] copy_or_const missing 'value'")
        })?),
        "context" => V3StageOp::ContextCopy(
            rule.get("key")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    format!("stage table '{table_id}' rules[{index}] context missing 'key'")
                })?
                .to_string(),
        ),
        "context_if_present" => V3StageOp::ContextCopyIfPresent(
            rule.get("key")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    format!(
                        "stage table '{table_id}' rules[{index}] context_if_present missing 'key'"
                    )
                })?
                .to_string(),
        ),
        "context_merge" => V3StageOp::ContextMerge(
            rule.get("key")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    format!("stage table '{table_id}' rules[{index}] context_merge missing 'key'")
                })?
                .to_string(),
        ),
        "scratch" => V3StageOp::ScratchCopy(
            rule.get("key")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    format!("stage table '{table_id}' rules[{index}] scratch missing 'key'")
                })?
                .to_string(),
        ),
        "map_value" => {
            let table_kind = rule
                .get("table")
                .and_then(Value::as_str)
                .and_then(V3TableKind::from_table_id)
                .ok_or_else(|| {
                    format!("stage table '{table_id}' rules[{index}] has unknown map table")
                })?;
            let direction = match rule.get("direction").and_then(Value::as_str) {
                None | Some("outbound") => V3TableDirection::Outbound,
                Some("inbound") => V3TableDirection::Inbound,
                Some(other) => {
                    return Err(format!(
                        "stage table '{table_id}' rules[{index}] has invalid direction '{other}'"
                    ))
                }
            };
            V3StageOp::MapValue {
                kind: table_kind,
                direction,
            }
        }
        "operator" => V3StageOp::Operator(
            rule.get("operator")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    format!("stage table '{table_id}' rules[{index}] operator missing 'operator'")
                })?
                .to_string(),
        ),
        "drop" => V3StageOp::Drop,
        other => {
            return Err(format!(
                "stage table '{table_id}' rules[{index}] has unsupported op '{other}'"
            ))
        }
    };
    if !matches!(op, V3StageOp::Drop | V3StageOp::Preserve) && target.is_empty() {
        return Err(format!(
            "stage table '{table_id}' rules[{index}] op '{op_name}' requires 'target'"
        ));
    }
    Ok(V3StageRule {
        protocol: protocol.to_string(),
        source: source.to_string(),
        target: target.to_string(),
        op,
    })
}

impl V3StageTables {
    pub fn rules(&self, stage: V3Stage, protocol: &str) -> Result<&[V3StageRule], String> {
        let table = table_fsm::indexed(&self.tables, stage.table_id())
            .ok_or_else(|| format!("stage table '{}' not loaded", stage.table_id()))?;
        table_fsm::indexed(table, protocol)
            .map(Vec::as_slice)
            .ok_or_else(|| {
                format!(
                    "stage table '{}' has no declaration for protocol '{protocol}'",
                    stage.table_id()
                )
            })
    }

    pub fn has_rules(&self, stage: V3Stage, protocol: &str) -> bool {
        self.rules(stage, protocol)
            .is_ok_and(|rules| !rules.is_empty())
    }
}

/// 执行一张阶段表。`process` 阶段原地保留输入剩余字段；`inbound`/`outbound`
/// 阶段从空目标对象组装，未声明的字段不会被隐式透传。
pub fn run_stage(
    stage: V3Stage,
    protocol: &str,
    input: &Value,
    operators: &dyn V3StageOperator,
) -> Result<Value, String> {
    run_stage_with_context(stage, protocol, input, operators, None)
}

/// Execute a stage table with explicitly supplied request context for `context` rows.
pub fn run_stage_with_context(
    stage: V3Stage,
    protocol: &str,
    input: &Value,
    operators: &dyn V3StageOperator,
    context: Option<&Map<String, Value>>,
) -> Result<Value, String> {
    let root_object = input
        .as_object()
        .ok_or_else(|| format!("{} input must be an object", stage.table_id()))?;
    let rules = stage_tables()?.rules(stage, protocol)?;
    let mut output = if stage.is_process() {
        root_object.clone()
    } else {
        Map::new()
    };
    let mut scratch = BTreeMap::new();
    for rule in rules {
        let output_snapshot;
        let source = if stage.is_process() {
            output_snapshot = Value::Object(output.clone());
            resolve_path_value(&output_snapshot, &rule.source)
        } else {
            resolve_path_value(input, &rule.source)
        };
        match &rule.op {
            V3StageOp::Copy => {
                if let Some(value) = source {
                    set_path_value(&mut output, &rule.target, value.clone())?;
                }
            }
            V3StageOp::CopyIfAbsent => {
                if let Some(value) = source {
                    let output_snapshot = Value::Object(output.clone());
                    if resolve_path_value(&output_snapshot, &rule.target).is_none() {
                        set_path_value(&mut output, &rule.target, value.clone())?;
                    }
                }
            }
            V3StageOp::CopyOrConst(value) => {
                let resolved = source.cloned().unwrap_or_else(|| value.clone());
                set_path_value(&mut output, &rule.target, resolved)?;
            }
            V3StageOp::ContextCopy(key) => {
                let context = context.ok_or_else(|| {
                    format!(
                        "stage table '{}' rule for target '{}' requires stage context",
                        stage.table_id(),
                        rule.target
                    )
                })?;
                let value = context.get(key).ok_or_else(|| {
                    format!(
                        "stage table '{}' context missing key '{key}' for target '{}'",
                        stage.table_id(),
                        rule.target
                    )
                })?;
                set_path_value(&mut output, &rule.target, value.clone())?;
            }
            V3StageOp::ContextCopyIfPresent(key) => {
                if let Some(value) = context.and_then(|context| context.get(key)) {
                    set_path_value(&mut output, &rule.target, value.clone())?;
                }
            }
            V3StageOp::ContextMerge(key) => {
                let context = context.ok_or_else(|| {
                    format!(
                        "stage table '{}' rule for target '{}' requires stage context",
                        stage.table_id(),
                        rule.target
                    )
                })?;
                let value = context.get(key).ok_or_else(|| {
                    format!(
                        "stage table '{}' context missing key '{key}' for target '{}'",
                        stage.table_id(),
                        rule.target
                    )
                })?;
                let object = value.as_object().ok_or_else(|| {
                    format!(
                        "stage table '{}' context key '{key}' must be an object for target '{}'",
                        stage.table_id(),
                        rule.target
                    )
                })?;
                for (key, value) in object {
                    output.insert(key.clone(), value.clone());
                }
            }
            V3StageOp::ScratchCopy(key) => {
                if let Some(value) = scratch.remove(key) {
                    set_path_value(&mut output, &rule.target, value)?;
                }
            }
            V3StageOp::Preserve => {
                output = root_object.clone();
            }
            V3StageOp::Rename => {
                if let Some(value) = source {
                    set_path_value(&mut output, &rule.target, value.clone())?;
                    remove_path_value(&mut output, &rule.source);
                }
            }
            V3StageOp::RenameIfAbsent => {
                if let Some(value) = source {
                    let output_snapshot = Value::Object(output.clone());
                    if resolve_path_value(&output_snapshot, &rule.target).is_none() {
                        set_path_value(&mut output, &rule.target, value.clone())?;
                    }
                    remove_path_value(&mut output, &rule.source);
                }
            }
            V3StageOp::Const(value) => {
                set_path_value(&mut output, &rule.target, value.clone())?;
            }
            V3StageOp::MapValue { kind, direction } => {
                if let Some(Value::String(raw)) = source {
                    if let Some(mapped) = table_map_value(*kind, protocol, &raw, *direction)? {
                        set_path_value(
                            &mut output,
                            &rule.target,
                            Value::String(mapped.to_string()),
                        )?;
                    }
                }
            }
            V3StageOp::Operator(operator) => {
                if source.is_some() || rule.source == "$" {
                    operators.apply(operator, input, source, &mut output, &mut scratch)?;
                }
            }
            V3StageOp::Drop => {
                remove_path_value(&mut output, &rule.source);
            }
        }
    }
    Ok(Value::Object(output))
}

fn resolve_path_value<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    if path == "$" {
        return Some(root);
    }
    let mut current = root;
    for segment in path.split('.') {
        current = current.get(segment)?;
    }
    Some(current)
}

fn set_path_value(output: &mut Map<String, Value>, path: &str, value: Value) -> Result<(), String> {
    let segments: Vec<&str> = path.split('.').collect();
    if segments.is_empty() || segments.iter().any(|segment| segment.is_empty()) {
        return Err(format!("invalid empty stage target path '{path}'"));
    }
    let mut current = output;
    for segment in &segments[..segments.len() - 1] {
        let entry = current
            .entry((*segment).to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        current = entry
            .as_object_mut()
            .ok_or_else(|| format!("stage target path '{path}' parent is not an object"))?;
    }
    current.insert(segments[segments.len() - 1].to_string(), value);
    Ok(())
}

fn remove_path_value(output: &mut Map<String, Value>, path: &str) {
    if path == "$" {
        output.clear();
        return;
    }
    let segments: Vec<&str> = path.split('.').collect();
    let Some((leaf, parents)) = segments.split_last() else {
        return;
    };
    let mut current = output;
    for segment in parents {
        let Some(next) = current.get_mut(*segment) else {
            return;
        };
        let Some(next_object) = next.as_object_mut() else {
            return;
        };
        current = next_object;
    }
    current.remove(*leaf);
}

/// 进程阶段原地执行（零整包克隆）。进程表当前只允许静态字段算子；如果声明了
/// 结构 operator，调用方必须升级为带 operator 的实现，不能静默跳过。
pub fn run_process_stage_static(
    stage: V3Stage,
    protocol: &str,
    input: &mut Value,
) -> Result<(), String> {
    if !stage.is_process() {
        return Err(format!("{} is not a process stage", stage.table_id()));
    }
    let rules = stage_tables()?.rules(stage, protocol)?;
    if rules.is_empty() {
        return Ok(());
    }
    let root = input
        .as_object_mut()
        .ok_or_else(|| format!("process stage input for '{protocol}' must be an object"))?;
    for rule in rules {
        match &rule.op {
            V3StageOp::Preserve => {}
            V3StageOp::CopyIfAbsent => {
                if let Some(value) = resolve_map_path_value(root, &rule.source) {
                    if !map_contains_path(root, &rule.target) {
                        set_path_value(root, &rule.target, value)?;
                    }
                }
            }
            V3StageOp::Copy => {
                if let Some(value) = resolve_map_path_value(root, &rule.source) {
                    set_path_value(root, &rule.target, value)?;
                }
            }
            V3StageOp::Rename => {
                if let Some(value) = resolve_map_path_value(root, &rule.source) {
                    set_path_value(root, &rule.target, value)?;
                    remove_path_value(root, &rule.source);
                }
            }
            V3StageOp::RenameIfAbsent => {
                if let Some(value) = resolve_map_path_value(root, &rule.source) {
                    if !map_contains_path(root, &rule.target) {
                        set_path_value(root, &rule.target, value)?;
                    }
                    remove_path_value(root, &rule.source);
                }
            }
            V3StageOp::Const(value) => {
                set_path_value(root, &rule.target, value.clone())?;
            }
            V3StageOp::MapValue { kind, direction } => {
                if let Some(Value::String(raw)) = resolve_map_path_value(root, &rule.source) {
                    if let Some(mapped) = table_map_value(*kind, protocol, &raw, *direction)? {
                        set_path_value(root, &rule.target, Value::String(mapped.to_string()))?;
                    }
                }
            }
            V3StageOp::Drop => remove_path_value(root, &rule.source),
            V3StageOp::CopyOrConst(_)
            | V3StageOp::ContextCopy(_)
            | V3StageOp::ContextCopyIfPresent(_)
            | V3StageOp::ContextMerge(_)
            | V3StageOp::ScratchCopy(_) => {
                return Err(format!(
                    "process stage does not support context/decorated ops for target '{}'",
                    rule.target
                ));
            }
            V3StageOp::Operator(operator) => {
                return Err(format!(
                    "process stage operator '{operator}' requires an explicit process-stage owner"
                ));
            }
        }
    }
    Ok(())
}

fn resolve_map_path_value(root: &Map<String, Value>, path: &str) -> Option<Value> {
    if path == "$" {
        return Some(Value::Object(root.clone()));
    }
    let mut current = root;
    for (index, segment) in path.split('.').enumerate() {
        let value = current.get(segment)?;
        if index + 1 == path.split('.').count() {
            return Some(value.clone());
        }
        current = value.as_object()?;
    }
    None
}

fn map_contains_path(root: &Map<String, Value>, path: &str) -> bool {
    resolve_map_path_value(root, path).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct NoopOperators;
    impl V3StageOperator for NoopOperators {
        fn apply(
            &self,
            _operator: &str,
            _root: &Value,
            _source: Option<&Value>,
            _output: &mut Map<String, Value>,
            _scratch: &mut BTreeMap<String, Value>,
        ) -> Result<(), String> {
            Ok(())
        }
    }

    #[test]
    fn all_six_stage_tables_load() {
        let tables = stage_tables().expect("stage tables");
        for stage in [
            V3Stage::RequestInbound,
            V3Stage::RequestProcess,
            V3Stage::RequestOutbound,
            V3Stage::ResponseInbound,
            V3Stage::ResponseProcess,
            V3Stage::ResponseOutbound,
        ] {
            assert!(
                tables.rules(stage, "gemini").is_ok(),
                "stage table {} must load",
                stage.table_id()
            );
        }
    }

    #[test]
    fn request_process_rename_if_absent_prefers_target_and_drops_legacy() {
        let input = json!({"model": "m", "max_tokens": 12, "messages": []});
        let output = run_stage(
            V3Stage::RequestProcess,
            "openai_chat",
            &input,
            &NoopOperators,
        )
        .expect("stage run");
        assert_eq!(output["max_completion_tokens"], 12);
        assert!(output.get("max_tokens").is_none());
        assert_eq!(output["model"], "m");
    }
    #[test]
    fn wildcard_request_process_rows_apply_to_every_entry_protocol() {
        for protocol in ["openai_chat", "responses", "anthropic", "gemini"] {
            let mut payload = json!({"model": "m", "max_tokens": 12, "messages": []});
            run_process_stage_static(V3Stage::RequestProcess, protocol, &mut payload)
                .expect("process stage run");
            assert_eq!(payload["max_completion_tokens"], 12, "{protocol}");
            assert!(payload.get("max_tokens").is_none(), "{protocol}");
        }
    }

    #[test]
    fn response_process_copy_if_absent_keeps_source_alias_and_existing_canonical() {
        let mut payload = json!({
            "usage": {
                "prompt_tokens": 7,
                "completion_tokens": 3,
                "input_tokens": 99
            }
        });
        run_process_stage_static(V3Stage::ResponseProcess, "openai_chat", &mut payload)
            .expect("process stage run");
        assert_eq!(payload["usage"]["prompt_tokens"], 7);
        assert_eq!(payload["usage"]["input_tokens"], 99);
        assert_eq!(payload["usage"]["completion_tokens"], 3);
        assert_eq!(payload["usage"]["output_tokens"], 3);
    }

    #[test]
    fn preserve_op_starts_from_the_complete_source_object() {
        let input =
            json!({"input": "hello", "model": "m", "opaque_business_field": {"keep": true}});
        let mut context = Map::new();
        context.insert("messages".to_string(), json!([]));
        context.insert("reasoning_fields".to_string(), json!({}));
        let output = run_stage_with_context(
            V3Stage::RequestInbound,
            "responses",
            &input,
            &NoopOperators,
            Some(&context),
        )
        .expect("responses inbound table run");
        assert_eq!(output["opaque_business_field"], json!({"keep": true}));
        assert_eq!(output["model"], "m");
        assert!(output.get("input").is_none());
    }
    #[test]
    fn context_ops_write_required_and_optional_rows_without_operator_callback() {
        let input = json!({"model": "m", "max_tokens": 8});
        let mut context = Map::new();
        context.insert("input".to_string(), json!("hello"));
        context.insert("stream".to_string(), json!(true));
        context.insert("tools".to_string(), json!([{"name": "t"}]));
        let output = run_stage_with_context(
            V3Stage::RequestInbound,
            "anthropic",
            &input,
            &NoopOperators,
            Some(&context),
        )
        .expect("context stage run");
        assert_eq!(output["input"], json!("hello"));
        assert_eq!(output["stream"], json!(true));
        assert_eq!(output["tools"], json!([{"name": "t"}]));
        assert_eq!(output["max_output_tokens"], json!(8));
        assert!(output.get("instructions").is_none());
        assert!(output.get("routecodex_chat_extension").is_none());
    }

    #[test]
    fn context_op_missing_required_key_is_an_error() {
        let input = json!({"model": "m"});
        let context = Map::new();
        let error = run_stage_with_context(
            V3Stage::RequestInbound,
            "anthropic",
            &input,
            &NoopOperators,
            Some(&context),
        )
        .expect_err("missing required context must fail");
        assert!(error.contains("context missing key 'input'"), "{error}");
    }

    #[test]
    fn copy_or_const_falls_back_only_when_source_field_is_absent() {
        let mut context = Map::new();
        context.insert("response_status".to_string(), json!("completed"));
        context.insert("output_items".to_string(), json!([]));
        let fallback = run_stage_with_context(
            V3Stage::ResponseInbound,
            "anthropic",
            &json!({"model": "m"}),
            &NoopOperators,
            Some(&context),
        )
        .expect("fallback stage run");
        assert_eq!(fallback["id"], json!("resp_anthropic_relay"));
        let preserved = run_stage_with_context(
            V3Stage::ResponseInbound,
            "anthropic",
            &json!({"id": "custom_id", "model": "m"}),
            &NoopOperators,
            Some(&context),
        )
        .expect("preserved stage run");
        assert_eq!(preserved["id"], json!("custom_id"));
    }
    #[test]
    fn scratch_op_moves_operator_scratch_value_to_target_field() {
        struct ScratchSeed;
        impl V3StageOperator for ScratchSeed {
            fn apply(
                &self,
                operator: &str,
                _root: &Value,
                _source: Option<&Value>,
                _output: &mut Map<String, Value>,
                scratch: &mut BTreeMap<String, Value>,
            ) -> Result<(), String> {
                if operator == "gemini.response_output" {
                    scratch.insert(
                        "gemini_candidate_outcomes".to_string(),
                        json!([{"ok": true}]),
                    );
                }
                Ok(())
            }
        }
        let mut context = Map::new();
        context.insert("response_id".to_string(), json!("r"));
        context.insert("finish_reason".to_string(), json!("stop"));
        context.insert("status".to_string(), json!("completed"));
        let output = run_stage_with_context(
            V3Stage::ResponseInbound,
            "gemini",
            &json!({}),
            &ScratchSeed,
            Some(&context),
        )
        .expect("scratch stage run");
        assert_eq!(output["gemini_candidate_outcomes"], json!([{"ok": true}]));
    }
    #[test]
    fn context_merge_op_merges_context_fields_into_output_root() {
        let input = json!({"model": "m"});
        let mut context = Map::new();
        context.insert("messages".to_string(), json!([]));
        context.insert(
            "reasoning_fields".to_string(),
            json!({"reasoning_effort": "high", "reasoning_mode": "auto"}),
        );
        let output = run_stage_with_context(
            V3Stage::RequestInbound,
            "responses",
            &input,
            &NoopOperators,
            Some(&context),
        )
        .expect("context merge stage run");
        assert_eq!(output["reasoning_effort"], json!("high"));
        assert_eq!(output["reasoning_mode"], json!("auto"));
    }
}
