//! Runtime wire-protocol adapter for the protocol-ir Direct response compat plan.

use crate::protocol_contract::V3HubProviderWireProtocol;
use ir::{DirectResponseCompatProtocol as P, DirectResponseCompatWireProtocol};
use routecodex_v3_protocol_ir::direct_response_compat as ir;

pub use ir::{compile_direct_response_compat_plan, V3DirectResponseCompatBlock};
pub type V3DirectResponseCompatFacts<'a> =
    ir::DirectResponseCompatFacts<'a, V3HubProviderWireProtocol>;
pub type V3DirectResponseCompatPlan = ir::DirectResponseCompatPlan<V3HubProviderWireProtocol>;

const DIRECT_RESPONSE_COMPAT_PROTOCOL_ROWS: &[(V3HubProviderWireProtocol, P)] = &[
    (V3HubProviderWireProtocol::Responses, P::Responses),
    (V3HubProviderWireProtocol::Anthropic, P::Anthropic),
    (V3HubProviderWireProtocol::Gemini, P::Gemini),
    (V3HubProviderWireProtocol::OpenAiChat, P::OpenAiChat),
    (V3HubProviderWireProtocol::OpenAiImages, P::OpenAiImages),
];

impl DirectResponseCompatWireProtocol for V3HubProviderWireProtocol {
    fn direct_response_compat_protocol(self) -> P {
        routecodex_v3_config::table_fsm::select(DIRECT_RESPONSE_COMPAT_PROTOCOL_ROWS, |row| {
            row.0 == self
        })
        .expect("every provider wire protocol has a Direct response compat protocol")
        .1
    }
}
