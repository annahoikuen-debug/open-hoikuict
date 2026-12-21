use crate::primitives::SimpleDate;
use serde::{Deserialize, Serialize};

// ============================================================================
// 子供の健康・発育計算ロジック (child_health)
//
// Python 側 child_health_service.py の interpolate_standard / growth_deviation_label
// を Rust 側に移植し、PyO3 JSON 境界で公開する。
// ============================================================================

// 厚生労働省 乳幼児身体発育標準曲線（2010）の概算参考値（目安）。
// 各エントリ: (か月齢, 平均値, 標準偏差)。0-72か月、線形補間で評価する。

pub const GROWTH_STANDARDS_MALE_HEIGHT: &[(f64, f64, f64)] = &[
    (0.0, 49.8, 4.5),
    (3.0, 60.9, 4.2),
    (6.0, 67.6, 4.0),
    (9.0, 72.0, 3.8),
    (12.0, 75.7, 3.7),
    (18.0, 81.7, 3.6),
    (24.0, 87.0, 3.5),
    (30.0, 91.0, 3.5),
    (36.0, 96.1, 3.5),
    (42.0, 100.8, 3.6),
    (48.0, 105.6, 3.7),
    (54.0, 109.8, 3.8),
    (60.0, 114.3, 4.0),
    (66.0, 118.0, 4.2),
    (72.0, 121.9, 4.4),
];

pub const GROWTH_STANDARDS_MALE_WEIGHT: &[(f64, f64, f64)] = &[
    (0.0, 3.1, 0.8),
    (3.0, 6.3, 0.9),
    (6.0, 7.9, 1.0),
    (9.0, 8.9, 1.1),
    (12.0, 9.5, 1.1),
    (18.0, 10.9, 1.2),
    (24.0, 12.4, 1.3),
    (30.0, 13.3, 1.3),
    (36.0, 14.2, 1.4),
    (42.0, 15.3, 1.5),
    (48.0, 16.5, 1.6),
    (54.0, 17.4, 1.6),
    (60.0, 18.4, 1.7),
    (66.0, 19.3, 1.8),
    (72.0, 20.3, 1.9),
];

pub const GROWTH_STANDARDS_FEMALE_HEIGHT: &[(f64, f64, f64)] = &[
    (0.0, 49.1, 4.4),
    (3.0, 59.7, 4.1),
    (6.0, 65.7, 3.9),
    (9.0, 70.1, 3.7),
    (12.0, 74.0, 3.6),
    (18.0, 80.1, 3.5),
    (24.0, 85.6, 3.4),
    (30.0, 89.9, 3.4),
    (36.0, 95.0, 3.4),
    (42.0, 99.4, 3.5),
    (48.0, 104.3, 3.6),
    (54.0, 108.2, 3.7),
    (60.0, 112.9, 3.9),
    (66.0, 116.4, 4.1),
    (72.0, 120.4, 4.3),
];

pub const GROWTH_STANDARDS_FEMALE_WEIGHT: &[(f64, f64, f64)] = &[
    (0.0, 3.0, 0.7),
    (3.0, 5.8, 0.8),
    (6.0, 7.3, 0.9),
    (9.0, 8.2, 1.0),
    (12.0, 8.9, 1.0),
    (18.0, 10.2, 1.1),
    (24.0, 11.8, 1.2),
    (30.0, 12.8, 1.2),
    (36.0, 13.9, 1.3),
    (42.0, 14.9, 1.4),
    (48.0, 16.0, 1.5),
    (54.0, 16.9, 1.5),
    (60.0, 17.8, 1.6),
    (66.0, 18.7, 1.7),
    (72.0, 19.7, 1.8),
];

// ---------------------------------------------------------------------------
// interpolate_standard: 発育標準テーブル線形補間
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct InterpolateStandardInput {
    pub table: Vec<[f64; 3]>,
    pub months: f64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct InterpolateStandardOutput {
    pub mean: f64,
    pub sd: f64,
}

pub fn interpolate_standard(input: &InterpolateStandardInput) -> Result<InterpolateStandardOutput, String> {
    let table = &input.table;
    if table.is_empty() {
        return Err("table is empty".to_string());
    }
    let months = input.months;

    if months <= table[0][0] {
        return Ok(InterpolateStandardOutput {
            mean: table[0][1],
            sd: table[0][2],
        });
    }
    let last_idx = table.len() - 1;
    if months >= table[last_idx][0] {
        let last = &table[last_idx];
        return Ok(InterpolateStandardOutput {
            mean: last[1],
            sd: last[2],
        });
    }

    for i in 0..table.len() - 1 {
        let m0 = table[i][0];
        let mean0 = table[i][1];
        let sd0 = table[i][2];
        let m1 = table[i + 1][0];
        let mean1 = table[i + 1][1];
        let sd1 = table[i + 1][2];

        if m0 <= months && months <= m1 {
            let t = if m1 > m0 { (months - m0) / (m1 - m0) } else { 0.0 };
            return Ok(InterpolateStandardOutput {
                mean: mean0 + (mean1 - mean0) * t,
                sd: sd0 + (sd1 - sd0) * t,
            });
        }
    }

    let last = &table[last_idx];
    Ok(InterpolateStandardOutput {
        mean: last[1],
        sd: last[2],
    })
}

// ---------------------------------------------------------------------------
// growth_deviation_label: 発育偏差（SDスコア / パーセンタイル帯）ラベル判定
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct GrowthDeviationLabelInput {
    pub sex: String,       // "male" or "female"
    pub attribute: String, // "height" or "weight"
    pub value: f64,
    pub birth_date: String,  // YYYY-MM-DD
    pub measured_at: String, // YYYY-MM-DD
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct GrowthDeviationLabelOutput {
    pub label: Option<String>,
    pub z_score: Option<f64>,
}

fn table_for(sex: &str, attribute: &str) -> Option<&'static [(f64, f64, f64)]> {
    match (sex, attribute) {
        ("male", "height") => Some(GROWTH_STANDARDS_MALE_HEIGHT),
        ("male", "weight") => Some(GROWTH_STANDARDS_MALE_WEIGHT),
        ("female", "height") => Some(GROWTH_STANDARDS_FEMALE_HEIGHT),
        ("female", "weight") => Some(GROWTH_STANDARDS_FEMALE_WEIGHT),
        _ => None,
    }
}

fn days_between(birth_date_str: &str, measured_date_str: &str) -> i64 {
    let birth_date = match SimpleDate::parse_ymd(birth_date_str) {
        Ok(d) => d,
        Err(_) => return 0,
    };
    let measured_date = match SimpleDate::parse_ymd(measured_date_str) {
        Ok(d) => d,
        Err(_) => return 0,
    };
    let birth_ordinal: i64 = birth_date.to_ordinal_days();
    let measured_ordinal: i64 = measured_date.to_ordinal_days();
    (measured_ordinal - birth_ordinal).abs() * if measured_ordinal >= birth_ordinal { 1 } else { -1 }
}

pub fn growth_deviation_label(input: &GrowthDeviationLabelInput) -> Result<GrowthDeviationLabelOutput, String> {
    let sex = input.sex.as_str();
    let attribute = input.attribute.as_str();

    let table = match table_for(sex, attribute) {
        Some(t) => t,
        None => {
            return Ok(GrowthDeviationLabelOutput {
                label: None,
                z_score: None,
            })
        }
    };

    let months = days_between(&input.birth_date, &input.measured_at) as f64 / 30.44;

    if months < 0.0 || months > 72.0 {
        return Ok(GrowthDeviationLabelOutput {
            label: None,
            z_score: None,
        });
    }

    let interp_input = InterpolateStandardInput {
        table: table.iter().map(|&(m, mean, sd)| [m, mean, sd]).collect(),
        months,
    };
    let interp = interpolate_standard(&interp_input)?;

    if interp.sd <= 0.0 {
        return Ok(GrowthDeviationLabelOutput {
            label: None,
            z_score: None,
        });
    }

    let z_score = (input.value - interp.mean) / interp.sd;
    let attr_label = if attribute == "height" { "身長" } else { "体重" };

    let label = if z_score >= 2.0 {
        Some(format!("{}偏位（高／+2SD以上）", attr_label))
    } else if z_score <= -2.0 {
        Some(format!("{}偏位（低／-2SD以下）", attr_label))
    } else {
        None
    };

    Ok(GrowthDeviationLabelOutput {
        label,
        z_score: Some(z_score),
    })
}

// ============================================================================
// PyO3 ラッパー
// ============================================================================

use pyo3::prelude::*;

#[pyfunction]
pub fn health_interpolate_standard_json(payload_json: &str) -> PyResult<String> {
    let input: InterpolateStandardInput = serde_json::from_str(payload_json).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: invalid JSON: {}", e))
    })?;
    let output = interpolate_standard(&input).map_err(pyo3::exceptions::PyValueError::new_err)?;
    serde_json::to_string(&output).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: serialize error: {}", e))
    })
}

#[pyfunction]
pub fn health_growth_deviation_label_json(payload_json: &str) -> PyResult<String> {
    let input: GrowthDeviationLabelInput = serde_json::from_str(payload_json).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: invalid JSON: {}", e))
    })?;
    let output = growth_deviation_label(&input).map_err(pyo3::exceptions::PyValueError::new_err)?;
    serde_json::to_string(&output).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: serialize error: {}", e))
    })
}

// ============================================================================
// 単体テスト
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn male_height_table() -> Vec<[f64; 3]> {
        GROWTH_STANDARDS_MALE_HEIGHT.iter().map(|&(m, mean, sd)| [m, mean, sd]).collect()
    }

    fn female_weight_table() -> Vec<[f64; 3]> {
        GROWTH_STANDARDS_FEMALE_WEIGHT.iter().map(|&(m, mean, sd)| [m, mean, sd]).collect()
    }

    // ---- interpolate_standard ----

    #[test]
    fn interpolate_standard_at_first_point() {
        let input = InterpolateStandardInput {
            table: male_height_table(),
            months: 0.0,
        };
        let out = interpolate_standard(&input).unwrap();
        assert!((out.mean - 49.8).abs() < 1e-9);
        assert!((out.sd - 4.5).abs() < 1e-9);
    }

    #[test]
    fn interpolate_standard_at_last_point() {
        let input = InterpolateStandardInput {
            table: male_height_table(),
            months: 72.0,
        };
        let out = interpolate_standard(&input).unwrap();
        assert!((out.mean - 121.9).abs() < 1e-9);
        assert!((out.sd - 4.4).abs() < 1e-9);
    }

    #[test]
    fn interpolate_standard_below_range_clamps_to_first() {
        let input = InterpolateStandardInput {
            table: male_height_table(),
            months: -5.0,
        };
        let out = interpolate_standard(&input).unwrap();
        assert!((out.mean - 49.8).abs() < 1e-9);
    }

    #[test]
    fn interpolate_standard_above_range_clamps_to_last() {
        let input = InterpolateStandardInput {
            table: male_height_table(),
            months: 100.0,
        };
        let out = interpolate_standard(&input).unwrap();
        assert!((out.mean - 121.9).abs() < 1e-9);
    }

    #[test]
    fn interpolate_standard_midpoint_linear() {
        // 0 か月 (49.8, 4.5) と 3 か月 (60.9, 4.2) の中間 1.5 か月
        let input = InterpolateStandardInput {
            table: male_height_table(),
            months: 1.5,
        };
        let out = interpolate_standard(&input).unwrap();
        let expected_mean = 49.8 + (60.9 - 49.8) * 0.5;
        let expected_sd = 4.5 + (4.2 - 4.5) * 0.5;
        assert!((out.mean - expected_mean).abs() < 1e-9);
        assert!((out.sd - expected_sd).abs() < 1e-9);
    }

    #[test]
    fn interpolate_standard_empty_table_error() {
        let input = InterpolateStandardInput {
            table: vec![],
            months: 0.0,
        };
        let result = interpolate_standard(&input);
        assert!(result.is_err());
    }

    // ---- growth_deviation_label ----

    #[test]
    fn growth_deviation_label_male_height_normal() {
        // 生後 0 か月、身長 49.8cm（平均値）→ z_score ≈ 0 → ラベルなし
        let input = GrowthDeviationLabelInput {
            sex: "male".to_string(),
            attribute: "height".to_string(),
            value: 49.8,
            birth_date: "2026-01-01".to_string(),
            measured_at: "2026-01-01".to_string(),
        };
        let out = growth_deviation_label(&input).unwrap();
        assert!(out.label.is_none());
        assert!((out.z_score.unwrap() - 0.0).abs() < 1e-9);
    }

    #[test]
    fn growth_deviation_label_male_height_high() {
        // 生後 0 か月、身長 58.8cm（平均+2SD）→ ラベルあり（高）
        let input = GrowthDeviationLabelInput {
            sex: "male".to_string(),
            attribute: "height".to_string(),
            value: 58.8,
            birth_date: "2026-01-01".to_string(),
            measured_at: "2026-01-01".to_string(),
        };
        let out = growth_deviation_label(&input).unwrap();
        assert!(out.label.is_some());
        assert!(out.label.as_ref().unwrap().contains("偏位"));
    }

    #[test]
    fn growth_deviation_label_male_height_low() {
        // 生後 0 か月、身長 40.8cm（平均-2SD）→ ラベルあり（低）
        let input = GrowthDeviationLabelInput {
            sex: "male".to_string(),
            attribute: "height".to_string(),
            value: 40.8,
            birth_date: "2026-01-01".to_string(),
            measured_at: "2026-01-01".to_string(),
        };
        let out = growth_deviation_label(&input).unwrap();
        assert!(out.label.is_some());
        assert!(out.label.as_ref().unwrap().contains("低"));
    }

    #[test]
    fn growth_deviation_label_invalid_sex_returns_none() {
        let input = GrowthDeviationLabelInput {
            sex: "other".to_string(),
            attribute: "height".to_string(),
            value: 50.0,
            birth_date: "2026-01-01".to_string(),
            measured_at: "2026-01-01".to_string(),
        };
        let out = growth_deviation_label(&input).unwrap();
        assert!(out.label.is_none());
        assert!(out.z_score.is_none());
    }

    #[test]
    fn growth_deviation_label_out_of_range_months_returns_none() {
        // 生後 80 か月（72 を超える）→ ラベルなし
        let input = GrowthDeviationLabelInput {
            sex: "male".to_string(),
            attribute: "height".to_string(),
            value: 120.0,
            birth_date: "2020-01-01".to_string(),
            measured_at: "2026-09-01".to_string(), // 約 80 か月
        };
        let out = growth_deviation_label(&input).unwrap();
        assert!(out.label.is_none());
        assert!(out.z_score.is_none());
    }

    #[test]
    fn growth_deviation_label_female_weight_normal() {
        let input = GrowthDeviationLabelInput {
            sex: "female".to_string(),
            attribute: "weight".to_string(),
            value: 3.0,
            birth_date: "2026-01-01".to_string(),
            measured_at: "2026-01-01".to_string(),
        };
        let out = growth_deviation_label(&input).unwrap();
        assert!(out.label.is_none());
        assert!((out.z_score.unwrap() - 0.0).abs() < 1e-9);
    }

    #[test]
    fn growth_deviation_label_negative_months_returns_none() {
        // 測定日が生年月日より前 → ラベルなし
        let input = GrowthDeviationLabelInput {
            sex: "male".to_string(),
            attribute: "height".to_string(),
            value: 50.0,
            birth_date: "2026-01-01".to_string(),
            measured_at: "2025-12-01".to_string(),
        };
        let out = growth_deviation_label(&input).unwrap();
        assert!(out.label.is_none());
        assert!(out.z_score.is_none());
    }
}

// ============================================================================
// normalize_legacy_allergy_names: レガシー extra_data からアレルギー名正規化
// ============================================================================

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct NormalizeLegacyAllergyNamesInput {
    pub extra_data: Option<serde_json::Value>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct NormalizeLegacyAllergyNamesOutput {
    pub names: Vec<String>,
}

pub fn normalize_legacy_allergy_names(input: &NormalizeLegacyAllergyNamesInput) -> Result<NormalizeLegacyAllergyNamesOutput, String> {
    let extra_data = match &input.extra_data {
        Some(v) => v,
        None => return Ok(NormalizeLegacyAllergyNamesOutput { names: vec![] }),
    };

    let obj = match extra_data.as_object() {
        Some(o) => o,
        None => return Ok(NormalizeLegacyAllergyNamesOutput { names: vec![] }),
    };

    let raw_value = match obj.get("allergy") {
        Some(v) => v,
        None => return Ok(NormalizeLegacyAllergyNamesOutput { names: vec![] }),
    };

    let candidates: Vec<String> = match raw_value {
        serde_json::Value::String(s) => {
            s.replace("、", ",").split(',').map(|c| c.trim().to_string()).collect()
        }
        serde_json::Value::Array(arr) => {
            arr.iter().map(|v| v.as_str().unwrap_or("").trim().to_string()).collect()
        }
        _ => vec![],
    };

    let mut normalized: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for candidate in candidates {
        let value = candidate.trim();
        if value.is_empty() || seen.contains(value) {
            continue;
        }
        seen.insert(value.to_string());
        normalized.push(value.to_string());
    }

    Ok(NormalizeLegacyAllergyNamesOutput { names: normalized })
}

// ============================================================================
// health_check_is_stale: 健診記録が期限切れか判定
// ============================================================================

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct HealthCheckIsStaleInput {
    pub records: Vec<serde_json::Value>,
    pub max_age_days: Option<i32>,
    pub today: Option<String>, // YYYY-MM-DD
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct HealthCheckIsStaleOutput {
    pub is_stale: bool,
}

fn extract_checked_at(record: &serde_json::Value) -> Option<String> {
    record.get("checked_at").and_then(|v| v.as_str()).map(|s| s.to_string())
}

fn extract_check_type(record: &serde_json::Value) -> Option<String> {
    record.get("check_type").and_then(|v| v.as_str()).map(|s| s.to_string())
}

pub fn health_check_is_stale(input: &HealthCheckIsStaleInput) -> Result<HealthCheckIsStaleOutput, String> {
    let max_age_days = input.max_age_days.unwrap_or(180);
    let today_str = input.today.as_deref().unwrap_or("");

    let latest_graph_record: Option<&serde_json::Value> = input.records.iter()
        .filter(|r| {
            extract_check_type(r).map_or(false, |ct| ct == "entrance" || ct == "periodic")
        })
        .max_by_key(|r| extract_checked_at(r).unwrap_or_default());

    let latest = match latest_graph_record {
        Some(r) => r,
        None => return Ok(HealthCheckIsStaleOutput { is_stale: true }),
    };

    let checked_at = extract_checked_at(latest).unwrap_or_default();
    if checked_at.is_empty() {
        return Ok(HealthCheckIsStaleOutput { is_stale: true });
    }

    let checked_date_str = checked_at.get(..10).unwrap_or(&checked_at);
    if today_str.is_empty() {
        return Ok(HealthCheckIsStaleOutput { is_stale: true });
    }

    let today_parsed = match SimpleDate::parse_ymd(&today_str) {
        Ok(d) => d,
        Err(_) => return Ok(HealthCheckIsStaleOutput { is_stale: true }),
    };
    let checked_parsed = match SimpleDate::parse_ymd(checked_date_str) {
        Ok(d) => d,
        Err(_) => return Ok(HealthCheckIsStaleOutput { is_stale: true }),
    };

    let days_diff = today_parsed.to_ordinal_days() - checked_parsed.to_ordinal_days();
    let is_stale = days_diff > max_age_days as i64;

    Ok(HealthCheckIsStaleOutput { is_stale })
}

// ============================================================================
// expired_allergy_count: 期限切れアレルギー件数
// ============================================================================

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ExpiredAllergyCountInput {
    pub allergies: Vec<serde_json::Value>,
    pub today: Option<String>, // YYYY-MM-DD
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ExpiredAllergyCountOutput {
    pub count: i32,
}

pub fn expired_allergy_count(input: &ExpiredAllergyCountInput) -> Result<ExpiredAllergyCountOutput, String> {
    let today_str = input.today.as_deref().unwrap_or("");

    if today_str.is_empty() {
        return Ok(ExpiredAllergyCountOutput { count: 0 });
    }

    let today_parsed = match SimpleDate::parse_ymd(&today_str) {
        Ok(d) => d,
        Err(_) => return Ok(ExpiredAllergyCountOutput { count: 0 }),
    };
    let today_ordinal: i64 = today_parsed.to_ordinal_days();

    let mut count: i32 = 0;
    for allergy in &input.allergies {
        let valid_until = match allergy.get("valid_until").and_then(|v| v.as_str()) {
            Some(s) if !s.is_empty() => s.to_string(),
            _ => continue,
        };
        let valid_parsed = match SimpleDate::parse_ymd(&valid_until) {
            Ok(d) => d,
            Err(_) => continue,
        };
        if valid_parsed.to_ordinal_days() < today_ordinal {
            count += 1;
        }
    }

    Ok(ExpiredAllergyCountOutput { count })
}

// ============================================================================
// PyO3 ラッパー (R3-19)
// ============================================================================

#[pyfunction]
pub fn health_normalize_legacy_allergy_names_json(payload_json: &str) -> PyResult<String> {
    let input: NormalizeLegacyAllergyNamesInput = serde_json::from_str(payload_json).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: invalid JSON: {}", e))
    })?;
    let output = normalize_legacy_allergy_names(&input).map_err(pyo3::exceptions::PyValueError::new_err)?;
    serde_json::to_string(&output).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: serialize error: {}", e))
    })
}

#[pyfunction]
pub fn health_check_is_stale_json(payload_json: &str) -> PyResult<String> {
    let input: HealthCheckIsStaleInput = serde_json::from_str(payload_json).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: invalid JSON: {}", e))
    })?;
    let output = health_check_is_stale(&input).map_err(pyo3::exceptions::PyValueError::new_err)?;
    serde_json::to_string(&output).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: serialize error: {}", e))
    })
}

#[pyfunction]
pub fn health_expired_allergy_count_json(payload_json: &str) -> PyResult<String> {
    let input: ExpiredAllergyCountInput = serde_json::from_str(payload_json).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: invalid JSON: {}", e))
    })?;
    let output = expired_allergy_count(&input).map_err(pyo3::exceptions::PyValueError::new_err)?;
    serde_json::to_string(&output).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: serialize error: {}", e))
    })
}

// ============================================================================
// 単体テスト (R3-19)
// ============================================================================

#[cfg(test)]
mod r319_tests {
    use super::*;

    #[test]
    fn normalize_legacy_allergy_names_string_input() {
        let input = NormalizeLegacyAllergyNamesInput {
            extra_data: Some(serde_json::json!({"allergy": "卵, 牛乳、小麦"})),
        };
        let out = normalize_legacy_allergy_names(&input).unwrap();
        assert_eq!(out.names, vec!["卵".to_string(), "牛乳".to_string(), "小麦".to_string()]);
    }

    #[test]
    fn normalize_legacy_allergy_names_array_input() {
        let input = NormalizeLegacyAllergyNamesInput {
            extra_data: Some(serde_json::json!({"allergy": ["卵", "牛乳", "卵"]})),
        };
        let out = normalize_legacy_allergy_names(&input).unwrap();
        assert_eq!(out.names, vec!["卵".to_string(), "牛乳".to_string()]);
    }

    #[test]
    fn normalize_legacy_allergy_names_none_input() {
        let input = NormalizeLegacyAllergyNamesInput { extra_data: None };
        let out = normalize_legacy_allergy_names(&input).unwrap();
        assert!(out.names.is_empty());
    }

    #[test]
    fn health_check_is_stale_no_records() {
        let input = HealthCheckIsStaleInput {
            records: vec![],
            max_age_days: Some(180),
            today: Some("2026-01-01".to_string()),
        };
        let out = health_check_is_stale(&input).unwrap();
        assert!(out.is_stale);
    }

    #[test]
    fn health_check_is_stale_recent_record() {
        let input = HealthCheckIsStaleInput {
            records: vec![
                serde_json::json!({"check_type": "entrance", "checked_at": "2025-12-01"}),
            ],
            max_age_days: Some(180),
            today: Some("2026-01-01".to_string()),
        };
        let out = health_check_is_stale(&input).unwrap();
        assert!(!out.is_stale);
    }

    #[test]
    fn health_check_is_stale_old_record() {
        let input = HealthCheckIsStaleInput {
            records: vec![
                serde_json::json!({"check_type": "entrance", "checked_at": "2025-06-01"}),
            ],
            max_age_days: Some(180),
            today: Some("2026-01-01".to_string()),
        };
        let out = health_check_is_stale(&input).unwrap();
        assert!(out.is_stale);
    }

    #[test]
    fn expired_allergy_count_none_expired() {
        let input = ExpiredAllergyCountInput {
            allergies: vec![
                serde_json::json!({"valid_until": "2026-12-31"}),
                serde_json::json!({"valid_until": "2027-01-01"}),
            ],
            today: Some("2026-01-01".to_string()),
        };
        let out = expired_allergy_count(&input).unwrap();
        assert_eq!(out.count, 0);
    }

    #[test]
    fn expired_allergy_count_some_expired() {
        let input = ExpiredAllergyCountInput {
            allergies: vec![
                serde_json::json!({"valid_until": "2025-12-31"}),
                serde_json::json!({"valid_until": "2027-01-01"}),
                serde_json::json!({"valid_until": "2025-06-01"}),
            ],
            today: Some("2026-01-01".to_string()),
        };
        let out = expired_allergy_count(&input).unwrap();
        assert_eq!(out.count, 2);
    }

    #[test]
    fn expired_allergy_count_no_valid_until() {
        let input = ExpiredAllergyCountInput {
            allergies: vec![
                serde_json::json!({}),
                serde_json::json!({"valid_until": null}),
            ],
            today: Some("2026-01-01".to_string()),
        };
        let out = expired_allergy_count(&input).unwrap();
        assert_eq!(out.count, 0);
    }
}

// ============================================================================
// build_measurement_chart_payload: 成長グラフ用ペイロード整形
// ============================================================================

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct MeasurementRecordInput {
    pub checked_at: Option<String>,
    pub height_cm: Option<f64>,
    pub weight_kg: Option<f64>,
    pub check_type: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct BuildMeasurementChartPayloadOutput {
    pub labels: Vec<String>,
    pub height_values: Vec<Option<f64>>,
    pub weight_values: Vec<Option<f64>>,
    pub check_types: Vec<String>,
}

pub fn build_measurement_chart_payload(records: &[MeasurementRecordInput]) -> BuildMeasurementChartPayloadOutput {
    let mut labels: Vec<String> = Vec::new();
    let mut height_values: Vec<Option<f64>> = Vec::new();
    let mut weight_values: Vec<Option<f64>> = Vec::new();
    let mut check_types: Vec<String> = Vec::new();

    for record in records {
        labels.push(record.checked_at.clone().unwrap_or_default());
        height_values.push(record.height_cm);
        weight_values.push(record.weight_kg);
        check_types.push(record.check_type.clone().unwrap_or_default());
    }

    BuildMeasurementChartPayloadOutput {
        labels,
        height_values,
        weight_values,
        check_types,
    }
}

// ============================================================================
// build_health_attention_labels: 健康注意バッジ集計
// ============================================================================

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct HealthProfileInput {
    pub has_allergy: Option<bool>,
    pub has_epipen: Option<bool>,
    pub has_anaphylaxis: Option<bool>,
    pub has_febrile_seizure: Option<bool>,
    pub has_nursemaids_elbow: Option<bool>,
    pub has_medication: Option<bool>,
    pub other_management_items: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AllergyInput {
    pub valid_until: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CheckRecordInput {
    pub check_type: Option<String>,
    pub temperature: Option<f64>,
    pub checked_at: Option<String>,
    pub requires_followup: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct BuildHealthAttentionLabelsInput {
    pub profile: Option<HealthProfileInput>,
    pub allergies: Vec<AllergyInput>,
    pub check_records: Vec<CheckRecordInput>,
    pub today: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct BuildHealthAttentionLabelsOutput {
    pub labels: Vec<String>,
}

fn latest_health_check(records: &[CheckRecordInput]) -> Option<&CheckRecordInput> {
    records.iter().max_by_key(|r| r.checked_at.clone().unwrap_or_default())
}

pub fn build_health_attention_labels(input: &BuildHealthAttentionLabelsInput) -> Result<BuildHealthAttentionLabelsOutput, String> {
    let mut labels: Vec<String> = Vec::new();
    let latest_record = latest_health_check(&input.check_records);

    if let Some(p) = &input.profile {
        if p.has_allergy.unwrap_or(false) {
            labels.push("アレルギー".to_string());
        }
        if p.has_epipen.unwrap_or(false) {
            labels.push("エピペン".to_string());
        }
        if p.has_anaphylaxis.unwrap_or(false) {
            labels.push("アナフィラキシー".to_string());
        }
        if p.has_febrile_seizure.unwrap_or(false) {
            labels.push("熱性けいれん".to_string());
        }
        if p.has_nursemaids_elbow.unwrap_or(false) {
            labels.push("肘内障".to_string());
        }
        if p.has_medication.unwrap_or(false) {
            labels.push("与薬".to_string());
        }
        if let Some(items) = &p.other_management_items {
            if !items.trim().is_empty() {
                labels.push("その他管理事項".to_string());
            }
        }
    }

    // 期限切れアレルギー
    let expired_count = expired_allergy_count(&ExpiredAllergyCountInput {
        allergies: input.allergies.iter().map(|a| serde_json::json!({"valid_until": a.valid_until})).collect(),
        today: input.today.clone(),
    }).unwrap_or(ExpiredAllergyCountOutput { count: 0 });
    if expired_count.count > 0 {
        labels.push("アレルギー期限切れ".to_string());
    }

    // 要フォロー
    if let Some(lr) = latest_record {
        if lr.requires_followup.unwrap_or(false) {
            labels.push("要フォロー".to_string());
        }
    }

    // 健診要確認
    let is_stale = health_check_is_stale(&HealthCheckIsStaleInput {
        records: input.check_records.iter().map(|r| serde_json::json!({
            "check_type": r.check_type,
            "checked_at": r.checked_at,
        })).collect(),
        max_age_days: Some(180),
        today: input.today.clone(),
    }).unwrap_or(HealthCheckIsStaleOutput { is_stale: true });
    if is_stale.is_stale {
        labels.push("健診要確認".to_string());
    }

    // 発熱
    let daily_temps: Vec<&CheckRecordInput> = input.check_records.iter()
        .filter(|r| r.check_type.as_deref() == Some("daily") && r.temperature.is_some())
        .collect();
    if let Some(latest_daily) = daily_temps.iter().max_by_key(|r| r.checked_at.clone().unwrap_or_default()) {
        if let Some(temp) = latest_daily.temperature {
            if temp >= 37.5 {
                let checked_at = latest_daily.checked_at.clone().unwrap_or_default();
                labels.push(format!("発熱（{:.1}℃ / {}）", temp, checked_at));
            }
        }
    }

    Ok(BuildHealthAttentionLabelsOutput { labels })
}

// ============================================================================
// PyO3 ラッパー (R3-20)
// ============================================================================

#[pyfunction]
pub fn health_build_measurement_chart_payload_json(payload_json: &str) -> PyResult<String> {
    let input: Vec<MeasurementRecordInput> = serde_json::from_str(payload_json).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: invalid JSON: {}", e))
    })?;
    let output = build_measurement_chart_payload(&input);
    serde_json::to_string(&output).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: serialize error: {}", e))
    })
}

#[pyfunction]
pub fn health_build_health_attention_labels_json(payload_json: &str) -> PyResult<String> {
    let input: BuildHealthAttentionLabelsInput = serde_json::from_str(payload_json).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: invalid JSON: {}", e))
    })?;
    let output = build_health_attention_labels(&input).map_err(pyo3::exceptions::PyValueError::new_err)?;
    serde_json::to_string(&output).map_err(|e| {
        pyo3::exceptions::PyValueError::new_err(format!("VALIDATION: serialize error: {}", e))
    })
}

// ============================================================================
// 単体テスト (R3-20)
// ============================================================================

#[cfg(test)]
mod r320_tests {
    use super::*;

    #[test]
    fn build_measurement_chart_payload_empty() {
        let input: Vec<MeasurementRecordInput> = vec![];
        let out = build_measurement_chart_payload(&input);
        assert!(out.labels.is_empty());
        assert!(out.height_values.is_empty());
        assert!(out.weight_values.is_empty());
        assert!(out.check_types.is_empty());
    }

    #[test]
    fn build_measurement_chart_payload_with_records() {
        let input = vec![
            MeasurementRecordInput {
                checked_at: Some("2026-01-01".to_string()),
                height_cm: Some(50.0),
                weight_kg: Some(3.0),
                check_type: Some("entrance".to_string()),
            },
            MeasurementRecordInput {
                checked_at: Some("2026-02-01".to_string()),
                height_cm: None,
                weight_kg: Some(4.0),
                check_type: Some("periodic".to_string()),
            },
        ];
        let out = build_measurement_chart_payload(&input);
        assert_eq!(out.labels, vec!["2026-01-01".to_string(), "2026-02-01".to_string()]);
        assert_eq!(out.height_values, vec![Some(50.0), None]);
        assert_eq!(out.weight_values, vec![Some(3.0), Some(4.0)]);
        assert_eq!(out.check_types, vec!["entrance".to_string(), "periodic".to_string()]);
    }

    #[test]
    fn build_health_attention_labels_allergy_profile() {
        let input = BuildHealthAttentionLabelsInput {
            profile: Some(HealthProfileInput {
                has_allergy: Some(true),
                has_epipen: Some(false),
                has_anaphylaxis: Some(false),
                has_febrile_seizure: Some(false),
                has_nursemaids_elbow: Some(false),
                has_medication: Some(false),
                other_management_items: None,
            }),
            allergies: vec![],
            check_records: vec![],
            today: Some("2026-01-01".to_string()),
        };
        let out = build_health_attention_labels(&input).unwrap();
        // 空チェックレコード → 健診要確認も追加される
        assert_eq!(out.labels, vec!["アレルギー".to_string(), "健診要確認".to_string()]);
    }

    #[test]
    fn build_health_attention_labels_expired_allergy() {
        let input = BuildHealthAttentionLabelsInput {
            profile: Some(HealthProfileInput {
                has_allergy: Some(false),
                has_epipen: Some(false),
                has_anaphylaxis: Some(false),
                has_febrile_seizure: Some(false),
                has_nursemaids_elbow: Some(false),
                has_medication: Some(false),
                other_management_items: None,
            }),
            allergies: vec![
                AllergyInput { valid_until: Some("2025-12-31".to_string()) },
            ],
            check_records: vec![],
            today: Some("2026-01-01".to_string()),
        };
        let out = build_health_attention_labels(&input).unwrap();
        assert!(out.labels.contains(&"アレルギー期限切れ".to_string()));
    }

    #[test]
    fn build_health_attention_labels_stale_check() {
        let input = BuildHealthAttentionLabelsInput {
            profile: None,
            allergies: vec![],
            check_records: vec![
                CheckRecordInput {
                    check_type: Some("entrance".to_string()),
                    temperature: None,
                    checked_at: Some("2025-06-01".to_string()),
                    requires_followup: Some(false),
                },
            ],
            today: Some("2026-01-01".to_string()),
        };
        let out = build_health_attention_labels(&input).unwrap();
        assert!(out.labels.contains(&"健診要確認".to_string()));
    }

    #[test]
    fn build_health_attention_labels_fever() {
        let input = BuildHealthAttentionLabelsInput {
            profile: None,
            allergies: vec![],
            check_records: vec![
                CheckRecordInput {
                    check_type: Some("daily".to_string()),
                    temperature: Some(38.0),
                    checked_at: Some("2026-01-01".to_string()),
                    requires_followup: Some(false),
                },
            ],
            today: Some("2026-01-01".to_string()),
        };
        let out = build_health_attention_labels(&input).unwrap();
        assert!(out.labels.iter().any(|l| l.contains("発熱")));
    }

    #[test]
    fn build_health_attention_labels_empty() {
        let input = BuildHealthAttentionLabelsInput {
            profile: None,
            allergies: vec![],
            check_records: vec![],
            today: Some("2026-01-01".to_string()),
        };
        let out = build_health_attention_labels(&input).unwrap();
        // 空チェックレコード → 健診要確認が追加される
        assert_eq!(out.labels, vec!["健診要確認".to_string()]);
    }
}
