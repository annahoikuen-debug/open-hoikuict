//! 制度適合監査（compliance）の Rust 集約。
//!
//! Python 側 `shiftai/compliance.py` の純粋計算部（`_qualified_fte` /
//! `_qualified_persons` / `_main_hours_check` / `audit_facility` の判定ロジック）を
//! 集約する（Phase R4: R4-06 / R4-07）。日本語メッセージの組み立ては
//! 表示用のため Python 側に残し、Rust 側は status・数値判定のみを返す。
//!
//! 定数は Python 側 `compliance.py` と同一:
//! - `FULL_TIME_HOURS = 8.0`（1 日あたり常勤時間）
//! - `FULL_TIME_WEEKLY_HOURS = 40.0`（1 週 40 時間＝常勤 1 人）
//! - `MAIN_OPENING_HOURS = 11`（認可外保育施設の主たる開所時間）

use serde::{Deserialize, Serialize};

/// 1 日あたり常勤時間（Python `compliance.FULL_TIME_HOURS`）。
pub const FULL_TIME_HOURS: f64 = 8.0;
/// 1 週 40 時間＝常勤 1 人（Python `compliance.FULL_TIME_WEEKLY_HOURS`）。
pub const FULL_TIME_WEEKLY_HOURS: f64 = 40.0;
/// 認可外保育施設の主たる開所時間（Python `compliance.MAIN_OPENING_HOURS`）。
pub const MAIN_OPENING_HOURS: f64 = 11.0;

// ============================================================================
// R4-06: qualified_fte / qualified_persons / main_hours_check
// ============================================================================

/// 在籍職員 1 人分（Python `StaffRecord` 相当、roles は Python `Role` の値の配列）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct StaffRecordInput {
    /// 職員 ID。
    pub staff_id: String,
    /// 職種一覧（"保育士" / "看護師" / "調理員" 等、Python `Role` の値）。
    #[serde(default)]
    pub roles: Vec<String>,
    /// 週契約時間（時間）。既定は常勤 40。
    #[serde(default = "default_weekly_hours")]
    pub weekly_hours: f64,
}

fn default_weekly_hours() -> f64 {
    FULL_TIME_HOURS * 5.0
}

impl StaffRecordInput {
    /// 保育士か。
    pub fn is_hoikushi(&self) -> bool {
        self.roles.iter().any(|r| r == "保育士")
    }

    /// 看護師（・准看護師）か。
    pub fn is_nurse(&self) -> bool {
        self.roles.iter().any(|r| r == "看護師")
    }

    /// 調理員か。
    pub fn is_chuubou(&self) -> bool {
        self.roles.iter().any(|r| r == "調理員")
    }

    /// 常勤換算人数（週契約時間 ÷ 40）。
    pub fn full_time_equivalent(&self) -> f64 {
        (self.weekly_hours.max(0.0)) / FULL_TIME_WEEKLY_HOURS
    }
}

/// 看護師の扱い（Python `StaffingStandard` の該当フィールドの集約）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct QualifiedPolicyInput {
    /// 看護師を比率の分子に含めるか（`qualified_extra_roles` に KANGSHI がある）。
    #[serde(default)]
    pub nurse_in_extra_roles: bool,
    /// みなし保育士の上限人数（0 は数えない）。
    #[serde(default)]
    pub nurse_as_qualified_cap: i64,
}

/// 「必要保育士数」を満たす人数を常勤換算で求める（Python `_qualified_fte` 等価）。
pub fn qualified_fte(records: &[StaffRecordInput], policy: &QualifiedPolicyInput) -> f64 {
    let hoikushi: f64 = records
        .iter()
        .filter(|r| r.is_hoikushi())
        .map(|r| r.full_time_equivalent())
        .sum();
    let nurses: f64 = records
        .iter()
        .filter(|r| r.is_nurse())
        .map(|r| r.full_time_equivalent())
        .sum();
    if policy.nurse_in_extra_roles {
        return hoikushi + nurses;
    }
    if policy.nurse_as_qualified_cap <= 0 {
        return hoikushi;
    }
    hoikushi + nurses.min(policy.nurse_as_qualified_cap as f64)
}

/// 「うち保育士 1 名以上」など人数の要件用に同じルールで数える（Python `_qualified_persons` 等価）。
#[allow(dead_code)]
pub fn qualified_persons(records: &[StaffRecordInput], policy: &QualifiedPolicyInput) -> i64 {
    let hoikushi = records.iter().filter(|r| r.is_hoikushi()).count() as i64;
    let nurses = records.iter().filter(|r| r.is_nurse()).count() as i64;
    if policy.nurse_in_extra_roles {
        return hoikushi + nurses;
    }
    if policy.nurse_as_qualified_cap <= 0 {
        return hoikushi;
    }
    hoikushi + nurses.min(policy.nurse_as_qualified_cap)
}

/// 開所時間（時間単位）。翌日をまたぐ場合は 24 時間を足す（Python `_duration_hours` 等価）。
fn duration_hours(opening_minutes: i64, closing_minutes: i64) -> f64 {
    let mut end = closing_minutes;
    if end <= opening_minutes {
        end += 24 * 60;
    }
    (end - opening_minutes) as f64 / 60.0
}

/// `main_hours_check` の入力。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct MainHoursCheckInput {
    /// 開所時刻の分数（0:00 起算）。
    pub opening_minutes: i64,
    /// 閉所時刻の分数（0:00 起算）。
    pub closing_minutes: i64,
    /// 認可外保育施設か。
    pub is_unlicensed: bool,
    /// 在籍保育従事者（調理員を除く判定は Python 側で事前フィルタして渡す）。
    pub present_count: i64,
}

/// `main_hours_check` の出力（status と数値のみ。メッセージは Python 側で組む）。
#[derive(Debug, Clone, Serialize)]
pub struct MainHoursCheckOutput {
    /// "ok" | "ng" | "na"。
    pub status: String,
    /// 開所時間（時間）。
    pub hours: f64,
    /// 常時2名ルールの適用対象か（11時間超）。
    pub over_main_hours: bool,
}

/// 主たる開所時間（11時間）を超える時間帯の常時2名ルール（Python `_main_hours_check` 等価）。
pub fn main_hours_check(input: &MainHoursCheckInput) -> MainHoursCheckOutput {
    let hours = duration_hours(input.opening_minutes, input.closing_minutes);
    if !input.is_unlicensed {
        return MainHoursCheckOutput {
            status: "na".to_string(),
            hours,
            over_main_hours: false,
        };
    }
    if hours <= MAIN_OPENING_HOURS {
        return MainHoursCheckOutput {
            status: "ok".to_string(),
            hours,
            over_main_hours: false,
        };
    }
    MainHoursCheckOutput {
        status: if input.present_count >= 2 { "ok" } else { "ng" }.to_string(),
        hours,
        over_main_hours: true,
    }
}

// ============================================================================
// R4-07: audit_facility_spec（施設全体のコンプライアンス監査）
// ============================================================================

/// `audit_facility_spec` の入力（Python `audit_facility` の判定対象を集約）。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct AuditFacilityInput {
    /// 利用定員。
    pub capacity: i64,
    /// 認可外保育施設か。
    pub is_unlicensed: bool,
    /// 保育事業者型事業（共同利用枠）か。
    pub is_shared_operator: bool,
    /// 開所時刻の分数。
    pub opening_minutes: i64,
    /// 閉所時刻の分数。
    pub closing_minutes: i64,
    /// 月極めの基礎人数（年齢クラス→人数）。
    pub monthly_children: Vec<(String, i64)>,
    /// 日極め等の平均加算人数。
    pub average_daily_children: Vec<(String, i64)>,
    /// 在籍職員。
    pub staff: Vec<StaffRecordInput>,
    /// 看護師の扱い。
    pub qualified_policy: QualifiedPolicyInput,
    /// 必要人員の算出手法（"per_class" | "facility_formula"）。
    pub headcount_mode: String,
    /// 年齢クラス別定員比（必要人員算出用、age_class → children_per_staff）。
    pub ratios: Vec<(String, f64)>,
    /// 2名ルールの最低配置人数。
    #[serde(default = "default_min_two")]
    pub min_staff_per_room: i64,
}

fn default_min_two() -> i64 {
    2
}

/// チェック 1 件分の出力（status・数値中心。メッセージは Python 側）。
#[derive(Debug, Clone, Serialize)]
pub struct AuditCheckOutput {
    /// チェックキー（"filing" / "headcount" / "qualified" / "main_hours" 等）。
    pub key: String,
    /// "ok" | "ng" | "na"。
    pub status: String,
    /// 実測値（数値項目のみ）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_value: Option<f64>,
    /// 要求値（数値項目のみ）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required_value: Option<f64>,
}

/// 施設全体の監査結果。
#[derive(Debug, Clone, Serialize)]
pub struct AuditFacilityOutput {
    /// チェック結果一覧。
    pub checks: Vec<AuditCheckOutput>,
    /// 1 つでも "ng" があれば false。
    pub all_ok: bool,
}

/// 実効的な園児数（月極め＋日極め平均加算）を集計する（Python `effective_counts` 等価）。
fn effective_total_children(input: &AuditFacilityInput) -> i64 {
    let monthly: i64 = input.monthly_children.iter().map(|(_, n)| (*n).max(0)).sum();
    let daily: i64 = input.average_daily_children.iter().map(|(_, n)| (*n).max(0)).sum();
    monthly + daily
}

/// 必要人員を算出する（per_class モードの `headcount_for_slot` 相当の合計）。
fn compute_needed(input: &AuditFacilityInput) -> Result<i64, String> {
    if input.headcount_mode != "per_class" {
        // facility_formula は年齢グループ定義が入力にないため、ここでは合算比率で近似しない。
        // Python 側で事前計算した needed を渡す想定の API 契約とし、本入力では未対応。
        return Err("facility_formula は audit_facility_spec の入力では未対応です".to_string());
    }
    let mut total_children_by_age: std::collections::BTreeMap<&str, i64> =
        std::collections::BTreeMap::new();
    for (ac, n) in input
        .monthly_children
        .iter()
        .chain(input.average_daily_children.iter())
    {
        *total_children_by_age.entry(ac.as_str()).or_insert(0) += (*n).max(0);
    }
    let mut needed = 0i64;
    for (ac, n) in &total_children_by_age {
        if *n <= 0 {
            continue;
        }
        let ratio = input
            .ratios
            .iter()
            .find(|(r_ac, _)| r_ac == ac)
            .map(|(_, r)| *r)
            .ok_or_else(|| format!("{ac} の定員比が定義されていません"))?;
        if ratio <= 0.0 {
            return Err(format!("{ac} の children_per_staff は正の数にしてください"));
        }
        needed += ((*n as f64 / ratio).ceil() as i64).max(0);
    }
    Ok(needed)
}

/// 1 園ぶんの制度適合を判定する（Python `audit_facility` の純粋判定部等価）。
pub fn audit_facility_spec(input: &AuditFacilityInput) -> Result<AuditFacilityOutput, String> {
    let mut checks: Vec<AuditCheckOutput> = Vec::new();

    // 1. 届出対象か（児童福祉法第59条の2第1項は利用定員6人以上の届出施設）
    if input.is_unlicensed {
        checks.push(AuditCheckOutput {
            key: "filing".to_string(),
            status: if input.capacity >= 6 { "ok" } else { "na" }.to_string(),
            actual_value: Some(input.capacity as f64),
            required_value: Some(6.0),
        });
    } else {
        checks.push(AuditCheckOutput {
            key: "filing".to_string(),
            status: "na".to_string(),
            actual_value: Some(input.capacity as f64),
            required_value: None,
        });
    }

    let total_children = effective_total_children(input);
    let needed = compute_needed(input)?;
    let needed = needed.max(if total_children > 0 { input.min_staff_per_room } else { 0 });

    // 2. 必要保育従事者数（常勤換算）
    let hoikushi_fte: f64 = input
        .staff
        .iter()
        .filter(|s| s.is_hoikushi())
        .map(|s| s.full_time_equivalent())
        .sum();
    let other_fte: f64 = input
        .staff
        .iter()
        .filter(|s| !s.is_hoikushi() && !s.is_chuubou())
        .map(|s| s.full_time_equivalent())
        .sum();
    let total_fte = hoikushi_fte + other_fte;

    if total_children <= 0 {
        checks.push(AuditCheckOutput {
            key: "headcount".to_string(),
            status: "na".to_string(),
            actual_value: Some(0.0),
            required_value: Some(needed as f64),
        });
    } else if input.is_unlicensed {
        checks.push(AuditCheckOutput {
            key: "headcount".to_string(),
            status: if total_fte >= needed as f64 { "ok" } else { "ng" }.to_string(),
            actual_value: Some(total_fte),
            required_value: Some(needed as f64),
        });
    } else {
        // 認可保育所: 認可外の常勤換算基準は適用しない（NA）
        checks.push(AuditCheckOutput {
            key: "headcount".to_string(),
            status: "na".to_string(),
            actual_value: Some(total_fte),
            required_value: Some(needed as f64),
        });
    }

    // 3. 保育士比率（認可外のみ）
    if input.is_unlicensed {
        let required_ratio = if input.is_shared_operator && input.capacity >= 20 {
            0.75
        } else {
            0.5
        };
        let numerator_fte = qualified_fte(&input.staff, &input.qualified_policy);
        let actual_ratio = if total_fte > 0.0 {
            numerator_fte / total_fte
        } else {
            0.0
        };
        checks.push(AuditCheckOutput {
            key: "qualified_ratio".to_string(),
            status: if actual_ratio + 1e-9 >= required_ratio { "ok" } else { "ng" }.to_string(),
            actual_value: Some(actual_ratio),
            required_value: Some(required_ratio),
        });
    }

    // 4. 11時間を超える時間帯の常時2人以上
    let present_non_cook: Vec<&StaffRecordInput> =
        input.staff.iter().filter(|s| !s.is_chuubou()).collect();
    let mh = main_hours_check(&MainHoursCheckInput {
        opening_minutes: input.opening_minutes,
        closing_minutes: input.closing_minutes,
        is_unlicensed: input.is_unlicensed,
        present_count: present_non_cook.len() as i64,
    });
    checks.push(AuditCheckOutput {
        key: "main_hours".to_string(),
        status: mh.status.clone(),
        actual_value: Some(mh.hours),
        required_value: Some(MAIN_OPENING_HOURS),
    });

    let all_ok = checks.iter().all(|c| c.status != "ng");
    Ok(AuditFacilityOutput { checks, all_ok })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn staff(roles: &[&str], weekly_hours: f64) -> StaffRecordInput {
        StaffRecordInput {
            staff_id: format!("S{}", roles.join("_")),
            roles: roles.iter().map(|s| s.to_string()).collect(),
            weekly_hours,
        }
    }

    #[test]
    fn qualified_fte_hoikushi_only() {
        let records = vec![
            staff(&["保育士"], 40.0),
            staff(&["保育士"], 20.0),
            staff(&["調理員"], 40.0),
        ];
        let policy = QualifiedPolicyInput { nurse_in_extra_roles: false, nurse_as_qualified_cap: 0 };
        let fte = qualified_fte(&records, &policy);
        assert!((fte - 1.5).abs() < 1e-9); // 1.0 + 0.5
    }

    #[test]
    fn qualified_fte_nurse_cap() {
        let records = vec![
            staff(&["保育士"], 40.0),
            staff(&["看護師"], 40.0),
            staff(&["看護師"], 40.0),
        ];
        // みなし保育士 1 人まで
        let policy = QualifiedPolicyInput { nurse_in_extra_roles: false, nurse_as_qualified_cap: 1 };
        let fte = qualified_fte(&records, &policy);
        assert!((fte - 2.0).abs() < 1e-9); // 1.0 + min(2.0, 1.0)
    }

    #[test]
    fn qualified_fte_nurse_in_extra_roles() {
        let records = vec![staff(&["看護師"], 40.0), staff(&["看護師"], 40.0)];
        let policy = QualifiedPolicyInput { nurse_in_extra_roles: true, nurse_as_qualified_cap: 0 };
        assert!((qualified_fte(&records, &policy) - 2.0).abs() < 1e-9);
    }

    #[test]
    fn qualified_persons_counts_bodies_not_fte() {
        // 週30時間の保育士は 0.75 FTE だが人数は 1
        let records = vec![staff(&["保育士"], 30.0)];
        let policy = QualifiedPolicyInput { nurse_in_extra_roles: false, nurse_as_qualified_cap: 0 };
        assert_eq!(qualified_persons(&records, &policy), 1);
        assert!((qualified_fte(&records, &policy) - 0.75).abs() < 1e-9);
    }

    #[test]
    fn main_hours_check_licensed_is_na() {
        let out = main_hours_check(&MainHoursCheckInput {
            opening_minutes: 8 * 60 + 30,
            closing_minutes: 19 * 60 + 30,
            is_unlicensed: false,
            present_count: 1,
        });
        assert_eq!(out.status, "na");
    }

    #[test]
    fn main_hours_check_within_11_hours_ok() {
        let out = main_hours_check(&MainHoursCheckInput {
            opening_minutes: 8 * 60,
            closing_minutes: 19 * 60, // 11 時間ちょうど
            is_unlicensed: true,
            present_count: 1,
        });
        assert_eq!(out.status, "ok");
        assert!(!out.over_main_hours);
    }

    #[test]
    fn main_hours_check_over_11_hours_requires_two() {
        let out = main_hours_check(&MainHoursCheckInput {
            opening_minutes: 8 * 60 + 30,
            closing_minutes: 19 * 60 + 30, // 11 時間
            is_unlicensed: true,
            present_count: 2,
        });
        // 8:30-19:30 は 11 時間ちょうどなので超過ではない
        assert_eq!(out.status, "ok");

        let out2 = main_hours_check(&MainHoursCheckInput {
            opening_minutes: 8 * 60,
            closing_minutes: 19 * 60 + 30, // 11.5 時間
            is_unlicensed: true,
            present_count: 1,
        });
        assert_eq!(out2.status, "ng");
        assert!(out2.over_main_hours);

        let out3 = main_hours_check(&MainHoursCheckInput {
            opening_minutes: 8 * 60,
            closing_minutes: 19 * 60 + 30,
            is_unlicensed: true,
            present_count: 3,
        });
        assert_eq!(out3.status, "ok");
    }

    #[test]
    fn main_hours_check_overnight_adds_24h() {
        // 20:00-翌 6:00（10 時間）
        let out = main_hours_check(&MainHoursCheckInput {
            opening_minutes: 20 * 60,
            closing_minutes: 6 * 60,
            is_unlicensed: true,
            present_count: 2,
        });
        assert!((out.hours - 10.0).abs() < 1e-9);
    }

    fn audit_input() -> AuditFacilityInput {
        AuditFacilityInput {
            capacity: 20,
            is_unlicensed: true,
            is_shared_operator: false,
            opening_minutes: 8 * 60 + 30,
            closing_minutes: 19 * 60 + 30,
            monthly_children: vec![("0歳児".to_string(), 5), ("3歳児".to_string(), 15)],
            average_daily_children: vec![],
            staff: vec![
                staff(&["保育士"], 40.0),
                staff(&["保育士"], 40.0),
                staff(&["子育て支援員"], 40.0),
            ],
            qualified_policy: QualifiedPolicyInput {
                nurse_in_extra_roles: false,
                nurse_as_qualified_cap: 0,
            },
            headcount_mode: "per_class".into(),
            ratios: vec![
                ("0歳児".to_string(), 3.0),
                ("3歳児".to_string(), 20.0),
            ],
            min_staff_per_room: 2,
        }
    }

    #[test]
    fn audit_facility_all_ok_case() {
        let out = audit_facility_spec(&audit_input()).unwrap();
        // 必要人員: ceil(5/3)=2 + ceil(15/20)=1 → 3名、FTE 3.0
        let headcount = out.checks.iter().find(|c| c.key == "headcount").unwrap();
        assert_eq!(headcount.status, "ok");
        assert!((headcount.actual_value.unwrap() - 3.0).abs() < 1e-9);
        assert!(out.all_ok);
    }

    #[test]
    fn audit_facility_filing_not_required_under_6() {
        let mut input = audit_input();
        input.capacity = 5;
        let out = audit_facility_spec(&input).unwrap();
        let filing = out.checks.iter().find(|c| c.key == "filing").unwrap();
        assert_eq!(filing.status, "na");
    }

    #[test]
    fn audit_facility_qualified_ratio_ng() {
        // 保育士 0 名（支援員のみ）→ 比率 0 で NG
        let mut input = audit_input();
        input.staff = vec![staff(&["子育て支援員"], 40.0), staff(&["子育て支援員"], 40.0)];
        let out = audit_facility_spec(&input).unwrap();
        let ratio = out
            .checks
            .iter()
            .find(|c| c.key == "qualified_ratio")
            .unwrap();
        assert_eq!(ratio.status, "ng");
        assert!(!out.all_ok);
    }

    #[test]
    fn audit_facility_shared_operator_20plus_needs_75pct() {
        let mut input = audit_input();
        input.is_shared_operator = true;
        input.capacity = 20;
        input.staff = vec![
            staff(&["保育士"], 40.0),
            staff(&["子育て支援員"], 40.0),
            staff(&["子育て支援員"], 40.0),
        ];
        let out = audit_facility_spec(&input).unwrap();
        let ratio = out
            .checks
            .iter()
            .find(|c| c.key == "qualified_ratio")
            .unwrap();
        assert!((ratio.required_value.unwrap() - 0.75).abs() < 1e-9);
        assert_eq!(ratio.status, "ng"); // 1/3 ≒ 0.33 < 0.75
    }

    #[test]
    fn audit_facility_licensed_headcount_na() {
        let mut input = audit_input();
        input.is_unlicensed = false;
        let out = audit_facility_spec(&input).unwrap();
        let headcount = out.checks.iter().find(|c| c.key == "headcount").unwrap();
        assert_eq!(headcount.status, "na");
    }

    #[test]
    fn audit_facility_undefined_ratio_errors() {
        let mut input = audit_input();
        input.ratios = vec![("0歳児".to_string(), 3.0)];
        assert!(audit_facility_spec(&input).is_err());
    }
}
