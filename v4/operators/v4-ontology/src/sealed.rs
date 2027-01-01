// @chip:circuit-pure
//! Sealed ontology state containers, validated domain identifiers, and linear
//! dispatch authorization capability tokens.

use pipeline_runtime::operators::{cmp, fsm, logic, mux, parse_gate};

/// Static metadata binding a state enum to its canonical initial state.
pub trait ObjectStateSpec: Copy + PartialEq + Eq + 'static {
    const INITIAL: Self;
}

/// Linear, opaque state container for one managed RouteCodex V4 object.
/// Intentionally omits `Clone`, `Copy`, `Deserialize`, and `Default` so callers
/// can only advance state through table-driven FSM reductions.
#[derive(Debug)]
pub struct SealedState<S: ObjectStateSpec> {
    state: S,
}

impl<S: ObjectStateSpec> SealedState<S> {
    pub const fn init() -> Self {
        Self { state: S::INITIAL }
    }

    pub fn state(&self) -> S {
        self.state
    }

    pub fn advance<E: Copy + PartialEq, A: Copy>(
        self,
        rows: &[fsm::TransitionRow<S, E, A>],
        event: E,
    ) -> Result<(Self, A), &'static str> {
        fsm::transition_reduce(rows, self.state, event)
            .map(|out| (Self { state: out.to }, out.action))
    }
}

const FORBIDDEN_ID_TOKENS: &[&str] = &["..", "/", "\\", "\0"];

fn validate_identifier(raw: &str, err: &'static str) -> Result<String, &'static str> {
    let invalid = logic::or4(
        raw.is_empty(),
        raw.contains(char::is_whitespace),
        parse_gate::contains_any(raw, FORBIDDEN_ID_TOKENS),
        cmp::eq(raw, "."),
    );
    mux::require(logic::not(invalid), err)?;
    Ok(raw.to_owned())
}

/// Tag specifying the error code for a validated sealed identifier.
pub trait IdTag {
    const ERR_CODE: &'static str;
}

/// Marker tag for [`ProviderId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProviderTag;
impl IdTag for ProviderTag {
    const ERR_CODE: &'static str = "INVALID_PROVIDER_ID";
}

/// Marker tag for [`ServerId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ServerTag;
impl IdTag for ServerTag {
    const ERR_CODE: &'static str = "INVALID_SERVER_ID";
}

/// Marker tag for [`RequestId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RequestTag;
impl IdTag for RequestTag {
    const ERR_CODE: &'static str = "INVALID_REQUEST_ID";
}

/// Marker tag for [`AttemptId`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AttemptTag;
impl IdTag for AttemptTag {
    const ERR_CODE: &'static str = "INVALID_ATTEMPT_ID";
}

/// Generic validated identifier (private fields, no `Deserialize` or `Default`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SealedId<Tag> {
    inner: String,
    _tag: std::marker::PhantomData<Tag>,
}

impl<Tag: IdTag> SealedId<Tag> {
    pub fn parse(raw: &str) -> Result<Self, &'static str> {
        validate_identifier(raw, Tag::ERR_CODE).map(|inner| Self {
            inner,
            _tag: std::marker::PhantomData,
        })
    }

    pub fn as_str(&self) -> &str {
        &self.inner
    }
}

pub type ProviderId = SealedId<ProviderTag>;
pub type ServerId = SealedId<ServerTag>;
pub type RequestId = SealedId<RequestTag>;
pub type AttemptId = SealedId<AttemptTag>;

/// Linear capability token authorizing exactly one provider dispatch attempt.
/// Intentionally omits `Clone`, `Copy`, `Deserialize`, and `Default`.
#[must_use]
#[derive(Debug, PartialEq, Eq)]
pub struct DispatchAuth {
    provider_id: ProviderId,
    attempt_id: AttemptId,
}

impl DispatchAuth {
    pub fn provider_id(&self) -> &ProviderId {
        &self.provider_id
    }

    pub fn attempt_id(&self) -> &AttemptId {
        &self.attempt_id
    }

    pub fn consume(self) -> (ProviderId, AttemptId) {
        (self.provider_id, self.attempt_id)
    }
}

/// Owner-only mint gate for `DispatchAuth`: requires an active leased key slot.
pub fn issue_dispatch_auth(
    slot: &SealedState<crate::states::ActiveKeySlotState>,
    provider_id: ProviderId,
    attempt_id: AttemptId,
) -> Result<DispatchAuth, &'static str> {
    mux::require(
        cmp::eq(slot.state(), crate::states::ActiveKeySlotState::Leased),
        "DISPATCH_AUTH_SLOT_NOT_LEASED",
    )?;
    Ok(DispatchAuth {
        provider_id,
        attempt_id,
    })
}
