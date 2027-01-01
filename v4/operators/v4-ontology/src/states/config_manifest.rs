// @chip:circuit-pure
//! `ConfigManifest` acyclic publication lifecycle.

use crate::sealed::ObjectStateSpec;
use pipeline_runtime::operators::fsm::TransitionRow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigManifestState {
    RawSource,
    Parsed,
    SchemaValidated,
    ResourceRegistryBuilt,
    Published,
    Rejected,
}

impl ObjectStateSpec for ConfigManifestState {
    const INITIAL: Self = Self::RawSource;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigManifestEvent {
    ParseOk,
    ParseFail,
    SchemaOk,
    SchemaFail,
    RegistryOk,
    RegistryFail,
    Publish,
    Reject,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigManifestAction {
    MarkParsed,
    MarkSchemaValidated,
    MarkRegistryBuilt,
    MarkPublished,
    MarkRejected,
}

// @table:transitions id=v4.transitions.config_manifest object=ConfigManifest initial=RawSource terminal=Published,Rejected
pub const CONFIG_MANIFEST_TRANSITIONS: &[TransitionRow<
    ConfigManifestState,
    ConfigManifestEvent,
    ConfigManifestAction,
>] = &[
    TransitionRow {
        from: ConfigManifestState::RawSource,
        on: ConfigManifestEvent::ParseOk,
        to: ConfigManifestState::Parsed,
        action: ConfigManifestAction::MarkParsed,
    },
    TransitionRow {
        from: ConfigManifestState::RawSource,
        on: ConfigManifestEvent::ParseFail,
        to: ConfigManifestState::Rejected,
        action: ConfigManifestAction::MarkRejected,
    },
    TransitionRow {
        from: ConfigManifestState::Parsed,
        on: ConfigManifestEvent::SchemaOk,
        to: ConfigManifestState::SchemaValidated,
        action: ConfigManifestAction::MarkSchemaValidated,
    },
    TransitionRow {
        from: ConfigManifestState::Parsed,
        on: ConfigManifestEvent::SchemaFail,
        to: ConfigManifestState::Rejected,
        action: ConfigManifestAction::MarkRejected,
    },
    TransitionRow {
        from: ConfigManifestState::SchemaValidated,
        on: ConfigManifestEvent::RegistryOk,
        to: ConfigManifestState::ResourceRegistryBuilt,
        action: ConfigManifestAction::MarkRegistryBuilt,
    },
    TransitionRow {
        from: ConfigManifestState::SchemaValidated,
        on: ConfigManifestEvent::RegistryFail,
        to: ConfigManifestState::Rejected,
        action: ConfigManifestAction::MarkRejected,
    },
    TransitionRow {
        from: ConfigManifestState::ResourceRegistryBuilt,
        on: ConfigManifestEvent::Publish,
        to: ConfigManifestState::Published,
        action: ConfigManifestAction::MarkPublished,
    },
    TransitionRow {
        from: ConfigManifestState::ResourceRegistryBuilt,
        on: ConfigManifestEvent::Reject,
        to: ConfigManifestState::Rejected,
        action: ConfigManifestAction::MarkRejected,
    },
];
