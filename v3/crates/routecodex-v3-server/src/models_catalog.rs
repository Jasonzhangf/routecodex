use routecodex_v3_config::{
    collect_v3_route_group_catalog_model_refs, collect_v3_route_group_direct_provider_models,
    internal::{
        is_v3_hidden_codex_future_model, v3_builtin_catalog_model_ids, v3_builtin_model_defaults,
        V3BuiltinModelDefaults,
    },
    is_v3_route_group_single_provider_visible_model, V3Config05ManifestPublished,
};
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

pub fn build_v3_models_catalog(
    manifest: &V3Config05ManifestPublished,
    routing_group: &str,
    expose_models: &[String],
) -> serde_json::Value {
    let mut data = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    // expose_models 只约束"路由组可达条目"（visible_id）；空 = 全量暴露。
    // 直连面（provider.model）与入口名不受它裁剪：直连面恒暴露，入口名见下方
    // 虚拟条目段。
    let is_routed_exposed = |visible_id: &str| -> bool {
        expose_models.is_empty() || expose_models.iter().any(|id| id == visible_id)
    };
    let scoped_models = collect_v3_route_group_catalog_model_refs(manifest, routing_group);
    // builtin 目录模型清单来自 config 内部配置层（internal.toml [builtin_catalog_models]），
    // 本面不内联具体模型名：路由组内存在对应模型引用时以 builtin 目录入口暴露。
    for builtin_model_id in v3_builtin_catalog_model_ids() {
        let builtin_refs = scoped_models
            .values()
            .filter(|model_ref| {
                model_ref.visible_id == *builtin_model_id || model_ref.model_id == *builtin_model_id
            })
            .collect::<Vec<_>>();
        if builtin_refs.is_empty() {
            continue;
        }
        let capabilities = builtin_refs
            .iter()
            .flat_map(|model_ref| model_ref.capabilities.iter().cloned())
            .collect::<BTreeSet<_>>();
        let capabilities = if capabilities.is_empty() {
            default_builtin_v3_model_capabilities(builtin_model_id)
        } else {
            capabilities
        };
        let mut item = build_v3_codex_model_metadata(
            builtin_model_id,
            builtin_model_id,
            None,
            Some(&capabilities),
            is_v3_route_group_single_provider_visible_model(
                manifest,
                routing_group,
                builtin_model_id,
            ),
        );
        item.insert("owned_by".to_string(), json!("openai"));
        seen.insert(builtin_model_id.to_string());
        if is_routed_exposed(builtin_model_id) {
            data.push(Value::Object(item));
        }
    }
    for model_ref in scoped_models.values() {
        if seen.contains(&model_ref.visible_id) {
            continue;
        }
        if !is_routed_exposed(&model_ref.visible_id) {
            continue;
        }
        let Some(provider) = manifest.providers.get(&model_ref.provider_id) else {
            continue;
        };
        if !provider.enabled {
            continue;
        }
        let Some(model) = provider.models.get(&model_ref.model_id) else {
            continue;
        };
        let mut item = build_v3_codex_model_metadata(
            &model_ref.visible_id,
            &model.id,
            model.max_context_tokens,
            Some(&model_ref.capabilities),
            is_v3_route_group_single_provider_visible_model(
                manifest,
                routing_group,
                &model_ref.visible_id,
            ),
        );
        item.insert(
            "owned_by".to_string(),
            json!(format!("provider:{}", provider.id)),
        );
        item.insert("provider_id".to_string(), json!(provider.id));
        item.insert("canonical_model_id".to_string(), json!(model.id));
        item.insert("wire_model".to_string(), json!(model.wire_name));
        item.insert("aliases".to_string(), json!(model.aliases));
        item.insert(
            "capabilities".to_string(),
            json!(model_ref
                .capabilities
                .iter()
                .filter(|capability| capability.as_str() != "web_search")
                .collect::<Vec<_>>()),
        );
        item.insert(
            "supports_streaming".to_string(),
            json!(model.supports_streaming),
        );
        item.insert(
            "supports_thinking".to_string(),
            json!(model.supports_thinking),
        );
        item.insert("thinking".to_string(), json!(model.thinking));
        item.insert("max_tokens".to_string(), json!(model.max_tokens));
        item.insert(
            "max_context_tokens".to_string(),
            json!(model.max_context_tokens),
        );
        item.insert("features".to_string(), json!(model.features));
        seen.insert(model_ref.visible_id.clone());
        data.push(Value::Object(item));
    }
    // Direct-routing surface: expose `provider.model` only for enabled provider
    // models referenced by the current server's routing_group, so unrouted
    // providers/models are never leaked into this listener's catalog. The
    // reference set must be keyed by `(provider, model)`, never by visible id:
    // two providers may carry models whose visible ids collide, and a
    // `visible_id -> provider` map would silently drop one of them.
    let routed_provider_models =
        collect_v3_route_group_direct_provider_models(manifest, routing_group);
    for provider in manifest.providers.values() {
        if !provider.enabled {
            continue;
        }
        for model in provider.models.values() {
            if !routed_provider_models.contains(&(provider.id.clone(), model.id.clone())) {
                continue;
            }
            let direct_id = format!("{}.{}", provider.id, model.id);
            if seen.contains(&direct_id) {
                continue;
            }
            let item = build_direct_provider_model_catalog_item(&direct_id, provider, model);
            seen.insert(direct_id);
            data.push(Value::Object(item));
        }
    }
    // 入口名（虚拟模型）：始终默认暴露 `auto`，以及 `expose_models` 中不对应任何
    // provider model 的客户端入口标签（例如默认入口 `gpt-5.5`）。若 `expose_models`
    // 使用 `provider/model` 形式引用已路由模型，则继承该模型的真实能力与上下文窗口；
    // 否则 `auto` 聚合当前路由组的可达能力（其余虚拟入口回退到内置预设）。
    for entry_id in std::iter::once("auto").chain(expose_models.iter().map(String::as_str)) {
        if seen.contains(entry_id) || is_v3_hidden_codex_future_model(entry_id) {
            continue;
        }
        if let Some((provider_id, model_id)) = entry_id.split_once('/') {
            if let Some(provider) = manifest.providers.get(provider_id).filter(|p| p.enabled) {
                if let Some(model) = provider.models.get(model_id) {
                    if routed_provider_models.contains(&(provider.id.clone(), model.id.clone())) {
                        let item =
                            build_direct_provider_model_catalog_item(entry_id, provider, model);
                        seen.insert(entry_id.to_string());
                        data.push(Value::Object(item));
                        continue;
                    }
                }
            }
        }
        let capabilities = if entry_id == "auto" {
            let aggregated = scoped_models
                .values()
                .flat_map(|model_ref| model_ref.capabilities.iter().cloned())
                .collect::<BTreeSet<_>>();
            if aggregated.is_empty() {
                default_builtin_v3_model_capabilities(entry_id)
            } else {
                aggregated
            }
        } else {
            default_builtin_v3_model_capabilities(entry_id)
        };
        let mut item =
            build_v3_codex_model_metadata(entry_id, entry_id, None, Some(&capabilities), false);
        item.insert("owned_by".to_string(), json!("routecodex"));
        item.insert("direct_route".to_string(), json!(false));
        seen.insert(entry_id.to_string());
        data.push(Value::Object(item));
    }
    let models = data.clone();
    json!({
        "object": "list",
        "data": data,
        "models": models,
    })
}

struct V3ModelCapabilityProjection {
    input_modalities: Vec<&'static str>,
    supports_image_detail_original: bool,
}

fn build_direct_provider_model_catalog_item(
    visible_id: &str,
    provider: &routecodex_v3_config::V3ProviderManifest,
    model: &routecodex_v3_config::V3ProviderModelManifest,
) -> Map<String, Value> {
    let capabilities = model.capabilities.iter().cloned().collect::<BTreeSet<_>>();
    let mut item = build_v3_codex_model_metadata(
        visible_id,
        &model.id,
        model.max_context_tokens,
        Some(&capabilities),
        true,
    );
    item.insert(
        "owned_by".to_string(),
        json!(format!("provider:{}", provider.id)),
    );
    item.insert("provider_id".to_string(), json!(provider.id));
    item.insert("canonical_model_id".to_string(), json!(model.id));
    item.insert("wire_model".to_string(), json!(model.wire_name));
    item.insert("direct_route".to_string(), json!(true));
    item.insert(
        "capabilities".to_string(),
        json!(model
            .capabilities
            .iter()
            .filter(|capability| capability.as_str() != "web_search")
            .collect::<Vec<_>>()),
    );
    item.insert(
        "supports_streaming".to_string(),
        json!(model.supports_streaming),
    );
    item.insert(
        "supports_thinking".to_string(),
        json!(model.supports_thinking),
    );
    item.insert("max_tokens".to_string(), json!(model.max_tokens));
    item.insert(
        "max_context_tokens".to_string(),
        json!(model.max_context_tokens),
    );
    item
}

/// 内置目录模型默认能力（内部配置真源：internal.toml [builtin_catalog_models.defaults]），
/// 未命中时回退最小能力集 ["text"]。
fn default_builtin_v3_model_capabilities(model_id: &str) -> BTreeSet<String> {
    let capabilities = match v3_builtin_model_defaults(model_id) {
        Some(defaults) => defaults
            .capabilities
            .iter()
            .map(|capability| capability.as_str())
            .collect::<Vec<_>>(),
        None => vec!["text"],
    };
    capabilities
        .into_iter()
        .map(str::to_string)
        .collect::<BTreeSet<_>>()
}

/// reasoning 级别列表构建（effort 顺序来自内部配置 internal.toml
/// [builtin_catalog_models.defaults].reasoning_efforts，描述文案是静态 UI 模板）。
/// 非内置预设模型固定暴露 4 级（low/medium/high/xhigh）。
// @table:decisions object=ReasoningEffortDescription module=models-catalog
const REASONING_EFFORT_DESCRIPTIONS: &[(&str, &str)] = &[
    ("low", "Fast responses with lighter reasoning"),
    (
        "medium",
        "Balances speed and reasoning depth for everyday tasks",
    ),
    ("high", "Greater reasoning depth for complex problems"),
    ("xhigh", "Extra high reasoning depth for complex problems"),
    ("max", "Maximum reasoning depth for the hardest tasks"),
    ("ultra", "Ultra reasoning depth for frontier-grade tasks"),
];

fn build_v3_supported_reasoning_levels(efforts: &[String], has_preset: bool) -> Value {
    let effort_order: Vec<&str> = if has_preset {
        efforts.iter().map(String::as_str).collect()
    } else {
        vec!["low", "medium", "high", "xhigh"]
    };
    Value::Array(
        effort_order
            .iter()
            .map(|effort| {
                let description =
                    routecodex_v3_config::table_fsm::select(REASONING_EFFORT_DESCRIPTIONS, |row| {
                        row.0 == *effort
                    })
                    .map(|row| row.1)
                    .unwrap_or("Reasoning depth for complex tasks");
                json!({"effort": effort, "description": description})
            })
            .collect(),
    )
}

fn build_v3_model_capability_projection(
    capabilities: Option<&BTreeSet<String>>,
    preset: Option<&V3BuiltinModelDefaults>,
) -> V3ModelCapabilityProjection {
    let owned_default;
    let capabilities = match capabilities {
        Some(capabilities) => capabilities,
        None => {
            owned_default = match preset {
                Some(defaults) => defaults.capabilities.iter().cloned().collect(),
                None => ["text"].into_iter().map(str::to_string).collect(),
            };
            &owned_default
        }
    };
    let image_capable = capabilities.contains("multimodal") || capabilities.contains("vision");
    let mut input_modalities = vec!["text"];
    if image_capable {
        input_modalities.push("image");
    }
    V3ModelCapabilityProjection {
        input_modalities,
        supports_image_detail_original: image_capable,
    }
}

fn build_v3_codex_model_metadata(
    visible_id: &str,
    canonical_model_id: &str,
    max_context_tokens: Option<u64>,
    capabilities: Option<&BTreeSet<String>>,
    single_provider: bool,
) -> Map<String, Value> {
    let preset = v3_builtin_model_defaults(canonical_model_id);
    let is_builtin_bare = visible_id == canonical_model_id && preset.is_some();
    let preset_context_window = preset.and_then(|defaults| defaults.context_window);
    let context_window = if is_builtin_bare {
        preset_context_window.or(max_context_tokens)
    } else {
        max_context_tokens.or(preset_context_window)
    }
    .unwrap_or(128_000);
    // preset 模型的描述 / reasoning / 最小客户端版本全部来自内部配置层
    // （internal.toml 必填字段，缺失即解析 fail-fast）；非 preset 模型用
    // 不包含具体模型名的通用默认文案。
    let description = preset
        .map(|defaults| defaults.description.clone())
        .unwrap_or_else(|| "RouteCodex advanced agentic coding model.".to_string());
    let default_reasoning_level = preset
        .map(|defaults| defaults.default_reasoning_level.clone())
        .unwrap_or_else(|| "medium".to_string());
    let minimal_client_version = preset
        .map(|defaults| defaults.minimal_client_version.clone())
        .unwrap_or_else(|| "0.98.0".to_string());
    let supported_reasoning_efforts = preset
        .map(|defaults| defaults.reasoning_efforts.clone())
        .unwrap_or_default();
    let supported_reasoning_levels =
        build_v3_supported_reasoning_levels(&supported_reasoning_efforts, preset.is_some());
    let capability_projection = build_v3_model_capability_projection(capabilities, preset);
    let item = Map::from_iter([
        ("id".to_string(), json!(visible_id)),
        ("object".to_string(), json!("model")),
        ("owned_by".to_string(), json!("provider")),
        ("slug".to_string(), json!(visible_id)),
        ("display_name".to_string(), json!(visible_id)),
        ("base_instructions".to_string(), json!("")),
        ("description".to_string(), json!(description)),
        ("prefer_websockets".to_string(), json!(false)),
        ("support_verbosity".to_string(), json!(single_provider)),
        (
            "default_verbosity".to_string(),
            json!(if single_provider { "low" } else { "none" }),
        ),
        ("apply_patch_tool_type".to_string(), json!("freeform")),
        ("web_search_tool_type".to_string(), json!("text")),
        ("supports_search_tool".to_string(), json!(false)),
        (
            "input_modalities".to_string(),
            json!(capability_projection.input_modalities),
        ),
        (
            "supports_image_detail_original".to_string(),
            json!(capability_projection.supports_image_detail_original),
        ),
        (
            "truncation_policy".to_string(),
            json!({"mode":"tokens","limit":10000}),
        ),
        ("supports_parallel_tool_calls".to_string(), json!(true)),
        (
            "reasoning_summary_format".to_string(),
            json!(if single_provider {
                "experimental"
            } else {
                "none"
            }),
        ),
        (
            "supports_reasoning_summaries".to_string(),
            json!(single_provider),
        ),
        (
            "default_reasoning_summary".to_string(),
            json!(if single_provider { "none" } else { "off" }),
        ),
        (
            "default_reasoning_level".to_string(),
            json!(default_reasoning_level),
        ),
        (
            "supported_reasoning_levels".to_string(),
            supported_reasoning_levels,
        ),
        ("shell_type".to_string(), json!("shell_command")),
        ("visibility".to_string(), json!("list")),
        (
            "minimal_client_version".to_string(),
            json!(minimal_client_version),
        ),
        ("supported_in_api".to_string(), json!(true)),
        ("priority".to_string(), json!(0)),
        (
            "experimental_supported_tools".to_string(),
            // Codex currently consumes this field for recognized experimental tool names such as
            // `test_sync_tool`; `apply_patch` and search are controlled by `apply_patch_tool_type`
            // and `supports_search_tool`, not by this vector.
            json!(Vec::<&str>::new()),
        ),
        ("effective_context_window_percent".to_string(), json!(95)),
        ("context_window".to_string(), json!(context_window)),
        ("max_context_window".to_string(), json!(context_window)),
    ]);
    // gpt-5.6 系列不对外暴露（is_v3_hidden_codex_future_model 在 models catalog 层隐藏），
    // 且 RouteCodex 不支持 responses_lite 请求面（input/instructions 拆分、禁 parallel
    // tool calls、responses_lite header 均未实现）——绝不向 Codex 广告 use_responses_lite
    // 或 tool_mode=code_mode_only，避免客户端切换到未实现的嵌套 exec/wait 入口。
    item
}

#[cfg(test)]
mod tests {
    use super::*;
    use routecodex_v3_config::{compile_v3_config_05_manifest, parse_v3_config_02_authoring};

    #[test]
    fn exposes_routed_models_including_gpt6_and_excludes_unrouted_providers() {
        let manifest = compile_v3_config_05_manifest(
            parse_v3_config_02_authoring(
                r#"
version = 3
[servers.srv_a]
bind = "127.0.0.1"
port = 19192
routing_group = "grp_a"
endpoints = ["responses"]
[servers.srv_a.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "dry_run"]
allowed_transports = ["json", "sse"]
[servers.srv_a.execution.attempt_store]
residence_timeout_ms = 5000

[route_groups.grp_a.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "routed_p", model = "gpt-6.1-sol", priority = 10 },
]

[providers.routed_p]
enabled = true
type = "responses"
base_url = "https://routed.example.invalid/v1"
default_model = "gpt-6.1-sol"
auth = { type = "api_key", entries = [{ alias = "k1", api_key = "sk-1" }] }
[providers.routed_p.models."gpt-6.1-sol"]
wire_name = "gpt-6.1-sol"

[providers.unrouted_p]
enabled = true
type = "responses"
base_url = "https://unrouted.example.invalid/v1"
default_model = "m-unrouted"
auth = { type = "api_key", entries = [{ alias = "k1", api_key = "sk-2" }] }
[providers.unrouted_p.models."m-unrouted"]
wire_name = "m-unrouted"
"#,
            )
            .expect("parse"),
        )
        .expect("compile");

        let catalog =
            build_v3_models_catalog(&manifest, &manifest.servers["srv_a"].routing_group, &[]);
        let ids: Vec<&str> = catalog["data"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["id"].as_str())
            .collect();
        assert!(
            ids.contains(&"gpt-6.1-sol"),
            "routed gpt-6.1-sol missing: {ids:?}; route_groups={:?}; providers={:?}",
            manifest.route_groups.keys().collect::<Vec<_>>(),
            manifest
                .providers
                .iter()
                .map(|(k, v)| (k, v.enabled, v.models.keys().collect::<Vec<_>>()))
                .collect::<Vec<_>>()
        );
        assert!(
            ids.contains(&"routed_p.gpt-6.1-sol"),
            "routed direct id missing: {ids:?}"
        );
        assert!(
            !ids.contains(&"unrouted_p.m-unrouted"),
            "unrouted provider leaked into catalog: {ids:?}"
        );
        assert!(ids.contains(&"auto"));
    }

    #[test]
    fn direct_surface_keeps_every_routed_provider_model_when_visible_ids_collide() {
        let manifest = compile_v3_config_05_manifest(
            parse_v3_config_02_authoring(
                r#"
version = 3
[servers.srv_collide]
bind = "127.0.0.1"
port = 19193
routing_group = "grp_collide"
endpoints = ["responses"]
[servers.srv_collide.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "dry_run"]
allowed_transports = ["json", "sse"]
[servers.srv_collide.execution.attempt_store]
residence_timeout_ms = 5000

[route_groups.grp_collide.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "p_a", model = "shared", priority = 1 },
  { kind = "provider_model", provider = "p_b", model = "shared", priority = 2 },
]

[providers.p_a]
enabled = true
type = "responses"
base_url = "https://p-a.example.invalid/v1"
default_model = "shared"
auth = { type = "api_key", entries = [{ alias = "k1", api_key = "sk-a" }] }
[providers.p_a.models.shared]
wire_name = "shared"

[providers.p_b]
enabled = true
type = "responses"
base_url = "https://p-b.example.invalid/v1"
default_model = "shared"
auth = { type = "api_key", entries = [{ alias = "k1", api_key = "sk-b" }] }
[providers.p_b.models.shared]
wire_name = "shared"

[providers.p_unrouted]
enabled = true
type = "responses"
base_url = "https://p-unrouted.example.invalid/v1"
default_model = "shared"
auth = { type = "api_key", entries = [{ alias = "k1", api_key = "sk-c" }] }
[providers.p_unrouted.models.shared]
wire_name = "shared"
"#,
            )
            .expect("parse"),
        )
        .expect("compile");

        let catalog = build_v3_models_catalog(
            &manifest,
            &manifest.servers["srv_collide"].routing_group,
            &[],
        );
        let ids: Vec<&str> = catalog["data"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|m| m["id"].as_str())
            .collect();
        // Both routed providers must keep their direct id even though they share the
        // same visible id `shared`: the reference set is keyed by provider/model.
        for direct_id in ["p_a.shared", "p_b.shared"] {
            assert!(
                ids.contains(&direct_id),
                "routed direct id {direct_id} lost to a visible-id collision: {ids:?}"
            );
        }
        // Scoping still holds: an enabled but unrouted provider never leaks.
        assert!(
            !ids.contains(&"p_unrouted.shared"),
            "unrouted provider leaked into catalog: {ids:?}"
        );
    }

    #[test]
    fn slash_exposed_and_auto_models_preserve_routed_image_modalities() {
        let manifest = compile_v3_config_05_manifest(
            parse_v3_config_02_authoring(
                r#"
version = 3

[servers.srv_10000]
bind = "127.0.0.1"
port = 10000
routing_group = "grp_10000"
endpoints = ["responses", "openai_chat"]
expose_models = ["omlx/DeepSeek-V4.1-Flash-1214-oQ4e-ngram-mtp"]
[servers.srv_10000.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "dry_run"]
allowed_transports = ["json", "sse"]
[servers.srv_10000.execution.attempt_store]
residence_timeout_ms = 5000

[route_groups.grp_10000.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "omlx", model = "DeepSeek-V4.1-Flash-1214-oQ4e-ngram-mtp", priority = 10 },
]

[providers.omlx]
enabled = true
type = "openai_chat"
base_url = "http://127.0.0.1:8100/v1"
default_model = "DeepSeek-V4.1-Flash-1214-oQ4e-ngram-mtp"
auth = { type = "api_key", entries = [{ alias = "k1", api_key = "sk-1" }] }
[providers.omlx.models."DeepSeek-V4.1-Flash-1214-oQ4e-ngram-mtp"]
wire_name = "DeepSeek-V4.1-Flash-1214-oQ4e-ngram-mtp"
capabilities = ["text", "reasoning", "tools", "multimodal", "vision"]
"#,
            )
            .expect("parse"),
        )
        .expect("compile");

        let server = &manifest.servers["srv_10000"];
        let catalog =
            build_v3_models_catalog(&manifest, &server.routing_group, &server.expose_models);
        let entries = catalog["data"].as_array().unwrap();
        let slash_entry = entries
            .iter()
            .find(|m| m["id"] == "omlx/DeepSeek-V4.1-Flash-1214-oQ4e-ngram-mtp")
            .expect("slash-qualified expose_models entry");
        assert_eq!(slash_entry["input_modalities"], json!(["text", "image"]));
        assert_eq!(slash_entry["supports_image_detail_original"], json!(true));
        let auto_entry = entries
            .iter()
            .find(|m| m["id"] == "auto")
            .expect("auto entry");
        assert_eq!(auto_entry["input_modalities"], json!(["text", "image"]));
        assert_eq!(auto_entry["supports_image_detail_original"], json!(true));
    }

    #[test]
    fn multi_provider_shared_model_exposes_direct_entry_for_every_routed_provider() {
        let manifest = compile_v3_config_05_manifest(
            parse_v3_config_02_authoring(
                r#"
version = 3

[servers.srv_multi]
bind = "127.0.0.1"
port = 4444
routing_group = "grp_multi"
endpoints = ["responses"]
[servers.srv_multi.execution]
allowed_modes = ["direct", "relay"]
allowed_invocation_sources = ["client", "dry_run"]
allowed_transports = ["json", "sse"]
[servers.srv_multi.execution.attempt_store]
residence_timeout_ms = 5000

[route_groups.grp_multi.pools.default]
selection = { strategy = "priority" }
targets = [
  { kind = "provider_model", provider = "p1", model = "shared", priority = 10 },
  { kind = "provider_model", provider = "p2", model = "shared", priority = 5 },
]

[providers.p1]
enabled = true
type = "responses"
base_url = "http://127.0.0.1:8101/v1"
default_model = "shared"
auth = { type = "api_key", entries = [{ alias = "k1", api_key = "sk-1" }] }
[providers.p1.models.shared]
wire_name = "shared"
capabilities = ["text"]
[providers.p1.models.unrouted]
wire_name = "unrouted"
capabilities = ["text"]

[providers.p2]
enabled = true
type = "responses"
base_url = "http://127.0.0.1:8102/v1"
default_model = "shared"
auth = { type = "api_key", entries = [{ alias = "k1", api_key = "sk-2" }] }
[providers.p2.models.shared]
wire_name = "shared"
capabilities = ["text"]
[providers.p2.models.unrouted]
wire_name = "unrouted"
capabilities = ["text"]
"#,
            )
            .expect("parse"),
        )
        .expect("compile");

        let catalog = build_v3_models_catalog(&manifest, "grp_multi", &[]);
        let ids: BTreeSet<&str> = catalog["data"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["id"].as_str())
            .collect();
        assert!(ids.contains("p1.shared"), "missing p1.shared in {ids:?}");
        assert!(ids.contains("p2.shared"), "missing p2.shared in {ids:?}");
        assert!(
            !ids.contains("p1.unrouted"),
            "unexpected p1.unrouted in {ids:?}"
        );
        assert!(
            !ids.contains("p2.unrouted"),
            "unexpected p2.unrouted in {ids:?}"
        );
    }
}
