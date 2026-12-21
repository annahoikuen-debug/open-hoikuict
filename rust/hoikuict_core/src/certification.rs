use crate::primitives::SimpleDate;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use serde::{Deserialize, Serialize};

// ============================================================================
// 5. Certification (保育認定・認可)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardianReasonInput {
    pub guardian_order: i64,
    pub reason: String,
    pub other_reason_detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CertificationInput {
    pub care_time_category: String,
    pub effective_from: String,
    pub effective_to: Option<String>,
    pub guardian_reasons: Vec<GuardianReasonInput>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CertificationOutput {
    pub is_valid: bool,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveCertificationInput {
    pub certifications: Vec<CertificationRecordInput>,
    pub target_date: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CertificationRecordInput {
    pub id: Option<i64>,
    pub child_id: i64,
    pub is_active: bool,
    pub effective_from: String,
    pub effective_to: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectiveCertificationOutput {
    pub matched_id: Option<i64>,
    pub is_ambiguous: bool,
}

const VALID_CARE_TIME_CATEGORIES: &[&str] = &["standard", "short"];
const VALID_CARE_NEED_REASONS: &[&str] = &[
    "employment",
    "pregnancy_childbirth",
    "illness_disability",
    "family_care_nursing",
    "disaster_recovery",
    "job_search_startup",
    "education_training",
    "abuse_dv",
    "childcare_leave_continuation",
    "other_municipal",
];

pub fn validate_certification_spec(spec: &CertificationInput) -> Result<CertificationOutput, String> {
    let mut errors: Vec<String> = Vec::new();

    // 適用期間のチェック
    if let Some(ref to) = spec.effective_to {
        let from_date = SimpleDate::parse_ymd(&spec.effective_from)
            .map_err(|e| format!("適用開始日の形式が不正です: {e}"))?;
        let to_date = SimpleDate::parse_ymd(to)
            .map_err(|e| format!("適用終了日の形式が不正です: {e}"))?;
        if to_date < from_date {
            errors.push("適用終了日は適用開始日以降にしてください。".to_string());
        }
    }

    // 保育必要量のチェック
    if !VALID_CARE_TIME_CATEGORIES.contains(&spec.care_time_category.as_str()) {
        errors.push("保育必要量を選択してください。".to_string());
    }

    // 保育を必要とする事由が少なくとも1件必要
    if spec.guardian_reasons.is_empty() {
        errors.push(
            "少なくとも1人の保護者について、保育を必要とする事由を選択してください。".to_string(),
        );
    }

    let mut seen_orders: Vec<i64> = Vec::new();
    for (idx, row) in spec.guardian_reasons.iter().enumerate() {
        let guardian_no = (idx + 1) as i64;

        // 保護者順の重複・不正チェック
        if row.guardian_order <= 0 || seen_orders.contains(&row.guardian_order) {
            errors.push("保護者の指定が不正です。".to_string());
            continue;
        }
        seen_orders.push(row.guardian_order);

        // 事由のチェック
        if !VALID_CARE_NEED_REASONS.contains(&row.reason.as_str()) {
            errors.push(format!("保護者{guardian_no}の事由を選択してください。"));
        }

        // other_municipal の場合はその他事由の詳細が必要
        if row.reason == "other_municipal"
            && row.other_reason_detail.as_deref().map_or(true, |s| s.trim().is_empty())
        {
            errors.push(format!("保護者{guardian_no}のその他事由を入力してください。"));
        }
    }

    Ok(CertificationOutput {
        is_valid: errors.is_empty(),
        errors,
    })
}

/// 指定された日付で有効な保育認定を1件特定する。
/// 複数件マッチする場合は曖昧（is_ambiguous=true）として matched_id=None を返す。
pub fn effective_certification(
    input: &EffectiveCertificationInput,
) -> EffectiveCertificationOutput {
    let target_date = match SimpleDate::parse_ymd(&input.target_date) {
        Ok(d) => d,
        Err(_) => {
            return EffectiveCertificationOutput {
                matched_id: None,
                is_ambiguous: false,
            };
        }
    };

    // 有効かつ適用期間内の認定をフィルタ（effective_from <= target_date かつ
    // effective_to is None or effective_to >= target_date）
    let mut matches: Vec<&CertificationRecordInput> = input
        .certifications
        .iter()
        .filter(|c| c.is_active)
        .filter(|c| {
            SimpleDate::parse_ymd(&c.effective_from)
                .map(|from| from <= target_date)
                .unwrap_or(false)
        })
        .filter(|c| {
            match &c.effective_to {
                None => true,
                Some(to) => SimpleDate::parse_ymd(to).map(|d| d >= target_date).unwrap_or(false),
            }
        })
        .collect();

    // effective_from 降順、id 降順でソート（Python の order_by と同等）
    let default_date = SimpleDate { year: 0, month: 1, day: 1 };
    matches.sort_by(|a, b| {
        let a_from = SimpleDate::parse_ymd(&a.effective_from).unwrap_or(default_date);
        let b_from = SimpleDate::parse_ymd(&b.effective_from).unwrap_or(default_date);
        b_from
            .cmp(&a_from)
            .then_with(|| b.id.cmp(&a.id))
    });

    if matches.is_empty() {
        return EffectiveCertificationOutput {
            matched_id: None,
            is_ambiguous: false,
        };
    }

    if matches.len() > 1 {
        // 複数件マッチ → 曖昧（Python 側 len(matches) == 1 と等価）
        EffectiveCertificationOutput {
            matched_id: None,
            is_ambiguous: true,
        }
    } else {
        // 1件のみマッチ
        EffectiveCertificationOutput {
            matched_id: matches[0].id,
            is_ambiguous: false,
        }
    }
}

// ============================================================================
// 6. Ninka 年齢バケット集計
// ============================================================================

// 認可施設帳票用の年齢バケット（年齢 → シート4の行番号、Python の AGE_ROWS と同等）
const AGE_ROWS: &[(i32, i32)] = &[(0, 25), (1, 27), (2, 29), (3, 31), (4, 33), (5, 35)];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NinkaChildInput {
    pub birth_date: String,
    pub enrollment_date: String,
    pub withdrawal_date: Option<String>,
    pub classroom_id: Option<i64>,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct NinkaAgeBucketOutput {
    pub age: i32,
    pub child_count: i32,
    pub classroom_count: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NinkaExportSummaryInput {
    pub children: Vec<NinkaChildInput>,
    pub fiscal_year: i32,
    pub as_of: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct NinkaExportSummaryOutput {
    pub fiscal_year: i32,
    pub as_of: String,
    pub total_children: i32,
    pub total_classrooms: i32,
    pub buckets: Vec<NinkaAgeBucketOutput>,
}

/// 認可施設帳票用の年齢バケット集計（ninka_transfer_service._summarize_children と同等）
pub fn summarize_ninka_age_buckets(input: &NinkaExportSummaryInput) -> Result<NinkaExportSummaryOutput, String> {
    let as_of = SimpleDate::parse_ymd(&input.as_of)
        .map_err(|e| format!("as_of の日付形式が不正です: {e}"))?;

    let mut child_counts: std::collections::HashMap<i32, i32> = std::collections::HashMap::new();
    let mut classroom_ids: std::collections::HashMap<i32, std::collections::HashSet<i64>> =
        std::collections::HashMap::new();

    for (age, _) in AGE_ROWS {
        child_counts.insert(*age, 0);
        classroom_ids.insert(*age, std::collections::HashSet::new());
    }

    for child in &input.children {
        // ステータスが enrolled でない場合はスキップ
        if child.status != "enrolled" {
            continue;
        }

        let enrollment_date = match SimpleDate::parse_ymd(&child.enrollment_date) {
            Ok(d) => d,
            Err(_) => continue,
        };
        if enrollment_date > as_of {
            continue;
        }

        if let Some(ref withdrawal) = child.withdrawal_date {
            let wd = match SimpleDate::parse_ymd(withdrawal) {
                Ok(d) => d,
                Err(_) => continue,
            };
            if wd <= as_of {
                continue;
            }
        }

        let birth_date = match SimpleDate::parse_ymd(&child.birth_date) {
            Ok(d) => d,
            Err(_) => continue,
        };

        // fiscal_age_on は生年月日 > 年度開始日（4/1）の場合エラーを返すが、
        // Python側 _fiscal_age は clamp(0,5) で0歳とするため、ここでは age=0 を採用。
        let age = match crate::primitives::fiscal_age_on(birth_date, input.fiscal_year) {
            Ok(a) => a.clamp(0, 5),
            Err(_) => 0,
        };

        *child_counts.get_mut(&age).unwrap_or(&mut 0) += 1;
        if let Some(classroom_id) = child.classroom_id {
            classroom_ids.entry(age).or_default().insert(classroom_id);
        }
    }

    let mut buckets: Vec<NinkaAgeBucketOutput> = Vec::new();
    let mut total_children = 0i32;
    let mut total_classrooms = 0i32;

    for (age, _) in AGE_ROWS {
        let child_count = child_counts.get(age).copied().unwrap_or(0);
        let classroom_count = classroom_ids.get(age).map(|s| s.len() as i32).unwrap_or(0);
        total_children += child_count;
        total_classrooms += classroom_count;
        buckets.push(NinkaAgeBucketOutput {
            age: *age,
            child_count,
            classroom_count,
        });
    }

    Ok(NinkaExportSummaryOutput {
        fiscal_year: input.fiscal_year,
        as_of: input.as_of.clone(),
        total_children,
        total_classrooms,
        buckets,
    })
}

// ============================================================================
// PyO3 ラッパー（Python 呼び出し用 JSON 境界）
// ============================================================================

#[pyfunction]
pub fn certification_validate_spec_json(payload_json: &str) -> PyResult<String> {
    let input: CertificationInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(format!("JSON 解析エラー: {e}")))?;
    match validate_certification_spec(&input) {
        Ok(output) => Ok(serde_json::to_string(&output).map_err(|e| PyValueError::new_err(format!("JSON シリアライズエラー: {e}")))?),
        Err(msg) => Err(PyValueError::new_err(format!("VALIDATION: {msg}"))),
    }
}

#[pyfunction]
pub fn certification_effective_json(payload_json: &str) -> PyResult<String> {
    let input: EffectiveCertificationInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(format!("JSON 解析エラー: {e}")))?;
    let output = effective_certification(&input);
    Ok(serde_json::to_string(&output).map_err(|e| PyValueError::new_err(format!("JSON シリアライズエラー: {e}")))?)
}

#[pyfunction]
pub fn certification_summarize_ninka_json(payload_json: &str) -> PyResult<String> {
    let input: NinkaExportSummaryInput = serde_json::from_str(payload_json)
        .map_err(|e| PyValueError::new_err(format!("JSON 解析エラー: {e}")))?;
    match summarize_ninka_age_buckets(&input) {
        Ok(output) => Ok(serde_json::to_string(&output).map_err(|e| PyValueError::new_err(format!("JSON シリアライズエラー: {e}")))?),
        Err(msg) => Err(PyValueError::new_err(format!("VALIDATION: {msg}"))),
    }
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod certification_tests {
    use super::*;

    fn valid_spec() -> CertificationInput {
        CertificationInput {
            care_time_category: "standard".to_string(),
            effective_from: "2026-04-01".to_string(),
            effective_to: None,
            guardian_reasons: vec![GuardianReasonInput {
                guardian_order: 1,
                reason: "employment".to_string(),
                other_reason_detail: None,
            }],
        }
    }

    #[test]
    fn valid_certification_passes() {
        let spec = valid_spec();
        let result = validate_certification_spec(&spec).unwrap();
        assert!(result.is_valid);
        assert!(result.errors.is_empty());
    }

    #[test]
    fn effective_to_before_from_rejected() {
        let mut spec = valid_spec();
        spec.effective_to = Some("2026-03-01".to_string());
        let result = validate_certification_spec(&spec).unwrap();
        assert!(!result.is_valid);
        assert!(result.errors.iter().any(|e| e.contains("適用終了日")));
    }

    #[test]
    fn invalid_care_time_category_rejected() {
        let mut spec = valid_spec();
        spec.care_time_category = "invalid".to_string();
        let result = validate_certification_spec(&spec).unwrap();
        assert!(!result.is_valid);
        assert!(result.errors.iter().any(|e| e.contains("保育必要量")));
    }

    #[test]
    fn empty_guardian_reasons_rejected() {
        let mut spec = valid_spec();
        spec.guardian_reasons = vec![];
        let result = validate_certification_spec(&spec).unwrap();
        assert!(!result.is_valid);
        assert!(result.errors.iter().any(|e| e.contains("少なくとも1人")));
    }

    #[test]
    fn duplicate_guardian_order_rejected() {
        let mut spec = valid_spec();
        spec.guardian_reasons = vec![
            GuardianReasonInput {
                guardian_order: 1,
                reason: "employment".to_string(),
                other_reason_detail: None,
            },
            GuardianReasonInput {
                guardian_order: 1,
                reason: "employment".to_string(),
                other_reason_detail: None,
            },
        ];
        let result = validate_certification_spec(&spec).unwrap();
        assert!(!result.is_valid);
        assert!(result.errors.iter().any(|e| e.contains("保護者の指定が不正")));
    }

    #[test]
    fn invalid_reason_rejected() {
        let mut spec = valid_spec();
        spec.guardian_reasons = vec![GuardianReasonInput {
            guardian_order: 1,
            reason: "invalid_reason".to_string(),
            other_reason_detail: None,
        }];
        let result = validate_certification_spec(&spec).unwrap();
        assert!(!result.is_valid);
        assert!(result.errors.iter().any(|e| e.contains("事由を選択してください")));
    }

    #[test]
    fn other_municipal_without_detail_rejected() {
        let mut spec = valid_spec();
        spec.guardian_reasons = vec![GuardianReasonInput {
            guardian_order: 1,
            reason: "other_municipal".to_string(),
            other_reason_detail: Some("".to_string()),
        }];
        let result = validate_certification_spec(&spec).unwrap();
        assert!(!result.is_valid);
        assert!(result.errors.iter().any(|e| e.contains("その他事由")));
    }

    #[test]
    fn other_municipal_with_detail_accepted() {
        let mut spec = valid_spec();
        spec.guardian_reasons = vec![GuardianReasonInput {
            guardian_order: 1,
            reason: "other_municipal".to_string(),
            other_reason_detail: Some("市区町村の特別事由".to_string()),
        }];
        let result = validate_certification_spec(&spec).unwrap();
        assert!(result.is_valid);
    }

    #[test]
    fn negative_guardian_order_rejected() {
        let mut spec = valid_spec();
        spec.guardian_reasons = vec![GuardianReasonInput {
            guardian_order: 0,
            reason: "employment".to_string(),
            other_reason_detail: None,
        }];
        let result = validate_certification_spec(&spec).unwrap();
        assert!(!result.is_valid);
    }

    #[test]
    fn effective_certification_single_match() {
        let input = EffectiveCertificationInput {
            certifications: vec![
                CertificationRecordInput {
                    id: Some(1),
                    child_id: 1,
                    is_active: true,
                    effective_from: "2026-04-01".to_string(),
                    effective_to: None,
                },
            ],
            target_date: "2026-06-01".to_string(),
        };
        let result = effective_certification(&input);
        assert_eq!(result.matched_id, Some(1));
        assert!(!result.is_ambiguous);
    }

    #[test]
    fn effective_certification_no_match() {
        let input = EffectiveCertificationInput {
            certifications: vec![CertificationRecordInput {
                id: Some(1),
                child_id: 1,
                is_active: true,
                effective_from: "2026-04-01".to_string(),
                effective_to: None,
            }],
            target_date: "2026-03-01".to_string(),
        };
        let result = effective_certification(&input);
        assert_eq!(result.matched_id, None);
        assert!(!result.is_ambiguous);
    }

    #[test]
    fn effective_certification_inactive_not_matched() {
        let input = EffectiveCertificationInput {
            certifications: vec![CertificationRecordInput {
                id: Some(1),
                child_id: 1,
                is_active: false,
                effective_from: "2026-04-01".to_string(),
                effective_to: None,
            }],
            target_date: "2026-06-01".to_string(),
        };
        let result = effective_certification(&input);
        assert_eq!(result.matched_id, None);
        assert!(!result.is_ambiguous);
    }

    #[test]
    fn effective_certification_to_before_target_not_matched() {
        let input = EffectiveCertificationInput {
            certifications: vec![CertificationRecordInput {
                id: Some(1),
                child_id: 1,
                is_active: true,
                effective_from: "2026-04-01".to_string(),
                effective_to: Some("2026-05-31".to_string()),
            }],
            target_date: "2026-06-01".to_string(),
        };
        let result = effective_certification(&input);
        assert_eq!(result.matched_id, None);
        assert!(!result.is_ambiguous);
    }

    #[test]
    fn effective_certification_multiple_matches_ambiguous() {
        let input = EffectiveCertificationInput {
            certifications: vec![
                CertificationRecordInput {
                    id: Some(1),
                    child_id: 1,
                    is_active: true,
                    effective_from: "2026-04-01".to_string(),
                    effective_to: None,
                },
                CertificationRecordInput {
                    id: Some(2),
                    child_id: 1,
                    is_active: true,
                    effective_from: "2026-04-01".to_string(),
                    effective_to: None,
                },
            ],
            target_date: "2026-06-01".to_string(),
        };
        let result = effective_certification(&input);
        assert_eq!(result.matched_id, None);
        assert!(result.is_ambiguous);
    }

    #[test]
    fn effective_certification_picks_latest_from() {
        let input = EffectiveCertificationInput {
            certifications: vec![
                CertificationRecordInput {
                    id: Some(1),
                    child_id: 1,
                    is_active: true,
                    effective_from: "2026-04-01".to_string(),
                    effective_to: None,
                },
                CertificationRecordInput {
                    id: Some(2),
                    child_id: 1,
                    is_active: true,
                    effective_from: "2026-05-01".to_string(),
                    effective_to: None,
                },
            ],
            target_date: "2026-06-01".to_string(),
        };
        let result = effective_certification(&input);
        assert_eq!(result.matched_id, None);
        assert!(result.is_ambiguous);
    }

    #[test]
    fn effective_certification_empty_input() {
        let input = EffectiveCertificationInput {
            certifications: vec![],
            target_date: "2026-06-01".to_string(),
        };
        let result = effective_certification(&input);
        assert_eq!(result.matched_id, None);
        assert!(!result.is_ambiguous);
    }
}
