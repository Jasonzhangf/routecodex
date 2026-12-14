use crate::{V3Error01SourceRaised, V3ErrorSourceKind};

/// Typed post-commit decision consumed by the server's SSE transport boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3SsePostCommitDisposition {
    CloseEof,
    ProjectInternalTerminal,
}

struct SseDispositionRule {
    source: Option<V3ErrorSourceKind>,
    transient_only: bool,
    disposition: V3SsePostCommitDisposition,
}

// A committed stream cannot reselect. The final row covers all other causes.
const SSE_POST_COMMIT_RULES: &[SseDispositionRule] = &[
    SseDispositionRule {
        source: Some(V3ErrorSourceKind::ClientDisconnect),
        transient_only: false,
        disposition: V3SsePostCommitDisposition::CloseEof,
    },
    SseDispositionRule {
        source: Some(V3ErrorSourceKind::TargetPoolExhausted),
        transient_only: false,
        disposition: V3SsePostCommitDisposition::CloseEof,
    },
    SseDispositionRule {
        source: Some(V3ErrorSourceKind::ProviderFailure),
        transient_only: true,
        disposition: V3SsePostCommitDisposition::CloseEof,
    },
    SseDispositionRule {
        source: None,
        transient_only: false,
        disposition: V3SsePostCommitDisposition::ProjectInternalTerminal,
    },
];

pub fn v3_sse_post_commit_disposition(
    source: &V3Error01SourceRaised,
) -> V3SsePostCommitDisposition {
    routecodex_v3_fsm::ordered(SSE_POST_COMMIT_RULES, |rule| {
        rule.source
            .as_ref()
            .is_none_or(|kind| kind == &source.source_kind)
            && (!rule.transient_only
                || crate::is_v3_retryable_transient_stage_code(source.source_stage, &source.code))
    })
    .expect("SSE disposition includes the remaining sources")
    .disposition
}
