use super::*;

pub(super) fn settle_terminal_restart_plan(
    dir: &Path,
    declaration: &V3ManagedInstanceDeclaration,
    nonce: &str,
) -> Result<(), V3LifecycleError> {
    let plan = dir.join(RESTART_PLAN_FILE);
    if !regular_handoff_exists(&plan)? {
        return Ok(());
    }
    let cache_path = dir.join("pid.cache");
    let control_path = dir.join("control.json");
    if regular_handoff_exists(&cache_path)? && regular_handoff_exists(&control_path)? {
        let cache: V3ManagedPidCache = read_json(&cache_path)?;
        let control = read_json(&control_path)?;
        if cache.pid == std::process::id()
            && cache.start_nonce == nonce
            && reap::managed_control_matches_generation(declaration, &cache, &control)
        {
            return remove_verified_generation_plan_for_owner(dir, &cache, declaration);
        }
    }
    Err(V3LifecycleError::IdentityMismatch(
        "restart plan cleanup lacks matching managed generation proof".into(),
    ))
}

pub(super) fn remove_verified_generation_plan(
    dir: &Path,
    cache: &V3ManagedPidCache,
    declaration: &V3ManagedInstanceDeclaration,
) -> Result<(), V3LifecycleError> {
    if verify_generation_restart_plan(dir, cache, declaration)? {
        fs::remove_file(dir.join(RESTART_PLAN_FILE))?;
    }
    Ok(())
}

pub(super) fn remove_verified_generation_plan_for_owner(
    dir: &Path,
    cache: &V3ManagedPidCache,
    owner_declaration: &V3ManagedInstanceDeclaration,
) -> Result<(), V3LifecycleError> {
    if verify_generation_restart_plan_for_owner(dir, cache, owner_declaration)? {
        fs::remove_file(dir.join(RESTART_PLAN_FILE))?;
    }
    Ok(())
}

pub(super) fn verify_generation_restart_plan_for_owner(
    dir: &Path,
    owner: &V3ManagedPidCache,
    owner_declaration: &V3ManagedInstanceDeclaration,
) -> Result<bool, V3LifecycleError> {
    let path = dir.join(RESTART_PLAN_FILE);
    if !regular_handoff_exists(&path)? {
        return Ok(false);
    }
    let plan: V3ManagedRestartPlanRecord = read_json(&path)?;
    let target_ok = match plan.target_declaration.as_ref() {
        None => true,
        Some(decl) => {
            same_instance_declaration_except_executable_path(owner_declaration, decl)
                || previous_owner_matches_restart_declaration(owner_declaration, decl)
        }
    };
    if plan.schema_version != SCHEMA_VERSION
        || plan.instance_id != owner.instance_id
        || plan.start_nonce != owner.start_nonce
        || !target_ok
    {
        return Err(V3LifecycleError::IdentityMismatch(
            "restart plan differs from verified managed generation or target".into(),
        ));
    }
    Ok(true)
}

pub(super) fn verify_generation_restart_plan(
    dir: &Path,
    owner: &V3ManagedPidCache,
    target: &V3ManagedInstanceDeclaration,
) -> Result<bool, V3LifecycleError> {
    let path = dir.join(RESTART_PLAN_FILE);
    if !regular_handoff_exists(&path)? {
        return Ok(false);
    }
    let plan: V3ManagedRestartPlanRecord = read_json(&path)?;
    if plan.schema_version != SCHEMA_VERSION
        || plan.instance_id != owner.instance_id
        || plan.start_nonce != owner.start_nonce
        || plan
            .target_declaration
            .as_ref()
            .is_some_and(|decl| decl != target)
    {
        return Err(V3LifecycleError::IdentityMismatch(
            "restart plan differs from verified managed generation or target".into(),
        ));
    }
    Ok(true)
}

pub(super) fn control_restart_plan(
    instance_dir: &Path,
    request: &ControlRequest,
    current: &V3ManagedInstanceDeclaration,
) -> Result<Option<ControlRestartPlan>, String> {
    if request.operation != ControlOperation::Restart {
        return Ok(None);
    }
    let plan_path = instance_dir.join(RESTART_PLAN_FILE);
    let record = if plan_path.exists() {
        let record: V3ManagedRestartPlanRecord = read_json(&plan_path)
            .map_err(|error| format!("restart plan record is unreadable: {error}"))?;
        if record.schema_version != SCHEMA_VERSION
            || record.instance_id != request.instance_id
            || record.start_nonce != request.start_nonce
        {
            return Err("restart plan record does not match current control identity".to_string());
        }
        Some(record)
    } else {
        None
    };
    let executable_path = record
        .as_ref()
        .map(|record| record.executable_path.as_str())
        .unwrap_or(current.executable_path.as_str());
    let executable_path = fs::canonicalize(executable_path).map_err(|error| {
        format!("restart executable path is not a readable executable: {error}")
    })?;
    let executable_metadata = fs::metadata(&executable_path).map_err(|error| error.to_string())?;
    if !executable_metadata.is_file() || executable_metadata.permissions().mode() & 0o111 == 0 {
        return Err("restart executable is not an executable regular file".into());
    }
    let mut declaration = record
        .as_ref()
        .and_then(|record| record.target_declaration.clone())
        .unwrap_or_else(|| current.clone());
    declaration.executable_path = executable_path.display().to_string();
    let valid_declaration = if declaration.instance_id == current.instance_id {
        same_instance_declaration_except_executable_path(current, &declaration)
    } else {
        previous_owner_matches_restart_declaration(current, &declaration)
    };
    if !valid_declaration {
        return Err(
            "restart target declaration does not match the current managed owner".to_string(),
        );
    }
    let lifecycle = V3ManagedLifecycle::new(PathBuf::from(&declaration.config_path))
        .map_err(|error| error.to_string())?;
    let (loaded, manifest) = lifecycle
        .declaration(&executable_path)
        .map_err(|error| format!("restart configuration preparation failed: {error}"))?;
    if !same_instance_declaration_except_executable_path(&loaded, &declaration) {
        return Err("restart configuration changed after target declaration preparation".into());
    }
    validate_auth_handles(&manifest).map_err(|error| error.to_string())?;
    let snapshot_stages = record
        .as_ref()
        .and_then(|record| record.snapshot_stages.as_ref())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let snapshots = record.as_ref().is_some_and(|record| record.snapshots);
    let snapshot_direct = record.as_ref().is_some_and(|record| record.snapshot_direct);
    let sse_dump = record.as_ref().is_some_and(|record| record.sse_dump);
    Ok(Some(ControlRestartPlan {
        control_instance_id: current.instance_id.clone(),
        control_start_nonce: request.start_nonce.clone(),
        declaration,
        executable_path,
        snapshots: snapshots || snapshot_stages.is_some(),
        snapshot_direct,
        snapshot_stages,
        sse_dump,
    }))
}

pub(super) fn remove_restart_plan_for_previous_control_identity(
    instance_dir: &Path,
    start_nonce: &str,
) -> Result<(), V3LifecycleError> {
    let path = instance_dir.join(RESTART_PLAN_FILE);
    if !path.exists() {
        return Ok(());
    }
    let record: V3ManagedRestartPlanRecord = read_json(&path)?;
    if record.start_nonce != start_nonce {
        fs::remove_file(path)?;
    }
    Ok(())
}
