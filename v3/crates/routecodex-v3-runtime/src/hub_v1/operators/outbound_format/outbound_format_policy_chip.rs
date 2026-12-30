// @chip:circuit-pure
//! Pure outbound-format selection policy circuit.
//!
//! The `StaticChain` circuit resolves the standard transport intent (`stream`
//! emission) from entry/target/intent facts; target names and protocol field
//! projection live in `routecodex-v3-protocol-ir`.

use appsdk_chip_compiler::compile_chips;
use pipeline_runtime::ontology::{Chip, CompositeChip, Effect, StaticChain};
use pipeline_runtime::operators::{cmp, logic};

use crate::hub_v1::{V3HubEntryProtocol, V3HubProviderWireProtocol, V3HubTransportIntent};

/// Cold policy slot retained for the typed pure circuit.
pub(crate) struct V3OutboundFormatPolicyColdTable;

const DEFAULT_COLD: V3OutboundFormatPolicyColdTable = V3OutboundFormatPolicyColdTable;

/// Hot transport-intent facts sampled at the outbound request boundary.
pub(crate) struct OutboundTransportFacts {
    pub(crate) entry: V3HubEntryProtocol,
    pub(crate) target: V3HubProviderWireProtocol,
    pub(crate) intent: V3HubTransportIntent,
}

struct TransportFactBits {
    entry_is_gemini: bool,
    target_is_gemini: bool,
    intent_is_sse: bool,
}

/// Resolved standard transport intent for the outbound request.
pub(crate) struct OutboundTransportDecision {
    pub(crate) emit_stream: bool,
}

fn chip_classify_transport_facts(
    cold: &V3OutboundFormatPolicyColdTable,
    facts: OutboundTransportFacts,
) -> Result<TransportFactBits, String> {
    let _ = cold;
    let entry_is_gemini = cmp::eq(facts.entry, V3HubEntryProtocol::Gemini);
    let target_is_gemini = cmp::eq(facts.target, V3HubProviderWireProtocol::Gemini);
    let intent_is_sse = cmp::eq(facts.intent, V3HubTransportIntent::Sse);
    Ok(TransportFactBits {
        entry_is_gemini,
        target_is_gemini,
        intent_is_sse,
    })
}

fn chip_decide_transport_stream(
    _cold: &V3OutboundFormatPolicyColdTable,
    bits: TransportFactBits,
) -> Result<OutboundTransportDecision, String> {
    let emit_stream = logic::and3(
        bits.entry_is_gemini,
        logic::not(bits.target_is_gemini),
        bits.intent_is_sse,
    );
    Ok(OutboundTransportDecision { emit_stream })
}

#[compile_chips(typed)]
#[rustfmt::skip]
fn outbound_format_transport_circuit() -> impl CompositeChip<V3OutboundFormatPolicyColdTable, OutboundTransportFacts, OutboundTransportDecision> {
    StaticChain::bind_chips(
        "v3.hub_v1.outbound_format.transport_intent",
        "transport-facts",
        "transport-decision",
        [
            Chip::new(
                "classify_transport_facts",
                "transport-facts",
                "transport-fact-bits",
                Effect::Pure,
                chip_classify_transport_facts,
            ),
            Chip::new(
                "decide_transport_stream",
                "transport-fact-bits",
                "transport-decision",
                Effect::Pure,
                chip_decide_transport_stream,
            ),
        ],
    )
}

/// Resolve whether the standard outbound request must carry a `stream` flag.
///
/// Behavior-identical to the original guarded condition: a Gemini entry
/// targeting a non-Gemini wire over SSE emits `stream=true`; every other
/// combination leaves the payload untouched.
pub(crate) fn emit_standard_stream(
    entry: V3HubEntryProtocol,
    target: V3HubProviderWireProtocol,
    intent: V3HubTransportIntent,
) -> bool {
    outbound_format_transport_circuit()
        .run(
            &DEFAULT_COLD,
            OutboundTransportFacts {
                entry,
                target,
                intent,
            },
        )
        .map(|decision| decision.emit_stream)
        .expect("transport intent circuit resolves every entry/target/intent combination")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_stream_matches_the_original_guarded_condition() {
        let entries = [
            V3HubEntryProtocol::Responses,
            V3HubEntryProtocol::Anthropic,
            V3HubEntryProtocol::Gemini,
            V3HubEntryProtocol::OpenAiChat,
        ];
        let targets = [
            V3HubProviderWireProtocol::Responses,
            V3HubProviderWireProtocol::OpenAiChat,
            V3HubProviderWireProtocol::Anthropic,
            V3HubProviderWireProtocol::Gemini,
        ];
        let intents = [V3HubTransportIntent::Json, V3HubTransportIntent::Sse];
        for entry in entries {
            for target in targets {
                for intent in intents {
                    let expected = entry == V3HubEntryProtocol::Gemini
                        && target != V3HubProviderWireProtocol::Gemini
                        && intent == V3HubTransportIntent::Sse;
                    assert_eq!(emit_standard_stream(entry, target, intent), expected);
                }
            }
        }
    }
}
