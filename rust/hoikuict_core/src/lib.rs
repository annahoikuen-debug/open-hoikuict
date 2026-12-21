#![allow(
    dead_code,
    unused,
    deprecated,
    clippy::all,
    clippy::pedantic,
    clippy::nursery,
    clippy::cargo
)]

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyBytes;

use attendance::{
    attendance_build_alarm_reasons_json, attendance_evaluate_monthly_rows_json, attendance_fee_locked_json,
    attendance_on_roll_json, attendance_validate_qr_punch_eligibility_json,
};
use tabular::{
    tabular_build_csv_bytes, tabular_build_xlsx_bytes, tabular_read_csv_matrix_json,
    tabular_read_xlsx_matrix_json, tabular_rewrite_xlsx_cells,
};
use import_validation::{
    import_normalize_cell_json, import_normalize_header_json, import_parse_bool_json,
    import_parse_date_json, import_parse_int_json, import_parse_name_fields_json,
    import_validate_dataset_rows_json, ledger_clean_rows_json, ledger_parse_excel_date_json,
};
use certification::{
    certification_effective_json, certification_summarize_ninka_json, certification_validate_spec_json,
};
use shift_ops::{
    shift_ops_age_class_on_json, shift_ops_children_csv_json, shift_ops_compute_plan_diff_json,
    shift_ops_detect_day_gaps_json, shift_ops_match_staff_patterns_json,
    shift_ops_monthly_holiday_target_json, shift_ops_preferences_csv_json,
    shift_ops_staff_csv_json, shift_ops_suggestion_id_json, shift_ops_summarize_diagnostics_json,
};
use child_health::{
    health_build_health_attention_labels_json, health_build_measurement_chart_payload_json,
    health_expired_allergy_count_json, health_check_is_stale_json, health_growth_deviation_label_json,
    health_interpolate_standard_json, health_normalize_legacy_allergy_names_json,
};
use eligibility::{
    eligibility_judge_attendance_json, eligibility_judge_fever_json, eligibility_judge_infection_json,
};
use medication::medication_validate_transition_json;
use nap_check::{
    nap_check_generate_time_slots_json, nap_check_get_current_nearest_slot_json,
    nap_check_get_next_posture_json, nap_check_summarize_nap_sheet_status_json,
};
use primitives::SimpleDate;
use calendar_calc::{
    calendar_add_months_json, calendar_clamp_month_day_json, calendar_generate_series_instances_json,
    calendar_monthly_weekday_date_json, calendar_shift_anchor_date_json,
    calendar_start_of_week_json, calendar_view_window_dates_json,
};
use pims::{
    pims_build_missing_checkouts_csv, pims_build_monthly_export_json, pims_normalize_name_json,
    pims_parse_codmon_csv_json, pims_parse_date_str_json, pims_parse_time_str_json,
};
use zengin::{
    zengin_build_data_record_json, zengin_build_end_json, zengin_build_header_record_json,
    zengin_build_trailer_json, zengin_compute_reopen_delta_json,
    zengin_validate_profile_for_zengin_json, zengin_validate_result_trailer_json,
};
use survey_rules::{
    survey_closes_soon_json, survey_evaluate_status_json, survey_matches_parent_targets_json,
    survey_normalize_questions_json, survey_sanitize_csv_header, survey_validate_definition_json,
};
use plan_docs_core::{
    plandocs_facility_row_id, plandocs_layout_chunks_json, plandocs_mask_facility_text_json,
    plandocs_merge_cells_json, plandocs_wrap_text_lines_json,
};
use institutional::{
    plandocs_institutional_clean_required,
    plandocs_institutional_clean_optional,
    plandocs_institutional_fiscal_year_json,
    plandocs_institutional_validate_record_fields,
};

mod attendance;
mod billing;
mod certification;
mod shift_ops;
mod tabular;
mod import_validation;
mod doc_export;
mod eligibility;
mod extended_care;
mod child_health;
mod medication;
mod nap_check;
mod pdf_gen;
mod primitives;
mod calendar_calc;
mod pims;
mod survey_rules;
mod plan_docs_core;
mod institutional;
mod sibling;
mod zengin;

// ============================================================================
// 4. Zengin (全銀フォーマット)
// ============================================================================

#[pyfunction]
fn zengin_format_n(raw: &str, length: usize) -> PyResult<String> {
    zengin::format_n(raw, length).map_err(PyValueError::new_err)
}

#[pyfunction]
fn zengin_validate_c_chars(raw: &str) -> PyResult<()> {
    zengin::validate_zengin_c_chars(raw).map_err(PyValueError::new_err)
}

#[pyfunction]
fn zengin_format_c(raw: &str, length: usize) -> PyResult<String> {
    zengin::format_c(raw, length).map_err(PyValueError::new_err)
}

#[pyfunction]
fn zengin_validate_record(record: &str) -> PyResult<()> {
    zengin::validate_record(record)
        .map(|_| ())
        .map_err(PyValueError::new_err)
}

#[pyfunction]
fn zengin_build_file_bytes<'py>(
    py: Python<'py>,
    records: Vec<String>,
    line_separator: &str,
) -> PyResult<Bound<'py, PyBytes>> {
    let bytes = zengin::build_file_bytes(&records, line_separator).map_err(PyValueError::new_err)?;
    Ok(PyBytes::new(py, &bytes))
}

#[pyfunction]
fn zengin_calculate_content_hash(file_bytes: &[u8]) -> String {
    zengin::calculate_content_hash(file_bytes)
}

#[pyfunction]
fn zengin_create_customer_number(facility_code: &str, family_id: i64) -> PyResult<String> {
    zengin::create_customer_number(facility_code, family_id).map_err(PyValueError::new_err)
}

#[pyfunction]
fn zengin_normalize_result_records<'py>(
    py: Python<'py>,
    file_bytes: &[u8],
) -> PyResult<Vec<Bound<'py, PyBytes>>> {
    let parts = zengin::normalize_result_records(file_bytes).map_err(PyValueError::new_err)?;
    Ok(parts.into_iter().map(|p| PyBytes::new(py, &p)).collect())
}

#[pyfunction]
fn zengin_parse_data_result_record_json(record: &str) -> PyResult<String> {
    match zengin::parse_data_result_record(record) {
        Ok(rec) => serde_json::to_string(&rec).map_err(|e| PyValueError::new_err(e.to_string())),
        Err((is_validation, msg)) => {
            let prefix = if is_validation { "VALIDATION:" } else { "ERROR:" };
            Err(PyValueError::new_err(format!("{prefix}{msg}")))
        }
    }
}

#[pyfunction]
fn zengin_parse_trailer_json(record: &str) -> PyResult<String> {
    match zengin::parse_trailer(record) {
        Ok(tr) => serde_json::to_string(&tr).map_err(|e| PyValueError::new_err(e.to_string())),
        Err((is_validation, msg)) => {
            let prefix = if is_validation { "VALIDATION:" } else { "ERROR:" };
            Err(PyValueError::new_err(format!("{prefix}{msg}")))
        }
    }
}

// ============================================================================
// Primitives (共通プリミティブ: 対象月パース・端数処理・年度年齢)
// ============================================================================

#[pyfunction]
fn primitives_parse_year_month_json(raw: &str) -> PyResult<String> {
    match primitives::parse_year_month(raw) {
        Ok((first, last)) => {
            let payload = serde_json::json!({
                "first": {"year": first.year, "month": first.month, "day": first.day,
                          "iso": first.to_ymd_string(), "weekday_mon0": first.weekday_mon0()},
                "last": {"year": last.year, "month": last.month, "day": last.day,
                         "iso": last.to_ymd_string(), "weekday_mon0": last.weekday_mon0()},
                "days": last.day,
            });
            serde_json::to_string(&payload).map_err(|e| PyValueError::new_err(e.to_string()))
        }
        Err(msg) => Err(PyValueError::new_err(format!("VALIDATION:{msg}"))),
    }
}

#[pyfunction]
fn primitives_apply_proration_rounding(
    numerator: i64,
    denominator: i64,
    mode: &str,
) -> PyResult<i64> {
    primitives::apply_proration_rounding_ratio(numerator as i128, denominator as i128, mode)
        .map_err(PyValueError::new_err)
}

#[pyfunction]
fn primitives_fiscal_age(birth_date: &str, fiscal_year: i32) -> PyResult<i32> {
    match SimpleDate::parse_ymd(birth_date) {
        Ok(d) => primitives::fiscal_age_on(d, fiscal_year).map_err(PyValueError::new_err),
        Err(msg) => Err(PyValueError::new_err(format!("VALIDATION:{msg}"))),
    }
}

// ============================================================================
// 6. Billing (請求計算)
// ============================================================================

#[pyfunction]
#[pyo3(signature = (enrollment_date, withdrawal_date, period_start, period_end))]
fn billing_count_enrolled_days(
    enrollment_date: &str,
    withdrawal_date: Option<&str>,
    period_start: &str,
    period_end: &str,
) -> PyResult<i64> {
    billing::count_enrolled_days(enrollment_date, withdrawal_date, period_start, period_end)
        .map_err(PyValueError::new_err)
}

#[pyfunction]
fn billing_calculate_monthly_fixed_meal_fee_json(payload_json: &str) -> PyResult<i64> {
    let input: billing::MealFeeCalcInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))?;
    billing::calculate_monthly_fixed_meal_fee(&input).map_err(PyValueError::new_err)
}

#[pyfunction]
fn billing_validate_charge_amount(source_type: &str, amount: i64, allow_zero_note: bool) -> PyResult<()> {
    let source: billing::ChargeSourceType = serde_json::from_value(serde_json::Value::String(source_type.to_string()))
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))?;
    billing::validate_charge_amount(source, amount, allow_zero_note).map_err(PyValueError::new_err)
}

#[pyfunction]
fn billing_evaluate_sibling_ranks_json(payload_json: &str) -> PyResult<String> {
    let input: sibling::SiblingEvaluateInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))?;
    match sibling::evaluate_sibling_ranks(&input) {
        Ok(outputs) => serde_json::to_string(&outputs).map_err(|e| PyValueError::new_err(e.to_string())),
        Err(msg) => Err(PyValueError::new_err(format!("VALIDATION:{msg}"))),
    }
}

// ============================================================================
// 5. Extended Care (延長保育料計算)
// ============================================================================

#[pyfunction]
fn extended_care_normalize_plan_json(plan_json: &str) -> PyResult<String> {
    let raw: serde_json::Value =
        serde_json::from_str(plan_json).map_err(|e| PyValueError::new_err(e.to_string()))?;
    let normalized = extended_care::normalize_plan(&raw).map_err(PyValueError::new_err)?;
    serde_json::to_string(&normalized).map_err(|e| PyValueError::new_err(e.to_string()))
}

#[pyfunction]
fn extended_care_evaluate_plan_json(
    plan_json: &str,
    target_date: &str,
    arrival: &str,
    departure: &str,
) -> PyResult<String> {
    let raw: serde_json::Value =
        serde_json::from_str(plan_json).map_err(|e| PyValueError::new_err(e.to_string()))?;
    let res = extended_care::evaluate_plan(&raw, target_date, arrival, departure)
        .map_err(PyValueError::new_err)?;
    serde_json::to_string(&res).map_err(|e| PyValueError::new_err(e.to_string()))
}

#[pyfunction]
fn extended_care_validate_fee_rule_json(payload_json: &str) -> PyResult<()> {
    let input: extended_care::FeeRuleValidationInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))?;
    extended_care::validate_fee_rule_spec(&input)
        .map_err(|msg| PyValueError::new_err(format!("VALIDATION:{msg}")))
}

#[pyfunction]
fn extended_care_compute_charge_json(payload_json: &str) -> PyResult<String> {
    let input: extended_care::AttendanceChargeInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))?;
    match extended_care::compute_attendance_charge(&input) {
        Ok(output) => serde_json::to_string(&output).map_err(|e| PyValueError::new_err(e.to_string())),
        Err(msg) => Err(PyValueError::new_err(format!("VALIDATION:{msg}"))),
    }
}

#[pyfunction]
fn extended_care_summarize_monthly_json(payload_json: &str) -> PyResult<String> {
    let items: Vec<extended_care::MonthlyChargeItemInput> = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))?;
    let output = extended_care::summarize_monthly_charges(&items);
    serde_json::to_string(&output).map_err(|e| PyValueError::new_err(e.to_string()))
}

#[pyfunction]
fn extended_care_build_monthly_csv<'py>(
    py: Python<'py>,
    rows_json: &str,
) -> PyResult<Bound<'py, PyBytes>> {
    let out = extended_care::build_extended_care_monthly_csv(rows_json)
        .map_err(PyValueError::new_err)?;
    Ok(PyBytes::new(py, &out))
}

#[pyfunction]
fn extended_care_evaluate_billing_transfer_preview_json(payload_json: &str) -> PyResult<String> {
    let input: extended_care::TransferPreviewInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))?;
    let output = extended_care::evaluate_billing_transfer_preview(&input);
    serde_json::to_string(&output).map_err(|e| PyValueError::new_err(e.to_string()))
}

// ============================================================================
// 2. Document Exports (一括ZIP出力)
// ============================================================================

#[pyfunction]
fn build_zip_archive<'py>(
    py: Python<'py>,
    entries: Vec<(String, Vec<u8>)>,
) -> PyResult<Bound<'py, PyBytes>> {
    let out = py
        .allow_threads(|| doc_export::build_zip_archive(entries))
        .map_err(PyValueError::new_err)?;
    Ok(PyBytes::new(py, &out))
}

#[pyfunction]
fn render_monthly_pdf<'py>(
    py: Python<'py>,
    layout_json: &str,
    font_path: &str,
    fixture: bool,
) -> PyResult<Bound<'py, PyBytes>> {
    let layout: pdf_gen::PdfLayout =
        serde_json::from_str(layout_json).map_err(|e| PyValueError::new_err(e.to_string()))?;
    let out = py
        .allow_threads(|| pdf_gen::render_monthly_pdf_bytes(&layout, font_path, fixture))
        .map_err(PyValueError::new_err)?;
    Ok(PyBytes::new(py, &out))
}

#[pyfunction]
fn render_monthly_batch_zip<'py>(
    py: Python<'py>,
    items_json: &str,
    font_path: &str,
    fixture: bool,
) -> PyResult<Bound<'py, PyBytes>> {
    let items: Vec<pdf_gen::BatchPdfItem> =
        serde_json::from_str(items_json).map_err(|e| PyValueError::new_err(e.to_string()))?;
    let out = py
        .allow_threads(|| pdf_gen::render_monthly_batch_zip_bytes(items, font_path, fixture))
        .map_err(PyValueError::new_err)?;
    Ok(PyBytes::new(py, &out))
}

#[pymodule]
fn hoikuict_core(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(zengin_format_n, m)?)?;
    m.add_function(wrap_pyfunction!(zengin_validate_c_chars, m)?)?;
    m.add_function(wrap_pyfunction!(zengin_format_c, m)?)?;
    m.add_function(wrap_pyfunction!(zengin_validate_record, m)?)?;
    m.add_function(wrap_pyfunction!(zengin_build_file_bytes, m)?)?;
    m.add_function(wrap_pyfunction!(zengin_calculate_content_hash, m)?)?;
    m.add_function(wrap_pyfunction!(zengin_create_customer_number, m)?)?;
    m.add_function(wrap_pyfunction!(zengin_build_header_record_json, m)?)?;
    m.add_function(wrap_pyfunction!(zengin_build_data_record_json, m)?)?;
    m.add_function(wrap_pyfunction!(zengin_build_trailer_json, m)?)?;
    m.add_function(wrap_pyfunction!(zengin_build_end_json, m)?)?;
    m.add_function(wrap_pyfunction!(zengin_normalize_result_records, m)?)?;
    m.add_function(wrap_pyfunction!(zengin_parse_data_result_record_json, m)?)?;
    m.add_function(wrap_pyfunction!(zengin_parse_trailer_json, m)?)?;
    m.add_function(wrap_pyfunction!(zengin_validate_result_trailer_json, m)?)?;
    m.add_function(wrap_pyfunction!(zengin_validate_profile_for_zengin_json, m)?)?;
    m.add_function(wrap_pyfunction!(zengin_compute_reopen_delta_json, m)?)?;
    m.add_function(wrap_pyfunction!(primitives_parse_year_month_json, m)?)?;
    m.add_function(wrap_pyfunction!(primitives_apply_proration_rounding, m)?)?;
    m.add_function(wrap_pyfunction!(primitives_fiscal_age, m)?)?;
    m.add_function(wrap_pyfunction!(billing_count_enrolled_days, m)?)?;
    m.add_function(wrap_pyfunction!(billing_calculate_monthly_fixed_meal_fee_json, m)?)?;
    m.add_function(wrap_pyfunction!(billing_validate_charge_amount, m)?)?;
    m.add_function(wrap_pyfunction!(billing_evaluate_sibling_ranks_json, m)?)?;
    m.add_function(wrap_pyfunction!(extended_care_normalize_plan_json, m)?)?;
    m.add_function(wrap_pyfunction!(extended_care_evaluate_plan_json, m)?)?;
    m.add_function(wrap_pyfunction!(extended_care_validate_fee_rule_json, m)?)?;
    m.add_function(wrap_pyfunction!(extended_care_compute_charge_json, m)?)?;
    m.add_function(wrap_pyfunction!(extended_care_summarize_monthly_json, m)?)?;
    m.add_function(wrap_pyfunction!(extended_care_build_monthly_csv, m)?)?;
    m.add_function(wrap_pyfunction!(extended_care_evaluate_billing_transfer_preview_json, m)?)?;
    m.add_function(wrap_pyfunction!(certification_validate_spec_json, m)?)?;
    m.add_function(wrap_pyfunction!(certification_effective_json, m)?)?;
    m.add_function(wrap_pyfunction!(certification_summarize_ninka_json, m)?)?;
    m.add_function(wrap_pyfunction!(build_zip_archive, m)?)?;
    m.add_function(wrap_pyfunction!(render_monthly_pdf, m)?)?;
    m.add_function(wrap_pyfunction!(render_monthly_batch_zip, m)?)?;
    m.add_function(wrap_pyfunction!(attendance_on_roll_json, m)?)?;
    m.add_function(wrap_pyfunction!(attendance_fee_locked_json, m)?)?;
    m.add_function(wrap_pyfunction!(attendance_evaluate_monthly_rows_json, m)?)?;
    m.add_function(wrap_pyfunction!(attendance_build_alarm_reasons_json, m)?)?;
    m.add_function(wrap_pyfunction!(attendance_validate_qr_punch_eligibility_json, m)?)?;
    m.add_function(wrap_pyfunction!(eligibility_judge_fever_json, m)?)?;
    m.add_function(wrap_pyfunction!(eligibility_judge_infection_json, m)?)?;
    m.add_function(wrap_pyfunction!(eligibility_judge_attendance_json, m)?)?;
    m.add_function(wrap_pyfunction!(health_interpolate_standard_json, m)?)?;
    m.add_function(wrap_pyfunction!(health_growth_deviation_label_json, m)?)?;
    m.add_function(wrap_pyfunction!(health_normalize_legacy_allergy_names_json, m)?)?;
    m.add_function(wrap_pyfunction!(health_check_is_stale_json, m)?)?;
    m.add_function(wrap_pyfunction!(health_expired_allergy_count_json, m)?)?;
    m.add_function(wrap_pyfunction!(health_build_measurement_chart_payload_json, m)?)?;
    m.add_function(wrap_pyfunction!(health_build_health_attention_labels_json, m)?)?;
    m.add_function(wrap_pyfunction!(medication_validate_transition_json, m)?)?;
    m.add_function(wrap_pyfunction!(nap_check_get_next_posture_json, m)?)?;
    m.add_function(wrap_pyfunction!(nap_check_generate_time_slots_json, m)?)?;
    m.add_function(wrap_pyfunction!(nap_check_get_current_nearest_slot_json, m)?)?;
    m.add_function(wrap_pyfunction!(nap_check_summarize_nap_sheet_status_json, m)?)?;
    // shift_ops（R4-19〜R4-24 の Python サービス Rust 移植）
    m.add_function(wrap_pyfunction!(shift_ops_age_class_on_json, m)?)?;
    m.add_function(wrap_pyfunction!(shift_ops_detect_day_gaps_json, m)?)?;
    m.add_function(wrap_pyfunction!(shift_ops_compute_plan_diff_json, m)?)?;
    m.add_function(wrap_pyfunction!(shift_ops_match_staff_patterns_json, m)?)?;
    m.add_function(wrap_pyfunction!(shift_ops_monthly_holiday_target_json, m)?)?;
    m.add_function(wrap_pyfunction!(shift_ops_suggestion_id_json, m)?)?;
    m.add_function(wrap_pyfunction!(shift_ops_summarize_diagnostics_json, m)?)?;
    m.add_function(wrap_pyfunction!(shift_ops_children_csv_json, m)?)?;
    m.add_function(wrap_pyfunction!(shift_ops_staff_csv_json, m)?)?;
    m.add_function(wrap_pyfunction!(shift_ops_preferences_csv_json, m)?)?;
    // tabular（R5-01〜R5-06 の CSV/XLSX 移行）
    m.add_function(wrap_pyfunction!(tabular_read_csv_matrix_json, m)?)?;
    m.add_function(wrap_pyfunction!(tabular_build_csv_bytes, m)?)?;
    m.add_function(wrap_pyfunction!(tabular_read_xlsx_matrix_json, m)?)?;
    m.add_function(wrap_pyfunction!(tabular_build_xlsx_bytes, m)?)?;
    m.add_function(wrap_pyfunction!(tabular_rewrite_xlsx_cells, m)?)?;
    // import_validation（R5-08〜R5-11 の取込バリデーション移行）
    m.add_function(wrap_pyfunction!(import_normalize_header_json, m)?)?;
    m.add_function(wrap_pyfunction!(import_normalize_cell_json, m)?)?;
    m.add_function(wrap_pyfunction!(import_parse_int_json, m)?)?;
    m.add_function(wrap_pyfunction!(import_parse_date_json, m)?)?;
    m.add_function(wrap_pyfunction!(import_parse_bool_json, m)?)?;
    m.add_function(wrap_pyfunction!(import_parse_name_fields_json, m)?)?;
    m.add_function(wrap_pyfunction!(import_validate_dataset_rows_json, m)?)?;
    // ledger（R5-13〜R5-14 の初期台帳移行）
    m.add_function(wrap_pyfunction!(ledger_parse_excel_date_json, m)?)?;
    m.add_function(wrap_pyfunction!(ledger_clean_rows_json, m)?)?;
    // calendar_calc（R6-01〜R6-03 のカレンダー日付計算移行）
    m.add_function(wrap_pyfunction!(calendar_start_of_week_json, m)?)?;
    m.add_function(wrap_pyfunction!(calendar_shift_anchor_date_json, m)?)?;
    m.add_function(wrap_pyfunction!(calendar_view_window_dates_json, m)?)?;
    m.add_function(wrap_pyfunction!(calendar_add_months_json, m)?)?;
    m.add_function(wrap_pyfunction!(calendar_clamp_month_day_json, m)?)?;
    m.add_function(wrap_pyfunction!(calendar_monthly_weekday_date_json, m)?)?;
    m.add_function(wrap_pyfunction!(calendar_generate_series_instances_json, m)?)?;
    // pims（R5-16〜R5-19 の PIMS 連携移行）
    m.add_function(wrap_pyfunction!(pims_normalize_name_json, m)?)?;
    m.add_function(wrap_pyfunction!(pims_parse_date_str_json, m)?)?;
    m.add_function(wrap_pyfunction!(pims_parse_time_str_json, m)?)?;
    m.add_function(wrap_pyfunction!(pims_parse_codmon_csv_json, m)?)?;
    m.add_function(wrap_pyfunction!(pims_build_monthly_export_json, m)?)?;
    m.add_function(wrap_pyfunction!(pims_build_missing_checkouts_csv, m)?)?;
    // survey_rules（R6-07〜R6-08 のアンケートルール移行）
    m.add_function(wrap_pyfunction!(survey_evaluate_status_json, m)?)?;
    m.add_function(wrap_pyfunction!(survey_closes_soon_json, m)?)?;
    m.add_function(wrap_pyfunction!(survey_matches_parent_targets_json, m)?)?;
    m.add_function(wrap_pyfunction!(survey_validate_definition_json, m)?)?;
    m.add_function(wrap_pyfunction!(survey_normalize_questions_json, m)?)?;
    m.add_function(wrap_pyfunction!(survey_sanitize_csv_header, m)?)?;
    // plan_docs_core（R6-11〜R6-13 の plan_docs コアロジック移行）
    m.add_function(wrap_pyfunction!(plandocs_mask_facility_text_json, m)?)?;
    m.add_function(wrap_pyfunction!(plandocs_facility_row_id, m)?)?;
    m.add_function(wrap_pyfunction!(plandocs_merge_cells_json, m)?)?;
    m.add_function(wrap_pyfunction!(plandocs_wrap_text_lines_json, m)?)?;
    m.add_function(wrap_pyfunction!(plandocs_layout_chunks_json, m)?)?;
    // institutional（R6-18〜R6-19 の施設記録バリデーション移行）
    m.add_function(wrap_pyfunction!(plandocs_institutional_fiscal_year_json, m)?)?;
    m.add_function(wrap_pyfunction!(plandocs_institutional_clean_required, m)?)?;
    m.add_function(wrap_pyfunction!(plandocs_institutional_clean_optional, m)?)?;
    m.add_function(wrap_pyfunction!(plandocs_institutional_validate_record_fields, m)?)?;
    Ok(())
}
