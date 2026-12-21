use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;

mod bindings;
mod compliance;
mod evaluator;
// R4-14 同期モジュール群（vendor `nushift-core` と同一実装）。
// JSON バインディング経由で必要な関数以外は lib 単体では参照されないため
// dead_code 警告を抑止する（単体テストからは全件利用）。
#[allow(dead_code)]
mod fairness;
#[allow(dead_code)]
mod gap_analysis;
mod lahc;
#[allow(dead_code)]
mod rules;
#[allow(dead_code)]
mod score;
#[allow(dead_code)]
mod standards;
mod statutory;
mod time_util;
#[allow(dead_code)]
mod validation;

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
    // 配列長と次元の不一致は添字パニック（PanicException）になるため、先に ValueError で返す
    input
        .problem
        .validate_assignments(&input.assignments)
        .map_err(|e| PyValueError::new_err(format!("Invalid eval problem: {e}")))?;
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        evaluator::evaluate_schedule(&input.problem, &input.assignments)
    }))
    .map_err(|_| PyRuntimeError::new_err("evaluate_schedule で内部エラーが発生しました"))?;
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
    req.validate()
        .map_err(|e| PyValueError::new_err(format!("Invalid LAHC request: {e}")))?;
    // 想定外のパニックも BaseException（PanicException）ではなく通常の例外にして
    // Python 側の `except Exception` フォールバックで拾えるようにする
    let resp = py
        .allow_threads(|| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| lahc::run_lahc(&req)))
        })
        .map_err(|_| PyRuntimeError::new_err("LAHC 探索で内部エラーが発生しました"))?;
    serde_json::to_string(&resp)
        .map_err(|e| PyValueError::new_err(format!("Failed to serialize LAHC response: {e}")))
}

#[pymodule]
fn nushift_core(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(required_break_minutes, m)?)?;
    m.add_function(wrap_pyfunction!(validate_staff_day_json, m)?)?;
    m.add_function(wrap_pyfunction!(evaluate_schedule_json, m)?)?;
    m.add_function(wrap_pyfunction!(ruin_and_recreate_json, m)?)?;
    m.add_function(wrap_pyfunction!(bindings::daily_cap_minutes, m)?)?;
    m.add_function(wrap_pyfunction!(bindings::is_standard_time_slot_json, m)?)?;
    m.add_function(wrap_pyfunction!(bindings::count_children_by_slot_json, m)?)?;
    m.add_function(wrap_pyfunction!(bindings::build_requirements_json, m)?)?;
    m.add_function(wrap_pyfunction!(bindings::audit_facility_json, m)?)?;
    m.add_function(wrap_pyfunction!(bindings::analyze_gap_json, m)?)?;
    m.add_function(wrap_pyfunction!(bindings::check_violations_json, m)?)?;
    m.add_function(wrap_pyfunction!(bindings::compute_fairness_json, m)?)?;
    m.add_function(wrap_pyfunction!(bindings::compute_shift_score_json, m)?)?;
    m.add_function(wrap_pyfunction!(bindings::validate_inputs_json, m)?)?;
    Ok(())
}
