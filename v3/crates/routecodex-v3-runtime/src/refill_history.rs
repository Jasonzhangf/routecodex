//! Private refill associations. These items never enter the accumulated client response.
use routecodex_v3_config::table_fsm::decide_one;
use routecodex_v3_target::V3ActiveKeyIdentity;
use serde_json::{json, Value};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum V3RefillScope {
    Chat,
    Direct { retain_request_cipher: bool },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Projection {
    Omit,
    Id,
    Cipher,
}

fn projection(same_identity: bool, scope: V3RefillScope, has_cipher: bool) -> Projection {
    use Projection::*;
    use V3RefillScope::*;
    // @table:decisions object=RefillHistoryProjection module=chat-process-resp
    #[rustfmt::skip]
    const RULES: &[(bool, Option<V3RefillScope>, Option<bool>, Projection)] = &[
        (false, None, None, Omit),
        (true, Some(Chat), None, Id),
        (true, Some(Direct { retain_request_cipher: false }), None, Id),
        (true, Some(Direct { retain_request_cipher: true }), Some(false), Id),
        (true, Some(Direct { retain_request_cipher: true }), Some(true), Cipher),
    ];
    decide_one(
        RULES,
        |(same, target, cipher, _)| {
            *same == same_identity
                && target.is_none_or(|t| t == scope)
                && cipher.is_none_or(|available| available == has_cipher)
        },
        |row| row.3,
    )
    .expect("refill scope and identity select exactly one projection")
}

pub(crate) fn provider_refill_reasoning_items(
    source: &Value,
) -> impl Iterator<Item = (usize, &Value)> {
    source
        .get("output")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, item)| {
            item["type"] == "reasoning"
                && item["id"]
                    .as_str()
                    .is_some_and(|id| !id.trim().is_empty() && !id.starts_with("rcc_reason_"))
        })
}

#[derive(Clone)]
pub(crate) struct V3RefillHistory {
    identity: V3ActiveKeyIdentity,
    ids: Vec<(usize, Value)>,
    private: Option<Vec<(usize, Value)>>,
}

impl std::fmt::Debug for V3RefillHistory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("V3RefillHistory")
            .field("len", &self.ids.len())
            .finish_non_exhaustive()
    }
}

impl V3RefillHistory {
    pub(crate) fn capture(
        identity: V3ActiveKeyIdentity,
        source: &Value,
        scope: V3RefillScope,
    ) -> Self {
        let mut ids = Vec::new();
        let mut private = (projection(true, scope, true) == Projection::Cipher).then(Vec::new);
        for (index, item) in provider_refill_reasoning_items(source) {
            let Some(cipher) = item["encrypted_content"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
            else {
                continue;
            };
            let id = json!({"type":"reasoning","id":item["id"]});
            if let Some(items) = &mut private {
                let mut entry = id.clone();
                entry["encrypted_content"] = Value::String(cipher.to_owned());
                items.push((index, entry));
            }
            ids.push((index, id));
        }
        Self {
            identity,
            ids,
            private,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub(crate) fn items(
        &self,
        selected: &V3ActiveKeyIdentity,
        scope: V3RefillScope,
    ) -> impl Iterator<Item = (usize, &Value)> {
        let items = match projection(&self.identity == selected, scope, self.private.is_some()) {
            Projection::Omit => &[][..],
            Projection::Id => &self.ids[..],
            Projection::Cipher => self
                .private
                .as_deref()
                .expect("cipher projection requires private history"),
        };
        items.iter().map(|(index, item)| (*index, item))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use V3RefillScope::{Chat, Direct};

    #[test]
    fn only_same_identity_and_two_direct_permissions_restore_private_reasoning() {
        let identity = V3ActiveKeyIdentity {
            provider_id: "provider".into(),
            interface_id: "responses".into(),
            model_id: "gpt-test".into(),
            auth_alias: "account".into(),
        };
        let source = json!({"output":[
            {"type":"message","id":"msg","encrypted_content":"unrelated"},
            {"type":"reasoning","id":"rcc_reason_0","encrypted_content":"synthetic"},
            {"type":"reasoning","id":"rs1","encrypted_content":"private","metadata":"unrelated"},
            {"type":"reasoning","id":"rs2","content":[{"text":"public"}]},
            {"type":"reasoning","id":"rs3","encrypted_content":"private2"}
        ]});
        let id = json!({"type":"reasoning","id":"rs1"});
        let encrypted = json!({"type":"reasoning","id":"rs1","encrypted_content":"private"});
        let allow = Direct {
            retain_request_cipher: true,
        };
        let deny = Direct {
            retain_request_cipher: false,
        };
        for capture in [Chat, deny, allow] {
            let history = V3RefillHistory::capture(identity.clone(), &source, capture);
            assert!(!history.is_empty());
            assert_eq!(history.private.is_some(), capture == allow);
            assert!(!format!("{history:?}").contains("private"));
            for replay in [Chat, deny, allow] {
                let items: Vec<_> = history.items(&identity, replay).collect();
                assert_eq!(items.len(), 2);
                assert_eq!(
                    items[0],
                    (
                        2,
                        if capture == allow && replay == allow {
                            &encrypted
                        } else {
                            &id
                        }
                    )
                );
                assert_eq!(items[1].0, 4);
                for other in [
                    V3ActiveKeyIdentity {
                        provider_id: "other".into(),
                        ..identity.clone()
                    },
                    V3ActiveKeyIdentity {
                        interface_id: "other".into(),
                        ..identity.clone()
                    },
                    V3ActiveKeyIdentity {
                        model_id: "other".into(),
                        ..identity.clone()
                    },
                    V3ActiveKeyIdentity {
                        auth_alias: "other".into(),
                        ..identity.clone()
                    },
                ] {
                    assert!(history.items(&other, replay).next().is_none());
                }
            }
        }
    }
}
