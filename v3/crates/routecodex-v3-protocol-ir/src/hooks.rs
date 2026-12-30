use serde_json::value::RawValue;
use std::collections::HashMap;
use std::sync::Arc;

/// Shared capability hook referenced by adapter tables through its stable ID.
///
/// Hooks are transport-free pure transformations over field-scoped raw JSON.
/// Protocol-specific callbacks are intentionally not supported.
pub trait SharedHook: Send + Sync {
    fn id(&self) -> &'static str;

    fn decode(&self, inputs: Vec<(String, Box<RawValue>)>) -> Result<Box<RawValue>, String>;

    fn encode(&self, input: Box<RawValue>) -> Result<Vec<(String, Box<RawValue>)>, String>;
}

#[derive(Default, Clone)]
pub struct HookRegistry {
    hooks: HashMap<&'static str, Arc<dyn SharedHook>>,
}

impl HookRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, hook: Arc<dyn SharedHook>) {
        self.hooks.insert(hook.id(), hook);
    }

    pub fn contains(&self, hook_id: &str) -> bool {
        self.hooks.contains_key(hook_id)
    }

    pub fn get(&self, hook_id: &str) -> Option<&Arc<dyn SharedHook>> {
        self.hooks.get(hook_id)
    }
}
