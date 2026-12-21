//! R4-06〜R4-12 分の PyO3 JSON 関数（vendor の `nushift-core/src/bindings_py.rs` と同期）。
//!
//! vendor 側は `python` フィーチャ配下で独自 `#[pymodule]` を持つが、
//! こちらは lib.rs の `#[pymodule]` から登録されるため関数定義のみを置く。

use crate::compliance::{audit_facility_spec as rust_audit_facility, AuditFacilityInput};
use crate::fairness::{compute_fairness_counts as rust_compute_fairness, FairnessInput};
use crate::gap_analysis::{
    analyze_gap as rust_analyze_gap, check_violations as rust_check_violations, GapAnalysisInput,
};
use crate::score::{
    compute_shift_score as rust_compute_shift_score, ObjectiveWeightsInput, ViolationInput,
};
use crate::standards::{
    compute_slot_requirements as rust_compute_slot_requirements,
    count_children_by_slot as rust_count_children_by_slot,
    is_standard_time_slot as rust_is_standard_time_slot,
    CountChildrenBySlotInput, ComputeSlotRequirementsInput, StandardTimeSlotCheckInput,
};
use crate::validation::{validate_input_frames as rust_validate_input_frames, ValidateFramesInput};
use pyo3::prelude::*;

/// 日勤の上限勤務分数（Python `statutory_rules.daily_cap_minutes` 等価）。
#[pyfunction]
pub fn daily_cap_minutes(daily_hours: f64, overtime_allowed: bool, has_36_agreement: bool) -> i32 {
    crate::rules::daily_cap_minutes(daily_hours, overtime_allowed, has_36_agreement)
}

/// スロットが保育標準時間に完全に含まれるか（Python `StaffingStandard.is_standard_time` 等価）。
#[pyfunction]
pub fn is_standard_time_slot_json(payload_json: &str) -> PyResult<String> {
    let input: StandardTimeSlotCheckInput = serde_json::from_str(payload_json)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(format!("Invalid JSON: {e}")))?;
    let res = rust_is_standard_time_slot(&input)
        .map_err(pyo3::exceptions::PyValueError::new_err)?;
    serde_json::to_string(&res)
        .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(format!("Serialize error: {e}")))
}

/// 年齢クラス×スロット別の在園人数集計（Python `standards.count_children_by_slot` 等価）。
#[pyfunction]
pub fn count_children_by_slot_json(payload_json: &str) -> PyResult<String> {
    let input: CountChildrenBySlotInput = serde_json::from_str(payload_json)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(format!("Invalid JSON: {e}")))?;
    let res = rust_count_children_by_slot(&input)
        .map_err(pyo3::exceptions::PyValueError::new_err)?;
    serde_json::to_string(&res)
        .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(format!("Serialize error: {e}")))
}

/// 1 スロット分の必要人員算出（Python `standards._slot_requirements` 等価）。
#[pyfunction]
pub fn build_requirements_json(payload_json: &str) -> PyResult<String> {
    let input: ComputeSlotRequirementsInput = serde_json::from_str(payload_json)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(format!("Invalid JSON: {e}")))?;
    let res = rust_compute_slot_requirements(&input)
        .map_err(pyo3::exceptions::PyValueError::new_err)?;
    serde_json::to_string(&res)
        .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(format!("Serialize error: {e}")))
}

/// `compute_shift_score_json` の入力（violations + 省略可能な weights）。
#[derive(serde::Deserialize)]
struct ShiftScorePayload {
    violations: Vec<ViolationInput>,
    #[serde(default)]
    weights: ObjectiveWeightsInput,
}

/// 制度別適合監査（Python `compliance.audit_facility` 等価）。
#[pyfunction]
pub fn audit_facility_json(payload_json: &str) -> PyResult<String> {
    let input: AuditFacilityInput = serde_json::from_str(payload_json)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(format!("Invalid JSON: {e}")))?;
    let res =
        rust_audit_facility(&input).map_err(pyo3::exceptions::PyValueError::new_err)?;
    serde_json::to_string(&res)
        .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(format!("Serialize error: {e}")))
}

/// 過不足分析（Python `gap_analysis.analyze_gap` 等価）。
#[pyfunction]
pub fn analyze_gap_json(payload_json: &str) -> PyResult<String> {
    let input: GapAnalysisInput = serde_json::from_str(payload_json)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(format!("Invalid JSON: {e}")))?;
    let res = rust_analyze_gap(&input);
    serde_json::to_string(&res)
        .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(format!("Serialize error: {e}")))
}

/// 法令違反チェック（Python `gap_analysis.check_violations` 等価）。
#[pyfunction]
pub fn check_violations_json(payload_json: &str) -> PyResult<String> {
    let input: GapAnalysisInput = serde_json::from_str(payload_json)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(format!("Invalid JSON: {e}")))?;
    let res = rust_check_violations(&input);
    serde_json::to_string(&res)
        .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(format!("Serialize error: {e}")))
}

/// 公平性集計（Python `fairness.counts` 等価）。
#[pyfunction]
pub fn compute_fairness_json(payload_json: &str) -> PyResult<String> {
    let input: FairnessInput = serde_json::from_str(payload_json)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(format!("Invalid JSON: {e}")))?;
    let res = rust_compute_fairness(&input);
    serde_json::to_string(&res)
        .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(format!("Serialize error: {e}")))
}

/// Timefold 互換スコア（Python `score.compute_shift_score` 等価）。
#[pyfunction]
pub fn compute_shift_score_json(payload_json: &str) -> PyResult<String> {
    let payload: ShiftScorePayload = serde_json::from_str(payload_json)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(format!("Invalid JSON: {e}")))?;
    let res = rust_compute_shift_score(&payload.violations, &payload.weights);
    serde_json::to_string(&res)
        .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(format!("Serialize error: {e}")))
}

/// 入力データ事前検証（Python `validation.validate_frames` 等価）。
#[pyfunction]
pub fn validate_inputs_json(payload_json: &str) -> PyResult<String> {
    let input: ValidateFramesInput = serde_json::from_str(payload_json)
        .map_err(|e| pyo3::exceptions::PyValueError::new_err(format!("Invalid JSON: {e}")))?;
    let res = rust_validate_input_frames(&input);
    serde_json::to_string(&res)
        .map_err(|e| pyo3::exceptions::PyRuntimeError::new_err(format!("Serialize error: {e}")))
}
