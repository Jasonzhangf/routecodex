/// Runtime-issued proof that one provider attempt reached a protocol-valid
/// terminal and its complete client payload was sealed. The private field
/// prevents Server, Transport, diagnostics, and payload code from declaring
/// success from HTTP headers, a lazy stream, or an observation snapshot.
#[derive(Clone, Copy)]
pub struct V3AttemptSuccessReceipt {
    _runtime_sealed: (),
}

impl std::fmt::Debug for V3AttemptSuccessReceipt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("V3AttemptSuccessReceipt(<runtime-sealed>)")
    }
}

impl V3AttemptSuccessReceipt {
    pub(crate) fn runtime_sealed() -> Self {
        Self {
            _runtime_sealed: (),
        }
    }

    pub(crate) fn from_buffered_terminal_attempt() -> Self {
        Self::runtime_sealed()
    }

    pub(crate) fn from_protocol_terminal_attempt() -> Self {
        Self::runtime_sealed()
    }
}
