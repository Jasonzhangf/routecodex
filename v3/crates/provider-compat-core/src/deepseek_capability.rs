//! Shared, pure DeepSeek capability facts → plan. Executors stay in consumers.
//!
//! Profile and protocol ids are exact; only model ids are trimmed/case-folded.
//! Runtime supplies trimmed profiles; wire supplies raw profiles. This preserves
//! their distinct historical input normalization without a second profile table.

use routecodex_v3_fsm::select;

// @table:decisions object=DeepseekCompatProfiles module=provider-compat-core
const PROFILES: &[&str] = &["chat:deepseek-max", "responses:deepseek-console-go"];
// @table:decisions object=DeepseekCompatModels module=provider-compat-core
const MODELS: &[&str] = &["deepseek-v4-flash", "deepseek-v4.1-flash"];
// @table:decisions object=DeepseekCompatProtocols module=provider-compat-core
const PROTOCOLS: &[&str] = &["openai_chat", "responses"];

#[derive(Debug, Clone, Copy)]
pub struct DeepseekCompatFacts<'a> {
    pub profile: Option<&'a str>,
    pub canonical_model: &'a str,
    pub wire_model: &'a str,
    pub protocol: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeepseekCompatPlan {
    /// Also used by reasoning-effort projection, independently of protocol.
    pub is_deepseek_family: bool,
    pub apply_request_compat: bool,
}

pub fn plan_deepseek_compat(facts: DeepseekCompatFacts<'_>) -> DeepseekCompatPlan {
    let canonical = facts.canonical_model.trim().to_ascii_lowercase();
    let wire = facts.wire_model.trim().to_ascii_lowercase();
    let family = select(PROFILES, |row| Some(*row) == facts.profile).is_some()
        || select(MODELS, |row| *row == canonical).is_some()
        || select(MODELS, |row| *row == wire).is_some();
    DeepseekCompatPlan {
        is_deepseek_family: family,
        apply_request_compat: family && select(PROTOCOLS, |row| *row == facts.protocol).is_some(),
    }
}
