//! 兄弟割引・多子軽減の出生順位判定（billing_sibling_service.py と等価な純粋判定部）。
//!
//! DB 取得後の「指定月在園フィルタ → 生年月日＋ID順ソート → 順位・軽減率付与」を担当する。
//! child_name は Python 側で補完されるため Rust 側では扱わない。

use serde::{Deserialize, Serialize};

/// 兄弟判定の入力園児（DB 行を Python 側で縮約して渡す）。
#[derive(Debug, Deserialize)]
pub struct SiblingChildInput {
    pub child_id: i64,
    /// "YYYY-MM-DD" または null（不明）
    #[serde(default)]
    pub birth_date: Option<String>,
    /// "YYYY-MM-DD"（入園日、必須扱い。欠損時は Python 側で除外済み）
    #[serde(default)]
    pub enrollment_date: Option<String>,
    /// "YYYY-MM-DD" または null（退園日）
    #[serde(default)]
    pub withdrawal_date: Option<String>,
}

/// 兄弟判定のリクエスト。
#[derive(Debug, Deserialize)]
pub struct SiblingEvaluateInput {
    /// "YYYY-MM"
    pub target_month: String,
    pub children: Vec<SiblingChildInput>,
}

/// 順位・軽減率の判定結果（Python 側 dict と同一キー）。
#[derive(Debug, Serialize)]
pub struct SiblingRankOutput {
    pub child_id: i64,
    pub birth_date: String,
    pub rank: i64,
    pub rank_label: String,
    pub discount_type: String,
    pub discount_percentage: i64,
    pub reason: String,
}

/// "YYYY-MM" から月の開始日・終了日（ソート用のソートキー整数 YYYYMMDD）を返す。
fn month_bounds(target_month: &str) -> Result<(i64, i64), String> {
    let parts: Vec<&str> = target_month.split('-').collect();
    if parts.len() != 2 {
        return Err(format!("target_month must be YYYY-MM: {target_month}"));
    }
    let year: i64 = parts[0].parse().map_err(|_| format!("invalid year in {target_month}"))?;
    let month: i64 = parts[1].parse().map_err(|_| format!("invalid month in {target_month}"))?;
    if !(1..=12).contains(&month) {
        return Err(format!("month out of range in {target_month}"));
    }
    let is_leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let last_day: i64 = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap {
                29
            } else {
                28
            }
        }
        _ => unreachable!(),
    };
    let base = year * 10000 + month * 100;
    Ok((base + 1, base + last_day))
}

/// "YYYY-MM-DD" をソートキー（YYYYMMDD）へ変換。None は Python の date.max 相当（9999-12-31）。
fn birth_key(raw: &Option<String>) -> Result<i64, String> {
    match raw {
        None => Ok(99991231),
        Some(s) => {
            let parts: Vec<&str> = s.split('-').collect();
            if parts.len() != 3 {
                return Err(format!("birth_date must be YYYY-MM-DD: {s}"));
            }
            let y: i64 = parts[0].parse().map_err(|_| format!("invalid birth_date: {s}"))?;
            let m: i64 = parts[1].parse().map_err(|_| format!("invalid birth_date: {s}"))?;
            let d: i64 = parts[2].parse().map_err(|_| format!("invalid birth_date: {s}"))?;
            Ok(y * 10000 + m * 100 + d)
        }
    }
}

/// 在園期間が指定月と重なるか（Python 側フィルタと同一条件）。
/// - enrollment_date > 月末 → 対象外（None の場合は在園扱い）
/// - withdrawal_date < 月初 → 対象外
fn active_in_month(child: &SiblingChildInput, month_start: i64, month_end: i64) -> Result<bool, String> {
    if let Some(ed) = &child.enrollment_date {
        let enrollment = birth_key(&Some(ed.clone()))?;
        if enrollment > month_end {
            return Ok(false);
        }
    }
    if let Some(wd) = &child.withdrawal_date {
        let withdrawal = birth_key(&Some(wd.clone()))?;
        if withdrawal < month_start {
            return Ok(false);
        }
    }
    Ok(true)
}

/// `billing_sibling_service.evaluate_family_sibling_ranks` の純粋判定部と等価。
///
/// 単身在園は「単身在園（対象外）」、第1子 0%、第2子 50%、第3子以降 100%。
pub fn evaluate_sibling_ranks(input: &SiblingEvaluateInput) -> Result<Vec<SiblingRankOutput>, String> {
    let (month_start, month_end) = month_bounds(&input.target_month)?;

    let mut active: Vec<&SiblingChildInput> = Vec::new();
    for child in &input.children {
        if active_in_month(child, month_start, month_end)? {
            active.push(child);
        }
    }

    // (生年月日 or date.max, child_id or 0) の昇順 = 年長者順
    active.sort_by_key(|c| {
        let birth = birth_key(&c.birth_date).unwrap_or(99991231);
        (birth, c.child_id)
    });

    let total_active = active.len();
    let mut results = Vec::with_capacity(total_active);
    for (idx, child) in active.iter().enumerate() {
        let rank_idx = idx + 1;
        let birth_date = child.birth_date.clone().unwrap_or_default();
        if total_active <= 1 {
            results.push(SiblingRankOutput {
                child_id: child.child_id,
                birth_date,
                rank: 1,
                rank_label: "単身在園（対象外）".to_string(),
                discount_type: "none".to_string(),
                discount_percentage: 0,
                reason: "同月在園兄弟なし".to_string(),
            });
        } else if rank_idx == 1 {
            results.push(SiblingRankOutput {
                child_id: child.child_id,
                birth_date,
                rank: 1,
                rank_label: "第1子（基準児）".to_string(),
                discount_type: "none".to_string(),
                discount_percentage: 0,
                reason: "多子軽減 基準児（全額）".to_string(),
            });
        } else if rank_idx == 2 {
            results.push(SiblingRankOutput {
                child_id: child.child_id,
                birth_date,
                rank: 2,
                rank_label: "第2子".to_string(),
                discount_type: "percentage".to_string(),
                discount_percentage: 50,
                reason: "多子軽減 第2子（50%免除）".to_string(),
            });
        } else {
            results.push(SiblingRankOutput {
                child_id: child.child_id,
                birth_date,
                rank: rank_idx as i64,
                rank_label: format!("第{rank_idx}子"),
                discount_type: "full".to_string(),
                discount_percentage: 100,
                reason: format!("多子軽減 第{rank_idx}子以降（全額無償）"),
            });
        }
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn child(id: i64, birth: &str, enrollment: &str, withdrawal: Option<&str>) -> SiblingChildInput {
        SiblingChildInput {
            child_id: id,
            birth_date: Some(birth.to_string()),
            enrollment_date: Some(enrollment.to_string()),
            withdrawal_date: withdrawal.map(|s| s.to_string()),
        }
    }

    #[test]
    fn single_child_is_target_out() {
        let input = SiblingEvaluateInput {
            target_month: "2026-04".to_string(),
            children: vec![child(1, "2022-01-01", "2025-04-01", None)],
        };
        let out = evaluate_sibling_ranks(&input).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].rank_label, "単身在園（対象外）");
        assert_eq!(out[0].discount_percentage, 0);
        assert_eq!(out[0].discount_type, "none");
    }

    #[test]
    fn two_children_first_and_second() {
        let input = SiblingEvaluateInput {
            target_month: "2026-04".to_string(),
            children: vec![
                child(2, "2021-06-01", "2025-04-01", None),
                child(1, "2022-01-01", "2025-04-01", None),
            ],
        };
        let out = evaluate_sibling_ranks(&input).unwrap();
        assert_eq!(out.len(), 2);
        // 年長者（2021年生）が第1子
        assert_eq!(out[0].child_id, 2);
        assert_eq!(out[0].rank, 1);
        assert_eq!(out[0].discount_percentage, 0);
        assert_eq!(out[1].child_id, 1);
        assert_eq!(out[1].rank, 2);
        assert_eq!(out[1].discount_type, "percentage");
        assert_eq!(out[1].discount_percentage, 50);
    }

    #[test]
    fn twins_same_birthdate_sorted_by_id() {
        let input = SiblingEvaluateInput {
            target_month: "2026-04".to_string(),
            children: vec![
                child(7, "2022-01-01", "2025-04-01", None),
                child(3, "2022-01-01", "2025-04-01", None),
            ],
        };
        let out = evaluate_sibling_ranks(&input).unwrap();
        // 同一生年月日は ID 昇順
        assert_eq!(out[0].child_id, 3);
        assert_eq!(out[0].rank, 1);
        assert_eq!(out[1].child_id, 7);
        assert_eq!(out[1].rank, 2);
    }

    #[test]
    fn withdrawn_before_month_excluded() {
        let input = SiblingEvaluateInput {
            target_month: "2026-04".to_string(),
            children: vec![
                child(1, "2021-01-01", "2025-04-01", Some("2026-03-31")),
                child(2, "2022-01-01", "2025-04-01", None),
            ],
        };
        let out = evaluate_sibling_ranks(&input).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].child_id, 2);
        assert_eq!(out[0].rank_label, "単身在園（対象外）");
    }

    #[test]
    fn enrollment_after_month_excluded() {
        let input = SiblingEvaluateInput {
            target_month: "2026-04".to_string(),
            children: vec![
                child(1, "2021-01-01", "2026-05-01", None),
                child(2, "2022-01-01", "2025-04-01", None),
            ],
        };
        let out = evaluate_sibling_ranks(&input).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].child_id, 2);
    }

    #[test]
    fn three_children_ranks() {
        let input = SiblingEvaluateInput {
            target_month: "2026-04".to_string(),
            children: vec![
                child(3, "2023-01-01", "2025-04-01", None),
                child(1, "2021-01-01", "2025-04-01", None),
                child(2, "2022-01-01", "2025-04-01", None),
            ],
        };
        let out = evaluate_sibling_ranks(&input).unwrap();
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].child_id, 1);
        assert_eq!(out[0].discount_percentage, 0);
        assert_eq!(out[1].child_id, 2);
        assert_eq!(out[1].discount_percentage, 50);
        assert_eq!(out[2].child_id, 3);
        assert_eq!(out[2].rank, 3);
        assert_eq!(out[2].discount_type, "full");
        assert_eq!(out[2].discount_percentage, 100);
        assert_eq!(out[2].rank_label, "第3子");
    }

    #[test]
    fn missing_birthdate_sorts_last() {
        let input = SiblingEvaluateInput {
            target_month: "2026-04".to_string(),
            children: vec![
                SiblingChildInput {
                    child_id: 9,
                    birth_date: None,
                    enrollment_date: Some("2025-04-01".to_string()),
                    withdrawal_date: None,
                },
                child(1, "2022-01-01", "2025-04-01", None),
            ],
        };
        let out = evaluate_sibling_ranks(&input).unwrap();
        assert_eq!(out[0].child_id, 1);
        assert_eq!(out[1].child_id, 9);
        assert_eq!(out[1].birth_date, "");
    }

    #[test]
    fn invalid_month_errors() {
        let input = SiblingEvaluateInput {
            target_month: "2026-13".to_string(),
            children: vec![],
        };
        assert!(evaluate_sibling_ranks(&input).is_err());
    }
}
