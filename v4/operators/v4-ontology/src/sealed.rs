// @chip:circuit-pure
//! Sealed ontology state containers, validated domain identifiers, and linear
//! dispatch authorization capability tokens backed by `pipeline_runtime::sealed`.

use pipeline_runtime::operators::cmp;
pub use pipeline_runtime::sealed::{CapabilityToken, IdTag, ObjectStateSpec, SealedId, SealedState};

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

pub type ProviderId = SealedId<ProviderTag>;
pub type ServerId = SealedId<ServerTag>;
pub type RequestId = SealedId<RequestTag>;
pub type AttemptId = SealedId<AttemptTag>;

/// Marker tag for [`DispatchAuth`].
#[derive(Debug, PartialEq, Eq)]
pub struct DispatchAuthTag;

/// Linear capability token authorizing exactly one provider dispatch attempt.
/// Intentionally omits `Clone`, `Copy`, `Deserialize`, and `Default`.
#[must_use]
#[derive(Debug, PartialEq, Eq)]
pub struct DispatchAuth(CapabilityToken<DispatchAuthTag, (ProviderId, AttemptId)>);

impl DispatchAuth {
    pub fn provider_id(&self) -> &ProviderId {
        &self.0.payload().0
    }

    pub fn attempt_id(&self) -> &AttemptId {
        &self.0.payload().1
    }

    pub fn consume(self) -> (ProviderId, AttemptId) {
        self.0.consume()
    }
}

/// Owner-only mint gate for `DispatchAuth`: requires an active leased key slot.
pub fn issue_dispatch_auth(
    slot: &SealedState<crate::states::ActiveKeySlotState>,
    provider_id: ProviderId,
    attempt_id: AttemptId,
) -> Result<DispatchAuth, &'static str> {
    CapabilityToken::mint_when(
        cmp::eq(slot.state(), crate::states::ActiveKeySlotState::Leased),
        (provider_id, attempt_id),
        "DISPATCH_AUTH_SLOT_NOT_LEASED",
    )
    .map(DispatchAuth)
}
