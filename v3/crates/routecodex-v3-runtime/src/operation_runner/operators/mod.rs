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
#[cfg(test)]
mod err02_classified;

pub(super) use capture_client_json::{
    capture_v3_operation_runner_client_json, CaptureClientJsonOperator,
};
pub(crate) use err01_source_raised::run_v3_err01_source_raised_operator;
pub use err01_source_raised::V3Err01SourceInput;
#[cfg(test)]
pub(crate) use err02_classified::run_v3_err02_classified_operator;
mod err06_client_projected;

pub(crate) use err06_client_projected::execute_v3_operation_runner_error_err06_client_projected;
