//! 過不足分析（gap_analysis）の Rust 集約。
//!
//! Python 側 `shiftai/gap_analysis.py` の純粋計算部（`analyze_gap` L233 /
//! `check_violations` L422 のうち法定・契約系 / `aggregate_violations` L1213）を
//! 集約する（Phase R4: R4-08 / R4-09）。UI 向けの日本語メッセージも Python と
//! 同一文を生成する（等価テストで文字列一致を見るため）。
//!
//! 入力は JSON 境界用のフラットな構造体（`serde`）。時間はすべて `"HH:MM"`
//! 文字列または分数（i32）、日は ISO `YYYY-MM-DD` 文字列で受ける。
//! 「終端 00:00」は Python `Slot` と同じく 24:00（1440 分）として扱う。
//!
//! Python 側との定数対応:
//! - `FLOAT_TOLERANCE = 1e-6`（config.py L81）
//! - `BAND_TOLERANCE_HOURS = 0.25`（statutory_rules.py L23）
//! - `STATUTORY_WEEKLY_WORK_HOURS = 44`（statutory_rules.py L14、社内目安）
//! - `STATUTORY_MIN_REST_HOURS = 11`（statutory_rules.py L18）
//! - `STATUTORY_LONG_SHIFT_MINUTES = 360`（statutory_rules.py L21）
//! - `BREAK_CONCURRENT_SHARE = 0.25`（config.py L77）
//! - `WEEKLY_WINDOW_DAYS = 7`（config.py L114）
//! - `_MONTHLY_WARNING_MIN_DAYS = 5`（gap_analysis.py L1168）

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::rules::{daily_cap_minutes as statutory_daily_cap_minutes, required_break_minutes};
use crate::time_util::hhmm_to_minutes;

/// Python `config.FLOAT_TOLERANCE`。
const FLOAT_TOLERANCE: f64 = 1e-6;
/// Python `statutory_rules.BAND_TOLERANCE_HOURS`。
const BAND_TOLERANCE_HOURS: f64 = 0.25;
/// Python `statutory_rules.STATUTORY_WEEKLY_WORK_HOURS`（社内目安 44 時間）。
const STATUTORY_WEEKLY_WORK_HOURS: f64 = 44.0;
/// Python `statutory_rules.STATUTORY_MIN_REST_HOURS`。
const STATUTORY_MIN_REST_HOURS: f64 = 11.0;
/// Python `statutory_rules.STATUTORY_LONG_SHIFT_MINUTES`（6 時間）。
const STATUTORY_LONG_SHIFT_MINUTES: i32 = 6 * 60;
/// Python `config.BREAK_CONCURRENT_SHARE`。
const BREAK_CONCURRENT_SHARE: f64 = 0.25;
/// Python `domain.WEEKLY_WINDOW_DAYS`。
const WEEKLY_WINDOW_DAYS: usize = 7;
/// Python `gap_analysis._MONTHLY_WARNING_MIN_DAYS`。
const MONTHLY_WARNING_MIN_DAYS: i64 = 5;
/// Python `config.DEFAULT_BREAK_MINUTES`。
const DEFAULT_BREAK_MINUTES: i64 = 60;
/// Python `config.DEFAULT_MAX_WORK_BLOCKS`。
const DEFAULT_MAX_WORK_BLOCKS: i64 = 2;
/// Python `config.DEFAULT_SEI_MIN_DAILY_HOURS`。
const DEFAULT_SEI_MIN_DAILY_HOURS: f64 = 4.0;
/// Python `config.DEFAULT_SEI_MAX_DAILY_HOURS`。
const DEFAULT_SEI_MAX_DAILY_HOURS: f64 = 8.0;
/// Python `statutory_rules.STATUTORY_DAILY_WORK_HOURS`（時間）。
const STATUTORY_DAILY_WORK_HOURS: f64 = 8.0;

/// 日付（YYYY-MM-DD）を 8 桁の yyyymmdd にして順序比較できるようにする。
fn day_key(day: &str) -> i64 {
    let digits: String = day.chars().filter(|c| c.is_ascii_digit()).collect();
    digits.parse::<i64>().unwrap_or(0)
}

fn trunc2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn trunc4(value: f64) -> f64 {
    (value * 10000.0).round() / 10000.0
}

// ============================================================================
// 入力契約（JSON 境界）
// ============================================================================

/// Python `Slot` 相当（label は Python と同一形式で受ける）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct SlotInput {
    /// 開始 "HH:MM"。
    pub start: String,
    /// 終了 "HH:MM"（"00:00" は 24:00 として扱う）。
    pub end: String,
}

impl SlotInput {
    fn start_minutes(&self) -> Result<i32, String> {
        hhmm_to_minutes(&self.start)
    }

    /// 終端の分（Python `Slot.end_minutes` 等価: "00:00" かつ開始>0 なら 1440）。
    fn end_minutes(&self) -> Result<i32, String> {
        let raw = hhmm_to_minutes(&self.end)?;
        let start = hhmm_to_minutes(&self.start)?;
        if raw == 0 && start > 0 {
            Ok(24 * 60)
        } else {
            Ok(raw)
        }
    }

    fn minutes(&self) -> Result<i32, String> {
        Ok(self.end_minutes()? - self.start_minutes()?)
    }

    /// Python `Slot.label` と同一形式（"07:00-07:30" / "23:30-24:00"）。
    pub fn label(&self) -> String {
        let end_raw = hhmm_to_minutes(&self.end).unwrap_or(0);
        if end_raw == 0 {
            format!("{}-24:00", self.start)
        } else {
            format!("{}-{}", self.start, self.end)
        }
    }

    /// Python `slot.overlaps(start, end)` 等価（[start, end) 半開区間）。
    fn overlaps(&self, start: i32, end: i32) -> Result<bool, String> {
        let s_start = self.start_minutes()?;
        let s_end = self.end_minutes()?;
        let o_end = if end == 0 { 24 * 60 } else { end };
        Ok(s_start < o_end && start < s_end)
    }
}

/// Python `Requirement` の必要人数部分（Rust 側では不要項目を省く）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct RequirementRowInput {
    /// ISO 日付 "YYYY-MM-DD"。
    pub day: String,
    pub slot: SlotInput,
    /// 必要人員。
    #[serde(default)]
    pub needed_staff: i64,
    /// 必要保育士数。
    #[serde(default)]
    pub needed_qualified: i64,
    /// 時間帯区分（"通常保育" / "保育標準時間" / "早朝保育" / "延長保育" /
    /// "延長保育（緩和措置なし）"）。空なら "通常保育"。
    #[serde(default)]
    pub slot_kind: Option<String>,
    /// 必須要件か（既定 true）。
    #[serde(default = "default_true")]
    pub is_binding: bool,
}

fn default_true() -> bool {
    true
}

/// Python `StaffMember` のうち判定に使う部分。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct StaffInput {
    pub staff_id: String,
    /// 職種一覧（"保育士" / "看護師" / "調理員" 等）。
    #[serde(default)]
    pub roles: Vec<String>,
    /// 保育室に配置できる職種か（Python `is_placeable` の結果を渡す）。
    /// 省略時は Rust 側で NON_PLACING_ROLES 相当から推定する。
    #[serde(default)]
    pub is_placeable: Option<bool>,
}

impl StaffInput {
    /// Python `StaffMember.is_placeable` 等価（保育士 or 配置対象外職種なし or 園長補助）。
    /// 調理員・栄養教諭・薬剤師は配置対象外。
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

/// セル状態（勤務 / 休憩）。Python `CellState` の値は "勤務" / "休憩" / "オフ"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellStateKind {
    Work,
    Break,
    Off,
}

impl CellStateKind {
    fn parse(raw: &str) -> CellStateKind {
        match raw {
            "勤務" | "work" => CellStateKind::Work,
            "休憩" | "break" => CellStateKind::Break,
            _ => CellStateKind::Off,
        }
    }
}

/// 割当セル 1 件（Python `ShiftAssignment` 相当）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct AssignmentInput {
    pub staff_id: String,
    /// ISO 日付。
    pub day: String,
    /// Python `Slot.label` と同一形式。
    pub slot_label: String,
    /// "勤務" / "休憩" / "オフ"（空はオフ扱い）。
    #[serde(default)]
    pub state: String,
}

/// 職員契約 1 件（Python `Contract` のうち判定に使う部分）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct ContractInput {
    /// 週契約時間（時間）。
    #[serde(default = "default_weekly")]
    pub weekly_hours: f64,
    /// 1 日契約時間（時間）。
    #[serde(default = "default_daily")]
    pub daily_hours: f64,
    /// 雇用形態（"正職員" / "パート" / "契約社員" / "アルバイト"）。
    #[serde(default)]
    pub employment_type: Option<String>,
    #[serde(default)]
    pub min_monthly_hours: f64,
    #[serde(default = "default_max_monthly")]
    pub max_monthly_hours: f64,
    /// 週最大出勤日数（0 = 上限なし）。
    #[serde(default = "default_max_weekly_days")]
    pub max_weekly_days: i32,
    /// 最大連続勤務日数（0 = 上限なし）。
    #[serde(default = "default_max_consecutive")]
    pub max_consecutive_days: i32,
    /// 勤務間休息（時間）。既定 11。
    #[serde(default = "default_rest_hours")]
    pub min_rest_hours: f64,
    #[serde(default = "default_earliest_start")]
    pub earliest_start: String,
    #[serde(default = "default_latest_end")]
    pub latest_end: String,
    #[serde(default = "default_true")]
    pub overtime_allowed: bool,
    #[serde(default = "default_true")]
    pub has_36_agreement: bool,
    #[serde(default)]
    pub variable_working_hours: bool,
    #[serde(default)]
    pub min_daily_hours: Option<f64>,
    #[serde(default)]
    pub max_daily_hours: Option<f64>,
    /// 職員個別の休憩時間（分）。未指定なら施設設定・基準値を使う。
    #[serde(default)]
    pub break_minutes: Option<i64>,
    /// 1 日最大勤務ブロック数。未指定なら施設設定・既定 2。
    #[serde(default)]
    pub max_work_blocks_per_day: Option<i64>,
}

fn default_weekly() -> f64 {
    40.0
}

fn default_daily() -> f64 {
    8.0
}

fn default_max_monthly() -> f64 {
    200.0
}

fn default_max_weekly_days() -> i32 {
    5
}

fn default_max_consecutive() -> i32 {
    5
}

fn default_rest_hours() -> f64 {
    STATUTORY_MIN_REST_HOURS
}

fn default_earliest_start() -> String {
    "06:00".to_string()
}

fn default_latest_end() -> String {
    "22:00".to_string()
}

/// 職員の希望（Python `StaffPreferences` のうち判定に使う部分）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct PreferencesInput {
    /// 希望休（day + start/end の HH:MM）。
    #[serde(default)]
    pub unavailable: Vec<UnavailabilityInput>,
    #[serde(default)]
    pub avoid_early: bool,
    #[serde(default)]
    pub avoid_late: bool,
    #[serde(default = "default_max_early")]
    pub max_early_shifts: i64,
    #[serde(default = "default_max_early")]
    pub max_late_shifts: i64,
}

fn default_max_early() -> i64 {
    4
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct UnavailabilityInput {
    /// ISO 日付。
    pub day: String,
    #[serde(default = "default_day_start")]
    pub start: String,
    #[serde(default = "default_day_end")]
    pub end: String,
}

fn default_day_start() -> String {
    "00:00".to_string()
}

fn default_day_end() -> String {
    "23:59".to_string()
}

/// 園設定（Python `FacilitySettings` のうち判定に使う部分）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct FacilitySettingsInput {
    #[serde(default = "default_facility_name")]
    pub facility_name: String,
    #[serde(default = "default_day_open")]
    pub day_open: String,
    #[serde(default = "default_day_close")]
    pub day_close: String,
    /// 休園日（ISO 日付の配列）。
    #[serde(default)]
    pub closed_days: Vec<String>,
    /// 園の標準休憩時間（分）。
    #[serde(default = "default_break_minutes")]
    pub break_minutes: i64,
    #[serde(default = "default_sei_min")]
    pub sei_min_daily_hours: f64,
    #[serde(default = "default_sei_max")]
    pub sei_max_daily_hours: f64,
    /// 1 日最大勤務ブロック数（既定 2）。
    #[serde(default = "default_max_blocks")]
    pub max_work_blocks_per_day: i64,
    #[serde(default)]
    pub use_variable_working_hours: bool,
}

fn default_facility_name() -> String {
    "あさひ保育園".to_string()
}

fn default_day_open() -> String {
    "07:15".to_string()
}

fn default_day_close() -> String {
    "19:30".to_string()
}

fn default_break_minutes() -> i64 {
    DEFAULT_BREAK_MINUTES
}

fn default_sei_min() -> f64 {
    DEFAULT_SEI_MIN_DAILY_HOURS
}

fn default_sei_max() -> f64 {
    DEFAULT_SEI_MAX_DAILY_HOURS
}

fn default_max_blocks() -> i64 {
    DEFAULT_MAX_WORK_BLOCKS
}

impl Default for FacilitySettingsInput {
    fn default() -> Self {
        FacilitySettingsInput {
            facility_name: default_facility_name(),
            day_open: default_day_open(),
            day_close: default_day_close(),
            closed_days: Vec::new(),
            break_minutes: default_break_minutes(),
            sei_min_daily_hours: default_sei_min(),
            sei_max_daily_hours: default_sei_max(),
            max_work_blocks_per_day: default_max_blocks(),
            use_variable_working_hours: false,
        }
    }
}

/// 看護師を「必要保育士数」に数える方針（Python `StaffingStandard` の該当項目）。
#[derive(Debug, Clone, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub struct QualifiedPolicyInput {
    /// 看護師を比率の分子に含める（人数上限なし）。
    #[serde(default)]
    pub nurse_in_extra_roles: bool,
    /// みなし保育士の上限人数（0 = 数えない）。
    #[serde(default)]
    pub nurse_as_qualified_cap: i64,
}

/// `analyze_gap` / `check_violations` の共通入力。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct GapAnalysisInput {
    /// 必要人員行（全日分。day 順にソートして使う）。
    pub requirements: Vec<RequirementRowInput>,
    /// 全スロット（label 形式で判定するため重複分は無視）。
    pub slots: Vec<SlotInput>,
    pub staff: Vec<StaffInput>,
    #[serde(default)]
    pub assignments: Vec<AssignmentInput>,
    /// staff_id → 希望。
    #[serde(default)]
    pub preferences: BTreeMap<String, PreferencesInput>,
    /// staff_id → 契約。
    #[serde(default)]
    pub contracts: BTreeMap<String, ContractInput>,
    #[serde(default)]
    pub settings: FacilitySettingsInput,
    #[serde(default)]
    pub qualified_policy: QualifiedPolicyInput,
    /// 契約勤務時間判定の対象日数。None は requirements の日数。
    #[serde(default)]
    pub period_days: Option<i64>,
    /// 早朝帯の判定に使う窗口（HH:MM ×2）。未指定なら早朝判定しない。
    #[serde(default)]
    pub early_care_window: Option<(String, String)>,
    /// 延長帯の判定に使う窗口（HH:MM ×2）。未指定なら延長判定しない。
    #[serde(default)]
    pub late_care_window: Option<(String, String)>,
}

impl GapAnalysisInput {
    /// テスト用の最小入力（全フィールド既定値）。
    #[cfg(test)]
    pub fn minimal() -> Self {
        GapAnalysisInput {
            requirements: Vec::new(),
            slots: Vec::new(),
            staff: Vec::new(),
            assignments: Vec::new(),
            preferences: BTreeMap::new(),
            contracts: BTreeMap::new(),
            settings: FacilitySettingsInput::default(),
            qualified_policy: QualifiedPolicyInput::default(),
            period_days: None,
            early_care_window: None,
            late_care_window: None,
        }
    }
}

// ============================================================================
// R4-08: analyze_gap
// ============================================================================

/// 1 日・1 時間帯の過不足（Python `SlotGap` 相当）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct SlotGapOutput {
    /// ISO 日付。
    pub day: String,
    /// Python `Slot.label` 形式。
    pub slot_label: String,
    pub slot_start: String,
    pub slot_end: String,
    /// 時間帯区分（日本語値）。
    pub slot_kind: String,
    pub needed_staff: i64,
    pub needed_qualified: i64,
    pub actual_staff: i64,
    pub actual_qualified: i64,
    pub overstaff: i64,
    pub is_binding: bool,
    pub is_shortfall: bool,
    pub is_qualified_shortfall: bool,
    pub is_shortfall_critical: bool,
    pub is_qualified_shortfall_critical: bool,
    pub shortfall_staff: i64,
    pub shortfall_qualified: i64,
    /// 時間帯の長さ（時間）。
    pub hours: f64,
}

/// 日別サマリー（Python `daily_summary` の辞書と同じキー）。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct DailySummaryOutput {
    /// 必要人員時間。
    pub required_hours: f64,
    /// 配置人員時間。
    pub planned_hours: f64,
    /// 必要保育士数時間。
    pub required_qualified_hours: f64,
    /// 配置保育士数時間。
    pub planned_qualified_hours: f64,
    /// 不足時間。
    pub shortfall_hours: f64,
    /// 過不足時間。
    pub gap_hours: f64,
    /// 不足時間帯数。
    pub shortfall_slots: i64,
    /// 不足保育士時間帯数。
    pub qualified_shortfall_slots: i64,
}

/// `analyze_gap` の出力（Python `GapReport` の数値部分）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct GapReportOutput {
    pub gaps: Vec<SlotGapOutput>,
    pub total_shortfall_slots: i64,
    pub total_shortfall_hours: f64,
    pub total_overstaff_hours: f64,
    pub coverage_ratio: f64,
    /// 最大不足日の ISO 文字列（不足なしは null）。
    pub worst_day: Option<String>,
    /// ISO 日付 → 日別サマリー。
    pub daily_summary: BTreeMap<String, DailySummaryOutput>,
    pub total_qualified_shortfall_hours: f64,
    pub total_required_hours: f64,
    pub total_planned_hours: f64,
}

/// 必要人員と実際の配置を時間帯ごとに比較する（Python `analyze_gap` 等価）。
pub fn analyze_gap(input: &GapAnalysisInput) -> GapReportOutput {
    // セル状態ルックアップ: (staff_id, day, slot_label) → 状態。
    let mut lookup: BTreeMap<(String, String, String), CellStateKind> = BTreeMap::new();
    for a in &input.assignments {
        lookup.insert(
            (a.staff_id.clone(), a.day.clone(), a.slot_label.clone()),
            CellStateKind::parse(&a.state),
        );
    }

    // 「必要保育士数」を満たす職員 ID（Python `_qualified_ids` 等価）。
    let qualified = qualified_id_set(&input.staff, &input.qualified_policy);

    // requirements を日付順に。
    let mut rows_by_day: BTreeMap<String, Vec<&RequirementRowInput>> = BTreeMap::new();
    for r in &input.requirements {
        rows_by_day.entry(r.day.clone()).or_default().push(r);
    }

    let mut gaps: Vec<SlotGapOutput> = Vec::new();
    let mut shortfall_slots: i64 = 0;
    let mut shortfall_hours = 0.0;
    let mut qualified_shortfall_hours = 0.0;
    let mut overstaff_hours = 0.0;
    let mut required_hours = 0.0;
    let mut planned_hours = 0.0;
    let mut covered = 0.0;
    let mut daily: BTreeMap<String, DailySummaryOutput> = BTreeMap::new();

    for (day, rows_all) in &rows_by_day {
        if rows_all.is_empty() {
            continue;
        }
        let mut acc = DailySummaryOutput::default();
        // 同一スロット行を 1 回だけ処理（Python の seen 集合と同じ）。
        // スロットの順序は Python 側 RequirementTable の行順（slots 順）に合わせ、
        // 開始時刻順にソートしておく。
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut ordered: Vec<&&RequirementRowInput> = rows_all.iter().collect();
        ordered.sort_by(|a, b| {
            let a_start = a.slot.start_minutes().unwrap_or(0);
            let b_start = b.slot.start_minutes().unwrap_or(0);
            a_start
                .cmp(&b_start)
                .then_with(|| a.slot.label().cmp(&b.slot.label()))
        });
        for row in ordered {
            let label = row.slot.label();
            if seen.contains(&label) {
                continue;
            }
            seen.insert(label.clone());

            // Python `_binding_rows`: そのスロットの必須行だけを集める。
            // 必須行がなければ（祝日など）全行を使う。
            let binding: Vec<&&RequirementRowInput> = rows_all
                .iter()
                .filter(|r| {
                    r.slot.label() == label && r.is_binding
                })
                .collect();
            let rows: Vec<&&RequirementRowInput> = if binding.is_empty() {
                rows_all
                    .iter()
                    .filter(|r| r.slot.label() == label)
                    .collect()
            } else {
                binding
            };
            let is_binding = rows_all
                .iter()
                .any(|r| r.slot.label() == label && r.is_binding);

            let need_all: i64 = rows.iter().map(|r| r.needed_staff).sum();
            let need_q: i64 = rows.iter().map(|r| r.needed_qualified).sum();

            let mut actual = 0i64;
            let mut actual_q = 0i64;
            for s in &input.staff {
                if !s.placeable() {
                    // 園長・主任・調理員などは保育基準の人数に計上しない。
                    continue;
                }
                let state = lookup
                    .get(&(s.staff_id.clone(), day.clone(), label.clone()))
                    .copied()
                    .unwrap_or(CellStateKind::Off);
                if state == CellStateKind::Work {
                    actual += 1;
                    if qualified.contains(&s.staff_id) {
                        actual_q += 1;
                    }
                }
            }
            let over = (actual - need_all).max(0);
            let hours = row.slot.minutes().unwrap_or(0) as f64 / 60.0;
            let gap = SlotGapOutput {
                day: day.clone(),
                slot_label: label.clone(),
                slot_start: row.slot.start.clone(),
                slot_end: row.slot.end.clone(),
                slot_kind: rows
                    .first()
                    .and_then(|r| r.slot_kind.clone())
                    .unwrap_or_else(|| "通常保育".to_string()),
                needed_staff: need_all,
                needed_qualified: need_q,
                actual_staff: actual,
                actual_qualified: actual_q,
                overstaff: over,
                is_binding,
                is_shortfall: actual < need_all,
                is_qualified_shortfall: actual_q < need_q,
                is_shortfall_critical: is_binding && actual < need_all,
                is_qualified_shortfall_critical: is_binding && actual_q < need_q,
                shortfall_staff: (need_all - actual).max(0),
                shortfall_qualified: (need_q - actual_q).max(0),
                hours,
            };
            required_hours += need_all as f64 * hours;
            planned_hours += actual as f64 * hours;
            covered += (actual.min(need_all)) as f64 * hours;
            if gap.is_shortfall {
                shortfall_slots += 1;
                shortfall_hours += gap.shortfall_staff as f64 * hours;
            }
            if gap.is_qualified_shortfall {
                qualified_shortfall_hours += gap.shortfall_qualified as f64 * hours;
            }
            overstaff_hours += over as f64 * hours;
            acc.required_hours += need_all as f64 * hours;
            acc.planned_hours += actual as f64 * hours;
            acc.required_qualified_hours += need_q as f64 * hours;
            acc.planned_qualified_hours += actual_q as f64 * hours;
            if gap.is_shortfall {
                acc.shortfall_slots += 1;
                acc.shortfall_hours += gap.shortfall_staff as f64 * hours;
            }
            if gap.is_qualified_shortfall {
                acc.qualified_shortfall_slots += 1;
            }
            acc.gap_hours += (actual - need_all).abs() as f64 * hours;
            gaps.push(gap);
        }
        daily.insert(day.clone(), acc);
    }

    // worst_day: (不足時間, 不足時間帯数) の辞書順最大（Python と同じタプル比較）。
    let mut worst_day: Option<String> = None;
    let mut worst_key = (0.0_f64, 0_i64);
    for (d, acc) in &daily {
        let key = (acc.shortfall_hours, acc.shortfall_slots);
        if key > worst_key {
            worst_key = key;
            worst_day = Some(d.clone());
        }
    }

    GapReportOutput {
        gaps,
        total_shortfall_slots: shortfall_slots,
        total_shortfall_hours: trunc2(shortfall_hours),
        total_overstaff_hours: trunc2(overstaff_hours),
        coverage_ratio: if required_hours > 0.0 {
            trunc4(covered / required_hours)
        } else {
            1.0
        },
        worst_day,
        daily_summary: daily,
        total_qualified_shortfall_hours: trunc2(qualified_shortfall_hours),
        total_required_hours: trunc2(required_hours),
        total_planned_hours: trunc2(planned_hours),
    }
}

/// 「必要保育士数」を満たす職員 ID 集合（Python `domain.qualified_ids` 等価）。
fn qualified_id_set(staff: &[StaffInput], policy: &QualifiedPolicyInput) -> BTreeSet<String> {
    let mut ids: BTreeSet<String> = BTreeSet::new();
    for s in staff {
        if s.roles.iter().any(|r| r == "保育士") {
            ids.insert(s.staff_id.clone());
        }
    }
    if policy.nurse_as_qualified_cap <= 0 && !policy.nurse_in_extra_roles {
        return ids;
    }
    let mut nurses: Vec<String> = staff
        .iter()
        .filter(|s| s.roles.iter().any(|r| r == "看護師"))
        .map(|s| s.staff_id.clone())
        .collect();
    nurses.sort();
    if policy.nurse_in_extra_roles {
        ids.extend(nurses);
    } else {
        ids.extend(nurses.into_iter().take(policy.nurse_as_qualified_cap.max(0) as usize));
    }
    ids
}

// ============================================================================
// R4-09: check_violations（法定・契約系）+ aggregate_violations
// ============================================================================

/// 違反 1 件（Python `Violation` 相当）。
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub struct ViolationOutput {
    /// "法令違反" / "要調整" / "参考"（Python `ViolationSeverity` の値）。
    pub severity: String,
    pub code: String,
    pub message: String,
    /// ISO 日付（暫定日なしは null）。
    pub day: Option<String>,
    /// Python `Slot.label` 形式（slot なし違反は null）。
    pub slot_label: Option<String>,
    pub staff_id: Option<String>,
    pub detail: serde_json::Value,
}

impl ViolationOutput {
    fn sort_key(&self) -> (i32, i32, i64, String) {
        let sev = match self.severity.as_str() {
            "法令違反" => 0,
            _ => 1,
        };
        let info = if self.severity == "参考" { 1 } else { 0 };
        let day = self.day.as_deref().map(day_key).unwrap_or(i64::MIN);
        (sev, info, day, self.code.clone())
    }
}

/// `check_violations` の出力。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct ViolationsOutput {
    pub violations: Vec<ViolationOutput>,
    /// 法令違反（BLOCKER）件数。
    pub blocker_count: usize,
    /// 要調整（WARNING）件数。
    pub warning_count: usize,
    /// 参考（INFO）件数。
    pub info_count: usize,
}

/// 違反リストを (code, staff_id, day) 単位で 1 件に集約する
/// （Python `aggregate_violations` 等価。message に「（他 N 箇所）」を足し、
/// detail["slots"] / detail["count"] を入れる。出現順を維持する）。
pub fn aggregate_violations(violations: Vec<ViolationOutput>) -> Vec<ViolationOutput> {
    let mut order: Vec<(String, Option<String>, Option<String>)> = Vec::new();
    let mut groups: BTreeMap<(String, Option<String>, Option<String>), Vec<ViolationOutput>> =
        BTreeMap::new();
    for v in violations {
        let key = (v.code.clone(), v.staff_id.clone(), v.day.clone());
        if !groups.contains_key(&key) {
            order.push(key.clone());
        }
        groups.entry(key).or_default().push(v);
    }
    let mut out = Vec::new();
    for key in order {
        let items = groups.remove(&key).unwrap_or_default();
        if items.len() == 1 {
            out.push(items.into_iter().next().unwrap());
            continue;
        }
        let first = &items[0];
        let slots: Vec<String> = items
            .iter()
            .filter_map(|i| i.slot_label.clone())
            .collect();
        let mut merged_detail = first.detail.clone();
        if let serde_json::Value::Object(map) = &mut merged_detail {
            map.insert("count".to_string(), serde_json::json!(items.len()));
            if !slots.is_empty() {
                map.insert("slots".to_string(), serde_json::json!(slots));
            }
        }
        let merged_message = if !slots.is_empty() {
            format!("{}（他 {} 箇所）", first.message, items.len() - 1)
        } else {
            first.message.clone()
        };
        out.push(ViolationOutput {
            severity: first.severity.clone(),
            code: first.code.clone(),
            message: merged_message,
            day: first.day.clone(),
            slot_label: None,
            staff_id: first.staff_id.clone(),
            detail: merged_detail,
        });
    }
    out
}

/// 週窓（Python `weekly_windows` 等価: 連続 7 日ごとの重複窓）。
fn weekly_windows(days: &[String]) -> Vec<Vec<String>> {
    if days.is_empty() {
        return Vec::new();
    }
    if days.len() <= WEEKLY_WINDOW_DAYS {
        return vec![days.to_vec()];
    }
    (0..=days.len() - WEEKLY_WINDOW_DAYS)
        .map(|i| days[i..i + WEEKLY_WINDOW_DAYS].to_vec())
        .collect()
}

/// 週区分（Python `weekly_periods` 等価: 重複しない 7 日窓）。
fn weekly_periods(days: &[String]) -> Vec<Vec<String>> {
    days.chunks(WEEKLY_WINDOW_DAYS).map(|c| c.to_vec()).collect()
}

/// 連続インデックスか（Python `_is_contiguous` 等価）。
fn is_contiguous(indices: &[usize]) -> bool {
    if indices.is_empty() {
        return true;
    }
    let mut ordered = indices.to_vec();
    ordered.sort_unstable();
    ordered[ordered.len() - 1] - ordered[0] + 1 == ordered.len()
}

/// 契約勤務時間の許容幅（Python `_contract_hours_band` 等価）。
fn contract_hours_band(contract: &ContractInput, period_days: i64) -> (f64, Option<f64>) {
    let days = period_days.max(1);
    let expected = contract.weekly_hours * days as f64 / 7.0;
    let lo = if days < 7 {
        None
    } else {
        Some(expected * 0.85)
    };
    let hi = expected * 1.15;
    let lo = match lo {
        Some(lo) if contract.min_monthly_hours > 0.0 => {
            Some(lo.min(contract.min_monthly_hours / 4.345 * days as f64 / 7.0))
        }
        other => other,
    };
    let hi = if contract.max_monthly_hours > 0.0 {
        hi.max(contract.max_monthly_hours / 4.345 * days as f64 / 7.0)
    } else {
        hi
    };
    (trunc2(hi), lo.map(trunc2))
}

/// シフト結果の配置基準・労働基準法・契約違反を検査する
/// （Python `check_violations` のうち、gap 系・日次労働時間系・契約時間系・
/// 連続勤務・勤務間休息の Rust 移植分。希望休・休園日・契約時間帯外は
/// 割当セルの label/ユニバースから判定できる範囲で実装する）。
pub fn check_violations(input: &GapAnalysisInput) -> ViolationsOutput {
    let report = analyze_gap(input);
    let mut out: Vec<ViolationOutput> = Vec::new();
    let fac = &input.settings;

    // ---- 不足系（gap 由来）--------------------------------------------
    for gap in &report.gaps {
        if gap.is_shortfall_critical {
            out.push(ViolationOutput {
                severity: "法令違反".to_string(),
                code: "SHORTFALL_STAFF".to_string(),
                message: format!(
                    "{} {} の配置が {} 名不足です（必要 {} 名 / 配置 {} 名）。",
                    gap.day, gap.slot_label, gap.shortfall_staff, gap.needed_staff, gap.actual_staff
                ),
                day: Some(gap.day.clone()),
                slot_label: Some(gap.slot_label.clone()),
                staff_id: None,
                detail: serde_json::json!({
                    "needed": gap.needed_staff,
                    "actual": gap.actual_staff,
                    "slot_kind": gap.slot_kind,
                }),
            });
        }
        if gap.is_qualified_shortfall_critical {
            out.push(ViolationOutput {
                severity: "法令違反".to_string(),
                code: "SHORTFALL_QUALIFIED".to_string(),
                message: format!(
                    "{} {} の保育士が {} 名不足です（必要 {} 名 / 配置 {} 名）。",
                    gap.day,
                    gap.slot_label,
                    gap.shortfall_qualified,
                    gap.needed_qualified,
                    gap.actual_qualified
                ),
                day: Some(gap.day.clone()),
                slot_label: Some(gap.slot_label.clone()),
                staff_id: None,
                detail: serde_json::json!({
                    "needed_qualified": gap.needed_qualified,
                    "actual_qualified": gap.actual_qualified,
                    "slot_kind": gap.slot_kind,
                }),
            });
        }
    }

    // ---- 開所 11 時間超の常時 2 名ルール -------------------------------
    let opening_minutes = hhmm_to_minutes(&fac.day_open).unwrap_or(0) as i64;
    let closing_minutes = hhmm_to_minutes(&fac.day_close).unwrap_or(0) as i64;
    let opening_total = if closing_minutes <= opening_minutes {
        closing_minutes + 24 * 60 - opening_minutes
    } else {
        closing_minutes - opening_minutes
    };
    if opening_total > 11 * 60 {
        for gap in &report.gaps {
            if gap.is_binding && gap.needed_staff > 0 && gap.actual_staff < 2 {
                out.push(ViolationOutput {
                    severity: "法令違反".to_string(),
                    code: "MAIN_OPENING_COVERAGE".to_string(),
                    message: format!(
                        "{} {} は開所11時間超の園ですが、実配置が {} 名（2名未満）です。11時間超開所ルールにより常時2名以上の配置が必要です。",
                        gap.day, gap.slot_label, gap.actual_staff
                    ),
                    day: Some(gap.day.clone()),
                    slot_label: Some(gap.slot_label.clone()),
                    staff_id: None,
                    detail: serde_json::json!({
                        "actual_staff": gap.actual_staff,
                        "required_min": 2,
                    }),
                });
            }
        }
    }

    // ---- 職員ごとの労働時間・契約系 -----------------------------------
    let mut days_sorted: Vec<String> = input
        .requirements
        .iter()
        .map(|r| r.day.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    days_sorted.sort();
    let period_days = input
        .period_days
        .unwrap_or(days_sorted.len() as i64)
        .max(if days_sorted.is_empty() { 1 } else { 0 })
        .max(1);
    let slots = &input.slots;

    // (staff_id, day) → 勤務/休憩スロットインデックス。
    let mut lookup: BTreeMap<(String, String, String), CellStateKind> = BTreeMap::new();
    for a in &input.assignments {
        lookup.insert(
            (a.staff_id.clone(), a.day.clone(), a.slot_label.clone()),
            CellStateKind::parse(&a.state),
        );
    }
    // label → slot インデックス。
    let mut label_index: BTreeMap<String, usize> = BTreeMap::new();
    for (i, s) in slots.iter().enumerate() {
        label_index.entry(s.label()).or_insert(i);
    }

    // 出勤日集合（WORK だけ）。
    let mut worked_days: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for ((sid, d, _), st) in &lookup {
        if *st == CellStateKind::Work {
            worked_days.entry(sid.clone()).or_default().insert(d.clone());
        }
    }

    let closed: BTreeSet<String> = fac.closed_days.iter().cloned().collect();

    // 早朝・延長スロットの判定用インデックス集合。
    let early_idx: Vec<usize> = match &input.early_care_window {
        Some((s, e)) => {
            let ws = hhmm_to_minutes(s).unwrap_or(0);
            let we = hhmm_to_minutes(e).unwrap_or(0);
            slots
                .iter()
                .enumerate()
                .filter(|(_, sl)| sl.overlaps(ws, we).unwrap_or(false))
                .map(|(i, _)| i)
                .collect()
        }
        None => Vec::new(),
    };
    let late_idx: Vec<usize> = match &input.late_care_window {
        Some((s, e)) => {
            let ws = hhmm_to_minutes(s).unwrap_or(0);
            let we = hhmm_to_minutes(e).unwrap_or(0);
            slots
                .iter()
                .enumerate()
                .filter(|(_, sl)| sl.overlaps(ws, we).unwrap_or(false))
                .map(|(i, _)| i)
                .collect()
        }
        None => Vec::new(),
    };

    // 配置対象外職員の参考情報（Python の NOT_PLACED_ROLE）。
    let not_placeable: Vec<&StaffInput> = input
        .staff
        .iter()
        .filter(|s| !s.placeable())
        .collect();

    for s in &input.staff {
        let sid = &s.staff_id;
        if !s.placeable() {
            continue;
        }
        let contract = input.contracts.get(sid);
        let prefs = input.preferences.get(sid);
        let empty_contract = ContractInput {
            weekly_hours: default_weekly(),
            daily_hours: default_daily(),
            ..ContractInput::default_parts()
        };
        let c = contract.unwrap_or(&empty_contract);
        let mut daily_hours: BTreeMap<String, f64> = BTreeMap::new();
        let mut bound_hours: BTreeMap<String, f64> = BTreeMap::new();

        for day in &days_sorted {
            let mut work_idx: Vec<usize> = Vec::new();
            let mut brk_idx: Vec<usize> = Vec::new();
            for (i, sl) in slots.iter().enumerate() {
                let st = lookup
                    .get(&(sid.clone(), day.clone(), sl.label()))
                    .copied()
                    .unwrap_or(CellStateKind::Off);
                match st {
                    CellStateKind::Work => work_idx.push(i),
                    CellStateKind::Break => brk_idx.push(i),
                    CellStateKind::Off => {}
                }
            }
            if work_idx.is_empty() {
                continue;
            }
            worked_days
                .entry(sid.clone())
                .or_default()
                .insert(day.clone());
            let work_minutes: i32 = work_idx
                .iter()
                .map(|&i| slots[i].minutes().unwrap_or(0))
                .sum();
            let break_minutes: i32 = brk_idx
                .iter()
                .map(|&i| slots[i].minutes().unwrap_or(0))
                .sum();
            daily_hours.insert(day.clone(), work_minutes as f64 / 60.0);
            bound_hours.insert(day.clone(), (work_minutes + break_minutes) as f64 / 60.0);

            // 1 日上限（statutory daily_cap_minutes の単一ソース）。
            let cap = statutory_daily_cap_minutes(
                c.daily_hours,
                c.overtime_allowed,
                c.has_36_agreement,
            ) as f64
                / 60.0;
            if work_minutes as f64 / 60.0 > cap + FLOAT_TOLERANCE {
                out.push(ViolationOutput {
                    severity: "要調整".to_string(),
                    code: "DAILY_HOURS_EXCEEDED".to_string(),
                    message: format!(
                        "{} は {} に {:.2} 時間勤務で、契約上限 {:.2} 時間を超えています。",
                        sid,
                        day,
                        work_minutes as f64 / 60.0,
                        cap
                    ),
                    day: Some(day.clone()),
                    slot_label: None,
                    staff_id: Some(sid.clone()),
                    detail: serde_json::json!({
                        "hours": trunc2(work_minutes as f64 / 60.0),
                        "cap": trunc2(cap),
                    }),
                });
            }

            // 8 時間（法定）超過と 36 協定。
            let statutory_daily_work_minutes = (STATUTORY_DAILY_WORK_HOURS * 60.0) as i32;
            if work_minutes > statutory_daily_work_minutes + (FLOAT_TOLERANCE as i32) {
                if !c.overtime_allowed || !c.has_36_agreement {
                    out.push(ViolationOutput {
                        severity: "法令違反".to_string(),
                        code: "OVERTIME_NOT_ALLOWED".to_string(),
                        message: format!(
                            "{} は {} に {:.2} 時間勤務していますが、時間外労働の契約がない、または36協定の締結がないため8時間を超えられません。",
                            sid,
                            day,
                            work_minutes as f64 / 60.0
                        ),
                        day: Some(day.clone()),
                        slot_label: None,
                        staff_id: Some(sid.clone()),
                        detail: serde_json::json!({
                            "hours": trunc2(work_minutes as f64 / 60.0),
                            "statutory_hours": 8.0,
                            "overtime_allowed": c.overtime_allowed,
                            "has_36_agreement": c.has_36_agreement,
                        }),
                    });
                } else {
                    out.push(ViolationOutput {
                        severity: "参考".to_string(),
                        code: "OVERTIME_REQUIRES_36AGREEMENT".to_string(),
                        message: format!(
                            "{} は {} に {:.2} 時間勤務しています（法定労働時間は8時間）。時間外労働として扱われるため、36協定の締結と割増賃金の支払いが必要です。協定の有無と賃金を確認してください。",
                            sid,
                            day,
                            work_minutes as f64 / 60.0
                        ),
                        day: Some(day.clone()),
                        slot_label: None,
                        staff_id: Some(sid.clone()),
                        detail: serde_json::json!({
                            "hours": trunc2(work_minutes as f64 / 60.0),
                            "statutory_hours": 8.0,
                            "overtime_allowed": true,
                        }),
                    });
                }
            }

            // 正社員の最低勤務時間。
            let is_sei = c.employment_type.as_deref() == Some("正職員");
            let min_h = if is_sei {
                c.min_daily_hours
                    .unwrap_or(fac.sei_min_daily_hours)
            } else {
                c.min_daily_hours.unwrap_or(0.0)
            };
            if work_minutes > 0 && (work_minutes as f64 / 60.0) < min_h - FLOAT_TOLERANCE {
                out.push(ViolationOutput {
                    severity: "要調整".to_string(),
                    code: "DAILY_HOURS_SHORT".to_string(),
                    message: format!(
                        "{} は {} の勤務が {:.2} 時間で、最低勤務時間 {:.2} 時間（正社員4時間以上基準）に届いていません。",
                        sid,
                        day,
                        work_minutes as f64 / 60.0,
                        min_h
                    ),
                    day: Some(day.clone()),
                    slot_label: None,
                    staff_id: Some(sid.clone()),
                    detail: serde_json::json!({
                        "hours": trunc2(work_minutes as f64 / 60.0),
                        "min_hours": trunc2(min_h),
                    }),
                });
            }

            // 正社員の上限勤務時間。
            if is_sei {
                let max_h = c.max_daily_hours.unwrap_or(fac.sei_max_daily_hours);
                if work_minutes > 0 && (work_minutes as f64 / 60.0) > max_h + FLOAT_TOLERANCE {
                    out.push(ViolationOutput {
                        severity: "要調整".to_string(),
                        code: "DAILY_HOURS_EXCEEDED".to_string(),
                        message: format!(
                            "{} は {} の勤務が {:.2} 時間で、正社員の1日上限勤務時間 {:.2} 時間を超えています。",
                            sid,
                            day,
                            work_minutes as f64 / 60.0,
                            max_h
                        ),
                        day: Some(day.clone()),
                        slot_label: None,
                        staff_id: Some(sid.clone()),
                        detail: serde_json::json!({
                            "hours": trunc2(work_minutes as f64 / 60.0),
                            "max_hours": trunc2(max_h),
                        }),
                    });
                }
            }

            // 希望休・休園日・契約時間帯外（勤務セル単位）。
            let earliest = hhmm_to_minutes(&c.earliest_start).unwrap_or(6 * 60);
            let latest = hhmm_to_minutes(&c.latest_end).unwrap_or(22 * 60);
            for &i in &work_idx {
                let sl = &slots[i];
                let sl_start = sl.start_minutes().unwrap_or(0);
                let sl_end = sl.end_minutes().unwrap_or(0);
                if let Some(p) = prefs {
                    let unavailable = p.unavailable.iter().any(|u| {
                        u.day == *day
                            && sl
                                .overlaps(
                                    hhmm_to_minutes(&u.start).unwrap_or(0),
                                    hhmm_to_minutes(&u.end).unwrap_or(0),
                                )
                                .unwrap_or(false)
                    });
                    if unavailable {
                        out.push(ViolationOutput {
                            severity: "法令違反".to_string(),
                            code: "WORK_ON_UNAVAILABLE".to_string(),
                            message: format!(
                                "{} は {} {} が不在（希望休）にもかかわらず勤務しています。",
                                sid, day, sl.label()
                            ),
                            day: Some(day.clone()),
                            slot_label: Some(sl.label()),
                            staff_id: Some(sid.clone()),
                            detail: serde_json::json!({"reason": "希望休・不在時間帯"}),
                        });
                    }
                }
                if closed.contains(day) {
                    out.push(ViolationOutput {
                        severity: "法令違反".to_string(),
                        code: "WORK_ON_CLOSED_DAY".to_string(),
                        message: format!(
                            "{} は休園日 {} に {} 勤務しています。",
                            sid, day, sl.label()
                        ),
                        day: Some(day.clone()),
                        slot_label: Some(sl.label()),
                        staff_id: Some(sid.clone()),
                        detail: serde_json::json!({"facility": fac.facility_name}),
                    });
                }
                if sl_start < earliest || sl_end > latest {
                    out.push(ViolationOutput {
                        severity: "要調整".to_string(),
                        code: "OUTSIDE_CONTRACT_HOURS".to_string(),
                        message: format!(
                            "{} は契約時間帯（{}-{}）外の {} に勤務しています。",
                            sid, c.earliest_start, c.latest_end, sl.label()
                        ),
                        day: Some(day.clone()),
                        slot_label: Some(sl.label()),
                        staff_id: Some(sid.clone()),
                        detail: serde_json::json!({}),
                    });
                }
            }

            // 休憩不足（労働基準法第34条）。
            let mut required = required_break_minutes(work_minutes) as i64;
            let eff_target_break = c
                .break_minutes
                .unwrap_or(fac.break_minutes.max(DEFAULT_BREAK_MINUTES));
            if work_minutes > STATUTORY_LONG_SHIFT_MINUTES {
                required = required.max(eff_target_break);
            }
            if required > 0 && (break_minutes as i64) < required {
                let statutory_minutes = required_break_minutes(work_minutes) as i64;
                let is_statutory = statutory_minutes > break_minutes as i64;
                out.push(ViolationOutput {
                    severity: if is_statutory { "法令違反" } else { "要調整" }.to_string(),
                    code: "BREAK_INSUFFICIENT".to_string(),
                    message: if is_statutory {
                        format!(
                            "{} は {} の休憩が {} 分しかなく、必要な {} 分に届いていません（労働基準法第34条の法定 {} 分不足）。",
                            sid, day, break_minutes, required, statutory_minutes
                        )
                    } else {
                        format!(
                            "{} は {} の休憩が {} 分しかなく、必要な {} 分に届いていません（園設定・契約基準 {} 分不足）。",
                            sid, day, break_minutes, required, eff_target_break
                        )
                    },
                    day: Some(day.clone()),
                    slot_label: None,
                    staff_id: Some(sid.clone()),
                    detail: serde_json::json!({
                        "break_minutes": break_minutes,
                        "required": required,
                        "statutory_minutes": statutory_minutes,
                    }),
                });
            }

            // 休憩分断。
            if !is_contiguous(&brk_idx) && !brk_idx.is_empty() {
                let labels: Vec<String> = brk_idx
                    .iter()
                    .map(|&i| slots[i].label())
                    .collect();
                out.push(ViolationOutput {
                    severity: "要調整".to_string(),
                    code: "BREAK_FRAGMENTED".to_string(),
                    message: format!(
                        "{} は {} の休憩が{} 時間に分かれており、連続した休憩になっていません。",
                        sid,
                        day,
                        brk_idx.len()
                    ),
                    day: Some(day.clone()),
                    slot_label: None,
                    staff_id: Some(sid.clone()),
                    detail: serde_json::json!({"slots": labels}),
                });
            }

            // 分割勤務（3 分割禁止）。
            if !is_contiguous(&work_idx) && work_idx.len() > 1 {
                let mut runs = 0;
                for (k, &i) in work_idx.iter().enumerate() {
                    if k == 0 || i != work_idx[k - 1] + 1 {
                        runs += 1;
                    }
                }
                let max_blocks = c
                    .max_work_blocks_per_day
                    .unwrap_or(fac.max_work_blocks_per_day.max(DEFAULT_MAX_WORK_BLOCKS));
                if runs > max_blocks {
                    out.push(ViolationOutput {
                        severity: if runs >= 3 { "法令違反" } else { "要調整" }.to_string(),
                        code: "SPLIT_SHIFT".to_string(),
                        message: format!(
                            "{} は {} の勤務が {} ブロックに分かれており、上限（{}ブロック、3分割禁止）を超過しています。",
                            sid, day, runs, max_blocks
                        ),
                        day: Some(day.clone()),
                        slot_label: None,
                        staff_id: Some(sid.clone()),
                        detail: serde_json::json!({"blocks": runs, "max_blocks": max_blocks}),
                    });
                }
            }
        }

        // ---- 期間合計（契約バンド）------------------------------------
        let total_hours: f64 = daily_hours.values().sum();
        let (band_max, band_min) = contract_hours_band(c, period_days);
        let band_severity = if period_days >= MONTHLY_WARNING_MIN_DAYS {
            "要調整"
        } else {
            "参考"
        };
        {
            let max = band_max;
            if total_hours > max + BAND_TOLERANCE_HOURS {
                out.push(ViolationOutput {
                    severity: band_severity.to_string(),
                    code: "MONTHLY_HOURS_EXCEEDED".to_string(),
                    message: format!(
                        "{} の勤務時間が {:.2} 時間（{}日間）で、契約の年間基準から求めた上限 {:.1} 時間を超えています。（週契約 {:.1} 時間／月契約 {:.0}〜{:.0} 時間）",
                        sid,
                        total_hours,
                        period_days,
                        max,
                        c.weekly_hours,
                        c.min_monthly_hours,
                        c.max_monthly_hours
                    ),
                    day: None,
                    slot_label: None,
                    staff_id: Some(sid.clone()),
                    detail: serde_json::json!({
                        "hours": trunc2(total_hours),
                        "cap": max,
                        "period_days": period_days,
                        "weekly_hours": c.weekly_hours,
                    }),
                });
            }
        }
        if let Some(min) = band_min {
            if total_hours < min - BAND_TOLERANCE_HOURS {
                out.push(ViolationOutput {
                    severity: band_severity.to_string(),
                    code: "MONTHLY_HOURS_SHORT".to_string(),
                    message: format!(
                        "{} の勤務時間が {:.2} 時間（{}日間）で、契約の年間基準から求めた下限 {:.1} 時間に届いていません。（週契約 {:.1} 時間／月契約 {:.0}〜{:.0} 時間）",
                        sid,
                        total_hours,
                        period_days,
                        min,
                        c.weekly_hours,
                        c.min_monthly_hours,
                        c.max_monthly_hours
                    ),
                    day: None,
                    slot_label: None,
                    staff_id: Some(sid.clone()),
                    detail: serde_json::json!({
                        "hours": trunc2(total_hours),
                        "floor": min,
                        "period_days": period_days,
                        "weekly_hours": c.weekly_hours,
                    }),
                });
            }
        }

        // ---- 変形労働時間制 or 週 40 時間------------------------------
        let sid_worked = worked_days.get(sid).cloned().unwrap_or_default();
        let is_variable = c.variable_working_hours || fac.use_variable_working_hours;
        if is_variable {
            let statutory_period_cap = (40.0 * period_days as f64) / 7.0;
            if total_hours > statutory_period_cap + FLOAT_TOLERANCE {
                if !c.has_36_agreement || !c.overtime_allowed {
                    out.push(ViolationOutput {
                        severity: "法令違反".to_string(),
                        code: "VARIABLE_HOURS_EXCEEDED_NO_36".to_string(),
                        message: format!(
                            "{} は変形労働時間制の期間総労働時間（{:.2}時間）が法定総枠（{:.1}時間）を超過していますが、36協定の締結がないため違法となります。",
                            sid, total_hours, statutory_period_cap
                        ),
                        day: None,
                        slot_label: None,
                        staff_id: Some(sid.clone()),
                        detail: serde_json::json!({
                            "total_hours": trunc2(total_hours),
                            "cap": trunc2(statutory_period_cap),
                        }),
                    });
                } else {
                    out.push(ViolationOutput {
                        severity: "要調整".to_string(),
                        code: "VARIABLE_HOURS_EXCEEDED".to_string(),
                        message: format!(
                            "{} は変形労働時間制の期間総労働時間（{:.2}時間）が法定総枠（{:.1}時間）を超過しています。36協定に基づく時間外労働として割増賃金の支払いが必要です。",
                            sid, total_hours, statutory_period_cap
                        ),
                        day: None,
                        slot_label: None,
                        staff_id: Some(sid.clone()),
                        detail: serde_json::json!({
                            "total_hours": trunc2(total_hours),
                            "cap": trunc2(statutory_period_cap),
                        }),
                    });
                }
            }
        } else {
            for window in weekly_windows(&days_sorted) {
                let window_hours: f64 = window
                    .iter()
                    .map(|d| daily_hours.get(d).copied().unwrap_or(0.0))
                    .sum();
                if window_hours <= STATUTORY_WEEKLY_WORK_HOURS + FLOAT_TOLERANCE {
                    continue;
                }
                // 既定では実働時間基準（CHECK_BOUND_HOURS_WEEKLY=False 相当）。
                let window_bound: f64 = window
                    .iter()
                    .map(|d| bound_hours.get(d).copied().unwrap_or(0.0))
                    .sum();
                let basis = "実働時間";
                let measured = window_hours;
                let extra_note = "";
                if !c.has_36_agreement || !c.overtime_allowed {
                    out.push(ViolationOutput {
                        severity: "法令違反".to_string(),
                        code: "WEEKLY_HOURS_EXCEEDED_NO_36".to_string(),
                        message: format!(
                            "{} は {} から {} の1 週間で{} {:.2} 時間となり、法定上限（週{}時間）を超過していますが、36協定の締結がないため違法となります。{}",
                            sid,
                            window[0],
                            window[window.len() - 1],
                            basis,
                            measured,
                            STATUTORY_WEEKLY_WORK_HOURS as i64,
                            extra_note
                        ),
                        day: Some(window[0].clone()),
                        slot_label: None,
                        staff_id: Some(sid.clone()),
                        detail: serde_json::json!({
                            "hours": trunc2(measured),
                            "basis": basis,
                            "work_hours": trunc2(window_hours),
                            "bound_hours": trunc2(window_bound),
                            "window_start": window[0],
                            "window_end": window[window.len() - 1],
                            "window_days": window.len(),
                        }),
                    });
                } else {
                    out.push(ViolationOutput {
                        severity: "要調整".to_string(),
                        code: "WEEKLY_HOURS_EXCEEDED".to_string(),
                        message: format!(
                            "{} は {} から {} の1 週間で{} {:.2} 時間となり、週{}時間（社内目安）を超えています。{}",
                            sid,
                            window[0],
                            window[window.len() - 1],
                            basis,
                            measured,
                            STATUTORY_WEEKLY_WORK_HOURS as i64,
                            extra_note
                        ),
                        day: Some(window[0].clone()),
                        slot_label: None,
                        staff_id: Some(sid.clone()),
                        detail: serde_json::json!({
                            "hours": trunc2(measured),
                            "basis": basis,
                            "work_hours": trunc2(window_hours),
                            "bound_hours": trunc2(window_bound),
                            "window_start": window[0],
                            "window_end": window[window.len() - 1],
                            "window_days": window.len(),
                        }),
                    });
                }
            }
        }

        // ---- 連続勤務日数 ---------------------------------------------
        let mut streak = 0i64;
        let mut worst_streak = 0i64;
        let mut streak_start: Option<String> = None;
        let mut worst_start: Option<String> = None;
        for day in &days_sorted {
            if sid_worked.contains(day) {
                if streak == 0 {
                    streak_start = Some(day.clone());
                }
                streak += 1;
                if streak > worst_streak {
                    worst_streak = streak;
                    worst_start = streak_start.clone();
                }
            } else {
                streak = 0;
                streak_start = None;
            }
        }
        if c.max_consecutive_days > 0 && worst_streak > c.max_consecutive_days as i64 {
            out.push(ViolationOutput {
                severity: "要調整".to_string(),
                code: "CONSECUTIVE_DAYS".to_string(),
                message: format!(
                    "{} は {} から {} 日連続勤務しており、契約上限（{} 日）を超えています。",
                    sid,
                    worst_start.clone().unwrap_or_default(),
                    worst_streak,
                    c.max_consecutive_days
                ),
                day: worst_start,
                slot_label: None,
                staff_id: Some(sid.clone()),
                detail: serde_json::json!({
                    "streak": worst_streak,
                    "cap": c.max_consecutive_days,
                }),
            });
        }

        // ---- 週出勤日数 -----------------------------------------------
        if c.max_weekly_days > 0 {
            for window in weekly_periods(&days_sorted) {
                let worked_in_window = window
                    .iter()
                    .filter(|d| sid_worked.contains(*d))
                    .count();
                if worked_in_window > c.max_weekly_days as usize {
                    out.push(ViolationOutput {
                        severity: "要調整".to_string(),
                        code: "WEEKLY_DAYS_EXCEEDED".to_string(),
                        message: format!(
                            "{} は {} から {} の1 週間で {} 日出勤し、契約上限（週 {} 日）を超えています。",
                            sid,
                            window[0],
                            window[window.len() - 1],
                            worked_in_window,
                            c.max_weekly_days
                        ),
                        day: Some(window[0].clone()),
                        slot_label: None,
                        staff_id: Some(sid.clone()),
                        detail: serde_json::json!({
                            "days": worked_in_window,
                            "cap": c.max_weekly_days,
                            "window_start": window[0],
                            "window_end": window[window.len() - 1],
                            "window_days": window.len(),
                        }),
                    });
                }
            }
        }

        // ---- 勤務間休息（11 時間）--------------------------------------
        for pair in days_sorted.windows(2) {
            let a = &pair[0];
            let b = &pair[1];
            let prev: Vec<usize> = (0..slots.len())
                .filter(|&i| {
                    matches!(
                        lookup
                            .get(&(sid.clone(), a.clone(), slots[i].label()))
                            .copied()
                            .unwrap_or(CellStateKind::Off),
                        CellStateKind::Work | CellStateKind::Break
                    )
                })
                .collect();
            let cur: Vec<usize> = (0..slots.len())
                .filter(|&i| {
                    matches!(
                        lookup
                            .get(&(sid.clone(), b.clone(), slots[i].label()))
                            .copied()
                            .unwrap_or(CellStateKind::Off),
                        CellStateKind::Work | CellStateKind::Break
                    )
                })
                .collect();
            if prev.is_empty() || cur.is_empty() {
                continue;
            }
            let day_gap = day_key(b) - day_key(a);
            let day_gap_minutes = (day_gap.max(0) as i32) * 24 * 60;
            let rest = day_gap_minutes - slots[prev[prev.len() - 1]].end_minutes().unwrap_or(0)
                + slots[cur[0]].start_minutes().unwrap_or(0);
            if (rest as f64) < c.min_rest_hours * 60.0 - FLOAT_TOLERANCE {
                out.push(ViolationOutput {
                    severity: "要調整".to_string(),
                    code: "REST_HOURS_SHORT".to_string(),
                    message: format!(
                        "{} は {} と {} の勤務間休息が {:.1} 時間で、法定{:.0}時間（既定{}時間）に届いていません。",
                        sid,
                        a,
                        b,
                        rest as f64 / 60.0,
                        c.min_rest_hours,
                        STATUTORY_MIN_REST_HOURS as i64
                    ),
                    day: Some(b.clone()),
                    slot_label: None,
                    staff_id: Some(sid.clone()),
                    detail: serde_json::json!({"rest_hours": trunc2(rest as f64 / 60.0)}),
                });
            }
        }

        // ---- 早朝・延長の希望冲突（参考）------------------------------
        if let Some(p) = prefs {
            if p.avoid_early && !early_idx.is_empty() {
                let early_days: BTreeSet<String> = days_sorted
                    .iter()
                    .filter(|d| {
                        early_idx.iter().any(|&i| {
                            lookup
                                .get(&(sid.clone(), d.to_string(), slots[i].label()))
                                .copied()
                                .unwrap_or(CellStateKind::Off)
                                == CellStateKind::Work
                        })
                    })
                    .cloned()
                    .collect();
                if early_days.len() > p.max_early_shifts as usize {
                    out.push(ViolationOutput {
                        severity: "参考".to_string(),
                        code: "AVOID_EARLY_CONFLICT".to_string(),
                        message: format!(
                            "{} は早朝保育を希望しない設定ですが {} 日（上限 {} 日）配置されています。",
                            sid,
                            early_days.len(),
                            p.max_early_shifts
                        ),
                        day: None,
                        slot_label: None,
                        staff_id: Some(sid.clone()),
                        detail: serde_json::json!({
                            "days": early_days.len(),
                            "cap": p.max_early_shifts,
                        }),
                    });
                }
            }
            if p.avoid_late && !late_idx.is_empty() {
                let late_days: BTreeSet<String> = days_sorted
                    .iter()
                    .filter(|d| {
                        late_idx.iter().any(|&i| {
                            lookup
                                .get(&(sid.clone(), d.to_string(), slots[i].label()))
                                .copied()
                                .unwrap_or(CellStateKind::Off)
                                == CellStateKind::Work
                        })
                    })
                    .cloned()
                    .collect();
                if late_days.len() > p.max_late_shifts as usize {
                    out.push(ViolationOutput {
                        severity: "参考".to_string(),
                        code: "AVOID_LATE_CONFLICT".to_string(),
                        message: format!(
                            "{} は延長保育を希望しない設定ですが {} 日（上限 {} 日）配置されています。",
                            sid,
                            late_days.len(),
                            p.max_late_shifts
                        ),
                        day: None,
                        slot_label: None,
                        staff_id: Some(sid.clone()),
                        detail: serde_json::json!({
                            "days": late_days.len(),
                            "cap": p.max_late_shifts,
                        }),
                    });
                }
            }
        }
    }

    // ---- 同時休憩の目安（参考・全体で 1 件）---------------------------
    let mut worst_day: Option<String> = None;
    let mut worst_at: Option<String> = None;
    let mut worst_count = 0i64;
    for d in &days_sorted {
        for (i, sl) in slots.iter().enumerate() {
            let mut on_duty = 0i64;
            let mut breaks = 0i64;
            for s in &input.staff {
                let st = lookup
                    .get(&(s.staff_id.clone(), d.clone(), sl.label()))
                    .copied()
                    .unwrap_or(CellStateKind::Off);
                match st {
                    CellStateKind::Work => on_duty += 1,
                    CellStateKind::Break => {
                        on_duty += 1;
                        breaks += 1;
                    }
                    CellStateKind::Off => {}
                }
            }
            let _ = i;
            if on_duty == 0 || breaks <= 1 {
                continue;
            }
            if breaks > 1.max((BREAK_CONCURRENT_SHARE * on_duty as f64) as i64)
                && breaks > worst_count
            {
                worst_count = breaks;
                worst_day = Some(d.clone());
                worst_at = Some(sl.label());
            }
        }
    }
    if let (Some(day), Some(label)) = (worst_day.clone(), worst_at.clone()) {
        out.push(ViolationOutput {
            severity: "参考".to_string(),
            code: "BREAK_OVERLAP".to_string(),
            message: format!(
                "{} {} は同時に休憩する職員が {} 名います（目安は在勤者数の25%）。",
                day, label, worst_count
            ),
            day: Some(day),
            slot_label: Some(label),
            staff_id: None,
            detail: serde_json::json!({
                "concurrent_breaks": worst_count,
                "slot_label": worst_at.clone(),
            }),
        });
    }

    // ---- 勤務時間の偏り（参考）----------------------------------------
    let mut hours_map: BTreeMap<String, f64> = BTreeMap::new();
    for s in &input.staff {
        hours_map.insert(s.staff_id.clone(), 0.0);
    }
    for ((sid, _, _), st) in &lookup {
        if let Some(v) = hours_map.get_mut(sid) {
            if *st == CellStateKind::Work {
                *v += 0.5; // 30 分スロット前提（Python staff_work_hours と同一）
            }
        }
    }
    if !hours_map.is_empty() {
        let top = hours_map.values().cloned().fold(f64::MIN, f64::max);
        let bottom = hours_map.values().cloned().fold(f64::MAX, f64::min);
        let mean = hours_map.values().sum::<f64>() / hours_map.len() as f64;
        if top - bottom > 8.0f64.max(mean * 0.4) {
            out.push(ViolationOutput {
                severity: "参考".to_string(),
                code: "HOURS_IMBALANCE".to_string(),
                message: format!(
                    "勤務時間の偏りが大きいです（最大 {:.1} 時間 / 最小 {:.1} 時間）。",
                    top, bottom
                ),
                day: None,
                slot_label: None,
                staff_id: None,
                detail: serde_json::json!({"max": trunc2(top), "min": trunc2(bottom)}),
            });
        }
    }

    // ---- ソート（Python と同じキー）-----------------------------------
    out.sort_by_key(|a| a.sort_key());

    // ---- 配置対象外職員の参考情報（末尾に 1 件）------------------------
    if !not_placeable.is_empty() {
        let mut roles: BTreeSet<String> = BTreeSet::new();
        for s in &not_placeable {
            roles.extend(s.roles.iter().cloned());
        }
        let role_label = roles.into_iter().collect::<Vec<_>>().join("・");
        out.push(ViolationOutput {
            severity: "参考".to_string(),
            code: "NOT_PLACED_ROLE".to_string(),
            message: format!(
                "{} 名の配置対象外職種（{}）のため、シフト・休憩・労働時間の判定対象外です",
                not_placeable.len(),
                role_label
            ),
            day: None,
            slot_label: None,
            staff_id: None,
            detail: serde_json::json!({}),
        });
    }

    let aggregated = aggregate_violations(out);
    let blocker_count = aggregated.iter().filter(|v| v.severity == "法令違反").count();
    let warning_count = aggregated.iter().filter(|v| v.severity == "要調整").count();
    let info_count = aggregated.iter().filter(|v| v.severity == "参考").count();
    ViolationsOutput {
        blocker_count,
        warning_count,
        info_count,
        violations: aggregated,
    }
}

impl ContractInput {
    /// テスト用のデフォルト契約（Python `Contract` 既定値に合わせる）。
    fn default_parts() -> Self {
        ContractInput {
            weekly_hours: default_weekly(),
            daily_hours: default_daily(),
            employment_type: None,
            min_monthly_hours: 0.0,
            max_monthly_hours: default_max_monthly(),
            max_weekly_days: default_max_weekly_days(),
            max_consecutive_days: default_max_consecutive(),
            min_rest_hours: default_rest_hours(),
            earliest_start: default_earliest_start(),
            latest_end: default_latest_end(),
            overtime_allowed: true,
            has_36_agreement: true,
            variable_working_hours: false,
            min_daily_hours: None,
            max_daily_hours: None,
            break_minutes: None,
            max_work_blocks_per_day: None,
        }
    }
}

impl Default for ContractInput {
    fn default() -> Self {
        Self::default_parts()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY1: &str = "2026-12-14"; // 月
    const DAY2: &str = "2026-12-15"; // 火
    const DAY3: &str = "2026-12-16"; // 水

    fn slot(start: &str, end: &str) -> SlotInput {
        SlotInput {
            start: start.to_string(),
            end: end.to_string(),
        }
    }

    fn slots_30min_open_close() -> Vec<SlotInput> {
        // 07:00-19:30 を 30 分刻み（25 スロット）
        let mut out = Vec::new();
        let mut m = 7 * 60;
        while m < 19 * 60 + 30 {
            out.push(slot(
                &crate::time_util::minutes_to_hhmm(m),
                &crate::time_util::minutes_to_hhmm(m + 30),
            ));
            m += 30;
        }
        out
    }

    /// 1 日ぶんの必要人員行（07:00-19:30 で必要 staff 名・qualified 名）。
    fn req_rows(day: &str, needed_staff: i64, needed_qualified: i64) -> Vec<RequirementRowInput> {
        slots_30min_open_close()
            .iter()
            .map(|s| RequirementRowInput {
                day: day.to_string(),
                slot: s.clone(),
                needed_staff,
                needed_qualified,
                slot_kind: Some("通常保育".to_string()),
                is_binding: true,
            })
            .collect()
    }

    fn staff_two() -> Vec<StaffInput> {
        vec![
            StaffInput {
                staff_id: "s1".to_string(),
                roles: vec!["保育士".to_string()],
                is_placeable: Some(true),
            },
            StaffInput {
                staff_id: "s2".to_string(),
                roles: vec!["保育士".to_string()],
                is_placeable: Some(true),
            },
        ]
    }

    fn assignment(sid: &str, day: &str, label: &str, state: &str) -> AssignmentInput {
        AssignmentInput {
            staff_id: sid.to_string(),
            day: day.to_string(),
            slot_label: label.to_string(),
            state: state.to_string(),
        }
    }

    // ------------------------------------------------------------------
    // R4-08: analyze_gap
    // ------------------------------------------------------------------

    #[test]
    fn analyze_gap_full_coverage() {
        let slots = slots_30min_open_close();
        let mut assignments = Vec::new();
        for s in &slots {
            let label = s.label();
            assignments.push(assignment("s1", DAY1, &label, "勤務"));
            assignments.push(assignment("s2", DAY1, &label, "勤務"));
        }
        let input = GapAnalysisInput {
            requirements: req_rows(DAY1, 2, 1),
            slots,
            staff: staff_two(),
            assignments,
            ..GapAnalysisInput::minimal()
        };
        let report = analyze_gap(&input);
        assert_eq!(report.gaps.len(), 25);
        assert_eq!(report.total_shortfall_slots, 0);
        assert_eq!(report.total_shortfall_hours, 0.0);
        // 必要 2 名 × 12.5 時間 = 25.0
        assert_eq!(report.total_required_hours, 25.0);
        assert_eq!(report.total_planned_hours, 25.0);
        assert_eq!(report.coverage_ratio, 1.0);
        assert_eq!(report.worst_day, None);
    }

    #[test]
    fn analyze_gap_detects_shortfall_and_qualified_shortfall() {
        let slots = slots_30min_open_close();
        // s1 のみ勤務（必要 2 名 → 1 名不足、必要保育士 2 → 1 名不足）
        let mut assignments = Vec::new();
        for s in &slots {
            assignments.push(assignment("s1", DAY1, &s.label(), "勤務"));
        }
        let requirements = req_rows(DAY1, 2, 2);
        let input = GapAnalysisInput {
            requirements,
            slots,
            staff: staff_two(),
            assignments,
            ..GapAnalysisInput::minimal()
        };
        let report = analyze_gap(&input);
        assert_eq!(report.total_shortfall_slots, 25);
        assert_eq!(report.total_shortfall_hours, 12.5); // 1 名 × 12.5h
        assert_eq!(report.total_qualified_shortfall_hours, 12.5);
        assert_eq!(report.coverage_ratio, 0.5);
        assert_eq!(report.worst_day.as_deref(), Some(DAY1));
    }

    #[test]
    fn analyze_gap_qualified_counts_nurse_with_cap() {
        let slots = slots_30min_open_close();
        let mut assignments = Vec::new();
        for s in &slots {
            assignments.push(assignment("n1", DAY1, &s.label(), "勤務"));
        }
        let staff = vec![StaffInput {
            staff_id: "n1".to_string(),
            roles: vec!["看護師".to_string()],
            is_placeable: Some(true),
        }];
        let input = GapAnalysisInput {
            requirements: req_rows(DAY1, 1, 1),
            slots,
            staff,
            assignments,
            qualified_policy: QualifiedPolicyInput {
                nurse_in_extra_roles: false,
                nurse_as_qualified_cap: 1,
            },
            ..GapAnalysisInput::minimal()
        };
        let report = analyze_gap(&input);
        // みなし保育士（上限 1）で数えられる → 保育士不足なし
        assert_eq!(report.gaps[0].actual_qualified, 1);
        assert_eq!(report.total_qualified_shortfall_hours, 0.0);

        // 上限 0 なら数えられない
        let mut assignments2 = Vec::new();
        for s in &slots_30min_open_close() {
            assignments2.push(assignment("n1", DAY1, &s.label(), "勤務"));
        }
        let staff2 = vec![StaffInput {
            staff_id: "n1".to_string(),
            roles: vec!["看護師".to_string()],
            is_placeable: Some(true),
        }];
        let input2 = GapAnalysisInput {
            requirements: req_rows(DAY1, 1, 1),
            slots: slots_30min_open_close(),
            staff: staff2,
            assignments: assignments2,
            qualified_policy: QualifiedPolicyInput {
                nurse_in_extra_roles: false,
                nurse_as_qualified_cap: 0,
            },
            ..GapAnalysisInput::minimal()
        };
        let report2 = analyze_gap(&input2);
        assert_eq!(report2.gaps[0].actual_qualified, 0);
        assert_eq!(report2.total_qualified_shortfall_hours, 12.5);
    }

    #[test]
    fn analyze_gap_non_placeable_not_counted() {
        let slots = slots_30min_open_close();
        let mut assignments = Vec::new();
        for s in &slots {
            assignments.push(assignment("cook", DAY1, &s.label(), "勤務"));
            assignments.push(assignment("h", DAY1, &s.label(), "勤務"));
        }
        let staff = vec![
            StaffInput {
                staff_id: "cook".to_string(),
                roles: vec!["調理員".to_string()],
                is_placeable: None,
            },
            StaffInput {
                staff_id: "h".to_string(),
                roles: vec!["保育士".to_string()],
                is_placeable: None,
            },
        ];
        let input = GapAnalysisInput {
            requirements: req_rows(DAY1, 2, 1),
            slots,
            staff,
            assignments,
            ..GapAnalysisInput::minimal()
        };
        let report = analyze_gap(&input);
        // 調理員は保育基準の人数に計上しない → 配置 1 名
        assert_eq!(report.gaps[0].actual_staff, 1);
        assert_eq!(report.total_shortfall_slots, 25);
    }

    #[test]
    fn analyze_gap_overstaff_and_daily_summary() {
        let slots = slots_30min_open_close();
        let mut assignments = Vec::new();
        for s in &slots {
            assignments.push(assignment("s1", DAY1, &s.label(), "勤務"));
            assignments.push(assignment("s2", DAY1, &s.label(), "勤務"));
            assignments.push(assignment("s3", DAY1, &s.label(), "勤務"));
        }
        let mut staff = staff_two();
        staff.push(StaffInput {
            staff_id: "s3".to_string(),
            roles: vec!["保育士".to_string()],
            is_placeable: Some(true),
        });
        let input = GapAnalysisInput {
            requirements: req_rows(DAY1, 2, 1),
            slots,
            staff,
            assignments,
            ..GapAnalysisInput::minimal()
        };
        let report = analyze_gap(&input);
        assert_eq!(report.gaps[0].overstaff, 1);
        assert_eq!(report.total_overstaff_hours, 12.5);
        let acc = &report.daily_summary[DAY1];
        assert_eq!(acc.planned_hours, 37.5);
        assert_eq!(acc.gap_hours, 12.5); // |3-2| × 12.5h
    }

    #[test]
    fn analyze_gap_empty_requirements() {
        let input = GapAnalysisInput {
            requirements: Vec::new(),
            slots: slots_30min_open_close(),
            staff: staff_two(),
            assignments: Vec::new(),
            ..GapAnalysisInput::minimal()
        };
        let report = analyze_gap(&input);
        assert!(report.gaps.is_empty());
        assert_eq!(report.coverage_ratio, 1.0);
        assert_eq!(report.worst_day, None);
    }

    // ------------------------------------------------------------------
    // R4-09: check_violations / aggregate_violations
    // ------------------------------------------------------------------

    #[test]
    fn check_violations_clean_schedule_has_no_blockers() {
        // 07:00-13:00（6 時間・12 スロット）。6h は法定休憩 0 分で成立する。
        let slots: Vec<SlotInput> = (7 * 60..13 * 60)
            .step_by(30)
            .map(|m| slot(
                &crate::time_util::minutes_to_hhmm(m),
                &crate::time_util::minutes_to_hhmm(m + 30),
            ))
            .collect();
        let requirements: Vec<RequirementRowInput> = slots
            .iter()
            .map(|s| RequirementRowInput {
                day: DAY1.to_string(),
                slot: s.clone(),
                needed_staff: 2,
                needed_qualified: 1,
                slot_kind: Some("通常保育".to_string()),
                is_binding: true,
            })
            .collect();
        let mut assignments = Vec::new();
        for s in &slots {
            assignments.push(assignment("s1", DAY1, &s.label(), "勤務"));
            assignments.push(assignment("s2", DAY1, &s.label(), "勤務"));
        }
        let mut contracts = BTreeMap::new();
        contracts.insert(
            "s1".to_string(),
            ContractInput {
                employment_type: Some("パート".to_string()),
                daily_hours: 8.0,
                weekly_hours: 40.0,
                ..ContractInput::default_parts()
            },
        );
        contracts.insert(
            "s2".to_string(),
            ContractInput {
                employment_type: Some("パート".to_string()),
                daily_hours: 8.0,
                weekly_hours: 40.0,
                ..ContractInput::default_parts()
            },
        );
        let input = GapAnalysisInput {
            requirements,
            slots,
            staff: staff_two(),
            assignments,
            contracts,
            ..GapAnalysisInput::minimal()
        };
        let output = check_violations(&input);
        assert_eq!(output.blocker_count, 0, "{:?}", output.violations);
        assert_eq!(output.warning_count, 0, "{:?}", output.violations);
        assert_eq!(output.info_count, 0, "{:?}", output.violations);
    }

    #[test]
    fn check_violations_shortfall_is_blocker() {
        let slots = slots_30min_open_close();
        let mut assignments = Vec::new();
        for s in &slots {
            assignments.push(assignment("s1", DAY1, &s.label(), "勤務"));
        }
        let input = GapAnalysisInput {
            requirements: req_rows(DAY1, 2, 1),
            slots,
            staff: staff_two(),
            assignments,
            ..GapAnalysisInput::minimal()
        };
        let output = check_violations(&input);
        let codes: Vec<&str> = output.violations.iter().map(|v| v.code.as_str()).collect();
        assert!(codes.contains(&"SHORTFALL_STAFF"), "{:?}", codes);
        assert!(output.blocker_count >= 1);
    }

    #[test]
    fn check_violations_overtime_without_36agreement_is_blocker() {
        let slots = vec![slot("08:00", "17:30")]; // 勤務 9.5 時間
        let requirements = vec![RequirementRowInput {
            day: DAY1.to_string(),
            slot: slots[0].clone(),
            needed_staff: 1,
            needed_qualified: 0,
            slot_kind: Some("通常保育".to_string()),
            is_binding: true,
        }];
        let staff = vec![StaffInput {
            staff_id: "s1".to_string(),
            roles: vec!["保育士".to_string()],
            is_placeable: Some(true),
        }];
        let assignments = vec![assignment("s1", DAY1, "08:00-17:30", "勤務")];
        let mut contracts = BTreeMap::new();
        contracts.insert(
            "s1".to_string(),
            ContractInput {
                employment_type: Some("パート".to_string()),
                daily_hours: 8.0,
                overtime_allowed: true,
                has_36_agreement: false,
                ..ContractInput::default_parts()
            },
        );
        let input = GapAnalysisInput {
            requirements,
            slots,
            staff,
            assignments,
            contracts,
            ..GapAnalysisInput::minimal()
        };
        let output = check_violations(&input);
        let codes: Vec<&str> = output.violations.iter().map(|v| v.code.as_str()).collect();
        assert!(codes.contains(&"OVERTIME_NOT_ALLOWED"), "{:?}", codes);
    }

    #[test]
    fn check_violations_overtime_with_36agreement_is_info() {
        let slots = vec![slot("08:00", "17:30")];
        let requirements = vec![RequirementRowInput {
            day: DAY1.to_string(),
            slot: slots[0].clone(),
            needed_staff: 1,
            needed_qualified: 0,
            slot_kind: Some("通常保育".to_string()),
            is_binding: true,
        }];
        let staff = vec![StaffInput {
            staff_id: "s1".to_string(),
            roles: vec!["保育士".to_string()],
            is_placeable: Some(true),
        }];
        let assignments = vec![assignment("s1", DAY1, "08:00-17:30", "勤務")];
        let mut contracts = BTreeMap::new();
        contracts.insert(
            "s1".to_string(),
            ContractInput {
                employment_type: Some("パート".to_string()),
                daily_hours: 10.0,
                overtime_allowed: true,
                has_36_agreement: true,
                ..ContractInput::default_parts()
            },
        );
        let input = GapAnalysisInput {
            requirements,
            slots,
            staff,
            assignments,
            contracts,
            ..GapAnalysisInput::minimal()
        };
        let output = check_violations(&input);
        let codes: Vec<&str> = output.violations.iter().map(|v| v.code.as_str()).collect();
        // cap = 10h×1.25→12.5 だが法定 10h で頭打ち → 9.5h は DAILY 超過なし。
        // 8h 超えなので INFO の 36 協定注意だけが出る。
        assert!(codes.contains(&"OVERTIME_REQUIRES_36AGREEMENT"), "{:?}", codes);
        assert!(!codes.contains(&"OVERTIME_NOT_ALLOWED"), "{:?}", codes);
    }

    #[test]
    fn check_violations_break_insufficient_is_blocker_over_8h() {
        let slots = vec![slot("08:00", "17:00"), slot("17:00", "17:30")];
        // 勤務 9.5h で休憩 0 分 → 法定 60 分不足
        let requirements = vec![RequirementRowInput {
            day: DAY1.to_string(),
            slot: slots[0].clone(),
            needed_staff: 1,
            needed_qualified: 0,
            slot_kind: Some("通常保育".to_string()),
            is_binding: true,
        }];
        let staff = vec![StaffInput {
            staff_id: "s1".to_string(),
            roles: vec!["保育士".to_string()],
            is_placeable: Some(true),
        }];
        let assignments = vec![
            assignment("s1", DAY1, "08:00-17:00", "勤務"),
            assignment("s1", DAY1, "17:00-17:30", "勤務"),
        ];
        let mut contracts = BTreeMap::new();
        contracts.insert(
            "s1".to_string(),
            ContractInput {
                employment_type: Some("パート".to_string()),
                daily_hours: 10.0,
                overtime_allowed: true,
                has_36_agreement: true,
                ..ContractInput::default_parts()
            },
        );
        let input = GapAnalysisInput {
            requirements,
            slots,
            staff,
            assignments,
            contracts,
            ..GapAnalysisInput::minimal()
        };
        let output = check_violations(&input);
        let brk = output
            .violations
            .iter()
            .find(|v| v.code == "BREAK_INSUFFICIENT")
            .expect("BREAK_INSUFFICIENT が出る");
        assert_eq!(brk.severity, "法令違反");
        assert_eq!(brk.detail["statutory_minutes"], 60);
    }

    #[test]
    fn check_violations_rest_hours_short() {
        // 1 日目 08:00-17:00 → 2 日目 03:00-08:00 = 10 時間休息（11 時間未満）
        let slots = vec![slot("08:00", "17:00"), slot("03:00", "08:00")];
        let requirements = vec![
            RequirementRowInput {
                day: DAY1.to_string(),
                slot: slots[0].clone(),
                needed_staff: 1,
                needed_qualified: 0,
                slot_kind: Some("通常保育".to_string()),
                is_binding: true,
            },
            RequirementRowInput {
                day: DAY2.to_string(),
                slot: slots[1].clone(),
                needed_staff: 1,
                needed_qualified: 0,
                slot_kind: Some("通常保育".to_string()),
                is_binding: true,
            },
        ];
        let staff = vec![StaffInput {
            staff_id: "s1".to_string(),
            roles: vec!["保育士".to_string()],
            is_placeable: Some(true),
        }];
        let assignments = vec![
            assignment("s1", DAY1, "08:00-17:00", "勤務"),
            assignment("s1", DAY2, "03:00-08:00", "勤務"),
        ];
        let mut contracts = BTreeMap::new();
        contracts.insert(
            "s1".to_string(),
            ContractInput {
                employment_type: Some("パート".to_string()),
                daily_hours: 8.0,
                min_rest_hours: 11.0,
                ..ContractInput::default_parts()
            },
        );
        let input = GapAnalysisInput {
            requirements,
            slots,
            staff,
            assignments,
            contracts,
            ..GapAnalysisInput::minimal()
        };
        let output = check_violations(&input);
        let rest = output
            .violations
            .iter()
            .find(|v| v.code == "REST_HOURS_SHORT")
            .expect("REST_HOURS_SHORT が出る");
        assert_eq!(rest.day.as_deref(), Some(DAY2));
        assert_eq!(rest.detail["rest_hours"], 10.0); // 17:00 → 03:00 = 10 時間
    }

    #[test]
    fn check_violations_rest_hours_ok_full_day_gap() {
        let slots = vec![slot("08:00", "17:00")];
        let requirements = vec![
            RequirementRowInput {
                day: DAY1.to_string(),
                slot: slots[0].clone(),
                needed_staff: 1,
                needed_qualified: 0,
                slot_kind: Some("通常保育".to_string()),
                is_binding: true,
            },
            RequirementRowInput {
                day: DAY2.to_string(),
                slot: slots[0].clone(),
                needed_staff: 1,
                needed_qualified: 0,
                slot_kind: Some("通常保育".to_string()),
                is_binding: true,
            },
        ];
        let staff = vec![StaffInput {
            staff_id: "s1".to_string(),
            roles: vec!["保育士".to_string()],
            is_placeable: Some(true),
        }];
        let assignments = vec![
            assignment("s1", DAY1, "08:00-17:00", "勤務"),
            assignment("s1", DAY2, "08:00-17:00", "勤務"),
        ];
        let mut contracts = BTreeMap::new();
        contracts.insert(
            "s1".to_string(),
            ContractInput {
                employment_type: Some("パート".to_string()),
                daily_hours: 8.0,
                min_rest_hours: 11.0,
                ..ContractInput::default_parts()
            },
        );
        let input = GapAnalysisInput {
            requirements,
            slots,
            staff,
            assignments,
            contracts,
            ..GapAnalysisInput::minimal()
        };
        let output = check_violations(&input);
        // 17:00 → 翌 08:00 = 15 時間 → REST_HOURS_SHORT なし
        assert!(
            !output.violations.iter().any(|v| v.code == "REST_HOURS_SHORT"),
            "{:?}",
            output.violations
        );
    }

    #[test]
    fn check_violations_consecutive_days_cap() {
        let slots = vec![slot("08:00", "17:00")];
        let days = [DAY1, DAY2, DAY3];
        let requirements: Vec<RequirementRowInput> = days
            .iter()
            .map(|d| RequirementRowInput {
                day: d.to_string(),
                slot: slots[0].clone(),
                needed_staff: 1,
                needed_qualified: 0,
                slot_kind: Some("通常保育".to_string()),
                is_binding: true,
            })
            .collect();
        let staff = vec![StaffInput {
            staff_id: "s1".to_string(),
            roles: vec!["保育士".to_string()],
            is_placeable: Some(true),
        }];
        let assignments: Vec<AssignmentInput> = days
            .iter()
            .map(|d| assignment("s1", d, "08:00-17:00", "勤務"))
            .collect();
        let mut contracts = BTreeMap::new();
        contracts.insert(
            "s1".to_string(),
            ContractInput {
                employment_type: Some("パート".to_string()),
                daily_hours: 8.0,
                max_consecutive_days: 2,
                ..ContractInput::default_parts()
            },
        );
        let input = GapAnalysisInput {
            requirements,
            slots,
            staff,
            assignments,
            contracts,
            ..GapAnalysisInput::minimal()
        };
        let output = check_violations(&input);
        let consec = output
            .violations
            .iter()
            .find(|v| v.code == "CONSECUTIVE_DAYS")
            .expect("CONSECUTIVE_DAYS が出る");
        assert_eq!(consec.detail["streak"], 3);
        assert_eq!(consec.detail["cap"], 2);
    }

    #[test]
    fn check_violations_work_on_closed_day_and_unavailable() {
        let slots = vec![slot("08:00", "17:00")];
        let requirements = vec![RequirementRowInput {
            day: DAY1.to_string(),
            slot: slots[0].clone(),
            needed_staff: 1,
            needed_qualified: 0,
            slot_kind: Some("通常保育".to_string()),
            is_binding: true,
        }];
        let staff = vec![StaffInput {
            staff_id: "s1".to_string(),
            roles: vec!["保育士".to_string()],
            is_placeable: Some(true),
        }];
        let assignments = vec![assignment("s1", DAY1, "08:00-17:00", "勤務")];
        let settings = FacilitySettingsInput {
            closed_days: vec![DAY1.to_string()],
            ..Default::default()
        };
        let mut preferences = BTreeMap::new();
        preferences.insert(
            "s1".to_string(),
            PreferencesInput {
                unavailable: vec![UnavailabilityInput {
                    day: DAY1.to_string(),
                    start: "00:00".to_string(),
                    end: "23:59".to_string(),
                }],
                avoid_early: false,
                avoid_late: false,
                max_early_shifts: 4,
                max_late_shifts: 4,
            },
        );
        let input = GapAnalysisInput {
            requirements,
            slots,
            staff,
            assignments,
            settings,
            preferences,
            ..GapAnalysisInput::minimal()
        };
        let output = check_violations(&input);
        let codes: Vec<&str> = output.violations.iter().map(|v| v.code.as_str()).collect();
        assert!(codes.contains(&"WORK_ON_CLOSED_DAY"), "{:?}", codes);
        assert!(codes.contains(&"WORK_ON_UNAVAILABLE"), "{:?}", codes);
    }

    #[test]
    fn check_violations_weekly_hours_exceeded_no_36() {
        // 7 日ぶん 9 時間勤務（36 協定なし）→ 週 63h で法令違反
        let slots = vec![slot("08:00", "17:00")];
        let days: Vec<String> = (1..=7).map(|d| format!("2026-12-{:02}", d)).collect();
        let requirements: Vec<RequirementRowInput> = days
            .iter()
            .map(|d| RequirementRowInput {
                day: d.clone(),
                slot: slots[0].clone(),
                needed_staff: 1,
                needed_qualified: 0,
                slot_kind: Some("通常保育".to_string()),
                is_binding: true,
            })
            .collect();
        let staff = vec![StaffInput {
            staff_id: "s1".to_string(),
            roles: vec!["保育士".to_string()],
            is_placeable: Some(true),
        }];
        let assignments: Vec<AssignmentInput> = days
            .iter()
            .map(|d| assignment("s1", d, "08:00-17:00", "勤務"))
            .collect();
        let mut contracts = BTreeMap::new();
        contracts.insert(
            "s1".to_string(),
            ContractInput {
                employment_type: Some("パート".to_string()),
                daily_hours: 10.0,
                overtime_allowed: true,
                has_36_agreement: false,
                ..ContractInput::default_parts()
            },
        );
        let input = GapAnalysisInput {
            requirements,
            slots,
            staff,
            assignments,
            contracts,
            ..GapAnalysisInput::minimal()
        };
        let output = check_violations(&input);
        assert!(
            output
                .violations
                .iter()
                .any(|v| v.code == "WEEKLY_HOURS_EXCEEDED_NO_36"),
            "{:?}",
            output.violations.iter().map(|v| &v.code).collect::<Vec<_>>()
        );
    }

    #[test]
    fn check_violations_not_placed_role_info() {
        let slots = vec![slot("08:00", "17:00")];
        let requirements = vec![RequirementRowInput {
            day: DAY1.to_string(),
            slot: slots[0].clone(),
            needed_staff: 0,
            needed_qualified: 0,
            slot_kind: Some("通常保育".to_string()),
            is_binding: true,
        }];
        let staff = vec![StaffInput {
            staff_id: "cook".to_string(),
            roles: vec!["調理員".to_string()],
            is_placeable: None,
        }];
        let input = GapAnalysisInput {
            requirements,
            slots,
            staff,
            assignments: Vec::new(),
            ..GapAnalysisInput::minimal()
        };
        let output = check_violations(&input);
        assert!(
            output.violations.iter().any(|v| v.code == "NOT_PLACED_ROLE"),
            "{:?}",
            output.violations
        );
    }

    #[test]
    fn aggregate_violations_merges_same_key() {
        let v1 = ViolationOutput {
            severity: "法令違反".to_string(),
            code: "SHORTFALL_STAFF".to_string(),
            message: "m1".to_string(),
            day: Some(DAY1.to_string()),
            slot_label: Some("07:00-07:30".to_string()),
            staff_id: None,
            detail: serde_json::json!({}),
        };
        let v2 = ViolationOutput {
            slot_label: Some("07:30-08:00".to_string()),
            message: "m2".to_string(),
            ..v1.clone()
        };
        let merged = aggregate_violations(vec![v1, v2]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].message, "m1（他 1 箇所）");
        assert_eq!(merged[0].detail["count"], 2);
        assert_eq!(
            merged[0].detail["slots"],
            serde_json::json!(["07:00-07:30", "07:30-08:00"])
        );
    }

    #[test]
    fn aggregate_violations_keeps_order_and_singletons() {
        let a = ViolationOutput {
            severity: "要調整".to_string(),
            code: "A".to_string(),
            message: "a".to_string(),
            day: Some(DAY1.to_string()),
            slot_label: None,
            staff_id: Some("s1".to_string()),
            detail: serde_json::json!({}),
        };
        let b = ViolationOutput {
            code: "B".to_string(),
            message: "b".to_string(),
            ..a.clone()
        };
        let merged = aggregate_violations(vec![a, b]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].code, "A");
        assert_eq!(merged[1].code, "B");
    }

    #[test]
    fn check_violations_sorts_blockers_first() {
        let slots = vec![slot("08:00", "17:00")];
        let requirements = vec![RequirementRowInput {
            day: DAY1.to_string(),
            slot: slots[0].clone(),
            needed_staff: 2,
            needed_qualified: 1,
            slot_kind: Some("通常保育".to_string()),
            is_binding: true,
        }];
        let staff = vec![StaffInput {
            staff_id: "s1".to_string(),
            roles: vec!["保育士".to_string()],
            is_placeable: Some(true),
        }];
        let assignments = vec![assignment("s1", DAY1, "08:00-17:00", "勤務")];
        let input = GapAnalysisInput {
            requirements,
            slots,
            staff,
            assignments,
            ..GapAnalysisInput::minimal()
        };
        let output = check_violations(&input);
        // 最初の違反は BLOCKER（SHORTFALL_STAFF または SHORTFALL_QUALIFIED）
        assert_eq!(output.violations[0].severity, "法令違反");
    }

    #[test]
    fn analyze_gap_overnight_slot_label() {
        // 23:30-24:00 のラベル形式を確認（Python Slot.label と同一）
        let s = slot("23:30", "00:00");
        assert_eq!(s.label(), "23:30-24:00");
        assert_eq!(s.end_minutes().unwrap(), 24 * 60);
        assert_eq!(s.minutes().unwrap(), 30);
    }

    #[test]
    fn contract_hours_band_weekly_only() {
        let c = ContractInput {
            weekly_hours: 40.0,
            min_monthly_hours: 0.0,
            max_monthly_hours: 200.0,
            ..ContractInput::default_parts()
        };
        // 7 日: expected = 40、hi = max(46, 200/4.345=46.03) = 46.03（Python と同一式）
        let (hi, lo) = contract_hours_band(&c, 7);
        assert_eq!(hi, 46.03);
        assert_eq!(lo, Some(34.0));
        // 3 日: 月間下限は判定しない
        let (hi3, lo3) = contract_hours_band(&c, 3);
        // max(40×3/7×1.15=19.714, 200/4.345×3/7=19.727) = 19.73（Python と同一式）
        assert_eq!(hi3, 19.73);
        assert_eq!(lo3, None);
    }
}
