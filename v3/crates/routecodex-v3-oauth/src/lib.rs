// feature_id: v3.provider_oauth_credentials
//! Typed OAuth credential declarations, Codex auth.json reading, refresh,
//! and explicit memory/file credential stores for RouteCodex V3.

mod bearer_chip;
mod credential;
mod declaration;
mod error;
mod resolver;

pub use bearer_chip::{
    v3_oauth_resolve_bearer_circuit, V3OAuthBearerDecision, V3OAuthBearerRuleRow,
    V3OAuthCooldownRuleRow, V3OAuthDecisionColdPolicy, V3OAuthDecisionFacts,
    V3OAuthGenerationRuleRow, DEFAULT_OAUTH_BEARER_DECISION_RULES, DEFAULT_OAUTH_COOLDOWN_RULES,
    DEFAULT_OAUTH_GENERATION_RULES,
};
pub use credential::{V3OAuthCredential, V3OAuthRefreshResponse};
pub use declaration::{
    default_refresh_before_seconds, V3OAuthDeclaration, V3OAuthSource, V3OAuthStore,
};
pub use error::V3OAuthError;
pub use resolver::{
    refresh_oauth_after_unauthorized_with_client, resolve_oauth_access_token_with_client,
    resolve_oauth_with_client, V3OAuthCredentialGeneration, V3OAuthRefreshClient,
    V3OAuthResolution,
};
