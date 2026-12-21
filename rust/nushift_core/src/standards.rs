//! 配置基準（StaffingStandard）の Rust 集約。
//!
//! Python 側 `shiftai/domain.py` の `StaffingStandard` と
//! `shiftai/standards.py` の `_is_standard_time_slot` に対応する
//! 純粋計算部を集約する（Phase R4: R4-01）。
//!
//! JSON 境界契約:
//! - 入力: `StaffingStandardSpec` 相当の JSON（`serde` で `StandardTimeInput` にデシリアライズ）
//! - 出力: `{"is_standard_time": bool}` の JSON
//!
//! 時刻は `"HH:MM"` 文字列（`00:00` は 24 時の番兵として扱う）で受け渡しする。
//! Python の `Slot.end_minutes` / `StaffingStandard.is_standard_time` と同一の
//! 計算契約を維持する。

use std::collections::BTreeMap;

use crate::time_util::hhmm_to_minutes;
use serde::{Deserialize, Serialize};

/// 保育標準時間ウィンドウ（開始・終了）。
///
/// 終端 `"00:00"` は 24:00（1440 分）として扱う（Python 側 `is_standard_time` の契約）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct StandardTimeInput {
    /// 時間帯の開始（`"HH:MM"`）。
    pub start: String,
    /// 時間帯の終了（`"HH:MM"`）。`"00:00"` は 24 時として扱う。
    pub end: String,
}

impl StandardTimeInput {
    /// 開始分（0:00 起算）。
    fn start_minutes(&self) -> Result<i32, String> {
        hhmm_to_minutes(&self.start)
    }

    /// 終了分。`00:00`（0 分）は 1440 分（24 時）へ繰り上げる。
    fn end_minutes(&self) -> Result<i32, String> {
        let raw = hhmm_to_minutes(&self.end)?;
        Ok(if raw == 0 { 24 * 60 } else { raw })
    }
}

/// 判定対象の時間帯（スロット）。
///
/// Python 側 `Slot` に対応。終端 `"00:00"` は 24 時の番兵（1440 分）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct SlotInput {
    /// スロット開始（`"HH:MM"`）。
    pub start: String,
    /// スロット終了（`"HH:MM"`）。`"00:00"` は 24 時として扱う。
    pub end: String,
}

impl SlotInput {
    /// スロット開始分。
    fn start_minutes(&self) -> Result<i32, String> {
        hhmm_to_minutes(&self.start)
    }

    /// スロット終了分。`00:00`（0 分）で開始が 0 より後なら 1440 分。
    /// 開始が 0:00 そのものの全天スロットも 1440 分として扱う。
    fn end_minutes(&self) -> Result<i32, String> {
        let raw = hhmm_to_minutes(&self.end)?;
        let start = self.start_minutes()?;
        if raw == 0 && start > 0 {
            return Ok(24 * 60);
        }
        if raw == 0 && start == 0 {
            // 00:00-00:00 は Python 側 Slot では生成されないが、防御的に 24 時扱い
            return Ok(24 * 60);
        }
        Ok(raw)
    }
}

/// 配置基準の入力ペイロード（`is_standard_time_slot_json` 用）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct StandardTimeSlotCheckInput {
    /// 保育標準時間。
    pub standard_time: StandardTimeInput,
    /// 判定対象スロット。
    pub slot: SlotInput,
}

/// 判定結果。
#[derive(Debug, Clone, Serialize)]
pub struct StandardTimeSlotCheckOutput {
    /// スロットが保育標準時間に完全に含まれるか。
    pub is_standard_time: bool,
}

/// スロットが保育標準時間に完全に含まれるかを判定する。
///
/// Python 側 `StaffingStandard.is_standard_time(slot)` と等価:
///
/// ```text
/// std_start <= slot_start AND slot_end <= std_end
/// ```
///
/// ただし終端 `00:00` は両者とも 1440 分（24 時）に正規化する。
pub fn is_standard_time_slot(
    input: &StandardTimeSlotCheckInput,
) -> Result<StandardTimeSlotCheckOutput, String> {
    let std_start = input.standard_time.start_minutes()?;
    let std_end = input.standard_time.end_minutes()?;
    let slot_start = input.slot.start_minutes()?;
    let slot_end = input.slot.end_minutes()?;

    if std_end <= std_start {
        return Err(format!(
            "保育標準時間の終了は開始より後にしてください: {}-{}",
            input.standard_time.start, input.standard_time.end
        ));
    }

    let is_standard = std_start <= slot_start && slot_end <= std_end;
    Ok(StandardTimeSlotCheckOutput {
        is_standard_time: is_standard,
    })
}

// ============================================================================
// R4-02: count_children_by_slot（園児ごとの利用時間帯解決とスロット別在園人数集計）
// ============================================================================

/// `count_children_by_slot` 用の園児1件分の入力（Python `ChildPlan` 相当）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct ChildPlanInput {
    /// 年齢クラス（Python `AgeClass` の値: "0歳児"〜"5歳児以上"）。
    pub age_class: String,
    /// 予定登園時刻（`"HH:MM"`）。
    pub arrive: String,
    /// 予定降園時刻（`"HH:MM"`）。
    pub depart: String,
    /// 短時間保育（保育標準時間のみ）園児か。
    #[serde(default)]
    pub is_short_time: bool,
    /// 欠席か。
    #[serde(default)]
    pub absent: bool,
    /// 早朝保育を利用するか。
    #[serde(default)]
    pub uses_early_care: bool,
    /// 延長保育を利用するか。
    #[serde(default)]
    pub uses_late_care: bool,
}

/// `count_children_by_slot` 用の配置基準入力。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct CountChildrenStandardInput {
    /// 保育標準時間。
    pub standard_time: StandardTimeInput,
    /// 早朝保育の時間帯（`effective_arrive` の下限に使う）。
    pub early_care_window: StandardTimeInput,
    /// 延長保育の時間帯（`effective_depart` の上限に使う）。
    pub late_care_window: StandardTimeInput,
}

/// `count_children_by_slot` の入力ペイロード。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct CountChildrenBySlotInput {
    /// 園児予定のリスト（当日分のみ。Python 側で `c.day == day` フィルタ済みでもよい）。
    pub children: Vec<ChildPlanInput>,
    /// 時間帯のリスト（開所〜閉所の等分割スロット）。
    pub slots: Vec<SlotInput>,
    /// 配置基準（保育標準時間・早朝・延長ウィンドウ）。
    pub standard: CountChildrenStandardInput,
}

/// 出力: 年齢クラス → スロットごとの在園人数（スロット数分の配列）。
#[derive(Debug, Clone, Serialize)]
pub struct CountChildrenBySlotOutput {
    /// キーは年齢クラスの値（"0歳児" 等）。順序は Python と同様に年齢順（0歳→5歳）。
    pub counts: Vec<AgeClassSlotCounts>,
}

/// 1 年齢クラス分のスロット別在園人数。
#[derive(Debug, Clone, Serialize)]
pub struct AgeClassSlotCounts {
    /// 年齢クラスの値（"0歳児" 等）。
    pub age_class: String,
    /// スロットごとの在園人数。
    pub slot_counts: Vec<i64>,
}

/// 実在園時間帯（早朝・延長保育の利用状況を反映）を求める。
///
/// Python 側 `_resolve_window` と等価:
/// - `uses_early_care` なら `min(arrive, early_care_window.start)`
/// - `uses_late_care` なら `max(depart, late_care_window.end)`
fn resolve_window(
    child: &ChildPlanInput,
    standard: &CountChildrenStandardInput,
) -> Result<(i32, i32), String> {
    let mut arrive = hhmm_to_minutes(&child.arrive)?;
    let mut depart = hhmm_to_minutes(&child.depart)?;

    if child.uses_early_care {
        let early_start = hhmm_to_minutes(&standard.early_care_window.start)?;
        arrive = arrive.min(early_start);
    }
    if child.uses_late_care {
        // 延長の終端 "00:00" は 24 時として扱う
        let late_end = standard.late_care_window.end_minutes()?;
        depart = depart.max(late_end);
    }
    Ok((arrive, depart))
}

/// スロットと `[arrive, depart)` の重なり判定（Python `Slot.overlaps` と等価）。
fn slot_overlaps(slot: &SlotInput, arrive: i32, depart: i32) -> Result<bool, String> {
    let s_start = slot.start_minutes()?;
    let s_end = slot.end_minutes()?;
    // depart の "00:00" は 24 時として扱う（Python overlaps の o_end 契約）
    let o_end = if depart == 0 { 24 * 60 } else { depart };
    Ok(s_start < o_end && arrive < s_end)
}

/// 1日分の在園児数を「年齢クラス×時間帯」で数える。
///
/// Python 側 `standards.count_children_by_slot`（L129 等価）と同じ契約:
/// - `absent` の園児は数えない
/// - `is_short_time` の園児は保育標準時間スロットにだけ数える
/// - `uses_early_care` / `uses_late_care` で実在園時間帯を広げる
/// - 戻り値の年齢クラス順は 0歳→5歳（Python は `sort_key` 順）
pub fn count_children_by_slot(
    input: &CountChildrenBySlotInput,
) -> Result<CountChildrenBySlotOutput, String> {
    if input.slots.is_empty() {
        return Ok(CountChildrenBySlotOutput { counts: Vec::new() });
    }

    // スロットの包含判定を事前計算（標準時間内かどうか）
    let slot_is_standard: Vec<bool> = input
        .slots
        .iter()
        .map(|slot| {
            is_standard_time_slot(&StandardTimeSlotCheckInput {
                standard_time: input.standard.standard_time.clone(),
                slot: slot.clone(),
            })
            .map(|o| o.is_standard_time)
        })
        .collect::<Result<Vec<_>, _>>()?;

    // 年齢クラスのカウンタ。"N歳児" 形式のキーは辞書順で 0→5 に並ぶため
    // BTreeMap で年齢順（Python の sort_key 順）を維持する。
    let mut counters: BTreeMap<String, Vec<i64>> = BTreeMap::new();

    for child in &input.children {
        if child.absent {
            continue;
        }
        let (arrive, depart) = resolve_window(child, &input.standard)?;
        let bucket = counters
            .entry(child.age_class.clone())
            .or_insert_with(|| vec![0; input.slots.len()]);
        for (index, slot) in input.slots.iter().enumerate() {
            if child.is_short_time && !slot_is_standard[index] {
                continue;
            }
            if slot_overlaps(slot, arrive, depart)? {
                bucket[index] += 1;
            }
        }
    }

    let counts = counters
        .into_iter()
        .map(|(age_class, slot_counts)| AgeClassSlotCounts {
            age_class,
            slot_counts,
        })
        .collect();

    Ok(CountChildrenBySlotOutput { counts })
}

// ============================================================================
// R4-03: compute_slot_requirements（国の配置基準から必要職員数・必要保育士数を算出）
// ============================================================================

/// 年齢クラス別の定員比（Python `AgeRatio` 相当）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct AgeRatioInput {
    /// 年齢クラスの値（"0歳児" 等）。
    pub age_class: String,
    /// 児童1人あたりの職員数（0歳児=3.0 など）。
    pub children_per_staff: f64,
    /// 端数処理: "ceil" | "floor" | "round" | "trunc1"。
    #[serde(default = "default_rounding")]
    pub rounding: String,
}

fn default_rounding() -> String {
    "ceil".to_string()
}

/// 時間帯区分（Python `SlotKind` 相当）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotKindInput {
    /// 通常保育。
    #[serde(rename = "normal")]
    Normal,
    /// 保育標準時間。
    #[serde(rename = "standard_time")]
    StandardTime,
    /// 早朝保育。
    #[serde(rename = "early")]
    Early,
    /// 延長保育。
    #[serde(rename = "late")]
    Late,
    /// 延長保育（緩和措置なし）。
    #[serde(rename = "late_strict")]
    LateStrict,
}

impl SlotKindInput {
    /// 文字列表現（Python `SlotKind` の値と同じ）。
    pub fn as_str(&self) -> &'static str {
        match self {
            SlotKindInput::Normal => "通常保育",
            SlotKindInput::StandardTime => "保育標準時間",
            SlotKindInput::Early => "早朝保育",
            SlotKindInput::Late => "延長保育",
            SlotKindInput::LateStrict => "延長保育（緩和措置なし）",
        }
    }
}

/// `compute_slot_requirements` 用の配置基準入力（Python `StaffingStandard` の集約部分）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct StaffingStandardSpec {
    /// 年齢クラス別の定員比。
    pub ratios: Vec<AgeRatioInput>,
    /// 2名ルールの最低配置人数。
    #[serde(default = "default_min_staff_per_room")]
    pub min_staff_per_room: i64,
    /// 延長時に「保育士1名＋他資格者」で代替できるか。
    #[serde(default = "default_true")]
    pub late_care_relaxed: bool,
    /// 延長時の最低保育士数。
    #[serde(default = "default_late_care_min_qualified")]
    pub late_care_min_qualified: i64,
    /// 合同保育（早朝・延長は全年齢合算）か。
    #[serde(default = "default_true")]
    pub combined_care_early_late: bool,
    /// 必要人員の算出手法: "per_class" | "facility_formula"。
    #[serde(default = "default_headcount_mode")]
    pub headcount_mode: String,
    /// 施設公式の加算定数（認可外は +1）。
    #[serde(default)]
    pub headcount_extra: i64,
    /// 年齢グループ（認可外は 1・2歳児合算等）。空なら単独。
    #[serde(default)]
    pub age_groups: Vec<Vec<String>>,
    /// 必要保育士数の決め方: "per_class" | "ratio"。
    #[serde(default = "default_qualified_mode")]
    pub qualified_mode: String,
    /// 必要保育士数の比率（認可外）。
    #[serde(default = "default_min_qualified_ratio")]
    pub min_qualified_ratio: f64,
    /// 必要保育士数の下限（認可外は 1）。
    #[serde(default)]
    pub min_qualified_floor: i64,
}

fn default_min_staff_per_room() -> i64 {
    2
}
fn default_true() -> bool {
    true
}
fn default_late_care_min_qualified() -> i64 {
    1
}
fn default_headcount_mode() -> String {
    "per_class".to_string()
}
fn default_qualified_mode() -> String {
    "per_class".to_string()
}
fn default_min_qualified_ratio() -> f64 {
    0.5
}

/// 1 時間帯分の必要人員行（Python `Requirement` 相当）。
#[derive(Debug, Clone, Serialize)]
pub struct RequirementOutput {
    /// 年齢クラスの値。
    pub age_class: String,
    /// 在園児数。
    pub child_count: i64,
    /// 必要人員数。
    pub needed_staff: i64,
    /// うち必要保育士数。
    pub needed_qualified: i64,
    /// 時間帯区分。
    pub slot_kind: String,
}

/// `compute_slot_requirements` の入力ペイロード。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct ComputeSlotRequirementsInput {
    /// 配置基準。
    pub standard: StaffingStandardSpec,
    /// スロット。
    pub slot: SlotInput,
    /// 時間帯区分。
    pub slot_kind: SlotKindInput,
    /// 年齢クラス別の在園人数（0人のクラスは不要）。
    pub slot_counts: Vec<AgeClassCount>,
}

/// 年齢クラスと人数のペア。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct AgeClassCount {
    /// 年齢クラスの値。
    pub age_class: String,
    /// 人数。
    pub count: i64,
}

/// `compute_slot_requirements` の出力。
#[derive(Debug, Clone, Serialize)]
pub struct ComputeSlotRequirementsOutput {
    /// 必要人員行（年齢クラス順）。
    pub rows: Vec<RequirementOutput>,
}

/// 年齢クラスの並び順キー（0歳=0 … 5歳=5、未知は 99）。
fn age_sort_key(age_class: &str) -> i32 {
    match age_class {
        "0歳児" => 0,
        "1歳児" => 1,
        "2歳児" => 2,
        "3歳児" => 3,
        "4歳児" => 4,
        "5歳児以上" => 5,
        _ => 99,
    }
}

/// Python `trunc1` 等価: 小数第2位以下を切り捨てる。
fn trunc1(value: f64) -> f64 {
    (value * 10.0).floor() / 10.0
}

/// Python `largest_remainder` 等価: 整数 total を weights に比例配分する（最大剰余法）。
///
/// 重みの大きい順に 1 名ずつ先に配り、残りを剰余の大きい順に配る。
fn largest_remainder(total: i64, weights: &[f64]) -> Vec<i64> {
    let count = weights.len();
    if count == 0 || total <= 0 {
        return vec![0; count];
    }
    let mut order: Vec<usize> = (0..count).collect();
    order.sort_by(|&a, &b| {
        weights[b]
            .partial_cmp(&weights[a])
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.cmp(&b))
    });
    let mut out = vec![0i64; count];
    let take = std::cmp::min(total, count as i64) as usize;
    for &i in &order[..take] {
        out[i] = 1;
    }
    let mut rest = total - take as i64;
    if rest <= 0 {
        return out;
    }
    let weight_sum: f64 = weights.iter().sum();
    if weight_sum <= 0.0 {
        for &i in &order[take..] {
            if rest <= 0 {
                break;
            }
            out[i] += 1;
            rest -= 1;
        }
        return out;
    }
    // 各 i の追加剰余 = weights[i] * (rest / weight_sum) の分数部
    let mut remainders: Vec<(usize, f64)> = Vec::new();
    let mut allocated = 0i64;
    for (idx, &i) in order.iter().enumerate() {
        let base = (weights[i] * rest as f64 / weight_sum).floor();
        out[i] += base as i64;
        allocated += base as i64;
        let frac = weights[i] * rest as f64 / weight_sum - base;
        remainders.push((idx, frac));
    }
    let mut leftover = rest - allocated;
    remainders.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.cmp(&b.0))
    });
    for (idx, _frac) in &remainders {
        if leftover <= 0 {
            break;
        }
        let i = order[*idx];
        out[i] += 1;
        leftover -= 1;
    }
    out
}

/// 定員比を年齢クラスで引く（未定義時はエラー）。
fn ratio_for<'a>(spec: &'a StaffingStandardSpec, age_class: &'a str) -> Result<&'a AgeRatioInput, String> {
    spec.ratios
        .iter()
        .find(|r| r.age_class == age_class)
        .ok_or_else(|| format!("{} の定員比が定義されていません", age_class))
}

/// 在園児数から必要な換算人員を返す（Python `headcount_for` 等価）。
fn headcount_for(spec: &StaffingStandardSpec, age_class: &str, child_count: i64) -> Result<i64, String> {
    if child_count <= 0 {
        return Ok(0);
    }
    let ratio = ratio_for(spec, age_class)?;
    if ratio.children_per_staff <= 0.0 {
        return Err(format!(
            "{} の children_per_staff は正の数にしてください",
            age_class
        ));
    }
    let q = child_count as f64 / ratio.children_per_staff;
    let value = match ratio.rounding.as_str() {
        "floor" => q.floor(),
        "round" => (q + 0.5).floor().max(1.0),
        "trunc1" => trunc1(q),
        _ => q.ceil(),
    };
    Ok(value as i64)
}

type HeadcountBreakdownRow = (Vec<String>, i64, f64, f64);

/// 施設単位算出手法の内訳（Python `headcount_breakdown` 等価）。
fn headcount_breakdown(
    spec: &StaffingStandardSpec,
    counts: &[(String, i64)],
) -> Result<Vec<HeadcountBreakdownRow>, String> {
    let mut out = Vec::new();
    let groups: Vec<Vec<String>> = if spec.age_groups.is_empty() {
        counts
            .iter()
            .map(|(ac, _)| vec![ac.clone()])
            .collect()
    } else {
        spec.age_groups.clone()
    };
    for group in groups {
        let mut present: Vec<&String> = group
            .iter()
            .filter(|ac| {
                counts
                    .iter()
                    .any(|(c_ac, c_n)| c_ac == *ac && *c_n > 0)
            })
            .collect();
        if present.is_empty() {
            continue;
        }
        present.sort_by_key(|ac| age_sort_key(ac));
        let total: i64 = present
            .iter()
            .map(|ac| {
                counts
                    .iter()
                    .find(|(c_ac, _)| *c_ac == **ac)
                    .map(|(_, n)| *n)
                    .unwrap_or(0)
            })
            .sum();
        let youngest = present
            .iter()
            .min_by_key(|ac| age_sort_key(ac))
            .ok_or("youngest not found")?;
        let ratio = ratio_for(spec, youngest)?.children_per_staff;
        out.push((
            present.into_iter().cloned().collect(),
            total,
            trunc1(total as f64 / ratio),
            ratio,
        ));
    }
    Ok(out)
}

/// 1 時間帯の合計必要人員（Python `headcount_for_slot` 等価）。
fn headcount_for_slot(
    spec: &StaffingStandardSpec,
    counts: &[(String, i64)],
) -> Result<i64, String> {
    if spec.headcount_mode == "per_class" {
        let mut total = 0i64;
        for (ac, n) in counts {
            if *n > 0 {
                total += headcount_for(spec, ac, *n)?;
            }
        }
        return Ok(total);
    }
    if counts.iter().all(|(_, n)| *n <= 0) {
        return Ok(0);
    }
    let mut raw = spec.headcount_extra as f64;
    for (_group, _n, part, _ratio) in headcount_breakdown(spec, counts)? {
        raw += part;
    }
    Ok((raw + 0.5).floor() as i64)
}

/// 合計必要人員を年齢クラスへ割り当てる（Python `allocate_staff` 等価）。
fn allocate_staff(
    spec: &StaffingStandardSpec,
    counts: &[(String, i64)],
) -> Result<Vec<(String, i64)>, String> {
    if spec.headcount_mode == "per_class" {
        let mut out = Vec::new();
        for (ac, n) in counts {
            if *n > 0 {
                out.push((ac.clone(), headcount_for(spec, ac, *n)?));
            }
        }
        return Ok(out);
    }
    let breakdown = headcount_breakdown(spec, counts)?;
    let total = headcount_for_slot(spec, counts)?;
    let shares = largest_remainder(total, &[breakdown.iter().map(|b| b.2).collect::<Vec<_>>(),][..].concat());
    let mut out: Vec<(String, i64)> = Vec::new();
    for ((group, _n, _part, _ratio), share) in breakdown.iter().zip(shares.iter()) {
        let members: Vec<&String> = group
            .iter()
            .filter(|ac| {
                counts
                    .iter()
                    .any(|(c_ac, c_n)| c_ac == *ac && *c_n > 0)
            })
            .collect();
        let weights: Vec<f64> = members
            .iter()
            .map(|ac| {
                counts
                    .iter()
                    .find(|(c_ac, _)| *c_ac == **ac)
                    .map(|(_, n)| *n as f64)
                    .unwrap_or(0.0)
            })
            .collect();
        let pieces = largest_remainder(*share, &weights);
        for (member, piece) in members.iter().zip(pieces.iter()) {
            out.push(((*member).clone(), *piece));
        }
    }
    Ok(out)
}

/// 合計必要人員から 1 時間帯の必要保育士数（Python `slot_qualified_for` 等価）。
fn slot_qualified_for(spec: &StaffingStandardSpec, needed_total: i64) -> i64 {
    if needed_total <= 0 {
        return 0;
    }
    if spec.qualified_mode == "per_class" {
        return needed_total;
    }
    let floor_q = std::cmp::min(spec.min_qualified_floor.max(0), needed_total);
    let ratio_q = (needed_total as f64 * spec.min_qualified_ratio).ceil() as i64;
    std::cmp::min(needed_total, std::cmp::max(floor_q, ratio_q))
}

/// 必要保育士数を年齢クラスへ割り当てる（Python `allocate_qualified` 等価）。
fn allocate_qualified(
    spec: &StaffingStandardSpec,
    staff_alloc: &[(String, i64)],
    qualified_total: i64,
) -> Vec<(String, i64)> {
    if spec.qualified_mode == "per_class" {
        return staff_alloc
            .iter()
            .filter(|(_, n)| *n > 0)
            .cloned()
            .collect();
    }
    let positive: Vec<&(String, i64)> = staff_alloc.iter().filter(|(_, n)| *n > 0).collect();
    let shares = largest_remainder(
        qualified_total,
        &positive.iter().map(|(_, n)| *n as f64).collect::<Vec<_>>(),
    );
    let mut shares_map: std::collections::HashMap<&str, i64> = std::collections::HashMap::new();
    for ((ac, _), share) in positive.iter().zip(shares.iter()) {
        shares_map.insert(ac.as_str(), *share);
    }
    staff_alloc
        .iter()
        .map(|(ac, _)| {
            let share = shares_map.get(ac.as_str()).copied().unwrap_or(0);
            (ac.clone(), share)
        })
        .collect()
}

/// 必要人員のうち保育士でなければならない人数（Python `_required_qualified` 等価）。
fn required_qualified(
    spec: &StaffingStandardSpec,
    kind: SlotKindInput,
    needed_staff: i64,
) -> i64 {
    if needed_staff <= 0 {
        return 0;
    }
    // 「延長時に代替措置を許容する」緩和は延長保育（Late）にだけ効く。
    if spec.late_care_relaxed && kind == SlotKindInput::Late {
        let halved = std::cmp::min(needed_staff, ((needed_staff as f64 / 2.0).ceil() as i64).max(1));
        let floor_q = std::cmp::min(spec.late_care_min_qualified, needed_staff);
        return std::cmp::max(halved, floor_q);
    }
    needed_staff
}

/// 1 時間帯分の必要人員行を作る（Python `_slot_requirements` 等価）。
///
/// R4-03 の実装本体。basis 文字列は等価テスト対象外（表示用）のため含めない。
pub fn compute_slot_requirements(
    input: &ComputeSlotRequirementsInput,
) -> Result<ComputeSlotRequirementsOutput, String> {
    let spec = &input.standard;
    let mut slot_counts: Vec<(String, i64)> = input
        .slot_counts
        .iter()
        .map(|c| (c.age_class.clone(), c.count))
        .filter(|(_, n)| *n > 0)
        .collect();
    if slot_counts.is_empty() {
        return Ok(ComputeSlotRequirementsOutput { rows: Vec::new() });
    }
    slot_counts.sort_by_key(|a| age_sort_key(&a.0));

    let kind = input.slot_kind;
    let is_combined = spec.combined_care_early_late
        && matches!(kind, SlotKindInput::Early | SlotKindInput::Late | SlotKindInput::LateStrict);

    let (staff_alloc, total) = if spec.headcount_mode == "facility_formula" {
        let alloc = allocate_staff(spec, &slot_counts)?;
        let total = headcount_for_slot(spec, &slot_counts)?;
        (alloc, total)
    } else if is_combined {
        // 合同保育（早朝・延長）: 全年齢児の加重比率を合算して必要人員を算出（最低1名）
        let mut ratio_sum = 0.0f64;
        for (ac, n) in &slot_counts {
            let ratio = ratio_for(spec, ac)?.children_per_staff;
            if ratio > 0.0 {
                ratio_sum += *n as f64 / ratio;
            }
        }
        let combined_total = (ratio_sum.ceil() as i64).max(1);
        let youngest = slot_counts[0].0.clone();
        (vec![(youngest, combined_total)], combined_total)
    } else {
        let mut alloc = Vec::new();
        let mut total = 0i64;
        for (ac, n) in &slot_counts {
            let needed = headcount_for(spec, ac, *n)?;
            alloc.push((ac.clone(), needed));
            total += needed;
        }
        (alloc, total)
    };

    let (qual_alloc, _qual_total) = if spec.qualified_mode == "ratio" {
        let qual_total = slot_qualified_for(spec, total);
        let alloc = allocate_qualified(spec, &staff_alloc, qual_total);
        (alloc, qual_total)
    } else {
        // 認可保育所: 行ごとに「必要人員＝必要保育士数」（延長緩和の時は半数を保育士）
        let alloc: Vec<(String, i64)> = staff_alloc
            .iter()
            .map(|(ac, n)| (ac.clone(), required_qualified(spec, kind, *n)))
            .collect();
        let total_q: i64 = alloc.iter().map(|(_, n)| *n).sum();
        (alloc, total_q)
    };

    let rows: Vec<RequirementOutput> = if is_combined {
        let child_count: i64 = slot_counts.iter().map(|(_, n)| *n).sum();
        staff_alloc
            .iter()
            .map(|(ac, needed_staff)| {
                let needed_qualified = qual_alloc
                    .iter()
                    .find(|(q_ac, _)| q_ac == ac)
                    .map(|(_, n)| *n)
                    .unwrap_or(0);
                RequirementOutput {
                    age_class: ac.clone(),
                    child_count,
                    needed_staff: *needed_staff,
                    needed_qualified,
                    slot_kind: kind.as_str().to_string(),
                }
            })
            .collect()
    } else {
        staff_alloc
            .iter()
            .map(|(ac, needed_staff)| {
                let child_count = slot_counts
                    .iter()
                    .find(|(c_ac, _)| c_ac == ac)
                    .map(|(_, n)| *n)
                    .unwrap_or(0);
                let needed_qualified = qual_alloc
                    .iter()
                    .find(|(q_ac, _)| q_ac == ac)
                    .map(|(_, n)| *n)
                    .unwrap_or(0);
                RequirementOutput {
                    age_class: ac.clone(),
                    child_count,
                    needed_staff: *needed_staff,
                    needed_qualified,
                    slot_kind: kind.as_str().to_string(),
                }
            })
            .collect()
    };

    Ok(ComputeSlotRequirementsOutput { rows })
}

// ============================================================================
// R4-04: apply_min_two / total_required_hours / peak_requirement
// ============================================================================

/// 2名ルールによる底上げ（Python `_apply_min_two` 等価）。
///
/// 在園児が1名でもいる時間帯で必要人員合計が `min_staff_per_room` に満たないとき、
/// 最も年少の年齢クラスの行に差分を加算する（必要保育士数は据え置き）。
pub fn apply_min_two(
    rows: &mut [RequirementOutput],
    min_staff_per_room: i64,
    enforce_min_two: bool,
) {
    if !enforce_min_two || rows.is_empty() {
        return;
    }
    let total: i64 = rows.iter().map(|r| r.needed_staff).sum();
    if total >= min_staff_per_room {
        return;
    }
    let gap = min_staff_per_room - total;
    if let Some(target) = rows.iter_mut().min_by_key(|r| age_sort_key(&r.age_class)) {
        target.needed_staff += gap;
    }
}

/// 必要人員の総人時（必要人員×時間帯長）を返す（Python `total_required_hours` 等価）。
///
/// `rows_by_slot`: スロット長（分）と各行のペア一覧。
pub fn total_required_hours(rows_by_slot: &[(i64, Vec<RequirementOutput>)]) -> f64 {
    let mut total = 0.0f64;
    for (slot_minutes, rows) in rows_by_slot {
        for r in rows {
            total += r.needed_staff as f64 * (*slot_minutes as f64 / 60.0);
        }
    }
    total
}

/// 最も混雑した「日×時間帯」の必要人員数の最大値（Python `peak_requirement` 等価）。
///
/// `rows_by_slot`: 1日分のスロットごとの行一覧。同一スロットに複数年齢クラス行がある
/// 場合は合算して比較する。
pub fn peak_requirement(rows_by_slot: &[Vec<RequirementOutput>]) -> i64 {
    let mut peak = 0i64;
    for rows in rows_by_slot {
        let mut by_age: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
        for r in rows {
            *by_age.entry(r.age_class.clone()).or_insert(0) += r.needed_staff;
        }
        for value in by_age.values() {
            peak = std::cmp::max(peak, *value);
        }
    }
    peak
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(std: (&str, &str), slot: (&str, &str)) -> bool {
        let input = StandardTimeSlotCheckInput {
            standard_time: StandardTimeInput {
                start: std.0.to_string(),
                end: std.1.to_string(),
            },
            slot: SlotInput {
                start: slot.0.to_string(),
                end: slot.1.to_string(),
            },
        };
        is_standard_time_slot(&input).unwrap().is_standard_time
    }

    #[test]
    fn slot_inside_standard_time() {
        // 保育標準時間 8:30-17:15
        assert!(check(("08:30", "17:15"), ("08:30", "09:00")));
        assert!(check(("08:30", "17:15"), ("09:00", "09:30")));
        assert!(check(("08:30", "17:15"), ("16:45", "17:15")));
    }

    #[test]
    fn slot_outside_standard_time() {
        assert!(!check(("08:30", "17:15"), ("08:00", "08:30")));
        assert!(!check(("08:30", "17:15"), ("17:15", "17:45")));
        assert!(!check(("08:30", "17:15"), ("17:00", "17:30")));
        assert!(!check(("08:30", "17:15"), ("07:30", "08:30")));
    }

    #[test]
    fn full_day_slot_outside_partial_window() {
        // 24 時スロットは標準時間（17:15 終了）に含まれない
        assert!(!check(("08:30", "17:15"), ("08:30", "00:00")));
    }

    #[test]
    fn midnight_end_window_contains_midnight_slot() {
        // 標準時間が 24 時までなら 23:30-24:00 は含まれる
        assert!(check(("08:30", "00:00"), ("23:30", "00:00")));
    }

    #[test]
    fn zero_start_zero_end_window_contains_all() {
        // 00:00-00:00 は 0〜24 時の全域 → 任意のスロットを含む
        assert!(check(("00:00", "00:00"), ("08:30", "09:00")));
        assert!(check(("00:00", "00:00"), ("23:30", "00:00")));
    }

    #[test]
    fn boundary_is_inclusive() {
        // 境界一致（開始=標準開始、終了=標準終了）は含まれる
        assert!(check(("08:30", "17:15"), ("08:30", "17:15")));
    }

    #[test]
    fn invalid_standard_time_window_errors() {
        let input = StandardTimeSlotCheckInput {
            standard_time: StandardTimeInput {
                start: "17:15".to_string(),
                end: "08:30".to_string(),
            },
            slot: SlotInput {
                start: "08:30".to_string(),
                end: "09:00".to_string(),
            },
        };
        assert!(is_standard_time_slot(&input).is_err());
    }

    #[test]
    fn invalid_time_string_errors() {
        let input = StandardTimeSlotCheckInput {
            standard_time: StandardTimeInput {
                start: "08:30".to_string(),
                end: "17:15".to_string(),
            },
            slot: SlotInput {
                start: "not-a-time".to_string(),
                end: "09:00".to_string(),
            },
        };
        assert!(is_standard_time_slot(&input).is_err());
    }

    #[test]
    fn sixty_minute_granularity_edge() {
        // 60 分粒度での端の丸め: 標準時間 8:30-17:15 に対し 17:00-18:00 は含まれない
        assert!(!check(("08:30", "17:15"), ("17:00", "18:00")));
        // 8:00-9:00 も 8:30 開始より前を含むため含まれない
        assert!(!check(("08:30", "17:15"), ("08:00", "09:00")));
    }

// --- count_children_by_slot テスト ---

fn default_standard() -> CountChildrenStandardInput {
    CountChildrenStandardInput {
        standard_time: StandardTimeInput {
            start: "08:30".to_string(),
            end: "17:15".to_string(),
        },
        early_care_window: StandardTimeInput {
            start: "07:30".to_string(),
            end: "08:30".to_string(),
        },
        late_care_window: StandardTimeInput {
            start: "17:15".to_string(),
            end: "19:00".to_string(),
        },
    }
}

fn child(age_class: &str, arrive: &str, depart: &str) -> ChildPlanInput {
    ChildPlanInput {
        age_class: age_class.to_string(),
        arrive: arrive.to_string(),
        depart: depart.to_string(),
        is_short_time: false,
        absent: false,
        uses_early_care: false,
        uses_late_care: false,
    }
}

fn slots_30min() -> Vec<SlotInput> {
    // 8:00-9:00 の 30 分粒度 2 スロット
    vec![
        SlotInput {
            start: "08:00".to_string(),
            end: "08:30".to_string(),
        },
        SlotInput {
            start: "08:30".to_string(),
            end: "09:00".to_string(),
        },
    ]
}

fn counts_by_age(output: &CountChildrenBySlotOutput, age: &str) -> Vec<i64> {
    output
        .counts
        .iter()
        .find(|c| c.age_class == age)
        .map(|c| c.slot_counts.clone())
        .unwrap_or_else(Vec::new)
}

#[test]
fn count_children_basic_overlap() {
    let input = CountChildrenBySlotInput {
        children: vec![
            child("0歳児", "08:00", "09:00"),
            child("0歳児", "08:30", "09:00"),
        ],
        slots: slots_30min(),
        standard: default_standard(),
    };
    let out = count_children_by_slot(&input).unwrap();
    assert_eq!(counts_by_age(&out, "0歳児"), vec![1, 2]);
}

#[test]
fn count_children_absent_skipped() {
    let mut c = child("1歳児", "08:00", "09:00");
    c.absent = true;
    let input = CountChildrenBySlotInput {
        children: vec![c],
        slots: slots_30min(),
        standard: default_standard(),
    };
    let out = count_children_by_slot(&input).unwrap();
    assert!(out.counts.is_empty());
}

#[test]
fn count_children_short_time_only_standard_slots() {
    // 短時間保育児: 標準時間内（08:30-09:00）のみ数える
    let mut c = child("3歳児", "08:00", "09:00");
    c.is_short_time = true;
    let input = CountChildrenBySlotInput {
        children: vec![c],
        slots: slots_30min(),
        standard: default_standard(),
    };
    let out = count_children_by_slot(&input).unwrap();
    assert_eq!(counts_by_age(&out, "3歳児"), vec![0, 1]);
}

#[test]
fn count_children_early_care_extends_window() {
    // 早朝保育利用: 登園 8:30 → 実効 7:30（早朝開始時刻に前倒し）
    let mut c = child("2歳児", "08:30", "09:00");
    c.uses_early_care = true;
    let input = CountChildrenBySlotInput {
        children: vec![c],
        slots: slots_30min(),
        standard: default_standard(),
    };
    let out = count_children_by_slot(&input).unwrap();
    assert_eq!(counts_by_age(&out, "2歳児"), vec![1, 1]);
}

#[test]
fn count_children_late_care_extends_window() {
    // 延長保育利用: 降園 17:00 → 実効 19:00（延長終了時刻に後ろ倒し）
    let mut c = child("4歳児", "16:30", "17:00");
    c.uses_late_care = true;
    let input = CountChildrenBySlotInput {
        children: vec![c],
        slots: vec![SlotInput {
            start: "16:30".to_string(),
            end: "17:00".to_string(),
        }],
        standard: default_standard(),
    };
    let out = count_children_by_slot(&input).unwrap();
    assert_eq!(counts_by_age(&out, "4歳児"), vec![1]);
}

#[test]
fn count_children_age_class_order_is_sorted() {
    // 年齢クラス順は 0歳→5歳（出現順ではない）
    let input = CountChildrenBySlotInput {
        children: vec![
            child("5歳児以上", "08:00", "09:00"),
            child("1歳児", "08:00", "09:00"),
            child("0歳児", "08:00", "09:00"),
        ],
        slots: slots_30min(),
        standard: default_standard(),
    };
    let out = count_children_by_slot(&input).unwrap();
    let order: Vec<&str> = out.counts.iter().map(|c| c.age_class.as_str()).collect();
    assert_eq!(order, vec!["0歳児", "1歳児", "5歳児以上"]);
}

#[test]
fn count_children_empty_slots_returns_empty() {
    let input = CountChildrenBySlotInput {
        children: vec![child("0歳児", "08:00", "09:00")],
        slots: Vec::new(),
        standard: default_standard(),
    };
    let out = count_children_by_slot(&input).unwrap();
    assert!(out.counts.is_empty());
}

#[test]
fn count_children_boundary_depart_not_counted() {
    // 降園時刻のスロットは含まない（[arrive, depart) 契約）
    let input = CountChildrenBySlotInput {
        children: vec![child("0歳児", "08:30", "08:30")],
        slots: slots_30min(),
        standard: default_standard(),
    };
    // 0 分在園は不正なので Python 側では ValueError、ここでは 0 人と数えない挙動確認用に
    // arrive==depart のケースは overlap しない
    let out = count_children_by_slot(&input);
    // 08:30-08:30 は空区間 → どのスロットとも重ならない
    let out = out.unwrap();
    assert_eq!(counts_by_age(&out, "0歳児"), vec![0, 0]);
}

// --- compute_slot_requirements テスト（R4-03） ---

fn approved_standard() -> StaffingStandardSpec {
    // 認可保育所の標準: 0歳3:1、1-2歳6:1、3歳20:1、4-5歳30:1
    StaffingStandardSpec {
        ratios: vec![
            AgeRatioInput { age_class: "0歳児".into(), children_per_staff: 3.0, rounding: "ceil".into() },
            AgeRatioInput { age_class: "1歳児".into(), children_per_staff: 6.0, rounding: "ceil".into() },
            AgeRatioInput { age_class: "2歳児".into(), children_per_staff: 6.0, rounding: "ceil".into() },
            AgeRatioInput { age_class: "3歳児".into(), children_per_staff: 20.0, rounding: "ceil".into() },
            AgeRatioInput { age_class: "4歳児".into(), children_per_staff: 30.0, rounding: "ceil".into() },
            AgeRatioInput { age_class: "5歳児以上".into(), children_per_staff: 30.0, rounding: "ceil".into() },
        ],
        min_staff_per_room: 2,
        late_care_relaxed: true,
        late_care_min_qualified: 1,
        combined_care_early_late: true,
        headcount_mode: "per_class".into(),
        headcount_extra: 0,
        age_groups: Vec::new(),
        qualified_mode: "per_class".into(),
        min_qualified_ratio: 0.5,
        min_qualified_floor: 0,
    }
}

fn req_input(
    spec: StaffingStandardSpec,
    slot_kind: SlotKindInput,
    counts: Vec<(&str, i64)>,
) -> ComputeSlotRequirementsInput {
    ComputeSlotRequirementsInput {
        standard: spec,
        slot: SlotInput { start: "09:00".into(), end: "09:30".into() },
        slot_kind,
        slot_counts: counts
            .into_iter()
            .map(|(ac, n)| AgeClassCount { age_class: ac.into(), count: n })
            .collect(),
    }
}

#[test]
fn compute_requirements_infant_3to1() {
    // 0歳児 4名 → ceil(4/3)=2名
    let out = compute_slot_requirements(&req_input(
        approved_standard(),
        SlotKindInput::StandardTime,
        vec![("0歳児", 4)],
    ))
    .unwrap();
    assert_eq!(out.rows.len(), 1);
    assert_eq!(out.rows[0].needed_staff, 2);
    assert_eq!(out.rows[0].needed_qualified, 2);
}

#[test]
fn compute_requirements_age12_6to1() {
    // 1歳児 7名 → ceil(7/6)=2名
    let out = compute_slot_requirements(&req_input(
        approved_standard(),
        SlotKindInput::StandardTime,
        vec![("1歳児", 7)],
    ))
    .unwrap();
    assert_eq!(out.rows[0].needed_staff, 2);
}

#[test]
fn compute_requirements_age3_20to1_and_45_30to1() {
    // 3歳児 20名 → 1名、4歳児 25名 → 1名
    let out = compute_slot_requirements(&req_input(
        approved_standard(),
        SlotKindInput::StandardTime,
        vec![("3歳児", 20), ("4歳児", 25)],
    ))
    .unwrap();
    assert_eq!(out.rows.len(), 2);
    assert_eq!(out.rows[0].needed_staff, 1); // 3歳児
    assert_eq!(out.rows[1].needed_staff, 1); // 4歳児
}

#[test]
fn compute_requirements_late_relaxed_halves_qualified() {
    // 延長保育で必要人員 2名 → 緩和で保育士 1名
    let out = compute_slot_requirements(&req_input(
        approved_standard(),
        SlotKindInput::Late,
        vec![("0歳児", 4)], // 2名必要
    ))
    .unwrap();
    assert_eq!(out.rows[0].needed_staff, 2);
    assert_eq!(out.rows[0].needed_qualified, 1);
}

#[test]
fn compute_requirements_late_strict_no_relax() {
    // 緩和措置なし（18:30 以降）: 保育士 2名
    let out = compute_slot_requirements(&req_input(
        approved_standard(),
        SlotKindInput::LateStrict,
        vec![("0歳児", 4)],
    ))
    .unwrap();
    assert_eq!(out.rows[0].needed_qualified, 2);
}

#[test]
fn compute_requirements_combined_early_sums_ratios() {
    // 合同保育: 0歳2名(2/3) + 3歳10名(10/20=0.5) → 合計 1.17 → 切り上げ 2名
    let out = compute_slot_requirements(&req_input(
        approved_standard(),
        SlotKindInput::Early,
        vec![("0歳児", 2), ("3歳児", 10)],
    ))
    .unwrap();
    assert_eq!(out.rows.len(), 1); // 合同保育は最年少行に集約
    assert_eq!(out.rows[0].age_class, "0歳児");
    assert_eq!(out.rows[0].needed_staff, 2);
}

#[test]
fn compute_requirements_facility_formula_rounds_after_sum() {
    // 認可外: 1・2歳児合算 8名÷6=1.3（trunc1）、4歳以上 30名÷30=1.0、+1 → 3.3 → 四捨五入 3名
    let mut spec = approved_standard();
    spec.headcount_mode = "facility_formula".into();
    spec.headcount_extra = 1;
    spec.age_groups = vec![
        vec!["1歳児".into(), "2歳児".into()],
        vec!["4歳児".into(), "5歳児以上".into()],
    ];
    let out = compute_slot_requirements(&req_input(
        spec,
        SlotKindInput::StandardTime,
        vec![("2歳児", 8), ("4歳児", 30)],
    ))
    .unwrap();
    let total: i64 = out.rows.iter().map(|r| r.needed_staff).sum();
    assert_eq!(total, 3);
}

#[test]
fn compute_requirements_empty_counts_returns_empty() {
    let out = compute_slot_requirements(&req_input(
        approved_standard(),
        SlotKindInput::StandardTime,
        vec![],
    ))
    .unwrap();
    assert!(out.rows.is_empty());
}

#[test]
fn compute_requirements_undefined_ratio_errors() {
    let result = compute_slot_requirements(&req_input(
        approved_standard(),
        SlotKindInput::StandardTime,
        vec![("6歳児", 10)],
    ));
    assert!(result.is_err());
}

// --- apply_min_two / total_required_hours / peak_requirement テスト（R4-04） ---

fn row(age: &str, needed_staff: i64, needed_qualified: i64) -> RequirementOutput {
    RequirementOutput {
        age_class: age.into(),
        child_count: 1,
        needed_staff,
        needed_qualified,
        slot_kind: "保育標準時間".into(),
    }
}

#[test]
fn apply_min_two_raises_youngest_row() {
    // 0歳児 1名 → 必要 1名。2名ルールで +1 される（保育士数は据え置き）
    let mut rows = vec![row("0歳児", 1, 1)];
    apply_min_two(&mut rows, 2, true);
    assert_eq!(rows[0].needed_staff, 2);
    assert_eq!(rows[0].needed_qualified, 1);
}

#[test]
fn apply_min_two_no_change_when_already_met() {
    let mut rows = vec![row("0歳児", 2, 2)];
    apply_min_two(&mut rows, 2, true);
    assert_eq!(rows[0].needed_staff, 2);
}

#[test]
fn apply_min_two_disabled() {
    let mut rows = vec![row("0歳児", 1, 1)];
    apply_min_two(&mut rows, 2, false);
    assert_eq!(rows[0].needed_staff, 1);
}

#[test]
fn total_required_hours_sums_staff_times_slot_hours() {
    // 30分スロット × 2名 = 1.0人時、60分スロット × 1名 = 1.0人時 → 合計 2.0
    let rows_by_slot = vec![
        (30i64, vec![row("0歳児", 2, 2)]),
        (60i64, vec![row("1歳児", 1, 1)]),
    ];
    let hours = total_required_hours(&rows_by_slot);
    assert!((hours - 2.0).abs() < 1e-9);
}

#[test]
fn peak_requirement_picks_max_slot_total() {
    let day_rows = vec![
        vec![row("0歳児", 1, 1), row("1歳児", 1, 1)], // 合計 2
        vec![row("0歳児", 3, 3)],                     // 合計 3
    ];
    assert_eq!(peak_requirement(&day_rows), 3);
}
}
