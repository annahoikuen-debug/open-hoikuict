use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

mod evaluator;
mod lahc;
mod statutory;
mod time_util;

#[pyfunction]
fn required_break_minutes(work_minutes: i64) -> i64 {
    statutory::required_break_minutes(work_minutes)
}

#[pyfunction]
fn validate_staff_day_json(payload_json: &str) -> PyResult<String> {
    let input: statutory::ValidateStaffDayInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(format!("Invalid JSON payload: {e}")))?;
    let output = statutory::validate_staff_day(&input);
    serde_json::to_string(&output)
        .map_err(|e| PyValueError::new_err(format!("Failed to serialize output: {e}")))
}

#[pyfunction]
fn evaluate_schedule_json(payload_json: &str) -> PyResult<String> {
    #[derive(serde::Deserialize)]
    struct EvalInput {
        problem: evaluator::EvalProblem,
        assignments: Vec<u8>,
    }
    #[derive(serde::Serialize)]
    struct EvalOutput {
        hard_score: i64,
        medium_score: f64,
        soft_score: f64,
    }

    let input: EvalInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(format!("Invalid eval JSON: {e}")))?;
    let res = evaluator::evaluate_schedule(&input.problem, &input.assignments);
    serde_json::to_string(&EvalOutput {
        hard_score: res.score.hard_score,
        medium_score: res.score.medium_score,
        soft_score: res.score.soft_score,
    })
    .map_err(|e| PyValueError::new_err(format!("Failed to serialize eval output: {e}")))
}

#[pyfunction]
fn ruin_and_recreate_json(py: Python<'_>, payload_json: &str) -> PyResult<String> {
    let req: lahc::LahcRequest = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(format!("Invalid LAHC JSON: {e}")))?;
    let resp = py.allow_threads(|| lahc::run_lahc(&req));
    serde_json::to_string(&resp)
        .map_err(|e| PyValueError::new_err(format!("Failed to serialize LAHC response: {e}")))
}

#[pymodule]
fn nushift_core(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(required_break_minutes, m)?)?;
    m.add_function(wrap_pyfunction!(validate_staff_day_json, m)?)?;
    m.add_function(wrap_pyfunction!(evaluate_schedule_json, m)?)?;
    m.add_function(wrap_pyfunction!(ruin_and_recreate_json, m)?)?;
    Ok(())
}
