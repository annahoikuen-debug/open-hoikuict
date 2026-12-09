use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyBytes;

use primitives::SimpleDate;

mod doc_export;
mod extended_care;
mod pdf_gen;
mod primitives;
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
    m.add_function(wrap_pyfunction!(zengin_normalize_result_records, m)?)?;
    m.add_function(wrap_pyfunction!(zengin_parse_data_result_record_json, m)?)?;
    m.add_function(wrap_pyfunction!(zengin_parse_trailer_json, m)?)?;
    m.add_function(wrap_pyfunction!(primitives_parse_year_month_json, m)?)?;
    m.add_function(wrap_pyfunction!(primitives_apply_proration_rounding, m)?)?;
    m.add_function(wrap_pyfunction!(primitives_fiscal_age, m)?)?;
    m.add_function(wrap_pyfunction!(extended_care_normalize_plan_json, m)?)?;
    m.add_function(wrap_pyfunction!(extended_care_evaluate_plan_json, m)?)?;
    m.add_function(wrap_pyfunction!(build_zip_archive, m)?)?;
    m.add_function(wrap_pyfunction!(render_monthly_pdf, m)?)?;
    m.add_function(wrap_pyfunction!(render_monthly_batch_zip, m)?)?;
    Ok(())
}
