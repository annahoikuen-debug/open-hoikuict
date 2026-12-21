//! シフト総合スコア（Timefold 思想の HardMediumSoftScore）の Rust 集約。
//!
//! Python 側 `shiftai/score.py` の `compute_shift_score`（L31）を集約する
//! （Phase R4: R4-11）。100 点満点の UI 表示は Python 側 `ShiftScore` →
//! 表示層の変換に任せ、Rust は hard/medium/soft の減点と制約別内訳
//! （ConstraintMatch 相当）を返す。
//!
//! Python との定数対応（`ObjectiveWeights` 既定値）:
//! - `shortfall_penalty = 1000.0`
//! - `overstaff_penalty = 1.0`
//! - `preference_miss_penalty = 5.0`
//! - `break_conflict_penalty = 50.0`
//! - `break_deficit_penalty = 6000.0`
//! - `split_duty_penalty = 3000.0`

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// 制約メタ情報（Python `CONSTRAINT_METADATA` と同一の重み・階層）。
fn constraint_meta(
    code: &str,
    weights: &ObjectiveWeightsInput,
) -> Option<(String, String, f64)> {
    let meta: (&str, &str, f64) = match code {
        // 1. HARD (法令・基準・労基法・配置基準: 絶対遵守)
        "SHORTFALL_STAFF" => ("必要人員配置基準", "HARD", weights.shortfall_penalty),
        "SHORTFALL_QUALIFIED" => ("保育士比率配置基準", "HARD", weights.shortfall_penalty * 1.2),
        "BREAK_INSUFFICIENT" => ("法定休憩時間確保", "HARD", weights.break_deficit_penalty),
        "SPLIT_SHIFT" => ("1日勤務の3分割禁止", "HARD", weights.split_duty_penalty),
        "DAILY_HOURS_EXCEEDED" => ("1日法定/契約労働時間上限", "HARD", 2000.0),
        "CONSECUTIVE_DAYS" => ("連続勤務日数上限", "HARD", 1500.0),
        "REST_HOURS_SHORT" => ("勤務間インターバル不足", "HARD", 1500.0),
        "MAIN_OPENING_COVERAGE" => ("11時間開所常時2名基準", "HARD", 3000.0),
        // 2. MEDIUM (財務・事業運営・余剰・契約枠)
        "OVERSTAFF" => ("余剰配置抑制", "MEDIUM", weights.overstaff_penalty),
        "HOLIDAY_TARGET_DIFF" => ("月間公休目標の乖離", "MEDIUM", 15.0),
        "WEEKLY_HOURS_EXCEEDED" => ("週40時間超過", "MEDIUM", 50.0),
        "OVERCONSTRAINED_SHORTFALL" => ("外部応援・欠員枠", "MEDIUM", 10000.0),
        // 3. SOFT (従業員満足度・希望・公平性・QoL)
        "WORK_ON_UNAVAILABLE" => ("希望休の尊重", "SOFT", weights.preference_miss_penalty * 10.0),
        "BREAK_FRAGMENTED" => ("休憩の分割防止", "SOFT", weights.break_conflict_penalty),
        "BREAK_OVERLAP" => ("同時休憩集中の防止", "SOFT", 10.0),
        "AVOID_EARLY_CONFLICT" => ("早番回避希望の尊重", "SOFT", 20.0),
        "AVOID_LATE_CONFLICT" => ("遅番回避希望の尊重", "SOFT", 20.0),
        "FAIRNESS_SPREAD" => ("早番・遅番・土曜出勤の平準化", "SOFT", 10.0),
        _ => return None,
    };
    Some((meta.0.to_string(), meta.1.to_string(), meta.2))
}

/// 違反 1 件（gap_analysis.ViolationOutput と同じ契約）。
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct ViolationInput {
    pub severity: String,
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub day: Option<String>,
    #[serde(default)]
    pub slot_label: Option<String>,
    #[serde(default)]
    pub staff_id: Option<String>,
    #[serde(default)]
    pub detail: serde_json::Value,
}

/// 目的関数の重み（Python `ObjectiveWeights` のうち score.py が使う部分）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct ObjectiveWeightsInput {
    #[serde(default = "default_shortfall")]
    pub shortfall_penalty: f64,
    #[serde(default = "default_overstaff")]
    pub overstaff_penalty: f64,
    #[serde(default = "default_pref_miss")]
    pub preference_miss_penalty: f64,
    #[serde(default = "default_break_conflict")]
    pub break_conflict_penalty: f64,
    #[serde(default = "default_break_deficit")]
    pub break_deficit_penalty: f64,
    #[serde(default = "default_split_duty")]
    pub split_duty_penalty: f64,
}

fn default_shortfall() -> f64 {
    1000.0
}

fn default_overstaff() -> f64 {
    1.0
}

fn default_pref_miss() -> f64 {
    5.0
}

fn default_break_conflict() -> f64 {
    50.0
}

fn default_break_deficit() -> f64 {
    6000.0
}

fn default_split_duty() -> f64 {
    3000.0
}

impl Default for ObjectiveWeightsInput {
    fn default() -> Self {
        ObjectiveWeightsInput {
            shortfall_penalty: default_shortfall(),
            overstaff_penalty: default_overstaff(),
            preference_miss_penalty: default_pref_miss(),
            break_conflict_penalty: default_break_conflict(),
            break_deficit_penalty: default_break_deficit(),
            split_duty_penalty: default_split_duty(),
        }
    }
}

/// 制約別の内訳 1 件（Python `ConstraintMatch` 相当）。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct ConstraintMatchOutput {
    pub constraint_id: String,
    pub constraint_name: String,
    pub is_hard: bool,
    /// "HARD" / "MEDIUM" / "SOFT"。
    pub level: String,
    pub weight: f64,
    pub match_count: f64,
    /// Python と同じく負値（減点）。
    pub score_impact: f64,
    pub details: Vec<String>,
}

/// 職員×日別のペナルティ起因（Python `Indictment` 相当）。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct IndictmentOutput {
    pub staff_id: String,
    #[serde(default)]
    pub day: Option<String>,
    pub hard_penalty_count: i64,
    pub soft_penalty_total: f64,
    pub violations: Vec<String>,
}

/// `compute_shift_score` の出力（Python `ShiftScore` 相当）。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct ShiftScoreOutput {
    /// ハード違反数の負値（0 が理想）。
    pub hard_score: i64,
    /// MEDIUM ペナルティ合計の負値。
    pub medium_score: f64,
    /// SOFT ペナルティ合計の負値。
    pub soft_score: f64,
    pub matches: Vec<ConstraintMatchOutput>,
    /// "staff_id|day" → 起因分析（JSON 境界はタプルキーを持てないため連結キー）。
    pub indictments: Vec<IndictmentOutput>,
}

/// シフト配置結果と違反一覧から Timefold 互換の ShiftScore を計算する
/// （Python `compute_shift_score` 等価。スロット精密カウントと OVERSTAFF
/// 再集計は Python 側に requirements/shift_days 全体が必要なため、ここでは
/// violations の (code, count) を input として受ける契約にする）。
pub fn compute_shift_score(
    violations: &[ViolationInput],
    weights: &ObjectiveWeightsInput,
) -> ShiftScoreOutput {
    let mut matches: BTreeMap<String, ConstraintMatchOutput> = BTreeMap::new();

    // 違反コード別にグループ化（Python と同じ defaultdict 操作）。
    let mut groups: BTreeMap<String, Vec<&ViolationInput>> = BTreeMap::new();
    for v in violations {
        groups.entry(v.code.clone()).or_default().push(v);
    }

    let mut hard_penalty_count = 0i64;
    let mut medium_penalty_total = 0.0f64;
    let mut soft_penalty_total = 0.0f64;

    // Indictment 蓄積（Python の defaultdict 相当）。
    type IndictmentKey = (String, Option<String>);
    type IndictmentVal = (i64, f64, Vec<String>);
    let mut indictment_accum: BTreeMap<IndictmentKey, IndictmentVal> = BTreeMap::new();

    for (code, v_list) in &groups {
        let (c_name, level_str, weight) = match constraint_meta(code, weights) {
            Some((name, level, w)) => (name, level, w),
            None => {
                let is_hard = v_list
                    .iter()
                    .any(|v| v.severity == "法令違反");
                let level = if is_hard { "HARD" } else { "SOFT" };
                let name = v_list
                    .first()
                    .map(|v| {
                        v.message
                            .split(' ')
                            .next()
                            .unwrap_or(code)
                            .to_string()
                    })
                    .unwrap_or_else(|| code.clone());
                let w = if is_hard {
                    weights.shortfall_penalty
                } else {
                    5.0
                };
                (name, level.to_string(), w)
            }
        };
        let is_hard = level_str == "HARD";
        let count = v_list.len() as f64;
        let impact = count * weight;

        for v in v_list.iter() {
            let ent_staff = v.staff_id.clone().unwrap_or_else(|| "__FACILITY__".to_string());
            let ent_key = (ent_staff, v.day.clone());
            let entry = indictment_accum.entry(ent_key).or_insert((0, 0.0, Vec::new()));
            if is_hard {
                entry.0 += 1;
            } else {
                entry.1 += weight;
            }
            let v_desc = format!("[{}] {}", c_name, v.message);
            if !entry.2.contains(&v_desc) {
                entry.2.push(v_desc);
            }
        }

        if is_hard {
            hard_penalty_count += count as i64;
        } else if level_str == "MEDIUM" {
            medium_penalty_total += impact;
        } else {
            soft_penalty_total += impact;
        }

        let details: Vec<String> = v_list
            .iter()
            .map(|v| {
                format!(
                    "{} {}: {}",
                    v.day.clone().unwrap_or_default(),
                    v.slot_label.clone().unwrap_or_default(),
                    v.message
                )
            })
            .collect();

        matches.insert(
            code.clone(),
            ConstraintMatchOutput {
                constraint_id: code.clone(),
                constraint_name: c_name,
                is_hard,
                level: level_str,
                weight,
                match_count: count,
                score_impact: -impact,
                details,
            },
        );
    }

    let mut matches_list: Vec<ConstraintMatchOutput> = matches.into_values().collect();
    // Python は dict 挿入順だが、JSON 契約としてはコード順で安定させる。
    matches_list.sort_by(|a, b| a.constraint_id.cmp(&b.constraint_id));

    let mut indictments: Vec<IndictmentOutput> = indictment_accum
        .into_iter()
        .map(|((sid, day), (hard, soft, vios))| IndictmentOutput {
            staff_id: sid,
            day,
            hard_penalty_count: hard,
            soft_penalty_total: soft,
            violations: vios,
        })
        .collect();
    indictments.sort_by(|a, b| {
        a.staff_id
            .cmp(&b.staff_id)
            .then_with(|| a.day.cmp(&b.day))
    });

    ShiftScoreOutput {
        hard_score: -hard_penalty_count,
        medium_score: -medium_penalty_total,
        soft_score: -soft_penalty_total,
        matches: matches_list,
        indictments,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn violation(code: &str, severity: &str, staff_id: Option<&str>) -> ViolationInput {
        ViolationInput {
            severity: severity.to_string(),
            code: code.to_string(),
            message: format!("{} のメッセージ", code),
            day: Some("2026-12-14".to_string()),
            slot_label: Some("07:00-07:30".to_string()),
            staff_id: staff_id.map(|s| s.to_string()),
            detail: json!({}),
        }
    }

    #[test]
    fn hard_violations_reduce_hard_score() {
        let violations = vec![
            violation("SHORTFALL_STAFF", "法令違反", None),
            violation("SHORTFALL_STAFF", "法令違反", None),
        ];
        let score = compute_shift_score(&violations, &ObjectiveWeightsInput::default());
        assert_eq!(score.hard_score, -2);
        assert_eq!(score.medium_score, 0.0);
        assert_eq!(score.soft_score, 0.0);
        let m = &score.matches[0];
        assert_eq!(m.constraint_name, "必要人員配置基準");
        assert!(m.is_hard);
        assert_eq!(m.match_count, 2.0);
        assert_eq!(m.score_impact, -2000.0); // 1000 × 2
    }

    #[test]
    fn qualified_shortfall_has_120_percent_weight() {
        let violations = vec![violation("SHORTFALL_QUALIFIED", "法令違反", None)];
        let score = compute_shift_score(&violations, &ObjectiveWeightsInput::default());
        let m = &score.matches[0];
        assert_eq!(m.weight, 1200.0);
        assert_eq!(m.constraint_name, "保育士比率配置基準");
    }

    #[test]
    fn soft_violations_reduce_soft_score() {
        let violations = vec![
            violation("WORK_ON_UNAVAILABLE", "法令違反", Some("s1")),
            violation("AVOID_EARLY_CONFLICT", "参考", Some("s1")),
        ];
        let score = compute_shift_score(&violations, &ObjectiveWeightsInput::default());
        assert_eq!(score.hard_score, 0);
        // WORK_ON_UNAVAILABLE: 5.0×10 = 50、AVOID_EARLY_CONFLICT: 20
        assert_eq!(score.soft_score, -70.0);
    }

    #[test]
    fn medium_violations_reduce_medium_score() {
        let violations = vec![violation("OVERSTAFF", "要調整", None)];
        let score = compute_shift_score(&violations, &ObjectiveWeightsInput::default());
        assert_eq!(score.medium_score, -1.0); // overstaff_penalty = 1.0
    }

    #[test]
    fn unknown_code_uses_severity_fallback() {
        let violations = vec![
            violation("UNKNOWN_CODE", "法令違反", None),
            violation("UNKNOWN_SOFT", "要調整", None),
        ];
        let score = compute_shift_score(&violations, &ObjectiveWeightsInput::default());
        // 法令違反 → HARD、重み shortfall_penalty
        assert_eq!(score.hard_score, -1);
        // 要調整 → SOFT、重み 5.0
        assert_eq!(score.soft_score, -5.0);
        let unknown = score
            .matches
            .iter()
            .find(|m| m.constraint_id == "UNKNOWN_CODE")
            .unwrap();
        assert_eq!(unknown.constraint_name, "UNKNOWN_CODE");
        // message の先頭単語は日本語全体になる（split(" ") の Python 挙動）
        assert_eq!(unknown.constraint_name, "UNKNOWN_CODE");
    }

    #[test]
    fn indictments_group_by_staff_and_day() {
        let violations = vec![
            violation("WORK_ON_UNAVAILABLE", "法令違反", Some("s1")),
            violation("BREAK_INSUFFICIENT", "法令違反", Some("s1")),
            violation("SHORTFALL_STAFF", "法令違反", None),
        ];
        let score = compute_shift_score(&violations, &ObjectiveWeightsInput::default());
        assert_eq!(score.indictments.len(), 2);
        let facility = score
            .indictments
            .iter()
            .find(|i| i.staff_id == "__FACILITY__")
            .unwrap();
        assert_eq!(facility.hard_penalty_count, 1);
        let s1 = score
            .indictments
            .iter()
            .find(|i| i.staff_id == "s1")
            .unwrap();
        // WORK_ON_UNAVAILABLE は SOFT（希望休の尊重）、BREAK_INSUFFICIENT は HARD
        assert_eq!(s1.hard_penalty_count, 1);
        assert_eq!(s1.soft_penalty_total, 50.0);
        // 起因分析に制約名が入る
        assert!(s1.violations[0].starts_with("["));
        assert_eq!(s1.violations.len(), 2);
    }

    #[test]
    fn empty_violations_is_perfect_score() {
        let score = compute_shift_score(&[], &ObjectiveWeightsInput::default());
        assert_eq!(score.hard_score, 0);
        assert_eq!(score.medium_score, 0.0);
        assert_eq!(score.soft_score, 0.0);
        assert!(score.matches.is_empty());
        assert!(score.indictments.is_empty());
    }

    #[test]
    fn custom_weights_are_reflected() {
        let violations = vec![violation("SHORTFALL_STAFF", "法令違反", None)];
        let weights = ObjectiveWeightsInput {
            shortfall_penalty: 500.0,
            ..ObjectiveWeightsInput::default()
        };
        let score = compute_shift_score(&violations, &weights);
        assert_eq!(score.matches[0].weight, 500.0);
        assert_eq!(score.matches[0].score_impact, -500.0);
    }
}
