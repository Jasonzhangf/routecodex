use routecodex_v3_error::V3ProviderFailureSessionScope;

#[test]
fn failure_session_scope_requires_all_four_isolation_dimensions_before_provider_identity() {
    let scope = V3ProviderFailureSessionScope::new("server-a", "group-a", "session-a")
        .expect("complete request data-plane scope");
    assert_eq!(scope.server_id(), "server-a");
    assert_eq!(scope.routing_group(), "group-a");
    assert_eq!(scope.session_id(), "session-a");

    for invalid in [
        V3ProviderFailureSessionScope::new("", "group-a", "session-a"),
        V3ProviderFailureSessionScope::new("server-a", "", "session-a"),
        V3ProviderFailureSessionScope::new("server-a", "group-a", ""),
    ] {
        assert!(invalid.is_err(), "missing scope dimension must fail-fast");
    }
}

#[test]
fn failure_session_scope_preserves_real_session_and_separates_sessions() {
    let scope_a = V3ProviderFailureSessionScope::new("server-a", "group-a", "session-a")
        .expect("complete request data-plane scope A");
    let scope_b = V3ProviderFailureSessionScope::new("server-a", "group-a", "session-b")
        .expect("complete request data-plane scope B");

    assert_ne!(scope_a, scope_b);
    assert_eq!(scope_a.server_id(), "server-a");
    assert_eq!(scope_a.routing_group(), "group-a");
    assert_eq!(scope_a.session_id(), "session-a");
    assert_eq!(scope_b.session_id(), "session-b");
    assert_ne!(scope_a.session_id(), scope_a.routing_group());
}

#[test]
fn failure_session_scope_route_affinity_key_overrides_session_and_rejects_empty() {
    let base = V3ProviderFailureSessionScope::new("server-a", "group-a", "session-a")
        .expect("complete scope");
    assert_eq!(base.route_affinity_session_id(), Some("session-a"));

    let with_pck = base
        .clone()
        .with_route_affinity_key("  pck-123  ")
        .expect("valid route affinity key");
    assert_eq!(with_pck.session_id(), "session-a");
    assert_eq!(with_pck.route_affinity_session_id(), Some("pck-123"));

    assert!(base.clone().with_route_affinity_key("   ").is_err());

    let request_local =
        V3ProviderFailureSessionScope::new("server-a", "group-a", "request-local-1")
            .expect("request-local scope")
            .as_request_local();
    assert_eq!(request_local.route_affinity_session_id(), None);
}
