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
