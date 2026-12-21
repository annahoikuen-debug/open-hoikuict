//! シフト運用系 Python サービスの Rust 移植（Phase R4: R4-19〜R4-24）。
//!
//! 対応元:
//! - `shift_schedule/bridge.py` の `age_class_on`（R4-19）
//! - `shift_schedule/services/gap_detector.py`（R4-20）
//! - `shift_schedule/services/diff_review.py` の `compute_plan_diff`（R4-21）
//! - `shift_schedule/services/duty_patterns.py`（R4-22）
//! - `shift_schedule/services/diagnostics_service.py` の提案ID・要約生成（R4-23）
//! - `shift_schedule/services/nushift_export.py` の CSV 組み立て（R4-24）

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use sha2::{Digest, Sha256};
use serde::{Deserialize, Serialize};

use crate::primitives::SimpleDate;

// ============================================================================
// R4-19: bridge.age_class_on（年齢クラス判定）
// ============================================================================

/// 基準日と生年月日から年齢クラス（0〜5歳児）を判定する
/// （Python `AgeClass.from_birth_date` 等価）。
pub fn age_class_on(target_date: &SimpleDate, birth_date: Option<&SimpleDate>) -> String {
    let Some(b) = birth_date else {
        return "0歳児".to_string();
    };
    let fiscal_year = if target_date.month >= 4 {
        target_date.year
    } else {
        target_date.year - 1
    };
    let years = if (b.month, b.day) >= (4, 2) {
        fiscal_year - b.year - 1
    } else {
        fiscal_year - b.year
    };
    from_years(years.max(0))
}

fn from_years(years: i32) -> String {
    match years {
        0 => "0歳児".to_string(),
        1 => "1歳児".to_string(),
        2 => "2歳児".to_string(),
        3 => "3歳児".to_string(),
        4 => "4歳児".to_string(),
        _ => "5歳児以上".to_string(),
    }
}

// ============================================================================
// R4-20: gap_detector（配置不足警告）
// ============================================================================

/// `"HH:MM-HH:MM"` 形式の時間帯ラベルを解析する（Python `_TIME_RANGE_RE` 等価）。
pub fn parse_time_range(label: &str) -> Option<((u32, u32), (u32, u32))> {
    let s = label.trim();
    // 区切り文字: - – 〜（マルチバイト記号に対応し char 境界で分割）
    let sep_byte = s.char_indices().find_map(|(i, c)| {
        if c == '-' || c == '–' || c == '〜' {
            Some(i)
        } else {
            None
        }
    })?;
    let start_s = &s[..sep_byte];
    // 区切り文字 1 文字分だけスキップ
    let rest = &s[sep_byte..];
    let mut chars = rest.chars();
    chars.next();
    let end_s = chars.as_str();
    let start = parse_hm(start_s.trim())?;
    let end = parse_hm(end_s.trim())?;
    // Python time の有効性（0 <= h < 24, 0 <= m < 60）
    if start.0 >= 24 || end.0 >= 24 {
        return None;
    }
    Some((start, end))
}

fn parse_hm(s: &str) -> Option<(u32, u32)> {
    // Python re の \d{1,2} / \d{2} に対応（1〜2桁の数字のみ）
    let mut parts = s.split(':');
    let h = parts.next()?;
    let m = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if h.is_empty() || h.len() > 2 || m.len() != 2 {
        return None;
    }
    if !h.chars().all(|c| c.is_ascii_digit()) || !m.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let h: u32 = h.parse().ok()?;
    let m: u32 = m.parse().ok()?;
    if m >= 60 {
        return None;
    }
    Some((h, m))
}

fn to_minutes(hm: (u32, u32)) -> i64 {
    hm.0 as i64 * 60 + hm.1 as i64
}

/// シフトセルのラベルが要求スロットをカバーするか（Python `_cell_covers_slot` 等価）。
pub fn cell_covers_slot(
    cell_label: &str,
    slot_label: &str,
    slot_start: (u32, u32),
    slot_end: (u32, u32),
    pattern_map: &[(String, (u32, u32), (u32, u32))],
) -> bool {
    let label = cell_label.trim();
    // 完全一致 → カバー扱い
    if label == slot_label.trim() {
        return true;
    }
    // 時間範囲ラベルなら重複判定
    if let Some((cs, ce)) = parse_time_range(label) {
        let slot_s = to_minutes(slot_start);
        let slot_e = to_minutes(slot_end);
        let c_start = to_minutes(cs);
        let c_end = to_minutes(ce);
        return c_start < slot_e && c_end > slot_s;
    }
    // 勤務パターン名ならパターン時間帯で重複判定
    if let Some((_, ps, pe)) = pattern_map.iter().find(|(name, _, _)| name == label) {
        let slot_s = to_minutes(slot_start);
        let slot_e = to_minutes(slot_end);
        let p_start = to_minutes(*ps);
        let p_end = to_minutes(*pe);
        return p_start < slot_e && p_end > slot_s;
    }
    // レガシーラベル（WORK など）→ 在勤扱い
    true
}

/// 配置不足警告 1 件。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct GapWarningOutput {
    pub target_date: String,
    pub slot_label: String,
    pub required_count: i64,
    pub actual_count: i64,
    pub shortfall: i64,
    pub message: String,
}

/// 要求スロット 1 件。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RequirementSlotInput {
    pub slot_label: String,
    #[serde(rename = "slot_start")]
    pub slot_start: (u32, u32),
    #[serde(rename = "slot_end")]
    pub slot_end: (u32, u32),
    pub needed_staff: i64,
}

/// シフトセル 1 件。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ShiftCellInput {
    pub staff_user_id: String,
    pub slot_label: String,
    #[serde(default = "default_true_co")]
    pub placeable: bool,
}

fn default_true_co() -> bool {
    true
}

/// 1 日分の配置不足警告を算出する（Python `detect_day_gap` 等価）。
pub fn detect_day_gaps(
    target_date: &str,
    requirements: &[RequirementSlotInput],
    cells: &[ShiftCellInput],
    pattern_map: &[(String, (u32, u32), (u32, u32))],
) -> Vec<GapWarningOutput> {
    let mut warnings = Vec::new();
    for req in requirements {
        // 配置対象かつ対象スロットをカバーする職員のユニークID集合
        let mut covering: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for c in cells {
            if c.placeable
                && cell_covers_slot(
                    &c.slot_label,
                    &req.slot_label,
                    req.slot_start,
                    req.slot_end,
                    pattern_map,
                )
            {
                covering.insert(c.staff_user_id.clone());
            }
        }
        let actual = covering.len() as i64;
        if actual < req.needed_staff {
            let shortfall = req.needed_staff - actual;
            warnings.push(GapWarningOutput {
                target_date: target_date.to_string(),
                slot_label: req.slot_label.clone(),
                required_count: req.needed_staff,
                actual_count: actual,
                shortfall,
                message: format!(
                    "{target_date} {}: 保育士が {shortfall}名 不足しています (必要 {needed}名 / 配置 {actual}名)",
                    req.slot_label,
                    needed = req.needed_staff
                ),
            });
        }
    }
    warnings
}

// ============================================================================
// R4-21: diff_review.compute_plan_diff
// ============================================================================

/// 差分セル 1 件。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct PlanDiffItem {
    pub staff_user_id: String,
    pub target_date: String,
    pub slot_label: String,
    pub old_state: String,
    pub new_state: String,
}

/// `compute_plan_diff` の返却（summary + added/removed/modified）。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct PlanDiffOutput {
    pub added_count: i64,
    pub removed_count: i64,
    pub modified_count: i64,
    pub unchanged_count: i64,
    pub total_proposals: i64,
    pub affected_staff_count: i64,
    pub affected_staff_ids: Vec<String>,
    pub added: Vec<PlanDiffItem>,
    pub removed: Vec<PlanDiffItem>,
    pub modified: Vec<PlanDiffItem>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct DiffCellInput {
    pub staff_user_id: String,
    pub target_date: String,
    pub slot_label: String,
    pub cell_state: String,
}

/// 既存セルと提案セルを突合し、変更差分（ADDED/REMOVED/MODIFIED）を抽出する
/// （Python `compute_plan_diff` 等価）。
pub fn compute_plan_diff(
    existing_cells: &[DiffCellInput],
    proposal_cells: &[DiffCellInput],
) -> PlanDiffOutput {
    let key = |c: &DiffCellInput| {
        (
            c.staff_user_id.clone(),
            c.target_date.clone(),
            c.slot_label.clone(),
        )
    };
    let existing_map: std::collections::BTreeMap<(String, String, String), String> =
        existing_cells.iter().map(|c| (key(c), c.cell_state.clone())).collect();
    let proposal_map: std::collections::BTreeMap<(String, String, String), String> =
        proposal_cells.iter().map(|c| (key(c), c.cell_state.clone())).collect();

    let mut all_keys: std::collections::BTreeSet<(String, String, String)> =
        existing_map.keys().cloned().collect();
    all_keys.extend(proposal_map.keys().cloned());

    let is_off = |s: &str| s == "OFF" || s == "unspecified";
    let is_active = |s: &str| s == "WORK" || s == "BREAK" || s == "specified";

    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut modified = Vec::new();
    let mut unchanged_count = 0i64;
    let mut affected_staff: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();

    for k in &all_keys {
        let old_state = existing_map.get(k).cloned().unwrap_or_else(|| "OFF".to_string());
        let new_state = proposal_map.get(k).cloned().unwrap_or_else(|| "OFF".to_string());
        if old_state == new_state {
            unchanged_count += 1;
            continue;
        }
        affected_staff.insert(k.0.clone());
        let item = PlanDiffItem {
            staff_user_id: k.0.clone(),
            target_date: k.1.clone(),
            slot_label: k.2.clone(),
            old_state,
            new_state,
        };
        if is_off(&item.old_state) && is_active(&item.new_state) {
            added.push(item);
        } else if is_active(&item.old_state) && is_off(&item.new_state) {
            removed.push(item);
        } else {
            modified.push(item);
        }
    }

    let added_count = added.len() as i64;
    let removed_count = removed.len() as i64;
    let modified_count = modified.len() as i64;
    let affected_staff_count = affected_staff.len() as i64;
    PlanDiffOutput {
        added_count,
        removed_count,
        modified_count,
        unchanged_count,
        total_proposals: proposal_cells.len() as i64,
        affected_staff_count,
        affected_staff_ids: affected_staff.into_iter().collect(),
        added,
        removed,
        modified,
    }
}

// ============================================================================
// R4-22: duty_patterns（勤務パターンマッチング・月間公休）
// ============================================================================

/// 職員契約の勤務可能窓。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ContractWindowInput {
    #[serde(default)]
    pub earliest_start: Option<String>,
    #[serde(default)]
    pub latest_end: Option<String>,
}

/// 勤務パターン 1 件。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct DutyPatternInput {
    pub start_time: String,
    pub end_time: String,
    #[serde(default = "default_true_co")]
    pub is_active: bool,
}

/// 職員の契約窓に収まる勤務パターンのインデックスを返す
/// （Python `match_staff_patterns` 等価・文字列比較）。
pub fn match_staff_patterns(
    contract: Option<&ContractWindowInput>,
    patterns: &[DutyPatternInput],
) -> Vec<usize> {
    let Some(c) = contract else {
        return (0..patterns.len()).collect();
    };
    patterns
        .iter()
        .enumerate()
        .filter(|(_, p)| {
            if let Some(es) = &c.earliest_start {
                if !es.is_empty() && p.start_time.as_str() < es.as_str() {
                    return false;
                }
            }
            if let Some(le) = &c.latest_end {
                if !le.is_empty() && p.end_time.as_str() > le.as_str() {
                    return false;
                }
            }
            true
        })
        .map(|(i, _)| i)
        .collect()
}

/// 月間公休日数（日曜 + 休園日、最低 8 日）（Python `calculate_monthly_holiday_target` 等価）。
pub fn calculate_monthly_holiday_target(target_month: &str, closed_days: &[String]) -> i64 {
    let Some((year, month)) = parse_year_month_str(target_month) else {
        return 8;
    };
    let Ok(num_days) = crate::primitives::days_in_month(year, month) else {
        return 8;
    };
    let closed_set: std::collections::BTreeSet<&str> =
        closed_days.iter().map(|s| s.as_str()).collect();
    let mut holidays = 0i64;
    for day in 1..=num_days {
        let d = SimpleDate { year, month, day };
        if weekday_of(&d) == 6 || closed_set.contains(d.to_ymd_string().as_str()) {
            holidays += 1;
        }
    }
    holidays.max(8)
}

fn parse_year_month_str(raw: &str) -> Option<(i32, u32)> {
    let mut parts = raw.split('-');
    let y = parts.next()?;
    let m = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let year: i32 = y.trim().parse().ok()?;
    let month: u32 = m.trim().parse().ok()?;
    if !(1..=12).contains(&month) {
        return None;
    }
    Some((year, month))
}

/// 曜日（月曜 = 0 … 日曜 = 6）。Python `date.weekday()` 等価。
fn weekday_of(d: &SimpleDate) -> u32 {
    d.weekday_mon0()
}

// ============================================================================
// R4-23: diagnostics（提案ID・診断要約）
// ============================================================================

/// 決定論的な提案ID（sha256[:16]・接頭辞 sg_）（Python `compute_suggestion_id` 等価）。
pub fn compute_suggestion_id(
    suggestion_type: &str,
    target_date: &str,
    action_staff_ids: &[String],
) -> String {
    let mut ids: Vec<&str> = action_staff_ids.iter().map(|s| s.as_str()).collect();
    ids.sort_unstable();
    let staff_part = ids.join(",");
    let raw = format!("{suggestion_type}|{target_date}|{staff_part}");
    let digest = Sha256::digest(raw.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("sg_{}", &hex[..16])
}

/// 不足コマ 1 件。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ShortfallItemInput {
    pub day: String,
    #[serde(default)]
    pub slot: String,
    #[serde(default)]
    pub needed: i64,
    #[serde(default)]
    pub assigned: i64,
    #[serde(default = "default_deficit_co")]
    pub deficit: i64,
    #[serde(default)]
    pub class_name: String,
}

fn default_deficit_co() -> i64 {
    1
}

/// 不足日の職員不在 1 件。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct UnavailableOnDayInput {
    pub staff_user_id: String,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub reason: String,
}

/// 診断レポートの要約生成（Python `generate_diagnostics_report` の集計部分等価）。
pub fn summarize_diagnostics_items(
    shortfalls: &[ShortfallItemInput],
    unavail_by_date: &[(String, Vec<UnavailableOnDayInput>)],
    is_feasible_score: bool,
    staff_penalties: &[(String, i64, f64, Vec<String>)],
) -> serde_json::Value {
    let mut shortfall_summary: Vec<serde_json::Value> = Vec::new();
    let mut shortfall_dates: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for sf in shortfalls {
        shortfall_dates.insert(sf.day.clone());
        shortfall_summary.push(serde_json::json!({
            "day": sf.day,
            "slot": sf.slot,
            "needed": sf.needed,
            "assigned": sf.assigned,
            "deficit": sf.deficit,
            "class_name": if sf.class_name.is_empty() { "全体".to_string() } else { sf.class_name.clone() },
        }));
    }

    // 不足日ごとのサジェスト
    let mut suggestions: Vec<serde_json::Value> = Vec::new();
    for d in &shortfall_dates {
        let d_str = d.clone();
        let total_deficit: i64 = shortfalls
            .iter()
            .filter(|sf| &sf.day == d)
            .map(|sf| sf.deficit)
            .sum();
        let unavails: Vec<&UnavailableOnDayInput> = unavail_by_date
            .iter()
            .filter(|(day, _)| day == d)
            .flat_map(|(_, list)| list.iter())
            .collect();
        if !unavails.is_empty() {
            let names: Vec<String> = unavails
                .iter()
                .filter(|u| !u.name.is_empty())
                .map(|u| u.name.clone())
                .collect();
            let staff_ids: Vec<String> = unavails
                .iter()
                .filter(|u| !u.staff_user_id.is_empty())
                .map(|u| u.staff_user_id.clone())
                .collect();
            let kind = unavails[0].kind.clone();
            suggestions.push(serde_json::json!({
                "id": compute_suggestion_id("SHIFT_REQUEST_CONCESSION", &d_str, &staff_ids),
                "type": "SHIFT_REQUEST_CONCESSION",
                "target_date": d_str,
                "severity": "HIGH",
                "title": format!("{d_str} の希望休・有休の調整検討"),
                "description": format!(
                    "{d_str} に {total_deficit} コマの人員不足が発生しています。同日に {} が「{kind}」を取得しています。一部職員への出勤打診を推奨します。",
                    names.join(", ")
                ),
                "action_staff_ids": staff_ids,
            }));
        } else {
            suggestions.push(serde_json::json!({
                "id": compute_suggestion_id("EXTERNAL_OR_OVERTIME", &d_str, &[]),
                "type": "EXTERNAL_OR_OVERTIME",
                "target_date": d_str,
                "severity": "MEDIUM",
                "title": format!("{d_str} のパート延長または応援要請"),
                "description": format!(
                    "{d_str} に {total_deficit} コマの人員不足が発生しています。在籍パート職員の勤務時間延長（契約変更）またはフリー保育士・派遣応援の配置を検討してください。"
                ),
                "action_staff_ids": [],
            }));
        }
    }

    // 全体サマリ
    let is_fully_feasible = shortfall_summary.is_empty() && is_feasible_score;
    let summary_text = if is_fully_feasible {
        "すべての法令配置基準およびハード制約が充足された安全なシフトです。".to_string()
    } else {
        format!(
            "法令配置基準の不足スロットが {} 箇所検出されました。過剰制約計画（Overconstrained Planning）により、不足ペナルティを最小化した暫定解を保持しています。以下のサジェストを確認し、希望休の緩和または人員応援を検討してください。",
            shortfall_summary.len()
        )
    };

    // 上位ペナルティ職員（hard > 0 or soft > 10.0、(hard, soft) 降順、上位 5 名）
    let mut top: Vec<(String, i64, f64, Vec<String>)> = staff_penalties
        .iter()
        .filter(|(_, hard, soft, _)| *hard > 0 || *soft > 10.0)
        .cloned()
        .collect();
    top.sort_by(|a, b| (b.1, b.2).partial_cmp(&(a.1, a.2)).unwrap_or(std::cmp::Ordering::Equal));
    let top_indicted_staff: Vec<serde_json::Value> = top
        .into_iter()
        .take(5)
        .map(|(sid, hard, soft, violations)| {
            serde_json::json!({
                "staff_user_id": sid,
                "hard_penalty_count": hard,
                "soft_penalty_total": (soft * 100.0).round() / 100.0,
                "violations": violations.into_iter().take(5).collect::<Vec<_>>(),
            })
        })
        .collect();

    serde_json::json!({
        "is_feasible": is_fully_feasible,
        "summary": summary_text,
        "total_shortfall_slots": shortfall_summary.len(),
        "shortfalls": shortfall_summary,
        "suggestions": suggestions,
        "top_indicted_staff": top_indicted_staff,
    })
}

// ============================================================================
// R4-24: nushift_export CSV
// ============================================================================

pub const CHILDREN_HEADERS: [&str; 12] = [
    "園児ID", "氏名", "年齢", "登園日", "登園時刻", "降園時刻", "短時間保育",
    "欠席", "欠席理由", "延長保育", "未定", "備考",
];

pub const STAFF_HEADERS: [&str; 17] = [
    "職員ID", "氏名", "資格（主）", "資格（副）", "雇用形態", "週契約時間", "1日契約時間",
    "月間最短時間", "月間最長時間", "週勤務日数上限", "連続勤務日数上限", "勤務開始 earliest",
    "勤務終了 latest", "36協定メモ", "36協定締結", "フレックス", "備考",
];

pub const PREFERENCES_HEADERS: [&str; 6] = ["職員ID", "種別", "日付", "開始", "終了", "理由"];

/// CSV 数式インジェクション対策（Python `sanitize_csv_cell` 等価）。
pub fn sanitize_csv_cell(raw: &str) -> String {
    let s: String = raw
        .chars()
        .filter(|c| *c >= '\u{20}' || *c == '\n' || *c == '\t')
        .collect();
    if s.starts_with('=') || s.starts_with('+') || s.starts_with('-') || s.starts_with('@') {
        format!("'{s}")
    } else {
        s
    }
}

/// 1 行分の CSV 文字列（Python csv.writer 等価のクオート）。
pub fn csv_line(fields: &[String]) -> String {
    fields
        .iter()
        .map(|f| {
            if f.contains(',') || f.contains('"') || f.contains('\n') || f.contains('\r') {
                format!("\"{}\"", f.replace('"', "\"\""))
            } else {
                f.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(",")
}

pub fn build_nushift_children_header() -> String {
    format!("\u{feff}{}", csv_line(&CHILDREN_HEADERS.iter().map(|s| s.to_string()).collect::<Vec<_>>()))
}

/// 園児 CSV 行 1 件分（Python `children_csv_string` の行組み立て等価）。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct ChildrenRowInput {
    pub child_id: String,
    pub name: String,
    pub age_years: i64,
    pub day: String,
    #[serde(default)]
    pub arrive: String,
    #[serde(default)]
    pub depart: String,
    #[serde(default)]
    pub is_short_time: bool,
    #[serde(default)]
    pub absent: bool,
    #[serde(default)]
    pub absent_reason: String,
}

pub fn build_nushift_children_row(row: &ChildrenRowInput) -> String {
    let fields = [
        sanitize_csv_cell(&row.child_id),
        sanitize_csv_cell(&row.name),
        sanitize_csv_cell(&row.age_years.to_string()),
        sanitize_csv_cell(&row.day),
        sanitize_csv_cell(&row.arrive),
        sanitize_csv_cell(&row.depart),
        sanitize_csv_cell(if row.is_short_time { "true" } else { "false" }),
        sanitize_csv_cell(if row.absent { "true" } else { "false" }),
        sanitize_csv_cell(&row.absent_reason),
        "false".to_string(),
        "false".to_string(),
        String::new(),
    ];
    csv_line(&fields)
}

/// 職員 CSV 行 1 件分の入力（None は Python 側のデフォルト値相当）。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct StaffRowInput {
    pub staff_user_id: String,
    pub display_name: String,
    pub main_role: String,
    #[serde(default)]
    pub sub_role: String,
    #[serde(default)]
    pub employment_type: Option<String>,
    #[serde(default)]
    pub weekly_hours: Option<String>,
    #[serde(default)]
    pub daily_hours: Option<String>,
    #[serde(default)]
    pub min_monthly_hours: Option<String>,
    #[serde(default)]
    pub max_monthly_hours: Option<String>,
    #[serde(default)]
    pub max_weekly_days: Option<String>,
    #[serde(default)]
    pub max_consecutive_days: Option<String>,
    #[serde(default)]
    pub earliest_start: Option<String>,
    #[serde(default)]
    pub latest_end: Option<String>,
    #[serde(default)]
    pub has_36_agreement: Option<bool>,
    #[serde(default)]
    pub variable_working_hours: bool,
}

pub fn build_nushift_staff_header() -> String {
    format!("\u{feff}{}", csv_line(&STAFF_HEADERS.iter().map(|s| s.to_string()).collect::<Vec<_>>()))
}

pub fn build_nushift_staff_row(row: &StaffRowInput) -> String {
    let or = |v: &Option<String>, d: &str| v.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| d.to_string());
    let has_36 = match row.has_36_agreement {
        None => "true",
        Some(true) => "true",
        Some(false) => "false",
    };
    let variable = if row.variable_working_hours { "true" } else { "false" };
    let fields = [
        sanitize_csv_cell(&row.staff_user_id),
        sanitize_csv_cell(&row.display_name),
        sanitize_csv_cell(&row.main_role),
        sanitize_csv_cell(&row.sub_role),
        sanitize_csv_cell(&or(&row.employment_type, "正職員")),
        sanitize_csv_cell(&or(&row.weekly_hours, "40.0")),
        sanitize_csv_cell(&or(&row.daily_hours, "8.0")),
        sanitize_csv_cell(&or(&row.min_monthly_hours, "")),
        sanitize_csv_cell(&or(&row.max_monthly_hours, "")),
        sanitize_csv_cell(&or(&row.max_weekly_days, "")),
        sanitize_csv_cell(&or(&row.max_consecutive_days, "")),
        sanitize_csv_cell(&or(&row.earliest_start, "07:00")),
        sanitize_csv_cell(&or(&row.latest_end, "19:00")),
        String::new(),
        has_36.to_string(),
        variable.to_string(),
        String::new(),
    ];
    csv_line(&fields)
}

/// 希望休 CSV 行 1 件分の入力。
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PreferencesRowInput {
    pub staff_user_id: String,
    #[serde(default)]
    pub kind: Option<String>,
    pub target_date: String,
    #[serde(default)]
    pub start_time: Option<String>,
    #[serde(default)]
    pub end_time: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub is_paid_leave: bool,
}

pub fn build_nushift_preferences_header() -> String {
    format!("\u{feff}{}", csv_line(&PREFERENCES_HEADERS.iter().map(|s| s.to_string()).collect::<Vec<_>>()))
}

pub fn build_nushift_preferences_row(row: &PreferencesRowInput) -> String {
    let start = row.start_time.clone().filter(|s| !s.is_empty());
    let end = row.end_time.clone().filter(|s| !s.is_empty());
    // start/end とも空 → 出勤不可、それ以外 → 希望休（Python nushift_export の kind ロジック等価）
    let kind = match &row.kind {
        Some(k) if !k.is_empty() => k.clone(),
        _ => {
            if start.is_none() && end.is_none() {
                "出勤不可".to_string()
            } else {
                "希望休".to_string()
            }
        }
    };
    let reason_default = if row.is_paid_leave { "有給休暇" } else { "" };
    let reason = row
        .reason
        .clone()
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| reason_default.to_string());
    let fields = [
        sanitize_csv_cell(&row.staff_user_id),
        sanitize_csv_cell(&kind),
        sanitize_csv_cell(&row.target_date),
        sanitize_csv_cell(&start.unwrap_or_default()),
        sanitize_csv_cell(&end.unwrap_or_default()),
        sanitize_csv_cell(&reason),
    ];
    csv_line(&fields)
}

// ============================================================================
// PyO3 JSON バインディング（lib.rs から公開）
// ============================================================================

#[pyfunction]
pub fn shift_ops_age_class_on_json(payload_json: &str) -> PyResult<String> {
    #[derive(serde::Deserialize)]
    struct Payload {
        target_date: String,
        #[serde(default)]
        birth_date: Option<String>,
    }
    let p: Payload = serde_json::from_str(payload_json).map_err(|e| PyValueError::new_err(e.to_string()))?;
    let target =
        SimpleDate::parse_ymd(&p.target_date).map_err(|e| PyValueError::new_err(e.to_string()))?;
    let birth = match &p.birth_date {
        Some(s) => Some(SimpleDate::parse_ymd(s).map_err(|e| PyValueError::new_err(e.to_string()))?),
        None => None,
    };
    serde_json::to_string(&serde_json::json!({ "age_class": age_class_on(&target, birth.as_ref()) }))
        .map_err(|e| PyValueError::new_err(e.to_string()))
}

#[pyfunction]
pub fn shift_ops_detect_day_gaps_json(payload_json: &str) -> PyResult<String> {
    #[derive(serde::Deserialize)]
    struct Payload {
        target_date: String,
        requirements: Vec<RequirementSlotInput>,
        cells: Vec<ShiftCellInput>,
        #[serde(default)]
        pattern_map: Vec<(String, (u32, u32), (u32, u32))>,
    }
    let p: Payload = serde_json::from_str(payload_json).map_err(|e| PyValueError::new_err(e.to_string()))?;
    let warnings = detect_day_gaps(&p.target_date, &p.requirements, &p.cells, &p.pattern_map);
    serde_json::to_string(&serde_json::json!({ "warnings": warnings })).map_err(|e| PyValueError::new_err(e.to_string()))
}

#[pyfunction]
pub fn shift_ops_compute_plan_diff_json(payload_json: &str) -> PyResult<String> {
    #[derive(serde::Deserialize)]
    struct Payload {
        existing_cells: Vec<DiffCellInput>,
        proposal_cells: Vec<DiffCellInput>,
    }
    let p: Payload = serde_json::from_str(payload_json).map_err(|e| PyValueError::new_err(e.to_string()))?;
    let out = compute_plan_diff(&p.existing_cells, &p.proposal_cells);
    serde_json::to_string(&out).map_err(|e| PyValueError::new_err(e.to_string()))
}

#[pyfunction]
pub fn shift_ops_match_staff_patterns_json(payload_json: &str) -> PyResult<String> {
    #[derive(serde::Deserialize)]
    struct Payload {
        #[serde(default)]
        contract: Option<ContractWindowInput>,
        duty_patterns: Vec<DutyPatternInput>,
    }
    let p: Payload = serde_json::from_str(payload_json).map_err(|e| PyValueError::new_err(e.to_string()))?;
    let indices = match_staff_patterns(p.contract.as_ref(), &p.duty_patterns);
    serde_json::to_string(&serde_json::json!({ "matched_indices": indices }))
        .map_err(|e| PyValueError::new_err(e.to_string()))
}

#[pyfunction]
pub fn shift_ops_monthly_holiday_target_json(payload_json: &str) -> PyResult<String> {
    #[derive(serde::Deserialize)]
    struct Payload {
        target_month: String,
        #[serde(default)]
        closed_days: Vec<String>,
    }
    let p: Payload = serde_json::from_str(payload_json).map_err(|e| PyValueError::new_err(e.to_string()))?;
    let n = calculate_monthly_holiday_target(&p.target_month, &p.closed_days);
    serde_json::to_string(&serde_json::json!({ "holiday_target": n })).map_err(|e| PyValueError::new_err(e.to_string()))
}

#[pyfunction]
pub fn shift_ops_suggestion_id_json(payload_json: &str) -> PyResult<String> {
    #[derive(serde::Deserialize)]
    struct Payload {
        suggestion_type: String,
        target_date: String,
        #[serde(default)]
        action_staff_ids: Vec<String>,
    }
    let p: Payload = serde_json::from_str(payload_json).map_err(|e| PyValueError::new_err(e.to_string()))?;
    let id = compute_suggestion_id(&p.suggestion_type, &p.target_date, &p.action_staff_ids);
    serde_json::to_string(&serde_json::json!({ "suggestion_id": id })).map_err(|e| PyValueError::new_err(e.to_string()))
}

#[pyfunction]
pub fn shift_ops_summarize_diagnostics_json(payload_json: &str) -> PyResult<String> {
    #[derive(serde::Deserialize)]
    struct Payload {
        shortfalls: Vec<ShortfallItemInput>,
        #[serde(default)]
        unavail_by_date: Vec<(String, Vec<UnavailableOnDayInput>)>,
        #[serde(default = "default_true_co")]
        is_feasible_score: bool,
        #[serde(default)]
        staff_penalties: Vec<(String, i64, f64, Vec<String>)>,
    }
    let p: Payload = serde_json::from_str(payload_json).map_err(|e| PyValueError::new_err(e.to_string()))?;
    let out = summarize_diagnostics_items(
        &p.shortfalls,
        &p.unavail_by_date,
        p.is_feasible_score,
        &p.staff_penalties,
    );
    serde_json::to_string(&out).map_err(|e| PyValueError::new_err(e.to_string()))
}

#[pyfunction]
pub fn shift_ops_children_csv_json(payload_json: &str) -> PyResult<String> {
    #[derive(serde::Deserialize)]
    struct Payload {
        rows: Vec<ChildrenRowInput>,
    }
    let p: Payload = serde_json::from_str(payload_json).map_err(|e| PyValueError::new_err(e.to_string()))?;
    let mut out = build_nushift_children_header();
    for r in &p.rows {
        out.push('\n');
        out.push_str(&build_nushift_children_row(r));
    }
    serde_json::to_string(&serde_json::json!({ "csv": out })).map_err(|e| PyValueError::new_err(e.to_string()))
}

#[pyfunction]
pub fn shift_ops_staff_csv_json(payload_json: &str) -> PyResult<String> {
    #[derive(serde::Deserialize)]
    struct Payload {
        rows: Vec<StaffRowInput>,
    }
    let p: Payload = serde_json::from_str(payload_json).map_err(|e| PyValueError::new_err(e.to_string()))?;
    let mut out = build_nushift_staff_header();
    for r in &p.rows {
        out.push('\n');
        out.push_str(&build_nushift_staff_row(r));
    }
    serde_json::to_string(&serde_json::json!({ "csv": out })).map_err(|e| PyValueError::new_err(e.to_string()))
}

#[pyfunction]
pub fn shift_ops_preferences_csv_json(payload_json: &str) -> PyResult<String> {
    #[derive(serde::Deserialize)]
    struct Payload {
        rows: Vec<PreferencesRowInput>,
    }
    let p: Payload = serde_json::from_str(payload_json).map_err(|e| PyValueError::new_err(e.to_string()))?;
    let mut out = build_nushift_preferences_header();
    for r in &p.rows {
        out.push('\n');
        out.push_str(&build_nushift_preferences_row(r));
    }
    serde_json::to_string(&serde_json::json!({ "csv": out })).map_err(|e| PyValueError::new_err(e.to_string()))
}

// ============================================================================
// 単体テスト
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> SimpleDate {
        SimpleDate { year: y, month: m, day: d }
    }

    // ---- age_class_on ----

    #[test]
    fn age_class_fiscal_year_based() {
        // Python: fiscal_year = year if month >= 4 else year - 1
        //         (b.month, b.day) >= (4, 2) → years = fiscal_year - birth_year - 1
        // 2026-04-02 生まれ → 2026 年度は 0 歳児
        assert_eq!(age_class_on(&date(2026, 5, 1), Some(&date(2026, 4, 2))), "0歳児");
        // 2025-04-01 生まれ → (4,1) < (4,2) なので years = 2026-2025 = 1 → 1 歳児
        assert_eq!(age_class_on(&date(2026, 5, 1), Some(&date(2025, 4, 1))), "1歳児");
        // 2024-04-02 生まれ → years = 2026-2024-1 = 1 → 1 歳児
        assert_eq!(age_class_on(&date(2026, 5, 1), Some(&date(2024, 4, 2))), "1歳児");
        // 2024-04-01 生まれ → years = 2026-2024 = 2 → 2 歳児
        assert_eq!(age_class_on(&date(2026, 5, 1), Some(&date(2024, 4, 1))), "2歳児");
        // 2023-04-02 生まれ → 2026-04-01 も 2026-04-02 も 2026 年度 → 2 歳児
        assert_eq!(age_class_on(&date(2026, 4, 1), Some(&date(2023, 4, 2))), "2歳児");
        assert_eq!(age_class_on(&date(2026, 4, 2), Some(&date(2023, 4, 2))), "2歳児");
    }

    #[test]
    fn age_class_january_target_uses_previous_fiscal_year() {
        // 2026-01-10 は 2025 年度。2023-04-02 生まれは years = 2025-2023-1 = 1 → 1 歳児
        assert_eq!(age_class_on(&date(2026, 1, 10), Some(&date(2023, 4, 2))), "1歳児");
        // 2026-03-31 も 2025 年度
        assert_eq!(age_class_on(&date(2026, 3, 31), Some(&date(2023, 4, 2))), "1歳児");
        // 2023-04-01 生まれは years = 2025-2023 = 2 → 2 歳児
        assert_eq!(age_class_on(&date(2026, 1, 10), Some(&date(2023, 4, 1))), "2歳児");
    }

    #[test]
    fn age_class_none_birth_and_clamp() {
        assert_eq!(age_class_on(&date(2026, 5, 1), None), "0歳児");
        // 未来の生年月日 → years<0 → 0歳児
        assert_eq!(age_class_on(&date(2026, 5, 1), Some(&date(2027, 1, 1))), "0歳児");
        // 5歳以上
        assert_eq!(age_class_on(&date(2026, 5, 1), Some(&date(2020, 4, 2))), "5歳児以上");
        // 4/1 生まれは 4/2 以降ではないので -1 されない（1歳児）
        assert_eq!(age_class_on(&date(2026, 5, 1), Some(&date(2025, 4, 1))), "1歳児");
    }

    // ---- parse_time_range / cell_covers_slot ----

    #[test]
    fn parse_time_range_variants() {
        assert_eq!(parse_time_range("07:00-09:00"), Some(((7, 0), (9, 0))));
        assert_eq!(parse_time_range("07:00–09:00"), Some(((7, 0), (9, 0))));
        assert_eq!(parse_time_range("07:00〜09:00"), Some(((7, 0), (9, 0))));
        assert_eq!(parse_time_range(" 7:00 - 9:00 "), Some(((7, 0), (9, 0))));
        assert_eq!(parse_time_range("早番"), None);
        assert_eq!(parse_time_range("25:00-26:00"), None);
        assert_eq!(parse_time_range("07:00-9:0"), None);
    }

    #[test]
    fn cell_covers_slot_exact_and_overlap() {
        let patterns = vec![
            ("早番".to_string(), (7u32, 0u32), (16u32, 30u32)),
        ];
        // 完全一致
        assert!(cell_covers_slot(
            "07:00-07:30",
            "07:00-07:30",
            (7, 0),
            (7, 30),
            &patterns
        ));
        // 時間範囲ラベルとの重複
        assert!(cell_covers_slot(
            "07:00-09:00",
            "08:30-09:00",
            (8, 30),
            (9, 0),
            &patterns
        ));
        // 重複しない
        assert!(!cell_covers_slot(
            "09:00-10:00",
            "07:00-07:30",
            (7, 0),
            (7, 30),
            &patterns
        ));
        // パターン経由（早番 07:00-16:30 は 16:00-16:30 をカバー）
        assert!(cell_covers_slot("早番", "16:00-16:30", (16, 0), (16, 30), &patterns));
        // レガシーラベルは在勤扱い
        assert!(cell_covers_slot("WORK", "07:00-07:30", (7, 0), (7, 30), &patterns));
    }

    #[test]
    fn detect_day_gaps_counts_unique_staff() {
        let reqs = vec![RequirementSlotInput {
            slot_label: "07:00-07:30".to_string(),
            slot_start: (7, 0),
            slot_end: (7, 30),
            needed_staff: 2,
        }];
        let cells = vec![
            ShiftCellInput { staff_user_id: "s1".to_string(), slot_label: "07:00-09:00".to_string(), placeable: true },
            // 同一職員の複数セルは 1 人として数える
            ShiftCellInput { staff_user_id: "s1".to_string(), slot_label: "07:30-08:00".to_string(), placeable: true },
            ShiftCellInput { staff_user_id: "s2".to_string(), slot_label: "早番".to_string(), placeable: true },
            // 配置不可職員は数えない
            ShiftCellInput { staff_user_id: "s3".to_string(), slot_label: "07:00-09:00".to_string(), placeable: false },
        ];
        let warnings = detect_day_gaps("2026-12-14", &reqs, &cells, &[]);
        assert!(warnings.is_empty());

        let cells2 = vec![
            ShiftCellInput { staff_user_id: "s1".to_string(), slot_label: "07:00-09:00".to_string(), placeable: true },
            ShiftCellInput { staff_user_id: "s3".to_string(), slot_label: "07:00-09:00".to_string(), placeable: false },
        ];
        let warnings2 = detect_day_gaps("2026-12-14", &reqs, &cells2, &[]);
        assert_eq!(warnings2.len(), 1);
        let w = &warnings2[0];
        assert_eq!(w.required_count, 2);
        assert_eq!(w.actual_count, 1);
        assert_eq!(w.shortfall, 1);
        assert_eq!(
            w.message,
            "2026-12-14 07:00-07:30: 保育士が 1名 不足しています (必要 2名 / 配置 1名)"
        );
    }

    // ---- compute_plan_diff ----

    fn diff_cell(sid: &str, day: &str, slot: &str, state: &str) -> DiffCellInput {
        DiffCellInput {
            staff_user_id: sid.to_string(),
            target_date: day.to_string(),
            slot_label: slot.to_string(),
            cell_state: state.to_string(),
        }
    }

    #[test]
    fn plan_diff_classifies_added_removed_modified() {
        let existing = vec![
            diff_cell("s1", "2026-12-14", "07:00-07:30", "WORK"),
            diff_cell("s2", "2026-12-14", "07:00-07:30", "WORK"),
            diff_cell("s3", "2026-12-14", "07:00-07:30", "BREAK"),
        ];
        let proposal = vec![
            // removed: s1 WORK→OFF（既存のみのキーは提案側 OFF 扱い）
            diff_cell("s1", "2026-12-14", "07:00-07:30", "OFF"),
            // added: s1 OFF（既存なし）→WORK
            diff_cell("s1", "2026-12-14", "08:00-08:30", "WORK"),
            // removed: s2 WORK→unspecified
            diff_cell("s2", "2026-12-14", "07:00-07:30", "unspecified"),
            // modified: s3 BREAK→WORK（active→active）
            diff_cell("s3", "2026-12-14", "07:00-07:30", "WORK"),
            // added: s4 OFF（既存なし）→WORK
            diff_cell("s4", "2026-12-14", "07:00-07:30", "WORK"),
        ];
        let out = compute_plan_diff(&existing, &proposal);
        assert_eq!(out.added_count, 2);
        assert_eq!(out.removed_count, 2);
        assert_eq!(out.modified_count, 1);
        assert_eq!(out.unchanged_count, 0);
        assert_eq!(out.total_proposals, 5);
        assert_eq!(out.affected_staff_ids, vec!["s1", "s2", "s3", "s4"]);
        assert_eq!(out.added[0].new_state, "WORK");
        assert_eq!(out.removed[0].old_state, "WORK");
        assert_eq!(out.modified[0].old_state, "BREAK");
    }

    #[test]
    fn plan_diff_missing_key_treated_as_off() {
        let existing: Vec<DiffCellInput> = vec![diff_cell("s1", "2026-12-14", "07:00-07:30", "WORK")];
        let proposal: Vec<DiffCellInput> = vec![];
        let out = compute_plan_diff(&existing, &proposal);
        assert_eq!(out.removed_count, 1);
        assert_eq!(out.removed[0].new_state, "OFF");
    }

    // ---- duty_patterns ----

    #[test]
    fn match_patterns_contract_none_returns_all() {
        let pats = vec![
            DutyPatternInput { start_time: "07:00".to_string(), end_time: "16:30".to_string(), is_active: true },
            DutyPatternInput { start_time: "10:30".to_string(), end_time: "19:30".to_string(), is_active: true },
        ];
        assert_eq!(match_staff_patterns(None, &pats), vec![0, 1]);
    }

    #[test]
    fn match_patterns_filters_by_contract_window() {
        let pats = vec![
            DutyPatternInput { start_time: "07:00".to_string(), end_time: "16:30".to_string(), is_active: true },
            DutyPatternInput { start_time: "08:30".to_string(), end_time: "17:30".to_string(), is_active: true },
            DutyPatternInput { start_time: "10:30".to_string(), end_time: "19:30".to_string(), is_active: true },
        ];
        let c = ContractWindowInput {
            earliest_start: Some("08:00".to_string()),
            latest_end: Some("18:00".to_string()),
        };
        // 07:00 は earliest 08:00 より前 → 除外、19:30 は latest 18:00 より後 → 除外
        assert_eq!(match_staff_patterns(Some(&c), &pats), vec![1]);
    }

    #[test]
    fn monthly_holiday_target_counts_sundays_and_closed() {
        // Python: return max(holidays, 8) — 最低 8 日
        // 2026-12: 日曜は 6, 13, 20, 27 の 4 回 → max(4, 8) = 8
        assert_eq!(calculate_monthly_holiday_target("2026-12", &[]), 8);
        // 休園日を足す（日曜と重複する休園日は 1 回だけ数える）→ 4+1=5 → max(5,8)=8
        assert_eq!(
            calculate_monthly_holiday_target("2026-12", &["2026-12-06".to_string(), "2026-12-24".to_string()]),
            8
        );
        // 休園日が多い月はその日数（2026-02 は日曜 4 回 + 休園日 5 日 = 9）
        assert_eq!(
            calculate_monthly_holiday_target(
                "2026-02",
                &["2026-02-02".to_string(), "2026-02-03".to_string(), "2026-02-04".to_string(), "2026-02-05".to_string(), "2026-02-06".to_string()]
            ),
            9
        );
        // 最低 8 日（2026-02 は日曜 4 回のみ → max(4, 8) = 8）
        assert_eq!(calculate_monthly_holiday_target("2026-02", &[]), 8);
    }

    // ---- diagnostics ----

    #[test]
    fn suggestion_id_is_deterministic_sha256_prefix() {
        let a = compute_suggestion_id("T", "2026-12-14", &["s2".to_string(), "s1".to_string()]);
        let b = compute_suggestion_id("T", "2026-12-14", &["s1".to_string(), "s2".to_string()]);
        assert_eq!(a, b);
        assert!(a.starts_with("sg_"));
        assert_eq!(a.len(), 3 + 16);
        // Python: hashlib.sha256(b"T|2026-12-14|s1,s2").hexdigest()[:16] == "913779e642eba7d5"
        assert_eq!(a, "sg_913779e642eba7d5");
    }

    #[test]
    fn summarize_diagnostics_builds_suggestions_and_summary() {
        let shortfalls = vec![ShortfallItemInput {
            day: "2026-12-14".to_string(),
            slot: "07:00-07:30".to_string(),
            needed: 2,
            assigned: 1,
            deficit: 1,
            class_name: String::new(),
        }];
        let unavail = vec![(
            "2026-12-14".to_string(),
            vec![UnavailableOnDayInput {
                staff_user_id: "abc".to_string(),
                name: "職員A".to_string(),
                kind: "希望休".to_string(),
                reason: String::new(),
            }],
        )];
        let out = summarize_diagnostics_items(&shortfalls, &unavail, true, &[]);
        assert_eq!(out["is_feasible"], false);
        assert_eq!(out["total_shortfall_slots"], 1);
        let sug = &out["suggestions"][0];
        assert_eq!(sug["type"], "SHIFT_REQUEST_CONCESSION");
        assert_eq!(sug["severity"], "HIGH");
        assert_eq!(sug["target_date"], "2026-12-14");
        assert_eq!(
            sug["description"],
            "2026-12-14 に 1 コマの人員不足が発生しています。同日に 職員A が「希望休」を取得しています。一部職員への出勤打診を推奨します。"
        );
        assert_eq!(shortfalls[0].class_name, "");
    }

    #[test]
    fn summarize_diagnostics_external_suggestion_and_clean_summary() {
        let out = summarize_diagnostics_items(&[], &[], true, &[]);
        assert_eq!(out["is_feasible"], true);
        assert_eq!(
            out["summary"],
            "すべての法令配置基準およびハード制約が充足された安全なシフトです。"
        );

        let shortfalls = vec![ShortfallItemInput {
            day: "2026-12-15".to_string(),
            slot: String::new(),
            needed: 0,
            assigned: 0,
            deficit: 2,
            class_name: String::new(),
        }];
        let out2 = summarize_diagnostics_items(&shortfalls, &[], true, &[]);
        let sug = &out2["suggestions"][0];
        assert_eq!(sug["type"], "EXTERNAL_OR_OVERTIME");
        assert_eq!(sug["severity"], "MEDIUM");
        assert_eq!(sug["action_staff_ids"], serde_json::json!([]));
        assert!(out2["summary"]
            .as_str()
            .unwrap()
            .starts_with("法令配置基準の不足スロットが 1 箇所検出されました。"));
    }

    #[test]
    fn summarize_diagnostics_top_indicted_staff_sorted() {
        let penalties = vec![
            ("s1".to_string(), 0i64, 12.345f64, vec!["v1".to_string(), "v2".to_string(), "v3".to_string(), "v4".to_string(), "v5".to_string(), "v6".to_string()]),
            ("s2".to_string(), 3i64, 1.0f64, vec!["x".to_string()]),
            ("s3".to_string(), 0i64, 5.0f64, vec![]), // しきい値未満 → 除外
        ];
        let out = summarize_diagnostics_items(&[], &[], true, &penalties);
        let top = out["top_indicted_staff"].as_array().unwrap();
        assert_eq!(top.len(), 2);
        assert_eq!(top[0]["staff_user_id"], "s2"); // hard 3 > 0
        assert_eq!(top[1]["staff_user_id"], "s1");
        assert_eq!(top[1]["soft_penalty_total"], 12.35); // round 2
        assert_eq!(top[1]["violations"].as_array().unwrap().len(), 5);
    }

    // ---- nushift_export CSV ----

    #[test]
    fn children_csv_rows_match_python_format() {
        let header = build_nushift_children_header();
        assert!(header.starts_with('\u{feff}'));
        assert!(header.contains("園児ID,氏名,年齢,登園日"));
        let row = build_nushift_children_row(&ChildrenRowInput {
            child_id: "c1".to_string(),
            name: "ひらがな名".to_string(),
            age_years: 3,
            day: "2026-12-14".to_string(),
            arrive: "08:00".to_string(),
            depart: "16:00".to_string(),
            is_short_time: true,
            absent: false,
            absent_reason: String::new(),
        });
        assert_eq!(row, "c1,ひらがな名,3,2026-12-14,08:00,16:00,true,false,,false,false,");
    }

    #[test]
    fn staff_csv_rows_defaults_match_python() {
        let row = build_nushift_staff_row(&StaffRowInput {
            staff_user_id: "u1".to_string(),
            display_name: "職員A".to_string(),
            main_role: "保育士".to_string(),
            sub_role: String::new(),
            employment_type: None,
            weekly_hours: None,
            daily_hours: None,
            min_monthly_hours: None,
            max_monthly_hours: None,
            max_weekly_days: None,
            max_consecutive_days: None,
            earliest_start: None,
            latest_end: None,
            has_36_agreement: None,
            variable_working_hours: false,
        });
        assert_eq!(
            row,
            "u1,職員A,保育士,,正職員,40.0,8.0,,,,,07:00,19:00,,true,false,"
        );
        let row2 = build_nushift_staff_row(&StaffRowInput {
            staff_user_id: "u2".to_string(),
            display_name: "職員B".to_string(),
            main_role: "看護師".to_string(),
            sub_role: "保育士".to_string(),
            employment_type: Some("パート".to_string()),
            weekly_hours: Some("20.0".to_string()),
            daily_hours: Some("4.0".to_string()),
            min_monthly_hours: None,
            max_monthly_hours: None,
            max_weekly_days: Some("4".to_string()),
            max_consecutive_days: Some("3".to_string()),
            earliest_start: Some("09:00".to_string()),
            latest_end: Some("17:00".to_string()),
            has_36_agreement: Some(false),
            variable_working_hours: true,
        });
        // Python: min/max月間は空文字 2 列、その後に週日数・連続日数
        assert_eq!(
            row2,
            "u2,職員B,看護師,保育士,パート,20.0,4.0,,,4,3,09:00,17:00,,false,true,"
        );
    }

    #[test]
    fn preferences_csv_rows_kind_and_paid_leave() {
        // start/end とも空 → 出勤不可
        let r1 = build_nushift_preferences_row(&PreferencesRowInput {
            staff_user_id: "u1".to_string(),
            kind: None,
            target_date: "2026-12-14".to_string(),
            start_time: None,
            end_time: None,
            reason: Some("私事".to_string()),
            is_paid_leave: false,
        });
        assert_eq!(r1, "u1,出勤不可,2026-12-14,,,私事");
        // start/end あり → 希望休
        let r2 = build_nushift_preferences_row(&PreferencesRowInput {
            staff_user_id: "u2".to_string(),
            kind: None,
            target_date: "2026-12-15".to_string(),
            start_time: Some("09:00".to_string()),
            end_time: Some("13:00".to_string()),
            reason: None,
            is_paid_leave: false,
        });
        assert_eq!(r2, "u2,希望休,2026-12-15,09:00,13:00,");
        // 有給（reason 既定）
        let r3 = build_nushift_preferences_row(&PreferencesRowInput {
            staff_user_id: "u3".to_string(),
            kind: None,
            target_date: "2026-12-16".to_string(),
            start_time: None,
            end_time: None,
            reason: None,
            is_paid_leave: true,
        });
        assert_eq!(r3, "u3,出勤不可,2026-12-16,,,有給休暇");
    }

    #[test]
    fn sanitize_csv_cell_escapes_formula_prefixes() {
        assert_eq!(sanitize_csv_cell("=cmd"), "'=cmd");
        assert_eq!(sanitize_csv_cell("+1"), "'+1");
        assert_eq!(sanitize_csv_cell("-1"), "'-1");
        assert_eq!(sanitize_csv_cell("@x"), "'@x");
        assert_eq!(sanitize_csv_cell("普通の文字"), "普通の文字");
    }

    #[test]
    fn csv_line_quotes_fields_with_comma_or_quote() {
        let line = csv_line(&["a,b".to_string(), "say \"hi\"".to_string(), "plain".to_string()]);
        assert_eq!(line, "\"a,b\",\"say \"\"hi\"\"\",plain");
    }

    #[test]
    fn csv_line_quotes_fields_with_newline_or_cr() {
        let line = csv_line(&["line1\nline2".to_string(), "cr\rhere".to_string()]);
        assert_eq!(line, "\"line1\nline2\",\"cr\rhere\"");
    }

    // ---- JSON バインディング smoke ----

    #[test]
    fn json_bindings_roundtrip() {
        let out = shift_ops_age_class_on_json(
            r#"{"target_date": "2026-05-01", "birth_date": "2025-04-01"}"#,
        )
        .unwrap();
        assert!(out.contains("1歳児"));

        let out2 = shift_ops_suggestion_id_json(
            r#"{"suggestion_type": "T", "target_date": "2026-12-14", "action_staff_ids": ["s1"]}"#,
        )
        .unwrap();
        assert!(out2.contains("sg_"));

        let out3 = shift_ops_monthly_holiday_target_json(r#"{"target_month": "2026-12"}"#).unwrap();
        assert!(out3.contains("\"holiday_target\":8"));

        let out4 = shift_ops_compute_plan_diff_json(
            r#"{"existing_cells": [{"staff_user_id": "s1", "target_date": "2026-12-14", "slot_label": "07:00-07:30", "cell_state": "WORK"}], "proposal_cells": []}"#,
        )
        .unwrap();
        assert!(out4.contains("\"removed_count\":1"));

        let out5 = shift_ops_match_staff_patterns_json(
            r#"{"contract": {"earliest_start": "08:00", "latest_end": "18:00"}, "duty_patterns": [{"start_time": "07:00", "end_time": "16:30"}, {"start_time": "08:30", "end_time": "17:30"}]}"#,
        )
        .unwrap();
        assert!(out5.contains("\"matched_indices\":[1]"));

        let out6 = shift_ops_children_csv_json(
            r#"{"rows": [{"child_id": "c1", "name": "A", "age_years": 1, "day": "2026-12-14", "arrive": "08:00", "depart": "16:00", "is_short_time": false, "absent": false}]}"#,
        )
        .unwrap();
        assert!(out6.contains("園児ID"));
    }
}
