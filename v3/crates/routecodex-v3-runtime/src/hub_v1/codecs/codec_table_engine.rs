//! Shared protocol codec stage, trace, typed payload envelope, and declarative
//! scalar-field mapping operators shared across OpenAI Chat, Anthropic, Gemini,
//! and Responses codecs.

use std::marker::PhantomData;

use serde_json::Value;

use super::{V3HubEntryProtocol, V3HubProviderWireProtocol, V3HubTransportIntent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ProtocolCodecStage {
    ClientInputToHubSemantic,
    HubSemanticToProviderWire,
    ProviderRawToHubResponseSemantic,
    HubResponseSemanticToClientProjection,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct V3ProtocolCodecTrace {
    pub stage: V3ProtocolCodecStage,
    pub entry_protocol: V3HubEntryProtocol,
    pub provider_protocol: V3HubProviderWireProtocol,
    pub transport_intent: V3HubTransportIntent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HubRequestTag;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderWireTag;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HubResponseTag;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientProjectionTag;

#[derive(Debug, Clone, PartialEq)]
pub struct V3ProtocolCodecEnvelope<Tag> {
    pub(super) payload: Value,
    pub(super) trace: V3ProtocolCodecTrace,
    _tag: PhantomData<Tag>,
}

impl<Tag> V3ProtocolCodecEnvelope<Tag> {
    pub(super) fn new(payload: Value, trace: V3ProtocolCodecTrace) -> Self {
        Self {
            payload,
            trace,
            _tag: PhantomData,
        }
    }

    pub fn payload(&self) -> &Value {
        &self.payload
    }

    pub fn trace(&self) -> &V3ProtocolCodecTrace {
        &self.trace
    }

    pub fn into_payload(self) -> Value {
        self.payload
    }
}
