//! institutional.rs（Phase R6: R6-18）。
//!
//! 対応元: `open-hoikuict/institutional_record_service.py` の純粋ロジック関数。
//! データベースセッションや HTTP 例外に依存しない、日付計算・バリデーション関数を移植。

use crate::primitives::SimpleDate;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use serde::{Deserialize, Serialize};

// ============================================================================
// R6-18: fiscal_year_for_datetime （institutional_record_service.py より移植）
// ============================================================================

/// `fiscal_year_for_datetime` の Rust 移植。
///
/// 4 月始まりの会計年度を返す。4 月〜12 月は当該年度、1 月〜3 月は前年度。
pub fn fiscal_year_for_date_iso(date_iso: &str) -> Result<i32, String> {
    let date = SimpleDate::parse_ymd(date_iso)
        .map_err(|e| format!("VALIDATION:invalid date format: {date_iso} ({e})"))?;
    let fiscal_year = if date.month >= 4 { date.year } else { date.year - 1 };
    Ok(fiscal_year)
}

/// `fiscal_year_for_date_iso` の PyO3 ワッパー。
/// 入力JSON: { "date_iso": "YYYY-MM-DD" }
/// 出力JSON: { "fiscal_year": i32 }
#[pyfunction]
pub fn plandocs_institutional_fiscal_year_json(payload_json: &str) -> PyResult<String> {
    #[derive(Deserialize)]
    struct FiscalYearInput {
        date_iso: String,
    }

    let input: FiscalYearInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))?;

    let fiscal_year = fiscal_year_for_date_iso(&input.date_iso)
        .map_err(PyValueError::new_err)?;

    #[derive(Serialize)]
    struct FiscalYearOutput {
        fiscal_year: i32,
    }

    serde_json::to_string(&FiscalYearOutput { fiscal_year })
        .map_err(|e| PyValueError::new_err(format!("VALIDATION:{e}")))
}

// ============================================================================
// R6-18: _clean_required / _clean_optional （institutional_record_service.py より移植）
// ============================================================================

/// 純粋 Rust 版 `_clean_required`。
pub fn clean_required_str(value: &str, field_label: &str, max_length: usize) -> Result<String, String> {
    let cleaned = value.trim();
    if cleaned.is_empty() {
        return Err(format!("{field_label}を入力してください"));
    }
    if cleaned.chars().count() > max_length {
        return Err(format!("{field_label}は{max_length}文字以内で入力してください"));
    }
    Ok(cleaned.to_string())
}

/// 純粋 Rust 版 `_clean_optional`。
pub fn clean_optional_str(
    value: Option<&str>,
    field_label: &str,
    max_length: usize,
) -> Result<Option<String>, String> {
    let cleaned = value.unwrap_or("").trim();
    if cleaned.is_empty() {
        return Ok(None);
    }
    if cleaned.chars().count() > max_length {
        return Err(format!("{field_label}は{max_length}文字以内で入力してください"));
    }
    Ok(Some(cleaned.to_string()))
}

/// `_clean_required` の Rust 移植。
///
/// 前後の空白を除去し、空ならエラー、max_length 超過ならエラー。
#[pyfunction]
pub fn plandocs_institutional_clean_required(
    value: &str,
    field_label: &str,
    max_length: usize,
) -> PyResult<String> {
    clean_required_str(value, field_label, max_length).map_err(PyValueError::new_err)
}

/// `_clean_optional` の Rust 移植。
///
/// 前後の空白を除去し、空なら None、max_length 超過ならエラー。
/// PyO3 の制約により Option<&str> ではなく &str を受け取り、空文字列を None として扱う。
#[pyfunction]
pub fn plandocs_institutional_clean_optional(
    value: &str,
    field_label: &str,
    max_length: usize,
) -> PyResult<Option<String>> {
    clean_optional_str(Some(value), field_label, max_length).map_err(PyValueError::new_err)
}

// ============================================================================
// R6-18: _validate_record_fields （institutional_record_service.py より移植）
// ============================================================================

/// 記録フィールドのバリデーション結果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidateRecordFieldsOutput {
    pub title: String,
    pub origin: String,
    pub background: String,
    pub purpose: String,
    pub revisit_condition: Option<String>,
    pub fiscal_year: Option<i32>,
}

/// 純粋 Rust 版 `_validate_record_fields`。
pub fn validate_record_fields_str(payload_json: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    struct ValidateRecordInput {
        title: String,
        origin: String,
        background: String,
        purpose: String,
        revisit_condition: Option<String>,
        fiscal_year: Option<i32>,
    }

    let input: ValidateRecordInput =
        serde_json::from_str(payload_json).map_err(|e| format!("VALIDATION:{e}"))?;

    if let Some(fy) = input.fiscal_year {
        if !(1900..=2100).contains(&fy) {
            return Err("対象年度は1900〜2100で入力してください".to_string());
        }
    }

    if input.origin == "retrospective" && input.fiscal_year.is_none() {
        return Err("行事反省には対象年度が必要です".to_string());
    }

    let output = ValidateRecordFieldsOutput {
        title: clean_required_str(&input.title, "タイトル", 200)?,
        origin: input.origin,
        background: clean_required_str(&input.background, "きっかけ・背景", 10000)?,
        purpose: clean_required_str(&input.purpose, "目的", 4000)?,
        revisit_condition: clean_optional_str(
            input.revisit_condition.as_deref(),
            "見直し条件",
            4000,
        )?,
        fiscal_year: input.fiscal_year,
    };

    serde_json::to_string(&output).map_err(|e| format!("VALIDATION:{e}"))
}

/// `_validate_record_fields` の Rust 移植。
///
/// 入力JSON: { title, origin, background, purpose, revisit_condition, fiscal_year }
/// 出力JSON: { title, origin, background, purpose, revisit_condition, fiscal_year }
///
/// エラー時は PyValueError ("VALIDATION:...") を返す。
#[pyfunction]
pub fn plandocs_institutional_validate_record_fields(payload_json: &str) -> PyResult<String> {
    validate_record_fields_str(payload_json).map_err(PyValueError::new_err)
}

// ============================================================================
// PyO3 ワッパー関数（JSON 境界）
// ============================================================================

// 上記 #[pyfunction] 関数は lib.rs で登録済み

// ============================================================================
// ユニットテスト
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fiscal_year_for_date_iso_april_to_december() {
        assert_eq!(fiscal_year_for_date_iso("2026-04-01").unwrap(), 2026);
        assert_eq!(fiscal_year_for_date_iso("2026-12-31").unwrap(), 2026);
    }

    #[test]
    fn test_fiscal_year_for_date_iso_jan_to_march() {
        assert_eq!(fiscal_year_for_date_iso("2027-01-01").unwrap(), 2026);
        assert_eq!(fiscal_year_for_date_iso("2027-03-31").unwrap(), 2026);
    }

    #[test]
    fn test_fiscal_year_for_date_iso_invalid_format() {
        let result = fiscal_year_for_date_iso("2026-13-01");
        assert!(result.is_err());
    }

    #[test]
    fn test_clean_required_valid() {
        let result = clean_required_str("  hello  ", "タイトル", 100).unwrap();
        assert_eq!(result, "hello");
    }

    #[test]
    fn test_clean_required_empty() {
        let result = clean_required_str("   ", "タイトル", 100);
        assert!(result.is_err());
        assert_eq!(result.unwrap_err(), "タイトルを入力してください");
    }

    #[test]
    fn test_clean_required_too_long() {
        let result = clean_required_str(&"a".repeat(201), "タイトル", 200);
        assert!(result.is_err());
        // 日本語200文字は OK
        assert!(clean_required_str(&"あ".repeat(200), "タイトル", 200).is_ok());
    }

    #[test]
    fn test_clean_optional_some() {
        let result = clean_optional_str(Some("  world  "), "背景", 10000).unwrap();
        assert_eq!(result, Some("world".to_string()));
    }

    #[test]
    fn test_clean_optional_none() {
        let result = clean_optional_str(Some(""), "背景", 10000).unwrap();
        assert_eq!(result, None);
    }

    #[test]
    fn test_clean_optional_empty_string() {
        let result = clean_optional_str(Some("   "), "背景", 10000).unwrap();
        assert_eq!(result, None);
    }

    #[test]
    fn test_validate_record_fields_valid() {
        let payload = r#"{
            "title": "テスト記録",
            "origin": "safety_incident",
            "background": "背景テキスト",
            "purpose": "目的テキスト",
            "revisit_condition": null,
            "fiscal_year": 2026
        }"#;
        let result = validate_record_fields_str(payload).unwrap();
        let output: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(output["title"], "テスト記録");
        assert_eq!(output["fiscal_year"], 2026);
    }

    #[test]
    fn test_validate_record_fields_retrospective_without_fiscal_year() {
        let payload = r#"{
            "title": "テスト",
            "origin": "retrospective",
            "background": "背景",
            "purpose": "目的",
            "revisit_condition": null,
            "fiscal_year": null
        }"#;
        let result = validate_record_fields_str(payload);
        assert!(result.is_err());
    }

    #[test]
    fn test_validate_record_fields_fiscal_year_out_of_range() {
        let payload = r#"{
            "title": "テスト",
            "origin": "safety_incident",
            "background": "背景",
            "purpose": "目的",
            "revisit_condition": null,
            "fiscal_year": 1899
        }"#;
        let result = validate_record_fields_str(payload);
        assert!(result.is_err());
    }
}
