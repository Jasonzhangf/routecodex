mod capture_client_json;
mod err01_source_raised;

#[cfg(test)]
thread_local! {
    static ERR01_EXECUTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn err01_execution_count_for_test() -> usize {
    ERR01_EXECUTIONS.with(std::cell::Cell::get)
}
mod err02_classified;
mod err03_target_local_action;
mod err04_target_exhaustion;

pub(crate) use capture_client_json::CaptureClientJsonOperator;
pub(crate) use err01_source_raised::{run_v3_err01_source_raised_operator, V3Err01SourceInput};
pub(crate) use err02_classified::{run_v3_err02_classified_operator, Err02ClassifiedOperator};
pub(crate) use err03_target_local_action::V3Error03TargetLocalActionOperator;
pub(crate) use err04_target_exhaustion::V3Error04TargetExhaustionOperator;
mod err05_execution_decision;

pub(crate) use err05_execution_decision::execute_v3_operation_runner_error_err05_execution_decision;
pub(crate) use err05_execution_decision::Err05ExecutionDecisionOperator;
mod err06_client_projected;

pub(crate) use err06_client_projected::execute_v3_operation_runner_error_err06_client_projected;
mod project_standard_provider_request;

pub(crate) use err04_target_exhaustion::run_v3_error_04_target_exhaustion_operator;
pub(crate) use project_standard_provider_request::ProjectStandardProviderRequestGraphOperator;
pub(super) use project_standard_provider_request::ProjectStandardProviderRequestOperator;
