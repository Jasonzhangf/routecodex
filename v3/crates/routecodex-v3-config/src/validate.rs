use crate::types::*;
use crate::{
    compile_v3_http_sse_keepalive_ms_from_environment, looks_like_secret_literal, validation,
    V3ConfigError,
};
use crate::{memory_raw_capture::compile_memory_raw_capture, runtime_config::compile_runtime};
mod auth;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn validate_schema(
    authoring: V3Config02AuthoringParsed,
) -> Result<V3Config03SchemaValidated, V3ConfigError> {
    if authoring.version != 3 {
        return Err(validation("config.v3.toml version must be 3"));
    }
    if authoring.servers.is_empty() {
        return Err(validation(
            "at least one [servers.<id>] block with bind and port is required in config.toml",
        ));
    }
    if authoring.providers.is_empty() {
        return Err(validation("at least one provider is required"));
    }
    if authoring.route_groups.is_empty() {
        return Err(validation("at least one route group is required"));
    }

    Ok(V3Config03SchemaValidated { authoring })
}
pub(crate) fn build_resource_registry(
    validated: V3Config03SchemaValidated,
) -> Result<V3Config04ResourceRegistryBuilt, V3ConfigError> {
    crate::operation_runner_manifest::validate_and_compile_embedded_operation_runner_manifest()?;
    let authoring = validated.authoring;
    let hub_v1 = compile_hub_v1(authoring.pipelines.hub_v1)?;
    let providers_using_default_model =
        collect_providers_using_default_model(&authoring.forwarders, &authoring.route_groups);
    let compiled_providers =
        compile_providers(authoring.providers, &providers_using_default_model)?;
    let providers = compiled_providers.providers;
    let provider_error_action_policies = compiled_providers.provider_error_action_policies;
    let forwarders = compile_forwarders(authoring.forwarders, &providers)?;
    crate::validate_relations::validate_client_aliases(&providers, &forwarders)?;
    let route_groups = compile_route_groups(authoring.route_groups, &providers, &forwarders)?;
    let http_sse_keepalive_ms = compile_v3_http_sse_keepalive_ms_from_environment()?;
    let servers = compile_servers(
        authoring.servers,
        &route_groups,
        &forwarders,
        hub_v1.is_some(),
        http_sse_keepalive_ms,
        &providers,
    )?;
    let admin_webui = compile_admin_webui(authoring.admin_webui)?;
    ensure_unique_listen_addresses(&servers, admin_webui.as_ref())?;
    if !servers.values().any(|server| server.enabled) {
        return Err(validation("at least one enabled server is required"));
    }

    let mut features = authoring.features;
    features.entry("tool_thinking".to_string()).or_insert(false);

    Ok(V3Config04ResourceRegistryBuilt {
        version: authoring.version,
        hub_v1,
        servers,
        providers,
        forwarders,
        route_groups,
        features,
        debug: compile_debug(authoring.debug)?,
        error: compile_error(authoring.error, provider_error_action_policies)?,
        admin_webui,
        memory_raw_capture: compile_memory_raw_capture(authoring.memory_raw_capture)?,
        runtime: compile_runtime(authoring.runtime)?,
    })
}
pub(crate) fn publish_manifest(
    registry: V3Config04ResourceRegistryBuilt,
) -> Result<V3Config05ManifestPublished, V3ConfigError> {
    let provider_scope_fingerprint = provider_scope_fingerprint(&registry.providers);
    let listener_scope_fingerprints = registry
        .servers
        .iter()
        .filter(|(_, server)| server.enabled)
        .map(|(id, server)| {
            (
                id.clone(),
                listener_scope_fingerprint(id, &server.bind, server.port),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut scope_hasher = sha2::Sha256::new();
    use sha2::Digest;
    for (id, server) in registry.servers.iter().filter(|(_, server)| server.enabled) {
        update_listener_scope_digest(&mut scope_hasher, id, &server.bind, server.port);
    }
    update_provider_scope_digest(&mut scope_hasher, &registry.providers);
    let scope_fingerprint = digest_hex(scope_hasher.finalize());
    Ok(V3Config05ManifestPublished {
        version: registry.version,
        hub_v1: registry.hub_v1,
        servers: registry.servers,
        providers: registry.providers,
        forwarders: registry.forwarders,
        route_groups: registry.route_groups,
        features: registry.features,
        debug: registry.debug,
        error: registry.error,
        memory_raw_capture: registry.memory_raw_capture,
        scope_fingerprint,
        provider_scope_fingerprint,
        listener_scope_fingerprints,
    })
}

fn provider_scope_fingerprint(providers: &BTreeMap<String, V3ProviderManifest>) -> String {
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    update_provider_scope_digest(&mut hasher, providers);
    digest_hex(hasher.finalize())
}

fn update_provider_scope_digest(
    hasher: &mut sha2::Sha256,
    providers: &BTreeMap<String, V3ProviderManifest>,
) {
    use sha2::Digest;
    hasher.update(b"providers");
    hasher.update((providers.len() as u64).to_le_bytes());
    for (provider_id, provider) in providers {
        hasher.update(b"provider_id");
        hasher.update((provider_id.len() as u64).to_le_bytes());
        hasher.update(provider_id.as_bytes());
        hasher.update(b"provider_enabled");
        hasher.update([u8::from(provider.enabled)]);
        hasher.update(b"auth_aliases");
        hasher.update((provider.auth.entries.len() as u64).to_le_bytes());
        for entry in &provider.auth.entries {
            hasher.update((entry.alias.len() as u64).to_le_bytes());
            hasher.update(entry.alias.as_bytes());
        }
        hasher.update(b"model_ids");
        hasher.update((provider.models.len() as u64).to_le_bytes());
        for model_id in provider.models.keys() {
            hasher.update((model_id.len() as u64).to_le_bytes());
            hasher.update(model_id.as_bytes());
        }
    }
}

fn listener_scope_fingerprint(server_id: &str, bind: &str, port: u16) -> String {
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    update_listener_scope_digest(&mut hasher, server_id, bind, port);
    digest_hex(hasher.finalize())
}

fn update_listener_scope_digest(hasher: &mut sha2::Sha256, server_id: &str, bind: &str, port: u16) {
    use sha2::Digest;
    hasher.update((server_id.len() as u64).to_le_bytes());
    hasher.update(server_id.as_bytes());
    hasher.update((bind.len() as u64).to_le_bytes());
    hasher.update(bind.as_bytes());
    hasher.update(port.to_le_bytes());
}

fn digest_hex(digest: impl AsRef<[u8]>) -> String {
    digest
        .as_ref()
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
pub(crate) const HUB_V1_ENTRY_PROTOCOLS: [&str; 4] =
    ["responses", "anthropic", "gemini", "openai_chat"];

fn hub_protocol_position(protocol: &str) -> Option<usize> {
    crate::table_fsm::position(&HUB_V1_ENTRY_PROTOCOLS, |entry| *entry == protocol)
}
use crate::entry_protocol_validation::{
    endpoint_patterns as expected_entry_protocol_endpoint_patterns, EXECUTION_MODES,
};
fn compile_hub_v1(
    authoring: Option<V3HubV1AuthoringConfig>,
) -> Result<Option<V3HubV1Manifest>, V3ConfigError> {
    let Some(mut authoring) = authoring else {
        return Ok(None);
    };
    let defaults = crate::defaults::default_hub_v1_authoring();
    if authoring.skeleton.trim().is_empty() {
        authoring.skeleton = defaults.skeleton.clone();
    }
    if authoring.entry_protocols.is_empty() {
        authoring.entry_protocols = defaults.entry_protocols.clone();
    }
    if authoring.hook_set_id.trim().is_empty() {
        authoring.hook_set_id = defaults.hook_set_id.clone();
    }
    if authoring.entry_protocol_bindings.is_empty() {
        authoring.entry_protocol_bindings = defaults.entry_protocol_bindings.clone();
    }
    if authoring.resources.is_empty() {
        authoring.resources = defaults.resources.clone();
    }
    if authoring.hooks.is_empty() {
        authoring.hooks = defaults.hooks.clone();
    }
    if authoring.skeleton != "hub_v1" {
        return Err(validation("hub_v1 skeleton must be hub_v1"));
    }
    let protocols = authoring
        .entry_protocols
        .iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    if protocols.len() != authoring.entry_protocols.len() {
        return Err(validation(
            "hub_v1 entry_protocols contain duplicate protocol",
        ));
    }
    for protocol in &protocols {
        if hub_protocol_position(protocol).is_none() {
            return Err(validation(format!(
                "hub_v1 unknown entry protocol {protocol}"
            )));
        }
    }
    if protocols.len() != HUB_V1_ENTRY_PROTOCOLS.len() {
        return Err(validation(
            "hub_v1 entry_protocols must declare all closed protocols",
        ));
    }
    let entry_protocol_bindings = compile_entry_protocol_bindings(
        authoring.entry_protocol_bindings,
        &authoring.entry_protocols,
    )?;
    let resources = authoring
        .resources
        .into_iter()
        .map(|(resource_id, resource)| {
            require_id("hub_v1 resource", &resource_id)?;
            Ok((
                resource_id.clone(),
                V3HubResourceManifest {
                    resource_id,
                    kind: resource.kind,
                    scope: resource.scope,
                    may_enter_provider_body: false,
                    may_enter_client_body: false,
                },
            ))
        })
        .collect::<Result<BTreeMap<_, _>, V3ConfigError>>()?;

    let mut hook_ids = BTreeSet::new();
    let mut slots = BTreeSet::new();
    let mut hooks = Vec::with_capacity(authoring.hooks.len());
    for hook in authoring.hooks {
        let expected_id = format!(
            "hub_v1.{}.{}.not_implemented",
            hook.node.node_id(),
            hook.phase.as_str()
        );
        if hook.hook_id != expected_id {
            return Err(validation(format!("hub_v1 unknown hook {}", hook.hook_id)));
        }
        if !hook_ids.insert(hook.hook_id.clone()) {
            return Err(validation(format!(
                "hub_v1 duplicate hook {}",
                hook.hook_id
            )));
        }
        if !slots.insert((hook.node, hook.phase)) {
            return Err(validation(format!(
                "hub_v1 duplicate hook slot {} {}",
                hook.node.node_id(),
                hook.phase.as_str()
            )));
        }
        if hook.requirement == V3HubHookRequirement::Required && !hook.enabled {
            return Err(validation(format!(
                "hub_v1 required hook {} cannot be disabled",
                hook.hook_id
            )));
        }
        let allowed = hook
            .allowed_resources
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        let forbidden = hook
            .forbidden_resources
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        if allowed.len() != hook.allowed_resources.len()
            || forbidden.len() != hook.forbidden_resources.len()
        {
            return Err(validation(format!(
                "hub_v1 hook {} has duplicate resource declaration",
                hook.hook_id
            )));
        }
        for resource_id in allowed.union(&forbidden) {
            if !resources.contains_key(resource_id) {
                return Err(validation(format!(
                    "hub_v1 hook {} references unknown resource {resource_id}",
                    hook.hook_id
                )));
            }
        }
        if let Some(resource_id) = allowed.intersection(&forbidden).next() {
            return Err(validation(format!(
                "hub_v1 hook {} both allows and forbids resource {resource_id}",
                hook.hook_id
            )));
        }
        hooks.push(V3HubHookManifest {
            hook_id: hook.hook_id,
            node: hook.node,
            phase: hook.phase,
            requirement: hook.requirement,
            enabled: hook.enabled,
            priority: hook.priority,
            order: hook.order,
            allowed_resources: allowed.into_iter().collect(),
            forbidden_resources: forbidden.into_iter().collect(),
        });
    }
    for node in V3HubFixedNode::ALL {
        for phase in V3HubHookPhase::ALL {
            if !slots.contains(&(node, phase)) {
                return Err(validation(format!(
                    "hub_v1 hook set is missing required {} hook for {}",
                    phase.as_str(),
                    node.node_id()
                )));
            }
        }
    }
    hooks.sort_by(|left, right| {
        (left.priority, left.order, left.hook_id.as_str()).cmp(&(
            right.priority,
            right.order,
            right.hook_id.as_str(),
        ))
    });
    Ok(Some(V3HubV1Manifest {
        skeleton: "hub_v1".to_string(),
        entry_protocols: HUB_V1_ENTRY_PROTOCOLS
            .iter()
            .map(|value| (*value).to_string())
            .collect(),
        hook_set_id: authoring.hook_set_id,
        entry_protocol_bindings,
        resources,
        hooks,
    }))
}

fn compile_entry_protocol_bindings(
    authoring: Vec<V3EntryProtocolBindingAuthoringConfig>,
    declared_protocols: &[String],
) -> Result<Vec<V3EntryProtocolBindingManifest>, V3ConfigError> {
    let declared = declared_protocols.iter().cloned().collect::<BTreeSet<_>>();
    let mut protocols = BTreeSet::new();
    let mut endpoint_patterns = BTreeSet::new();
    let mut bindings = Vec::with_capacity(authoring.len());

    for binding in authoring {
        let entry_protocol = binding.entry_protocol.trim().to_string();
        if entry_protocol.is_empty() {
            return Err(validation(
                "entry protocol binding has empty entry_protocol",
            ));
        }
        if hub_protocol_position(&entry_protocol).is_none() {
            return Err(validation(format!(
                "hub_v1 unknown entry protocol binding {entry_protocol}"
            )));
        }
        if !declared.contains(&entry_protocol) {
            return Err(validation(format!(
                "hub_v1 config allowed protocol {entry_protocol} lacks entry declaration"
            )));
        }
        if !protocols.insert(entry_protocol.clone()) {
            return Err(validation(format!(
                "hub_v1 duplicate entry protocol binding {entry_protocol}"
            )));
        }
        if binding.endpoint_patterns.is_empty() {
            return Err(validation(format!(
                "hub_v1 entry protocol binding {entry_protocol} endpoint_patterns is empty"
            )));
        }
        let mut normalized_patterns = Vec::with_capacity(binding.endpoint_patterns.len());
        for pattern in binding.endpoint_patterns {
            let pattern = pattern.trim().to_string();
            if pattern.is_empty() {
                return Err(validation(format!(
                    "hub_v1 entry protocol binding {entry_protocol} endpoint pattern is empty"
                )));
            }
            if !endpoint_patterns.insert(pattern.clone()) {
                return Err(validation(format!(
                    "hub_v1 duplicate endpoint pattern {pattern}"
                )));
            }
            normalized_patterns.push(pattern);
        }
        let expected_patterns = expected_entry_protocol_endpoint_patterns(&entry_protocol);
        if normalized_patterns != expected_patterns {
            return Err(validation(format!(
                "hub_v1 entry protocol binding {entry_protocol} endpoint_patterns must be {:?}",
                expected_patterns
            )));
        }
        if crate::table_fsm::select(EXECUTION_MODES, |mode| *mode == binding.execution_mode)
            .is_none()
        {
            let expected = EXECUTION_MODES
                .iter()
                .map(|mode| mode.as_str())
                .collect::<Vec<_>>()
                .join(" or ");
            return Err(validation(format!(
                "hub_v1 {entry_protocol} entry protocol must be {expected}",
            )));
        }
        if binding.protocol_profile_owner.trim().is_empty() {
            return Err(validation(format!(
                "hub_v1 entry protocol binding {entry_protocol} protocol_profile_owner is empty"
            )));
        }
        if binding.forbidden_reentry_behavior.trim().is_empty() {
            return Err(validation(format!(
                "hub_v1 entry protocol binding {entry_protocol} forbidden_reentry_behavior is empty"
            )));
        }
        let runtime_owner_symbol = trim_optional(binding.runtime_owner_symbol);
        let runtime_owner_path = trim_optional(binding.runtime_owner_path);
        let pending_owner_symbol = trim_optional(binding.pending_owner_symbol);
        let pending_owner_path = trim_optional(binding.pending_owner_path);
        match binding.execution_mode {
            V3EntryProtocolExecutionMode::Direct | V3EntryProtocolExecutionMode::Relay => {
                if !binding.implemented {
                    return Err(validation(format!(
                        "hub_v1 entry protocol binding {entry_protocol} direct/relay mode must be implemented"
                    )));
                }
                if runtime_owner_symbol.is_none() || runtime_owner_path.is_none() {
                    return Err(validation(format!(
                        "hub_v1 implemented entry protocol binding {entry_protocol} must declare runtime owner symbol and path"
                    )));
                }
                if pending_owner_symbol.is_some() || pending_owner_path.is_some() {
                    return Err(validation(format!(
                        "hub_v1 implemented entry protocol binding {entry_protocol} must not declare pending owner"
                    )));
                }
            }
            V3EntryProtocolExecutionMode::PendingNotImplemented => {
                if binding.implemented {
                    return Err(validation(format!(
                        "hub_v1 pending entry protocol binding {entry_protocol} must not be implemented"
                    )));
                }
                if pending_owner_symbol.is_none() || pending_owner_path.is_none() {
                    return Err(validation(format!(
                        "hub_v1 pending entry protocol binding {entry_protocol} must declare explicit pending owner symbol and path"
                    )));
                }
                if runtime_owner_symbol.is_some() || runtime_owner_path.is_some() {
                    return Err(validation(format!(
                        "hub_v1 pending entry protocol binding {entry_protocol} must not declare runtime owner"
                    )));
                }
            }
        }

        bindings.push(V3EntryProtocolBindingManifest {
            entry_protocol,
            endpoint_patterns: normalized_patterns,
            execution_mode: binding.execution_mode,
            protocol_profile_owner: binding.protocol_profile_owner.trim().to_string(),
            implemented: binding.implemented,
            forbidden_reentry_behavior: binding.forbidden_reentry_behavior.trim().to_string(),
            runtime_owner_symbol,
            runtime_owner_path,
            pending_owner_symbol,
            pending_owner_path,
        });
    }

    if protocols != declared {
        return Err(validation(
            "hub_v1 entry protocol binding registry must declare all hub_v1 entry protocols",
        ));
    }
    bindings.sort_by(|left, right| {
        let left_index = hub_protocol_position(&left.entry_protocol).expect("validated protocol");
        let right_index = hub_protocol_position(&right.entry_protocol).expect("validated protocol");
        left_index.cmp(&right_index)
    });
    Ok(bindings)
}

fn trim_optional(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn compile_servers(
    authoring: BTreeMap<String, V3ServerAuthoringConfig>,
    route_groups: &BTreeMap<String, V3RouteGroupManifest>,
    forwarders: &BTreeMap<String, V3ForwarderManifest>,
    hub_v1_enabled: bool,
    http_sse_keepalive_ms: u64,
    providers: &BTreeMap<String, V3ProviderManifest>,
) -> Result<BTreeMap<String, V3ServerManifest>, V3ConfigError> {
    authoring
        .into_iter()
        .map(|(id, server)| {
            require_id("server", &id)?;
            if server.bind.trim().is_empty() {
                return Err(validation(format!("server {id} bind is empty")));
            }
            if server.port == 0 && !cfg!(feature = "test-hooks") {
                return Err(validation(format!("server {id} port must be non-zero")));
            }
            if !route_groups.contains_key(&server.routing_group) {
                return Err(validation(format!(
                    "server {id} references unknown routing group {}",
                    server.routing_group
                )));
            }
            if server.endpoints.is_empty() {
                return Err(validation(format!("server {id} has no endpoints")));
            }
            let mut endpoints = BTreeSet::new();
            for endpoint in server.endpoints {
                if hub_protocol_position(&endpoint).is_none() {
                    return Err(validation(format!(
                        "server {id} declares unknown endpoint {endpoint}"
                    )));
                }
                if !endpoints.insert(endpoint.clone()) {
                    return Err(validation(format!(
                        "server {id} declares duplicate endpoint {endpoint}"
                    )));
                }
            }
            server
                .provider_priority_schedule
                .validate(&format!("server {id}.provider_priority_schedule"))
                .map_err(validation)?;
            for entry in &server.provider_priority_schedule.providers {
                if !providers.contains_key(&entry.provider) {
                    return Err(validation(format!(
                        "server {id}.provider_priority_schedule references unknown provider {}",
                        entry.provider
                    )));
                }
            }
            let route_group = route_groups
                .get(&server.routing_group)
                .expect("routing group existence checked above");
            crate::provider_priority_schedule::validate_provider_priority_schedule_tiers(
                &id,
                route_group,
                forwarders,
                &server.provider_priority_schedule,
            )?;
            let execution = match server.execution {
                Some(execution) => Some(compile_server_execution(&id, execution)?),
                None if hub_v1_enabled => Some(compile_server_execution(
                    &id,
                    crate::defaults::default_server_execution(),
                )?),
                None => None,
            };
            Ok((
                id.clone(),
                V3ServerManifest {
                    id,
                    enabled: server.enabled,
                    bind: server.bind,
                    port: server.port,
                    routing_group: server.routing_group,
                    endpoints: crate::table_fsm::matching(&HUB_V1_ENTRY_PROTOCOLS, |endpoint| {
                        crate::table_fsm::member(&endpoints, *endpoint)
                    })
                    .map(|endpoint| (*endpoint).to_string())
                    .collect(),
                    features: server.features,
                    execution,
                    http_sse_keepalive_ms,
                    expose_models: server.expose_models,
                    direct_model_backup_to_default: server.direct_model_backup_to_default,
                    provider_priority_schedule: server.provider_priority_schedule,
                },
            ))
        })
        .collect()
}

fn compile_server_execution(
    server_id: &str,
    authoring: V3ServerExecutionAuthoringConfig,
) -> Result<V3ServerExecutionManifest, V3ConfigError> {
    Ok(V3ServerExecutionManifest {
        allowed_modes: authoring.allowed_modes,
        allowed_invocation_sources: authoring.allowed_invocation_sources,
        allowed_transports: authoring.allowed_transports,
        attempt_store: crate::attempt_store::compile_attempt_store_policy(
            server_id,
            authoring.attempt_store,
        )?,
    })
}

struct V3CompiledProviders {
    providers: BTreeMap<String, V3ProviderManifest>,
    provider_error_action_policies: Vec<V3ProviderErrorActionPolicyAuthoringConfig>,
}

fn compile_providers(
    authoring: BTreeMap<String, V3ProviderAuthoringConfig>,
    providers_using_default_model: &BTreeSet<String>,
) -> Result<V3CompiledProviders, V3ConfigError> {
    let mut providers = BTreeMap::new();
    let mut provider_error_action_policies = Vec::new();
    for (id, provider) in authoring {
        require_id("provider", &id)?;
        if !provider.legacy_provider_type.trim().is_empty() {
            crate::provider_config::validate_provider_protocol(
                &id,
                &provider.legacy_provider_type,
                provider.reasoning_effort,
            )?;
        }
        if provider.models.is_empty() {
            return Err(validation(format!("provider {id} has no models")));
        }
        crate::provider_config::validate_provider_headers(&id, &provider.headers)?;
        if providers_using_default_model.contains(&id)
            && !provider.models.contains_key(&provider.default_model)
        {
            return Err(validation(format!(
                "provider {id} default_model {} is not a canonical models key",
                provider.default_model
            )));
        }
        if provider.sse_first_frame_timeout_ms == Some(0) {
            return Err(validation(format!(
                "provider {id} sse_first_frame_timeout_ms must be non-zero"
            )));
        }
        if provider.sse_first_frame_timeout_ms.unwrap_or(0) > provider.request_timeout_ms {
            return Err(validation(format!(
                "provider {id} sse_first_frame_timeout_ms must not exceed request_timeout_ms"
            )));
        }
        // The remote cap applies to the first-frame setting.
        // The request budget covers setup and non-streaming bodies.
        // Progressing SSE uses the rolling idle timeout.
        if !provider.local {
            if let Some(sse_first_frame_timeout_ms) = provider.sse_first_frame_timeout_ms {
                if sse_first_frame_timeout_ms > V3_PROVIDER_REMOTE_FIRST_BYTE_TIMEOUT_MAX_MS {
                    return Err(validation(format!(
                        "provider {id} sse_first_frame_timeout_ms {sse_first_frame_timeout_ms} \
                         exceeds the {}ms remote first-byte budget; declare local = true only when \
                         the provider runs on this machine.",
                        V3_PROVIDER_REMOTE_FIRST_BYTE_TIMEOUT_MAX_MS
                    )));
                }
            }
        }
        if let Some(concurrency) = &provider.concurrency {
            let verdict = resolve_provider_concurrency_validation(
                provider.local,
                concurrency.wait_until_slot,
                concurrency.backoff_ladder_ms.as_deref(),
            );
            match verdict {
                V3ProviderConcurrencyValidationVerdict::Valid => {}
                V3ProviderConcurrencyValidationVerdict::RejectRemoteLocalOnly => {
                    return Err(validation(format!(
                        "provider {id} concurrency wait_until_slot/backoff_ladder_ms requires local = true"
                    )));
                }
                V3ProviderConcurrencyValidationVerdict::RejectEmptyLadder => {
                    return Err(validation(format!(
                        "provider {id} concurrency backoff_ladder_ms must be non-empty and contain only positive millisecond values"
                    )));
                }
                V3ProviderConcurrencyValidationVerdict::RejectZeroLadder => {
                    return Err(validation(format!(
                        "provider {id} concurrency backoff_ladder_ms must be non-empty and contain only positive millisecond values"
                    )));
                }
            }
        }
        let auth = compile_auth(&id, provider.auth)?;
        if let Some(rotation) = &provider.account_rotation {
            if rotation.period_ms == Some(0)
                || rotation.active_size == Some(0)
                || rotation.members.is_empty()
            {
                return Err(validation(format!(
                    "provider {id} account_rotation requires members and positive period_ms/active_size when set"
                )));
            }
            let mut aliases = BTreeSet::new();
            for alias in &rotation.members {
                if !aliases.insert(alias) || !auth.entries.iter().any(|entry| &entry.alias == alias)
                {
                    return Err(validation(format!(
                        "provider {id} account_rotation member {alias:?} must be a unique declared auth alias"
                    )));
                }
            }
        }
        let models = compile_models(&id, provider.models)?;
        let interfaces = compile_provider_interfaces(
            &id,
            provider.legacy_provider_type,
            provider.base_url,
            provider.responses,
            provider.interfaces,
            &models,
        )?;
        let default_interface = interfaces
            .values()
            .filter(|interface| interface.enabled)
            .find(|interface| interface.id == "default")
            .or_else(|| interfaces.values().find(|interface| interface.enabled))
            .ok_or_else(|| {
                validation(format!("provider {id} must enable at least one interface"))
            })?;
        let provider_type = default_interface.provider_type.clone();
        let base_url = default_interface.base_url.clone();
        let responses = default_interface.responses.clone();
        let semantic_policy_provider_type = (interfaces.len() == 1).then(|| provider_type.clone());
        let health = compile_provider_health(&id, provider.health)?;
        let provider_request_cleanup =
            compile_provider_request_cleanup(&id, provider.provider_request_cleanup)?;
        // v3-native inline provider 只消费已登记给 v3-native 的默认映射
        // （opencode-go -> responses:deepseek-console-go）；v2
        // provider-directory 表里的 cc/lmstudio/minimax 等默认不得静默注入
        // v3-native 配置。显式声明仍优先于编译默认。
        let compatibility_profile = normalize_v3_provider_compatibility_profile(
            provider
                .compatibility_profile
                .or_else(|| resolve_v3_native_provider_default_compatibility_profile(&id)),
        );
        let semantic_error_policy = provider.semantic_error_policy;
        provider_error_action_policies.extend(semantic_error_policy.into_iter().map(|policy| {
            V3ProviderErrorActionPolicyAuthoringConfig {
                policy_id: policy.policy_id,
                scope: V3ProviderErrorPolicyScopeAuthoringConfig {
                    provider_id: Some(id.clone()),
                    provider_type: semantic_policy_provider_type.clone(),
                    model_id: None,
                    routing_group: None,
                },
                matcher: policy.matcher,
                path: policy.path,
                action: policy.action,
            }
        }));
        providers.insert(
            id.clone(),
            V3ProviderManifest {
                id,
                enabled: provider.enabled,
                provider_type,
                base_url: base_url.trim_end_matches('/').to_string(),
                interfaces,
                default_model: provider.default_model,
                auth,
                account_rotation: provider.account_rotation,
                models,
                responses,
                concurrency: provider.concurrency,
                health,
                provider_request_cleanup,
                reasoning_effort: provider.reasoning_effort,
                compatibility_profile,
                headers: provider.headers,
                features: provider.features,
                local: provider.local,
                request_timeout_ms: provider.request_timeout_ms,
                sse_first_frame_timeout_ms: Some(
                    provider
                        .sse_first_frame_timeout_ms
                        .unwrap_or(default_provider_sse_first_frame_timeout_ms()),
                ),
            },
        );
    }
    Ok(V3CompiledProviders {
        providers,
        provider_error_action_policies,
    })
}

fn collect_providers_using_default_model(
    forwarders: &BTreeMap<String, V3ForwarderAuthoringConfig>,
    route_groups: &BTreeMap<String, V3RouteGroupAuthoringConfig>,
) -> BTreeSet<String> {
    let mut providers = BTreeSet::new();
    for forwarder in forwarders.values() {
        for target in &forwarder.targets {
            if target.kind == V3RouteTargetKind::ProviderModel && target.model.is_none() {
                if let Some(provider) = target.provider.as_deref() {
                    providers.insert(provider.to_string());
                }
            }
        }
    }
    for group in route_groups.values() {
        for pool in group.pools.values() {
            for target in &pool.targets {
                if target.kind == V3RouteTargetKind::ProviderModel && target.model.is_none() {
                    if let Some(provider) = target.provider.as_deref() {
                        providers.insert(provider.to_string());
                    }
                }
            }
        }
    }
    providers
}

mod provider_interfaces;

use provider_interfaces::{
    compile_provider_interfaces, normalize_v3_provider_compatibility_profile,
    resolve_v3_native_provider_default_compatibility_profile,
};

fn compile_provider_health(
    provider_id: &str,
    health: Option<V3ProviderHealthAuthoringConfig>,
) -> Result<Option<V3ProviderHealthAuthoringConfig>, V3ConfigError> {
    let Some(health) = health else {
        return Ok(None);
    };
    if health.enabled && health.failure_threshold == 0 {
        return Err(validation(format!(
            "provider {provider_id} health failure_threshold must be positive when enabled"
        )));
    }
    if health.enabled && health.cooldown_ms == 0 {
        return Err(validation(format!(
            "provider {provider_id} health cooldown_ms must be positive when enabled"
        )));
    }
    if let Some(probe_interval_ms) = health.probe_interval_ms {
        if probe_interval_ms == 0 {
            return Err(validation(format!(
                "provider {provider_id} health probe_interval_ms must be positive when configured"
            )));
        }
        if probe_interval_ms > 30 * 60_000 {
            return Err(validation(format!(
                "provider {provider_id} health probe_interval_ms must not exceed 1800000ms"
            )));
        }
    }
    Ok(Some(health))
}

fn compile_provider_request_cleanup(
    provider_id: &str,
    cleanup: V3ProviderRequestCleanupAuthoringConfig,
) -> Result<V3ProviderRequestCleanupAuthoringConfig, V3ConfigError> {
    let mut historical_fields = Vec::new();
    let mut seen = BTreeSet::new();
    for raw_field in cleanup.historical_fields {
        let field = raw_field.trim();
        if field.is_empty() {
            return Err(validation(format!(
                "provider {provider_id} provider_request_cleanup historical_fields contains empty selector"
            )));
        }
        if field.split('.').any(|part| part.trim().is_empty()) {
            return Err(validation(format!(
                "provider {provider_id} provider_request_cleanup historical field {field} contains an empty path segment"
            )));
        }
        if !field
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' || ch == '.')
        {
            return Err(validation(format!(
                "provider {provider_id} provider_request_cleanup historical field {field} contains unsupported selector characters"
            )));
        }
        if !seen.insert(field.to_string()) {
            return Err(validation(format!(
                "provider {provider_id} provider_request_cleanup historical field {field} is duplicated"
            )));
        }
        historical_fields.push(field.to_string());
    }
    Ok(V3ProviderRequestCleanupAuthoringConfig { historical_fields })
}

pub(crate) fn compile_auth(
    provider_id: &str,
    authoring: V3ProviderAuthAuthoringConfig,
) -> Result<V3ProviderAuthManifest, V3ConfigError> {
    auth::compile_auth(provider_id, authoring)
}

fn compile_models(
    provider_id: &str,
    authoring: BTreeMap<String, V3ProviderModelAuthoringConfig>,
) -> Result<BTreeMap<String, V3ProviderModelManifest>, V3ConfigError> {
    let mut names = BTreeSet::new();
    let mut models = BTreeMap::new();
    for (id, model) in authoring {
        require_id("model", &id)?;
        if !names.insert(id.clone()) {
            return Err(validation(format!(
                "provider {provider_id} has duplicate model id {id}"
            )));
        }
        for alias in &model.aliases {
            require_id("model alias", alias)?;
            if !names.insert(alias.clone()) {
                return Err(validation(format!(
                    "provider {provider_id} has ambiguous model name {alias}"
                )));
            }
        }
        let mut capabilities = BTreeSet::new();
        for capability in &model.capabilities {
            if capability == "streaming" {
                return Err(validation(format!(
                    "provider {provider_id} model {id} capability streaming is a transport intent, not a model capability; use supports_streaming"
                )));
            }
            if !capabilities.insert(capability) {
                return Err(validation(format!(
                    "provider {provider_id} model {id} declares duplicate capability {capability}"
                )));
            }
        }
        if model
            .web_search_execution_mode
            .is_metadata_center_local_search()
        {
            return Err(validation(format!(
                "provider {provider_id} model {id} web_search_execution_mode = {} is no longer supported; RouteCodex has no local search backend.",
                model.web_search_execution_mode.as_str()
            )));
        }
        if let Some(binding) = model.web_search_backend.as_deref() {
            if !binding.trim().is_empty() {
                return Err(validation(format!(
                    "provider {provider_id} model {id} declares web_search_backend = {binding}, which is no longer supported; RouteCodex has no local search backend. Remove web_search_backend."
                )));
            }
        }
        if let Some(availability) = model.availability.as_ref() {
            availability
                .validate(&format!("provider {provider_id} model {id}"))
                .map_err(validation)?;
        }
        if !(10_000..=100_000).contains(&model.context_token_estimate_scale_bps) {
            return Err(validation(format!(
                "provider {provider_id} model {id} context_token_estimate_scale_bps must be between 10000 and 100000"
            )));
        }
        models.insert(
            id.clone(),
            V3ProviderModelManifest {
                wire_name: model.wire_name.unwrap_or_else(|| id.clone()),
                id,
                aliases: model.aliases,
                capabilities: model.capabilities,
                web_search_execution_mode: model.web_search_execution_mode,
                supports_streaming: model.supports_streaming,
                supports_thinking: model.supports_thinking,
                thinking: model.thinking,
                max_tokens: model.max_tokens,
                max_context_tokens: model.max_context_tokens.or(Some(200_000)),
                context_token_estimate_scale_bps: model.context_token_estimate_scale_bps,
                exclude_at_estimated_turns: model.exclude_at_estimated_turns,
                features: model.features,
                availability: model.availability,
            },
        );
    }
    Ok(models)
}

fn compile_forwarders(
    authoring: BTreeMap<String, V3ForwarderAuthoringConfig>,
    providers: &BTreeMap<String, V3ProviderManifest>,
) -> Result<BTreeMap<String, V3ForwarderManifest>, V3ConfigError> {
    let forwarder_ids = authoring.keys().cloned().collect::<BTreeSet<_>>();
    let compiled = authoring
        .into_iter()
        .map(|(id, forwarder)| {
            require_id("forwarder", &id)?;
            if forwarder.selection.strategy == V3SelectionStrategy::ActiveQueue {
                return Err(validation("active_queue is supported only by route pools with active_keys"));
            }
            require_id("forwarder model", &forwarder.model)?;
            if forwarder.targets.is_empty() {
                return Err(validation(format!("forwarder {id} has no targets")));
            }
            let mut targets = Vec::new();
            for target in forwarder.targets {
                match target.kind {
                    V3RouteTargetKind::ProviderModel => {
                        let provider = target.provider.as_deref().ok_or_else(|| {
                            validation(format!(
                                "forwarder {id} provider_model target missing provider"
                            ))
                        })?;
                        let model = target.model.as_deref().ok_or_else(|| {
                            validation(format!(
                                "forwarder {id} provider_model target missing model"
                            ))
                        })?;
                        validate_provider_model_ref(
                            &format!("forwarder {id}"),
                            provider,
                            model,
                            providers,
                        )?;
                        validate_auth_alias_ref(
                            &format!("forwarder {id}"),
                            provider,
                            target.key.as_deref(),
                            providers,
                        )?;
                        validate_provider_interface_ref(
                            &format!("forwarder {id}"),
                            provider,
                            target.interface.as_deref(),
                            providers,
                        )?;
                        if target.id.is_some() {
                            return Err(validation(format!(
                                "forwarder {id} provider_model target cannot define id"
                            )));
                        }
                    }
                    V3RouteTargetKind::Forwarder => {
                        let child = target.id.as_deref().ok_or_else(|| {
                            validation(format!("forwarder {id} forwarder target missing id"))
                        })?;
                        if !forwarder_ids.contains(child) {
                            return Err(validation(format!(
                                "forwarder {id} references unknown forwarder {child}"
                            )));
                        }
                        if target.provider.is_some()
                            || target.model.is_some()
                            || target.key.is_some()
                            || target.interface.is_some()
                        {
                            return Err(validation(format!(
                                "forwarder {id} forwarder target cannot define provider/model/key/interface"
                            )));
                        }
                    }
                }
                validate_selection_weight(
                    &format!("forwarder {id}"),
                    &forwarder.selection,
                    target.priority,
                    target.weight,
                )?;
                targets.push(V3ForwarderTargetManifest {
                    kind: target.kind,
                    id: target.id,
                    provider: target.provider,
                    model: target.model,
                    key: target.key,
                    interface: target.interface,
                    priority: target.priority,
                    weight: target.weight,
                });
            }
            Ok((
                id.clone(),
                V3ForwarderManifest {
                    id,
                    enabled: forwarder.enabled,
                    model: forwarder.model,
                    aliases: forwarder.aliases,
                    selection: forwarder.selection,
                    targets,
                    features: forwarder.features,
                },
            ))
        })
        .collect::<Result<BTreeMap<_, _>, V3ConfigError>>()?;
    crate::validate_relations::validate_forwarder_cycles(&compiled)?;
    Ok(compiled)
}

fn compile_route_groups(
    authoring: BTreeMap<String, V3RouteGroupAuthoringConfig>,
    providers: &BTreeMap<String, V3ProviderManifest>,
    forwarders: &BTreeMap<String, V3ForwarderManifest>,
) -> Result<BTreeMap<String, V3RouteGroupManifest>, V3ConfigError> {
    authoring
        .into_iter()
        .map(|(group_id, group)| {
            require_id("route group", &group_id)?;
            let default_pool = group.pools.get("default").ok_or_else(|| {
                validation(format!("route group {group_id} must define default pool"))
            })?;
            if default_pool.targets.is_empty() {
                return Err(validation(format!(
                    "route group {group_id} default pool is empty"
                )));
            }
            let mut route_object_ids = BTreeSet::new();
            for (pool_id, pool) in &group.pools {
                if let Some(route_object) = pool.route_object.as_deref() {
                    require_id("route object", route_object)?;
                    if pool_id == "default" {
                        return Err(validation(format!(
                            "route group {group_id} default pool cannot bind a route object"
                        )));
                    }
                    if !route_object_ids.insert(route_object) {
                        return Err(validation(format!(
                            "route group {group_id} duplicate route object {route_object}"
                        )));
                    }
                }
            }
            if let Some(compact_route_object) = group.compact_route_object.as_deref() {
                require_id("compact route object", compact_route_object)?;
                let compact_pool = group.pools.get("compact").ok_or_else(|| {
                    validation(format!(
                        "route group {group_id} compact route object requires compact pool"
                    ))
                })?;
                if compact_pool.route_object.as_deref() != Some(compact_route_object) {
                    return Err(validation(format!(
                        "route group {group_id} compact route object {compact_route_object} must bind compact pool"
                    )));
                }
            }
            let compact_route_object = group.compact_route_object.clone();
            let route_policies = compile_route_policies(
                &group_id,
                &group.route_policies,
                &group.pools,
                compact_route_object.as_deref(),
            )?;
            let pools = group
                .pools
                .into_iter()
                .map(|(pool_id, pool)| {
                    require_id("route pool", &pool_id)?;
                    let mut targets = Vec::new();
                    let match_rule = match (pool_id.as_str(), pool.match_rule) {
                        ("default", Some(_)) => {
                            return Err(validation(format!(
                                "route group {group_id} default pool cannot declare match or precedence"
                            )))
                        }
                        ("default", None) => None,
                        (_, Some(match_rule)) => {
                            Some(compile_pool_match(&group_id, &pool_id, match_rule)?)
                        }
                        (_, None) => {
                            return Err(validation(format!(
                                "route group {group_id} non-default pool {pool_id} must declare match"
                            )))
                        }
                    };
                    for target in pool.targets {
                        match target.kind {
                            V3RouteTargetKind::ProviderModel => {
                                let provider = target.provider.as_deref().ok_or_else(|| {
                                    validation(format!("route group {group_id} pool {pool_id} provider_model target missing provider"))
                                })?;
                                let model = target.model.as_deref().ok_or_else(|| {
                                    validation(format!("route group {group_id} pool {pool_id} provider_model target missing model"))
                                })?;
                                validate_provider_model_ref(&format!("route group {group_id} pool {pool_id}"), provider, model, providers)?;
                                validate_auth_alias_ref(&format!("route group {group_id} pool {pool_id}"), provider, target.key.as_deref(), providers)?;
                                validate_provider_interface_ref(&format!("route group {group_id} pool {pool_id}"), provider, target.interface.as_deref(), providers)?;
                                if target.id.is_some() {
                                    return Err(validation(format!("route group {group_id} pool {pool_id} provider_model target cannot define id")));
                                }
                            }
                            V3RouteTargetKind::Forwarder => {
                                let id = target.id.as_deref().ok_or_else(|| {
                                    validation(format!("route group {group_id} pool {pool_id} forwarder target missing id"))
                                })?;
                                if !forwarders.contains_key(id) {
                                    return Err(validation(format!(
                                        "route group {group_id} pool {pool_id} references unknown forwarder {id}"
                                    )));
                                }
                                if target.provider.is_some() || target.model.is_some() || target.key.is_some() {
                                    return Err(validation(format!("route group {group_id} pool {pool_id} forwarder target cannot define provider/model/key")));
                                }
                                if target.interface.is_some() {
                                    return Err(validation(format!(
                                        "route group {group_id} pool {pool_id} forwarder target cannot define interface"
                                    )));
                                }
                            }
                        }
                        validate_selection_weight(
                            &format!("route group {group_id} pool {pool_id}"),
                            &pool.selection,
                            target.priority,
                            target.weight,
                        )?;
                        targets.push(V3RoutePoolTargetManifest {
                            kind: target.kind,
                            id: target.id,
                            provider: target.provider,
                            model: target.model,
                            key: target.key,
                            interface: target.interface,
                            priority: target.priority,
                            weight: target.weight,
                        });
                    }
                    Ok((
                        pool_id.clone(),
                        V3RoutePoolManifest {
                            id: pool_id,
                            selection: pool.selection,
                            active_keys: pool.active_keys,
                            route_object: pool.route_object,
                            match_rule,
                            targets,
                            features: pool.features,
                        },
                    ))
                })
                .collect::<Result<BTreeMap<_, _>, V3ConfigError>>()?;
            for pool in pools.values() {
                validate_active_keys(pool, providers, forwarders)?;
            }
            Ok((
                group_id.clone(),
                V3RouteGroupManifest {
                    id: group_id,
                    pools,
                    compact_route_object,
                    route_policies,
                    features: group.features,
                },
            ))
        })
        .collect()
}

fn validate_active_keys(
    pool: &V3RoutePoolManifest,
    providers: &BTreeMap<String, V3ProviderManifest>,
    forwarders: &BTreeMap<String, V3ForwarderManifest>,
) -> Result<(), V3ConfigError> {
    let Some(policy) = &pool.active_keys else {
        if pool.selection.strategy == V3SelectionStrategy::ActiveQueue {
            return Err(validation("active_queue requires active_keys"));
        }
        return Ok(());
    };
    if !matches!(
        pool.selection.strategy,
        V3SelectionStrategy::ActiveQueue
            | V3SelectionStrategy::RoundRobin
            | V3SelectionStrategy::Sticky
    ) {
        return Err(validation(
            "active_keys supports active_queue, round_robin, or sticky selection only",
        ));
    }
    let mut unique = BTreeSet::new();
    for member in &policy.members {
        if !unique.insert(member) {
            return Err(validation(format!(
                "active_keys repeats provider/alias {}/{}",
                member.provider, member.alias
            )));
        }
        let Some(provider) = providers.get(&member.provider) else {
            return Err(validation(format!(
                "active_keys references unknown provider {}",
                member.provider
            )));
        };
        if provider.account_rotation.is_some() {
            return Err(validation(format!(
                "pool {} active_keys cannot select provider {} with provider account_rotation",
                pool.id, member.provider
            )));
        }
        validate_auth_alias_ref(
            "active_keys",
            &member.provider,
            Some(&member.alias),
            providers,
        )?;
        if !pool
            .targets
            .iter()
            .any(|target| active_member_reachable(target, member, forwarders))
        {
            return Err(validation(format!(
                "active_keys member {}/{} is outside declared pool targets",
                member.provider, member.alias
            )));
        }
    }
    Ok(())
}

fn active_member_reachable(
    target: &V3RoutePoolTargetManifest,
    member: &V3ActiveKeyMember,
    forwarders: &BTreeMap<String, V3ForwarderManifest>,
) -> bool {
    match target.kind {
        V3RouteTargetKind::ProviderModel => {
            target.provider.as_ref() == Some(&member.provider)
                && target.key.as_ref().is_none_or(|key| key == &member.alias)
        }
        V3RouteTargetKind::Forwarder => target
            .id
            .as_ref()
            .and_then(|id| forwarders.get(id))
            .is_some_and(|forwarder| {
                forwarder.targets.iter().any(|nested| {
                    active_member_reachable(
                        &V3RoutePoolTargetManifest {
                            kind: nested.kind.clone(),
                            id: nested.id.clone(),
                            provider: nested.provider.clone(),
                            model: nested.model.clone(),
                            key: nested.key.clone(),
                            interface: nested.interface.clone(),
                            priority: nested.priority,
                            weight: nested.weight,
                        },
                        member,
                        forwarders,
                    )
                })
            }),
    }
}

fn compile_route_policies(
    group_id: &str,
    policies: &[V3RoutePolicyAuthoringConfig],
    pools: &BTreeMap<String, V3RoutePoolAuthoringConfig>,
    compact_route_object: Option<&str>,
) -> Result<Vec<V3RoutePolicyManifest>, V3ConfigError> {
    let compact_pool_id = compact_route_object.and_then(|route_object| {
        pools.iter().find_map(|(pool_id, pool)| {
            (pool.route_object.as_deref() == Some(route_object)).then_some(pool_id.as_str())
        })
    });
    let mut policy_ids = BTreeSet::new();
    policies
        .iter()
        .map(|policy| {
            require_id("route policy", &policy.id)?;
            if !policy_ids.insert(policy.id.as_str()) {
                return Err(validation(format!(
                    "route group {group_id} duplicate route policy {}",
                    policy.id
                )));
            }
            let route_pool = policy.action.select_route_pool.trim();
            if route_pool.is_empty() || !pools.contains_key(route_pool) {
                return Err(validation(format!(
                    "route group {group_id} route policy {} references unknown route pool {}",
                    policy.id, policy.action.select_route_pool
                )));
            }
            let condition = match &policy.condition {
                V3RouteConditionAuthoringConfig::CurrentCompaction => {
                    if compact_pool_id != Some(route_pool) {
                        return Err(validation(format!(
                            "route group {group_id} compaction policy {} must select compact pool",
                            policy.id
                        )));
                    }
                    V3RouteConditionManifest::CurrentCompaction
                }
            };
            Ok(V3RoutePolicyManifest {
                id: policy.id.clone(),
                precedence: policy.precedence,
                condition,
                action: V3RouteActionManifest {
                    select_route_pool: route_pool.to_string(),
                },
            })
        })
        .collect()
}

fn compile_pool_match(
    group_id: &str,
    pool_id: &str,
    authoring: V3RoutePoolMatchAuthoringConfig,
) -> Result<V3RoutePoolMatchManifest, V3ConfigError> {
    let precedence = authoring.precedence.ok_or_else(|| {
        validation(format!(
            "route group {group_id} non-default pool {pool_id} must declare precedence"
        ))
    })?;
    if pool_id == "longcontext" && authoring.min_input_tokens.is_none() {
        return Err(validation(format!(
            "route group {group_id} longcontext pool must declare min_input_tokens"
        )));
    }
    if authoring.entry_protocol.is_none()
        && authoring.models.is_empty()
        && authoring.required_capabilities.is_empty()
        && authoring.min_input_tokens.is_none()
        && authoring.max_input_tokens.is_none()
    {
        return Err(validation(format!(
            "route group {group_id} pool {pool_id} pool match has no criteria"
        )));
    }
    if matches!(
        (authoring.min_input_tokens, authoring.max_input_tokens),
        (Some(min), Some(max)) if min > max
    ) {
        return Err(validation(format!(
            "route group {group_id} pool {pool_id} pool match token range is invalid"
        )));
    }
    let models =
        unique_sorted_nonempty_values(group_id, pool_id, "models", authoring.models, None)?;
    if authoring
        .required_capabilities
        .iter()
        .any(|capability| capability == "streaming")
    {
        return Err(validation(format!(
            "route group {group_id} pool {pool_id} required_capabilities streaming is a transport intent, not a route capability"
        )));
    }
    let required_capabilities = unique_sorted_nonempty_values(
        group_id,
        pool_id,
        "required_capabilities",
        authoring.required_capabilities,
        Some(&[
            "text",
            "reasoning",
            "thinking",
            "coding",
            "main",
            "sub",
            "longcontext",
            "tools",
            "search",
            "web_search",
            "multimodal",
            "vision",
            "tool_outputs",
        ]),
    )?;
    let entry_protocol = match authoring.entry_protocol {
        Some(protocol) if hub_protocol_position(&protocol).is_some() => Some(protocol),
        Some(protocol) => {
            return Err(validation(format!(
                "route group {group_id} pool {pool_id} pool match entry_protocol contains unknown value {protocol}"
            )))
        }
        None => None,
    };
    Ok(V3RoutePoolMatchManifest {
        precedence,
        entry_protocol,
        models,
        required_capabilities,
        min_input_tokens: authoring.min_input_tokens,
        max_input_tokens: authoring.max_input_tokens,
    })
}

fn unique_sorted_nonempty_values(
    group_id: &str,
    pool_id: &str,
    field: &str,
    values: Vec<String>,
    allowed: Option<&[&str]>,
) -> Result<Vec<String>, V3ConfigError> {
    let mut unique = BTreeSet::new();
    for value in values {
        if value.trim().is_empty() {
            return Err(validation(format!(
                "route group {group_id} pool {pool_id} pool match {field} contains empty value"
            )));
        }
        if allowed.is_some_and(|allowed| {
            crate::table_fsm::select(allowed, |entry| *entry == value).is_none()
        }) {
            return Err(validation(format!(
                "route group {group_id} pool {pool_id} pool match {field} contains unknown value {value}"
            )));
        }
        if !unique.insert(value.clone()) {
            return Err(validation(format!(
                "route group {group_id} pool {pool_id} pool match {field} contains duplicate value {value}"
            )));
        }
    }
    Ok(unique.into_iter().collect())
}

fn validate_provider_model_ref(
    owner: &str,
    provider_id: &str,
    model_id: &str,
    providers: &BTreeMap<String, V3ProviderManifest>,
) -> Result<(), V3ConfigError> {
    let provider = providers
        .get(provider_id)
        .ok_or_else(|| validation(format!("{owner} references unknown provider {provider_id}")))?;
    if !provider.models.contains_key(model_id) {
        return Err(validation(format!(
            "{owner} provider {provider_id} does not declare canonical model {model_id}"
        )));
    }
    Ok(())
}

fn validate_auth_alias_ref(
    owner: &str,
    provider_id: &str,
    alias: Option<&str>,
    providers: &BTreeMap<String, V3ProviderManifest>,
) -> Result<(), V3ConfigError> {
    let Some(alias) = alias else {
        return Ok(());
    };
    let provider = &providers[provider_id];
    if !provider
        .auth
        .entries
        .iter()
        .any(|entry| entry.alias == alias)
    {
        return Err(validation(format!(
            "{owner} provider {provider_id} references unknown auth alias {alias}"
        )));
    }
    Ok(())
}

fn validate_provider_interface_ref(
    owner: &str,
    provider_id: &str,
    interface_id: Option<&str>,
    providers: &BTreeMap<String, V3ProviderManifest>,
) -> Result<(), V3ConfigError> {
    let Some(interface_id) = interface_id else {
        return Ok(());
    };
    let provider = &providers[provider_id];
    let interface = provider.interfaces.get(interface_id).ok_or_else(|| {
        validation(format!(
            "{owner} provider {provider_id} references unknown interface {interface_id}"
        ))
    })?;
    if !interface.enabled {
        return Err(validation(format!(
            "{owner} provider {provider_id} interface {interface_id} is disabled"
        )));
    }
    Ok(())
}

pub(crate) fn compile_debug(
    authoring: V3DebugAuthoringConfig,
) -> Result<V3DebugManifest, V3ConfigError> {
    let debug_log_file = authoring.log_file.as_deref();
    if debug_log_file.is_some_and(|p| p.trim().is_empty()) {
        return Err(validation("debug log_file cannot be empty"));
    }
    let debug_drop_log_file = authoring.projection_drop_log_file.as_deref();
    if debug_drop_log_file.is_some_and(|p| p.trim().is_empty()) {
        return Err(validation("debug projection_drop_log_file cannot be empty"));
    }
    let snapshot_stages = authoring
        .snapshot_stages
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    Ok(V3DebugManifest {
        log_console: authoring.log_console,
        log_file: authoring.log_file,
        projection_drop_log_file: authoring.projection_drop_log_file,
        snapshots: authoring.snapshots,
        // Preserve the explicit authoring authorization; the runtime still
        // decides which lifecycle stages may write samples.
        codex_samples: authoring.codex_samples.unwrap_or(false),
        snapshot_stages,
        snapshot_direct: authoring.snapshot_direct.unwrap_or(true),
        dry_run: authoring.dry_run,
        retention: authoring.retention,
        full_codex_sampling: false,
    })
}

mod provider_error_policy;

use provider_error_policy::{compile_error, validate_selection_weight};

fn compile_admin_webui(
    authoring: V3AdminWebuiAuthoringConfig,
) -> Result<Option<V3AdminWebuiManifest>, V3ConfigError> {
    // ROUTECODEX_V3_ADMIN_BIND overrides authoring for dev/test scenarios
    // (e.g., CLI tests that pre-bind port 8777 to verify lifecycle release).
    let env_bind = std::env::var("ROUTECODEX_V3_ADMIN_BIND").ok();
    let (enabled, bind, port) = if let Some(env_val) = env_bind {
        let val = env_val.trim();
        if !val.is_empty() {
            let parts: Vec<&str> = val.rsplitn(2, ':').collect();
            if parts.len() == 2 {
                let port_str = parts[0];
                let ip = parts[1];
                let port: u16 = port_str.parse().unwrap_or(8777);
                (true, ip.to_string(), port)
            } else {
                (authoring.enabled, authoring.bind.clone(), authoring.port)
            }
        } else {
            (authoring.enabled, authoring.bind.clone(), authoring.port)
        }
    } else {
        (authoring.enabled, authoring.bind.clone(), authoring.port)
    };
    if bind.trim().is_empty() {
        return Err(validation("admin_webui bind is empty"));
    }
    if port == 0 {
        return Err(validation("admin_webui port must be non-zero"));
    }
    if !enabled {
        return Ok(None);
    }
    Ok(Some(V3AdminWebuiManifest {
        enabled: true,
        bind,
        port,
    }))
}

fn ensure_unique_listen_addresses(
    servers: &BTreeMap<String, V3ServerManifest>,
    admin_webui: Option<&V3AdminWebuiManifest>,
) -> Result<(), V3ConfigError> {
    let mut addresses = BTreeSet::new();
    for server in servers.values().filter(|server| server.enabled) {
        let address = format!("{}:{}", server.bind, server.port);
        if !addresses.insert(address.clone()) {
            return Err(validation(format!(
                "enabled servers share listen address {address}"
            )));
        }
    }
    if let Some(admin) = admin_webui.filter(|admin| admin.enabled) {
        let address = format!("{}:{}", admin.bind, admin.port);
        if !addresses.insert(address.clone()) {
            return Err(validation(format!(
                "enabled admin_webui shares listen address {address}"
            )));
        }
    }
    Ok(())
}

fn require_id(kind: &str, id: &str) -> Result<(), V3ConfigError> {
    if id.trim().is_empty() {
        Err(validation(format!("{kind} id is empty")))
    } else {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum V3ProviderConcurrencyValidationVerdict {
    Valid,
    RejectRemoteLocalOnly,
    RejectEmptyLadder,
    RejectZeroLadder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct V3ProviderConcurrencyValidationFacts {
    is_local: bool,
    wait_until_slot: bool,
    has_ladder: bool,
    ladder_empty: bool,
    ladder_has_zero: bool,
}

type V3ProviderConcurrencyValidationRuleRow = (
    &'static str,
    fn(&V3ProviderConcurrencyValidationFacts) -> bool,
    V3ProviderConcurrencyValidationVerdict,
);

// @table:decisions object=ProviderConcurrencyConfigValidation module=config
const PROVIDER_CONCURRENCY_VALIDATION_TABLE: &[V3ProviderConcurrencyValidationRuleRow] = &[
    (
        "remote_provider_uses_local_only_fields",
        |f| !f.is_local && (f.wait_until_slot || f.has_ladder),
        V3ProviderConcurrencyValidationVerdict::RejectRemoteLocalOnly,
    ),
    (
        "empty_backoff_ladder",
        |f| f.is_local && f.has_ladder && f.ladder_empty,
        V3ProviderConcurrencyValidationVerdict::RejectEmptyLadder,
    ),
    (
        "zero_backoff_ladder_entry",
        |f| f.is_local && f.has_ladder && !f.ladder_empty && f.ladder_has_zero,
        V3ProviderConcurrencyValidationVerdict::RejectZeroLadder,
    ),
    (
        "valid_concurrency_config",
        |f| {
            (!f.is_local && !f.wait_until_slot && !f.has_ladder)
                || (f.is_local && (!f.has_ladder || (!f.ladder_empty && !f.ladder_has_zero)))
        },
        V3ProviderConcurrencyValidationVerdict::Valid,
    ),
];

fn resolve_provider_concurrency_validation(
    is_local: bool,
    wait_until_slot: bool,
    backoff_ladder_ms: Option<&[u64]>,
) -> V3ProviderConcurrencyValidationVerdict {
    let facts = V3ProviderConcurrencyValidationFacts {
        is_local,
        wait_until_slot,
        has_ladder: backoff_ladder_ms.is_some(),
        ladder_empty: backoff_ladder_ms.is_some_and(|l| l.is_empty()),
        ladder_has_zero: backoff_ladder_ms.is_some_and(|l| l.contains(&0)),
    };
    routecodex_v3_fsm::decide_one(
        PROVIDER_CONCURRENCY_VALIDATION_TABLE,
        |&(_, matches, _)| matches(&facts),
        |&(_, _, verdict)| verdict,
    )
    .expect("ProviderConcurrencyConfigValidation table must match exactly one row")
}

#[cfg(test)]
#[path = "validate_tests.rs"]
mod tests;
