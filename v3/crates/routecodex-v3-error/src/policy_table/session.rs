//! P05/P06. Every observation selects exactly one evidence action.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEvidenceKind {
    ManualAuth,
    SessionFailure,
    TransientBypass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionSuccessFacts {
    pub evidence: SessionEvidenceKind,
    pub same_identity: bool,
    pub same_session: bool,
    pub newer_success: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionEvidenceAction {
    Retain,
    Clear,
}

pub fn session_evidence_action(facts: SessionSuccessFacts) -> SessionEvidenceAction {
    use SessionEvidenceAction::{Clear, Retain};
    use SessionEvidenceKind::{ManualAuth, SessionFailure, TransientBypass};
    type Row = (
        Option<SessionEvidenceKind>,
        (bool, Option<bool>, Option<bool>),
        SessionEvidenceAction,
    );
    // Evidence, matching identity, newer success, matching session, action.
    // @table:decisions object=SessionEvidence module=provider-health
    #[rustfmt::skip]
    const SESSION_RELEASE_RULES: &[Row] = &[
        (None,                  (false, None,        None),        Retain),
        (None,                  (true,  Some(false), None),        Retain),
        (Some(ManualAuth),      (true,  Some(true),  None),        Retain),
        (Some(TransientBypass), (true,  Some(true),  None),        Clear),
        (Some(SessionFailure),  (true,  Some(true),  Some(false)), Retain),
        (Some(SessionFailure),  (true,  Some(true),  Some(true)),  Clear),
    ];
    routecodex_v3_fsm::decide_one(
        SESSION_RELEASE_RULES,
        |(kind, (identity, newer, session), _)| {
            kind.is_none_or(|value| value == facts.evidence)
                && *identity == facts.same_identity
                && newer.is_none_or(|value| value == facts.newer_success)
                && session.is_none_or(|value| value == facts.same_session)
        },
        |row| row.2,
    )
    .expect("session evidence must have exactly one action")
}

#[test]
fn every_session_evidence_combination_has_one_action() {
    use SessionEvidenceKind::{ManualAuth, SessionFailure, TransientBypass};
    for evidence in [ManualAuth, SessionFailure, TransientBypass] {
        for same_identity in [false, true] {
            for newer_success in [false, true] {
                for same_session in [false, true] {
                    let action = session_evidence_action(SessionSuccessFacts {
                        evidence,
                        same_identity,
                        newer_success,
                        same_session,
                    });
                    if evidence == ManualAuth {
                        assert_eq!(action, SessionEvidenceAction::Retain);
                    }
                }
            }
        }
    }
}
