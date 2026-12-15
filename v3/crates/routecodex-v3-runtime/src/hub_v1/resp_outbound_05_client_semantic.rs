pub(crate) struct InverseProjectClientResponseOperator<F>(pub(crate) F);

impl<F> InverseProjectClientResponseOperator<F> {
    pub(crate) const fn new(step: F) -> Self {
        Self(step)
    }
}
