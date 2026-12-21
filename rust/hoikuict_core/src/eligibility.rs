use crate::primitives::SimpleDate;
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use serde::{Deserialize, Serialize};

// ============================================================================
// 登園可否判定（発熱）の Rust 集約
// Phase R3: R3-07 _fever_free_days / judge_fever
// ============================================================================

/// 解熱日からの経過日数（解熱日を0日とする）
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct FeverFreeDaysInput {
    pub fever_free_since: String,
    pub target_date: String,
}

#[derive(Serialize)]
pub struct FeverFreeDaysOutput {
    pub days: i64,
}

/// 体温と解熱経過から登園可否の参考判定
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct JudgeFeverInput {
    pub target_date: String,
    pub temperature_c: Option<f64>,
    pub fever_free_since: Option<String>,
    pub return_days: Option<i32>,
    pub caution_c: Option<f64>,
    pub review_c: Option<f64>,
}

#[derive(Serialize)]
pub struct JudgeFeverOutput {
    pub allowed: bool,
    pub level: String, // "ok" / "caution" / "review"
    pub messages: Vec<String>,
}

/// 解熱日からの経過日数を計算（解熱日を0日とする）
pub fn fever_free_days(input: &FeverFreeDaysInput) -> Result<FeverFreeDaysOutput, String> {
    let since = SimpleDate::parse_ymd(&input.fever_free_since)?;
    let target = SimpleDate::parse_ymd(&input.target_date)?;
    let days = target.to_ordinal_days() - since.to_ordinal_days();
    Ok(FeverFreeDaysOutput { days })
}

/// 体温と解熱経過から登園可否の参考判定を返す
pub fn judge_fever(input: &JudgeFeverInput) -> Result<JudgeFeverOutput, String> {
    let mut messages: Vec<String> = Vec::new();

    let return_days = input.return_days.unwrap_or(2);
    let caution_c = input.caution_c.unwrap_or(37.5);
    let review_c = input.review_c.unwrap_or(38.0);

    // 当日の体温が高ければ当日の判定を優先
    if let Some(temp) = input.temperature_c {
        if temp >= review_c {
            messages.push(format!(
                "体温 {:.1}°C。当日は登園を控え、自宅で様子を見ることを推奨します。",
                temp
            ));
            return Ok(JudgeFeverOutput {
                allowed: false,
                level: "review".to_string(),
                messages,
            });
        }
        if temp >= caution_c {
            messages.push(format!(
                "体温 {:.1}°C。微熱のため様子観察が必要です。園と相談してください。",
                temp
            ));
            return Ok(JudgeFeverOutput {
                allowed: false,
                level: "caution".to_string(),
                messages,
            });
        }
    }

    let fever_free_since = match &input.fever_free_since {
        Some(s) => s,
        None => {
            return Ok(JudgeFeverOutput {
                allowed: true,
                level: "ok".to_string(),
                messages,
            })
        }
    };

    let since = SimpleDate::parse_ymd(fever_free_since)?;
    let target = SimpleDate::parse_ymd(&input.target_date)?;
    let days = target.to_ordinal_days() - since.to_ordinal_days();

    if days < 0 {
        messages.push("解熱日の指定が未来です。日付を確認してください。".to_string());
        return Ok(JudgeFeverOutput {
            allowed: true,
            level: "caution".to_string(),
            messages,
        });
    }

    if days < return_days as i64 {
        messages.push(format!(
            "解熱から{}日経過。登園目安は解熱後{}日です。",
            days, return_days
        ));
        return Ok(JudgeFeverOutput {
            allowed: false,
            level: "review".to_string(),
            messages,
        });
    }

    messages.push(format!(
        "解熱から{}日経過。登園目安を満たしています。",
        days
    ));
    Ok(JudgeFeverOutput {
        allowed: true,
        level: "ok".to_string(),
        messages,
    })
}

// ============================================================================
// 単体テスト
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_ffd_input() -> FeverFreeDaysInput {
        FeverFreeDaysInput {
            fever_free_since: "2025-04-01".to_string(),
            target_date: "2025-04-03".to_string(),
        }
    }

    #[test]
    fn fever_free_days_same_day() {
        let input = FeverFreeDaysInput {
            fever_free_since: "2025-04-01".to_string(),
            target_date: "2025-04-01".to_string(),
        };
        let output = fever_free_days(&input).unwrap();
        assert_eq!(output.days, 0);
    }

    #[test]
    fn fever_free_days_two_days_later() {
        let input = FeverFreeDaysInput {
            fever_free_since: "2025-04-01".to_string(),
            target_date: "2025-04-03".to_string(),
        };
        let output = fever_free_days(&input).unwrap();
        assert_eq!(output.days, 2);
    }

    #[test]
    fn fever_free_days_invalid_date() {
        let input = FeverFreeDaysInput {
            fever_free_since: "not-a-date".to_string(),
            target_date: "2025-04-03".to_string(),
        };
        let result = fever_free_days(&input);
        assert!(result.is_err());
    }

    fn valid_judge_input() -> JudgeFeverInput {
        JudgeFeverInput {
            target_date: "2025-04-05".to_string(),
            temperature_c: None,
            fever_free_since: Some("2025-04-01".to_string()),
            return_days: Some(2),
            caution_c: Some(37.5),
            review_c: Some(38.0),
        }
    }

    #[test]
    fn judge_fever_high_temp_review() {
        let mut input = valid_judge_input();
        input.temperature_c = Some(38.5);
        let output = judge_fever(&input).unwrap();
        assert!(!output.allowed);
        assert_eq!(output.level, "review");
        assert_eq!(output.messages.len(), 1);
    }

    #[test]
    fn judge_fever_caution_temp() {
        let mut input = valid_judge_input();
        input.temperature_c = Some(37.6);
        let output = judge_fever(&input).unwrap();
        assert!(!output.allowed);
        assert_eq!(output.level, "caution");
    }

    #[test]
    fn judge_fever_no_temp_no_fever_free() {
        let mut input = valid_judge_input();
        input.temperature_c = None;
        input.fever_free_since = None;
        let output = judge_fever(&input).unwrap();
        assert!(output.allowed);
        assert_eq!(output.level, "ok");
        assert!(output.messages.is_empty());
    }

    #[test]
    fn judge_fever_not_enough_days() {
        let mut input = valid_judge_input();
        input.target_date = "2025-04-02".to_string(); // 解熱後1日
        input.fever_free_since = Some("2025-04-01".to_string());
        let output = judge_fever(&input).unwrap();
        assert!(!output.allowed);
        assert_eq!(output.level, "review");
    }

    #[test]
    fn judge_fever_enough_days_ok() {
        let mut input = valid_judge_input();
        input.target_date = "2025-04-03".to_string(); // 解熱後2日
        input.fever_free_since = Some("2025-04-01".to_string());
        let output = judge_fever(&input).unwrap();
        assert!(output.allowed);
        assert_eq!(output.level, "ok");
    }

    #[test]
    fn judge_fever_future_fever_free_date() {
        let mut input = valid_judge_input();
        input.target_date = "2025-03-31".to_string();
        input.fever_free_since = Some("2025-04-01".to_string());
        let output = judge_fever(&input).unwrap();
        assert!(output.allowed);
        assert_eq!(output.level, "caution");
    }

    #[test]
    fn judge_fever_invalid_date() {
        let mut input = valid_judge_input();
        input.target_date = "not-a-date".to_string();
        let result = judge_fever(&input);
        assert!(result.is_err());
    }
}

// ============================================================================
// 感染症出席停止基準判定
// Phase R3: R3-08 judge_infection
// ============================================================================

#[derive(Debug, Clone)]
struct InfectionPolicy {
    wait_days: i32,
    after_fever: bool,
    label: &'static str,
}

/// 主な感染症の出席停止期間の目安（診断名キーワード → 基準）
const INFECTION_POLICIES: &[(&str, InfectionPolicy)] = &[
    (
        "インフルエンザ",
        InfectionPolicy {
            wait_days: 0,
            after_fever: true,
            label: "解熱後5日（解熱2日とする園あり）",
        },
    ),
    (
        "新型コロナ",
        InfectionPolicy {
            wait_days: 0,
            after_fever: true,
            label: "解熱後1日以上（症状により調整）",
        },
    ),
    (
        "はしか",
        InfectionPolicy {
            wait_days: 3,
            after_fever: true,
            label: "解熱後3日",
        },
    ),
    (
        "風疹",
        InfectionPolicy {
            wait_days: 0,
            after_fever: true,
            label: "発疹消失後",
        },
    ),
    (
        "水痘",
        InfectionPolicy {
            wait_days: 0,
            after_fever: false,
            label: "発疹全部が痂皮化",
        },
    ),
    (
        "おたふく",
        InfectionPolicy {
            wait_days: 0,
            after_fever: false,
            label: "耳下腺腫脹消失後5日",
        },
    ),
    (
        "溶連菌",
        InfectionPolicy {
            wait_days: 1,
            after_fever: true,
            label: "治療開始後24〜48時間経過",
        },
    ),
    (
        "咽頭結膜熱",
        InfectionPolicy {
            wait_days: 2,
            after_fever: true,
            label: "主要症状消退後2日",
        },
    ),
    (
        "流行性角結膜炎",
        InfectionPolicy {
            wait_days: 2,
            after_fever: false,
            label: "眼科医の登園許可",
        },
    ),
];

/// 感染症診断名から出席停止期間の目安を判定
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct JudgeInfectionInput {
    pub diagnosis: Option<String>,
    pub onset_date: Option<String>,
    pub fever_free_since: Option<String>,
    pub target_date: String,
}

#[derive(Serialize)]
pub struct JudgeInfectionOutput {
    pub allowed: bool,
    pub level: String, // "ok" / "caution" / "blocked"
    pub messages: Vec<String>,
}

pub fn judge_infection(input: &JudgeInfectionInput) -> Result<JudgeInfectionOutput, String> {
    let mut messages: Vec<String> = Vec::new();

    let diagnosis = match &input.diagnosis {
        Some(d) if !d.is_empty() => d,
        _ => {
            return Ok(JudgeInfectionOutput {
                allowed: true,
                level: "ok".to_string(),
                messages,
            })
        }
    };

    let policy = INFECTION_POLICIES
        .iter()
        .find(|(keyword, _)| diagnosis.contains(*keyword));

    let Some((matched_name, policy)) = policy else {
        messages.push(format!(
            "「{}」は既知の出席停止基準に未登録です。園の判断を優先してください。",
            diagnosis
        ));
        return Ok(JudgeInfectionOutput {
            allowed: true,
            level: "caution".to_string(),
            messages,
        });
    };

    let label = policy.label;
    let after_fever = policy.after_fever;

    if after_fever {
        if let Some(fever_free_since) = &input.fever_free_since {
            let since = SimpleDate::parse_ymd(fever_free_since)?;
            let target = SimpleDate::parse_ymd(&input.target_date)?;
            let days = target.to_ordinal_days() - since.to_ordinal_days();
            let required = policy.wait_days as i64;

            if days < required {
                messages.push(format!(
                    "{matched_name}: 解熱後{days}日（基準は{label}）。出席停止が推奨されます。"
                ));
                return Ok(JudgeInfectionOutput {
                    allowed: false,
                    level: "blocked".to_string(),
                    messages,
                });
            }
            messages.push(format!("{matched_name}: 基準（{label}）を満たしています。"));
            return Ok(JudgeInfectionOutput {
                allowed: true,
                level: "ok".to_string(),
                messages,
            });
        }
    }

    if let Some(onset_date) = &input.onset_date {
        let onset = SimpleDate::parse_ymd(onset_date)?;
        let target = SimpleDate::parse_ymd(&input.target_date)?;
        let elapsed = target.to_ordinal_days() - onset.to_ordinal_days();
        let required = policy.wait_days as i64;

        if required > 0 && elapsed < required {
            messages.push(format!(
                "{matched_name}: 発症から{elapsed}日（基準は{label}）。出席停止が推奨されます。"
            ));
            return Ok(JudgeInfectionOutput {
                allowed: false,
                level: "blocked".to_string(),
                messages,
            });
        }
        messages.push(format!("{matched_name}: 基準（{label}）を確認してください。"));
        return Ok(JudgeInfectionOutput {
            allowed: true,
            level: "caution".to_string(),
            messages,
        });
    }

    messages.push(format!(
        "{matched_name}: 基準（{label}）を満たしているか職員が確認してください。"
    ));
    Ok(JudgeInfectionOutput {
        allowed: true,
        level: "caution".to_string(),
        messages,
    })
}

/// 体温・解熱経過・感染症基準を統合した登園可否の参考判定
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct JudgeAttendanceInput {
    pub target_date: String,
    pub temperature_c: Option<f64>,
    pub fever_free_since: Option<String>,
    pub diagnosis: Option<String>,
    pub onset_date: Option<String>,
    pub return_days: Option<i32>,
    pub caution_c: Option<f64>,
    pub review_c: Option<f64>,
}

#[derive(Serialize)]
pub struct JudgeAttendanceOutput {
    pub allowed: bool,
    pub level: String, // "ok" / "caution" / "review" / "blocked"
    pub messages: Vec<String>,
}

fn level_rank(level: &str) -> u32 {
    match level {
        "ok" => 0,
        "caution" => 1,
        "review" => 2,
        "blocked" => 3,
        _ => 4,
    }
}

pub fn judge_attendance(input: &JudgeAttendanceInput) -> Result<JudgeAttendanceOutput, String> {
    let fever_input = JudgeFeverInput {
        target_date: input.target_date.clone(),
        temperature_c: input.temperature_c,
        fever_free_since: input.fever_free_since.clone(),
        return_days: input.return_days,
        caution_c: input.caution_c,
        review_c: input.review_c,
    };
    let fever_result = judge_fever(&fever_input)?;

    let infection_input = JudgeInfectionInput {
        diagnosis: input.diagnosis.clone(),
        onset_date: input.onset_date.clone(),
        fever_free_since: input.fever_free_since.clone(),
        target_date: input.target_date.clone(),
    };
    let infection_result = judge_infection(&infection_input)?;

    let combined_level = if level_rank(&fever_result.level) >= level_rank(&infection_result.level) {
        fever_result.level.clone()
    } else {
        infection_result.level.clone()
    };

    let combined_allowed = fever_result.allowed && infection_result.allowed;

    let mut messages = fever_result.messages;
    messages.extend(infection_result.messages);

    Ok(JudgeAttendanceOutput {
        allowed: combined_allowed,
        level: combined_level,
        messages,
    })
}

// ============================================================================
// PyO3 公開ラッパー（JSON 境界）
// Phase R3: R3-10
// ============================================================================

#[pyfunction]
pub fn eligibility_judge_fever_json(payload_json: &str) -> PyResult<String> {
    let input: JudgeFeverInput = serde_json::from_str(payload_json).map_err(|e| {
        PyValueError::new_err(format!("invalid JSON input: {}", e))
    })?;
    let output = judge_fever(&input).map_err(|e| PyValueError::new_err(e))?;
    serde_json::to_string(&output).map_err(|e| PyValueError::new_err(format!("serialization error: {}", e)))
}

#[pyfunction]
pub fn eligibility_judge_infection_json(payload_json: &str) -> PyResult<String> {
    let input: JudgeInfectionInput = serde_json::from_str(payload_json).map_err(|e| {
        PyValueError::new_err(format!("invalid JSON input: {}", e))
    })?;
    let output = judge_infection(&input).map_err(|e| PyValueError::new_err(e))?;
    serde_json::to_string(&output).map_err(|e| PyValueError::new_err(format!("serialization error: {}", e)))
}

#[pyfunction]
pub fn eligibility_judge_attendance_json(payload_json: &str) -> PyResult<String> {
    let input: JudgeAttendanceInput = serde_json::from_str(payload_json).map_err(|e| {
        PyValueError::new_err(format!("invalid JSON input: {}", e))
    })?;
    let output = judge_attendance(&input).map_err(|e| PyValueError::new_err(e))?;
    serde_json::to_string(&output).map_err(|e| PyValueError::new_err(format!("serialization error: {}", e)))
}

#[cfg(test)]
mod infection_tests {
    use super::*;

    fn valid_infection_input() -> JudgeInfectionInput {
        JudgeInfectionInput {
            diagnosis: Some("インフルエンザ".to_string()),
            onset_date: Some("2025-04-01".to_string()),
            fever_free_since: Some("2025-04-05".to_string()),
            target_date: "2025-04-10".to_string(),
        }
    }

    #[test]
    fn judge_infection_no_diagnosis_ok() {
        let input = JudgeInfectionInput {
            diagnosis: None,
            onset_date: None,
            fever_free_since: None,
            target_date: "2025-04-10".to_string(),
        };
        let output = judge_infection(&input).unwrap();
        assert!(output.allowed);
        assert_eq!(output.level, "ok");
    }

    #[test]
    fn judge_infection_unknown_diagnosis_caution() {
        let input = JudgeInfectionInput {
            diagnosis: Some("未知の病気".to_string()),
            onset_date: None,
            fever_free_since: None,
            target_date: "2025-04-10".to_string(),
        };
        let output = judge_infection(&input).unwrap();
        assert!(output.allowed);
        assert_eq!(output.level, "caution");
    }

    #[test]
    fn judge_infection_blocked_before_fever_free() {
        // 溶連菌: wait_days=1, after_fever=true → 解熱後0日では blocked
        let mut input = valid_infection_input();
        input.diagnosis = Some("溶連菌".to_string());
        input.target_date = "2025-04-04".to_string(); // 解熱後0日（wait_days=1 なので不十分）
        input.fever_free_since = Some("2025-04-04".to_string());
        let output = judge_infection(&input).unwrap();
        assert!(!output.allowed);
        assert_eq!(output.level, "blocked");
    }

    #[test]
    fn judge_infection_ok_after_fever_free() {
        let input = valid_infection_input();
        let output = judge_infection(&input).unwrap();
        assert!(output.allowed);
        assert_eq!(output.level, "ok");
    }

    #[test]
    fn judge_infection_onset_based_blocked() {
        let mut input = valid_infection_input();
        input.diagnosis = Some("溶連菌".to_string());
        input.fever_free_since = None;
        input.target_date = "2025-04-01".to_string(); // 発症後0日（wait_days=1 なので不十分）
        input.onset_date = Some("2025-04-01".to_string());
        let output = judge_infection(&input).unwrap();
        assert!(!output.allowed);
        assert_eq!(output.level, "blocked");
    }

    #[test]
    fn judge_infection_onset_based_ok() {
        let mut input = valid_infection_input();
        input.diagnosis = Some("溶連菌".to_string());
        input.fever_free_since = None;
        input.target_date = "2025-04-02".to_string(); // 発症後1日（wait_days=1 で十分）
        input.onset_date = Some("2025-04-01".to_string());
        let output = judge_infection(&input).unwrap();
        assert!(output.allowed);
        assert_eq!(output.level, "caution");
    }

    #[test]
    fn judge_infection_invalid_date() {
        let mut input = valid_infection_input();
        input.target_date = "not-a-date".to_string();
        let result = judge_infection(&input);
        assert!(result.is_err());
    }
}

#[cfg(test)]
mod judge_attendance_tests {
    use super::*;

    fn valid_attendance_input() -> JudgeAttendanceInput {
        JudgeAttendanceInput {
            target_date: "2025-04-10".to_string(),
            temperature_c: None,
            fever_free_since: Some("2025-04-01".to_string()),
            diagnosis: None,
            onset_date: None,
            return_days: Some(2),
            caution_c: Some(37.5),
            review_c: Some(38.0),
        }
    }

    #[test]
    fn judge_attendance_all_ok() {
        let input = valid_attendance_input();
        let output = judge_attendance(&input).unwrap();
        assert!(output.allowed);
        assert_eq!(output.level, "ok");
    }

    #[test]
    fn judge_attendance_fever_review_dominates() {
        let mut input = valid_attendance_input();
        input.temperature_c = Some(38.5); // review
        input.diagnosis = Some("溶連菌".to_string()); // caution
        let output = judge_attendance(&input).unwrap();
        assert!(!output.allowed);
        assert_eq!(output.level, "review");
    }

    #[test]
    fn judge_attendance_infection_blocked_dominates() {
        let mut input = valid_attendance_input();
        input.temperature_c = None;
        input.diagnosis = Some("溶連菌".to_string());
        input.fever_free_since = None;
        input.target_date = "2025-04-01".to_string();
        input.onset_date = Some("2025-04-01".to_string());
        let output = judge_attendance(&input).unwrap();
        assert!(!output.allowed);
        assert_eq!(output.level, "blocked");
    }

    #[test]
    fn judge_attendance_combined_messages() {
        let mut input = valid_attendance_input();
        input.temperature_c = Some(37.6); // caution
        input.diagnosis = Some("未知の病気".to_string()); // caution
        let output = judge_attendance(&input).unwrap();
        assert!(!output.allowed);
        assert_eq!(output.level, "caution");
        assert!(output.messages.len() >= 2);
    }

    #[test]
    fn judge_attendance_invalid_date() {
        let mut input = valid_attendance_input();
        input.target_date = "not-a-date".to_string();
        let result = judge_attendance(&input);
        assert!(result.is_err());
    }
}
