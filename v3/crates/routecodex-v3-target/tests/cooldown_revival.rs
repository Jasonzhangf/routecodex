use routecodex_v3_target::{
    resolve_candidate_eligibility, resolve_cooldown_revival_decision,
    V3CandidateEligibilityVerdict::*, V3CandidateLiveFacts, V3CooldownRevivalDecision::*,
    V3HealthBlockKind, V3ScopedFactState,
};

#[test]
fn target_only_revives_permitted_automatic_cooldowns() {
    let decide = |facts: V3CandidateLiveFacts, permission| {
        resolve_cooldown_revival_decision(
            resolve_candidate_eligibility(&facts),
            facts.health_block_kind,
            permission,
        )
    };
    let cooled = V3CandidateLiveFacts {
        health_available: false,
        health_block_kind: V3HealthBlockKind::RevivableAutoCooldown { until_ms: 9234 },
        ..Default::default()
    };
    assert_eq!(
        decide(cooled, true),
        AdmittedCooldownRevival {
            cooldown_until_ms: 9234
        }
    );
    assert_eq!(decide(cooled, false), Rejected(HealthBlocked));
    for permission in [false, true] {
        assert_eq!(decide(Default::default(), permission), AdmittedNormal);
        for health_block_kind in [V3HealthBlockKind::HardBlocked, V3HealthBlockKind::None] {
            assert_eq!(
                decide(
                    V3CandidateLiveFacts {
                        health_block_kind,
                        ..cooled
                    },
                    permission
                ),
                Rejected(HealthBlocked)
            );
        }
        assert_eq!(
            decide(
                V3CandidateLiveFacts {
                    request_provider_exclusion: V3ScopedFactState::Blocked,
                    ..cooled
                },
                permission
            ),
            Rejected(ProviderExcludedForRequest)
        );
        assert_eq!(
            decide(
                V3CandidateLiveFacts {
                    in_flight: 1,
                    max_in_flight: 1,
                    ..cooled
                },
                permission
            ),
            Rejected(ConcurrencySaturated)
        );
        assert_eq!(
            decide(
                V3CandidateLiveFacts {
                    in_flight: 1,
                    max_in_flight: 1,
                    health_block_kind: V3HealthBlockKind::HardBlocked,
                    ..cooled
                },
                permission
            ),
            Rejected(HealthBlocked)
        );
    }
}
