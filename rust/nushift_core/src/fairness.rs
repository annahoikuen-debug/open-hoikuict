//! 職員間の「早番・遅番・土曜出勤」の公平性集計（fairness）の Rust 集約。
//!
//! Python 側 `shiftai/fairness.py` の純粋計算部（`block_indices` L83 /
//! `counts` L184 / `spread_stats` L268）を集約する（Phase R4: R4-10）。
//!
//! 区分の定義（いずれも **勤務ブロック** を単位とする。時間帯単位ではない）:
//! * `early`: 勤務ブロックの開始時刻が standard.early_care_window[0] 以下。
//!   勤務パターンが有効なら early 枠との一致を優先して判定する。
//! * `late`: 勤務ブロックの終了時刻が standard.late_care_window[1] 以降。
//! * `saturday`: weekday() == 5（土曜）に出勤した日数。
//!
//! 集計は **週単位**（Python `weekly_periods`: 7 日ずつの重複しない窓）で行う。
//! 配置対象外の職員（`is_placeable=False`）は数えない（Python と同じ）。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::time_util::hhmm_to_minutes;

/// Python `config.WEEKEND_START_WEEKDAY`（土曜 = 5）。
const WEEKEND_START_WEEKDAY: u32 = 5;

/// 公平性を判定する区分のキー（Python `CATEGORIES` と同一）。
pub const CATEGORIES: [&str; 3] = ["early", "late", "saturday"];

/// 区分の日本語見出し（Python `category_label` 等価）。
pub fn category_label(key: &str) -> String {
    match key {
        "early" => "早番".to_string(),
        "late" => "遅番".to_string(),
        "saturday" => "土曜出勤".to_string(),
        other => other.to_string(),
    }
}

/// ISO 日付 "YYYY-MM-DD" → Python `date.weekday()` 相当（月=0 … 日=6）。
fn weekday_of(day: &str) -> u32 {
    let digits: Vec<u32> = day
        .chars()
        .filter_map(|c| c.to_digit(10))
        .collect();
    if digits.len() < 8 {
        return 0;
    }
    let y = digits[0] as i64 * 1000
        + digits[1] as i64 * 100
        + digits[2] as i64 * 10
        + digits[3] as i64;
    let m = digits[4] * 10 + digits[5];
    let d = digits[6] * 10 + digits[7];
    let days = days_from_civil(y, m, d);
    // 1970-01-01 は木曜（Python weekday() = 3）。
    ((days + 3).rem_euclid(7)) as u32
}

/// Howard Hinnant の days_from_civil（1970-01-01 を 0 とする通日）。
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let yy = y - i64::from(m <= 2);
    let era = if yy >= 0 { yy } else { yy - 399 } / 400;
    let yoe = yy - era * 400;
    let mp = i64::from((m + 9) % 12);
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// 週区分（Python `weekly_periods` 等価: 7 日ずつの重複しない窓）。
fn weekly_periods(days: &[String]) -> Vec<Vec<String>> {
    days.chunks(7).map(|c| c.to_vec()).collect()
}

/// 1 日の在勤（勤務+休憩）を連続ブロックごとに (開始添字, 終了添字) で返す
/// （Python `block_indices` 等価。W-B-W は昼休みで分かれて 2 ブロック）。
pub fn block_indices(states: &[CellStateKindF]) -> Vec<(usize, usize)> {
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    for (i, state) in states.iter().enumerate() {
        if *state == CellStateKindF::Off {
            continue;
        }
        if let Some(last) = blocks.last_mut() {
            if i == last.1 + 1 {
                last.1 = i;
                continue;
            }
        }
        blocks.push((i, i));
    }
    blocks
}

/// セル状態（fairness 内部用。gap_analysis と同じ 3 値）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellStateKindF {
    Work,
    Break,
    Off,
}

impl CellStateKindF {
    fn parse(raw: &str) -> CellStateKindF {
        match raw {
            "勤務" | "work" => CellStateKindF::Work,
            "休憩" | "break" => CellStateKindF::Break,
            _ => CellStateKindF::Off,
        }
    }
}

/// Python `Slot` 相当（gap_analysis と同一契約）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct SlotInput {
    pub start: String,
    pub end: String,
}

impl SlotInput {
    fn start_minutes(&self) -> Result<i32, String> {
        hhmm_to_minutes(&self.start)
    }

    /// 終端の分（"00:00" かつ開始>0 なら 1440）。
    fn end_minutes(&self) -> Result<i32, String> {
        let raw = hhmm_to_minutes(&self.end)?;
        let start = hhmm_to_minutes(&self.start)?;
        if raw == 0 && start > 0 {
            Ok(24 * 60)
        } else {
            Ok(raw)
        }
    }

    pub fn label(&self) -> String {
        let end_raw = hhmm_to_minutes(&self.end).unwrap_or(0);
        if end_raw == 0 {
            format!("{}-24:00", self.start)
        } else {
            format!("{}-{}", self.start, self.end)
        }
    }
}

/// 職員 1 名（is_placeable は Python `StaffMember.is_placeable` の結果）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct StaffInput {
    pub staff_id: String,
    #[serde(default)]
    pub roles: Vec<String>,
    #[serde(default)]
    pub is_placeable: Option<bool>,
}

impl StaffInput {
    pub fn placeable(&self) -> bool {
        if let Some(p) = self.is_placeable {
            return p;
        }
        if self.roles.iter().any(|r| r == "保育士") {
            return true;
        }
        if self
            .roles
            .iter()
            .any(|r| r == "調理員" || r == "栄養教諭" || r == "薬剤師")
        {
            return false;
        }
        !self.roles.iter().any(|r| r == "園長・主任（配置対象外）")
    }
}

/// 割当セル 1 件（state は "勤務" / "休憩" / "オフ"）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct AssignmentInput {
    pub staff_id: String,
    pub day: String,
    pub slot_label: String,
    #[serde(default)]
    pub state: String,
}

/// `compute_fairness_counts` の入力。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct FairnessInput {
    pub slots: Vec<SlotInput>,
    pub staff: Vec<StaffInput>,
    #[serde(default)]
    pub assignments: Vec<AssignmentInput>,
    /// 早朝帯（standard.early_care_window 相当、HH:MM ×2）。
    #[serde(default)]
    pub early_care_window: Option<(String, String)>,
    /// 延長帯（standard.late_care_window 相当、HH:MM ×2）。
    #[serde(default)]
    pub late_care_window: Option<(String, String)>,
    /// 勤務パターンの early 窓（開始分, 終了分）。指定時は枠一致を優先。
    #[serde(default)]
    pub early_pattern_window: Option<(i32, i32)>,
    /// 勤務パターンの late 窓（開始分, 終了分）。
    #[serde(default)]
    pub late_pattern_window: Option<(i32, i32)>,
    /// 集計対象日（ISO 日付、省略時はシフトに含まれる日をソート）。
    #[serde(default)]
    pub days: Option<Vec<String>>,
}

/// 職員 1 名の区分回数（Python `FairnessCounts` 相当）。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct FairnessCountsOutput {
    pub staff_id: String,
    /// "early" / "late" / "saturday" → 期間合計。
    pub totals: BTreeMap<String, i64>,
    /// 区分 → 週ごとの回数（7 日窓の順）。
    pub weekly: BTreeMap<String, Vec<i64>>,
}

/// 区分の「職員間レンジ」要約（Python `SpreadStats` 相当）。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct SpreadStatsOutput {
    pub category: String,
    /// 日本語見出し（"早番" / "遅番" / "土曜出勤"）。
    pub label: String,
    /// 週レンジの最大値。
    pub max_spread: i64,
    /// 週レンジの平均。
    pub mean_spread: f64,
    /// 期間全体でもっとも多く割り当てられた回数。
    pub max_count: i64,
    /// 期間全体でもっとも少なく割り当てられた回数。
    pub min_count: i64,
}

fn is_early_block(
    slots: &[SlotInput],
    start: usize,
    end: usize,
    early_boundary: Option<i32>,
    early_window: Option<(i32, i32)>,
) -> bool {
    if let Some((window_start, window_end)) = early_window {
        if slots[start].start_minutes().unwrap_or(0) >= window_start
            && slots[end].end_minutes().unwrap_or(0) <= window_end
        {
            return true;
        }
    }
    match early_boundary {
        Some(boundary) => slots[start].start_minutes().unwrap_or(0) <= boundary,
        None => false,
    }
}

fn is_late_block(
    slots: &[SlotInput],
    start: usize,
    end: usize,
    late_boundary: Option<i32>,
    late_window: Option<(i32, i32)>,
) -> bool {
    if let Some((window_start, window_end)) = late_window {
        if slots[start].start_minutes().unwrap_or(0) >= window_start
            && slots[end].end_minutes().unwrap_or(0) <= window_end
        {
            return true;
        }
    }
    match late_boundary {
        Some(boundary) => slots[end].end_minutes().unwrap_or(0) >= boundary,
        None => false,
    }
}

fn period_index(periods: &[Vec<String>], day: &str) -> Option<usize> {
    periods.iter().position(|w| w.iter().any(|d| d == day))
}

/// 職員ごとの早番・遅番・土曜出勤回数を数える（Python `counts` 等価）。
pub fn compute_fairness_counts(input: &FairnessInput) -> Vec<FairnessCountsOutput> {
    let early_window = input.early_pattern_window;
    let late_window = input.late_pattern_window;
    let early_boundary: Option<i32> = input
        .early_care_window
        .as_ref()
        .and_then(|(s, _)| hhmm_to_minutes(s).ok());
    let late_boundary: Option<i32> = input
        .late_care_window
        .as_ref()
        .and_then(|(_, e)| hhmm_to_minutes(e).ok());

    // (staff_id, day, slot_label) → 状態。
    let mut lookup: BTreeMap<(String, String, String), CellStateKindF> = BTreeMap::new();
    let mut shift_days: BTreeSet<String> = BTreeSet::new();
    for a in &input.assignments {
        lookup.insert(
            (a.staff_id.clone(), a.day.clone(), a.slot_label.clone()),
            CellStateKindF::parse(&a.state),
        );
        shift_days.insert(a.day.clone());
    }

    let days: Vec<String> = match &input.days {
        Some(d) => {
            let mut v = d.clone();
            v.sort();
            v
        }
        None => shift_days.into_iter().collect(),
    };
    let periods = weekly_periods(&days);

    let mut out = Vec::new();
    for member in input.staff.iter().filter(|m| m.placeable()) {
        let sid = &member.staff_id;
        let mut totals: BTreeMap<String, i64> = BTreeMap::new();
        let mut weekly: BTreeMap<String, Vec<i64>> = BTreeMap::new();
        for key in CATEGORIES {
            totals.insert(key.to_string(), 0);
            weekly.insert(key.to_string(), vec![0; periods.len()]);
        }
        for day in &days {
            let mut states: Vec<CellStateKindF> = Vec::with_capacity(input.slots.len());
            for sl in &input.slots {
                states.push(
                    lookup
                        .get(&(sid.clone(), day.clone(), sl.label()))
                        .copied()
                        .unwrap_or(CellStateKindF::Off),
                );
            }
            if !states.contains(&CellStateKindF::Work) {
                continue;
            }
            let index = period_index(&periods, day);
            for (start, end) in block_indices(&states) {
                if is_early_block(&input.slots, start, end, early_boundary, early_window) {
                    *totals.get_mut("early").unwrap() += 1;
                    if let Some(i) = index {
                        weekly.get_mut("early").unwrap()[i] += 1;
                    }
                }
                if is_late_block(&input.slots, start, end, late_boundary, late_window) {
                    *totals.get_mut("late").unwrap() += 1;
                    if let Some(i) = index {
                        weekly.get_mut("late").unwrap()[i] += 1;
                    }
                }
            }
            if weekday_of(day) == WEEKEND_START_WEEKDAY {
                *totals.get_mut("saturday").unwrap() += 1;
                if let Some(i) = index {
                    weekly.get_mut("saturday").unwrap()[i] += 1;
                }
            }
        }
        out.push(FairnessCountsOutput {
            staff_id: sid.clone(),
            totals,
            weekly,
        });
    }
    out
}

/// ある区分の「職員間レンジ」（週ごとの最大−最小）の要約を返す
/// （Python `spread_stats` 等価。職員が 1 名以下ならレンジ 0）。
pub fn compute_spread_stats(tally: &[FairnessCountsOutput], category: &str) -> SpreadStatsOutput {
    if tally.is_empty() {
        return SpreadStatsOutput {
            category: category.to_string(),
            label: category_label(category),
            max_spread: 0,
            mean_spread: 0.0,
            max_count: 0,
            min_count: 0,
        };
    }
    let weeks = tally
        .iter()
        .map(|e| e.weekly.get(category).map(|v| v.len()).unwrap_or(0))
        .max()
        .unwrap_or(0);
    let mut spreads: Vec<i64> = Vec::new();
    for w in 0..weeks {
        let values: Vec<i64> = tally
            .iter()
            .filter(|e| w < e.weekly.get(category).map(|v| v.len()).unwrap_or(0))
            .map(|e| e.weekly.get(category).unwrap()[w])
            .collect();
        if values.is_empty() {
            spreads.push(0);
        } else {
            spreads.push(values.iter().max().copied().unwrap_or(0) - values.iter().min().copied().unwrap_or(0));
        }
    }
    let all_counts: Vec<i64> = tally
        .iter()
        .map(|e| e.totals.get(category).copied().unwrap_or(0))
        .collect();
    let max_count = all_counts.iter().max().copied().unwrap_or(0);
    let min_count = all_counts.iter().min().copied().unwrap_or(0);
    let mean_spread = if spreads.is_empty() {
        0.0
    } else {
        (spreads.iter().sum::<i64>() as f64 / spreads.len() as f64 * 100.0).round() / 100.0
    };
    SpreadStatsOutput {
        category: category.to_string(),
        label: category_label(category),
        max_spread: spreads.iter().max().copied().unwrap_or(0),
        mean_spread,
        max_count,
        min_count,
    }
}

use std::collections::BTreeSet;

#[cfg(test)]
mod tests {
    use super::*;

    const MON: &str = "2026-12-14"; // 月
    const SAT: &str = "2026-12-19"; // 土
    const SUN: &str = "2026-12-20"; // 日

    fn slot(start: &str, end: &str) -> SlotInput {
        SlotInput {
            start: start.to_string(),
            end: end.to_string(),
        }
    }

    fn staff(sid: &str) -> StaffInput {
        StaffInput {
            staff_id: sid.to_string(),
            roles: vec!["保育士".to_string()],
            is_placeable: Some(true),
        }
    }

    fn assignment(sid: &str, day: &str, label: &str, state: &str) -> AssignmentInput {
        AssignmentInput {
            staff_id: sid.to_string(),
            day: day.to_string(),
            slot_label: label.to_string(),
            state: state.to_string(),
        }
    }

    #[test]
    fn weekday_of_matches_python() {
        // 2026-12-14 は月曜（0）、2026-12-19 は土曜（5）、2026-12-20 は日曜（6）
        assert_eq!(weekday_of(MON), 0);
        assert_eq!(weekday_of(SAT), 5);
        assert_eq!(weekday_of(SUN), 6);
        assert_eq!(weekday_of("2024-01-01"), 0); // 月曜
        assert_eq!(weekday_of("1970-01-01"), 3); // 木曜
    }

    #[test]
    fn block_indices_splits_on_off() {
        let states = vec![
            CellStateKindF::Work,
            CellStateKindF::Work,
            CellStateKindF::Off,
            CellStateKindF::Break,
            CellStateKindF::Work,
        ];
        assert_eq!(block_indices(&states), vec![(0, 1), (3, 4)]);
        assert!(block_indices(&[]).is_empty());
    }

    #[test]
    fn counts_early_late_saturday() {
        let slots = vec![
            slot("07:00", "07:30"),
            slot("07:30", "08:00"),
            slot("08:00", "08:30"),
        ];
        let assignments = vec![
            assignment("a", MON, "07:00-07:30", "勤務"),
            assignment("a", MON, "07:30-08:00", "勤務"),
            assignment("a", MON, "08:00-08:30", "勤務"),
            assignment("b", SAT, "08:00-08:30", "勤務"),
            assignment("b", SUN, "08:00-08:30", "勤務"), // 日曜は土曜に数えない
        ];
        let input = FairnessInput {
            slots,
            staff: vec![staff("a"), staff("b")],
            assignments,
            early_care_window: Some(("07:00".to_string(), "09:00".to_string())),
            late_care_window: Some(("18:00".to_string(), "19:00".to_string())),
            early_pattern_window: None,
            late_pattern_window: None,
            days: Some(vec![MON.to_string(), SAT.to_string(), SUN.to_string()]),
        };
        let tally = compute_fairness_counts(&input);
        assert_eq!(tally.len(), 2);
        let a = &tally[0];
        assert_eq!(a.totals["early"], 1); // 1 ブロック（連続在勤）
        assert_eq!(a.totals["late"], 0);
        assert_eq!(a.totals["saturday"], 0);
        let b = &tally[1];
        assert_eq!(b.totals["saturday"], 1); // 日曜は数えない
        // 08:00 開始ブロックは early 境界（07:00）以下でないので early には数えない
        assert_eq!(b.totals["early"], 0);
        assert_eq!(b.totals["late"], 0);
    }

    #[test]
    fn counts_non_placeable_excluded() {
        let slots = vec![slot("07:00", "07:30")];
        let assignments = vec![assignment("cook", MON, "07:00-07:30", "勤務")];
        let input = FairnessInput {
            slots,
            staff: vec![StaffInput {
                staff_id: "cook".to_string(),
                roles: vec!["調理員".to_string()],
                is_placeable: None,
            }],
            assignments,
            early_care_window: Some(("07:00".to_string(), "09:00".to_string())),
            late_care_window: None,
            early_pattern_window: None,
            late_pattern_window: None,
            days: None,
        };
        let tally = compute_fairness_counts(&input);
        assert!(tally.is_empty());
    }

    #[test]
    fn counts_pattern_window_takes_priority() {
        let slots = vec![slot("07:00", "07:30"), slot("07:30", "08:00")];
        let assignments = vec![
            assignment("a", MON, "07:00-07:30", "勤務"),
            assignment("a", MON, "07:30-08:00", "勤務"),
        ];
        let input = FairnessInput {
            slots,
            staff: vec![staff("a")],
            assignments,
            early_care_window: Some(("08:00".to_string(), "09:00".to_string())), // 境界不一致
            late_care_window: None,
            early_pattern_window: Some((7 * 60, 8 * 60)), // 07:00-08:00 枠に一致
            late_pattern_window: None,
            days: Some(vec![MON.to_string()]),
        };
        let tally = compute_fairness_counts(&input);
        assert_eq!(tally[0].totals["early"], 1);
    }

    #[test]
    fn spread_stats_range_across_staff() {
        let mut w_a: BTreeMap<String, Vec<i64>> = BTreeMap::new();
        w_a.insert("early".to_string(), vec![5, 1]);
        let mut t_a: BTreeMap<String, i64> = BTreeMap::new();
        t_a.insert("early".to_string(), 6);
        let mut w_b: BTreeMap<String, Vec<i64>> = BTreeMap::new();
        w_b.insert("early".to_string(), vec![2, 4]);
        let mut t_b: BTreeMap<String, i64> = BTreeMap::new();
        t_b.insert("early".to_string(), 6);
        let tally = vec![
            FairnessCountsOutput {
                staff_id: "a".to_string(),
                totals: t_a,
                weekly: w_a,
            },
            FairnessCountsOutput {
                staff_id: "b".to_string(),
                totals: t_b,
                weekly: w_b,
            },
        ];
        let stats = compute_spread_stats(&tally, "early");
        assert_eq!(stats.category, "early");
        assert_eq!(stats.label, "早番");
        // 週1: |5-2|=3、週2: |1-4|=3
        assert_eq!(stats.max_spread, 3);
        assert_eq!(stats.mean_spread, 3.0);
        assert_eq!(stats.max_count, 6);
        assert_eq!(stats.min_count, 6);
    }

    #[test]
    fn spread_stats_empty_tally() {
        let stats = compute_spread_stats(&[], "late");
        assert_eq!(stats.max_spread, 0);
        assert_eq!(stats.mean_spread, 0.0);
        assert_eq!(stats.max_count, 0);
        assert_eq!(stats.min_count, 0);
        assert_eq!(stats.label, "遅番");
    }

    #[test]
    fn spread_stats_single_staff_is_zero_range() {
        let mut w: BTreeMap<String, Vec<i64>> = BTreeMap::new();
        w.insert("saturday".to_string(), vec![3, 1]);
        let mut t: BTreeMap<String, i64> = BTreeMap::new();
        t.insert("saturday".to_string(), 4);
        let tally = vec![FairnessCountsOutput {
            staff_id: "a".to_string(),
            totals: t,
            weekly: w,
        }];
        let stats = compute_spread_stats(&tally, "saturday");
        assert_eq!(stats.max_spread, 0);
        assert_eq!(stats.mean_spread, 0.0);
        assert_eq!(stats.max_count, 4);
        assert_eq!(stats.min_count, 4);
        assert_eq!(stats.label, "土曜出勤");
    }

    #[test]
    fn weekly_period_chunking_matches_python() {
        let days: Vec<String> = (1..=8)
            .map(|d| format!("2026-12-{:02}", d))
            .collect();
        let periods = weekly_periods(&days);
        assert_eq!(periods.len(), 2);
        assert_eq!(periods[0].len(), 7);
        assert_eq!(periods[1].len(), 1);
    }
}
