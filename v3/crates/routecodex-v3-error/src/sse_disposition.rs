// @chip:circuit-pure
use crate::{V3Error01SourceRaised, V3ErrorSourceKind};
use pipeline_runtime::operators::{logic, lut};

/// Typed post-commit decision consumed by the server's SSE transport boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3SsePostCommitDisposition {
    CloseEof,
    ProjectInternalTerminal,
}

// A committed stream cannot reselect. The final row covers all other causes.
// @table:decisions object=SsePostCommitDisposition module=error
const SSE_POST_COMMIT_RULES: &[(Option<V3ErrorSourceKind>, bool, V3SsePostCommitDisposition)] = &[
    (
        Some(V3ErrorSourceKind::ClientDisconnect),
        false,
        V3SsePostCommitDisposition::CloseEof,
    ),
    (
        Some(V3ErrorSourceKind::TargetPoolExhausted),
        false,
        V3SsePostCommitDisposition::CloseEof,
    ),
    (
        Some(V3ErrorSourceKind::ProviderFailure),
        true,
        V3SsePostCommitDisposition::CloseEof,
    ),
    (
        None,
        false,
        V3SsePostCommitDisposition::ProjectInternalTerminal,
    ),
];

pub fn v3_sse_post_commit_disposition(
    source: &V3Error01SourceRaised,
) -> V3SsePostCommitDisposition {
    routecodex_v3_fsm::ordered(SSE_POST_COMMIT_RULES, |(kind_opt, transient_only, _)| {
        let kind_ok = lut::cell_eq(*kind_opt, source.source_kind);
        let transient_ok = logic::or(
            logic::not(*transient_only),
            crate::is_v3_retryable_transient_stage_code(source.source_stage, &source.code),
        );
        logic::and(kind_ok, transient_ok)
    })
    .expect("SSE disposition includes the remaining sources")
    .2
}
